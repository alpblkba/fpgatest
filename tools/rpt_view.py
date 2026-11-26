#!/usr/bin/env python3
"""Offline viewer for Vivado implementation reports.

Reads existing utilization and timing summary .rpt files and renders them as terminal text, Markdown, a standalone HTML document or normalized JSON records. No Vivado, Vitis, XSDB, SSH connection or FPGA hardware is involved: only the parsers in remote_agent.py run locally.

The numbers come from the reports themselves. Unavailable data is shown as "not found" and never replaced with defaults, estimates or reconstructed values. Only implementation utilization and timing summary reports are supported; report-format compatibility is not claimed beyond what the existing parsers recognize.
"""

from __future__ import annotations

import argparse
import html
import json
import math
import os
import re
import sys

# Resolve the repository root from this script's own location, so the parser import works no matter which directory the utility is invoked from.
_REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if _REPO_ROOT not in sys.path:
    sys.path.insert(0, _REPO_ROOT)

from remote_agent import parse_timing, parse_utilization  # noqa: E402

UTIL_ORDER = (("lut", "LUT"), ("ff", "FF"), ("bram", "BRAM"), ("dsp", "DSP"))
BAR_WIDTH = 20
TIMING_NAME = re.compile(r"timing_summary")


def discover(paths: list[str]):
    """Expand positional arguments into a deterministic report file list.

    Returns (report_paths, errors). Directories are searched recursively for *utilization*.rpt and *timing_summary*.rpt files; explicit file arguments are taken as reports directly, whatever their filename. Deduplicated by resolved path, and explicit file arguments keep their explicit-input semantics when the same file is also reachable through a directory. Symlinked subdirectories are not followed (os.walk follows them only on request), so recursive directory loops cannot be entered. Missing paths, unreadable paths and unreadable directories are reported to the caller as errors rather than treated as empty.
    """
    seen: dict[str, bool] = {}
    order: list[str] = []
    paths_by_real: dict[str, str] = {}
    errors: list[str] = []

    def walk_error(err: OSError) -> None:
        errors.append(str(err))

    def add(full: str, from_dir: bool) -> None:
        real = os.path.realpath(full)
        # If a report is reachable both ways, explicit-input semantics win: a file named explicitly must be rendered, even when directory discovery would have excluded it.
        seen[real] = seen.get(real, True) and from_dir
        if real not in paths_by_real:
            paths_by_real[real] = full
            order.append(real)

    for path in paths:
        if os.path.isdir(path) and not os.access(path, os.R_OK):
            errors.append(f"cannot read directory: {path}")
            continue
        if os.path.isdir(path):
            for root, dirs, files in os.walk(path, onerror=walk_error):
                dirs.sort()
                for name in sorted(files):
                    if not name.endswith(".rpt"):
                        continue
                    if "utilization" not in name and "timing_summary" not in name:
                        continue
                    full = os.path.join(root, name)
                    if os.path.isfile(full):
                        add(full, True)
                    else:
                        errors.append(f"not a regular file: {full}")
        elif os.path.isfile(path):
            add(path, False)
        elif os.path.exists(path):
            errors.append(f"not a regular file: {path}")
        else:
            errors.append(f"path does not exist: {path}")
    return [(paths_by_real[real], seen[real]) for real in order], errors


# Recognition of report types that are outside the scope of this utility. Both checks are content-based and deliberately narrow: `report_utilization -hierarchical` output is the only Vivado utilization table keyed by Instance and Module columns, and Vitis HLS C-synthesis reports carry a "Vitis HLS Release" header. No claim is made that every report format of every Vivado version is recognized.

HIER_TABLE = re.compile(r"^\|\s*Instance\s*\|.*\bModule\b", re.M)
CSYNTH_HEADER = re.compile(r"^Vitis HLS Release", re.M)


def unsupported_kind(text: str) -> str | None:
    if HIER_TABLE.search(text):
        return "hierarchical utilization"
    if CSYNTH_HEADER.search(text):
        return "C-synthesis"
    return None


