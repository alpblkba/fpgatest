"""
Hardware-free test of result.json: the recorder's persistence and its integration with `fpgatest run` and `fpgatest build`.

The JTAG cable, SSH session, remote agent and serial port are replaced with small fakes, so every scenario drives the real cmd_run and cmd_build control flow without touching a board or a server. Every remote result, UART buffer and run directory used here is synthetic.

Run: python3 test_result.py
"""
import argparse, builtins, contextlib, io, json, os, re, shutil, sys, tempfile
import importlib.machinery, importlib.util

os.environ["FPGATEST_NO_REEXEC"] = "1"
_spec = importlib.util.spec_from_loader(
    "ftresult", importlib.machinery.SourceFileLoader("ftresult", "./fpgatest"))
cli = importlib.util.module_from_spec(_spec)
sys.modules["ftresult"] = cli
_spec.loader.exec_module(cli)
import xvcd

PASS = FAIL = 0

def check(name, cond, detail=""):
    global PASS, FAIL
    if cond: PASS += 1; print(f"  PASS  {name}")
    else:    FAIL += 1; print(f"  FAIL  {name}  -- {detail}")


SCRATCH = tempfile.mkdtemp(prefix="fpgatest-result-test-")


# ------------------------------------------------------------------ fakes

class FakeServer:
    def __init__(self):
        self.cable = argparse.Namespace(
            scan_chain=lambda: [0x23727093],
            stats={"shifts": 100, "bits": 4096, "connections": 1, "trace": []})
    def shutdown(self):
        pass


class FakeUart:
    text_value = ""
    fault = None            # raised from wait_for, to interrupt local checks
    def __init__(self, port, baud):
        pass
    @staticmethod
    def autodetect():
        return "/dev/synthetic-uart"
    def start(self):
        pass
    def wait_for(self, pattern, timeout):
        if FakeUart.fault:
            raise FakeUart.fault
        return re.search(pattern, FakeUart.text_value) is not None
    def extract(self, pattern, timeout):
        m = re.search(pattern, FakeUart.text_value)
        return m and (m.group(1) if m.groups() else m.group())
    def text(self):
        return FakeUart.text_value
    def stop(self):
        pass


class FakeSsh:
    outcome = None          # the remote result dict, or an exception to raise
    def __init__(self, host):
        pass
    def connect(self):
        pass
    def forward_remote(self, port):
        return 40000
    def close(self):
        pass
    def run(self, cmd, **kw):
        if isinstance(FakeSsh.outcome, BaseException):
            raise FakeSsh.outcome
        return FakeSsh.outcome


MANIFEST = {"ok": True, "bit": "/remote/synthetic/top.bit", "bit_source": "impl_1",
            "bit_sha256": "0" * 64, "xsa": "/remote/synthetic/top.xsa", "elf": None,
            "coherent": True}
cli.Ssh = FakeSsh
cli.UartCapture = FakeUart
cli._prepare_remote = lambda ssh, cfg: None
cli._discover = lambda ssh, cfg, project: dict(MANIFEST)
cli._reports = lambda ssh, cfg, project: {"ok": False}
cli.remote_json = lambda proc: proc
cli._free_local_port = lambda: 40000
xvcd.serve = lambda *a, **kw: FakeServer()


def config(tests):
    cfg = {k: dict(v) for k, v in cli.DEFAULTS.items()}
    cfg.update(tests=tests, setup=[], preflight=[], deploy=[])
    cfg["log"]["dir"] = SCRATCH
    cfg["uart"]["settle_s"] = 0
    return cfg


def run_args(project, **kw):
    base = dict(host="synthetic-host", project=project, only=None, mode="bit",
                no_elf=False, build=False, no_build=True, verbose=False,
                no_uart=False, no_confirm=True, show_uart=False, port=None,
                command=None, emit_tcl=False, force=False)
    base.update(kw)
    return argparse.Namespace(**base)


