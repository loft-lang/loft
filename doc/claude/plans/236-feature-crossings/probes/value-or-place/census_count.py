#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 value-or-place census: count the lines census_run.sh / census_pkg.sh wrote.

Usage: census_count.py OUT.tsv...  Prints, per kind, the sites (distinct file:line:col) and the
programs they are in, split into REAL code and TESTS (a path under tests/, a suite rule cell,
doc programs), then the status counts.  A site is counted once even when two entry files reach
it."""
import collections, os, re, sys

TEST = re.compile(r"/(tests?|loft-suite[^/]*|falsified|probes|examples)/|/doc/")

def main(paths):
    sites = collections.defaultdict(set)
    progs = collections.defaultdict(set)
    status = collections.Counter()
    for p in paths:
        for line in open(p, encoding="utf-8", errors="replace"):
            f = line.rstrip("\n").split("\t")
            if f[0] == "STATUS":
                status[f[1]] += 1
                continue
            if len(f) < 6 or f[1] != "VPCENSUS":
                continue
            prog, kind, at = f[0], f[2], f[5]
            if not at.startswith("/"):  # loft names the file it was handed relative to its cwd
                base = prog if os.path.isdir(prog) else os.path.dirname(prog)
                at = os.path.normpath(os.path.join(base, at))
            where = "tests" if TEST.search(at) else "real"
            sites[(kind, where)].add(at)
            progs[(kind, where)].add(prog)
    kinds = sorted({k for k, _ in sites})
    print("kind\treal sites\treal programs\ttest sites\ttest programs")
    for k in kinds:
        r, t = (k, "real"), (k, "tests")
        print(f"{k}\t{len(sites[r])}\t{len(progs[r])}\t{len(sites[t])}\t{len(progs[t])}")
    print("status\t" + "\t".join(f"{k}={v}" for k, v in sorted(status.items())))

if __name__ == "__main__":
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        sys.exit(0)
    main(sys.argv[1:])