def load_report(path: str, from_dir: bool) -> dict:
    """Read one report and classify it through the existing parsers.

    Returns a normalized record consumed by every renderer. A filename matching the standard conventions keeps the classification of the original implementation, so a malformed timing report is never silently reinterpreted as utilization. Only explicitly supplied files with nonstandard names get content-based classification: if both parsers extract data, both sections are kept, so nothing is arbitrarily discarded.
    """
    record = {"path": path, "from_dir": from_dir, "util": {},
              "wns": None, "wns_found": False, "kind": "utilization",
              "unsupported": None}
    try:
        with open(path, errors="replace") as fh:
            text = fh.read()
    except OSError as exc:
        record["kind"] = "unreadable"
        record["unsupported"] = str(exc)
        return record

    unsupported = unsupported_kind(text)
    if unsupported:
        record["kind"] = "unsupported"
        record["unsupported"] = (f"{unsupported} report "
                                 "(outside the scope of this viewer)")
        return record

    timing_name = bool(TIMING_NAME.search(os.path.basename(path)))
    util_name = "utilization" in os.path.basename(path)
    util = parse_utilization(path)
    # Rows with unusable numbers are dropped; the remaining resources stay.
    util = {key: row for key, row in util.items()
            if all(math.isfinite(float(v)) for v in row.values())}
    if timing_name:
        # Standard naming keeps the original classification: a timing report whose WNS cannot be extracted stays a timing report with unavailable data; it is never reclassified as utilization.
        record["kind"] = "timing"
        wns = parse_timing(path).get("wns_ns")
    elif util_name:
        # Symmetrically, a standard utilization filename keeps utilization classification even when the parsers cannot extract every resource.
        record["kind"] = "utilization"
        wns = None
    else:
        # Explicitly supplied nonstandard filename: classify by what the parsers found. Both sections are kept when both extract data.
        timing = parse_timing(path)
        wns = timing.get("wns_ns")
        if util and timing:
            record["kind"] = "both"
        elif util:
            record["kind"] = "utilization"
        elif timing:
            record["kind"] = "timing"
        else:
            record["kind"] = "none"
    if wns is not None and not math.isfinite(wns):
        wns = None
    record["util"] = util
    record["wns"] = wns
    record["wns_found"] = wns is not None
    return record


def fmt_wns(value: float) -> str:
    # str() preserves the parser's full precision; the sign must be added to the rendered string, not the number, or a negative zero would render as +-0.0.
    text = str(value)
    return text if text.startswith("-") else "+" + text


def fmt_pct(value: float) -> str:
    # At least two decimal places, as the existing checks expect; %.2f alone would discard meaningful precision when the parser captured more, so fall back to str() in that case.
    two = f"{value:.2f}"
    return two if float(two) == value else str(value)


def render_text(records: list[dict]) -> None:
    """Terminal output. One block per report, never merged across reports."""
    if not records:
        print("No supported reports found")
        return
    for rec in records:
        path, kind = rec["path"], rec["kind"]
        if kind == "unsupported" or kind == "unreadable":
            print("Unsupported report")
            print(f"Source: {path}")
            print(f"Reason: {rec['unsupported']}")
            print()
            continue
        if kind in ("none",):
            print(f"No supported report data found in {path}")
            print()
            continue
        if kind in ("utilization", "both"):
            print("Implementation utilization")
            print(f"Source: {path}")
            if not rec["util"]:
                print("Resource utilization: not found")
            for key, label in UTIL_ORDER:
                row = rec["util"].get(key)
                if row is None:
                    print(f"{label:<7} not found")
                    continue
                filled = int(round(min(100.0, max(0.0, row["pct"])) / 100.0 * BAR_WIDTH))
                bar = "#" * filled + "-" * (BAR_WIDTH - filled)
                print(f"{label:<7} {row['used']:>6} / {row['available']:<6} "
                      f"{fmt_pct(row['pct']):>9}%  [{bar}]")
            print()
        if kind in ("timing", "both"):
            print("Implementation timing")
            print(f"Source: {path}")
            if not rec["wns_found"]:
                print("WNS: not found")
            else:
                status = "MET" if rec["wns"] >= 0 else "VIOLATED"
                wns_txt = fmt_wns(rec["wns"])
                print(f"WNS: {wns_txt} ns  {status}")
            print()


