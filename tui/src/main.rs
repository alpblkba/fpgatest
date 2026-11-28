mod app;
mod run;
mod theme;
mod ui;

use app::{App, Panel};
use crossterm::event::{self, Event, KeyEventKind};
use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
};

fn usage() -> &'static str {
    "Usage: fpgatest-tui [--plain] [--plain-log SOURCE] [--runs LOG_ROOT] [--reports REPORT_PATH] [--report-adapter PATH] [RUN_DIR]\n\nInspect existing local fpgatest runs and Vivado implementation reports offline.\n--runs LOG_ROOT       Browse timestamped run directories\n--reports PATH        Report file or directory; repeat for multiple inputs\n--report-adapter PATH Use this local tools/rpt_view.py adapter\n--plain               Print deterministic text without terminal control sequences\n--plain-log SOURCE    Include one recorded log by name or filename in plain output\n--help                Show this help"
}

fn start() -> Result<(), String> {
    let mut run_path = None;
    let mut root = None;
    let mut reports = Vec::new();
    let mut plain = false;
    let mut plain_log = None;
    let mut adapter_path = None;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{}", usage());
                return Ok(());
            }
            Some("--plain") => plain = true,
            Some("--plain-log") => {
                plain_log = Some(
                    args.next()
                        .ok_or("--plain-log requires a source")?
                        .to_string_lossy()
                        .to_string(),
                );
                plain = true;
            }
            Some("--report-adapter") => {
                adapter_path = Some(PathBuf::from(
                    args.next().ok_or("--report-adapter requires a path")?,
                ))
            }
            Some("--runs") => {
                root = Some(PathBuf::from(args.next().ok_or("--runs requires a path")?))
            }
            Some("--reports") => reports.push(PathBuf::from(
                args.next().ok_or("--reports requires a path")?,
            )),
            Some(s) if s.starts_with('-') => return Err(format!("unknown option {s}; use --help")),
            _ if run_path.is_none() => run_path = Some(PathBuf::from(arg)),
            _ => return Err("only one run directory may be supplied; use --help".into()),
        }
    }
    if run_path.is_none() && root.is_none() && reports.is_empty() {
        return Err("an input path is required; use --help".into());
    }
    let runs = if let Some(root) = &root {
        run::browse(root)?
    } else if let Some(path) = &run_path {
        run::browse(path.parent().unwrap_or(std::path::Path::new("."))).unwrap_or_default()
    } else {
        Vec::new()
    };
    let run = if let Some(path) = &run_path {
        Some(run::load_run(path)?)
    } else if root.is_some() && !runs.is_empty() {
        Some(run::load_run(&runs[0])?)
    } else {
        None
    };
    if root.is_some() && runs.is_empty() && reports.is_empty() {
        return Err("no timestamped run directories found under --runs path".into());
    }
    let explicit = !reports.is_empty();
    let adapter = run::resolve_adapter(adapter_path.as_deref());
    let (report_data, report_error) = if explicit {
        (
            run::load_reports(&reports, true, adapter.as_ref().map_err(Clone::clone)?)?,
            None,
        )
    } else if let Some(run) = &run {
        run::load_run_reports(run, adapter.as_ref().ok().map(PathBuf::as_path))
    } else {
        (Vec::new(), None)
    };
    let mut app = App::new(run, report_data, report_error, runs);
    app.report_adapter = adapter.ok();
    app.external_reports = explicit;
    if root.is_some() {
        app.panel = Panel::Runs;
    }
    if plain || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        let log = if let Some(source) = plain_log {
            Some(app.run.as_ref().and_then(|r| r.logs.iter().find(|l| l.name.eq_ignore_ascii_case(&source) || l.path.file_name().is_some_and(|name| name == source.as_str()))).ok_or_else(|| format!("unknown log source {source}; select a recorded source by name or filename"))?)
        } else {
            None
        };
        print_plain(&app, log);
        return Ok(());
    }
    let mut terminal =
        ratatui::try_init().map_err(|e| format!("cannot initialize terminal: {e}"))?;
    let result = (|| -> io::Result<()> {
        loop {
            terminal.draw(|frame| ui::render(frame, &mut app))?;
            if let Event::Key(key) = event::read()?
                && matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
            {
                app.key(key);
            }
            if app.quit {
                break;
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result.map_err(|e| format!("terminal event error: {e}"))
}

fn print_plain(app: &App, selected_log: Option<&run::Log>) {
    println!("fpgatest offline inspector");
    if let Some(run) = &app.run {
        println!("Run: {}", run::safe(&run.path.display().to_string()));
        println!("Remote result is not a complete validation verdict.");
        println!("Result: {}", run.outcome.summary().0);
        if let run::Outcome::Unusable(e) = &run.outcome {
            println!("Notice: result.json unusable: {}", run::safe(e));
        }
        for note in &run.notes {
            println!("Notice: {}", run::safe(note));
        }
        println!("Events: {} recorded", run.events.len());
        for (i, e) in run.events.iter().enumerate() {
            println!(
                "{:>3} [{} / {}] {}: {}",
                i + 1,
                e.field("kind"),
                e.field("status"),
                e.field("name"),
                e.field("detail")
            );
        }
        println!("Artifacts (recorded):");
        for key in [
            "project",
            "bit",
            "bit_source",
            "bit_sha256",
            "xsa",
            "elf",
            "coherent",
        ] {
            println!("  {key}: {}", run::value(run.manifest.get(key)));
        }
        println!("Metrics (recorded): {}", run::value(Some(&run.metrics)));
        for log in &run.logs {
            println!(
                "Log {}: {} lines{}",
                log.name,
                log.lines.len(),
                if log.note.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", run::safe(&log.note))
                }
            );
        }
    }
    if let Some(err) = &app.report_error {
        println!("Reports unavailable: {}", run::safe(err));
    }
    if app.reports.is_empty() {
        println!("Implementation reports unavailable; pass --reports PATH.");
    }
    for report in &app.reports {
        println!(
            "Report: {} [{}; {}; {}]",
            run::safe(&report.path),
            run::safe(&report.kind),
            run::safe(&report.stage),
            report.origin
        );
        if !report.note.is_empty() {
            println!("  {}", run::safe(&report.note));
        }
        for (key, label) in [
            ("lut", "LUT"),
            ("ff", "FF"),
            ("bram", "BRAM"),
            ("dsp", "DSP"),
        ] {
            let v = &report.util[key];
            println!(
                "  {label}: used {} / available {} / recorded {}%",
                run::value(v.get("used")),
                run::value(v.get("available")),
                run::value(v.get("pct"))
            );
        }
        println!(
            "  WNS: {}",
            report
                .wns
                .map(|v| format!(
                    "{v:+} ns ({})",
                    if v < 0.0 {
                        "negative WNS"
                    } else {
                        "non-negative WNS"
                    }
                ))
                .unwrap_or("unavailable".into())
        );
    }
    if let Some(log) = selected_log {
        println!(
            "Log content {}: {}",
            run::safe(&log.name),
            run::safe(&log.path.display().to_string())
        );
        if !log.note.is_empty() {
            println!("Notice: {}", run::safe(&log.note));
        }
        for (i, line) in log.lines.iter().enumerate() {
            println!("{:>8}  {}", i + 1, run::safe(line));
        }
    }
}

fn main() {
    if let Err(e) = start() {
        eprintln!("fpgatest-tui: {}", run::safe(&e));
        std::process::exit(2);
    }
}