def events(*items):
    return [{"kind": k, "name": n, "status": s, "detail": d} for k, n, s, d in items]


PROGRAMMED = [("step", "program_pl", "ok", "-")]
DONE = [("done", "script", "ok", "-")]


def scenario(project, tests, remote, uart_text="", **kw):
    """Run cmd_run against the fakes; return (exit, stdout, result.json, raised)."""
    FakeSsh.outcome = remote
    FakeUart.text_value = uart_text
    out, raised, rc = io.StringIO(), None, None
    with contextlib.redirect_stdout(out):
        try:
            rc = cli.cmd_run(run_args(project, **kw), config(tests), None)
        except BaseException as exc:
            raised = exc
    FakeUart.fault = None
    return rc, out.getvalue(), load(project), raised


def run_dir(project):
    hits = sorted(d for d in os.listdir(SCRATCH)
                  if re.fullmatch(rf"\d{{8}}-\d{{6}}-{re.escape(project)}(-\d+)?", d))
    return os.path.join(SCRATCH, hits[-1]) if hits else None


def load(project):
    d = run_dir(project)
    if not d or not os.path.exists(os.path.join(d, "result.json")):
        return None
    with open(os.path.join(d, "result.json")) as fh:
        return json.load(fh)


def final_line(text):
    lines = [l for l in text.splitlines() if "passed," in l and "failed" in l]
    return re.sub(r"\x1b\[[0-9;]*m", "", lines[-1]) if lines else ""


# ------------------------------------------------------------- persistence

print("\npersistence:")
rl = cli.RunLog(SCRATCH, "persist", keep=50)
with open(rl.path("uart.log"), "w") as fh:
    fh.write("synthetic uart\n")
res = cli.RunResult("run")
res.attach(rl)
with open(rl.path("result.json")) as fh:
    first = json.load(fh)
check("attaching writes a running record at once",
      first["lifecycle"] == "running" and first["verdict"] == "unavailable"
      and first["exit_code"] is None, first)
check("the record names its schema version and run directory",
      first["schema_version"] == 1 and first["run_id"] == os.path.basename(rl.dir)
      and first["operation"] == "run", first)

res.stage("discovery", "ok")
res.doc["checks"].append({"unserializable": object()})
buf = io.StringIO()
with contextlib.redirect_stdout(buf):
    res.save()
    res.save()
with open(rl.path("result.json")) as fh:
    kept = json.load(fh)
check("a serialization failure leaves the previous record in place",
      [s["id"] for s in kept["stages"]] == ["discovery"], kept["stages"])
check("the failure is reported, once", buf.getvalue().count("result.json not updated") == 1,
      buf.getvalue())
check("no temporary file is left behind",
      not [n for n in os.listdir(rl.dir) if n.startswith(".result.json.")], os.listdir(rl.dir))
res.doc["checks"].pop()

real_replace = os.replace
def failing_replace(a, b):
    raise OSError("synthetic replace failure")
os.replace = failing_replace
with contextlib.redirect_stdout(io.StringIO()):
    res.stage("coherence", "ok")
os.replace = real_replace
with open(rl.path("result.json")) as fh:
    kept = json.load(fh)
check("a failed rename keeps the old record and removes the temporary file",
      [s["id"] for s in kept["stages"]] == ["discovery"]
      and not [n for n in os.listdir(rl.dir) if n.startswith(".result.json.")], kept)

res.verdict(3, 0)
res.finish(0)
with open(rl.path("result.json")) as fh:
    done = json.load(fh)
check("a successful replacement carries the final state",
      done["lifecycle"] == "completed" and done["verdict"] == "pass"
      and done["exit_code"] == 0 and done["counts"] == {"passed": 3, "failed": 0}, done)
check("artifacts are relative names of files in the run directory",
      done["artifacts"] == ["uart.log"], done["artifacts"])
