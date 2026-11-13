mod group;
mod http;
mod parse;
mod source;
mod store;
mod ui;

use std::error::Error;
use std::io::{Stdout, stdout};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Parser;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::widgets::{ListState, TableState};
use ratatui::{Terminal, backend::CrosstermBackend};

use group::Grouping;
use source::{Poll, Source, Target};
use store::{Metric, Store, Track};

#[derive(Parser)]
#[command(name = "mole", version, about)]
struct Args {
    /// Exporter to scrape, host:port. Repeat for several
    #[arg(long, value_name = "HOST:PORT")]
    target: Vec<String>,
    /// Path to scrape on each target
    #[arg(long, value_name = "PATH", default_value = "/metrics")]
    path: String,
    /// Query a Prometheus server instead of scraping, e.g. http://localhost:9090
    #[arg(long, value_name = "URL", conflicts_with = "target")]
    prometheus: Option<String>,
    /// Series selector for --prometheus, e.g. {__name__=~"feroce_.*"}
    #[arg(long, value_name = "SELECTOR")]
    select: Option<String>,
    /// Seconds between polls
    #[arg(long, value_name = "S", default_value_t = 0.25)]
    interval: f64,
    /// Seconds the chart spans, and of history kept
    #[arg(long, value_name = "S", default_value_t = 60.0)]
    window: f64,
}

impl Args {
    fn source(&self) -> Result<(Source, String), String> {
        if let Some(url) = &self.prometheus {
            let select = self
                .select
                .clone()
                .ok_or("--select is required with --prometheus")?;
            return Ok((
                Source::Prom {
                    url: url.clone(),
                    select: select.clone(),
                },
                format!("{select} · "),
            ));
        }
        if self.target.is_empty() {
            return Err(
                "give --target <host:port>, or --prometheus <url> --select <selector>".into(),
            );
        }
        Ok((
            Source::Scrape {
                targets: self.target.clone(),
                path: self.path.clone(),
                seen: Default::default(),
            },
            String::new(),
        ))
    }
}

#[derive(PartialEq, Clone, Copy)]
pub enum Prompt {
    None,
    Filter,
    Group,
}

#[derive(PartialEq, Clone, Copy)]
pub enum Focus {
    Metrics,
    Series,
}

pub struct App {
    store: Store,
    targets: Vec<Target>,
    source: String,
    window: f64,
    now: f64,
    last_poll: Option<f64>,
    focus: Focus,
    metric_state: ListState,
    series_state: TableState,
    pinned: bool,
    filter: String,
    spec: String,
    group: Result<Option<Grouping>, String>,
    prompt: Prompt,
    cursor: usize,
}

impl App {
    fn new(source: String, window: f64, cap: usize) -> Self {
        App {
            store: Store::new(cap, window),
            targets: Vec::new(),
            source,
            window,
            now: unix_now(),
            last_poll: None,
            focus: Focus::Metrics,
            metric_state: ListState::default(),
            series_state: TableState::default(),
            pinned: false,
            filter: String::new(),
            spec: String::new(),
            group: Ok(None),
            prompt: Prompt::None,
            cursor: 0,
        }
    }

    // every pane is indexed on this list
    fn visible(&self) -> impl Iterator<Item = (&String, &Metric)> {
        let needle = self.filter.to_lowercase();
        self.store
            .metrics
            .iter()
            .filter(move |(name, _)| needle.is_empty() || name.to_lowercase().contains(&needle))
    }

    fn metric(&self) -> Option<(&String, &Metric)> {
        self.visible().nth(self.metric_state.selected()?)
    }

    fn reselect(&mut self) {
        let any = self.visible().next().is_some();
        self.metric_state.select(any.then_some(0));
        self.series_state.select(Some(0));
        self.pinned = false;
    }

    pub fn group(&self) -> Option<&Grouping> {
        self.group.as_ref().ok()?.as_ref()
    }

    fn pinned_track(&self) -> Option<&Track> {
        if !self.pinned {
            return None;
        }
        let (_, metric) = self.metric()?;
        metric.series.values().nth(self.series_state.selected()?)
    }

    fn apply(&mut self, poll: Poll) {
        if !poll.targets.is_empty() {
            self.targets = poll.targets;
        }
        for (t, samples) in &poll.frames {
            if samples.is_empty() {
                continue;
            }
            self.store.ingest(*t, samples, &poll.counters);
            // the age of the newest sample, not of the newest attempt
            self.last_poll = Some(*t);
        }
        if self.metric_state.selected().is_none() && self.visible().next().is_some() {
            self.metric_state.select(Some(0));
        }
        if self.series_state.selected().is_none() {
            self.series_state.select(Some(0));
        }
    }

