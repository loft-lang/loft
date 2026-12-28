#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The lifetime report of every program: each has to read clean.

    scripts/lifetime_scan.py [--loft BIN] [--shard I/N] [--jobs N] [PROGRAM.loft ...]

Compiles each program of `tests/scripts`, `selfhost/front/cells` and the language suite under
`LOFT_LIFETIME_CHECK` and prints every problem the store records find: a leak, a store ended twice
or used after its end.  No program runs.  A line is a gap in the records or a defect of the
compiler, fixed in the three places of STORE_RECORDS.md § Every new defect.

Exit 1 on a problem, and when so few programs gave a report that the scan shows nothing.
`--shard 0/2` takes every second program, for a machine of its own.
"""
import argparse
import concurrent.futures as cf
import glob
import os
import subprocess
import sys
import tempfile

import corpus

ROOT = corpus.ROOT
# Nearly every program compiles and so has a report; under this share the scan read silence.
REPORTING = 0.8


def programs():
    cells = glob.glob(os.path.join(ROOT, "selfhost", "front", "cells", "*.loft"))
    return corpus.corpus_files(docs=False, suite=False) + sorted(cells) + corpus.suite_files()


def lib_args(path):
    """`--lib` for each directory the program's `@ARGS` name: from the suite's root for a program of
    the suite, from the repository's for any other; those of `tests/scripts` have `tests/lib` too."""
    suite = corpus.suite_dir()
    base = suite if path.startswith(suite + os.sep) else ROOT
    libs = []
    with open(path, encoding="utf-8", errors="replace") as fh:
        for line in fh.read().splitlines()[:20]:
            if line.strip().startswith("// @ARGS:"):
                words = line.split()
                libs += [os.path.join(base, b) for a, b in zip(words, words[1:]) if a == "--lib"]
    if os.path.dirname(path) == os.path.join(ROOT, "tests", "scripts"):
        libs.append(os.path.join(ROOT, "tests", "lib"))
    return [word for lib in libs for word in ("--lib", lib)]


def report_of(loft, path):
    """The problems of one program, or `None` when it gave no report: it does not compile."""
    with tempfile.TemporaryDirectory(prefix="loft-lifetime-") as tmp:
        env = {**os.environ, "LOFT_NO_CACHE": "1", "LOFT_TIMEOUT": "120", "LOFT_LIFETIME_CHECK": "-"}
        p = subprocess.run([loft, *lib_args(path), "--emit-image", os.path.join(tmp, "image"), path],
                           cwd=ROOT, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                           stderr=subprocess.PIPE)
    lines = p.stderr.decode("utf-8", "replace").splitlines()
    if not any(line.startswith("# ") for line in lines):
        return None
    rows = [line.split("\t") for line in lines if not line.startswith("#") and line.count("\t") >= 5]
    return sorted({"\t".join((r[1], r[2], r[3], r[5])) for r in rows})


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("programs", nargs="*")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--shard", default="0/1", metavar="I/N")
    ap.add_argument("--jobs", type=int, default=os.cpu_count())
    o = ap.parse_args()
    if not o.programs and not corpus.suite_files():
        return "the language suite is not here, so most programs are not read"
    index, _, of = o.shard.partition("/")
    paths = ([os.path.abspath(p) for p in o.programs] or programs())[int(index)::int(of)]
    loft = os.path.abspath(o.loft)
    with cf.ThreadPoolExecutor(o.jobs) as pool:
        reports = list(pool.map(lambda p: report_of(loft, p), paths))
    found = [f"{corpus.rel(p)}: {line}" for p, lines in zip(paths, reports) for line in lines or ()]
    read = sum(r is not None for r in reports)
    print("\n".join([*found, f"lifetime scan: {len(found)} problem(s), {read} of {len(paths)} programs gave a report"]))
    if read < REPORTING * len(paths):
        return "most programs did not compile, so the scan shows nothing"
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
