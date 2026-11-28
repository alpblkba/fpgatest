# Offline TUI

`fpgatest-tui` inspects local run artifacts and Vivado implementation reports without starting validation, accessing hardware, opening UART devices or contacting a build server. It reads files and never changes historical runs.

## Build and inputs

Run these commands from the repository root with stable Rust, Python 3 and the Cargo dependencies available:

```sh
cargo build --manifest-path tui/Cargo.toml --locked
cargo run --manifest-path tui/Cargo.toml -- /path/to/run
cargo run --manifest-path tui/Cargo.toml -- /path/to/logs/latest
cargo run --manifest-path tui/Cargo.toml -- --runs /path/to/logs
cargo run --manifest-path tui/Cargo.toml -- /path/to/run --reports /path/to/reports
cargo run --manifest-path tui/Cargo.toml -- --reports /path/to/reports
cargo run --manifest-path tui/Cargo.toml -- --plain /path/to/run
cargo run --manifest-path tui/Cargo.toml -- --plain-log xsdb.log /path/to/run
```

The binary is `tui/target/debug/fpgatest-tui` after a debug build. It accepts paths with spaces and Unicode characters, and resolves `latest` run symlinks. The TUI locates `tools/rpt_view.py` by walking upward from the executable, independently of the working directory. If the binary is moved away from the checkout, pass `--report-adapter /path/to/tools/rpt_view.py` when inspecting `.rpt` files.

The direct Rust dependencies are Ratatui 0.30.2 for terminal widgets and TestBackend, Crossterm 0.29.0 for keyboard events, serde_json 1.0.154 for recorded data, and unicode-width 0.2.3 for horizontal access to long Unicode lines. Cargo.lock fixes the complete dependency set.

A run may contain `result.json`, `run.json`, `manifest.json`, `reports.json`, `metrics.json`, `build.log`, `vivado.log`, `build.tcl`, `program.tcl`, `xsdb.log`, `hw_server.log` and `uart.log`. Missing files remain visible as unavailable. `manifest.json` takes precedence over the embedded `run.json` manifest; the embedded copy is used if the separate file is missing or malformed. Remote artifact paths are recorded references and are never opened by the TUI.

The TUI discovers local `*utilization*.rpt` and `*timing_summary*.rpt` files inside the selected run directory using Task 001's rules. It also shows recorded `reports.json` utilization and WNS summaries as separate report entries, without reopening their remote source paths. An explicit `--reports` file or directory uses Task 001's Python parser and is labeled `external input` when shown beside a run; this input takes precedence over automatic run report loading. Each report keeps its own source, stage and measurements. HLS estimates are not displayed as implemented resource usage. Python 3 is required for local `.rpt` parsing.

`run.json` holds remote execution events and is written before some local UART and visual checks. Its `ok` field and event counts are not a complete hardware validation verdict. When the run directory contains `result.json` (see [`docs/run-result.md`](../docs/run-result.md)), the second header row shows its recorded lifecycle, verdict, exit status and check summary, and the `Result` log source lists the recorded stages and checks. Success and failure colours are used only for a completed run with a recorded `pass` or `fail`. A `running` or `aborted` record, a missing file, a malformed file and an unsupported `schema_version` are each shown as having no final verdict, and the events, artifacts, reports and logs remain inspectable. A valid but incomplete run remains inspectable. A recorded test failure does not make the inspector exit with an error. Invalid input paths and explicit report parser failures exit with status 2.

When stdin or stdout is redirected, the application prints deterministic plain text and emits no full-screen control sequences. `--plain-log xsdb.log` (or a source name such as `XSDB`) adds only that recorded log's loaded content to plain output. Logs use a bounded one MiB tail; a notice states when content is omitted, and search covers only loaded content. Log source lines do not wrap. Use `h` and `l` to scroll horizontally through long lines, paths and details.

Run JSON files are limited to 16 MiB each. Larger or malformed files are reported as unavailable while independent data in the directory remains inspectable.

## Navigation

| Key | Action |
| --- | --- |
| Tab / Shift+Tab | Next / previous panel |
| Up / Down | Select or scroll |
| PageUp / PageDown | Move one viewport |
| Home / End | First / final viewport |
| Left / Right | Switch log or relevant resource/timing report source; the Reports browser retains every report |
| h / l | Scroll long content horizontally |
| Enter | Inspect an event or report, or load a selected run |
| Space | Toggle focused panel |
| /, Enter, Esc | Enter search, submit, cancel |
| n / N | Next / previous literal match in the current loaded panel |
| f | Toggle all events / failed steps and assertions |
| r | Open run browser |
| ? | Show help |
| Esc | Close focus or run browser, or quit from the main view |
| q / Ctrl+C | Quit from navigation mode |

At 110 columns and 30 rows or larger, the dashboard shows events, resources, details, timing, artifacts and logs together. Smaller supported terminals show the selected panel. Below 40 columns or 10 rows, the TUI asks for a resize and still accepts quit. The palette uses a petroleum-green background; Iosevka Term and IBM Plex Mono are suitable terminal fonts, but no font installation or terminal configuration is required.

## Synthetic demonstration and evidence

The files in `tui/fixtures` and `examples/reports/synthetic` are synthetic and do not record hardware validation. `20260101-120000-synthetic-fixture` is a run without `result.json`; the other fixture directories cover recorded pass, UART failure after a remote pass, a skipped visual check, an interrupted run, a build-only run, a malformed record and an unsupported schema version. From the repository root, run `cargo run --manifest-path tui/Cargo.toml -- tui/fixtures/20260101-120000-synthetic-fixture --reports examples/reports/synthetic` for the desktop dashboard, press Tab five times and Space for focused logs, or press `r` for the run browser. Use `cargo run --manifest-path tui/Cargo.toml -- --reports examples/reports/synthetic` for report-only mode.

The files in `tui/evidence` are SVG renderings of the actual Ratatui TestBackend cell buffers, not terminal screenshots; synthetic display paths are repository relative. Recreate them from the repository root with `FPGATEST_TUI_EVIDENCE_DIR="$PWD/tui/evidence" cargo test --manifest-path tui/Cargo.toml --locked write_visual_evidence_when_requested`.