with open(rl.path("uart.log")) as fh:
    check("unrelated artifacts are not modified", fh.read() == "synthetic uart\n")

orphan = cli.RunResult("run")
orphan.finish(2)
check("a command that ends before its run directory exists records nothing",
      orphan.runlog is None)


# --------------------------------------------------------- execution semantics

print("\nexecution semantics:")
REG = [{"name": "result register", "ops": [["expect", "0x0", "0x2A"]]}]
UART = [{"name": "banner", "uart_expect": "RESULT: PASS", "timeout_s": 0}]
VISUAL = [{"name": "display", "confirm": "Do the digits read 42?"}]

rc, out, r, _ = scenario("allpass", REG + UART, {"ok": True, "events": events(
    *PROGRAMMED, ("test", "result register", "pass", "0x0000002A"), *DONE)},
    uart_text="RESULT: PASS\n")
check("a passing run exits 0 and prints PASS",
      rc == 0 and final_line(out) == "PASS  2 passed, 0 failed", (rc, final_line(out)))
check("...and records a completed pass with the engine's counters",
      r["lifecycle"] == "completed" and r["verdict"] == "pass" and r["exit_code"] == 0
      and r["counts"] == {"passed": 2, "failed": 0}, r)
check("remote and local checks are both recorded",
      [(c["source"], c["status"]) for c in r["checks"]]
      == [("register", "pass"), ("uart", "pass")], r["checks"])
check("the programming step is a stage, not a check",
      {"id": "remote.program_pl", "status": "ok", "detail": ""} in r["stages"]
      and all(c["name"] != "program_pl" for c in r["checks"]), r["stages"])

rc, out, r, _ = scenario("uartfail", REG + UART, {"ok": True, "events": events(
    *PROGRAMMED, ("test", "result register", "pass", "0x0000002A"), *DONE)},
    uart_text="RESULT: FAIL\n")
check("remote success followed by a UART failure exits 1",
      rc == 1 and final_line(out) == "FAIL  1 passed, 1 failed", (rc, final_line(out)))
check("...and is recorded as a failing verdict",
      r["verdict"] == "fail" and r["exit_code"] == 1
      and r["stages"][[s["id"] for s in r["stages"]].index("remote_execution")]["status"] == "ok"
      and {"source": "uart", "name": "banner", "status": "fail",
           "detail": "never saw /RESULT: PASS/ in 0s"} in r["checks"], r)

rc, out, r, _ = scenario("regfail", REG, {"ok": True, "events": events(
    *PROGRAMMED, ("test", "result register", "fail", "want 0x0000002A got 0x00000028"), *DONE)})
check("a failed register assertion fails the run",
      rc == 1 and r["verdict"] == "fail"
      and r["checks"][0]["detail"] == "want 0x0000002A got 0x00000028", r)

rc, out, r, _ = scenario("skipvisual", VISUAL, {"ok": True, "events": events(*PROGRAMMED, *DONE)})
check("a skipped visual check is recorded as skipped, not passed",
      rc == 0 and r["checks"] == [{"source": "visual", "name": "display",
                                   "status": "skipped", "detail": "not interactive"}]
      and r["counts"] == {"passed": 0, "failed": 0}, r)

rc, out, r, _ = scenario("unprogrammed", VISUAL, {"ok": True, "events": events(
    ("step", "program_pl", "fail", "no targets"), *DONE)})
check("an unprogrammed board skips visual checks and fails on the step",
      rc == 1 and r["verdict"] == "fail"
      and r["checks"][0]["detail"] == "nothing was programmed"
      and {"id": "remote.program_pl", "status": "failed", "detail": "no targets"} in r["stages"], r)

rc, out, r, _ = scenario("unknownkind", [], {"ok": True, "events": events(
    *PROGRAMMED, ("mystery", "future", "fail", "?"), ("info", "ps_init", "skipped", "no-xsa"),
    *DONE)})
