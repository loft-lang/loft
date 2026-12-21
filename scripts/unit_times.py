#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The costliest files of a per-file build (@PLN249 B10d, B13).

    unit_times.py DIR_OR_TSV [--by front_ms|front_kib|cc_ms|cc_kib|unit_bytes|total_ms] [--top N]

Reads the `times.tsv` a per-file build keeps beside its headers (or in its unit cache) and
lists the files that cost most by one column, `total_ms` (front end plus C compile) by
default.  Memory is the peak resident size in KiB of each process.
"""
import os
import sys

COLS = ["front_ms", "front_kib", "cc_ms", "cc_kib", "unit_bytes"]


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__.strip())
        return 0 if argv else 2
    path = argv[0]
    if os.path.isdir(path):
        path = os.path.join(path, "times.tsv")
    by, top = "total_ms", 20
    rest = argv[1:]
    while rest:
        flag = rest.pop(0)
        if flag == "--by" and rest:
            by = rest.pop(0)
        elif flag == "--top" and rest:
            top = int(rest.pop(0))
        else:
            print(f"unknown argument: {flag}", file=sys.stderr)
            return 2
    if by not in COLS + ["total_ms"]:
        print(f"--by takes one of {', '.join(COLS + ['total_ms'])}", file=sys.stderr)
        return 2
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
    rows = [r for r in rows if r[by] is not None]
    rows.sort(key=lambda r: r[by], reverse=True)
    show = lambda v: "-" if v is None else str(v)
    print("\t".join([by] + [c for c in ["total_ms"] + COLS if c != by] + ["file"]))
    for r in rows[:top]:
        print("\t".join([show(r[by])] + [show(r[c]) for c in ["total_ms"] + COLS if c != by] + [r["file"]]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
