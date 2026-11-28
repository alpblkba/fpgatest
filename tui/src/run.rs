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
        if self.name == "Result" {
            return match line.split(' ').next() {
                Some("PASS" | "OK") => Severity::Success,
                Some("FAIL" | "FAILED") => Severity::Failure,
                Some("SKIPPED") => Severity::Warning,
                _ => Severity::Normal,
            };
        }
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

pub const RESULT_SCHEMA: u64 = 1;

/// The run outcome fpgatest recorded in `result.json`, documented in docs/run-result.md.
#[derive(Clone)]
pub enum Outcome {
    /// No `result.json`: a run recorded before the file existed, so only remote events are known.
    Missing,
    /// `result.json` exists but is malformed or uses an unsupported schema version.
    Unusable(String),
    Recorded(Map<String, Value>),
}
impl Outcome {
    fn text(&self, key: &str) -> &str {
        match self {
            Outcome::Recorded(doc) => doc.get(key).and_then(Value::as_str).unwrap_or(""),
            _ => "",
        }
    }
    fn entries(&self, key: &str) -> Vec<&Map<String, Value>> {
        match self {
            Outcome::Recorded(doc) => doc
                .get(key)
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_object).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }
    /// One status line. Success and failure severities are used only for a completed run whose verdict was recorded as pass or fail.
    pub fn summary(&self) -> (String, Severity) {
        let doc = match self {
            Outcome::Missing => {
                return (
                    "Remote events only; final UART/visual verdict unavailable".into(),
                    Severity::Warning,
                );
            }
            Outcome::Unusable(_) => {
                return (
                    "result.json unusable; remote events only, final verdict unavailable".into(),
                    Severity::Warning,
                );
            }
            Outcome::Recorded(doc) => doc,
        };
        let (state, severity) = match (self.text("lifecycle"), self.text("verdict")) {
            ("completed", "pass") => ("recorded verdict PASS".into(), Severity::Success),
            ("completed", "fail") => ("recorded verdict FAIL".into(), Severity::Failure),
            ("completed", _) => (
                "completed; no hardware verdict recorded".into(),
                Severity::Normal,
            ),
            ("running", _) => (
                "record still marked running; no final outcome recorded".into(),
                Severity::Warning,
            ),
            ("aborted", _) => (
                format!(
                    "aborted ({}); no final verdict",
                    value(doc.get("abort_reason"))
                ),
                Severity::Warning,
            ),
            (other, _) => (
                format!("lifecycle {}; no final verdict", value(Some(&other.into()))),
                Severity::Warning,
            ),
        };
        let mut line = format!(
            "{}: {state}  exit {}",
            value(doc.get("operation")),
            value(doc.get("exit_code"))
        );
        if let Some(counts) = doc.get("counts").and_then(Value::as_object) {
            line += &format!(
                "  {} passed, {} failed",
                value(counts.get("passed")),
                value(counts.get("failed"))
            );
        }
        let checks = self.entries("checks");
        if !checks.is_empty() {
            let count = |s: &str| {
                checks
                    .iter()
                    .filter(|c| c.get("status") == Some(&s.into()))
                    .count()
            };
            line += &format!(
                "  checks {} pass, {} fail, {} skipped",
                count("pass"),
                count("fail"),
                count("skipped")
            );
        }
        let failed: Vec<_> = self
            .entries("stages")
            .iter()
            .filter(|s| s.get("status") == Some(&"failed".into()))
            .map(|s| value(s.get("id")))
            .collect();
        if !failed.is_empty() {
            line += &format!("  failed stages: {}", failed.join(", "));
        }
        (line, severity)
    }
    /// The Result log source: the recorded stages and checks, one per line, led by their status.
    fn log(&self, path: PathBuf) -> Log {
        let mut lines = Vec::new();
        let note = match self {
            Outcome::Missing => {
                "unavailable: no result.json; final verdict was not recorded".into()
            }
            Outcome::Unusable(e) => format!("unusable: {}", safe(e)),
            Outcome::Recorded(doc) => {
                lines.push(self.summary().0);
                for key in ["lifecycle", "verdict", "exit_code", "abort_reason", "error"] {
                    if let Some(v) = doc.get(key) {
                        lines.push(format!("{key}: {}", value(Some(v))));
                    }
                }
                lines.push("stages:".into());
                for s in self.entries("stages") {
                    lines.push(format!(
                        "{:<8} {}  {}",
                        value(s.get("status")).to_uppercase(),
                        value(s.get("id")),
                        value(s.get("detail"))
                    ));
                }
                lines.push("checks:".into());
                for c in self.entries("checks") {
                    lines.push(format!(
                        "{:<8} {}  {}  {}",
                        value(c.get("status")).to_uppercase(),
                        value(c.get("source")),
                        value(c.get("name")),
                        value(c.get("detail"))
                    ));
                }
                if let Some(Value::Array(items)) = doc.get("artifacts") {
                    let names: Vec<_> = items.iter().map(|v| value(Some(v))).collect();
                    lines.push(format!("artifacts: {}", names.join(", ")));
                }
                "summary derived from result.json".into()
            }
        };
        Log {
            name: "Result".into(),
            path,
            lines,
            note,
        }
    }
}