check("unknown remote event kinds stay neutral",
      rc == 0 and r["verdict"] == "pass" and r["checks"] == [], (rc, r))

rc, out, r, _ = scenario("unfinished", [], {"ok": True, "events": events(*PROGRAMMED)})
check("a script that stops early fails, with the reason as a stage",
      rc == 1 and {"id": "remote_script", "status": "failed",
                   "detail": "the xsdb script stopped before it finished"} in r["stages"], r)

rc, out, r, _ = scenario("remoteerr", REG, {"ok": False, "error": "synthetic agent error"})
check("a remote failure keeps exit 2 and records no verdict",
      rc == 2 and r["lifecycle"] == "aborted" and r["abort_reason"] == "early_exit"
      and r["verdict"] == "unavailable" and r["exit_code"] == 2 and r["counts"] is None, r)
check("...and names the failed stage",
      r["stages"][-1] == {"id": "remote_execution", "status": "failed",
                          "detail": "synthetic agent error"}, r["stages"])

rc, out, r, _ = scenario("timeout", REG, RuntimeError("synthetic ssh timeout"))
check("an exception in the remote phase keeps exit 2 and its message",
      rc == 2 and r["lifecycle"] == "aborted" and r["error"] == "synthetic ssh timeout", r)

orig_discover = cli._discover
cli._discover = lambda ssh, cfg, project: dict(MANIFEST, coherent=False)
rc, out, r, _ = scenario("stale", REG, {"ok": True, "events": []})
check("a refused programming keeps exit 3 without a verdict",
      rc == 3 and r["verdict"] == "unavailable"
      and r["stages"][-1]["id"] == "coherence" and r["stages"][-1]["status"] == "failed", r)
cli._discover = orig_discover

rc, out, r, _ = scenario("typo", REG, None, only="no such test")
check("--only matching nothing keeps exit 2 and records why",
      rc == 2 and r["lifecycle"] == "aborted" and "matched no test" in r["error"], r)

with contextlib.redirect_stdout(io.StringIO()):
    rc = cli.cmd_run(run_args(""), config([]), None)
check("no project means exit 2 and no run directory or record", rc == 2)


# ------------------------------------------------------------------ interruption

print("\ninterruption:")
rc, out, r, _ = scenario("ctrlc", REG, KeyboardInterrupt())
check("Ctrl-C during the remote run keeps exit 130 and records an interruption",
      rc == 130 and r["lifecycle"] == "aborted" and r["abort_reason"] == "interrupted"
      and r["verdict"] == "unavailable", r)

FakeUart.fault = KeyboardInterrupt()
rc, out, r, raised = scenario("ctrlclocal", REG + UART, {"ok": True, "events": events(
    *PROGRAMMED, ("test", "result register", "pass", "0x0000002A"), *DONE)})
check("Ctrl-C during local checks still propagates to main()",
      isinstance(raised, KeyboardInterrupt), raised)
check("...and the record keeps the evidence gathered so far, with no verdict",
      r["lifecycle"] == "aborted" and r["abort_reason"] == "interrupted"
      and r["verdict"] == "unavailable"
      and r["checks"] == [{"source": "register", "name": "result register",
                           "status": "pass", "detail": "0x0000002A"}], r)

FakeUart.fault = ValueError("synthetic local fault")
rc, out, r, raised = scenario("crash", UART, {"ok": True, "events": events(*PROGRAMMED, *DONE)})
check("an unexpected exception is re-raised unchanged",
      isinstance(raised, ValueError) and str(raised) == "synthetic local fault", raised)
check("...and recorded with no exit code and no verdict",
      r["abort_reason"] == "exception" and r["exit_code"] is None
      and r["error"] == "ValueError: synthetic local fault" and r["verdict"] == "unavailable", r)

real_mkstemp = tempfile.mkstemp
def failing_mkstemp(*a, **kw):
    raise OSError("synthetic disk full")
