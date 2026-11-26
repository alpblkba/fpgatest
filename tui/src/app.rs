use crate::run::{self, Report, Run};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Panel {
    Events,
    Details,
    Resources,
    Timing,
    Artifacts,
    Logs,
    Reports,
    Runs,
}
impl Panel {
    pub const ALL: [Panel; 8] = [
        Panel::Events,
        Panel::Details,
        Panel::Resources,
        Panel::Timing,
        Panel::Artifacts,
        Panel::Logs,
        Panel::Reports,
        Panel::Runs,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Panel::Events => "Events",
            Panel::Details => "Event details",
            Panel::Resources => "Resources",
            Panel::Timing => "Timing",
            Panel::Artifacts => "Artifacts",
            Panel::Logs => "Logs",
            Panel::Reports => "Reports",
            Panel::Runs => "Run browser",
        }
    }
    fn next(self, backwards: bool) -> Self {
        let i = Self::ALL.iter().position(|p| *p == self).unwrap();
        Self::ALL[(i + if backwards { 7 } else { 1 }) % 8]
    }
}

fn percentage(value: &serde_json::Value) -> String {
    match value.as_f64() {
        Some(number) => {
            let two = format!("{number:.2}");
            if two.parse::<f64>().ok() == Some(number) {
                two
            } else {
                number.to_string()
            }
        }
        None => run::value(Some(value)),
    }
}

