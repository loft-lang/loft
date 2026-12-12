#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Where `loft fmt` and the hand-written loft disagree, by class.

    scripts/fmt_census.py [--loft BIN] [--examples N] [--class NAME] PATH…

Formats a copy of every `.loft` file under each PATH (the tree itself is not written) and
sorts every hunk the formatter changes into a class: what the formatter did to those lines.
One row per class: the hunks, the files they are in, and where to look.  `--class NAME`
lists that class's hunks as `file:line` with the lines before and after.

The census is the instrument of the formatter plan's validation pass: each class gets a
verdict there — the formatter's layout is the better one, or the rule is wrong — and a class
judged wrong is worked until its count is zero.  A class is a first sort, not a parse: when a
verdict needs two classes told apart, split the class here.

Exit 0 always: it reports, it does not gate.
"""

import argparse
import difflib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import defaultdict

SKIP_DIRS = {"native-auto", "target", "node_modules"}


def loft_files(root):
    """The files `loft fmt <dir>` reads: every `.loft` under `root` but build output."""
    if os.path.isfile(root):
        return [root]
    out = []
    for base, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d not in SKIP_DIRS)
        out += [os.path.join(base, f) for f in sorted(files) if f.endswith(".loft")]
    return out


def squash(lines):
    """The lines with no layout: whitespace and the commas the formatter may add are gone."""
    return re.sub(r"[\s,]+", "", "".join(lines))


def code(line):
    """A line without its trailing comment (a `//` in a string is rare enough for a census)."""
    return line.split("//")[0].rstrip()


def classify(a, b):
    """The class of one hunk: source lines `a` became formatted lines `b`."""
    if not b and all(not x.strip() for x in a):
        return "blank lines collapsed"
    if not a and all(not x.strip() for x in b):
        return "blank line added"
    if squash(a) != squash(b):
        return "other (tokens moved between hunks)"
    first = a[0].strip() if a else ""
    if len(a) == len(b):
        if all(x.strip() == y.strip() for x, y in zip(a, b)):
            cont = any(
                y.strip()[:2] in ("||", "&&") or y.strip()[:1] in ("+", "-", "*", "/", ".", "?")
                for y in b
            )
            return "indent: continuation line flattened" if cont else "indent only"
        if any(re.search(r"\S {2,}\S", code(x)) for x in a):
            return "spacing: aligned columns removed"
        if any(re.search(r"\S {2,}//", x) for x in a):
            return "spacing: aligned trailing comments removed"
        return "spacing inside a line"
    if len(b) > len(a):
        stranded = any(y.strip().startswith("else") for y in b) and not any(
            x.strip().startswith("else") for x in a
        )
        if re.match(r"(pub )?(fn|operator) ", first) and code(first).endswith("}"):
            return "split: one-line function body broken"
        if re.match(r"(pub )?(struct|enum|interface) ", first):
            return "split: one-line definition expanded"
        if stranded:
            return "split: block broken, `else` on its own line"
        if any(code(x).count(";") >= 2 for x in a):
            return "split: several statements in a one-line block"
        if any(code(x).rstrip().endswith("}") and "{" in x for x in a):
            return "split: one-line block broken"
        return "split: container or call broken"
    if any(not x.strip() for x in a):
        return "join: with blank lines collapsed"
    return "join: container or block put on one line"


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--loft", default="target/release/loft")
    ap.add_argument("--examples", type=int, default=1)
    ap.add_argument("--class", dest="only")
    ap.add_argument("paths", nargs="+")
    args = ap.parse_args()
    if not os.path.exists(args.loft):
        sys.exit(f"fmt_census: no loft binary at {args.loft} (--loft BIN)")

    files = [f for p in args.paths for f in loft_files(p)]
    hunks = defaultdict(list)  # class -> [(file, line, a, b)]
    changed = 0
    with tempfile.TemporaryDirectory() as tmp:
        copies = []
        for i, f in enumerate(files):
            c = os.path.join(tmp, f"{i}.loft")
            shutil.copyfile(f, c)
            copies.append(c)
        for at in range(0, len(copies), 200):
            subprocess.run(
                [args.loft, "fmt", "--write", *copies[at : at + 200]],
                stdout=subprocess.DEVNULL,
                check=False,
            )
        for f, c in zip(files, copies):
            with open(f, encoding="utf-8", errors="replace") as fh:
                a = fh.read().splitlines()
            with open(c, encoding="utf-8", errors="replace") as fh:
                b = fh.read().splitlines()
            if a == b:
                continue
            changed += 1
            sm = difflib.SequenceMatcher(None, a, b, autojunk=False)
            for tag, i1, i2, j1, j2 in sm.get_opcodes():
                if tag != "equal":
                    cls = classify(a[i1:i2], b[j1:j2])
                    hunks[cls].append((f, i1 + 1, a[i1:i2], b[j1:j2]))

    if args.only:
        for f, line, a, b in hunks.get(args.only, []):
            print(f"{f}:{line}")
            for x in a:
                print(f"  - {x}")
            for y in b:
                print(f"  + {y}")
        return
    total = sum(len(v) for v in hunks.values())
    print(f"{len(files)} files, {changed} changed by `loft fmt`, {total} hunks")
    print(f"{'hunks':>7} {'files':>6}  class")
    for cls, rows in sorted(hunks.items(), key=lambda kv: -len(kv[1])):
        where = ", ".join(f"{f}:{line}" for f, line, _, _ in rows[: args.examples])
        print(f"{len(rows):>7} {len({r[0] for r in rows}):>6}  {cls}   e.g. {where}")


if __name__ == "__main__":
    main()
