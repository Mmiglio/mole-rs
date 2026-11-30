use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Block, BorderType, Chart, Dataset, GraphType, List, ListItem, Paragraph, Row, Table,
    },
};

use std::collections::BTreeMap;

use crate::group::Grouping;
use crate::store::{Metric, Store, fault, per_second, scale, unit};
use crate::{App, Focus, Prompt};

// dracula
const BG: Color = Color::Rgb(0x28, 0x2a, 0x36);
const FG: Color = Color::Rgb(0xf8, 0xf8, 0xf2);
const LINE: Color = Color::Rgb(0x44, 0x47, 0x5a);
const MUTED: Color = Color::Rgb(0x62, 0x72, 0xa4);
const CYAN: Color = Color::Rgb(0x8b, 0xe9, 0xfd);
const PURPLE: Color = Color::Rgb(0xbd, 0x93, 0xf9);
const GREEN: Color = Color::Rgb(0x50, 0xfa, 0x7b);
const RED: Color = Color::Rgb(0xff, 0x55, 0x55);
const ORANGE: Color = Color::Rgb(0xff, 0xb8, 0x6c);
const PINK: Color = Color::Rgb(0xff, 0x79, 0xc6);
const YELLOW: Color = Color::Rgb(0xf1, 0xfa, 0x8c);

const WHEEL: &[Color] = &[CYAN, PINK, GREEN, ORANGE, PURPLE, YELLOW];

fn muted() -> Style {
    Style::new().fg(MUTED)
}

fn border() -> Style {
    Style::new().fg(LINE)
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [head, body, help] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    frame.render_widget(Block::new().style(Style::new().bg(BG).fg(FG)), frame.area());
    let [left, right] =
        Layout::horizontal([Constraint::Length(48), Constraint::Min(0)]).areas(body);
    let [top, bottom] =
        Layout::vertical([Constraint::Percentage(55), Constraint::Min(0)]).areas(right);

    header(frame, head, app);
    metrics(frame, left, app);
    chart(frame, top, app);
    series(frame, bottom, app);
    frame.render_widget(Paragraph::new(keys()), help);
}

fn header(frame: &mut Frame, area: Rect, app: &App) {
    let mut up = Vec::new();
    for t in &app.targets {
        let (text, style) = match &t.error {
            None => (format!(" {} up ", t.name), Style::new().fg(GREEN)),
            Some(e) => (format!(" {} DOWN: {} ", t.name, e), Style::new().fg(RED)),
        };
        up.push(Span::styled(text, style));
    }
    if up.is_empty() {
        up.push(Span::styled(" waiting for the first poll ", muted()));
    }
    let age = match app.last_poll {
        Some(t) => format!("{:.1}s ago", app.now - t),
        None => "never".into(),
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(up),
            Line::from(status(
                &app.store,
                app.targets.iter().all(|t| t.error.is_none()),
            )),
        ])
        .block(panel(Line::from(vec![
            Span::styled(" mole ", Style::new().fg(PURPLE).bold()),
            Span::styled(format!("· {}last tick {age} ", app.source), muted()),
        ]))),
        area,
    );
}

// a gauge X paired with X_expected is a health light, whatever the exporter
fn status(store: &Store, reachable: bool) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for (name, want) in &store.metrics {
        let Some(base) = name.strip_suffix("_expected") else {
            continue;
        };
        let Some(have) = store.metrics.get(base) else {
            continue;
        };
        let (have, want) = (have.total.last(), want.total.last());
        // a target we cannot reach is not a healthy one, whatever it last said
        let ok = reachable && want > 0.0 && have >= want;
        let style = if ok {
            Style::new().fg(GREEN)
        } else {
            Style::new().fg(RED).bold()
        };
        out.push(Span::styled(format!(" {base} {have:.0}/{want:.0} "), style));
    }
    if out.is_empty() {
        out.push(Span::styled(
            " no <metric>_expected gauge to check against ",
            muted(),
        ));
    }
    out.push(Span::raw(format!(
        " | {} metrics, {} series ",
        store.metrics.len(),
        store
            .metrics
            .values()
            .map(|m| m.series.len())
            .sum::<usize>()
    )));
    out
}

