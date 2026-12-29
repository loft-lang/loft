#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The language cells a commit adds or changes, run with the memory checks on.

    scripts/changed_cells.py --loft PATH                # since the last commit whose checks were green
    scripts/changed_cells.py --loft PATH --since REF    # since another commit
    scripts/changed_cells.py --loft PATH --list         # only name them

A cell is a program under `rules/` of the language suite; `tests/loft-suite.pin` says which suite a
commit has, so the change is between the pins of the two commits.  Each one runs twice:

  interpreted   with LOFT_POISON (a freed block is overwritten, so a late read shows) and the
                leak check, as `loft-suite run` runs a cell
  compiled      its C built with AddressSanitizer and UBSan (`scripts/c_sweep.py --asan`)

More than --most cells are not all run: the ones left out are named, as is a cell whose C the sweep
does not carry.  Exit 1 when a cell is red.  `ready-checks.yml` runs it and only reports.
"""
import argparse
import concurrent.futures
import importlib.machinery
import importlib.util
import os
import re
import subprocess
import sys

import pass_tests

ROOT = str(pass_tests.after.ROOT)
SUITE = os.path.join(ROOT, os.environ.get("LOFT_SUITE_DIR") or "../loft-suite")
PIN = "tests/loft-suite.pin"
MOST = 300


def not_tested(text):
    """Said where `scripts/ready_overview.py` finds it: an annotation of the job, else a line."""
    print(f"::notice title=NOT TESTED::{text}" if os.environ.get("GITHUB_ACTIONS") else f"NOT TESTED: {text}", flush=True)


def pin_of(text):
    return next((l.strip() for l in text.splitlines() if l.strip() and not l.startswith("#")), None)


def suite(*args):
    return subprocess.run(["git", "-C", SUITE, *args], capture_output=True, text=True)


def changed(old, new):
    """The cells of suite commit `new` that `old` has not, or has otherwise."""
    for sha in (old, new):
        if suite("cat-file", "-e", f"{sha}^{{commit}}").returncode and suite("fetch", "-q", "--depth", "1", "origin", sha).returncode:
            sys.exit(f"changed_cells: the suite's commit {sha[:12]} cannot be fetched")
    p = suite("diff", "--name-only", "--no-renames", "--diff-filter=AM", old, new, "--", "rules")
    if p.returncode:
        sys.exit(f"changed_cells: {p.stderr.strip()}")
    return sorted(f for f in p.stdout.splitlines() if f.endswith(".loft"))


def runner():
    loader = importlib.machinery.SourceFileLoader("loft_suite_run", os.path.join(SUITE, "loft-suite"))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader("loft_suite_run", loader))
    sys.dont_write_bytecode = True
    loader.exec_module(module)
    return module


def first_line(output):
    """The line of a red cell's output that says what is wrong."""
    lines = [l.strip() for l in output.splitlines() if l.strip()]
    return next((l for l in lines if re.search(r"error|FAIL|panicked|leak|Sanitizer|TIMEOUT", l)), lines[-1] if lines else "no output")


def interpreted(loft, cells, jobs):
    os.environ["LOFT_POISON"] = "1"
    run = runner().run_cell
    red = 0
    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        for r in pool.map(lambda c: run(loft, os.path.join(SUITE, c), "interpret", 120), cells):
            if not r.ok:
                red += 1
                print(f"FAIL {os.path.relpath(r.cell, SUITE)} (interpreted): {first_line(r.output.replace(r.cell, os.path.basename(r.cell)))}", flush=True)
    del os.environ["LOFT_POISON"]
    return red


def compiled(loft, cells):
    """`c_sweep.py --asan` over the cells: its exit code, and how many it counts per answer.  A
    cell that is there to be refused has no C to run, and is no cell left out."""
    env = {**os.environ, "LOFT_BIN": loft}
    p = subprocess.run([sys.executable, "scripts/c_sweep.py", "--asan", "--mode", "default", "--all",
                        *(os.path.join(SUITE, c) for c in cells)], cwd=ROOT, env=env, capture_output=True, text=True)
    print(p.stdout + p.stderr, flush=True)
    counts = {k: int(n) for n, k in re.findall(r"(\d+) (match|differ|cc-error|sanitizer|refused|slow|oracle)\b", p.stdout)}
    no_program = re.search(r"^ *(\d+)  the program does not compile in loft$", p.stdout, re.M)
    counts["refused"] = counts.get("refused", 0) - (int(no_program[1]) if no_program else 0)
    return p.returncode, counts


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", help="the loft that runs them")
    ap.add_argument("--since", metavar="REF", help="default: the last commit whose checks were green")
    ap.add_argument("--most", type=int, default=MOST, help=f"run at most this many (default {MOST})")
    ap.add_argument("--jobs", type=int, default=min(os.cpu_count() or 4, 8))
    ap.add_argument("--list", action="store_true", help="name the cells and run nothing")
    a = ap.parse_args()
    base, _ = pass_tests.base_of(a.since)
    with open(os.path.join(ROOT, PIN), encoding="utf-8") as f:
        new = pin_of(f.read())
    old = pin_of(pass_tests.git("show", f"{base}:{PIN}").stdout)
    if not old:
        sys.exit(f"changed_cells: {base[:12]} pins no suite")
    cells = changed(old, new) if old != new else []
    print(f"{len(cells)} cell(s) new or changed since {base[:12]}")
    if a.list or not cells:
        print("\n".join(cells))
        return 0
    if not a.loft:
        ap.error("--loft says which loft runs them")
    left = cells[a.most:]
    if left:
        not_tested(f"{len(left)} of the {len(cells)} changed cells with the memory checks: more than {a.most} at once, from {left[0]}")
    cells = cells[:a.most]
    loft = os.path.abspath(a.loft)
    red = interpreted(loft, cells, a.jobs)
    code, counts = compiled(loft, cells)
    if counts["refused"]:
        not_tested(f"{counts['refused']} changed cell(s) compiled with AddressSanitizer: the C sweep does not carry them")
    print(f"changed cells: {len(cells)} run; interpreted {red} red; compiled {'red' if code else 'none red'}")
    return 1 if red or code else 0


if __name__ == "__main__":
    sys.exit(main())
