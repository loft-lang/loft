#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Where each refusal of the suite's cells stands, by the Rust compiler and by loft in loft.

    refusal_places.py SUITE --loft LOFT --front RUN_FRONT --std STD_STORE > refusal_places.tsv

RUN_FRONT runs `selfhost/bench/lil_front_driver.py` on built tools; STD_STORE is the image
`loft --emit-std` writes.  Every cell with an `@EXPECT_ERROR` is read from a copy without that mark,
which the port would answer with `ok` and no place.  One row for each refusal Rust gives: `same`
(text and place), `column` (another column of the line), `line` (another line), `text` (no refusal
with that text, beside the port's nearest one); `same` is only counted, and `port says` is filled
where it differs.  One `none` row for a cell one side gives nothing for.  `loft --check` gives no
refusal of the scope pass, so most `none` rows are cells the count does not reach.
"""
import argparse
import concurrent.futures as cf
import os
import re
import shutil
import subprocess
import sys
import tempfile

RUST = re.compile(r"^error(?:\[[\w-]+\])?: (.*)\n\s+--> (.*):(\d+):(\d+)$", re.M)
PORT = re.compile(r"^\s*Error(?:\[[\w-]+\])?: (.*) at (\S+):(\d+):(\d+)$", re.M)


def said(cmd, env):
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=100)
    except subprocess.TimeoutExpired:
        return ""
    return r.stdout + r.stderr


def found(pattern, text):
    return [(m[1], os.path.basename(m[2]), int(m[3]), int(m[4])) for m in pattern.finditer(text)]


def place(m, cell):
    at = f"{m[2]}:{m[3]}"
    return at if m[1] == os.path.basename(cell) else f"{m[1]}:{at}"


def rows(cell, rust, port):
    if not rust or not port:
        yield "none", cell, f"{len(rust)} refusals", "", f"{len(port)} refusals", ""
        return
    for m in rust:
        like = [q for q in port if q[:2] == m[:2]]
        near = min(like, key=lambda q: (abs(q[2] - m[2]), abs(q[3] - m[3])), default=None)
        if near is None:
            near = min(port, key=lambda q: (abs(q[2] - m[2]), abs(q[3] - m[3])))
            kind = "text"
        else:
            kind = "same" if near == m else "column" if near[2] == m[2] else "line"
        yield kind, cell, place(m, cell), m[0], place(near, cell), near[0]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("suite")
    ap.add_argument("--loft", required=True)
    ap.add_argument("--front", required=True)
    ap.add_argument("--std", required=True)
    o = ap.parse_args()
    env = {k: v for k, v in os.environ.items() if k != "LOFT_NO_WARNINGS"}
    env["LOFT_NO_CACHE"] = "1"
    count = {}
    with tempfile.TemporaryDirectory(prefix="refusal-places-") as tmp:
        root = os.path.join(tmp, "suite")
        for part in ("rules", "lib"):
            if os.path.isdir(os.path.join(o.suite, part)):
                shutil.copytree(os.path.join(o.suite, part), os.path.join(root, part))
        cells = []
        for d, _, names in os.walk(os.path.join(root, "rules")):
            for n in names:
                f = os.path.join(d, n)
                if not n.endswith(".loft"):
                    continue
                with open(f, encoding="utf-8") as fh:
                    src = fh.read()
                if "@EXPECT_ERROR" in src:
                    with open(f, "w", encoding="utf-8") as fh:
                        fh.write(src.replace("@EXPECT_ERROR", "@EXPECT-ERROR"))
                    cells.append(f)
        cells.sort()

        def one(f):
            image = os.path.join(tmp, f"{cells.index(f)}.store")
            return (os.path.relpath(f, root),
                    found(RUST, said([os.path.abspath(o.loft), "--check", f], env)),
                    found(PORT, said([os.path.abspath(o.front), "--emit-image", image, f, o.std], env)))

        print("kind\tcell\trust\trust says\tport\tport says")
        with cf.ThreadPoolExecutor(4) as pool:
            for cell, rust, port in pool.map(one, cells):
                for r in rows(cell, rust, port):
                    count[r[0]] = count.get(r[0], 0) + 1
                    if r[0] == "same":
                        continue
                    if r[0] != "text":
                        r = (*r[:5], "")
                    print("\t".join(c.replace("\t", " ") for c in r))
    print(f"{len(cells)} cells: " + ", ".join(f"{k} {v}" for k, v in sorted(count.items())), file=sys.stderr)


if __name__ == "__main__":
    main()
