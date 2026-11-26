#!/usr/bin/env python3
"""Tests for tools/rpt_view.py.

Hardware-independent: creates temporary report files (including a negative-WNS timing fixture copied from test_build.py), runs the viewer as a subprocess and checks its observable output. Run: python3 test_rpt_view.py
"""
import html
import json
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
VIEWER = os.path.join(HERE, "tools", "rpt_view.py")
FIXTURE_DIR = os.path.join(HERE, "examples", "reports", "synthetic")
UTIL_FIXTURE = os.path.join(FIXTURE_DIR, "top_utilization_placed.rpt")
TIMING_FIXTURE = os.path.join(FIXTURE_DIR, "top_timing_summary_routed.rpt")
MD_SEPARATOR = "| --- | --- | --- | --- | --- |"

PASS = FAIL = 0


def check(name, cond, detail=""):
    global PASS, FAIL
    if cond:
        PASS += 1
        print(f"  PASS  {name}")
    else:
        FAIL += 1
        print(f"  FAIL  {name}  -- {detail}")


def run(*args, cwd=None):
    return subprocess.run([sys.executable, VIEWER, *args],
                          capture_output=True, text=True, cwd=cwd)


def tmpfile(name, content=None, copy=None):
    d = tempfile.mkdtemp()
    path = os.path.join(d, name)
    if copy:
        shutil.copy(copy, path)
    if content is not None:
        with open(path, "w") as fh:
            fh.write(content)
    return path


def util_row(name, used, fixed, avail, pct):
    return f"| {name:<20} | {used:>4} | {fixed:>5} | {avail:>10} | {pct:>5} |"


def all_formats(name, args, want):
    """Assert the same marker appears in terminal, Markdown and HTML output."""
    results = [run(*args), run("--md", *args), run("--html", *args)]
    check(f"{name} in every output format",
          all(want(x) for x in results), [x.returncode for x in results])


print("terminal output:")
out = run(UTIL_FIXTURE)
check("viewer exits 0", out.returncode == 0, out.returncode)
text = out.stdout
check("LUT used value is present", "8321" in text, text)
check("LUT available value is present", "14400" in text, text)
check("FF row is present", "9002" in text and "31.26" in text, text)
check("BRAM row is present", "28" in text and "56.00" in text and "50" in text, text)
check("DSP row is present", "40" in text and "60.61" in text and "66" in text, text)
check("source path is shown", "top_utilization_placed.rpt" in text, text)
out = run("--json", UTIL_FIXTURE)
record = json.loads(out.stdout)[0] if out.returncode == 0 else {}
check("JSON interface preserves normalized report data", record.get("kind") == "utilization" and record.get("util", {}).get("lut", {}).get("used") == 8321 and record.get("path") == UTIL_FIXTURE, out.stderr)
check("a fixed-width 20 character bar is rendered",
      "[" + "#" * 12 + "-" * 8 + "]" in text, text)

print("\ntiming output:")
out = run(TIMING_FIXTURE)
text = out.stdout
check("positive WNS is reported", "1.234" in text and "MET" in text, text)
check("positive WNS is not reported as VIOLATED", "VIOLATED" not in text, text)

out = run(tmpfile("top_timing_summary_routed.rpt",
                  "    WNS(ns)\n    -------\n     -0.512\n"))
check("negative WNS is reported as VIOLATED",
      "0.512" in out.stdout and "VIOLATED" in out.stdout, out.stdout)

print("\nnonstandard filenames (explicit files):")
out = run(tmpfile("custom_name.rpt", copy=TIMING_FIXTURE))
check("an explicitly supplied timing report with a nonstandard filename is recognized by content",
      "1.234" in out.stdout and "MET" in out.stdout and "8321" not in out.stdout,
      out.stdout)
out = run(tmpfile("weird_name.rpt", copy=UTIL_FIXTURE))
check("an explicitly supplied utilization report with a nonstandard filename is recognized by content",
      "8321" in out.stdout and "57.78" in out.stdout and "1.234" not in out.stdout,
      out.stdout)
unrecognized = tmpfile("weird_name.rpt", "no recognizable vivado report content\n")
out = run(unrecognized)
check("a nonstandard-named report with unrecognized contents reports no supported data",
      out.returncode == 0
      and "No supported report data found" in out.stdout, out.stdout)
