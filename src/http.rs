use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(3);

// an exporter serves plain HTTP/1.1 on a port, so std is the whole client
pub fn get(host: &str, path: &str) -> Result<String, String> {
    let addr = host
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| format!("{host} resolves to nothing"))?;
    let mut sock = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(TIMEOUT)).ok();
    write!(
        sock,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: text/plain\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;

    let mut raw = Vec::new();
    // an exporter that closes with our headers unread resets instead of closing
    if let Err(e) = sock.read_to_end(&mut raw)
        && raw.is_empty()
    {
        return Err(e.to_string());
    }
    let split = find(&raw, b"\r\n\r\n").ok_or_else(|| "no HTTP header".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = &raw[split + 4..];

    let status = head.lines().next().unwrap_or("");
    if !status.contains(" 200") {
        return Err(status.trim().to_string());
    }
    let body = if head.to_lowercase().contains("transfer-encoding: chunked") {
        dechunk(body)?
    } else {
        body.to_vec()
    };
    if let Some(len) = content_length(&head)
        && body.len() < len
    {
        return Err(format!("{} of {len} bytes arrived", body.len()));
    }
    String::from_utf8(body).map_err(|e| e.to_string())
}

fn content_length(head: &str) -> Option<usize> {
    head.lines().find_map(|l| {
        l.to_lowercase()
            .strip_prefix("content-length:")?
            .trim()
            .parse()
            .ok()
    })
}

// http://host:9090/api/... , one url instead of a host and a path
pub fn get_url(url: &str) -> Result<String, String> {
    let rest = match url.strip_prefix("http://") {
        Some(r) => r,
        None if url.starts_with("https://") => return Err("https is not supported".into()),
        None => url,
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = if host.contains(':') {
        host.to_string()
    } else {
        format!("{host}:80")
    };
    get(&host, &format!("/{path}"))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// a prometheus server answers chunked when it cannot size the body upfront
fn dechunk(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let eol = find(body, b"\r\n").ok_or_else(|| "truncated chunk header".to_string())?;
        let header = String::from_utf8_lossy(&body[..eol]);
        let size = usize::from_str_radix(header.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| format!("bad chunk size {header:?}"))?;
        if size == 0 {
            return Ok(out);
        }
        let start = eol + 2;
        let end = start + size;
        if end > body.len() {
            return Err("truncated chunk".into());
        }
        out.extend_from_slice(&body[start..end]);
        body = &body[(end + 2).min(body.len())..];
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_chunked_body_comes_back_whole() {
        let chunked = b"4\r\nfero\r\n3\r\nce!\r\n0\r\n\r\n";
        assert_eq!(super::dechunk(chunked).unwrap(), b"feroce!");
        assert!(super::dechunk(b"4\r\nfe\r\n").is_err());
    }
}
