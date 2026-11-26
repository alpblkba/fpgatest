use serde_json::{Map, Value};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
};
use unicode_width::UnicodeWidthStr;

const LOG_LIMIT: u64 = 1024 * 1024;
const JSON_LIMIT: u64 = 16 * 1024 * 1024;
const LOG_NAMES: &[(&str, &str)] = &[
    ("XSDB", "xsdb.log"),
    ("UART", "uart.log"),
    ("Build", "build.log"),
    ("Vivado", "vivado.log"),
    ("HW server", "hw_server.log"),
    ("Program Tcl", "program.tcl"),
    ("Build Tcl", "build.tcl"),
];

pub fn safe(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' => "<LF>".into(),
            '\t' => "<TAB>".into(),
            '\r' => "<CR>".into(),
            '\u{1b}' => "<ESC>".into(),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => format!("<U+{:04X}>", c as u32),
            c if c.is_control() => format!("<U+{:04X}>", c as u32),
            c => c.to_string(),
        })
        .collect()
}

pub fn value(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => safe(s),
        Some(Value::Null) | None => "unavailable".into(),
        Some(v) => safe(&v.to_string()),
    }
}

#[derive(Clone)]
pub struct Event {
    pub fields: Map<String, Value>,
}
impl Event {
    pub fn field(&self, key: &str) -> String {
        value(self.fields.get(key))
    }
    pub fn kind(&self) -> &str {
        self.fields
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
    }
    pub fn status(&self) -> &str {
        self.fields
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
    }
    pub fn failed(&self) -> bool {
        matches!(
            (self.kind(), self.status()),
            ("step", "fail" | "error") | ("test", "fail")
        )
    }
}

#[derive(Clone)]
pub struct Log {
    pub name: String,
    pub path: PathBuf,
    pub lines: Vec<String>,
    pub note: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Normal,
    Success,
    Warning,
    Failure,
}
impl Log {
    fn content_index(&self, display_index: usize) -> Option<usize> {
        display_index
            .checked_sub(1)
            .filter(|&i| i < self.lines.len())
    }
    pub fn content(&self, display_index: usize) -> Option<&str> {
        self.lines
            .get(self.content_index(display_index)?)
            .map(String::as_str)
    }
    pub fn prefix_width(&self) -> usize {
        if self.note.starts_with("partial log") {
            12
        } else {
            10
        }
    }
    pub fn max_width(&self) -> usize {
        self.lines
            .iter()
            .map(|line| self.prefix_width() + UnicodeWidthStr::width(line.as_str()))
            .max()
            .unwrap_or(0)
            .max(UnicodeWidthStr::width(
                format!("{}: {}", self.name, safe(&self.path.display().to_string())).as_str(),
            ))
            .max(UnicodeWidthStr::width(self.note.as_str()))
    }
    pub fn severity(&self, display_index: usize) -> Severity {
        let Some(line) = self.content(display_index) else {
            return Severity::Normal;
        };
        if let Some(marker) = line.strip_prefix("##FPGATEST##|") {
            let parts: Vec<_> = marker.split('|').collect();
            if parts.len() >= 3 {
                return match (parts[0], parts[2]) {
                    ("step" | "stage", "fail" | "error") | ("test", "fail" | "error") => {
                        Severity::Failure
                    }
                    ("step" | "stage", "ok") | ("test", "pass") => Severity::Success,
                    ("step", "skip") => Severity::Warning,
                    _ => Severity::Normal,
                };
            }
        }
        if line.starts_with("ERROR:") || line.starts_with("[ERROR] ") {
            Severity::Failure
        } else if line.starts_with("CRITICAL WARNING:")
            || line.starts_with("WARNING:")
            || line.starts_with("[WARNING] ")
        {
            Severity::Warning
        } else {
            Severity::Normal
        }
    }
    pub fn display_len(&self) -> usize {
        1 + self.lines.len().max(1)
    }
    pub fn display_line(&self, index: usize) -> String {
        if index == 0 {
            return format!("{}: {}", self.name, safe(&self.path.display().to_string()));
        }
        let line_index = index - 1;
        let Some(line) = self.lines.get(line_index) else {
            return "No recorded content".into();
        };
        if self.note.starts_with("partial log") {
            format!("tail {:>5}  {line}", line_index + 1)
        } else {
            format!("{:>8}  {line}", line_index + 1)
        }
    }
}

