#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN237 G0's comparison: the store records against the graph set beside them.

Every run has the records and the graph set on (`LOFT_OWN_ORACLE=check-records`,
`LOFT_RECORDS_SHAPES=1`) and the runtime's store-fault detectors armed, as `own_sweep.py`
runs a cell.  Each checker gets a verdict against the runtime: CAUGHT (a fault, and a finding),
MISS (a fault, no finding), STATIC (a finding, no fault), CLEAN, and for the graphs GAVE-UP
(past their cap, or the records lost the function).  A leak is not a fault here: the graphs
do not look for one.

    probes/shapes_compare.py [--loft BIN] [--suite DIR] [--jobs N] [--stash] [--catches] [--clean]
                             [--extra SWITCH[+SWITCH]]

  --stash    the 24 shapes of `stash_matrix.py`, with every cure on and with the hand-over off
  --catches  every `@catches` pair of the language suite, the cure switched off
  --clean    every suite cell with no switch (the false-finding side)

With none of the three, all three.  Prints a table per group and every run where the two
disagree, then the combined checker's verdict (the records' findings the graphs did not veto,
with the graphs' own) per group.  `--extra` arms a switch in every run: a records patch
switched off, measured on the combined checker (@PLN237 H3).
"""

import argparse
import collections
import concurrent.futures
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", "..", "..", ".."))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
sys.path.insert(0, HERE)

import own_sweep  # noqa: E402  (the runtime's fault patterns and the cell's armed switches)
import stash_matrix  # noqa: E402  (the 24 stash shapes)

RED_KIND = re.compile(r"^RED [^:]*: store-([a-z-]+)", re.M)
SHAPE_KIND = re.compile(r"^SHAPE [^:]*: store-([a-z-]+)", re.M)
SHAPE_SUM = re.compile(r"STORE-SHAPES: (\d+) finding\(s\); gave up in (\d+) function\(s\); "
                       r"at most (\d+) graph\(s\); (\d+) arm")
CATCHES = re.compile(r"@catches:\s*(LOFT_[A-Z0-9_+]+)")
STORE_KINDS = {"use-after-end", "double-end", "re-free", "wrong-end"}


def run_one(loft, path, switch, tests, timeout, extra=""):
    env = dict(os.environ)
    env.update(LOFT_TIMEOUT=str(timeout), LOFT_STRICT_STORES="1", LOFT_POISON="1",
               LOFT_DOUBLE_FREE="1", LOFT_OWN_ORACLE="check-records", LOFT_NO_CACHE="1",
               LOFT_RECORDS_SHAPES="1")
    fd, fault_log = tempfile.mkstemp(prefix="shapes_cmp_", suffix=".jsonl")
    os.close(fd)
    env["LOFT_FAULT_LOG"] = fault_log
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in own_sweep.ARMED.findall(fh.read()):
                env.update(own_sweep.ARMED_SWITCH.findall(line))
    except OSError:
        pass
    for sw in filter(None, f"{switch or ''}+{extra}".split("+")):
        env[sw] = "1"
    cmd = [loft, "--tests" if tests else "--interpret", path]
    try:
        p = subprocess.run(cmd, env=env, capture_output=True, text=True, errors="replace",
                           timeout=timeout + 10, cwd=os.path.dirname(path),
                           preexec_fn=own_sweep.cap_memory)
        out = p.stdout + p.stderr
    except subprocess.TimeoutExpired:
        os.unlink(fault_log)
        return None
    faults = {k for k, rx in own_sweep.FAULTS if rx.search(out)}
    faults |= set(own_sweep.logged_kinds(fault_log))
    os.unlink(fault_log)
    faults.discard("leak")
    reds = set(RED_KIND.findall(out)) & STORE_KINDS
    shapes = set(SHAPE_KIND.findall(out))
    m = SHAPE_SUM.search(out)
    gave_up = bool(m and int(m.group(2)))
    stats = (int(m.group(3)), int(m.group(4))) if m else (0, 0)
    return faults, reds, shapes, gave_up, stats, out


def verdict(faults, found):
    """CAUGHT only where a finding's kind answers a fault's (`own_sweep.ANSWERS`); a fault
    beside findings of other kinds only is CAUGHT? — a coincidence until read."""
    if faults:
        if not found:
            return "MISS"
        return "CAUGHT" if own_sweep.matched(",".join(sorted(faults)), ",".join(sorted(found))) else "CAUGHT?"
    return "STATIC" if found else "CLEAN"


def jobs_stash(work):
    out = []
    for sk, (one, two) in stash_matrix.STASH.items():
        for rk, (pre, post) in stash_matrix.REBIND.items():
            for n in (1, 2):
                name = f"{sk}_{rk}_{n}"
                path = os.path.join(work, name + ".loft")
                with open(path, "w", encoding="utf-8") as f:
                    f.write(stash_matrix.source(two if n == 2 else one, pre, post, n == 2))
                out.append(("stash", name, path, "", False))
                out.append(("stash", name, path, "LOFT_NO_KEPT_RECORD_HANDOVER", False))
    return out


def jobs_suite(suite, catches, clean):
    out = []
    for root, _, files in os.walk(os.path.join(suite, "rules")):
        for f in sorted(files):
            if not f.endswith(".loft"):
                continue
            path = os.path.join(root, f)
            rel = os.path.relpath(path, suite)
            if clean:
                out.append(("clean", rel, path, "", True))
            if catches:
                with open(path, encoding="utf-8", errors="replace") as fh:
                    for sw in sorted(set(CATCHES.findall(fh.read()))):
                        out.append(("catches", rel, path, sw, True))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "debug", "loft"))
    ap.add_argument("--suite", default=os.environ.get(
        "LOFT_SUITE_DIR", os.path.join(ROOT, "..", "loft-suite")))
    ap.add_argument("--jobs", type=int, default=8)
    ap.add_argument("--timeout", type=int, default=60)
    ap.add_argument("--stash", action="store_true")
    ap.add_argument("--catches", action="store_true")
    ap.add_argument("--clean", action="store_true")
    ap.add_argument("--keep", default="")
    ap.add_argument("--extra", default="")
    a = ap.parse_args()
    if not (a.stash or a.catches or a.clean):
        a.stash = a.catches = a.clean = True
    work = a.keep or tempfile.mkdtemp(prefix="shapes_cmp_")
    os.makedirs(work, exist_ok=True)
    todo = (jobs_stash(work) if a.stash else []) + jobs_suite(a.suite, a.catches, a.clean)
    table = collections.defaultdict(collections.Counter)
    combined = collections.defaultdict(collections.Counter)
    combined_runs = []
    disagree = []
    max_graphs = shadowed = timeouts = 0
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        futs = {pool.submit(run_one, a.loft, path, sw, tests, a.timeout, a.extra): (grp, name, sw)
                for grp, name, path, sw, tests in todo}
        for fut in concurrent.futures.as_completed(futs):
            grp, name, sw = futs[fut]
            res = fut.result()
            if res is None:
                timeouts += 1
                continue
            faults, reds, shapes, gave_up, (mg, sh), out = res
            max_graphs, shadowed = max(max_graphs, mg), shadowed + sh
            if "panicked at src/store_records" in out:
                table[grp][("CRASH", "CRASH")] += 1
                disagree.append((grp, name, sw or "-", "checker-panic", "CRASH", "-", "CRASH", "-"))
                continue
            rv = verdict(faults, reds)
            # A function that gave up says nothing; the findings of the others still count.
            sv = "GAVE-UP" if gave_up and not shapes else verdict(faults, shapes)
            table[grp][(rv, sv)] += 1
            cv = verdict(faults, reds | shapes)
            combined[grp][cv] += 1
            combined_runs.append((grp, cv, sw or "-", ",".join(sorted(reds | shapes)) or "-", name))
            if rv != sv or "?" in rv or "?" in sv:
                disagree.append((grp, name, sw or "-", ",".join(sorted(faults)) or "-",
                                 rv, ",".join(sorted(reds)) or "-", sv,
                                 ",".join(sorted(shapes)) or "-"))
    for grp in ("stash", "catches", "clean"):
        if grp not in table:
            continue
        print(f"== {grp}: records verdict x graphs verdict")
        for (rv, sv), n in sorted(table[grp].items(), key=lambda x: -x[1]):
            print(f"  {n:5}  records {rv:<7} graphs {sv}")
    print(f"\nat most {max_graphs} graph(s) in one state; {shadowed} arm(s) the records rule "
          f"out where a graph runs; {timeouts} timeout(s)")
    print("\n== where they disagree (group, program, switch, runtime, records, graphs)")
    for row in sorted(disagree):
        grp, name, sw, fl, rv, rk, sv, sk = row
        print(f"  {grp:<7} {sw:<34} rt={fl:<10} records {rv:<7}{rk:<24} graphs {sv:<7}{sk:<24} {name}")
    print("\n== the combined checker (records not vetoed, and the graphs)")
    for grp in ("stash", "catches", "clean"):
        if grp in combined:
            row = "  ".join(f"{v} {n}" for v, n in sorted(combined[grp].items()))
            print(f"  {grp:<8} {row}")
    print("\n== combined verdicts other than CLEAN and CAUGHT (group, verdict, switch, findings)")
    for grp, cv, sw, found, name in sorted(combined_runs):
        if cv not in ("CLEAN", "CAUGHT"):
            print(f"  {grp:<7} {cv:<8} {sw:<34} {found:<24} {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