out = run("--md", unrecognized)
check("unrecognized-only markdown output renders its per-report diagnostic",
      out.returncode == 0
      and "No supported report data found" in out.stdout
      and "weird_name.rpt" in out.stdout.replace("|", ""), out.stdout)
out = run("--html", unrecognized)
check("unrecognized-only html output renders its per-report diagnostic in a valid document",
      out.returncode == 0 and "<!DOCTYPE html>" in out.stdout
      and "No supported report data found" in out.stdout, out.stdout)
out = run("--md", tmpfile("both.rpt",
                          open(TIMING_FIXTURE).read()
                          + open(UTIL_FIXTURE).read()))
check("both recognized sections are kept when a report contains both",
      "57.78" in out.stdout and "1.234" in out.stdout
      and "Implementation utilization" in out.stdout
      and "Implementation timing" in out.stdout, out.stdout)
# A malformed timing report must not be reinterpreted as utilization.
out = run(tmpfile("top_timing_summary_routed.rpt", "garbage\n"))
check("a malformed timing report is not reinterpreted as utilization",
      out.returncode == 0 and "not found" in out.stdout
      and "8321" not in out.stdout and "1.234" not in out.stdout, out.stdout)
out = run(tmpfile("partial_top_utilization_placed.rpt", "garbage\n"))
check("a standard utilization filename keeps utilization classification with unrecognizable content",
      out.returncode == 0 and "Resource utilization: not found" in out.stdout
      and "No supported report data found" not in out.stdout, out.stdout)
out = run("--md", tmpfile("top_utilization_placed.rpt", "garbage\n"))
check("empty utilization Markdown table retains its header",
      out.returncode == 0 and "| Resource | Used | Available | Util % | Source |" in out.stdout
      and "| LUT | not found |" in out.stdout, out.stdout)

print("\nunsupported report types:")
csynth = tmpfile("custom.rpt", "Vitis HLS Release\nPerformance Estimates\n")
out = run(csynth)
check("an explicitly supplied C-synthesis report produces a clear diagnostic",
      out.returncode == 0 and "C-synthesis" in out.stdout and "8321" not in out.stdout,
      out.stdout)
hier = tmpfile("custom.rpt",
               "| Instance | Module | Total LUTs | FFs |\n"
               "|---|---|---|---|\n| top | top | 1 | 2 |\n")
out = run(hier)
check("an explicitly supplied hierarchical utilization report produces a clear diagnostic",
      out.returncode == 0 and "hierarchical" in out.stdout
      and "Total LUTs" not in out.stdout, out.stdout)
hier2 = tmpfile("top_hier_rpt.rpt", open(hier).read())
out = run(hier2)
check("a hierarchical utilization report with a utilization-style filename is still recognized as unsupported when explicitly supplied",
      out.returncode == 0 and "hierarchical" in out.stdout, out.stdout)
all_formats("unsupported-only input renders its individual diagnostic",
            [csynth],
            lambda x: (x.returncode == 0 and "C-synthesis" in x.stdout
                       and "custom.rpt" in x.stdout))
d = tempfile.mkdtemp()
shutil.copy(hier, os.path.join(d, "top_hier_utilization.rpt"))
out = run(d)
check("hierarchical utilization reports are excluded from directory discovery",
      out.returncode == 0 and "Total LUTs" not in out.stdout
      and "no supported reports" in out.stderr, (out.returncode, out.stderr))

# All three formats must render the per-report diagnostic when the only input is a recognized-but-unsupported report.
out = run("--md", hier2)
out2 = run("--html", hier2)
check("unsupported-only markdown and html output render their individual diagnostics",
      out.returncode == 0 and out2.returncode == 0
      and "hierarchical" in out.stdout and "hierarchical" in out2.stdout
      and "Unsupported report" in out2.stdout,
      (out.returncode, out2.returncode, out.stdout, out2.stdout))

print("\nmissing and malformed data:")
out = run(tmpfile("empty.rpt", ""))
check("an empty report file yields explicit unavailable data without crashing",
      out.returncode == 0 and "No supported report data found" in out.stdout
      and not out.stdout.startswith("Traceback"), out.stdout)