fn one_of<'a>(doc: &'a Map<String, Value>, key: &str, allowed: &[&str]) -> Result<&'a str, String> {
    match doc.get(key).and_then(Value::as_str) {
        Some(v) if allowed.is_empty() || allowed.contains(&v) => Ok(v),
        Some(v) => Err(format!(
            "{key} {} is not one of {}",
            safe(v),
            allowed.join(", ")
        )),
        None => Err(format!("{key} missing or not a string")),
    }
}

/// Checks a schema 1 record against docs/run-result.md: field types, documented values, entry structure, and the lifecycle, verdict, exit status and counter combinations the engine can produce. It does not re-evaluate any check.
fn validate(doc: &Map<String, Value>) -> Result<(), String> {
    let operation = one_of(doc, "operation", &["run", "build"])?;
    one_of(doc, "run_id", &[])?;
    let lifecycle = one_of(doc, "lifecycle", &["running", "completed", "aborted"])?;
    let verdict = one_of(doc, "verdict", &["pass", "fail", "unavailable"])?;
    let exit = match doc.get("exit_code") {
        Some(Value::Null) => None,
        Some(v) => Some(v.as_i64().ok_or("exit_code is not an integer or null")?),
        None => return Err("exit_code missing".into()),
    };
    let failed = match doc.get("counts") {
        Some(Value::Null) => None,
        Some(Value::Object(c)) => {
            let n = |k: &str| {
                c.get(k)
                    .and_then(Value::as_u64)
                    .ok_or(format!("counts.{k} missing or not a non-negative integer"))
            };
            n("passed")?;
            Some(n("failed")?)
        }
        _ => return Err("counts missing or not an object or null".into()),
    };
    for (key, fields) in [
        (
            "stages",
            &[
                ("id", &[][..]),
                ("status", &["ok", "failed", "skipped"][..]),
                ("detail", &[][..]),
            ][..],
        ),
        (
            "checks",
            &[
                ("source", &[][..]),
                ("name", &[][..]),
                ("status", &["pass", "fail", "skipped"][..]),
                ("detail", &[][..]),
            ][..],
        ),
    ] {
        let items = doc
            .get(key)
            .and_then(Value::as_array)
            .ok_or(format!("{key} missing or not an array"))?;
        for (i, item) in items.iter().enumerate() {
            let entry = item
                .as_object()
                .ok_or(format!("{key} entry {} is not an object", i + 1))?;
            for (field, allowed) in fields {
                one_of(entry, field, allowed).map_err(|e| format!("{key} entry {}: {e}", i + 1))?;
            }
        }
    }
    if !doc
        .get("artifacts")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().all(Value::is_string))
    {
        return Err("artifacts missing or not an array of names".into());
    }
    if doc.get("error").is_some_and(|v| !v.is_string()) {
        return Err("error is not a string".into());
    }
    let reason = match (lifecycle, doc.get("abort_reason")) {
        ("aborted", _) => Some(one_of(
            doc,
            "abort_reason",
            &["interrupted", "early_exit", "exception"],
        )?),
        (_, Some(_)) => return Err("abort_reason is only valid on an aborted record".into()),
        _ => None,
    };
    // Only combinations RunResult can write. A verdict needs a completed run whose exit status and failure counter agree with it; everything else carries no verdict and no counters.
    let consistent = match (operation, lifecycle, verdict, exit, failed, reason) {
        ("run", "completed", "pass", Some(0), Some(0), _) => true,
        ("run", "completed", "fail", Some(1), Some(f), _) => f > 0,
        ("build", "completed", "unavailable", Some(0 | 1), None, _) => true,
        (_, "running", "unavailable", None, None, _) => true,
        (_, "aborted", "unavailable", None, None, Some("exception")) => true,
        (_, "aborted", "unavailable", Some(130), None, Some("interrupted")) => true,
        (_, "aborted", "unavailable", Some(e), None, Some("early_exit")) => e != 0 && e != 130,
        _ => false,
    };
    if !consistent {
        return Err(format!(
            "operation {operation}, lifecycle {lifecycle}, verdict {verdict}, exit_code {} and counts are inconsistent",
            value(doc.get("exit_code"))
        ));
    }
    Ok(())
}