#[derive(Clone)]
pub struct Run {
    pub path: PathBuf,
    pub events: Vec<Event>,
    pub manifest: Value,
    pub metrics: Value,
    pub logs: Vec<Log>,
    pub notes: Vec<String>,
}

fn json_file(path: &Path) -> Result<Value, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "{}: symlinked run file is unavailable",
            path.display()
        ));
    }
    if !metadata.file_type().is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(JSON_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > JSON_LIMIT {
        return Err(format!(
            "{}: JSON exceeds {} bytes",
            path.display(),
            JSON_LIMIT
        ));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn load_log(path: PathBuf, name: &str) -> Log {
    let mut log = Log {
        name: name.into(),
        path: path.clone(),
        lines: Vec::new(),
        note: String::new(),
    };
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if metadata.file_type().is_symlink() {
            log.note = "unavailable: log symlink is outside the run file contract".into();
            return log;
        }
        if !metadata.file_type().is_file() {
            log.note = "unavailable: not a regular file".into();
            return log;
        }
    }
    match File::open(&path) {
        Ok(mut file) => {
            let size = match file.metadata() {
                Ok(m) => m.len(),
                Err(e) => {
                    log.note = format!("unreadable: {e}");
                    return log;
                }
            };
            let start = size.saturating_sub(LOG_LIMIT);
            if file.seek(SeekFrom::Start(start)).is_err() {
                log.note = "unreadable: cannot seek".into();
                return log;
            }
            let mut bytes = Vec::new();
            if let Err(e) = file.by_ref().take(LOG_LIMIT).read_to_end(&mut bytes) {
                log.note = format!("unreadable: {e}");
                return log;
            }
            let observed_size = file.metadata().map(|m| m.len()).unwrap_or(size);
            if start > 0
                && let Some(i) = bytes.iter().position(|b| *b == b'\n')
            {
                bytes.drain(..=i);
            }
            if start > 0 || observed_size > start + bytes.len() as u64 {
                log.note = format!(
                    "partial log: up to {} bytes loaded from {} bytes; search excludes omitted content",
                    LOG_LIMIT, observed_size
                );
            }
            log.lines = String::from_utf8_lossy(&bytes)
                .split('\n')
                .map(|s| safe(&s.replace('\t', "    ")))
                .collect();
            if log.lines.last().is_some_and(String::is_empty) {
                log.lines.pop();
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => log.note = "unavailable".into(),
        Err(e) => log.note = format!("unreadable: {e}"),
    }
    log
}

pub fn load_run(path: &Path) -> Result<Run, String> {
    let path = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !path.is_dir() {
        return Err(format!("{} is not a run directory", path.display()));
    }
    let mut notes = Vec::new();
    let result = match json_file(&path.join("run.json")) {
        Ok(v) => Some(v),
        Err(e) => {
            notes.push(format!("run.json unavailable: {e}"));
            None
        }
    };
    if result.as_ref().is_some_and(|v| !v.is_object()) {
        notes.push("run.json is not an object".into());
    }
    let events = match result.as_ref().and_then(|v| v.get("events")) {
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .filter_map(|(i, v)| match v.as_object() {
                Some(fields) => Some(Event {
                    fields: fields.clone(),
                }),
                None => {
                    notes.push(format!("run.json event {} is not an object", i + 1));
                    None
                }
            })
            .collect(),
        Some(_) => {
            notes.push("run.json events is not an array".into());
            Vec::new()
        }
        None => Vec::new(),
    };
    let manifest = match json_file(&path.join("manifest.json")) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            notes.push("manifest.json is not an object".into());
            result
                .as_ref()
                .and_then(|v| v.get("manifest"))
                .cloned()
                .unwrap_or(Value::Null)
        }
        Err(e) => {
            notes.push(format!("manifest.json unavailable: {e}"));
            result
                .as_ref()
                .and_then(|v| v.get("manifest"))
                .cloned()
                .unwrap_or(Value::Null)
        }
    };
    let metrics = match json_file(&path.join("metrics.json")) {
        Ok(v) => v,
        Err(e) => {
            if path.join("metrics.json").exists() {
                notes.push(format!("metrics.json unavailable: {e}"));
            }
            Value::Null
        }
    };
    let logs = LOG_NAMES
        .iter()
        .map(|(name, file)| load_log(path.join(file), name))
        .collect();
    Ok(Run {
        path,
        events,
        manifest,
        metrics,
        logs,
        notes,
    })
}

pub fn browse(root: &Path) -> Result<Vec<PathBuf>, String> {
    let root = fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut runs = fs::read_dir(&root)
        .map_err(|e| format!("{}: {e}", root.display()))?
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.len() >= 16
                && name.as_bytes().get(8) == Some(&b'-')
                && name.as_bytes().get(15) == Some(&b'-')
                && name[..8].bytes().all(|b| b.is_ascii_digit())
                && name[9..15].bytes().all(|b| b.is_ascii_digit())
                && e.path().is_dir()
                && !e.path().is_symlink()
        })
        .map(|e| e.path())
        .collect::<Vec<_>>();
    runs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    Ok(runs)
}