tempfile.mkstemp = failing_mkstemp
FakeUart.fault = ValueError("original failure")
rc, out, r, raised = scenario("diskfull", UART, {"ok": True, "events": events(*PROGRAMMED, *DONE)})
tempfile.mkstemp = real_mkstemp
check("a recording failure does not replace the original exception",
      isinstance(raised, ValueError) and str(raised) == "original failure", raised)
check("...and is itself reported", "result.json not updated: synthetic disk full" in out)

tempfile.mkstemp = failing_mkstemp
rc, out, r, _ = scenario("diskfull3", REG, {"ok": True, "events": events(
    *PROGRAMMED, ("test", "result register", "fail", "want 1 got 0"), *DONE)})
tempfile.mkstemp = real_mkstemp
check("a recording failure does not change the exit status", rc == 1 and r is None, (rc, r))

real_warn = cli.warn
def broken_warn(text):
    raise OSError("synthetic closed stdout")
cli.warn = broken_warn
tempfile.mkstemp = failing_mkstemp
FakeUart.fault = ValueError("original failure")
rc, out, r, raised = scenario("brokenwarn", UART, {"ok": True, "events": events(*PROGRAMMED, *DONE)})
tempfile.mkstemp = real_mkstemp
cli.warn = real_warn
check("a failure while reporting a recording failure does not replace the original exception",
      isinstance(raised, ValueError) and str(raised) == "original failure", raised)


# ------------------------------------------------------- run-directory allocation

print("\nrun-directory allocation:")
real_strftime = cli.time.strftime
cli.time.strftime = lambda fmt, *a: "20260101-120000"
rc1, _, first, _ = scenario("same", REG + UART, {"ok": True, "events": events(
    *PROGRAMMED, ("test", "result register", "pass", "0x0000002A"), *DONE)},
    uart_text="RESULT: PASS\n")
cli.do_build = lambda *a, **kw: True
with contextlib.redirect_stdout(io.StringIO()):
    rc2 = cli.cmd_build(argparse.Namespace(host="synthetic-host", project="same",
                                           force=False, verbose=False), config([]), None)
rc3, _, third, _ = scenario("same", REG, {"ok": True, "events": events(
    *PROGRAMMED, ("test", "result register", "fail", "want 1 got 0"), *DONE)})
cli.time.strftime = real_strftime
dirs = sorted(d for d in os.listdir(SCRATCH) if "-same" in d)
check("three runs in one second get three directories, the first keeping the plain name",
      dirs == ["20260101-120000-same", "20260101-120000-same-2", "20260101-120000-same-3"], dirs)
def read(d, name="result.json"):
    with open(os.path.join(SCRATCH, d, name)) as fh:
        return fh.read() if not name.endswith(".json") else json.load(fh)
r1, r2, r3 = (read(d) for d in dirs)
check("the first run's record is not overwritten",
      r1["run_id"] == dirs[0] and r1["operation"] == "run" and r1["verdict"] == "pass"
      and read(dirs[0], "uart.log") == "RESULT: PASS\n", r1)
check("the build gets its own record and inherits none of the run's artifacts",
      rc2 == 0 and r2["run_id"] == dirs[1] and r2["operation"] == "build"
      and r2["artifacts"] == ["manifest.json"]
      and not os.path.exists(os.path.join(SCRATCH, dirs[1], "uart.log")), r2)
check("a later run records its own verdict under its own directory name",
      rc3 == 1 and r3["run_id"] == dirs[2] and r3["verdict"] == "fail"
      and r3["artifacts"] == ["manifest.json", "run.json", "uart.log"]
      and read(dirs[2], "uart.log") == "", r3)
check("`latest` follows the newest allocation",
      os.path.realpath(os.path.join(SCRATCH, "latest"))
      == os.path.realpath(os.path.join(SCRATCH, dirs[2])))


print("\nretention:")
def runs_in(base):
    return sorted(d for d in os.listdir(base) if d[0].isdigit())