fn report_basename(report: &Report) -> String {
    run::safe(
        &std::path::Path::new(&report.path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
    )
}

pub struct App {
    pub run: Option<Run>,
    pub reports: Vec<Report>,
    pub report_error: Option<String>,
    pub report_adapter: Option<PathBuf>,
    pub runs: Vec<PathBuf>,
    pub external_reports: bool,
    pub panel: Panel,
    pub browser_return: Option<Panel>,
    pub focused: bool,
    pub help: bool,
    pub searching: bool,
    pub query: String,
    pub filter_failed: bool,
    pub event_index: usize,
    pub report_index: usize,
    pub resource_index: usize,
    pub timing_index: usize,
    pub log_index: usize,
    pub run_index: usize,
    pub scroll: usize,
    pub horizontal: usize,
    pub active_match: Option<usize>,
    pub viewport: (u16, u16),
    pub quit: bool,
    pub notice: String,
}
impl App {
    pub fn new(
        run: Option<Run>,
        reports: Vec<Report>,
        report_error: Option<String>,
        runs: Vec<PathBuf>,
    ) -> Self {
        let resource_index = reports
            .iter()
            .position(|r| matches!(r.kind.as_str(), "utilization" | "both"))
            .unwrap_or(0);
        let timing_index = reports
            .iter()
            .position(|r| matches!(r.kind.as_str(), "timing" | "both"))
            .unwrap_or(0);
        let panel = if run.is_some() {
            Panel::Events
        } else if !reports.is_empty() {
            Panel::Resources
        } else {
            Panel::Runs
        };
        Self {
            run,
            reports,
            report_error,
            report_adapter: run::resolve_adapter(None).ok(),
            runs,
            external_reports: false,
            panel,
            browser_return: None,
            focused: false,
            help: false,
            searching: false,
            query: String::new(),
            filter_failed: false,
            event_index: 0,
            report_index: 0,
            resource_index,
            timing_index,
            log_index: 0,
            run_index: 0,
            scroll: 0,
            horizontal: 0,
            active_match: None,
            viewport: (1, 1),
            quit: false,
            notice: String::new(),
        }
    }
    pub fn visible_events(&self) -> Vec<usize> {
        self.run
            .as_ref()
            .map(|r| {
                r.events
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| !self.filter_failed || e.failed())
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn selected_event(&self) -> Option<&run::Event> {
        let index = *self.visible_events().get(self.event_index)?;
        self.run.as_ref()?.events.get(index)
    }
    pub fn selected_report(&self) -> Option<&Report> {
        self.reports.get(self.report_index)
    }
    pub fn selected_resource_report(&self) -> Option<&Report> {
        self.reports
            .get(self.resource_index)
            .filter(|r| matches!(r.kind.as_str(), "utilization" | "both"))
    }
    pub fn selected_timing_report(&self) -> Option<&Report> {
        self.reports
            .get(self.timing_index)
            .filter(|r| matches!(r.kind.as_str(), "timing" | "both"))
    }
    pub fn selected_log(&self) -> Option<&run::Log> {
        self.run.as_ref()?.logs.get(self.log_index)
    }
    pub fn lines(&self) -> Vec<String> {
        self.lines_for(self.panel)
    }
    pub fn lines_for(&self, panel: Panel) -> Vec<String> {
        match panel {
            Panel::Events => {
                let visible = self.visible_events();
                if visible.is_empty() {
                    let mut lines = vec![
                        if self.run.is_none() {
                            "No run selected"
                        } else if self.filter_failed {
                            "No failed steps or assertions in recorded events"
                        } else {
                            "No recorded events"
                        }
                        .into(),
                    ];
                    if let Some(run) = &self.run {
                        lines.extend(run.notes.iter().map(|n| run::safe(n)));
                    }
                    lines
                } else {
                    visible
                        .iter()
                        .map(|&i| {
                            let e = &self.run.as_ref().unwrap().events[i];
                            format!(
                                "{:>3} {:<9} {:<7} {}",
                                i + 1,
                                e.field("kind"),
                                e.field("status"),
                                e.field("name")
                            )
                        })
                        .collect()
                }
            }
            Panel::Details => self
                .selected_event()
                .map(|e| {
                    let mut out = Vec::new();
                    for key in ["kind", "name", "status", "detail"] {
                        if let Some(value) = e.fields.get(key) {
                            out.push(format!("{key}: {}", run::value(Some(value))));
                        }
                    }
                    for (key, value) in &e.fields {
                        if !["kind", "name", "status", "detail"].contains(&key.as_str()) {
                            out.push(format!("{}: {}", run::safe(key), run::value(Some(value))));
                        }
                    }
                    out
                })
                .unwrap_or_else(|| vec!["No selected event".into()]),
            Panel::Resources => self
                .selected_resource_report()
                .map(|r| {
                    let mut out = vec![
                        format!(
                            "{} [{}; {}]",
                            report_basename(r),
                            run::safe(&r.stage),
                            r.origin
                        ),
                        format!("Path: {}", run::safe(&r.path)),
                    ];
                    for (key, label) in [
                        ("lut", "LUT"),
                        ("ff", "FF"),
                        ("bram", "BRAM"),
                        ("dsp", "DSP"),
                    ] {
                        let v = &r.util[key];
                        let percent = v
                            .get("pct")
                            .and_then(|x| x.as_f64())
                            .filter(|x| x.is_finite());
                        let filled = percent
                            .map(|x| (x.clamp(0.0, 100.0) / 10.0).round() as usize)
                            .unwrap_or(0);
                        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled));
                        out.push(format!(
                            "{label:<5} {bar} {:>6} / {:<6} {:>8}",
                            run::value(v.get("used")),
                            run::value(v.get("available")),
                            v.get("pct")
                                .map(|p| format!("{}%", percentage(p)))
                                .unwrap_or("unavailable".into())
                        ));
                    }
                    if !r.note.is_empty() {
                        out.push(format!("Note: {}", run::safe(&r.note)));
                    }
                    if let Some(error) = &self.report_error {
                        out.push(format!("Report load error: {}", run::safe(error)));
                    }
                    out
                })
                .unwrap_or_else(|| {
                    vec![
                        "Implementation report unavailable; pass --reports PATH".into(),
                        self.report_error
                            .as_ref()
                            .map(|e| format!("Report load error: {}", run::safe(e)))
                            .unwrap_or_default(),
                    ]
                }),
            Panel::Timing => self
                .selected_timing_report()
                .map(|r| {
                    vec![
                        format!(
                            "{} [{}; {}]",
                            report_basename(r),
                            run::safe(&r.stage),
                            r.origin
                        ),
                        format!("Path: {}", run::safe(&r.path)),
                        match r.wns {
                            Some(v) => format!(
                                "WNS {v:+} ns ({})",
                                if v < 0.0 {
                                    "negative WNS"
                                } else {
                                    "non-negative WNS"
                                }
                            ),
                            None => "WNS unavailable".into(),
                        },
                    ]
                    .into_iter()
                    .chain((!r.note.is_empty()).then(|| format!("Note: {}", run::safe(&r.note))))
                    .chain(
                        self.report_error
                            .as_ref()
                            .map(|e| format!("Report load error: {}", run::safe(e))),
                    )
                    .collect()
                })
                .unwrap_or_else(|| {
                    vec![
                        "Timing report unavailable; pass --reports PATH".into(),
                        self.report_error
                            .as_ref()
                            .map(|e| format!("Report load error: {}", run::safe(e)))
                            .unwrap_or_default(),
                    ]
                }),
            Panel::Artifacts => {
                let Some(run) = &self.run else {
                    return vec!["No run selected".into()];
                };
                let m = &run.manifest;
                let mut out = vec![
                    format!(
                        "BIT: {}",
                        run::value(m.get("bit"))
                            .rsplit('/')
                            .next()
                            .unwrap_or("unavailable")
                    ),
                    format!(
                        "XSA: {}",
                        run::value(m.get("xsa"))
                            .rsplit('/')
                            .next()
                            .unwrap_or("unavailable")
                    ),
                    format!(
                        "ELF: {}",
                        run::value(m.get("elf"))
                            .rsplit('/')
                            .next()
                            .unwrap_or("unavailable")
                    ),
                    format!("Recorded coherence: {}", run::value(m.get("coherent"))),
                    "Recorded metadata only; paths and coherence are not rechecked".into(),
                ];
                for key in [
                    "project",
                    "bit",
                    "bit_source",
                    "bit_sha256",
                    "impl_bit",
                    "xsa",
                    "elf",
                    "ps7_init_tcl",
                    "coherent",
                    "stale_sources",
                    "warnings",
                    "notes",
                ] {
                    out.push(format!("{key}: {}", run::value(m.get(key))));
                }
                for key in ["design", "part", "date", "time"] {
                    out.push(format!(
                        "bit_header.{key}: {}",
                        run::value(m.get("bit_header").and_then(|h| h.get(key)))
                    ));
                }
                out.push(format!("metrics.json: {}", run::value(Some(&run.metrics))));
                out.extend(
                    run.notes
                        .iter()
                        .map(|n| format!("Run note: {}", run::safe(n))),
                );
                out
            }
            Panel::Logs => self
                .selected_log()
                .map(|l| (0..l.display_len()).map(|i| l.display_line(i)).collect())
                .unwrap_or_else(|| vec!["No run selected".into()]),
            Panel::Reports => {
                if self.reports.is_empty() {
                    vec![
                        self.report_error
                            .as_ref()
                            .map(|error| run::safe(error))
                            .unwrap_or("No supported reports; pass --reports PATH".into()),
                    ]
                } else {
                    self.reports
                        .iter()
                        .map(|r| {
                            format!(
                                "{} [{}; {}; {}] {}  {}",
                                report_basename(r),
                                run::safe(&r.kind),
                                run::safe(&r.stage),
                                r.origin,
                                run::safe(&r.note),
                                run::safe(&r.path)
                            )
                        })
                        .collect()
                }
            }
            Panel::Runs => {
                if self.runs.is_empty() {
                    vec!["No recognized run collection; pass --runs PATH".into()]
                } else {
                    self.runs
                        .iter()
                        .map(|p| {
                            format!(
                                "{}  {}",
                                run::safe(&p.file_name().unwrap_or_default().to_string_lossy()),
                                run::safe(&p.display().to_string())
                            )
                        })
                        .collect()
                }
            }
        }
    }
    pub fn selected_row(&self) -> usize {
        match self.panel {
            Panel::Events => self.event_index,
            Panel::Reports => self.report_index,
            Panel::Runs => self.run_index,
            _ => self.scroll,
        }
    }
    pub fn reset_scroll(&mut self) {
        self.scroll = 0;
        self.horizontal = 0;
        self.active_match = None;
    }
    pub fn switch_panel(&mut self, panel: Panel) {
        self.panel = panel;
        if panel != Panel::Runs {
            self.browser_return = None;
        }
        self.reset_scroll();
    }
    pub fn clamp_scroll(&mut self) {
        let height = self.viewport.1.max(1) as usize;
        let max = self.len().saturating_sub(height);
        self.scroll = self.scroll.min(max);
        if matches!(self.panel, Panel::Events | Panel::Reports | Panel::Runs) {
            let selected = self.selected_row();
            if selected < self.scroll {
                self.scroll = selected;
            }
            if selected >= self.scroll.saturating_add(height) {
                self.scroll = selected + 1 - height;
            }
        }
        self.clamp_horizontal();
    }
    fn clamp_horizontal(&mut self) {
        let width = self.viewport.0.max(1) as usize;
        let content_width = if self.panel == Panel::Logs {
            self.selected_log().map(|l| l.max_width()).unwrap_or(0)
        } else {
            self.lines()
                .iter()
                .map(|line| UnicodeWidthStr::width(line.as_str()))
                .max()
                .unwrap_or(0)
                .max(if self.panel == Panel::Reports {
                    self.report_error
                        .as_ref()
                        .map(|error| UnicodeWidthStr::width(error.as_str()) + 19)
                        .unwrap_or(0)
                } else {
                    0
                })
        };
        let marker = usize::from(matches!(
            self.panel,
            Panel::Events | Panel::Reports | Panel::Runs
        )) * 2;
        self.horizontal = self
            .horizontal
            .min(content_width.saturating_sub(width.saturating_sub(marker)));
    }
    fn next_report(&self, current: usize, direction: isize, kinds: &[&str]) -> usize {
        let mut index = current;
        loop {
            let next = index.saturating_add_signed(direction);
            if next == index || next >= self.reports.len() {
                return current;
            }
            index = next;
            if kinds.contains(&self.reports[index].kind.as_str()) {
                return index;
            }
        }
    }
    fn len(&self) -> usize {
        match self.panel {
            Panel::Events => self.visible_events().len(),
            Panel::Reports => self.reports.len(),
            Panel::Runs => self.runs.len(),
            Panel::Logs => self.selected_log().map(|l| l.display_len()).unwrap_or(1),
            _ => self.lines().len(),
        }
    }
    fn move_by(&mut self, amount: isize) {
        let list = matches!(self.panel, Panel::Events | Panel::Reports | Panel::Runs);
        let max = self.len().saturating_sub(if list {
            1
        } else {
            self.viewport.1.max(1) as usize
        });
        let current = self.selected_row();
        let next = current.saturating_add_signed(amount).min(max);
        self.active_match = None;
        match self.panel {
            Panel::Events => self.event_index = next,
            Panel::Reports => self.report_index = next,
            Panel::Runs => self.run_index = next,
            _ => self.scroll = next,
        }
        if matches!(self.panel, Panel::Events | Panel::Reports | Panel::Runs) {
            self.scroll = next.saturating_sub(self.viewport.1 as usize / 2);
        }
        self.clamp_horizontal();
    }
    fn find(&mut self, backwards: bool) {
        if self.query.is_empty() {
            return;
        }
        let log = if self.panel == Panel::Logs {
            self.selected_log()
        } else {
            None
        };
        let lines = if log.is_some() {
            Vec::new()
        } else {
            self.lines()
        };
        let count = log.map(|l| l.display_len()).unwrap_or(lines.len());
        if count == 0 {
            return;
        }
        let start = self.active_match.unwrap_or_else(|| self.selected_row());
        let query = self.query.to_lowercase();
        for distance in 1..=count {
            let i = if backwards {
                (start + count - distance % count) % count
            } else {
                (start + distance) % count
            };
            let candidate = if let Some(log) = log {
                log.content(i).unwrap_or("").to_string()
            } else if self.panel == Panel::Events {
                let mut text = lines[i].clone();
                if let Some(event) = self
                    .visible_events()
                    .get(i)
                    .and_then(|n| self.run.as_ref()?.events.get(*n))
                {
                    for (key, value) in &event.fields {
                        text.push_str(&format!(" {} {}", run::safe(key), run::value(Some(value))));
                    }
                }
                text
            } else {
                lines[i].clone()
            };
            let folded = candidate.to_lowercase();
            if let Some(byte) = folded.find(&query) {
                let prefix: String = candidate
                    .chars()
                    .take(folded[..byte].chars().count())
                    .collect();
                let match_position =
                    log.map(|l| UnicodeWidthStr::width(prefix.as_str()) + l.prefix_width());
                if matches!(self.panel, Panel::Events | Panel::Reports | Panel::Runs) {
                    self.move_by(i as isize - start as isize);
                } else {
                    self.scroll = i.min(count.saturating_sub(self.viewport.1.max(1) as usize));
                }
                if let Some(position) = match_position {
                    let width = self.viewport.0.max(1) as usize;
                    if position < self.horizontal || position >= self.horizontal + width {
                        self.horizontal = position.saturating_sub(width / 3);
                    }
                    self.clamp_horizontal();
                }
                self.active_match = Some(i);
                self.notice = format!("match {}/{} in loaded content", i + 1, count);
                return;
            }
        }
        self.notice = "no match in loaded content".into();
    }
    pub fn key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if self.searching {
            match key.code {
                KeyCode::Esc => self.searching = false,
                KeyCode::Enter => {
                    self.searching = false;
                    self.find(false);
                }
                KeyCode::Backspace => {
                    self.query.pop();
                }
                KeyCode::Char(c) => self.query.push(c),
                _ => {}
            }
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        self.notice.clear();
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc => {
                if self.focused {
                    self.focused = false;
                } else if self.panel == Panel::Runs {
                    if let Some(previous) = self.browser_return.take() {
                        self.switch_panel(previous);
                    } else {
                        self.quit = true;
                    }
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Tab => self.switch_panel(self.panel.next(false)),
            KeyCode::BackTab => self.switch_panel(self.panel.next(true)),
            KeyCode::Char(' ') => self.focused = !self.focused,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('/') => {
                self.query.clear();
                self.active_match = None;
                self.searching = true;
            }
            KeyCode::Char('n') => self.find(false),
            KeyCode::Char('N') => self.find(true),
            KeyCode::Char('f') => {
                self.filter_failed = !self.filter_failed;
                self.event_index = 0;
                self.scroll = 0;
                self.notice = if self.filter_failed {
                    "failed steps and tests"
                } else {
                    "all events"
                }
                .into();
            }
            KeyCode::Char('r') => {
                if self.panel != Panel::Runs {
                    let previous = self.panel;
                    self.switch_panel(Panel::Runs);
                    self.browser_return = Some(previous);
                }
            }
            KeyCode::Char('h') => {
                self.horizontal = self.horizontal.saturating_sub(8);
                self.clamp_horizontal();
            }
            KeyCode::Char('l') => {
                self.horizontal = self.horizontal.saturating_add(8);
                self.clamp_horizontal();
            }
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-(self.viewport.1.max(1) as isize)),
            KeyCode::PageDown => self.move_by(self.viewport.1.max(1) as isize),
            KeyCode::Home => self.move_by(-(self.len() as isize)),
            KeyCode::End => self.move_by(self.len() as isize),
            KeyCode::Left | KeyCode::Right => {
                let d = if key.code == KeyCode::Left { -1 } else { 1 };
                match self.panel {
                    Panel::Logs => {
                        let max = self.run.as_ref().map(|r| r.logs.len()).unwrap_or(0);
                        self.log_index = self
                            .log_index
                            .saturating_add_signed(d)
                            .min(max.saturating_sub(1));
                        self.reset_scroll();
                    }
                    Panel::Timing => {
                        self.timing_index =
                            self.next_report(self.timing_index, d, &["timing", "both"]);
                        self.reset_scroll();
                    }
                    Panel::Resources => {
                        self.resource_index =
                            self.next_report(self.resource_index, d, &["utilization", "both"]);
                        self.reset_scroll();
                    }
                    Panel::Reports => {
                        self.report_index = self
                            .report_index
                            .saturating_add_signed(d)
                            .min(self.reports.len().saturating_sub(1));
                        self.reset_scroll();
                    }
                    _ => {
                        self.horizontal = self.horizontal.saturating_add_signed(d * 8);
                        self.clamp_horizontal();
                    }
                }
            }
            KeyCode::Enter => match self.panel {
                Panel::Runs => {
                    if let Some(path) = self.runs.get(self.run_index) {
                        match run::load_run(path) {
                            Ok(run) => {
                                if !self.external_reports {
                                    let (reports, error) =
                                        run::load_run_reports(&run, self.report_adapter.as_deref());
                                    self.report_index = reports
                                        .iter()
                                        .position(|r| {
                                            matches!(r.kind.as_str(), "utilization" | "both")
                                        })
                                        .unwrap_or(0);
                                    self.resource_index = self.report_index;
                                    self.timing_index = reports
                                        .iter()
                                        .position(|r| matches!(r.kind.as_str(), "timing" | "both"))
                                        .unwrap_or(0);
                                    self.reports = reports;
                                    self.report_error = error;
                                }
                                self.run = Some(run);
                                self.event_index = 0;
                                self.log_index = 0;
                                self.filter_failed = false;
                                self.query.clear();
                                self.switch_panel(Panel::Events);
                                self.notice = "run loaded".into();
                            }
                            Err(e) => self.notice = e,
                        }
                    }
                }
                Panel::Reports => {
                    if self
                        .selected_report()
                        .is_some_and(|r| matches!(r.kind.as_str(), "timing" | "both"))
                    {
                        self.timing_index = self.report_index;
                        self.switch_panel(Panel::Timing);
                    } else if self
                        .selected_report()
                        .is_some_and(|r| r.kind == "utilization")
                    {
                        self.resource_index = self.report_index;
                        self.switch_panel(Panel::Resources);
                    } else {
                        self.notice =
                            "Report details are shown here; unsupported metrics are unavailable"
                                .into();
                    }
                }
                Panel::Events => self.switch_panel(Panel::Details),
                _ => self.focused = true,
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }
    #[test]
    fn filter_search_and_selection() {
        let run = run::load_run(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/20260101-120000-synthetic-fixture"),
        )
        .unwrap();
        let mut app = App::new(Some(run), vec![], None, vec![]);
        app.key(key(KeyCode::Char('f')));
        assert_eq!(app.visible_events(), vec![1]);
        app.key(key(KeyCode::Down));
        assert_eq!(app.event_index, 0);
        app.key(key(KeyCode::Char('/')));
        app.key(key(KeyCode::Char('r')));
        app.key(key(KeyCode::Enter));
        assert_eq!(app.event_index, 0);
        assert!(!app.searching);
        app.key(key(KeyCode::Char(' ')));
        assert!(app.focused);
        app.key(key(KeyCode::Esc));
        assert!(!app.focused);
        app.switch_panel(Panel::Logs);
        app.viewport = (20, 2);
        app.key(key(KeyCode::End));
        assert_eq!(app.scroll, app.lines().len() - 2);
        app.viewport = (20, 5);
        app.clamp_scroll();
        assert_eq!(app.scroll, 0);
        app.viewport = (20, 2);
        app.key(key(KeyCode::Home));
        assert_eq!(app.scroll, 0);
        app.key(key(KeyCode::Char('l')));
        assert_eq!(app.horizontal, 8);
        app.key(key(KeyCode::Right));
        assert_eq!(app.log_index, 1);
        assert_eq!(app.horizontal, 0);
        app.key(key(KeyCode::Left));
        app.key(key(KeyCode::Char('/')));
        for c in "result".chars() {
            app.key(key(KeyCode::Char(c)));
        }
        app.key(key(KeyCode::Enter));
        assert_eq!(app.scroll, 1);
        assert_eq!(app.active_match, Some(2));
    }
    #[test]
    fn selecting_another_run_reloads_its_recorded_reports() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/20260101-120000-synthetic-fixture");
        let old = run::load_run(&fixture).unwrap();
        let root = std::env::temp_dir().join(format!(
            "fpgatest-switch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let new_path = root.join("20260102-120000-next");
        std::fs::create_dir_all(&new_path).unwrap();
        std::fs::write(new_path.join("run.json"), r#"{"events":[]}"#).unwrap();
        std::fs::write(
            new_path.join("reports.json"),
            r#"{"timing":{"wns_ns":-0.5},"timing_report":"/remote/top_timing_summary_routed.rpt"}"#,
        )
        .unwrap();
        let mut app = App::new(Some(old), vec![], None, vec![new_path.clone()]);
        app.switch_panel(Panel::Runs);
        app.key(key(KeyCode::Enter));
        assert_eq!(
            app.run.as_ref().unwrap().path,
            new_path.canonicalize().unwrap()
        );
        assert_eq!(app.selected_timing_report().unwrap().wns, Some(-0.5));
        assert!(app.visible_events().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn report_entry_and_browser_escape_return_to_context() {
        let source =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples/reports/synthetic");
        let reports =
            run::load_reports(&[source], true, &run::resolve_adapter(None).unwrap()).unwrap();
        let mut app = App::new(None, reports, None, vec![]);
        app.switch_panel(Panel::Reports);
        app.report_index = app.reports.iter().position(|r| r.kind == "timing").unwrap();
        app.key(key(KeyCode::Enter));
        assert_eq!(app.panel, Panel::Timing);
        app.key(key(KeyCode::Char('r')));
        assert_eq!(app.panel, Panel::Runs);
        app.key(key(KeyCode::Esc));
        assert_eq!(app.panel, Panel::Timing);
        assert!(!app.quit);
    }
    #[test]
    fn report_panels_keep_their_own_sources_and_scroll_bounds() {
        let make = |kind: &str, path: &str| Report {
            path: path.into(),
            kind: kind.into(),
            util: serde_json::json!({}),
            wns: Some(-0.25),
            note: "diagnostic with additional context".into(),
            stage: "unknown".into(),
            origin: "external input",
        };
        let reports = vec![
            make("utilization", "/a/util.rpt"),
            make("unknown", "/a/other.rpt"),
            make("timing", "/a/timing.rpt"),
        ];
        let mut app = App::new(
            None,
            reports,
            Some("partial report load failed".into()),
            vec![],
        );
        app.viewport = (38, 5);
        app.key(key(KeyCode::Right));
        assert_eq!(app.resource_index, 0);
        app.key(key(KeyCode::End));
        assert_eq!(app.scroll, app.lines().len() - 5);
        app.key(key(KeyCode::PageUp));
        assert_eq!(app.scroll, 0);
        app.key(key(KeyCode::PageDown));
        assert_eq!(app.scroll, app.lines().len() - 5);
        app.viewport = (80, 12);
        app.clamp_scroll();
        assert_eq!(app.scroll, 0);
        app.switch_panel(Panel::Timing);
        assert_eq!(app.selected_timing_report().unwrap().path, "/a/timing.rpt");
        app.key(key(KeyCode::Left));
        assert_eq!(app.timing_index, 2);
        app.switch_panel(Panel::Reports);
        app.key(key(KeyCode::Down));
        assert_eq!(app.selected_report().unwrap().kind, "unknown");
    }
    #[test]
    fn search_details_and_clipped_log_content() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/20260101-120000-synthetic-fixture");
        let run = run::load_run(&fixture).unwrap();
        let mut app = App::new(Some(run), vec![], None, vec![]);
        app.viewport = (20, 2);
        app.query = "observed 0x28".into();
        app.key(key(KeyCode::Char('n')));
        assert_eq!(app.event_index, 1);
        app.switch_panel(Panel::Logs);
        app.query = "observed 0x28".into();
        app.key(key(KeyCode::Char('n')));
        assert_eq!(app.active_match, Some(2));
        assert!(app.horizontal > 0);
        app.key(key(KeyCode::End));
        app.key(key(KeyCode::Char('l')));
        let maximum = app.selected_log().unwrap().max_width().saturating_sub(20);
        assert!(app.horizontal <= maximum);
        app.viewport = (200, 10);
        app.clamp_scroll();
        assert_eq!(app.horizontal, 0);
        app.key(key(KeyCode::Right));
        assert_eq!(app.horizontal, 0);
    }
}