fn load_outcome(path: &Path) -> Outcome {
    if fs::symlink_metadata(path).is_err() {
        return Outcome::Missing;
    }
    match json_file(path) {
        Err(e) => Outcome::Unusable(e),
        Ok(Value::Object(doc)) => match doc.get("schema_version").and_then(Value::as_u64) {
            Some(RESULT_SCHEMA) => match validate(&doc) {
                Ok(()) => Outcome::Recorded(doc),
                Err(e) => Outcome::Unusable(format!("invalid schema 1 record: {e}")),
            },
            Some(v) => Outcome::Unusable(format!(
                "unsupported schema_version {v}; this reader supports {RESULT_SCHEMA}"
            )),
            None => Outcome::Unusable("schema_version missing or not an integer".into()),
        },
        Ok(_) => Outcome::Unusable("result.json is not an object".into()),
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
    pub outcome: Outcome,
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
    let mut logs: Vec<Log> = LOG_NAMES
        .iter()
        .map(|(name, file)| load_log(path.join(file), name))
        .collect();
    let outcome = load_outcome(&path.join("result.json"));
    logs.push(outcome.log(path.join("result.json")));
    Ok(Run {
        path,
        events,
        manifest,
        metrics,
        logs,
        notes,
        outcome,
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
    fn recorded_results_keep_lifecycle_and_verdict_apart() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        let load = |name: &str| load_run(&fixtures.join(name)).unwrap();
        let pass = load("20260102-120000-synthetic-pass");
        assert!(matches!(pass.outcome, Outcome::Recorded(_)));
        assert_eq!(pass.outcome.summary().1, Severity::Success);
        let fail = load("20260103-120000-synthetic-uart-fail");
        let (text, severity) = fail.outcome.summary();
        assert_eq!(severity, Severity::Failure);
        assert!(text.contains("1 passed, 1 failed") && text.contains("checks 1 pass, 1 fail"));
        // Every remote event passed; only the local UART check failed.
        assert!(fail.events.iter().all(|e| !e.failed()));
        let result = fail.logs.last().unwrap();
        assert_eq!(result.name, "Result");
        let uart = (1..=result.lines.len())
            .find(|&i| result.content(i).unwrap().contains("banner"))
            .unwrap();
        assert_eq!(result.severity(uart), Severity::Failure);
        let skipped = load("20260104-120000-synthetic-visual-skipped");
        assert_eq!(skipped.outcome.summary().1, Severity::Success);
        assert!(skipped.outcome.summary().0.contains("1 skipped"));
        let aborted = load("20260105-120000-synthetic-interrupted");
        let (text, severity) = aborted.outcome.summary();
        assert_eq!(severity, Severity::Warning);
        assert!(
            text.contains("aborted (interrupted); no final verdict") && text.contains("exit 130")
        );
        let build = load("20260106-120000-synthetic-build-only");
        assert_eq!(build.outcome.summary().1, Severity::Normal);
        let legacy = load("20260101-120000-synthetic-fixture");
        assert!(matches!(legacy.outcome, Outcome::Missing));
        assert!(legacy.logs.last().unwrap().note.contains("no result.json"));
    }
    #[test]
    fn unusable_or_running_result_never_yields_a_verdict() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        let malformed =
            load_run(&fixtures.join("20260107-120000-synthetic-malformed-result")).unwrap();
        assert!(matches!(malformed.outcome, Outcome::Unusable(_)));
        assert_eq!(malformed.events.len(), 3);
        assert_eq!(malformed.manifest["ok"], true);
        let unsupported =
            load_run(&fixtures.join("20260108-120000-synthetic-unsupported-result")).unwrap();
        match &unsupported.outcome {
            Outcome::Unusable(e) => assert!(e.contains("unsupported schema_version 2")),
            _ => panic!("schema 2 must not be read as schema 1"),
        }
        assert_eq!(unsupported.outcome.summary().1, Severity::Warning);
        let scratch = Scratch::new();
        fs::write(
            scratch.0.join("result.json"),
            r#"{"schema_version":1,"operation":"run","run_id":"r","lifecycle":"running","verdict":"unavailable","exit_code":null,"counts":null,"stages":[{"id":"x\u001b[31m","status":"failed","detail":""}],"checks":[],"artifacts":[]}"#,
        )
        .unwrap();
        let running = load_run(&scratch.0).unwrap();
        let (text, severity) = running.outcome.summary();
        assert_eq!(severity, Severity::Warning);
        assert!(text.contains("no final outcome recorded") && !text.contains("PASS"));
        assert!(text.contains("failed stages: x<ESC>[31m"));
        fs::write(scratch.0.join("result.json"), "[]").unwrap();
        assert!(matches!(
            load_run(&scratch.0).unwrap().outcome,
            Outcome::Unusable(_)
        ));
    }
    #[test]
    fn schema_invalid_or_contradictory_records_never_yield_a_verdict() {
        use serde_json::json;
        let scratch = Scratch::new();
        fs::write(
            scratch.0.join("run.json"),
            r#"{"events":[{"kind":"test","status":"pass"}]}"#,
        )
        .unwrap();
        let valid = json!({"schema_version":1,"operation":"run","run_id":"r","lifecycle":"completed",
            "verdict":"pass","exit_code":0,"counts":{"passed":1,"failed":0},
            "stages":[{"id":"remote_execution","status":"ok","detail":"","extra":1}],
            "checks":[{"source":"uart","name":"n","status":"pass","detail":""}],
            "artifacts":["run.json"],"future_field":true});
        let load = |doc: &Value| {
            fs::write(scratch.0.join("result.json"), doc.to_string()).unwrap();
            load_run(&scratch.0).unwrap()
        };
        assert!(
            matches!(load(&valid).outcome, Outcome::Recorded(_)),
            "unknown fields stay acceptable"
        );
        let cases: &[(&str, Value)] = &[
            ("operation missing", json!({"operation": null})),
            ("lifecycle", json!({"lifecycle": "done"})),
            ("verdict", json!({"verdict": true})),
            ("exit_code", json!({"exit_code": "0"})),
            ("counts.failed", json!({"counts": {"passed": 1}})),
            ("stages missing", json!({"stages": null})),
            (
                "stages entry 1: status",
                json!({"stages": [{"id": "x", "status": "pass", "detail": ""}]}),
            ),
            (
                "checks entry 1: name",
                json!({"checks": [{"source": "uart", "status": "pass", "detail": ""}]}),
            ),
            ("artifacts", json!({"artifacts": [1]})),
            (
                "inconsistent",
                json!({"operation": "build", "counts": null}),
            ),
            (
                "inconsistent",
                json!({"lifecycle": "aborted", "abort_reason": "interrupted", "exit_code": 130}),
            ),
            (
                "abort_reason",
                json!({"lifecycle": "aborted", "verdict": "unavailable", "counts": null, "exit_code": 2}),
            ),
            (
                "abort_reason is only valid",
                json!({"abort_reason": "early_exit"}),
            ),
            (
                "inconsistent",
                json!({"lifecycle": "running", "exit_code": null, "counts": null}),
            ),
            ("inconsistent", json!({"exit_code": 1})),
            (
                "inconsistent",
                json!({"counts": {"passed": 1, "failed": 1}}),
            ),
            ("inconsistent", json!({"verdict": "fail", "exit_code": 1})),
            (
                "inconsistent",
                json!({"verdict": "unavailable", "exit_code": 0}),
            ),
        ];
        for (expected, patch) in cases {
            let mut doc = valid.clone();
            for (k, v) in patch.as_object().unwrap() {
                if v.is_null() && ["operation", "stages"].contains(&k.as_str()) {
                    doc.as_object_mut().unwrap().remove(k);
                } else {
                    doc[k] = v.clone();
                }
            }
            let run = load(&doc);
            match &run.outcome {
                Outcome::Unusable(e) => {
                    assert!(
                        e.starts_with("invalid schema 1 record") && e.contains(expected),
                        "{patch}: {e}"
                    )
                }
                _ => panic!("{patch} was accepted"),
            }
            assert_eq!(run.outcome.summary().1, Severity::Warning, "{patch}");
            assert_eq!(run.events.len(), 1, "run.json stays inspectable");
        }
        let unsupported = json!({"schema_version": 2, "operation": "build", "lifecycle": "completed", "verdict": "pass"});
        match load(&unsupported).outcome {
            Outcome::Unusable(e) => assert!(e.starts_with("unsupported schema_version 2")),
            _ => panic!("schema 2 accepted"),
        }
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
