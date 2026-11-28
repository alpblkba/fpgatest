# Run result record

`result.json` records the outcome that `fpgatest run` or `fpgatest build` established for one run directory. It exists because `run.json` is written as soon as the remote agent answers, before the local UART assertions, measurements, resource budgets, comparisons and visual confirmations run and before the final PASS/FAIL count is printed. `run.json` therefore cannot say whether a run passed, and its `ok` field only states that the remote agent produced a result.

The Python execution engine in `fpgatest` remains the only place where checks are evaluated and the verdict is decided. The recorder (`RunResult` in `fpgatest`) stores those decisions at the points where the engine makes them. It does not parse log text, re-run assertions or infer anything from the presence of files. The offline TUI reads the record and never writes it.

## Location and persistence

The file is written to the run directory created by `RunLog`, next to the existing artifacts, for example `~/.fpgatest/logs/20261127-214500-calculator/result.json`. Commands that return before a run directory exists (a missing project argument, for example) write no record.

`RunLog` creates the directory with `os.mkdir`, which fails rather than reuse an existing directory. When a second command for the same project starts within the same second, it claims the first free name among `<timestamp>-<project>-2`, `-3` and so on, so no execution writes into another execution's directory or inherits its artifacts. The directory basename, suffix included, is the recorded `run_id`, and `latest` points at it. The suffix sorts after the unsuffixed name, so retention and the TUI run browser still order runs by start time; beyond nine collisions in one second, `-10` sorts before `-2`, and different projects started in the same second sort by project name rather than start order. Retention (`log.keep`) runs after allocation and never deletes the directory just created: that directory takes one of the `keep` slots, the other runs are pruned oldest-named first, and `keep` of 0 or less keeps only the current run. The guarantee is that no two runs share a directory while both exist. Once retention has deleted a directory, a later run can be allocated the same name, so a `run_id` is not unique across deleted history. It does not make concurrent operations on one physical board safe.

A first record with `lifecycle: "running"` is written immediately after the run directory is created. The record is replaced after each recorded stage and once more when the command returns, raises or is interrupted. Check entries are accumulated in memory and written with the next stage or the final record, not after every check.

Each write serializes the whole record into a temporary file named `.result.json.*` inside the run directory and then renames it over `result.json` with `os.replace`. A reader therefore sees either the previous complete record or the new complete record, never a partially written one. The temporary file is removed if serialization or the rename fails. No `fsync` is issued, so the record carries no guarantee across a power loss or operating-system crash.

If a write fails, `fpgatest` prints `result.json not updated: <reason>` once per command and continues. If printing that diagnostic fails too, the failure is discarded. The previous record stays in place. A recording failure never changes the exit status, never replaces an exception that is already propagating and never changes a verdict.

## Schema version 1

| Field | Presence | Meaning |
|---|---|---|
| `schema_version` | required | Integer `1`. Readers reject other values. |
| `operation` | required | `run` or `build`, the `fpgatest` subcommand. |
| `run_id` | required | Basename of the run directory, for example `20261127-214500-calculator`. |
| `lifecycle` | required | `running`, `completed` or `aborted`, see below. |
| `verdict` | required | `pass`, `fail` or `unavailable`, see below. |
| `exit_code` | required, nullable | Exit status the command returned. `null` while running and after an unhandled exception. |
| `counts` | required, nullable | `{"passed": N, "failed": N}` from the engine's own counters at the moment it printed PASS/FAIL. `null` when no verdict was established. |
| `stages` | required | Ordered list of `{"id", "status", "detail"}` entries. |
| `checks` | required | Ordered list of `{"source", "name", "status", "detail"}` entries. |
| `artifacts` | required | Sorted names of the regular files present in the run directory when the final record was written, relative to that directory. Empty until then. |
| `abort_reason` | only when `lifecycle` is `aborted` | `interrupted`, `early_exit` or `exception`. |
| `error` | optional | Exception text or diagnostic for an early termination, when the engine had one. |

No timestamps or durations are recorded. The run directory name already carries the start time chosen by `RunLog`, and nothing else in the current execution path measures elapsed time in a form worth preserving.

Paths inside `stages` and `checks` details, such as remote bitstream paths, are recorded text. They refer to the build server and are not local files.

## Lifecycle

