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

use crate::store::Store;
use crate::{App, Focus};

// dracula
const BG: Color = Color::Rgb(0x28, 0x2a, 0x36);
const FG: Color = Color::Rgb(0xf8, 0xf8, 0xf2);
const LINE: Color = Color::Rgb(0x44, 0x47, 0x5a);
const MUTED: Color = Color::Rgb(0x62, 0x72, 0xa4);
const CYAN: Color = Color::Rgb(0x8b, 0xe9, 0xfd);
const PURPLE: Color = Color::Rgb(0xbd, 0x93, 0xf9);
const GREEN: Color = Color::Rgb(0x50, 0xfa, 0x7b);
const RED: Color = Color::Rgb(0xff, 0x55, 0x55);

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
            ListItem::new(Line::from(vec![
                Span::raw(format!("{:<34}", clip(name, 34))),
                Span::styled(format!(" {:>10}", si(m.total.last())), muted()),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(panel(search(app)).border_style(focus(app, Focus::Metrics)))
        .highlight_style(Style::new().bg(LINE).fg(FG));
    frame.render_stateful_widget(list, area, &mut app.metric_state);
}

fn chart(frame: &mut Frame, area: Rect, app: &App) {
    let Some((name, metric)) = app.metric() else {
        frame.render_widget(panel(accent("no data yet")), area);
        return;
    };
    let pinned = app.pinned_track();
    let what = match pinned {
        Some(t) => clip(&crate::store::key(&t.labels), 30),
        None => format!("total of {} series", metric.series.len()),
    };
    let track = pinned.unwrap_or(&metric.total);
    // the total is already a rate, a single series is still a raw counter
    let data = track.curve(pinned.is_some() && metric.counter, app.now);
    let top = data.iter().map(|&(_, v)| v).fold(1e-9f64, f64::max);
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
    title.push(Span::styled(format!("[{what}] "), muted()));

    let dataset = Dataset::default()
        .marker(symbols::Marker::HalfBlock)
        .graph_type(GraphType::Line)
        .style(Style::new().fg(CYAN))
        .data(&data);
    frame.render_widget(
        Chart::new(vec![dataset])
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
    let rows: Vec<Row> = metric
        .series
        .values()
        .map(|t| {
            let rate = t.rate(counter);
            let quiet = counter && rate == 0.0;
            let labels = t
                .labels
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("  ");
            // a gauge's rate is its value, so the counter column stays empty
            let total = if counter { si(t.last()) } else { String::new() };
            Row::new(vec![clip(&labels, 120), si(rate), total]).style(if quiet {
                Style::new().fg(RED)
            } else {
                Style::new()
            })
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Min(20),
            Constraint::Length(12),
            Constraint::Length(12),
        ],
    )
    .header(
        Row::new(if counter {
            vec![
                "labels".to_string(),
                format!("rate {}", unit_label(name, true)),
                format!("total {}", unit(name)),
            ]
        } else {
            vec!["labels".to_string(), unit_label(name, false), String::new()]
        })
        .style(muted()),
    )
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
    match (app.typing, app.filter.as_str()) {
        (false, "") => accent("metrics"),
        (false, f) => accent(&format!("metrics /{f}")),
        (true, f) => accent(&format!("metrics /{f}\u{2588}")),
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
    let (div, prefix) = if a >= 1e9 {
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

// the last word of a name: by convention the unit (_bytes, _seconds) or what is
// counted (_requests_total). A name that follows no convention reads as itself.
fn unit(metric: &str) -> &str {
    let base = metric.strip_suffix("_total").unwrap_or(metric);
    let base = base.strip_suffix("_per_second").unwrap_or(base);
    match base.rsplit('_').next().unwrap_or("") {
        // a qualifier, not a unit: fall back to the token before it
        "expected" | "count" | "sum" | "info" => base.rsplit('_').nth(1).unwrap_or(""),
        u => u,
    }
}

// a counter is drawn as a rate, and so is a gauge the exporter already divided
fn per_second(metric: &str, counter: bool) -> bool {
    counter || metric.ends_with("_per_second")
}

fn unit_label(metric: &str, counter: bool) -> String {
    let per = if per_second(metric, counter) {
        "/s"
    } else {
        ""
    };
    format!("{}{per}", unit(metric))
}

// a counter's rate read a second way: bytes on the wire, seconds spent as a duty cycle
fn hint(metric: &str, per_second: bool, rate: f64) -> Option<String> {
    if !per_second {
        return None;
    }
    match unit(metric) {
        "bytes" => Some(format!("{:.2} Gbit/s", rate * 8.0 / 1e9)),
        "seconds" => Some(format!("{:.1}% busy", rate * 100.0)),
        "ns" => Some(format!("{:.1}% busy", rate / 1e7)),
        _ => None,
    }
}
