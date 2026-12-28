#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The costliest files of a per-file build (@PLN249 B10d, B13).

    unit_times.py DIR_OR_TSV [--by front_ms|front_kib|cc_ms|cc_kib|unit_bytes|total_ms] [--top N]
                  [--against DIR_OR_TSV]

Reads the `times.tsv` a per-file build keeps beside its headers (or in its unit cache) and
lists the files that cost most by one column, `total_ms` (front end plus C compile) by
default.  Memory is the peak resident size in KiB of the C compile (`cc_kib`), or of the front
end a file had for itself (`front_kib`); a file read by the program's front end has its time there
alone.
`--against` names an earlier build's table and lists the files whose figure moved most.
A table may also be `github:TOOL`, the newest build of a check tool made on GitHub, or
`github:TOOL:N`, the N-th one before it.  Time a tool there: each is built on a machine of its own,
where a shared one times its neighbours too.

    unit_times.py github:lil_vm --by cc_ms --against github:lil_vm:1
"""
import json
import os
import sys
import urllib.request

COLS = ["front_ms", "front_kib", "cc_ms", "cc_kib", "unit_bytes"]


RELEASE = "https://api.github.com/repos/loft-lang/loft/releases/tags/tools"


def with_earlier(tables):
    """The first of `tables` (the newest), each C compile it lacks taken from the next one that
    has it for a file whose C is as long: a build reuses the objects of the builds before it, and
    then compiles only what changed.  And how many it took."""
    known, out, taken = {}, tables[0][:1], 0
    for table in tables[1:]:
        for cells in (line.split("\t") for line in table[1:]):
            if len(cells) == 7 and cells[3]:
                known.setdefault((cells[0], cells[5]), cells[3:5])
    for cells in (line.split("\t") for line in tables[0][1:]):
        if len(cells) == 7 and not cells[3] and (cells[0], cells[5]) in known:
            cells[3:5] = known[cells[0], cells[5]]
            taken += 1
        out.append("\t".join(cells))
    return out, taken


def lines_of(path):
    if path.startswith("github:"):
        tool, _, back = path.removeprefix("github:").partition(":")
        with urllib.request.urlopen(RELEASE, timeout=30) as r:
            assets = json.load(r)["assets"]
        found = sorted((a["created_at"], a["name"], a["browser_download_url"]) for a in assets
                       if a["name"].startswith(tool + "-") and a["name"].endswith(".times.tsv"))
        nr = int(back or 0)
        if nr >= len(found):
            sys.exit(f"{path}: GitHub keeps {len(found)} table(s) of {tool}")
        when, name, _ = found[-1 - nr]
        tables = []
        for _, _, url in reversed(found[:len(found) - nr]):
            with urllib.request.urlopen(url, timeout=30) as r:
                tables.append(r.read().decode("utf-8").splitlines())
        lines, taken = with_earlier(tables)
        print(f"{name}, built {when}" + (f"; the C compile of {taken} files is an earlier build's, "
                                         "of the same C" if taken else ""), file=sys.stderr)
        return lines
    if os.path.isdir(path):
        path = os.path.join(path, "times.tsv")
    with open(path, encoding="utf-8") as f:
        return f.read().splitlines()


def read(path):
    rows = []
    for line in lines_of(path)[1:]:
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
