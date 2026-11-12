use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::parse::Sample;

// a scrape can land inside the exporter's tick and see no change, so look this far back
const RATE_WINDOW: f64 = 4.0;
// and never over less than this, or a whole tick divides by a fraction of a second
const MIN_SPAN: f64 = 1.0;

#[derive(Default)]
pub struct Track {
    pub labels: Vec<(String, String)>,
    pub points: VecDeque<(f64, f64)>,
    primed: bool,
}

impl Track {
    fn push(&mut self, t: f64, v: f64, keep: (usize, f64)) {
        // a re-query overlaps what we already have
        if self.points.back().is_some_and(|&(last, _)| t <= last) {
            return;
        }
        // the first body was published at an unknown moment inside its tick, so it dates nothing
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
        self.points.back().map_or(f64::NAN, |&(_, v)| v)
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
        let (t0, v0) = self
            .points
            .iter()
            .rev()
            .find(|&&(t, _)| t1 - t >= RATE_WINDOW)
            .copied()
            .unwrap_or(self.points[0]);
        // a restarted exporter counts from zero again
        if t1 - t0 < MIN_SPAN || v1 < v0 {
            return 0.0;
        }
        (v1 - v0) / (t1 - t0)
    }

    pub fn curve(&self, counter: bool, now: f64) -> Vec<(f64, f64)> {
        if !counter {
            return self.points.iter().map(|&(t, v)| (t - now, v)).collect();
        }
        let mut out = Vec::with_capacity(self.points.len());
        let mut base = 0;
        for i in 1..self.points.len() {
            let (t1, v1) = self.points[i];
            while base + 1 < i && t1 - self.points[base + 1].0 >= RATE_WINDOW {
                base += 1;
            }
            let (t0, v0) = self.points[base];
            if t1 - t0 >= MIN_SPAN && v1 >= v0 {
                out.push((t1 - now, (v1 - v0) / (t1 - t0)));
            }
        }
        out
    }
}

// the last word of a name: by convention the unit (_bytes, _seconds) or what is
// counted (_requests_total). A name that follows no convention reads as itself.
pub fn unit(metric: &str, per_second: bool) -> &str {
    let base = metric.strip_suffix("_total").unwrap_or(metric);
    let base = base.strip_suffix("_per_second").unwrap_or(base);
    let u = match base.rsplit('_').next().unwrap_or("") {
        // a qualifier, not a unit: fall back to the token before it
        "expected" | "count" | "sum" | "info" => base.rsplit('_').nth(1).unwrap_or(""),
        u => u,
    };
    // bytes going somewhere are read in bits; a byte quantity like a memory gauge is not
    if per_second && u == "bytes" {
        "bits"
    } else {
        u
    }
}

// a byte counter is kept in bits, the unit its rate reads in
pub fn scale(metric: &str, counter: bool) -> f64 {
    match unit(metric, per_second(metric, counter)) {
        "bits" => 8.0,
        _ => 1.0,
    }
}

// a counter is drawn as a rate, and so is a gauge the exporter already divided
pub fn per_second(metric: &str, counter: bool) -> bool {
    counter || metric.ends_with("_per_second")
}

pub struct Metric {
    pub counter: bool,
    pub series: BTreeMap<String, Track>,
    // already the displayed quantity: a rate for counters, the value for gauges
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

pub fn key(labels: &[(String, String)]) -> String {
    labels
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(" ")
}