#[derive(Clone)]
pub struct Report {
    pub path: String,
    pub kind: String,
    pub util: Value,
    pub wns: Option<f64>,
    pub note: String,
    pub stage: String,
    pub origin: &'static str,
}

pub fn resolve_adapter(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        let path = fs::canonicalize(path)
            .map_err(|e| format!("report adapter {}: {e}", path.display()))?;
        if !path.is_file() {
            return Err(format!(
                "report adapter {} is not a regular file",
                path.display()
            ));
        }
        return Ok(path);
    }
    let executable =
        std::env::current_exe().map_err(|e| format!("cannot locate executable: {e}"))?;
    for parent in executable.ancestors() {
        let candidate = parent.join("tools/rpt_view.py");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(
        "report adapter not found beside the executable's source tree; pass --report-adapter PATH"
            .into(),
    )
}

pub fn load_reports(
    inputs: &[PathBuf],
    external: bool,
    adapter: &Path,
) -> Result<Vec<Report>, String> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let output = Command::new("python3")
        .arg(adapter)
        .arg("--json")
        .args(inputs)
        .output()
        .map_err(|e| format!("cannot start Python report adapter: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "report adapter: {}",
            safe(String::from_utf8_lossy(&output.stderr).trim())
        ));
    }
    let data: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("report adapter produced invalid JSON: {e}"))?;
    let items = data
        .as_array()
        .ok_or("report adapter output is not an array")?;
    Ok(items
        .iter()
        .map(|v| {
            let path = v
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("unavailable")
                .to_string();
            let stage = stage(&path);
            let kind = v.get("kind").and_then(Value::as_str).unwrap_or("unknown");
            let util = v.get("util").cloned().unwrap_or(Value::Null);
            let unsupported = v.get("unsupported").and_then(Value::as_str).unwrap_or("");
            let note = if !unsupported.is_empty() {
                unsupported.into()
            } else if kind == "utilization" && util.as_object().is_none_or(|items| items.is_empty())
            {
                "No recognized utilization metrics".into()
            } else if kind == "none" {
                "No supported measurements recognized".into()
            } else {
                String::new()
            };
            Report {
                path,
                kind: kind.into(),
                util,
                wns: v.get("wns").and_then(Value::as_f64),
                note,
                stage,
                origin: if external {
                    "external input"
                } else {
                    "run directory file"
                },
            }
        })
        .collect())
}

