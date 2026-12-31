#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The return-drift census (@PLN233 phase 0): functions whose return protocol pass 2 changed.

Each corpus program is parsed with `LOFT_RETURN_DRIFT=1`, which makes the parser report every
function whose return dependencies differ between the two passes (`Parser::report_return_drift`).
HARMFUL is pass 1 recording a borrow of a visible parameter that pass 2 drops: a caller typed on
pass 1 keeps the borrow and never frees what it owns (loft#2660).  LATE is pass 2 adding one: such
a caller takes a view of its own record for a fresh one, and frees it (loft#3582).

    scripts/return_drift.py [--loft LOFT] [--jobs N] [--list]   # the census, per program
    scripts/return_drift.py --check                              # fail when HARMFUL rose
    scripts/return_drift.py --write-baseline                     # record today's counts

The baseline (`index/return_drift.tsv`) is a ratchet: the harmful and the late count may fall and
may not rise.  The corpus is `scripts/corpus_files.sh` (tests/scripts, tests/docs, examples, the suite).
"""
import concurrent.futures as cf
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "index", "return_drift.tsv")


def corpus():
    r = subprocess.run(["bash", os.path.join(ROOT, "scripts", "corpus_files.sh")], cwd=ROOT,
                       capture_output=True, text=True)
    return [l for l in r.stdout.splitlines() if l.strip()]


def drift_of(loft, path):
    env = dict(os.environ, LOFT_RETURN_DRIFT="1", LOFT_NO_CACHE="1")
    full = os.path.join(ROOT, path)
    try:
        r = subprocess.run([loft, "introspect", os.path.basename(full)], cwd=os.path.dirname(full),
                           env=env, capture_output=True, text=True, timeout=120)
        err = r.stderr
    except subprocess.TimeoutExpired:
        return path, None
    rows = []
    for line in err.splitlines():
        if line.startswith("return-drift\t"):
            parts = line.split("\t")
            if len(parts) >= 6:
                rows.append((parts[1], parts[2], parts[3], parts[4], parts[5]))
            elif len(parts) == 2 and parts[1].split(" ")[0] in ("settled", "unsettled"):
                # Pass 2 repeated to settle the returns (`LOFT_PASS2_REPEAT`): how often, and
                # whether a caller still read a stale one when the bound stopped it.
                word, n = parts[1].split(" ")[0], int(parts[1].split(" ")[2])
                rows.append((word, path, n, n, word))
    return path, rows


def measure(loft, jobs):
    files = corpus()
    out = {}
    with cf.ThreadPoolExecutor(max_workers=jobs) as pool:
        for path, rows in pool.map(lambda p: drift_of(loft, p), files):
            out[path] = rows
    return files, out


def counts(out):
    names, programs, harmful, hnames, hprograms = set(), set(), 0, set(), set()
    late = 0
    repeated, unsettled, most = 0, 0, 0
    for path, rows in out.items():
        for name, at, p1, p2, kind in rows or []:
            if kind in ("settled", "unsettled"):
                repeated += 1
                unsettled += kind == "unsettled"
                most = max(most, p1)
                continue
            names.add(name)
            programs.add(path)
            late += kind == "late"
            if kind == "harmful":
                harmful += 1
                hnames.add(name)
                hprograms.add(path)
    c = {"drift-names": len(names), "drift-programs": len(programs), "harmful": harmful,
         "harmful-names": len(hnames), "harmful-programs": len(hprograms), "late": late}
    if repeated:
        c.update({"repeated-programs": repeated, "most-repeats": most, "unsettled": unsettled})
    return c


def main():
    args = sys.argv[1:]
    if "-h" in args or "--help" in args:
        print(__doc__)
        return 0
    loft = os.path.join(ROOT, "target", "debug", "loft")
    if "--loft" in args:
        loft = os.path.abspath(args[args.index("--loft") + 1])
    jobs = int(args[args.index("--jobs") + 1]) if "--jobs" in args else 6
    files, out = measure(loft, jobs)
    c = counts(out)
    timed = sum(1 for v in out.values() if v is None)
    print(f"return drift over {len(files)} programs ({timed} timed out): "
          f"{c['drift-names']} function(s) in {c['drift-programs']} program(s) change their return "
          f"between the passes; HARMFUL {c['harmful']} instance(s), {c['harmful-names']} name(s), "
          f"{c['harmful-programs']} program(s); LATE {c['late']}")
    if "repeated-programs" in c:
        print(f"pass 2 repeated in {c['repeated-programs']} program(s), at most "
              f"{c['most-repeats']} time(s); UNSETTLED {c['unsettled']}")
    if "--list" in args:
        for path in sorted(out):
            for name, at, p1, p2, kind in out[path] or []:
                if kind in ("harmful", "late"):
                    print(f"  {path}\t{name}\t{p1} -> {p2}\t{kind}")
                elif kind in ("settled", "unsettled"):
                    print(f"  {path}\t{kind} after {p1} repeat(s)")
    if "--write-baseline" in args:
        with open(BASELINE, "w", encoding="utf-8") as fh:
            fh.write("# The return-drift census (scripts/return_drift.py, @PLN233): counts over the corpus.\n"
                     "# A ratchet: `harmful` and `late` may fall and may not rise.\n")
            for k, v in c.items():
                fh.write(f"{k}\t{v}\n")
        print(f"wrote {os.path.relpath(BASELINE, ROOT)}")
    if "--check" in args:
        base = {}
        if os.path.exists(BASELINE):
            for line in open(BASELINE, encoding="utf-8"):
                if line.startswith("#") or "\t" not in line:
                    continue
                k, v = line.rstrip("\n").split("\t")
                base[k] = int(v)
        was = base.get("harmful")
        if was is not None and c["harmful"] > was:
            print(f"return drift: HARMFUL rose {was} -> {c['harmful']} — a function's pass-1 return "
                  "borrows a parameter pass 2 no longer does (--list names them)")
            return 1
        if was is not None and c["harmful"] < was:
            print(f"return drift: HARMFUL fell {was} -> {c['harmful']} — record it: --write-baseline")
        late = base.get("late")
        if late is not None and c["late"] > late:
            print(f"return drift: LATE rose {late} -> {c['late']} — a return borrows a parameter its "
                  "callers were not told of (`Parser::close_late_borrows`; --list names them)")
            return 1
        # @PLN233 — pass 3 is allowed, but each program it changes is a pass-2 defect: a caller
        # read a return protocol pass 2 then changed.  A ratchet: the count may only fall.
        was3, now3 = base.get("repeated-programs"), c.get("repeated-programs", 0)
        if was3 is not None and now3 > was3:
            print(f"return drift: pass 3 changed {now3} program(s), the baseline is {was3} — "
                  "each is a pass-2 defect (--list names them; @PLN233 § Pass 3)")
            return 1
        if was3 is not None and now3 < was3:
            print(f"return drift: pass 3 changed {now3} program(s), down from {was3} — record "
                  "it: --write-baseline")
    return 0


if __name__ == "__main__":
    sys.exit(main())
