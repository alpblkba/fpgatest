#!/usr/bin/env python3
"""Exercise the interactive terminal lifecycle using synthetic data and a local PTY."""
import fcntl
import os
import pathlib
import pty
import re
import select
import struct
import subprocess
import termios
import time

ROOT = pathlib.Path(__file__).resolve().parents[2]
BINARY = ROOT / "tui/target/debug/fpgatest-tui"
RUN = ROOT / "tui/fixtures/20260101-120000-synthetic-fixture"
REPORTS = ROOT / "examples/reports/synthetic"

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 48, 160, 0, 0))
script = 'before=$(stty -g); printf "BEFORE=%s\\n" "$before"; "$1" "$2" --reports "$3"; status=$?; after=$(stty -g); printf "AFTER=%s\\n" "$after"; exit "$status"'
process = subprocess.Popen(["sh", "-c", script, "sh", str(BINARY), str(RUN), str(REPORTS)], stdin=slave, stdout=slave, stderr=slave)
os.close(slave)
chunks = []


def collect(seconds):
    output = bytearray()
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        if select.select([master], [], [], 0.05)[0]:
            try:
                data = os.read(master, 65536)
            except OSError:
                break
            chunks.append(data)
            output.extend(data)
    return bytes(output)


def require(output, text, phase):
    assert text in output, (phase, text, output[-2000:])


try:
    startup = collect(0.5)
    require(startup, b"fpgatest", "startup")
    require(startup, b"Remote events only", "recorded-event limitation")
    os.write(master, b"\t\t\t\t\t")
    logs = collect(0.3)
    require(logs, b"Logs  Tab", "log navigation")
    os.write(master, b"\x1b[C")
    uart = collect(0.3)
    require(uart, b"XSDB  [UART]", "source switch")
    os.write(master, b" ")
    focused = collect(0.3)
    require(focused, b"Logs: UART", "focused view")
    os.write(master, b"\x1b[D/observed\r")
    searched = collect(0.4)
    require(searched, b"match", "log search")
    fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", 14, 60, 0, 0))
    os.write(master, b"\x1b[B")
    resized = collect(0.4)
    require(resized, b"Tab panels", "compact resize")
    os.write(master, b"r")
    browser = collect(0.3)
    require(browser, b"Run browser", "run browser")
    os.write(master, b"\r")
    loaded = collect(0.4)
    require(loaded, b"result register", "run selection")
    require(loaded, b"loaded", "run selection notice")
    os.write(master, b"q")
    collect(0.5)
    process.wait(timeout=3)
finally:
    if process.poll() is None:
        process.kill()
        process.wait()
    os.close(master)

output = b"".join(chunks)
before = re.search(rb"BEFORE=([^\r\n]+)", output)
after = re.search(rb"AFTER=([^\r\n]+)", output)
assert process.returncode == 0, (process.returncode, output[-1000:])
assert b"\x1b[?1049h" in output and b"\x1b[?1049l" in output, "alternate screen was not entered and left"
assert before and after and before.group(1) == after.group(1), "terminal attributes were not restored"
print("PTY startup, navigation, source switch, focus, search, resize, run browser, exit and terminal restoration passed")
