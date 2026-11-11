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

    // a counter is drawn as its per-second change, a gauge as itself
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

    // one tick: every series of every metric, plus the sum the overview draws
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
            let track = metric.series.entry(key(&s.labels)).or_default();
            track.labels.clone_from(&s.labels);
            track.push(t, s.value, keep);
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

#[cfg(test)]
mod tests {
    use super::*;

    // the first sample of a series only primes it, so every case starts a tick earlier
    fn prime(store: &mut Store, streams: &[&str]) {
        let first: Vec<Sample> = streams.iter().map(|s| sample("m_total", s, 0.0)).collect();
        store.ingest(99.0, &first, &[]);
    }

    fn sample(metric: &str, stream: &str, value: f64) -> Sample {
        Sample {
            metric: metric.into(),
            labels: vec![("stream".into(), stream.into())],
            value,
        }
    }

    #[test]
    fn two_streams_keep_their_own_counters_and_the_total_is_their_sum() {
        let mut store = Store::new(10, 300.0);
        prime(&mut store, &["0", "1"]);
        store.ingest(
            100.0,
            &[sample("m_total", "0", 10.0), sample("m_total", "1", 20.0)],
            &[],
        );
        store.ingest(
            102.0,
            &[sample("m_total", "0", 30.0), sample("m_total", "1", 20.0)],
            &[],
        );

        let m = &store.metrics["m_total"];
        assert!(m.counter, "a _total name is a counter without a TYPE line");
        assert_eq!(m.series["stream=0"].rate(true), 10.0);
        assert_eq!(
            m.series["stream=1"].rate(true),
            0.0,
            "a stalled stream reads zero"
        );
        assert_eq!(m.total.last(), 10.0, "the sum of the two streams' rates");
        // the total is already a rate, so it is drawn as it stands
        assert_eq!(m.total.curve(false, 102.0), [(-2.0, 0.0), (0.0, 10.0)]);
    }

    #[test]
    fn a_frame_missing_one_stream_cannot_make_the_total_jump() {
        let mut store = Store::new(10, 300.0);
        prime(&mut store, &["0", "1"]);
        store.ingest(
            100.0,
            &[sample("m_total", "0", 10.0), sample("m_total", "1", 20.0)],
            &[],
        );
        // the other exporter had nothing new, so this frame carries one stream
        store.ingest(101.0, &[sample("m_total", "0", 15.0)], &[]);
        // stream 0 gained 5 in a second, stream 1 said nothing, so the total is 5
        assert_eq!(store.metrics["m_total"].total.last(), 5.0);
    }

    #[test]
    fn a_scrape_inside_the_exporters_own_tick_does_not_read_as_a_stall() {
        let mut store = Store::new(10, 300.0);
        prime(&mut store, &["0"]);
        store.ingest(100.0, &[sample("m_total", "0", 0.0)], &[]);
        store.ingest(101.0, &[sample("m_total", "0", 100.0)], &[]);
        // the exporter had not updated yet, so the counter repeats
        store.ingest(102.0, &[sample("m_total", "0", 100.0)], &[]);
        assert_eq!(store.metrics["m_total"].series["stream=0"].rate(true), 50.0);
    }

    #[test]
    fn a_restart_and_a_repeated_timestamp_are_both_ignored() {
        let mut store = Store::new(10, 300.0);
        prime(&mut store, &["0"]);
        store.ingest(100.0, &[sample("m_total", "0", 50.0)], &[]);
        store.ingest(100.0, &[sample("m_total", "0", 99.0)], &[]);
        assert_eq!(store.metrics["m_total"].series["stream=0"].points.len(), 1);
        store.ingest(101.0, &[sample("m_total", "0", 1.0)], &[]);
        assert_eq!(store.metrics["m_total"].series["stream=0"].rate(true), 0.0);
    }
}