def allocate(base, projects, keep):
    real = cli.time.strftime
    cli.time.strftime = lambda fmt, *a: "20260101-120000"
    try:
        logs = []
        for project in projects:
            rl = cli.RunLog(base, project, keep=keep)
            res = cli.RunResult("run")
            with contextlib.redirect_stdout(io.StringIO()):
                res.attach(rl)
            logs.append(rl)
            name = os.path.basename(rl.dir)
            retained = runs_in(base)
            record = None
            if os.path.isfile(rl.path("result.json")):
                with open(rl.path("result.json")) as fh:
                    record = json.load(fh)
            check(f"keep={keep} allocation {len(logs)} keeps its directory, latest link and matching result.json",
                  os.path.isdir(rl.dir) and len(retained) == min(len(logs), max(keep, 1))
                  and name in retained and os.path.realpath(os.path.join(base, "latest")) == os.path.realpath(rl.dir)
                  and record is not None and record.get("run_id") == name,
                  (retained, name, record and record.get("run_id")))
        return logs
    finally:
        cli.time.strftime = real
for label, projects in (("three same-project runs", ["same", "same", "same"]),
                        ("a project sorting before the previous one", ["zeta", "alpha"])):
    base = tempfile.mkdtemp(dir=SCRATCH)
    logs = allocate(base, projects, keep=1)
    current = logs[-1]
    name = os.path.basename(current.dir)
    if projects == ["same", "same", "same"]:
        check("the third same-project run reclaims the pruned plain name",
              [os.path.basename(rl.dir) for rl in logs]
              == ["20260101-120000-same", "20260101-120000-same-2", "20260101-120000-same"])
    check(f"{label}, keep=1: only the current directory remains", runs_in(base) == [name],
          (runs_in(base), name))
    check(f"{label}, keep=1: its result.json was written",
          os.path.isfile(current.path("result.json")))
    check(f"{label}, keep=1: `latest` resolves to it",
          os.path.realpath(os.path.join(base, "latest")) == os.path.realpath(current.dir))
base = tempfile.mkdtemp(dir=SCRATCH)
logs = allocate(base, ["same", "same", "same", "alpha"], keep=3)
check("keep=3 keeps the current run plus the two newest-named others",
      runs_in(base) == ["20260101-120000-alpha", "20260101-120000-same-2",
                        "20260101-120000-same-3"], runs_in(base))
retained_ids = []
for name in runs_in(base):
    with open(os.path.join(base, name, "result.json")) as fh:
        retained_ids.append((name, json.load(fh).get("run_id")))
check("keep=3 leaves each retained run's result.json under its own name",
      all(name == run_id for name, run_id in retained_ids), retained_ids)
base = tempfile.mkdtemp(dir=SCRATCH)
current = allocate(base, ["same", "same"], keep=0)[-1]
check("keep=0 keeps only the current run instead of deleting it",
      runs_in(base) == [os.path.basename(current.dir)]
      and os.path.isfile(current.path("result.json")), runs_in(base))


# ------------------------------------------------------------- local checks

print("\nlocal check recording:")
for answer, status, counted in (("y", "pass", (1, 0)), ("n", "fail", (0, 1)), ("s", "skipped", (0, 0))):
    checks = []
    real_stdin, real_input = sys.stdin, builtins.input
    sys.stdin = argparse.Namespace(isatty=lambda: True)
    builtins.input = lambda prompt: answer
    with contextlib.redirect_stdout(io.StringIO()):
        p, f, _ = cli.evaluate_tests(VISUAL, None, {}, settle_s=0, checks=checks)
    sys.stdin, builtins.input = real_stdin, real_input
    check(f"visual answer {answer!r} keeps its meaning and is recorded as {status}",
          (p, f) == counted and checks[0]["status"] == status, (p, f, checks))

