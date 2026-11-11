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

#[cfg(test)]
mod tests {
    #[test]
    fn a_body_gives_its_series_its_labels_and_which_names_are_counters() {
        let body = "# HELP feroce_messages_total ignored\n\
                    # TYPE feroce_messages_total counter\n\
                    feroce_messages_total{name=\"a\\\"b\",stream=\"0\"} 42\n\
                    feroce_messages_total{name=\"c\",stream=\"1\"} 7 1699999999000\n\
                    # TYPE feroce_streams gauge\n\
                    feroce_streams 8\n";
        let e = super::parse(body);
        assert_eq!(e.counters, ["feroce_messages_total"]);
        assert_eq!(e.samples.len(), 3);
        assert_eq!(e.samples[0].labels[0], ("name".into(), "a\"b".into()));
        assert_eq!(e.samples[0].value, 42.0);
        // the trailing timestamp is not the value
        assert_eq!(e.samples[1].value, 7.0);
        assert!(e.samples[2].labels.is_empty());
        assert_eq!(e.samples[2].value, 8.0);
    }
}