out = run(tmpfile("partial_top_utilization_placed.rpt",
                  "+---+---+----+---------+---+\n"
                  + util_row("Slice LUTs", 100, 0, 200, "50.00") + "\n"
                  + "+---+---+----+---------+---+\n"))
check("a partially populated utilization report keeps valid rows and marks the rest unavailable",
      "100" in out.stdout and "50.00" in out.stdout
      and "FF" in out.stdout and "not found" in out.stdout, out.stdout)
out = run(tmpfile("busy_top_timing_summary_routed.rpt",
                  "    WNS(ns)\n    -------\n      broken\n"))
check("a timing report without an extractable WNS reports not found",
      out.returncode == 0 and "WNS: not found" in out.stdout
      and "0.512" not in out.stdout, out.stdout)

print("\nnumerical correctness:")
out = run(tmpfile("nonfinite_top_utilization_placed.rpt",
                  "+---+---+----+---------+---+\n"
                  + util_row("Slice LUTs", 1, 0, 2, "NaN") + "\n"
                  + util_row("DSPs", 3, 0, 6, "50.00") + "\n"
                  + "+---+---+----+---------+---+\n"))
lut_line = next((line for line in out.stdout.splitlines()
                 if line.startswith("LUT")), "")
check("non-finite utilization values are not presented as measurements",
      "not found" in lut_line and "nan" not in lut_line
      and "50.00" in out.stdout, out.stdout)
out = run(tmpfile("over_top_utilization_placed.rpt",
                  "+---+---+----+---------+---+\n"
                  + util_row("Block RAM Tile", 60, 0, 50, "120.00") + "\n"
                  + "+---+---+----+---------+---+\n"))
check("over-100 percent utilization keeps the reported value and bounds the bar",
      "120.00" in out.stdout and "[" + "#" * 20 + "]" in out.stdout
      and "121" not in out.stdout, out.stdout)
out = run(tmpfile("zero_top_timing_summary_routed.rpt",
                  "    WNS(ns)\n    -------\n      0.000\n"))
check("zero WNS is reported as MET with the exact value",
      "+0.0" in out.stdout and "MET" in out.stdout, out.stdout)
out = run(tmpfile("precise_top_timing_summary_routed.rpt",
                  "    WNS(ns)\n    -------\n      1.23456789\n"))
check("high-precision WNS keeps full precision",
      "1.23456789" in out.stdout and "1.235" not in out.stdout, out.stdout)
out = run(tmpfile("near_top_timing_summary_routed.rpt",
                  "    WNS(ns)\n    -------\n     -0.0000001\n"))
check("a small negative WNS is classified from the original value, not a rounded display value",
      "VIOLATED" in out.stdout and "1e-07" in out.stdout, out.stdout)

print("\nmarkdown output:")
out = run("--md", FIXTURE_DIR)
md = out.stdout
check("markdown exits 0", out.returncode == 0, out.returncode)
check("markdown contains a resource table header",
      "| Resource | Used | Available | Util % | Source |" in md, md[:400])
check("markdown table contains the complete separator line",
      any(line.strip() == MD_SEPARATOR for line in md.splitlines()), md[:400])
check("markdown table contains the LUT row",
      "| LUT | 8321 | 14400 | 57.78 |" in md, md)
check("markdown table contains the DSP row",
      "| DSP | 40 | 66 | 60.61 |" in md, md)
check("markdown contains the timing result",
      "WNS" in md and "1.234" in md and "MET" in md, md)
pipe_dir = tempfile.mkdtemp()
weirdmd = os.path.join(pipe_dir, "a|b")
os.makedirs(weirdmd)
shutil.copy(UTIL_FIXTURE, os.path.join(weirdmd, "top_utilization_placed.rpt"))
out = run("--md", pipe_dir)
check("markdown output escapes pipes in source paths so the table stays intact",
      "a\\|b" in out.stdout and MD_SEPARATOR in out.stdout, out.stdout)
# A backslash directly before a pipe must not swallow the pipe escape, and
# bracket pairs in filenames must not become Markdown link syntax.
bs_dir = tempfile.mkdtemp()
shutil.copy(UTIL_FIXTURE,
            os.path.join(bs_dir, "a\\b|c_top_utilization_placed.rpt"))
