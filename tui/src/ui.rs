use crate::{
    app::{App, Panel},
    run, theme,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthChar;

fn visible_slice(text: &str, offset: usize, width: usize) -> String {
    let end = offset.saturating_add(width);
    let mut cells = 0usize;
    let mut output = String::new();
    for ch in text.chars() {
        let character_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if cells < offset
            && (character_width == 0 || cells.saturating_add(character_width) <= offset)
        {
            cells = cells.saturating_add(character_width);
            continue;
        }
        if cells >= end {
            break;
        }
        output.push(ch);
        cells = cells.saturating_add(character_width);
    }
    output
}

fn block(title: &str, selected: bool) -> Block<'_> {
    Block::default()
        .title(format!(" {title} "))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if selected {
            theme::ACCENT
        } else {
            theme::BORDER
        }))
        .title_style(Style::default().fg(theme::FG).add_modifier(Modifier::BOLD))
        .style(Style::default().fg(theme::FG).bg(theme::PANEL))
}

fn status_style(kind: &str, status: &str) -> Style {
    let color = match (kind, status) {
        ("step", "ok") | ("test", "pass") => theme::GOOD,
        ("step", "fail" | "error") | ("test", "fail") => theme::BAD,
        ("step", "skip") => theme::WARN,
        _ => theme::FG,
    };
    theme::base().fg(color)
}

fn severity_color(severity: run::Severity) -> ratatui::style::Color {
    match severity {
        run::Severity::Failure => theme::BAD,
        run::Severity::Warning => theme::WARN,
        run::Severity::Success => theme::GOOD,
        run::Severity::Normal => theme::FG,
    }
}