    fn key(&mut self, k: KeyEvent) -> bool {
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if self.prompt != Prompt::None {
            let group = self.prompt == Prompt::Group;
            let mut at = self.cursor;
            let text = if group {
                &mut self.spec
            } else {
                &mut self.filter
            };
            at = at.min(text.len());
            match k.code {
                KeyCode::Esc => {
                    text.clear();
                    at = 0;
                    self.prompt = Prompt::None;
                }
                KeyCode::Enter => self.prompt = Prompt::None,
                KeyCode::Backspace => {
                    if let Some(c) = text[..at].chars().next_back() {
                        at -= c.len_utf8();
                        text.remove(at);
                    }
                }
                KeyCode::Delete => {
                    if at < text.len() {
                        text.remove(at);
                    }
                }
                KeyCode::Left => at -= text[..at].chars().next_back().map_or(0, char::len_utf8),
                KeyCode::Right => at += text[at..].chars().next().map_or(0, char::len_utf8),
                KeyCode::Home => at = 0,
                KeyCode::End => at = text.len(),
                KeyCode::Char(c) => {
                    text.insert(at, c);
                    at += c.len_utf8();
                }
                _ => return false,
            }
            self.cursor = at;
            if group {
                self.group = Grouping::parse(&self.spec);
                self.pinned = false;
            } else {
                self.reselect();
            }
            return false;
        }
        match k.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('/') => {
                self.prompt = Prompt::Filter;
                self.cursor = self.filter.len();
            }
            KeyCode::Char('g') => {
                self.prompt = Prompt::Group;
                self.cursor = self.spec.len();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Metrics => Focus::Series,
                    Focus::Series => Focus::Metrics,
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Enter => self.pinned = self.focus == Focus::Series,
            KeyCode::Esc => {
                self.pinned = false;
                self.spec.clear();
                self.group = Ok(None);
            }
            _ => {}
        }
        false
    }

    fn step(&mut self, delta: isize) {
        let len = match self.focus {
            Focus::Metrics => self.visible().count(),
            Focus::Series => self.metric().map_or(0, |(_, m)| m.series.len()),
        };
        if len == 0 {
            return;
        }
        let current = match self.focus {
            Focus::Metrics => self.metric_state.selected(),
            Focus::Series => self.series_state.selected(),
        };
        let next = (current.unwrap_or(0) as isize + delta).rem_euclid(len as isize) as usize;
        match self.focus {
            Focus::Metrics => {
                self.metric_state.select(Some(next));
                self.series_state.select(Some(0));
                self.pinned = false;
            }
            Focus::Series => self.series_state.select(Some(next)),
        }
    }
}

// the low bits of the clock, randomness enough to spread a poll
fn jitter() -> f64 {
    f64::from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            % 1000,
    ) / 1000.0
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    let (mut source, label) = args.source()?;
    let window = args.window;
    let interval = args.interval.max(0.1);

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut since = None;
        loop {
            let now = unix_now();
            let poll = source.poll(now, since, window);
            if poll.frames.iter().any(|(_, s)| !s.is_empty()) {
                since = Some(now);
            }
            if tx.send(poll).is_err() {
                return;
            }
            // an even poll locks onto the exporter's tick and repeats one phase error
            thread::sleep(Duration::from_secs_f64(interval * (0.75 + 0.5 * jitter())));
        }
    });

    let mut app = App::new(label, window, (window / interval).ceil() as usize);
    let mut terminal = setup()?;
    let outcome = run(&mut terminal, &mut app, &rx);
    restore();
    outcome
}

fn run(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    rx: &Receiver<Poll>,
) -> Result<(), Box<dyn Error>> {
    loop {
        while let Ok(poll) = rx.try_recv() {
            app.apply(poll);
        }
        app.now = unix_now();
        terminal.draw(|frame| ui::draw(frame, app))?;

        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && key.kind != KeyEventKind::Release
            && app.key(key)
        {
            return Ok(());
        }
    }
}

fn setup() -> Result<Terminal<CrosstermBackend<Stdout>>, Box<dyn Error>> {
    enable_raw_mode()?;
    ratatui::crossterm::execute!(stdout(), EnterAlternateScreen)?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        hook(info);
    }));
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    terminal.clear()?;
    Ok(terminal)
}

fn restore() {
    let _ = ratatui::crossterm::execute!(stdout(), LeaveAlternateScreen);
    let _ = disable_raw_mode();
}
