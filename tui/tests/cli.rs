use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fpgatest-tui-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fpgatest-tui"))
}
fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/20260101-120000-synthetic-fixture")
}
fn reports() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples/reports/synthetic")
}

#[test]
fn plain_run_and_report_modes() {
    let out = binary().arg(fixture()).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("result register"));
    assert!(text.contains("not a complete validation verdict"));
    assert!(!text.contains("\u{1b}["));
    let explicit_plain = binary().arg("--plain").arg(fixture()).output().unwrap();
    assert!(explicit_plain.status.success());
    assert_eq!(out.status, explicit_plain.status);
    let out = binary()
        .args(["--reports"])
        .arg(reports())
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("8321"));
    assert!(text.contains("+1.234 ns"));
    assert!(!text.contains("Run:"));
    let out = binary()
        .arg(fixture())
        .args(["--reports"])
        .arg(reports())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("external input")
    );
}

#[test]
fn plain_output_carries_recorded_result() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    for (fixture, expected) in [
        (
            "20260102-120000-synthetic-pass",
            "Result: run: recorded verdict PASS  exit 0  2 passed, 0 failed",
        ),
        (
            "20260103-120000-synthetic-uart-fail",
            "Result: run: recorded verdict FAIL  exit 1  1 passed, 1 failed",
        ),
        (
            "20260105-120000-synthetic-interrupted",
            "Result: run: aborted (interrupted); no final verdict  exit 130",
        ),
        (
            "20260101-120000-synthetic-fixture",
            "Result: Remote events only; final UART/visual verdict unavailable",
        ),
        (
            "20260108-120000-synthetic-unsupported-result",
            "Notice: result.json unusable: unsupported schema_version 2",
        ),
    ] {
        let out = binary().arg(fixtures.join(fixture)).output().unwrap();
        assert!(out.status.success(), "{fixture}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(expected), "{fixture}:\n{text}");
        assert!(text.contains("Remote result is not a complete validation verdict."));
    }
    let out = binary()
        .args(["--plain-log", "Result"])
        .arg(fixtures.join("20260103-120000-synthetic-uart-fail"))
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("FAIL     uart  banner  never saw /RESULT: PASS/ in 0s"));
    assert!(text.contains("PASS     register  result register  0x0000002A"));
}

#[test]
fn paths_errors_and_latest_symlink() {
    let scratch = Scratch::new();
    let root = scratch.0.join("runs with ünicode");
    fs::create_dir(&root).unwrap();
    let run = root.join("20260101-120000-project α");
    fs::create_dir(&run).unwrap();
    fs::copy(fixture().join("run.json"), run.join("run.json")).unwrap();
    std::os::unix::fs::symlink(&run, root.join("latest")).unwrap();
    let out = binary().arg(root.join("latest")).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout).unwrap().contains("project α"));
    let out = binary().arg("--runs").arg(&root).output().unwrap();
    assert!(out.status.success());
    let out = binary().arg(root.join("missing")).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("No such file")
    );
    fs::write(run.join("run.json"), "{").unwrap();
    let out = binary().arg(&run).output().unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("run.json unavailable")
    );
}

#[test]
fn plain_log_and_report_adapter_work_outside_checkout() {
    let scratch = Scratch::new();
    let out = binary()
        .current_dir(&scratch.0)
        .args(["--plain-log", "xsdb.log"])
        .arg(fixture())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Log content XSDB"));
    assert!(text.contains("##FPGATEST##|test|result register"));
    assert!(!text.contains("Log content UART"));
    let copied = scratch.0.join("fpgatest-tui");
    fs::copy(env!("CARGO_BIN_EXE_fpgatest-tui"), &copied).unwrap();
    let out = Command::new(&copied)
        .current_dir(&scratch.0)
        .args(["--reports"])
        .arg(reports())
        .args(["--report-adapter"])
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tools/rpt_view.py"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8(out.stdout).unwrap().contains("+1.234 ns"));
    let out = Command::new(copied)
        .current_dir(&scratch.0)
        .args(["--reports"])
        .arg(reports())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("--report-adapter")
    );
}
