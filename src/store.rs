use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::parse::Sample;

// seconds a rate looks back, and the least it may measure over
const RATE_WINDOW: f64 = 4.0;
const MIN_SPAN: f64 = 1.0;

#[derive(Default)]
pub struct Track {
    pub labels: Vec<(String, String)>,
    pub points: VecDeque<(f64, f64)>,
    primed: bool,
    value: f64,
}

impl Track {
    fn push(&mut self, t: f64, v: f64, keep: (usize, f64)) {
        // a re-query overlaps what we already have
        if self.points.back().is_some_and(|&(last, _)| t <= last) {
            return;
        }
        // the first body dates nothing: it was published somewhere inside its tick
        self.value = v;
        if !self.primed {
            self.primed = true;
            return;
        }
        let (cap, window) = keep;
        while self.points.len() >= cap
            || self
                .points
                .front()
                .is_some_and(|&(old, _)| t - old > window)
        {
            self.points.pop_front();
        }
        self.points.push_back((t, v));
    }

    pub fn last(&self) -> f64 {
        self.value
    }

    // one point is one tick, so k of them span k periods, whenever the scrape saw them
    fn period(&self) -> f64 {
        let n = self.points.len();
        match n < 2 {
            true => 0.0,
            false => (self.points[n - 1].0 - self.points[0].0) / (n - 1) as f64,
        }
    }

    pub fn rate(&self, counter: bool) -> f64 {
        if !counter {
            return self.last();
        }
        let n = self.points.len();
        if n < 2 {
            return 0.0;
        }
        let (t1, v1) = self.points[n - 1];
        let i = (0..n - 1)
            .rev()
            .find(|&i| t1 - self.points[i].0 >= RATE_WINDOW)
            .unwrap_or(0);
        let span = self.period() * (n - 1 - i) as f64;
        // a restarted exporter counts from zero again
        if span < MIN_SPAN || v1 < self.points[i].1 {
            return 0.0;
        }
        (v1 - self.points[i].1) / span
    }

    pub fn curve(&self, counter: bool, now: f64) -> Vec<(f64, f64)> {
        if !counter {
            return self.points.iter().map(|&(t, v)| (t - now, v)).collect();
        }
        let mut out = Vec::with_capacity(self.points.len());
        let period = self.period();
        let mut base = 0;
        for i in 1..self.points.len() {
            let (t1, v1) = self.points[i];
            while base + 1 < i && t1 - self.points[base + 1].0 >= RATE_WINDOW {
                base += 1;
            }
            let (_, v0) = self.points[base];
            let span = period * (i - base) as f64;
            if span >= MIN_SPAN && v1 >= v0 {
                out.push((t1 - now, (v1 - v0) / span));
            }
        }
        out
    }
}

pub fn unit(metric: &str, per_second: bool) -> &str {
    let base = metric.strip_suffix("_total").unwrap_or(metric);
    let base = base.strip_suffix("_per_second").unwrap_or(base);
    let u = match base.rsplit('_').next().unwrap_or("") {
        // a qualifier, not a unit: fall back to the token before it
        "expected" | "count" | "sum" | "info" => base.rsplit('_').nth(1).unwrap_or(""),
        u => u,
    };
    // bytes going somewhere are read in bits, a byte quantity like a memory gauge is not
    if per_second && u == "bytes" {
        "bits"
    } else {
        u
    }
}

pub fn scale(metric: &str, counter: bool) -> f64 {
    match unit(metric, per_second(metric, counter)) {
        "bits" => 8.0,
        _ => 1.0,
    }
}

pub fn per_second(metric: &str, counter: bool) -> bool {
    counter || metric.ends_with("_per_second")
}

pub struct Metric {
    pub counter: bool,
    pub series: BTreeMap<String, Track>,
    pub total: Track,
}

pub struct Store {
    pub metrics: BTreeMap<String, Metric>,
    // points, and the seconds of history they may span
    keep: (usize, f64),
}

impl Store {
    pub fn new(cap: usize, window: f64) -> Self {
        Store {
            metrics: BTreeMap::new(),
            keep: (cap.max(2), window),
        }
    }

    pub fn ingest(&mut self, t: f64, samples: &[Sample], counters: &[String]) {
        let mut touched: BTreeSet<&str> = BTreeSet::new();
        for s in samples {
            let keep = self.keep;
            let metric = self
                .metrics
                .entry(s.metric.clone())
                .or_insert_with(|| Metric {
                    counter: counters.contains(&s.metric) || s.metric.ends_with("_total"),
                    series: BTreeMap::new(),
                    total: Track::default(),
                });
            let scale = scale(&s.metric, metric.counter);
            let track = metric.series.entry(key(&s.labels)).or_default();
            track.labels.clone_from(&s.labels);
            track.push(t, s.value * scale, keep);
            touched.insert(&s.metric);
        }
        for name in touched {
            if let Some(m) = self.metrics.get_mut(name) {
                // the sum of the rates, never the rate of the sum: the phases differ
                let counter = m.counter;
                let sum = m
                    .series
                    .values()
                    .map(|s| s.rate(counter))
                    .filter(|v| v.is_finite())
                    .sum();
                m.total.push(t, sum, self.keep);
            }
        }
    }
}

pub fn fault(metric: &str) -> bool {
    const WORDS: &[&str] = &[
        "bad",
        "fail",
        "failed",
        "err",
        "errs",
        "error",
        "errors",
        "drop",
        "dropped",
        "drops",
        "lost",
        "missing",
        "trunc",
        "truncated",
        "starved",
        "stalled",
        "gap",
        "gaps",
        "no",
        "late",
        "dup",
        "dups",
        "incomplete",
        "resync",
        "resyncs",
        "mismatch",
        "mismatches",
        "rejected",
        "invalid",
        "timeout",
        "timeouts",
        "overflow",
        "discarded",
        "aborted",
        "crc",
    ];
    metric.split('_').any(|w| WORDS.contains(&w))
}

pub fn key(labels: &[(String, String)]) -> String {
    labels
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::fault;

    #[test]
    fn fault_words() {
        assert!(fault("feroce_no_imm_total"));
        // a token that merely starts with the word is not the word
        assert!(!fault("http_request_latency_seconds"));
        assert!(!fault("node_filesystem_nodes_free"));
        assert!(!fault("feroce_wrote_bytes_total"));
    }
}
