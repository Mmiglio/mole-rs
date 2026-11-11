#[derive(Clone)]
pub struct Sample {
    pub metric: String,
    pub labels: Vec<(String, String)>,
    pub value: f64,
}

#[derive(Default)]
pub struct Exposition {
    pub samples: Vec<Sample>,
    pub counters: Vec<String>,
}

// the prometheus text format: a TYPE line, then one line per series
pub fn parse(body: &str) -> Exposition {
    let mut out = Exposition::default();
    for line in body.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("# TYPE ") {
            let mut it = rest.split_whitespace();
            if let (Some(name), Some("counter")) = (it.next(), it.next()) {
                out.counters.push(name.to_string());
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            out.samples.extend(sample(line));
        }
    }
    out
}

fn sample(line: &str) -> Option<Sample> {
    let (metric, labels, tail) = match line.find('{') {
        Some(open) => {
            let close = line.rfind('}')?;
            (
                &line[..open],
                labels(&line[open + 1..close]),
                &line[close + 1..],
            )
        }
        None => {
            let space = line.find(' ')?;
            (&line[..space], Vec::new(), &line[space..])
        }
    };
    Some(Sample {
        metric: metric.trim().to_string(),
        labels,
        // a trailing timestamp is allowed and we take our own
        value: tail.split_whitespace().next()?.parse().ok()?,
    })
}

fn labels(mut rest: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim_start_matches(',').trim().to_string();
        let value = rest[eq + 1..].strip_prefix('"').unwrap_or_default();
        let Some(end) = closing_quote(value) else {
            break;
        };
        out.push((key, unescape(&value[..end])));
        rest = &value[end + 1..];
    }
    out
}

fn closing_quote(v: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in v.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(i),
            _ => {}
        }
    }
    None
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some('n')) => {
                out.push('\n');
                chars.next();
            }
            ('\\', Some(x)) => {
                out.push(x);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}