checks = []
with contextlib.redirect_stdout(io.StringIO()):
    p, f, _ = cli.evaluate_tests(UART + [{"name": "ms", "uart_extract": r"t=([0-9.]+)",
                                          "max": 5}], None, {}, settle_s=0, checks=checks)
check("missing UART capture fails its checks, counted and recorded alike",
      (p, f) == (0, 2) and [c["status"] for c in checks] == ["fail", "fail"], checks)
check("recorded fail entries agree with the returned counter",
      sum(c["status"] == "fail" for c in checks) == f)


# --------------------------------------------------------------------- build

print("\nbuild-only:")
def build_args(project):
    return argparse.Namespace(host="synthetic-host", project=project, force=False, verbose=False)
orig_do_build = cli.do_build
for project, okay, want in (("buildok", True, 0), ("buildfail", False, 1)):
    cli.do_build = lambda *a, okay=okay, **kw: okay
    with contextlib.redirect_stdout(io.StringIO()):
        rc = cli.cmd_build(build_args(project), config([]), None)
    r = load(project)
    check(f"build {'success' if okay else 'failure'} exits {want} with no hardware verdict",
          rc == want and r["operation"] == "build" and r["lifecycle"] == "completed"
          and r["verdict"] == "unavailable" and r["exit_code"] == want
          and r["stages"][0] == {"id": "build", "status": "ok" if okay else "failed",
                                 "detail": ""}, r)
cli.do_build = orig_do_build

cfg = config(REG)
cfg["build"]["enabled"] = False
cli._discover = lambda ssh, c, project: dict(MANIFEST, coherent=False)
FakeSsh.outcome = None
with contextlib.redirect_stdout(io.StringIO()):
    rc = cli.cmd_run(run_args("cfgnobuild", no_build=False), cfg, None)
cli._discover = orig_discover
r = load("cfgnobuild")
check("a needed build disabled in the config is not recorded as 'not needed'",
      rc == 3 and {"id": "build", "status": "skipped",
                   "detail": "needed; build.enabled is false"} in r["stages"], r)


# ------------------------------------------------------------------- linux

print("\nlinux target:")
class FakeConsole:
    replies = {}
    def __init__(self, *a, **kw):
        self.prompt = "=> "
    def connect(self, timeout):
        pass
    def run(self, cmd, timeout=60):
        return FakeConsole.replies.get(cmd, (0, ""))
cli.LinuxConsole = FakeConsole
cli.UBootConsole = FakeConsole
FakeUart.mark = lambda self: 0
FakeUart.expect = lambda self, pattern, timeout, since=0: False
FakeUart.write = lambda self, data: None

def linux(project, preflight, replies, command="./app"):
    cfg = config([])
    cfg["target"]["kind"] = "linux"
    cfg["target"]["command"] = command
    cfg["preflight"] = preflight
    FakeConsole.replies = replies
    with contextlib.redirect_stdout(io.StringIO()):
        rc = cli.cmd_run(run_args(project, port="/dev/synthetic-uart"), cfg, None)
    return rc, load(project)

rc, r = linux("lxpre", [{"name": "kernel", "command": "uname -r", "expect": "xilinx"}],
              {"uname -r": (0, "5.15.0-generic")})
check("a failed preflight keeps exit 3 and records the check without a verdict",
      rc == 3 and r["verdict"] == "unavailable" and r["checks"][0]["source"] == "preflight"
      and r["checks"][0]["status"] == "fail" and r["stages"][-1]["id"] == "preflight", r)
rc, r = linux("lxcmd", [], {"./app": (1, "")})
check("a failing target command fails the run and is recorded as a check",
      rc == 1 and r["verdict"] == "fail"
      and r["checks"] == [{"source": "command", "name": "./app", "status": "fail",
                           "detail": "exit 1"}], r)


shutil.rmtree(SCRATCH)
print(f"\n{PASS} passed, {FAIL} failed")
sys.exit(1 if FAIL else 0)
