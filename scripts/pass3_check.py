#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate pass 2 against a forced pass 3 (@PLN233, `@FR-O-Borrow-Final`).

Pass 2 has every fact a program needs, so anything a further parse changes is a defect of pass 2.
For each program this runs `loft introspect` with `LOFT_PASS2_REPEAT=always` (one pass 3 on every
program), `LOFT_STATE_TRACE=1` and `LOFT_RETURN_DRIFT=1`, and compares:

  - each function's END STATE (`fn-end`: its return and every variable's type and dependencies)
    between pass 2 and pass 3, for the functions both passes lowered — a definition pass 2 first
    creates (a generic instance) is lowered once and is not compared;
  - the DIAGNOSTICS pass 3 adds (`return-drift diag +`): one pass 2 missed.  A diagnostic pass 3
    drops (`-`) is a gap of the replay, not of pass 2 — pass 3 does not create again what pass 2
    created once (a generic instance, and the bound check made at its creation) — and is
    counted apart;
  - the return PROTOCOLS pass 3 changes (`return-drift pass3`).

    scripts/pass3_check.py [--loft LOFT] [--jobs N] [FILE …]   # the corpus when no FILE
    scripts/pass3_check.py --lib selfhost/src --lib selfhost/crt/src --mem 8 --timeout 900 \
        selfhost/front/cgen.loft                               # a program with libraries
    scripts/pass3_check.py --list                              # each finding, not only counts

Every process is capped (`ulimit -v`, 120 s).  The instrument's positive control: 2660b with
`LOFT_NO_UNSETTLED_COPY=1` must show `probe`'s `recv` typed differently (plans/233 § Pass 3).
"""

import collections
import concurrent.futures as cf
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def corpus():
    r = subprocess.run(["bash", os.path.join(ROOT, "scripts", "corpus_files.sh")], cwd=ROOT,
                       capture_output=True, text=True, check=False)
    return [line for line in r.stdout.splitlines() if line.strip()]


def end_states(lines):
    """Each function's LAST `fn-end` block: a function a pass lowers more than once (a generic
    instance rebuilt at the end of the pass) is compared by the state it ends that pass in."""
    out = collections.OrderedDict()
    for line in lines:
        p = line.split(" ", 5)
        if len(p) > 4 and p[3] == "fn-end":
            rest = p[5] if len(p) > 5 else ""
            if rest.startswith("ret="):
                out[p[4]] = []
            out.setdefault(p[4], []).append(rest)
    return out


def check(loft, path, libs=(), mem_gb=4, limit=120):
    full = os.path.join(ROOT, path)
    env = dict(os.environ, LOFT_PASS2_REPEAT="always", LOFT_STATE_TRACE="1",
               LOFT_RETURN_DRIFT="1", LOFT_NO_CACHE="1")
    lib_args = " ".join(f"--lib {os.path.abspath(lib)!r}" for lib in libs)
    cmd = (f"ulimit -v {mem_gb * 1000000}; exec timeout {limit} {loft} {lib_args} introspect "
           f"{os.path.basename(full)!r}")
    try:
        r = subprocess.run(["bash", "-c", cmd], cwd=os.path.dirname(full), env=env,
                           capture_output=True, text=True, errors="replace", timeout=limit + 60,
                           check=False)
    except subprocess.TimeoutExpired:
        return path, None
    # One run can hold several parses (a program with libraries parses them as a unit of
    # their own first), each its own pass 1, pass 2 and pass 3: a `state 1` line after pass-2
    # lines starts the next parse, and each parse's pass 2 is compared with its own pass 3.
    parses, diags, gaps, protos, begun = [], [], [], [], False
    p2, p3, phase = [], [], 1
    for line in r.stderr.splitlines():
        if line.startswith("state 1 ") and phase != 1:
            parses.append((p2, p3))
            p2, p3, phase = [], [], 1
        if line == "state pass3-begin":
            begun = True
            phase = 3
        elif line.startswith("state 2 "):
            if phase == 1:
                phase = 2
            (p3 if phase == 3 else p2).append(line)
        elif line.startswith("return-drift\tdiag\t+\t"):
            diags.append(line.split("\t", 3)[3])
        elif line.startswith("return-drift\tdiag\t-\t"):
            gaps.append(line.split("\t", 3)[3])
        elif line.startswith("return-drift\tpass3\t"):
            protos.append(line.split("\t", 2)[2])
    parses.append((p2, p3))
    if not begun:
        return path, None
    states = []
    for p2, p3 in parses:
        a, b = end_states(p2), end_states(p3)
        for fn, lines in a.items():
            if fn in b and lines != b[fn]:
                gone = [x for x in lines if x not in b[fn]][:2]
                came = [x for x in b[fn] if x not in lines][:2]
                states.append(f"{fn}: {' '.join(gone)} => {' '.join(came)}")
    return path, (states, diags, protos, gaps)


def main():
    args = sys.argv[1:]
    if "--help" in args or "-h" in args:
        print(__doc__)
        return 0
    loft = os.path.join(ROOT, "target", "debug", "loft")
    jobs = 4
    files = []
    libs = []
    mem_gb = 4
    limit = 120
    i = 0
    while i < len(args):
        if args[i] == "--loft":
            loft = os.path.abspath(args[i + 1])
            i += 2
        elif args[i] == "--jobs":
            jobs = int(args[i + 1])
            i += 2
        elif args[i] == "--lib":
            libs.append(args[i + 1])
            i += 2
        elif args[i] == "--mem":
            mem_gb = int(args[i + 1])
            i += 2
        elif args[i] == "--timeout":
            limit = int(args[i + 1])
            i += 2
        elif args[i].startswith("--"):
            i += 1
        else:
            files.append(os.path.relpath(os.path.abspath(args[i]), ROOT))
            i += 1
    files = files or corpus()
    counts = collections.Counter()
    found = []
    with cf.ThreadPoolExecutor(max_workers=jobs) as pool:
        for path, res in pool.map(lambda p: check(loft, p, libs, mem_gb, limit), files):
            if res is None:
                counts["not reached"] += 1
                continue
            states, diags, protos, gaps = res
            counts["checked"] += 1
            if gaps:
                counts["replay gaps"] += 1
            for kind, items in (("end state", states), ("diagnostics", diags),
                                ("protocols", protos)):
                if items:
                    counts[kind] += 1
                    found.extend((path, kind, x) for x in items)
    print(f"pass 3 forced on {counts['checked']} program(s) ({counts['not reached']} stop "
          f"before it); it changed: end states in {counts['end state']}, diagnostics in "
          f"{counts['diagnostics']}, return protocols in {counts['protocols']} (and pass 3 "
          f"did not replay a diagnostic of pass 2 in {counts['replay gaps']})")
    if "--list" in args:
        for path, kind, item in found:
            print(f"  {path}\t{kind}\t{item[:300]}")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
