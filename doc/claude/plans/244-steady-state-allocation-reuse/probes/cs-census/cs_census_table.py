#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN244 coding-standard-build.md step 1 — the census table from cs_census_run.sh's output.

  cs_census_table.py NAME=OUT …

Each NAME=OUT pair is a column: OUT is a directory cs_census_run.sh wrote.  Prints one
markdown row per kind (the sites a later step warns of; `marked` sites, which already say
their deviation, are shown in brackets), then the coverage row: the sources no compile
reached, of all sources.
"""
import sys
from collections import Counter

KINDS = [
    ("recursive", "routines on a call cycle (step 4)"),
    ("calls-fn-value", "routines calling through a function value (steps 4, 7)"),
    ("while", "`while` loops (step 3)"),
    ("while-true", "`while true` loops (step 3)"),
    ("for-open-range", "`for` over an open range (step 3)"),
    ("for-iterator", "`for` over a program's own iterator (step 3)"),
    ("for-generator", "`for` over a program's own generator (step 3)"),
    ("long", "routines over 100 lines (step 2)"),
    ("no-const", "read-only record or collection parameters without `const` (step 5)"),
    ("dropped", "dropped call results (step 6)"),
    ("fn-param", "parameters of function type (step 7)"),
    ("fn-field", "fields of function type (step 7)"),
]


def read(out):
    total, marked = Counter(), Counter()
    with open(f"{out}/sites.tsv", encoding="utf-8") as f:
        for line in f:
            cols = line.rstrip("\n").split("\t")
            if len(cols) < 5:
                continue
            total[cols[1]] += 1
            if cols[4].endswith("marked"):
                marked[cols[1]] += 1
    lines = lambda p: sum(1 for _ in open(p, encoding="utf-8"))
    return total, marked, lines(f"{out}/unreached.txt"), lines(f"{out}/sources.txt")


def main(pairs):
    cols = [(p.split("=", 1)[0], read(p.split("=", 1)[1])) for p in pairs]
    print("| Kind | " + " | ".join(n for n, _ in cols) + " |")
    print("|---|" + "---:|" * len(cols))
    for kind, label in KINDS:
        cells = []
        for _, (total, marked, _, _) in cols:
            cell = str(total[kind])
            if marked[kind]:
                cell += f" [{marked[kind]}]"
            cells.append(cell)
        print(f"| {label} | " + " | ".join(cells) + " |")
    print("| sources no compile reached | " +
          " | ".join(f"{u} of {s}" for _, (_, _, u, s) in cols) + " |")


if __name__ == "__main__":
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        sys.exit(0)
    main(sys.argv[1:])
