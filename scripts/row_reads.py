#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 R2 — the reads of a body's facts before they are final, counted over the corpus.

Each program of tests/scripts and tests/docs is checked (`loft --check`) under
`LOFT_TRACE_ROWS=1`, which prints one line per distinct read, during a body's walk, of another
body's code or return that is not final for that walk (`Data::trace_row_read`):

    rows <first|final> <reader> reads <body> <column> at <site>

`index/row_reads.tsv` holds every such line per program, and is a ratchet: no program gains a
line, so the total only falls.  R2 ends when it is empty (@PLN251 steps.md § R2).

    scripts/row_reads.py                # the ratchet: fail on a line the table does not hold
    scripts/row_reads.py --write        # record the table (the whole corpus)
    scripts/row_reads.py --list FILE…   # the lines of these programs, no ratchet
    scripts/row_reads.py --by site      # the totals per site (or reader, body, column)
"""
import argparse, concurrent.futures as cf, glob, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TABLE = os.path.join(ROOT, "index", "row_reads.tsv")
CORPUS = ("tests/scripts/*.loft", "tests/docs/*.loft")


def reads(loft, path):
    """The trace's lines for one program, or one `error` line when the check did not end."""
    try:
        r = subprocess.run([loft, "--check", path], capture_output=True, text=True, errors="replace",
                           timeout=300, cwd=ROOT,
                           env=dict(os.environ, LOFT_TRACE_ROWS="1", LOFT_NO_CACHE="1"))
    except subprocess.TimeoutExpired:
        return ["error timeout"]
    return sorted({l for l in r.stderr.splitlines() if l.startswith("rows ")})


def measure(loft, files, jobs):
    with cf.ThreadPoolExecutor(jobs) as pool:
        got = dict(zip(files, pool.map(lambda f: reads(loft, f), files)))
    return {os.path.relpath(os.path.abspath(f), ROOT): v for f, v in got.items()}


def load():
    table = {}
    if os.path.exists(TABLE):
        for line in open(TABLE, encoding="utf-8"):
            if line.startswith("#") or not line.strip():
                continue
            prog, read = line.rstrip("\n").split("\t", 1)
            table.setdefault(prog, set()).add(read)
    return table


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("files", nargs="*")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--write", action="store_true")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--by", choices=("site", "reader", "body", "column"))
    a = ap.parse_args()
    files = a.files or sorted(f for g in CORPUS for f in glob.glob(os.path.join(ROOT, g)))
    got = measure(os.path.abspath(a.loft), files, a.jobs)
    total = sum(len(v) for v in got.values())
    if a.by:
        # (A generic instance's name may hold spaces: `i_18integer(0, 255)s1?_n_tail`.)
        shape = re.compile(r"^rows \w+ (?P<reader>.+) reads (?P<body>.+) (?P<column>\S+) at (?P<site>\S+)$")
        counts = {}
        for v in got.values():
            for l in v:
                m = shape.match(l)
                k = m.group(a.by) if m else l
                counts[k] = counts.get(k, 0) + 1
        for k, n in sorted(counts.items(), key=lambda kv: -kv[1]):
            print(f"{n:6}  {k}")
    if a.list:
        for prog, v in sorted(got.items()):
            for l in v:
                print(f"{prog}\t{l}")
    if a.write:
        with open(TABLE, "w", encoding="utf-8") as out:
            out.write("# @PLN251 R2: every read of a body's facts before they are final, per program\n"
                      "# (scripts/row_reads.py).  A ratchet: no program gains a line.  Rewrite with\n"
                      "# `scripts/row_reads.py --write` over the whole corpus.\n")
            out.write(f"# {len(got)} programs, {total} reads\n")
            for prog, v in sorted(got.items()):
                for l in v:
                    out.write(f"{prog}\t{l}\n")
    print(f"# {len(got)} programs, {total} reads in {sum(1 for v in got.values() if v)} of them")
    if a.write or a.list or a.by:
        return 0
    table = load()
    new = [(p, l) for p, v in sorted(got.items()) for l in v if l not in table.get(p, set())]
    for p, l in new:
        print(f"new\t{p}\t{l}")
    return 1 if new else 0


if __name__ == "__main__":
    sys.exit(main())
