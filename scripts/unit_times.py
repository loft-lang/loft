#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The costliest files of a per-file build (@PLN249 B10d, B13).

    unit_times.py DIR_OR_TSV [--by front_ms|front_kib|cc_ms|cc_kib|unit_bytes|total_ms] [--top N]
                  [--against DIR_OR_TSV]

Reads the `times.tsv` a per-file build keeps beside its headers (or in its unit cache) and
lists the files that cost most by one column, `total_ms` (front end plus C compile) by
default.  Memory is the peak resident size in KiB of each process.
`--against` names an earlier build's table and lists the files whose figure moved most.  The tables
of the builds made on GitHub lie in the `tools` pre-release, `<tool>-<key>-linux-x86_64.times.tsv`.
"""
import os
import sys

COLS = ["front_ms", "front_kib", "cc_ms", "cc_kib", "unit_bytes"]


def read(path):
    if os.path.isdir(path):
        path = os.path.join(path, "times.tsv")
    rows = []
    with open(path, encoding="utf-8") as f:
        next(f, None)
        for line in f:
            cells = line.rstrip("\n").split("\t")
            if len(cells) != 7:
                continue
            row = {c: (int(v) if v else None) for c, v in zip(COLS, cells[1:6])}
            row["file"] = cells[0]
            parts = [row["front_ms"], row["cc_ms"]]
            row["total_ms"] = sum(p for p in parts if p is not None) if any(parts) else None
            rows.append(row)
    return rows


def moved(rows, earlier, by, top):
    new, old = ({r["file"]: r[by] for r in t if r[by] is not None} for t in (rows, earlier))
    print(f"moved\t{by}\tbefore\tfile")
    both = sorted(new.keys() | old.keys(), key=lambda f: (-abs(new.get(f, 0) - old.get(f, 0)), f))
    for f in both[:top]:
        print(f"{new.get(f, 0) - old.get(f, 0):+d}\t{new.get(f, '-')}\t{old.get(f, '-')}\t{f}")
    print(f"{sum(new.values()) - sum(old.values()):+d}\t{sum(new.values())}\t{sum(old.values())}\tall files")


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__.strip())
        return 0 if argv else 2
    path, against = argv[0], None
    by, top = "total_ms", 20
    rest = argv[1:]
    while rest:
        flag = rest.pop(0)
        if flag == "--by" and rest:
            by = rest.pop(0)
        elif flag == "--top" and rest:
            top = int(rest.pop(0))
        elif flag == "--against" and rest:
            against = rest.pop(0)
        else:
            print(f"unknown argument: {flag}", file=sys.stderr)
            return 2
    if by not in COLS + ["total_ms"]:
        print(f"--by takes one of {', '.join(COLS + ['total_ms'])}", file=sys.stderr)
        return 2
    rows = read(path)
    if against:
        moved(rows, read(against), by, top)
        return 0
    rows = [r for r in rows if r[by] is not None]
    rows.sort(key=lambda r: r[by], reverse=True)
    show = lambda v: "-" if v is None else str(v)
    print("\t".join([by] + [c for c in ["total_ms"] + COLS if c != by] + ["file"]))
    for r in rows[:top]:
        print("\t".join([show(r[by])] + [show(r[c]) for c in ["total_ms"] + COLS if c != by] + [r["file"]]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
