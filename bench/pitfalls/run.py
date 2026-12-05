#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Measure the performance pitfalls (PERFORMANCE.md § Open performance work).

  python3 bench/pitfalls/run.py [--loft PATH]

Runs pitfalls.loft on the interpreter and as it ships (`--ship`), and pitfalls.py, from a
scratch directory holding the program and its warn-level log.conf; prints one row per routine
in ns per unit (the programs print picoseconds).  A row `name/form` is the spelling that avoids the pitfall.  The checksums of
every run must agree, or the table is not printed."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))


def rows(out):
    got = {}
    for line in out.splitlines():
        parts = line.split("\t")
        if len(parts) == 3 and parts[1].isdigit():
            got[parts[0]] = (int(parts[1]), parts[2])
    return got


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    a = ap.parse_args()
    runs = {}
    with tempfile.TemporaryDirectory(prefix="pitfalls_") as work:
        for f in ("pitfalls.loft", "log.conf"):
            shutil.copy(os.path.join(HERE, f), work)
        env = {**os.environ, "LOFT_NO_CACHE": "1", "LOFT_TIMEOUT": "600"}
        for lane, flag in (("interp", "--interpret"), ("ship", "--ship")):
            p = subprocess.run([a.loft, flag, "pitfalls.loft"], cwd=work, env=env,
                               capture_output=True, text=True, timeout=1200)
            runs[lane] = rows(p.stdout)
            if not runs[lane]:
                sys.exit(f"{lane}: no rows\n{p.stdout}\n{p.stderr}")
    p = subprocess.run([sys.executable, os.path.join(HERE, "pitfalls.py")],
                       capture_output=True, text=True, timeout=1200)
    runs["python"] = rows(p.stdout)
    bad = [n for n, (_, c) in runs["interp"].items()
           if any(n in r and r[n][1] != c for r in runs.values())]
    if bad:
        sys.exit(f"checksums differ: {', '.join(bad)}")
    print(f"{'routine':<24}{'interp':>9}{'ship':>8}{'python':>8}{'int/ship':>10}{'int/py':>8}")
    for n, (ti, _) in runs["interp"].items():
        ts = runs["ship"].get(n, (0, ""))[0]
        tp = runs["python"].get(n, (0, ""))[0]
        r_s = f"{ti / ts:.0f}x" if ts else "-"
        r_p = f"{ti / tp:.1f}x" if tp else "-"
        ns = lambda ps: f"{ps / 1000:.1f}" if ps else "-"
        print(f"{n:<24}{ns(ti):>9}{ns(ts):>8}{ns(tp):>8}{r_s:>10}{r_p:>8}")


main()