out = run("--md", bs_dir)
check("markdown output escapes a backslash before a pipe without restoring the pipe as syntax",
      "a\\\\b\\|c_top_utilization_placed.rpt" in out.stdout
      and MD_SEPARATOR in out.stdout, out.stdout)
link_dir = tempfile.mkdtemp()
shutil.copy(UTIL_FIXTURE,
            os.path.join(link_dir, "[x](y)_top_utilization_placed.rpt"))
out = run("--md", link_dir)
check("markdown output neutralizes link syntax in source filenames",
      "\\[x\\](y)_top_utilization_placed.rpt" in out.stdout
      and MD_SEPARATOR in out.stdout
      and "[x](y)" not in out.stdout, out.stdout)

print("\nhtml output:")
out = run("--html", FIXTURE_DIR)
doc = out.stdout
check("html is a complete standalone document",
      doc.startswith("<!DOCTYPE html>") and doc.rstrip().endswith("</html>"), doc[:80])
check("html declares utf-8 and has no external references",
      'charset="utf-8"' in doc and "http://" not in doc and "https://" not in doc, doc)
check("html contains the utilization values",
      all(v in doc for v in ("8321", "14400", "57.78", "9002", "28800",
                             "31.26", "28", "50", "56.00", "40", "66",
                             "60.61")), doc)
check("html contains the timing values",
      "1.234" in doc and "MET" in doc, doc)
check("html contains no JavaScript",
      "<script" not in doc.lower(), doc)

# Source paths are externally derived data and must never become markup.
tmp2 = tempfile.mkdtemp()
weird = os.path.join(tmp2, "a<b>&\"c\"")
os.makedirs(weird)
shutil.copy(os.path.join(FIXTURE_DIR, "top_utilization_placed.rpt"),
            os.path.join(weird, "top_utilization_placed.rpt"))
out = run("--html", os.path.join(tmp2, "a<b>&\"c\""))
check("html escapes markup-sensitive source paths",
      html.escape(os.path.join(tmp2, "a<b>&\"c\"",
                               "top_utilization_placed.rpt")) in out.stdout,
      out.stdout[-500:])

print("\nfilesystem handling:")
fifo_dir = tempfile.mkdtemp()
fifo_path = os.path.join(fifo_dir, "top_utilization_placed.rpt")
os.mkfifo(fifo_path)
out = subprocess.run([sys.executable, VIEWER, fifo_path], capture_output=True, text=True, timeout=3)
check("a FIFO report is rejected before a blocking read",
      out.returncode == 2 and "not a regular file" in out.stderr, out.stderr)
os.unlink(fifo_path)
os.rmdir(fifo_dir)
out = run("/nope/does/not/exist.rpt")
check("a nonexistent path exits 2 with a diagnostic",
      out.returncode == 2 and "does not exist" in out.stderr, out.returncode)

empty = tempfile.mkdtemp()
out = run(empty)
check("an empty directory exits 0 without crashing",
      out.returncode == 0 and "no supported reports" in out.stderr,
      (out.returncode, out.stderr))
out = run("--html", empty)
check("html mode on an empty directory outputs a valid standalone document with an unavailable-data message",
      out.returncode == 0 and out.stdout.startswith("<!DOCTYPE html>")
      and out.stdout.rstrip().endswith("</html>")
      and "No supported reports found" in out.stdout,
      (out.returncode, out.stdout[:200]))
out = run("--md", empty)
check("markdown mode on an empty directory reports unavailable data",
      out.returncode == 0 and "No supported reports found" in out.stdout,
      (out.returncode, out.stdout))
out = run(empty)
check("terminal mode on an empty directory reports unavailable data",
      out.returncode == 0 and "No supported reports found" in out.stdout,
      (out.returncode, out.stdout))