fn panel(frame: &mut Frame<'_>, app: &App, which: Panel, area: Rect, active: bool) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let title = if which == Panel::Events {
        "Events (remote only)".into()
    } else if which == Panel::Logs {
        format!(
            "{}: {}",
            which.name(),
            app.selected_log()
                .map(|l| l.name.as_str())
                .unwrap_or("unavailable")
        )
    } else if matches!(which, Panel::Resources | Panel::Timing) {
        format!(
            "{}: {}",
            which.name(),
            if which == Panel::Timing {
                app.selected_timing_report()
            } else {
                app.selected_resource_report()
            }
            .map(|r| std::path::Path::new(&r.path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy())
            .unwrap_or_default()
        )
    } else {
        which.name().into()
    };
    let b = block(&title, active);
    let mut inner = b.inner(area);
    frame.render_widget(b, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let log = if which == Panel::Logs {
        app.selected_log()
    } else {
        None
    };
    if let Some(log) = log {
        let names = app
            .run
            .as_ref()
            .map(|run| {
                run.logs
                    .iter()
                    .map(|source| {
                        if source.name == log.name {
                            format!("[{}]", source.name)
                        } else {
                            source.name.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("  ")
            })
            .unwrap_or_default();
        let strip = if names.len() + 6 <= inner.width as usize {
            format!("←→ {names}")
        } else {
            format!(
                "←→ source {}/{} [{}]{}",
                app.log_index + 1,
                app.run.as_ref().map(|r| r.logs.len()).unwrap_or(0),
                log.name,
                if log.note.starts_with("partial log") {
                    "  partial"
                } else {
                    ""
                }
            )
        };
        frame.render_widget(
            Paragraph::new(run::safe(&strip))
                .style(theme::base().fg(theme::ACCENT).bg(theme::PANEL)),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        inner.y += 1;
        inner.height = inner.height.saturating_sub(1);
        if !log.note.is_empty() && inner.height > 0 {
            frame.render_widget(
                Paragraph::new(visible_slice(
                    &run::safe(&log.note),
                    if active { app.horizontal } else { 0 },
                    inner.width as usize,
                ))
                .style(theme::base().fg(theme::WARN).bg(theme::PANEL)),
                Rect::new(inner.x, inner.y, inner.width, 1),
            );
            inner.y += 1;
            inner.height -= 1;
        }
    }
    if which == Panel::Reports
        && let Some(error) = &app.report_error
    {
        let y = inner.y + inner.height.saturating_sub(1);
        frame.render_widget(
            Paragraph::new(visible_slice(
                &format!("Report load error: {}", run::safe(error)),
                if active { app.horizontal } else { 0 },
                inner.width as usize,
            ))
            .style(theme::base().fg(theme::BAD).bg(theme::PANEL)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        inner.height = inner.height.saturating_sub(1);
    }
    if inner.height == 0 {
        return;
    }
    let lines = if log.is_some() {
        Vec::new()
    } else {
        app.lines_for(which)
    };
    let line_count = log.map(|l| l.display_len()).unwrap_or(lines.len());
    let selected = match which {
        Panel::Events if !app.visible_events().is_empty() => app.event_index,
        Panel::Reports => app.report_index,
        Panel::Runs => app.run_index,
        _ => usize::MAX,
    };
    let mut offset = if active {
        app.scroll
    } else if matches!(which, Panel::Events | Panel::Reports | Panel::Runs) {
        selected.saturating_sub(inner.height as usize / 2)
    } else {
        0
    };
    if active && selected != usize::MAX {
        offset = offset.min(selected);
        if selected >= offset.saturating_add(inner.height as usize) {
            offset = selected + 1 - inner.height as usize;
        }
    }
    let max_scroll = line_count.saturating_sub(inner.height as usize);
    let scroll = offset.min(max_scroll);
    let mut text = Vec::new();
    let visible_events = if which == Panel::Events {
        app.visible_events()
    } else {
        Vec::new()
    };
    let visible_lines: Vec<_> = if let Some(log) = log {
        (scroll..scroll.saturating_add(inner.height as usize).min(line_count))
            .map(|i| (i, log.display_line(i)))
            .collect()
    } else {
        lines
            .into_iter()
            .enumerate()
            .skip(scroll)
            .take(inner.height as usize)
            .collect()
    };
    for (i, line) in visible_lines {
        let s = line.as_str();
        let mut style = theme::base().bg(theme::PANEL);
        if i == selected && matches!(which, Panel::Events | Panel::Reports | Panel::Runs) {
            style = style.bg(theme::SELECT).add_modifier(Modifier::BOLD);
        }
        if which == Panel::Events
            && let Some(index) = visible_events.get(i)
            && let Some(e) = app.run.as_ref().and_then(|r| r.events.get(*index))
        {
            style = style.fg(status_style(e.kind(), e.status()).fg.unwrap_or(theme::FG));
        }
        if which == Panel::Timing
            && i == 2
            && let Some(v) = app.selected_timing_report().and_then(|r| r.wns)
        {
            style = style.fg(if v < 0.0 { theme::BAD } else { theme::GOOD });
        }
        if which == Panel::Logs
            && let Some(log) = log
        {
            style = style.fg(severity_color(log.severity(i)));
        }
        if active
            && !app.query.is_empty()
            && Some(i) == app.active_match
            && s.to_lowercase().contains(&app.query.to_lowercase())
        {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
        let prefix =
            if matches!(which, Panel::Events | Panel::Reports | Panel::Runs) && i == selected {
                "> "
            } else if matches!(which, Panel::Events | Panel::Reports | Panel::Runs) {
                "  "
            } else {
                ""
            };
        let marker = !prefix.is_empty();
        let content_width = (inner.width as usize).saturating_sub(usize::from(marker) * 2);
        let mut spans = Vec::new();
        if marker {
            spans.push(Span::styled(prefix, style));
        }
        spans.push(Span::styled(
            visible_slice(s, if active { app.horizontal } else { 0 }, content_width),
            style,
        ));
        text.push(Line::from(spans));
    }
    frame.render_widget(
        Paragraph::new(Text::from(text)).style(theme::base().bg(theme::PANEL)),
        inner,
    );
}

pub fn render(frame: &mut Frame<'_>, app: &mut App) {
    let area = frame.area();
    frame.render_widget(Block::default().style(theme::base()), area);
    if area.width < 40 || area.height < 10 {
        frame.render_widget(
            Paragraph::new("Resize terminal to at least 40x10; q quits").style(theme::base()),
            area,
        );
        return;
    }
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);
    let context = app
        .run
        .as_ref()
        .map(|r| {
            r.path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        })
        .unwrap_or_else(|| "report-only".into());
    let device = app
        .run
        .as_ref()
        .and_then(|r| r.manifest.get("bit_header"))
        .and_then(|h| h.get("part"))
        .and_then(serde_json::Value::as_str)
        .map(|part| format!("  {}", run::safe(part)))
        .unwrap_or_default();
    let header = Line::from(vec![
        Span::styled(
            "fpgatest",
            theme::base().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  offline inspector  {}{}", run::safe(&context), device),
            theme::base().fg(theme::MUTED),
        ),
    ]);
    let mut context_note = Vec::new();
    if let Some(run) = &app.run {
        let (text, severity) = run.outcome.summary();
        context_note.push(Span::styled(
            text,
            theme::base().fg(severity_color(severity)),
        ));
    }
    if let Some(error) = &app.report_error {
        let gap = if context_note.is_empty() { "" } else { "  " };
        context_note.push(Span::styled(
            format!("{gap}Report load error: {}", run::safe(error)),
            theme::base().fg(theme::WARN),
        ));
    } else if app.run.is_none() {
        context_note.push(Span::styled(
            "Report-only inspection; no hardware run selected",
            theme::base().fg(theme::WARN),
        ));
    }
    frame.render_widget(
        Paragraph::new(vec![header, Line::from(context_note)]).style(theme::base()),
        rows[0],
    );
    let compact = area.width < 110 || area.height < 30;
    if compact || app.focused || matches!(app.panel, Panel::Reports | Panel::Runs) {
        panel(frame, app, app.panel, rows[1], true);
        app.viewport = (
            rows[1].width.saturating_sub(2),
            rows[1].height.saturating_sub(
                2 + u16::from(app.panel == Panel::Logs && app.selected_log().is_some())
                    + u16::from(
                        app.panel == Panel::Logs
                            && app.selected_log().is_some_and(|log| !log.note.is_empty()),
                    )
                    + u16::from(app.panel == Panel::Reports && app.report_error.is_some()),
            ),
        );
    } else {
        let grid = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage(32),
                Constraint::Percentage(18),
                Constraint::Length(6),
                Constraint::Min(8),
            ])
            .split(rows[1]);
        let top = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(grid[0]);
        let mid = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(grid[1]);
        panel(
            frame,
            app,
            Panel::Events,
            top[0],
            app.panel == Panel::Events,
        );
        panel(
            frame,
            app,
            Panel::Resources,
            top[1],
            app.panel == Panel::Resources,
        );
        panel(
            frame,
            app,
            Panel::Details,
            mid[0],
            app.panel == Panel::Details,
        );
        panel(
            frame,
            app,
            Panel::Timing,
            mid[1],
            app.panel == Panel::Timing,
        );
        panel(
            frame,
            app,
            Panel::Artifacts,
            grid[2],
            app.panel == Panel::Artifacts,
        );
        panel(frame, app, Panel::Logs, grid[3], app.panel == Panel::Logs);
        let chosen = match app.panel {
            Panel::Events => top[0],
            Panel::Resources => top[1],
            Panel::Details => mid[0],
            Panel::Timing => mid[1],
            Panel::Artifacts => grid[2],
            _ => grid[3],
        };
        app.viewport = (
            chosen.width.saturating_sub(2),
            chosen.height.saturating_sub(
                2 + u16::from(app.panel == Panel::Logs && app.selected_log().is_some())
                    + u16::from(
                        app.panel == Panel::Logs
                            && app.selected_log().is_some_and(|log| !log.note.is_empty()),
                    )
                    + u16::from(app.panel == Panel::Reports && app.report_error.is_some()),
            ),
        );
    }
    let footer = if app.searching {
        format!("/{}", app.query)
    } else if app.help {
        "Any key closes help".into()
    } else if !app.notice.is_empty() {
        format!("{}  q quit", run::safe(&app.notice))
    } else if compact && area.width < 65 {
        "Tab panels  ↑↓ move  / find  q quit".into()
    } else if compact {
        "Tab panels  ↑↓ scroll  ←→ source  / find  Space focus  q quit".into()
    } else {
        format!(
            "{}  Tab panels  ↑↓ navigate  ←→ source  h/l horizontal  / find  f filter  r runs  Space focus  ? help  q quit",
            app.panel.name()
        )
    };
    let footer = if !app.searching
        && !app.help
        && unicode_width::UnicodeWidthStr::width(footer.as_str()) > area.width as usize
    {
        format!(
            "{} q quit",
            visible_slice(&footer, 0, area.width.saturating_sub(7) as usize)
        )
    } else {
        footer
    };
    frame.render_widget(
        Paragraph::new(run::safe(&footer)).style(theme::base().fg(theme::MUTED)),
        rows[2],
    );
    app.clamp_scroll();
    if app.help {
        let help = "Tab/Shift+Tab panel  Up/Down select or scroll  PageUp/PageDown viewport  Home/End bounds\nLeft/Right log or report  h/l horizontal  Enter inspect or load  Space focus\n/ search  n/N next/previous  f failed events  r runs  Esc close or quit  q quit  Ctrl+C quit\nRemote events do not include final UART or visual confirmation verdicts; the Result log source shows result.json when it was recorded.";
        let w = area.width.saturating_sub(4).min(100);
        let h = area.height.saturating_sub(4).min(8);
        let popup = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(help)
                .wrap(Wrap { trim: false })
                .block(block("Help", true)),
            popup,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn horizontal_view_reaches_past_u16_and_respects_wide_characters() {
        let line = format!("{}界END", "x".repeat(70_000));
        assert_eq!(visible_slice(&line, 70_000, 5), "界END");
        assert_eq!(visible_slice(&line, 70_001, 4), "界END");
    }
    #[test]
    fn end_reveals_final_row_of_a_many_line_log() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = std::env::temp_dir().join(format!(
            "fpgatest-log-view-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let mut content = "x\n".repeat(70_000);
        content.push_str("FINAL");
        std::fs::write(root.join("xsdb.log"), content).unwrap();
        let run = run::load_run(&root).unwrap();
        let mut app = App::new(Some(run), vec![], None, vec![]);
        app.switch_panel(Panel::Logs);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        app.key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let final_row = (0..80)
            .map(|x| buffer[(x, 21)].symbol())
            .collect::<String>();
        assert!(final_row.contains("FINAL"));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn renders_modes_and_recorded_semantics() {
        let run = run::load_run(
            &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/20260101-120000-synthetic-fixture"),
        )
        .unwrap();
        let report_paths = [std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/reports/synthetic")];
        let reports =
            run::load_reports(&report_paths, true, &run::resolve_adapter(None).unwrap()).unwrap();
        for (w, h) in [(160, 48), (120, 40), (100, 24), (80, 24), (60, 14), (30, 8)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut app = App::new(Some(run.clone()), reports.clone(), None, vec![]);
            terminal.draw(|f| render(f, &mut app)).unwrap();
            let content = terminal.backend().buffer().content();
            let text = content.iter().map(|c| c.symbol()).collect::<String>();
            assert!(text.contains(if w < 40 { "Resize" } else { "fpgatest" }));
            assert!(
                content
                    .iter()
                    .all(|c| c.bg == theme::BG || c.bg == theme::PANEL || c.bg == theme::SELECT)
            );
            if w >= 110 && h >= 30 {
                assert!(text.contains("8321"));
                assert!(text.contains("1.234"));
                assert!(!text.contains("PASS  "));
                assert!(content.iter().any(|c| c.fg == theme::BAD));
                assert!(content.iter().any(|c| c.fg == theme::GOOD));
            }
        }
    }
    #[test]
    fn unusual_percent_and_negative_wns_keep_recorded_values() {
        let report = run::Report {
            path: "/tmp/top_utilization_placed.rpt".into(),
            kind: "both".into(),
            util: serde_json::json!({"lut":{"used":120,"available":0,"pct":120.5}}),
            wns: Some(-0.512),
            note: String::new(),
            stage: "placed".into(),
            origin: "external input",
        };
        let mut app = App::new(None, vec![report], None, vec![]);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(text.contains("120.50%"));
        assert!(text.contains("██████████"));
        app.switch_panel(Panel::Timing);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let content = terminal.backend().buffer().content();
        let text = content.iter().map(|c| c.symbol()).collect::<String>();
        assert!(text.contains("-0.512 ns"));
        assert!(content.iter().any(|c| c.fg == theme::BAD));
    }
    #[test]
    fn minimum_report_views_reveal_final_diagnostics_and_numbered_log_severity() {
        let report = run::Report {
            path: "/synthetic/long resource source.rpt".into(),
            kind: "both".into(),
            util: serde_json::json!({"lut":{"used":1,"available":2,"pct":50.1234}}),
            wns: Some(-0.25),
            note: "recorded warning".into(),
            stage: "unknown".into(),
            origin: "external input",
        };
        let mut app = App::new(
            None,
            vec![report],
            Some("second report malformed".into()),
            vec![],
        );
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        app.key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::End,
            crossterm::event::KeyModifiers::NONE,
        ));
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(text.contains("Report load error"));
        assert!(app.scroll > 0);
        app.switch_panel(Panel::Timing);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(text.contains("negative WNS"));
        assert!(text.contains("Report load error"));
        let run = run::load_run(
            &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/20260101-120000-synthetic-fixture"),
        )
        .unwrap();
        let mut app = App::new(Some(run), vec![], None, vec![]);
        app.switch_panel(Panel::Logs);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert!(
            app.selected_log()
                .unwrap()
                .display_line(2)
                .starts_with("       2")
        );
        assert_eq!(
            app.selected_log().unwrap().severity(2),
            run::Severity::Failure
        );
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|c| c.fg == theme::BAD)
        );
    }
    #[test]
    fn search_reveals_clipped_log_match_and_list_marker_survives_horizontal_scroll() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let run = run::load_run(
            &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/20260101-120000-synthetic-fixture"),
        )
        .unwrap();
        let mut app = App::new(Some(run), vec![], None, vec![]);
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        app.key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert_eq!(terminal.backend().buffer()[(1, 3)].symbol(), ">");
        app.switch_panel(Panel::Logs);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        app.query = "observed 0x28".into();
        app.key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("observed"));
    }
    #[test]
    fn header_presents_recorded_verdicts_and_unavailable_states() {
        let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        for (fixture, text, color) in [
            (
                "20260102-120000-synthetic-pass",
                "recorded verdict PASS",
                theme::GOOD,
            ),
            (
                "20260103-120000-synthetic-uart-fail",
                "recorded verdict FAIL",
                theme::BAD,
            ),
            (
                "20260105-120000-synthetic-interrupted",
                "aborted (interrupted)",
                theme::WARN,
            ),
            (
                "20260106-120000-synthetic-build-only",
                "no hardware verdict",
                theme::FG,
            ),
            (
                "20260101-120000-synthetic-fixture",
                "Remote events only",
                theme::WARN,
            ),
            (
                "20260108-120000-synthetic-unsupported-result",
                "result.json unusable",
                theme::WARN,
            ),
        ] {
            let run = run::load_run(&fixtures.join(fixture)).unwrap();
            for (w, h) in [(160, 48), (80, 24)] {
                let mut app = App::new(Some(run.clone()), vec![], None, vec![]);
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                terminal.draw(|f| render(f, &mut app)).unwrap();
                let buffer = terminal.backend().buffer();
                let row = (0..w).map(|x| buffer[(x, 1)].symbol()).collect::<String>();
                assert!(row.contains(text), "{fixture}: {row}");
                assert_eq!(buffer[(0, 1)].fg, color, "{fixture}");
                if color != theme::GOOD {
                    assert!(!row.contains("PASS"), "{fixture}: {row}");
                    assert!((0..w).all(|x| buffer[(x, 1)].fg != theme::GOOD));
                }
            }
        }
    }
    #[test]
    fn write_visual_evidence_when_requested() {
        let Some(directory) = std::env::var_os("FPGATEST_TUI_EVIDENCE_DIR") else {
            return;
        };
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        let load = |fixture: &str| {
            let mut run = run::load_run(
                &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("fixtures")
                    .join(fixture),
            )
            .unwrap();
            run.path = std::path::PathBuf::from("tui/fixtures").join(fixture);
            for log in &mut run.logs {
                log.path = run.path.join(log.path.file_name().unwrap());
            }
            run
        };
        let mut reports = run::load_reports(
            &[std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../examples/reports/synthetic")],
            true,
            &run::resolve_adapter(None).unwrap(),
        )
        .unwrap();
        for report in &mut reports {
            report.path = format!(
                "examples/reports/synthetic/{}",
                std::path::Path::new(&report.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            );
        }
        let legacy = "20260101-120000-synthetic-fixture";
        for (name, fixture, width, height, panel_name, focused, result_source) in [
            ("desktop", legacy, 160, 48, Panel::Events, false, false),
            ("focused-log", legacy, 80, 24, Panel::Logs, true, false),
            ("run-browser", legacy, 100, 24, Panel::Runs, false, false),
            (
                "result-pass",
                "20260102-120000-synthetic-pass",
                160,
                48,
                Panel::Logs,
                false,
                true,
            ),
            (
                "result-fail",
                "20260103-120000-synthetic-uart-fail",
                160,
                48,
                Panel::Logs,
                false,
                true,
            ),
            (
                "result-interrupted",
                "20260105-120000-synthetic-interrupted",
                80,
                24,
                Panel::Logs,
                true,
                true,
            ),
        ] {
            let run = load(fixture);
            let mut app = App::new(
                Some(run.clone()),
                reports.clone(),
                None,
                vec![run.path.clone()],
            );
            app.panel = panel_name;
            app.focused = focused;
            if result_source {
                app.log_index = run.logs.len() - 1;
            }
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| render(frame, &mut app)).unwrap();
            let buffer = terminal.backend().buffer();
            let mut svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\"><rect width=\"100%\" height=\"100%\" fill=\"#102e2d\"/>",
                width * 9,
                height * 18,
                width * 9,
                height * 18
            );
            for y in 0..height {
                let mut x = 0;
                while x < width {
                    let color = buffer[(x, y)].bg;
                    let start = x;
                    while x < width && buffer[(x, y)].bg == color {
                        x += 1;
                    }
                    let hex = color_hex(color);
                    svg.push_str(&format!(
                        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"18\" fill=\"{}\"/>",
                        start * 9,
                        y * 18,
                        (x - start) * 9,
                        hex
                    ));
                }
                for x in 0..width {
                    let cell = &buffer[(x, y)];
                    if cell.symbol().trim().is_empty() {
                        continue;
                    }
                    let symbol = cell
                        .symbol()
                        .replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                        .replace('"', "&quot;");
                    svg.push_str(&format!("<text x=\"{}\" y=\"{}\" fill=\"{}\" font-family=\"monospace\" font-size=\"15\" font-weight=\"{}\" xml:space=\"preserve\">{}</text>", x * 9, y * 18 + 14, color_hex(cell.fg), if cell.modifier.contains(Modifier::BOLD) { "bold" } else { "normal" }, symbol));
                }
            }
            svg.push_str("</svg>");
            assert!(!svg.contains(env!("CARGO_MANIFEST_DIR")));
            std::fs::write(directory.join(format!("synthetic-{name}.svg")), svg).unwrap();
        }
    }
    fn color_hex(color: ratatui::style::Color) -> String {
        match color {
            ratatui::style::Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            _ => "#d9eae3".into(),
        }
    }
}
