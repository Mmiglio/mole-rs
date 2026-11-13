use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::http;
use crate::parse::{self, Sample};

pub enum Source {
    Scrape {
        targets: Vec<String>,
        path: String,
        seen: HashMap<String, Seen>,
    },
    Prom {
        url: String,
        select: String,
    },
}

pub struct Target {
    pub name: String,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Poll {
    // one entry per timestamp: scraping gives one, a query gives the window
    pub frames: Vec<(f64, Vec<Sample>)>,
    pub counters: Vec<String>,
    pub targets: Vec<Target>,
}

impl Source {
    pub fn poll(&mut self, now: f64, since: Option<f64>, window: f64) -> Poll {
        match self {
            Source::Scrape {
                targets,
                path,
                seen,
            } => scrape(targets, path, seen, now),
            Source::Prom { url, select } => {
                let from = since.unwrap_or(now - window);
                let mut poll = Poll::default();
                match query(url, select, from, now) {
                    Ok(frames) => poll.frames = frames,
                    Err(e) => poll.targets.push(Target {
                        name: url.clone(),
                        error: Some(e),
                    }),
                }
                if poll.targets.is_empty() {
                    poll.targets.push(Target {
                        name: url.clone(),
                        error: None,
                    });
                }
                poll
            }
        }
    }
}

pub struct Seen {
    mark: u64,
    first: f64,
    changes: u32,
    tick: f64,
    taken: f64,
}

impl Seen {
    fn new(mark: u64, now: f64) -> Self {
        Seen {
            mark,
            first: 0.0,
            changes: 0,
            tick: 0.0,
            taken: now,
        }
    }

    fn take(&mut self, mark: u64, now: f64) -> bool {
        if self.mark == mark {
            // a repeat inside one tick is not a sample, a tick that repeats is a zero
            let idle = self.tick > 0.0 && now - self.taken >= 2.0 * self.tick;
            if idle {
                self.taken = now;
            }
            return idle;
        }
        // the first change dates the clock, it does not measure it
        if self.first == 0.0 {
            self.first = now;
        } else {
            self.changes += 1;
            self.tick = (now - self.first) / f64::from(self.changes);
        }
        self.mark = mark;
        self.taken = now;
        true
    }
}

fn scrape(targets: &[String], path: &str, seen: &mut HashMap<String, Seen>, now: f64) -> Poll {
    let mut poll = Poll::default();
    let mut samples = Vec::new();
    for target in targets {
        match http::get(target, path) {
            Ok(body) => {
                poll.targets.push(Target {
                    name: target.clone(),
                    error: None,
                });
                let mark = hash(&body);
                let fresh = match seen.get_mut(target) {
                    Some(s) => s.take(mark, now),
                    None => {
                        seen.insert(target.clone(), Seen::new(mark, now));
                        true
                    }
                };
                if !fresh {
                    continue;
                }
                let mut e = parse::parse(&body);
                // two exporters can carry the same labels, so say which one answered
                for s in &mut e.samples {
                    s.labels.push(("instance".into(), target.clone()));
                }
                samples.append(&mut e.samples);
                poll.counters.append(&mut e.counters);
            }
            Err(e) => poll.targets.push(Target {
                name: target.clone(),
                error: Some(e),
            }),
        }
    }
    poll.frames.push((now, samples));
    poll
}

fn query(url: &str, select: &str, from: f64, to: f64) -> Result<Vec<(f64, Vec<Sample>)>, String> {
    let url = format!(
        "{}/api/v1/query_range?query={}&start={from:.0}&end={to:.0}&step=1",
        url.trim_end_matches('/'),
        encode(select)
    );
    // an exporter answers 404 here, and pointing --prometheus at one is the easy slip
    let body = http::get_url(&url).map_err(|e| match e.contains("404") {
        true => format!("{e} — if that is an exporter, scrape it with --target host:port"),
        false => e,
    })?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if json["status"] != "success" {
        return Err(json["error"].as_str().unwrap_or("query failed").to_string());
    }

    let mut frames: BTreeMap<u64, Vec<Sample>> = BTreeMap::new();
    for result in json["data"]["result"].as_array().into_iter().flatten() {
        let Some(tags) = result["metric"].as_object() else {
            continue;
        };
        let Some(metric) = tags.get("__name__").and_then(|v| v.as_str()) else {
            continue;
        };
        let labels: Vec<(String, String)> = tags
            .iter()
            .filter(|(k, _)| *k != "__name__")
            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
            .collect();
        for point in result["values"].as_array().into_iter().flatten() {
            let (Some(t), Some(v)) = (point[0].as_f64(), point[1].as_str()) else {
                continue;
            };
            let Ok(value) = v.parse() else { continue };
            frames.entry(t as u64).or_default().push(Sample {
                metric: metric.to_string(),
                labels: labels.clone(),
                value,
            });
        }
    }
    Ok(frames.into_iter().map(|(t, s)| (t as f64, s)).collect())
}

fn hash(body: &str) -> u64 {
    let mut h = DefaultHasher::new();
    body.hash(&mut h);
    h.finish()
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::Seen;

    #[test]
    fn tick() {
        let mut s = Seen::new(1, 0.0);
        assert!(s.take(2, 0.1));
        assert!(!s.take(2, 0.4));
        assert!(s.take(3, 1.1));
        // one short gap must not shrink the tick
        assert!(s.take(4, 1.3));
        assert!(s.take(5, 2.3));
        assert!(!s.take(5, 2.8));
        // nothing for twice the tick is a real zero
        assert!(s.take(5, 4.0));
    }
}