# Permission-based tests are skipped when running as a privileged user, where the OS would not report an error at all. A probe confirms the OS actually enforces the removed permission before anything is asserted.
unreadable_dir = tempfile.mkdtemp()
sub = os.path.join(unreadable_dir, "sub")
os.makedirs(sub)
unreadable_file = os.path.join(unreadable_dir, "locked_top_utilization_placed.rpt")
shutil.copy(UTIL_FIXTURE, unreadable_file)
try:
    os.chmod(sub, 0)
    os.chmod(unreadable_file, 0)
    privileged = os.access(sub, os.R_OK) or os.access(unreadable_file, os.R_OK)
    if not privileged:
        try:
            open(unreadable_file).close()
            enforced = False
        except OSError:
            enforced = True
        if enforced:
            out = run(unreadable_file)
            check("an unreadable file exits 2 with a diagnostic",
                  out.returncode == 2 and ("cannot read" in out.stderr
                                           or "error" in out.stderr.lower()),
                  (out.returncode, out.stderr))
            out = run(unreadable_dir)
            check("an unreadable directory exits 2 with a diagnostic",
                  out.returncode == 2 and out.stderr.strip() != "", out.returncode)
        else:
            print("  SKIP  permission checks (filesystem does not enforce removal)")
    else:
        print("  SKIP  permission checks (running with elevated privileges)")
finally:
    os.chmod(sub, 0o755)
    os.chmod(unreadable_file, 0o644)

out = run("relative_name_that_does_not_exist.rpt")
check("relative nonexistent input paths are handled like absolute ones",
      out.returncode == 2 and "does not exist" in out.stderr, out.returncode)
out = run(UTIL_FIXTURE, cwd=tempfile.mkdtemp())
check("invocation from a different working directory works",
      out.returncode == 0 and "8321" in out.stdout, out.returncode)

print("\ndeduplication and independent reports:")
d = tempfile.mkdtemp()
shutil.copy(UTIL_FIXTURE, os.path.join(d, "first_top_utilization_placed.rpt"))
with open(os.path.join(d, "second_top_utilization_placed.rpt"), "w") as fh:
    fh.write(open(UTIL_FIXTURE).read().replace("8321", "1000")
             .replace("14400", "2000").replace("57.78", "5.00"))
out = run(d, d, UTIL_FIXTURE, os.path.join(d, "first_top_utilization_placed.rpt"))
check("overlapping and repeated inputs are reported exactly once",
      out.returncode == 0 and out.stdout.count("Source:") == 3
      and out.stdout.count("first_top_utilization_placed.rpt") == 1,
      (out.returncode, out.stdout))
check("distinct reports keep their own values",
      "1000" in out.stdout and "8321" in out.stdout and "5.00" in out.stdout,
      out.stdout)
out = run(FIXTURE_DIR)
text = out.stdout
check("both report headings are present",
      "Implementation utilization" in text and "Implementation timing" in text, text)


def section(output, heading):
    """Lines from the given heading to the next 'Implementation ' heading."""
    lines = output.splitlines()
    start = next(i for i, line in enumerate(lines) if line.startswith(heading))
    end = next((i for i, line in enumerate(lines[start + 1:], start + 1)
                if line.startswith("Implementation ")), len(lines))
    return "\n".join(lines[start:end])


util_sec = section(text, "Implementation utilization")
timing_sec = section(text, "Implementation timing")
check("exactly one utilization block and one timing block",
      text.count("Implementation utilization") == 1
      and text.count("Implementation timing") == 1, text)
check("the utilization block contains only utilization values",
      all(v in util_sec for v in ("8321", "14400", "9002", "60.61"))
      and "1.234" not in util_sec, util_sec)
check("the timing block contains only the timing value",
      "1.234" in timing_sec and "8321" not in timing_sec, timing_sec)

# A file supplied both explicitly and through a directory argument must not be filtered as directory-discovered, whichever argument order is given.
hier_dir = tempfile.mkdtemp()
hier_in_dir = os.path.join(hier_dir, "top_hier_utilization.rpt")
shutil.copy(hier, hier_in_dir)
for order_args in ([hier_dir, hier_in_dir], [hier_in_dir, hier_dir]):
    out = run(*order_args)
    check("a file supplied both explicitly and through a directory keeps explicit input semantics",
          out.returncode == 0 and "hierarchical" in out.stdout
          and "Unsupported report" in out.stdout, (out.returncode, out.stdout))

print(f"\n{PASS} passed, {FAIL} failed")
sys.exit(1 if FAIL else 0)
