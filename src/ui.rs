use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Block, BorderType, Chart, Dataset, GraphType, List, ListItem, Paragraph, Row, Table,
    },
};

use crate::store::Store;
use crate::{App, Focus};

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [head, body, help] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    let [left, right] =
        Layout::horizontal([Constraint::Length(40), Constraint::Min(0)]).areas(body);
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
            None => (format!(" {} up ", t.name), Style::new().green()),
            Some(e) => (format!(" {} DOWN: {} ", t.name, e), Style::new().red()),
        };
        up.push(Span::styled(text, style));
    }
    if up.is_empty() {
        up.push(Span::raw(" waiting for the first poll ").dim());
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
            Span::styled(" mole ", Style::new().cyan().bold()),
            Span::styled(
                format!("{} · last tick {age} ", app.source),
                Style::new().dim(),
            ),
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
            Style::new().green()
        } else {
            Style::new().red().bold()
        };
        out.push(Span::styled(format!(" {base} {have:.0}/{want:.0} "), style));
    }
    if out.is_empty() {
        out.push(Span::raw(" no <metric>_expected gauge to check against ").dim());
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
        .store
        .metrics
        .iter()
        .map(|(name, m)| {
            ListItem::new(Line::from(vec![
                Span::raw(format!("{:<26}", clip(name, 26))),
                Span::raw(format!(" {:>10}", si(m.total.last()))).dim(),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(panel(accent("metrics")).border_style(focus(app, Focus::Metrics)))
        .highlight_style(Style::new().cyan().reversed());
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
    let per = if metric.counter { "/s" } else { "" };
    let unit = format!("{}{per}", unit(name));

    let mut title = vec![
        Span::styled(format!(" {name} "), Style::new().cyan().bold()),
        Span::styled(
            format!("  {} {unit}  ", si(rate)),
            Style::new().yellow().bold(),
        ),
    ];
    if let Some(u) = hint(name, rate) {
        title.push(Span::styled(format!("≡ {u}  "), Style::new().dim()));
    }
    title.push(Span::styled(format!("[{what}] "), Style::new().dim()));

    let dataset = Dataset::default()
        .marker(symbols::Marker::HalfBlock)
        .graph_type(GraphType::Line)
        .style(Style::new().cyan())
        .data(&data);
    frame.render_widget(
        Chart::new(vec![dataset])
            .block(panel(Line::from(title).centered()))
            .x_axis(
                Axis::default()
                    .title(Span::raw("time").dim())
                    .style(Style::new().dark_gray())
                    .bounds([-app.window, 0.0])
                    .labels([
                        tick(format!("-{:.0}s", app.window)),
                        tick(format!("-{:.0}s", app.window / 2.0)),
                        tick("now".to_string()),
                    ]),
            )
            .y_axis(
                Axis::default()
                    .title(Span::raw(unit).dim())
                    .style(Style::new().dark_gray())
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
                Style::new().red()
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
                format!("rate {}/s", unit(name)),
                format!("total {}", unit(name)),
            ]
        } else {
            vec!["labels".to_string(), unit(name).to_string(), String::new()]
        })
        .dim(),
    )
    .row_highlight_style(Style::new().cyan().reversed())
    .block(
        panel(accent(&format!("{} series of {name}", metric.series.len())))
            .border_style(focus(app, Focus::Series)),
    );
    frame.render_stateful_widget(table, area, &mut app.series_state);
}

fn panel(title: Line<'static>) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title)
}

fn accent(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {title} "),
        Style::new().cyan().bold(),
    ))
}

fn tick(s: String) -> Span<'static> {
    Span::styled(s, Style::new().bold())
}

fn keys() -> Line<'static> {
    let mut out = Vec::new();
    for (k, what) in [
        ("q", "quit"),
        ("tab", "pane"),
        ("up/down", "select"),
        ("enter", "pin a series"),
        ("esc", "the total"),
    ] {
        out.push(Span::styled(
            format!(" {k} "),
            Style::new().black().on_dark_gray(),
        ));
        out.push(Span::styled(format!(" {what}   "), Style::new().dim()));
    }
    Line::from(out)
}

fn focus(app: &App, pane: Focus) -> Style {
    if app.focus == pane {
        Style::new().cyan()
    } else {
        Style::new().dim()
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
    let (div, unit) = if a >= 1e9 {
        (1e9, "G")
    } else if a >= 1e6 {
        (1e6, "M")
    } else if a >= 1e3 {
        (1e3, "k")
    } else {
        return format!("{v:.0}");
    };
    format!("{:.2}{unit}", v / div)
}

// prometheus convention: a metric name ends in its base unit, before any _total
fn unit(metric: &str) -> &str {
    let base = metric.strip_suffix("_total").unwrap_or(metric);
    match base.rsplit('_').next().unwrap_or("") {
        // a qualifier, not a unit: fall back to the token before it
        "expected" | "count" | "sum" | "info" => base.rsplit('_').nth(1).unwrap_or(""),
        u => u,
    }
}

// two naming conventions worth reading in their own unit
fn hint(metric: &str, rate: f64) -> Option<String> {
    if metric.contains("bytes") {
        return Some(format!("{:.2} Gbit/s", rate * 8.0 / 1e9));
    }
    if metric.contains("_ns") {
        return Some(format!("{:.1}% busy", rate / 1e7));
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_name_carries_its_own_unit() {
        for (metric, want) in [
            ("feroce_bytes_total", "bytes"),
            ("feroce_messages_total", "messages"),
            ("feroce_streams", "streams"),
            ("feroce_streams_expected", "streams"),
            ("feroce_gpu_ns_total", "ns"),
            ("up", "up"),
        ] {
            assert_eq!(super::unit(metric), want, "{metric}");
        }
    }
}