`running` is the initial state. A record that still says `running` after the process is gone means the process ended without reaching any handler, for example through `SIGKILL` or a power loss. It does not show that a process is still alive, and it does not establish any outcome.

`completed` means the command reached its normal final decision. For `run` this is the point where the engine prints `PASS` or `FAIL` and returns 0 or 1. For `build` it is the point where the build outcome is known and the command returns 0 or 1.

`aborted` means the command ended before that point. `abort_reason` is `interrupted` for Ctrl-C (exit 130, whether `cmd_run` or `main()` handled it), `exception` for an exception that propagated out of the command (`exit_code` is `null` because Python, not `fpgatest`, decides the process status), and `early_exit` for every deliberate early return. Early returns keep their existing exit codes: 2 for operational errors such as an unreachable cable, a failed remote agent or an SSH failure, 3 when programming is refused because artifacts are stale or the Linux preflight fails, and 4 when a build started by `run` fails.

## Verdict

`verdict` is `pass` or `fail` only for a `completed` run operation. It is set from the same `failed` counter that selects the printed PASS/FAIL and the exit status 0/1, so it covers remote register tests, failed remote steps, an unfinished xsdb script, UART assertions, measurements, resource budgets, comparisons, visual confirmations and, on Linux targets, preflight checks and the target command.

In every other case the verdict is `unavailable`. This includes builds, which validate no hardware, and every aborted or running record. A successful remote execution, a successful `program_pl` step or an absence of failed checks is never recorded as a passing verdict on its own.

## Stages

A stage is an execution step whose outcome the engine observes directly. `status` is `ok`, `failed` or `skipped`. A stage that never ran is absent, which is different from `skipped`. `detail` is empty or holds the engine's own diagnostic.

| `id` | Recorded by | Meaning |
|---|---|---|
| `jtag_chain` | run, JTAG | Local cable opened and the chain scan found devices. |
| `uart_capture` | run, JTAG | Serial capture started, failed or was disabled with `--no-uart` or `uart.enabled = false`. |
| `build` | run, build | Remote build succeeded or failed. `run` records `skipped` with `not needed` when the artifacts were current, `needed; disabled by --no-build`, or `needed; build.enabled is false`. |
| `discovery` | run, build | The remote agent located the artifacts under test. |
| `coherence` | run, JTAG | Artifacts were current. `failed` with `refusing to program` ends the run with exit 3, and `failed` with `continued with --force` records an override. |
| `remote_execution` | run, JTAG | The remote agent returned a result with `ok: true`. |
| `remote.<name>` | run, JTAG | One entry per remote `step` event, for example `remote.program_pl`. Any status other than `ok` is `failed`, as the engine counts it. |
| `remote_script` | run, JTAG | Present only as `failed` when the xsdb script stopped before its `done` event. |
| `console`, `setup`, `preflight`, `deploy`, `command` | run, Linux | The serial console, setup commands, environment checks, file delivery and the target command. `command` appears only when the console itself failed while running it. |

Remote events of other kinds (`banner`, `note`, `testbegin`, `info`, `done` and any kind this version does not know) are not stages or checks and remain available in `run.json`.

## Checks

A check is a validation assertion. `source` is one of `register` (remote register test), `uart`, `measurement`, `resource`, `comparison`, `visual`, `preflight` or `command`. `status` is `pass`, `fail` or `skipped`. `name` is the test's configured name, or the pattern or prompt the engine already used when it has none, and `detail` is the text the engine printed beside it. Entries are recorded in evaluation order; names are not guaranteed to be unique, so the position identifies an entry.

`skipped` is recorded for a visual confirmation that was not asked because the session was not interactive or `--no-confirm` was given, that the operator skipped with `s` or end of input, or that was withheld because nothing was programmed. It is also recorded for register tests dropped in `pl-only` mode. Skipped checks count neither as passed nor as failed, as before.

Each `pass` or `fail` entry is appended at the same statement that increments the engine's counter, so the number of failed check entries never exceeds `counts.failed`. The counter can be larger, because failed remote steps and an unfinished xsdb script are counted as failures but recorded as stages.

Expected and observed values are not split into separate fields. Where the engine only has a diagnostic string, such as `want 0x0000002A got 0x00000028`, that string is the `detail`.

## Compatibility

Run directories written before this record existed have no `result.json` and are not modified or back-filled. `run.json`, `manifest.json`, `metrics.json` and `reports.json` keep their existing names, fields and meaning. The playbook schema and every command-line option are unchanged.

