# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`lil_check.py --timings`: where a program's time goes.

Every command a check runs — the Rust oracle, the three loft-in-loft stages, the C generator,
the C compiler, the compiled program — is timed and filed under the program it was run for and
the phase that ran it (`oracle`, `prewarm`, `check`).  The report lists each program's steps in
the order they ran, with the seconds, the exit code and whether the step hit its time bound, so
a program that times out names the one command that took the time.

The timing is taken at the two places every step passes through: `subprocess.run`, wrapped for
the run while `--timings` is on, and `lil_check._proc`, which calls `record` itself.
"""
import contextlib
import os
import subprocess
import sys
import threading
import time

_ON = False
_LOCK = threading.Lock()
_ROWS = []  # (program, phase, label, seconds, rc, timed_out, start)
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
    name = getattr(_TLS, "name", None) or "(setup)"
    phase = getattr(_TLS, "phase", None) or ""
    with _LOCK:
        _ROWS.append((name, phase, label(cmd), seconds, rc, timed_out, (start or time.monotonic()) - _T0))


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
        for _, phase, lab, secs, rc, timed_out, start in sorted(steps, key=lambda s: s[6]):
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