def md_cell(text: str) -> str:
    # Exactly one backslash is placed before each escaped character, and literal backslashes are doubled first, so a path like "a\\|" stays escaped instead of turning the escaped pipe back into syntax. Doubling plus escaping brackets also neutralizes Markdown link syntax hiding in filenames.
    return (html.escape(str(text)).replace("\\", "\\\\")
            .replace("|", "\\|").replace("[", "\\[").replace("]", "\\]")
            .replace("\n", " "))


def render_md(records: list[dict]) -> None:
    """Markdown output: report data only."""
    if not records:
        print("No supported reports found")
        print()
        return
    for rec in records:
        path, kind = rec["path"], rec["kind"]
        src = md_cell(path)
        if kind == "unsupported" or kind == "unreadable":
            print(f"### Unsupported report ({src})")
            print(f"Reason: {md_cell(rec['unsupported'])}")
            print()
            continue
        if kind == "none":
            print(f"### No supported report data found ({src})")
            print()
            continue
        if kind in ("utilization", "both"):
            print(f"### Implementation utilization ({src})")
            if not rec["util"]:
                print("Resource utilization: not found")
                print()
            print("| Resource | Used | Available | Util % | Source |")
            print("| --- | --- | --- | --- | --- |")
            for key, label in UTIL_ORDER:
                row = rec["util"].get(key)
                if row is None:
                    print(f"| {label} | not found | not found | not found | {src} |")
                    continue
                print(f"| {label} | {row['used']} | {row['available']} | "
                      f"{fmt_pct(row['pct'])} | {src} |")
            print()
        if kind in ("timing", "both"):
            print(f"### Implementation timing ({src})")
            if not rec["wns_found"]:
                print("WNS: not found")
            else:
                status = "MET" if rec["wns"] >= 0 else "VIOLATED"
                wns_txt = fmt_wns(rec["wns"])
                print(f"WNS: {wns_txt} ns ({status})")
            print()