## TUI interpretation

`fpgatest-tui` shows the record in the second header row and as the `Result` source in the Logs panel, reached with Left and Right. Plain output prints the same summary on a `Result:` line, and `--plain-log Result` prints the stages and checks.

| Record | Header | Colour |
|---|---|---|
| `completed`, `pass` | `recorded verdict PASS` with exit status, counts and check summary | success |
| `completed`, `fail` | `recorded verdict FAIL` with failed stages | failure |
| `completed`, `unavailable` | `completed; no hardware verdict recorded` | normal |
| `running` | `record still marked running; no final outcome recorded` | warning |
| `aborted` | `aborted (<reason>); no final verdict` | warning |
| no `result.json` | `Remote events only; final UART/visual verdict unavailable` | warning |
| malformed JSON, not an object, unsupported `schema_version`, or an invalid schema 1 record | `result.json unusable; remote events only, final verdict unavailable`, with the reason as a notice | warning |

Before a schema 1 record is shown, the reader checks it against this document: every required field is present with its documented type and values, stage and check entries have `id`/`source`, `name`, `status` and `detail` strings with documented statuses, `artifacts` holds names, and `abort_reason` appears exactly on aborted records. It then accepts only the combinations `RunResult` writes: a completed `run` with `pass`, exit 0 and `counts.failed` 0; a completed `run` with `fail`, exit 1 and `counts.failed` above 0; a completed `build` with exit 0 or 1, no verdict and no counts; a `running` record with no exit code, verdict or counts; and an `aborted` record with no verdict or counts whose exit code is `null` for `exception`, 130 for `interrupted` and another nonzero value for `early_exit`. Anything else is reported as `invalid schema 1 record: <reason>`, which is distinct from `unsupported schema_version N`. The reader does not recount checks, because the engine's failure counter also includes failed remote steps. Unknown additional fields are accepted.

The remote events panel keeps its own per-event status, so a passing `program_pl` step stays green under a FAIL header. An unusable record does not stop the events, manifest, reports or logs from loading. All recorded strings are passed through the TUI's control-character neutralisation before display.

## Verification and limitations

`python3 test_result.py` drives the real `cmd_run` and `cmd_build` with fake cable, SSH, remote agent and serial port objects. It covers atomic replacement and failed writes, passing and failing runs, a remote pass followed by a UART failure, skipped visual checks, unknown remote event kinds, early exits with codes 2 and 3, Ctrl-C during the remote run and during local checks, an unexpected exception, a recording failure during an exception, a failure while printing that diagnostic, build-only runs, a needed build disabled in the config, two Linux target paths, three run and build commands for one project within one fixed timestamp, and retention with `keep` of 0, 1 and 3 for repeated and differently sorting project names at one timestamp. `cargo test --manifest-path tui/Cargo.toml --locked` covers loading, schema 1 validation with missing fields, wrong types and contradictory lifecycle, verdict, exit status and counter combinations, unsupported versions and rendering.

Ctrl-C or an exception during the local checks of a JTAG run propagates out of `cmd_run` before `uart.log` is written, the serial capture is stopped and the local XVC server is shut down. The record is marked `aborted` correctly, but `uart.log` is missing from that run directory. This cleanup behaviour predates the record and is unchanged.

None of this was exercised on an FPGA board, a real serial port, JTAG hardware or a build server. The record states what the engine decided under the recorded conditions. It does not prove hardware correctness, it is not signed, and it carries no integrity or authenticity guarantee. An exception or interrupt raised while a stage is in progress leaves that stage absent rather than failed, because the engine never decided its outcome.

The synthetic fixtures in `tui/fixtures/20260102-*` to `20260106-*` were produced by running the real recorder through the fakes in `test_result.py`, then renaming the run directories. `20260107-*` and `20260108-*` are hand-written malformed and unsupported-version records. None of them is a hardware result. Inspect them with, for example:

```sh
cargo run --manifest-path tui/Cargo.toml -- tui/fixtures/20260103-120000-synthetic-uart-fail
cargo run --manifest-path tui/Cargo.toml -- --plain-log Result tui/fixtures/20260105-120000-synthetic-interrupted
cargo run --manifest-path tui/Cargo.toml -- --runs tui/fixtures
```
