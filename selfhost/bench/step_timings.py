# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`lil_check.py --timings`: where a program's time goes.

Every command a check runs — the Rust oracle, the three loft-in-loft stages, the C generator,
the C compiler, the compiled program — is timed and filed under the program it was run for and
the phase that ran it (`oracle`, `prewarm`, `check`).  The report lists each program's steps in
the order they ran, with the seconds, the exit code and whether the step hit its time bound, so
a program that times out names the one command that took the time.

The timing is taken at the two places every step passes through: `subprocess.run`, wrapped for
the run while `--timings` is on, and `lil_check._proc`, which calls `record` itself.  Processor
time and peak memory are the system's own account of the finished process and those it waited
for (`os.wait4`); where it gives none, those cells are empty.
"""
import contextlib
import os
import re
import subprocess
import sys
import threading
import time

_ON = False
_LOCK = threading.Lock()
_ROWS = []  # (program, phase, label, seconds, rc, timed_out, start, cpu_ms, peak_kib)
COLS = ["program", "phase", "step", "wall_ms", "cpu_ms", "peak_kib", "rc", "timed_out", "start_ms"]
_LIVE = [None]  # the open file every finished step is added to, or None (`stream`)
_TLS = threading.local()
_T0 = time.monotonic()


def on():
    return _ON


def enable():
    """Time every command from here on; `subprocess.run` reports to `record` too."""
    global _ON
    if _ON:
        return
    _ON = True
    plain_run = subprocess.run
    if hasattr(os, "wait4") and hasattr(subprocess.Popen, "_try_wait"):
        subprocess.Popen = _Accounted

    def timed_run(cmd, *a, **kw):
        start = time.monotonic()
        try:
            p = plain_run(cmd, *a, **kw)
        except subprocess.TimeoutExpired:
            record(cmd, time.monotonic() - start, -9, timed_out=True, start=start)
            raise
        record(cmd, time.monotonic() - start, p.returncode, start=start)
        return p

    subprocess.run = timed_run


@contextlib.contextmanager
def program(name, phase):
    """File the commands this thread runs inside the block under `name` and `phase`."""
    was = (getattr(_TLS, "name", None), getattr(_TLS, "phase", None))
    _TLS.name, _TLS.phase = name, phase
    try:
        yield
    finally:
        _TLS.name, _TLS.phase = was


class _Accounted(subprocess.Popen):
    """A process whose use of the machine is kept for the `record` that follows on this thread."""

    def _try_wait(self, wait_flags):
        try:
            pid, status, use = os.wait4(self.pid, wait_flags)
        except ChildProcessError:  # reaped elsewhere: what `Popen` answers too
            return self.pid, 0
        if pid == self.pid:
            _TLS.use = (round((use.ru_utime + use.ru_stime) * 1000), use.ru_maxrss)
        return pid, status


def label(cmd):
    """A command as the report names it: the tool and its mode flags, no paths."""
    if isinstance(cmd, str):
        return cmd.split()[0] if cmd.split() else cmd
    parts = [os.path.basename(str(cmd[0]))] if cmd else ["?"]
    parts += [str(c) for c in cmd[1:] if str(c).startswith("-") and len(str(c)) < 40]
    return " ".join(parts)


def record(cmd, seconds, rc, *, timed_out=False, start=None):
    if not _ON:
        return
    cpu, peak = getattr(_TLS, "use", None) or ("", "")
    _TLS.use = None
    name = getattr(_TLS, "name", None) or "(setup)"
    phase = getattr(_TLS, "phase", None) or ""
    with _LOCK:
        row = (name, phase, label(cmd), seconds, rc, timed_out, (start or time.monotonic()) - _T0, cpu, peak)
        _ROWS.append(row)
        if _LIVE[0]:
            _LIVE[0].write(_line(row))


def _line(row):
    name, phase, lab, secs, rc, timed_out, start, cpu, peak = row
    cells = [name, phase, lab, round(secs * 1000), cpu, peak, rc, int(timed_out), round(start * 1000)]
    return "\t".join(re.sub(r"\s+", " ", str(c)) for c in cells) + "\n"


def stream(path):
    """Add each step to the table at `path` as it ends, so that a run which is cut off leaves the
    steps it did; `write` puts them in order at the end."""
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with _LOCK:
        _LIVE[0] = open(path, "w", encoding="utf-8", buffering=1)
        _LIVE[0].write("\t".join(COLS) + "\n")


def write(path):
    """Every step of the run as one line of a table, in the order they were started."""
    with _LOCK:
        rows = sorted(_ROWS, key=lambda r: r[6])
        if _LIVE[0]:
            _LIVE[0].close()
            _LIVE[0] = None
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write("\t".join(COLS) + "\n")
        f.writelines(_line(row) for row in rows)


def report(verdicts=None, out=sys.stdout, bound=None):
    """Print each program's steps, the slowest program first, then the slowest kinds of step.

    `verdicts` maps a program to its `(interpreter, compiler)` verdict; `bound` is the per-step
    time bound, so a step near it stands out.
    """
    with _LOCK:
        rows = list(_ROWS)
    if not rows:
        print("timings: no command ran", file=out)
        return
    by_prog = {}
    for r in rows:
        by_prog.setdefault(r[0], []).append(r)
    print("\ntimings — each program's steps in the order they ran (seconds, exit code):", file=out)
    for name, steps in sorted(by_prog.items(), key=lambda kv: -sum(s[3] for s in kv[1])):
        total = sum(s[3] for s in steps)
        slowest = max(s[3] for s in steps)
        head = f"{total:8.1f}s  {name}  ({len(steps)} steps, slowest {slowest:.1f}s)"
        v = (verdicts or {}).get(name)
        if v:
            head += f"  interpreter: {v[0]}  compiler: {v[1]}"
        print(head, file=out)
        for _, phase, lab, secs, rc, timed_out, start, *_ in sorted(steps, key=lambda s: s[6]):
            mark = "  TIMEOUT" if timed_out or rc == -9 else (
                "  near the bound" if bound and secs > 0.8 * bound else "")
            print(f"    {secs:8.1f}s  at {start:7.1f}s  rc {rc:>4}  {phase:8} {lab}{mark}", file=out)
    kinds = {}
    for r in rows:
        k = kinds.setdefault(r[2], [0, 0.0, 0.0])
        k[0] += 1
        k[1] += r[3]
        k[2] = max(k[2], r[3])
    print("\ntimings — by kind of step (count, total, slowest):", file=out)
    for lab, (n, tot, mx) in sorted(kinds.items(), key=lambda kv: -kv[1][1])[:20]:
        print(f"    {n:5}  {tot:9.1f}s  {mx:8.1f}s  {lab}", file=out)
