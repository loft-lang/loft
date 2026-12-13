#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Loop markers, held against what the compiler says of each loop (`@FR-F-Mark`, @C203).

A loop marker (`#ends`, `#bound`, `#decreases`, `#endless`) stands on the line above the `for`
or `while` it speaks for.  This tool reads the compiler's warnings for a set of files and
edits the markers they name; it decides nothing itself.

    scripts/loop_marks.py scan <file>…           # each loop warning, as `<code>\\t<file>:<line>`
    scripts/loop_marks.py stale <scan.tsv>       # remove the marker over each loop warned stale
    scripts/loop_marks.py measure <file>…        # `#ends "inherited"` over `while a < b` (or
                                                 #   `<=`, `>`, `>=`, one conjunct of `&&`)
                                                 #   becomes `#decreases b - a`
    scripts/loop_marks.py count <file>…          # the `#ends "inherited"` left

`measure` only proposes: the measure is CHECKED in every development run, so a loop whose
position stays put for a round halts there; the tests that run the loop decide, and a loop
they do not run is read before it keeps the measure.
"""
import re
import subprocess
import sys
from pathlib import Path

MARK = re.compile(r"^\s*#(ends|bound|decreases|endless)\b")
INLINE = re.compile(r'#(ends|endless)\s*"(?:[^"\\]|\\.)*"\s*$|#(bound|decreases)\s+[^#;{}"]*?\s+$')
LOFT = str(Path(__file__).resolve().parent.parent / "target" / "release" / "loft")


def scan(files):
    """`stale-loop-mark` and `loop-without-end`, one line per warning."""
    out = []
    for f in files:
        run = subprocess.run([LOFT, "--check", f], capture_output=True, text=True,
                             env={"LOFT_NO_CACHE": "1", "LOFT_TIMEOUT": "120",
                                  "PATH": "/usr/bin:/bin"})
        lines = run.stderr.splitlines()
        for i, line in enumerate(lines):
            m = re.match(r"^warning\[(stale-loop-mark|loop-without-end)\]", line)
            if m and i + 1 < len(lines):
                at = re.sub(r"^\s*--> ", "", lines[i + 1])
                out.append(f"{m.group(1)}\t{at}")
    return out


def stale(tsv):
    """Remove the marker line above each loop the compiler warned stale; report any it cannot."""
    by_file = {}
    for row in Path(tsv).read_text(encoding="utf-8").splitlines():
        code, _, at = row.partition("\t")
        if code != "stale-loop-mark":
            continue
        path, line, col = at.rsplit(":", 2)
        by_file.setdefault(path, set()).add((int(line), int(col)))
    removed = 0
    for path, loops in sorted(by_file.items()):
        text = Path(path).read_text(encoding="utf-8").split("\n")
        drop = set()
        for line, col in sorted(loops, reverse=True):
            above = line - 2
            if above >= 0 and MARK.match(text[above]):
                drop.add(above)
                continue
            # A marker written on the loop's own line, just before its keyword.
            row = text[line - 1]
            before = row[: col - 1]
            m = INLINE.search(before)
            if m:
                text[line - 1] = before[: m.start()] + row[col - 1:]
                removed += 1
            else:
                print(f"{path}:{line}: no marker before the loop", file=sys.stderr)
        Path(path).write_text("\n".join(l for i, l in enumerate(text) if i not in drop), encoding="utf-8")
        removed += len(drop)
    print(f"{removed} stale marker(s) removed in {len(by_file)} file(s)")


def split_top(cond, op):
    """`cond` split at each top-level `op` (outside parentheses, brackets and strings)."""
    parts, depth, cur, i, quote = [], 0, "", 0, False
    while i < len(cond):
        c = cond[i]
        if c == '"' and (i == 0 or cond[i - 1] != "\\"):
            quote = not quote
        if not quote:
            if c in "([{":
                depth += 1
            elif c in ")]}":
                depth -= 1
            elif depth == 0 and cond.startswith(op, i):
                parts.append(cur)
                cur, i = "", i + len(op)
                continue
        cur += c
        i += 1
    parts.append(cur)
    return [p.strip() for p in parts]


def wrap(e):
    """`e` parenthesised when it is a sum or a difference."""
    return f"({e})" if split_top(e, " + ") != [e] or split_top(e, " - ") != [e] else e


def measure_of(cond):
    """The measure a comparison bounds, or None: `b - a` for `a < b` / `a <= b`."""
    if "||" in cond:
        return None
    for part in split_top(cond, "&&"):
        for op in ("<=", ">=", "<", ">"):
            sides = split_top(part, f" {op} ")
            if len(sides) == 2 and all(sides):
                low, high = sides if op in ("<", "<=") else sides[::-1]
                return high if low == "0" else f"{high} - {wrap(low)}"
    return None


def measure(files):
    done = 0
    for f in files:
        text = Path(f).read_text(encoding="utf-8").split("\n")
        for i in range(len(text) - 1):
            m = re.match(r'^(\s*)#ends "inherited"\s*$', text[i])
            loop = re.match(r"^\s*while (.*) \{\s*$", text[i + 1])
            if not (m and loop):
                continue
            got = measure_of(loop.group(1))
            if got:
                text[i] = f"{m.group(1)}#decreases {got}"
                done += 1
        Path(f).write_text("\n".join(text), encoding="utf-8")
    print(f"{done} measure(s) written")


def count(files):
    n = sum(Path(f).read_text(encoding="utf-8").count('#ends "inherited"') for f in files)
    print(n)


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("scan", "stale", "measure", "count"):
        print(__doc__)
        sys.exit(0 if sys.argv[1:] in (["-h"], ["--help"]) else 2)
    cmd, args = sys.argv[1], sys.argv[2:]
    if cmd == "scan":
        print("\n".join(scan(args)))
    elif cmd == "stale":
        stale(args[0])
    elif cmd == "measure":
        measure(args)
    else:
        count(args)


if __name__ == "__main__":
    main()