def render_html(records: list[dict]) -> None:
    """One self-contained HTML document on stdout. No scripts or externals."""
    esc = html.escape
    parts = [
        "<!DOCTYPE html>",
        '<html lang="en">',
        "<head>",
        '<meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        "<title>Vivado implementation reports</title>",
        "<style>",
        "body{font-family:system-ui,sans-serif;margin:1.5rem;color:#1a1a1a;"
        "background:#fafafa}",
        "h1{font-size:1.3rem}",
        "h2{font-size:1.05rem;margin-bottom:.4rem}",
        "section{background:#fff;border:1px solid #ddd;border-radius:6px;"
        "padding:1rem;margin-bottom:1rem;overflow-x:auto}",
        "table{border-collapse:collapse;margin-top:.5rem}",
        "th,td{border:1px solid #ddd;padding:.3rem .6rem;text-align:right;"
        "font-variant-numeric:tabular-nums}",
        "th:first-child,td:first-child{text-align:left}",
        ".bar{display:inline-block;background:#e4e7ec;border-radius:3px;"
        "height:.9em;width:10rem;vertical-align:middle}",
        ".bar span{display:block;height:100%;background:#2563eb;border-radius:3px}",
        ".unavailable{color:#8a6d3b}",
        ".met{color:#15803d}",
        ".violated{color:#b91c1c}",
        ".src{color:#555;font-size:.85rem;word-break:break-all}",
        "</style>",
        "</head>",
        "<body>",
        "<h1>Vivado implementation reports</h1>",
    ]
    if not records:
        parts.append('<p class="unavailable">No supported reports found '
                     "(*utilization*.rpt, *timing_summary*.rpt)</p>")
    for rec in records:
        path, kind = rec["path"], rec["kind"]
        parts.append("<section>")
        if kind in ("unsupported", "unreadable"):
            parts.append(f'<h2 class="unavailable">Unsupported report</h2>')
            parts.append(f'<p class="src">Source: {esc(path)}</p>')
            parts.append(f"<p>Reason: {esc(rec['unsupported'])}</p>")
            parts.append("</section>")
            continue
        if kind == "none":
            parts.append('<h2 class="unavailable">No supported report data found</h2>')
            parts.append(f'<p class="src">Source: {esc(path)}</p>')
            parts.append("</section>")
            continue
        if kind in ("utilization", "both"):
            parts.append("<h2>Implementation utilization</h2>")
            parts.append(f'<p class="src">Source: {esc(path)}</p>')
            if not rec["util"]:
                parts.append('<p class="unavailable">Resource utilization: not found</p>')
            else:
                parts.append("<table>")
                parts.append("<tr><th>Resource</th><th>Used</th><th>Available</th>"
                             "<th>Util %</th><th></th></tr>")
                for key, label in UTIL_ORDER:
                    row = rec["util"].get(key)
                    if row is None:
                        parts.append(f"<tr><td>{label}</td>"
                                     '<td colspan="4" class="unavailable">not found'
                                     "</td></tr>")
                        continue
                    bar_pct = min(100.0, max(0.0, row["pct"]))
                    parts.append(
                        f"<tr><td>{label}</td><td>{row['used']}</td>"
                        f"<td>{row['available']}</td><td>{fmt_pct(row['pct'])}</td>"
                        f'<td><span class="bar"><span '
                        f'style="width:{bar_pct:.4f}%"></span></span></td></tr>')
                parts.append("</table>")
        if kind in ("timing", "both"):
            parts.append("<h2>Implementation timing</h2>")
            parts.append(f'<p class="src">Source: {esc(path)}</p>')
            if not rec["wns_found"]:
                parts.append('<p class="unavailable">WNS: not found</p>')
            elif rec["wns"] >= 0:
                cls, label = "met", "MET"
            else:
                cls, label = "violated", "VIOLATED"
            if rec["wns_found"]:
                wns_txt = fmt_wns(rec["wns"])
                parts.append(f'<p>WNS: {wns_txt} ns '
                             f'<span class="{cls}">{label}</span> '
                             f"(reported WNS only; not a claim of full timing closure)</p>")
        parts.append("</section>")
    parts.append("</body>")
    parts.append("</html>")
    sys.stdout.write("\n".join(parts) + "\n")


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Offline viewer for Vivado utilization and timing summary "
                    "implementation reports")
    ap.add_argument("paths", nargs="+",
                    help="report file or directory to render")
    fmt_group = ap.add_mutually_exclusive_group()
    fmt_group.add_argument("--md", action="store_true", help="Markdown output")
    fmt_group.add_argument("--html", action="store_true", help="standalone HTML output")
    fmt_group.add_argument("--json", action="store_true", help="normalized JSON records")
    args = ap.parse_args()

    found, errors = discover(args.paths)
    for err in errors:
        print(f"rpt_view: error: {err}", file=sys.stderr)
    if errors:
        return 2

    try:
        records = [load_report(path, from_dir) for path, from_dir in found]
    except OSError as exc:
        print(f"rpt_view: error: {exc}", file=sys.stderr)
        return 2
    bad = [r for r in records if r["kind"] == "unreadable"]
    for rec in bad:
        print(f"rpt_view: error: cannot read {rec['path']}: "
              f"{rec['unsupported']}", file=sys.stderr)
    if bad:
        return 2
    # Directory-discovered reports of known-unsupported types are excluded; an explicitly named file is rendered with a diagnostic instead.
    records = [r for r in records if not (r["from_dir"] and r["kind"] == "unsupported")]

    if not records:
        print("rpt_view: no supported reports "
              "(*utilization*.rpt, *timing_summary*.rpt) found", file=sys.stderr)

    try:
        if args.json:
            json.dump(records, sys.stdout, ensure_ascii=False)
            sys.stdout.write("\n")
        elif args.html:
            render_html(records)
        elif args.md:
            render_md(records)
        else:
            render_text(records)
    except OSError as exc:
        print(f"rpt_view: error: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