fn stage(path: &str) -> String {
    let filename = Path::new(path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    if filename.contains("_routed") {
        "routed"
    } else if filename.contains("_placed") {
        "placed"
    } else if filename.contains("_synth") {
        "synthesis"
    } else {
        "unknown"
    }
    .into()
}

pub fn load_recorded_reports(run_path: &Path) -> Result<Vec<Report>, String> {
    let path = run_path.join("reports.json");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let data = json_file(&path)?;
    let mut records = Vec::new();
    let warnings = data
        .get("warnings")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|v| value(Some(v)))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default();
    for (kind, source_key) in [
        ("utilization", "utilization_report"),
        ("timing", "timing_report"),
    ] {
        let source = data
            .get(source_key)
            .and_then(Value::as_str)
            .unwrap_or("unavailable source path");
        let util = if kind == "utilization" {
            data.get("utilization").cloned().unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let wns = if kind == "timing" {
            data.get("timing")
                .and_then(|v| v.get("wns_ns"))
                .and_then(Value::as_f64)
        } else {
            None
        };
        if source == "unavailable source path"
            && util.as_object().is_none_or(|o| o.is_empty())
            && wns.is_none()
        {
            continue;
        }
        records.push(Report {
            path: source.into(),
            kind: kind.into(),
            util,
            wns,
            note: if warnings.is_empty() { "source path is recorded metadata; source report was not reopened".into() } else { format!("source path is recorded metadata; source report was not reopened; warnings: {warnings}") },
            stage: stage(source),
            origin: "recorded reports.json",
        });
    }
    if records.is_empty() && !warnings.is_empty() {
        records.push(Report {
            path: path.display().to_string(),
            kind: "none".into(),
            util: Value::Null,
            wns: None,
            note: format!("recorded warnings: {warnings}"),
            stage: "unknown".into(),
            origin: "recorded reports.json",
        });
    }
    Ok(records)
}

pub fn load_run_reports(run: &Run, adapter: Option<&Path>) -> (Vec<Report>, Option<String>) {
    let (mut reports, mut errors) =
        match adapter.map(|path| load_reports(std::slice::from_ref(&run.path), false, path)) {
            None => (
                Vec::new(),
                vec![
                "report adapter unavailable; pass --report-adapter PATH for local report parsing"
                    .into(),
            ],
            ),
            Some(result) => match result {
                Ok(v) => (v, Vec::new()),
                Err(e) => (Vec::new(), vec![e]),
            },
        };
    match load_recorded_reports(&run.path) {
        Ok(recorded) => reports.extend(recorded),
        Err(e) => errors.push(e),
    }
    (
        reports,
        if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "fpgatest-run-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[test]
    fn event_semantics_and_control_safety() {
        for (kind, status, failed) in [
            ("test", "fail", true),
            ("step", "error", true),
            ("note", "fail", false),
            ("test", "odd", false),
        ] {
            let fields =
                serde_json::from_value(serde_json::json!({"kind":kind,"status":status})).unwrap();
            assert_eq!(Event { fields }.failed(), failed);
        }
        assert_eq!(safe("x\u{1b}[31m\r"), "x<ESC>[31m<CR>");
    }
    #[test]
    fn synthetic_run_loads_without_verdict() {
        let run = load_run(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/20260101-120000-synthetic-fixture")
                .as_path(),
        )
        .unwrap();
        assert_eq!(run.events.len(), 3);
        assert!(run.events[1].failed());
        assert!(run.notes.iter().all(|n| !n.contains("verdict")));
        let reports = load_recorded_reports(&run.path).unwrap();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].origin, "recorded reports.json");
        assert_eq!(reports[1].wns, Some(1.234));
    }
    #[test]
    fn partial_run_and_bounded_log_are_inspectable() {
        let scratch = Scratch::new();
        fs::write(scratch.0.join("run.json"), "{").unwrap();
        fs::write(scratch.0.join("manifest.json"), "null").unwrap();
        let mut bytes = vec![b'x'; LOG_LIMIT as usize + 100];
        bytes.extend_from_slice(b"\nlast \xff \x1b[31m\n");
        fs::write(scratch.0.join("xsdb.log"), bytes).unwrap();
        let run = load_run(&scratch.0).unwrap();
        assert!(run.events.is_empty());
        assert!(run.notes.iter().any(|n| n.contains("run.json unavailable")));
        assert!(run.logs[0].note.contains("partial log"));
        assert!(run.logs[0].lines.join("\n").contains("last � <ESC>[31m"));
        assert!(run.logs[0].lines.join("\n").len() <= LOG_LIMIT as usize + 200);
        fs::write(
            scratch.0.join("run.json"),
            r#"{"events":[null,{"kind":"test","status":"pass"}]}"#,
        )
        .unwrap();
        let partial = load_run(&scratch.0).unwrap();
        assert_eq!(partial.events.len(), 1);
        assert!(
            partial
                .notes
                .iter()
                .any(|n| n.contains("event 1 is not an object"))
        );
    }
    #[test]
    fn manifest_fallback_and_run_browser_preserve_directory_identity() {
        let scratch = Scratch::new();
        let older = scratch.0.join("20260101-010101-project α");
        let newer = scratch.0.join("20260102-010101-project β");
        fs::create_dir(&older).unwrap();
        fs::create_dir(&newer).unwrap();
        fs::write(
            newer.join("run.json"),
            r#"{"events":[],"manifest":{"bit":"/remote/fallback.bit"}}"#,
        )
        .unwrap();
        fs::write(newer.join("manifest.json"), "{").unwrap();
        std::os::unix::fs::symlink(&newer, scratch.0.join("latest")).unwrap();
        let run = load_run(&scratch.0.join("latest")).unwrap();
        assert_eq!(run.manifest["bit"], "/remote/fallback.bit");
        assert!(
            run.notes
                .iter()
                .any(|n| n.contains("manifest.json unavailable"))
        );
        assert_eq!(
            browse(&scratch.0).unwrap(),
            vec![newer.canonicalize().unwrap(), older.canonicalize().unwrap()]
        );
    }
    #[test]
    fn report_adapter_preserves_negative_slack_and_unusual_utilization() {
        let scratch = Scratch::new();
        let util = scratch.0.join("top_utilization_placed.rpt");
        let timing = scratch.0.join("top_timing_summary_routed.rpt");
        fs::write(&util, "| Slice LUTs | 120 | 0 | 0 | 0 | 120.50 |\n").unwrap();
        fs::write(&timing, "WNS(ns)\n-------\n-0.512\n").unwrap();
        let records = load_reports(&[util, timing], true, &resolve_adapter(None).unwrap()).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].util["lut"]["available"], 0);
        assert_eq!(records[0].util["lut"]["pct"], 120.5);
        assert_eq!(records[1].wns, Some(-0.512));
    }
    #[test]
    fn recorded_warnings_survive_a_separate_adapter_failure() {
        let scratch = Scratch::new();
        fs::write(scratch.0.join("run.json"), r#"{"events":[]}"#).unwrap();
        fs::write(scratch.0.join("reports.json"), r#"{"timing":{"wns_ns":-0.5},"timing_report":"/remote/top_timing_summary_routed.rpt","warnings":["clock constraint missing"]}"#).unwrap();
        let run = load_run(&scratch.0).unwrap();
        let (reports, error) =
            load_run_reports(&run, Some(Path::new("/missing/report-adapter.py")));
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].wns, Some(-0.5));
        assert!(reports[0].note.contains("clock constraint missing"));
        assert!(error.unwrap().contains("report adapter"));
    }
    #[test]
    fn special_run_file_is_rejected_without_reading_it() {
        let scratch = Scratch::new();
        assert!(
            Command::new("mkfifo")
                .arg(scratch.0.join("run.json"))
                .status()
                .unwrap()
                .success()
        );
        let run = load_run(&scratch.0).unwrap();
        assert!(run.events.is_empty());
        assert!(
            run.notes
                .iter()
                .any(|note| note.contains("not a regular file"))
        );
    }
}