fn metrics(frame: &mut Frame, area: Rect, app: &mut App) {
    let items: Vec<ListItem> = app
        .visible()
        .map(|(name, m)| {
            let value = match (fault(name), m.total.last() > 0.0) {
                (true, true) => Style::new().fg(RED).bold(),
                (true, false) if m.series.values().any(|t| t.last() > 0.0) => {
                    Style::new().fg(ORANGE)
                }
                _ => muted(),
            };
            ListItem::new(Line::from(vec![
                Span::raw(format!("{:<34}", clip(name, 34))),
                Span::styled(format!(" {:>10}", si(m.total.last())), value),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(panel(search(app)).border_style(focus(app, Focus::Metrics)))
        .highlight_style(Style::new().bg(LINE).fg(FG));
    frame.render_stateful_widget(list, area, &mut app.metric_state);
}

fn sum_curves(curves: &[Vec<(f64, f64)>]) -> Vec<(f64, f64)> {
    let mut acc: BTreeMap<i64, f64> = BTreeMap::new();
    for curve in curves {
        for &(t, v) in curve {
            *acc.entry((t * 1000.0) as i64).or_default() += v;
        }
    }
    acc.into_iter()
        .map(|(ms, v)| (ms as f64 / 1000.0, v))
        .collect()
}

fn grouped(metric: &Metric, group: &Grouping, now: f64) -> Vec<(String, Vec<(f64, f64)>)> {
    let mut by_value: BTreeMap<String, Vec<Vec<(f64, f64)>>> = BTreeMap::new();
    for track in metric.series.values() {
        let Some(value) = group.value(&track.labels) else {
            continue;
        };
        by_value
            .entry(value)
            .or_default()
            .push(track.curve(metric.counter, now));
    }
    by_value
        .into_iter()
        .map(|(value, curves)| (value, sum_curves(&curves)))
        .collect()
}

fn chart(frame: &mut Frame, area: Rect, app: &App) {
    let Some((name, metric)) = app.metric() else {
        frame.render_widget(panel(accent("no data yet")), area);
        return;
    };
    let pinned = app.pinned_track();
    let groups = match app.group() {
        Some(group) => grouped(metric, group, app.now),
        None => Vec::new(),
    };
    let what = match (app.group(), pinned) {
        (Some(group), _) => format!("by {}, {} of them", group.spec.trim(), groups.len()),
        (None, Some(t)) => clip(&crate::store::key(&t.labels), 30),
        (None, None) => format!("total of {} series", metric.series.len()),
    };
    let track = pinned.unwrap_or(&metric.total);
    // the total is already a rate, a single series is still a raw counter
    let data = track.curve(pinned.is_some() && metric.counter, app.now);
    // the total is not drawn when the chart is grouped, so it must not set the scale
    let drawn: Vec<&(f64, f64)> = if groups.is_empty() {
        data.iter().collect()
    } else {
        groups.iter().flat_map(|(_, c)| c.iter()).collect()
    };
    let top = drawn.iter().map(|&&(_, v)| v).fold(1e-9f64, f64::max);
    let rate = match pinned {
        Some(t) => t.rate(metric.counter),
        None => track.last(),
    };
    let unit = unit_label(name, metric.counter);

    let mut title = vec![
        Span::styled(format!(" {name} "), Style::new().fg(PURPLE).bold()),
        Span::styled(
            format!("  {} {unit}  ", si(rate)),
            Style::new().fg(CYAN).bold(),
        ),
    ];
    if let Some(u) = hint(name, per_second(name, metric.counter), rate) {
        title.push(Span::styled(format!("≡ {u}  "), muted()));
    }
    match (app.prompt == Prompt::Group, &app.group) {
        (true, _) => {
            title.push(accent(&format!("group: {}", caret(&app.spec, app.cursor))).spans[0].clone())
        }
        (false, Err(e)) => title.push(Span::styled(format!("[{e}] "), Style::new().fg(RED))),
        (false, Ok(_)) => title.push(Span::styled(format!("[{what}] "), muted())),
    }

    fn line<'a>(name: String, color: Color, data: &'a [(f64, f64)]) -> Dataset<'a> {
        Dataset::default()
            .name(name)
            .marker(symbols::Marker::HalfBlock)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(color))
            .data(data)
    }
    let datasets: Vec<Dataset> = if groups.is_empty() {
        vec![line(String::new(), CYAN, &data)]
    } else {
        groups
            .iter()
            .enumerate()
            .map(|(i, (value, curve))| line(value.clone(), WHEEL[i % WHEEL.len()], curve))
            .collect()
    };
    frame.render_widget(
        Chart::new(datasets)
            // the default hides a legend taller than a quarter of the chart
            .hidden_legend_constraints((Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)))
            .style(Style::new().bg(BG))
            .block(panel(Line::from(title).centered()))
            .x_axis(
                Axis::default()
                    .title(Span::styled("time", muted()))
                    .style(muted())
                    .bounds([-app.window, 0.0])
                    .labels([
                        tick(format!("-{:.0}s", app.window)),
                        tick(format!("-{:.0}s", app.window / 2.0)),
                        tick("now".to_string()),
                    ]),
            )
            .y_axis(
                Axis::default()
                    .title(Span::styled(unit, muted()))
                    .style(muted())
                    .bounds([0.0, top * 1.1])
                    .labels([tick("0".to_string()), tick(si(top / 2.0)), tick(si(top))]),
            ),
        area,
    );
}

fn series(frame: &mut Frame, area: Rect, app: &mut App) {
    let Some((name, metric)) = app.metric() else {
        return;
    };
    let counter = metric.counter;
    let bad = fault(name);
    let mut pads: Vec<usize> = Vec::new();
    for track in metric.series.values() {
        for (i, (k, v)) in track.labels.iter().enumerate() {
            let width = k.chars().count() + v.chars().count() + 1;
            match pads.get_mut(i) {
                Some(pad) => *pad = (*pad).max(width),
                None => pads.push(width),
            }
        }
    }
    let rows: Vec<Row> = metric
        .series
        .values()
        .map(|t| {
            let rate = t.rate(counter);
            let quiet = counter && rate == 0.0;
            let style = match (bad, rate > 0.0, t.last() > 0.0) {
                (true, true, _) => Style::new().fg(RED).bold(),
                // quiet now, but it fired earlier in the run
                (true, false, true) => Style::new().fg(ORANGE),
                (true, false, false) => Style::new().fg(GREEN),
                (false, false, _) if quiet => Style::new().fg(RED),
                _ => Style::new(),
            };
            let labels = t
                .labels
                .iter()
                .enumerate()
                .map(|(i, (k, v))| format!("{:width$}", format!("{k}={v}"), width = pads[i]))
                .collect::<Vec<_>>()
                .join("  ");
            let labels = labels.trim_end().to_string();
            // a gauge's rate is its value, so the counter column stays empty
            let total = if counter {
                si(t.last() / scale(name, counter))
            } else {
                String::new()
            };
            Row::new(vec![clip(&labels, 120), si(rate), total]).style(style)
        })
        .collect();
    let head = if counter {
        vec![
            "labels".to_string(),
            format!("rate {}", unit_label(name, true)),
            format!("total {}", unit(name, false)),
        ]
    } else {
        vec!["labels".to_string(), unit_label(name, false), String::new()]
    };
    let column = |s: &String| Constraint::Length(s.len().max(10) as u16);
    let widths = [Constraint::Min(20), column(&head[1]), column(&head[2])];
    let table = Table::new(rows, widths)
        .header(Row::new(head).style(muted()))
        .row_highlight_style(Style::new().bg(LINE).fg(FG))
        .block(
            panel(accent(&format!("{} series of {name}", metric.series.len())))
                .border_style(focus(app, Focus::Series)),
        );
    frame.render_stateful_widget(table, area, &mut app.series_state);
}

fn panel(title: Line<'static>) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border())
        .title(title)
}

fn search(app: &App) -> Line<'static> {
    match (app.prompt == Prompt::Filter, app.filter.as_str()) {
        (false, "") => accent("metrics"),
        (false, f) => accent(&format!("metrics /{f}")),
        (true, f) => accent(&format!("metrics /{}", caret(f, app.cursor))),
    }
}

// the block sits between two characters, so it hides neither
fn caret(text: &str, at: usize) -> String {
    match text.split_at_checked(at) {
        Some((a, b)) => format!("{a}\u{2588}{b}"),
        None => format!("{text}\u{2588}"),
    }
}

fn accent(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {title} "),
        Style::new().fg(PURPLE).bold(),
    ))
}

fn tick(s: String) -> Span<'static> {
    Span::styled(s, Style::new().bold())
}

fn keys() -> Line<'static> {
    let mut out = Vec::new();
    for (k, what) in [
        ("q", "quit"),
        ("/", "filter"),
        ("tab", "pane"),
        ("up/down", "select"),
        ("g", "group by labels"),
        ("enter", "pin a series"),
        ("esc", "the total"),
    ] {
        out.push(Span::styled(format!(" {k} "), Style::new().fg(FG).bg(LINE)));
        out.push(Span::styled(format!(" {what}   "), muted()));
    }
    Line::from(out)
}

fn focus(app: &App, pane: Focus) -> Style {
    if app.focus == pane {
        Style::new().fg(PURPLE)
    } else {
        border()
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    s.chars().take(n - 1).chain("…".chars()).collect()
}

pub fn si(v: f64) -> String {
    let a = v.abs();
    // zero, NaN and infinity print as themselves
    if !a.is_normal() {
        return format!("{v:.0}");
    }
    let (div, prefix) = if a >= 1e12 {
        (1e12, "T")
    } else if a >= 1e9 {
        (1e9, "G")
    } else if a >= 1e6 {
        (1e6, "M")
    } else if a >= 1e3 {
        (1e3, "k")
    } else if a >= 1.0 {
        return format!("{v:.0}");
    } else if a >= 1e-3 {
        (1e-3, "m")
    } else if a >= 1e-6 {
        (1e-6, "µ")
    } else {
        (1e-9, "n")
    };
    format!("{:.2}{prefix}", v / div)
}

fn unit_label(metric: &str, counter: bool) -> String {
    let per = if per_second(metric, counter) {
        "/s"
    } else {
        ""
    };
    format!("{}{per}", unit(metric, per_second(metric, counter)))
}

fn hint(metric: &str, per_second: bool, rate: f64) -> Option<String> {
    if !per_second {
        return None;
    }
    match unit(metric, per_second) {
        "bits" => Some(format!("{}B/s", si(rate / 8.0))),
        "seconds" => Some(format!("{:.1}% busy", rate * 100.0)),
        "ns" => Some(format!("{:.1}% busy", rate / 1e7)),
        _ => None,
    }
}
