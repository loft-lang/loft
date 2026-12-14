#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Which C units does an edit reach, and through what?  (@PLN249)

Give it the split build's text before and after an edit to the loft source:

    LOFT_C_UNITS=1 LOFT_NO_CACHE=1 loft --native-emit before.c main.loft
    ... edit one .loft file ...
    LOFT_C_UNITS=1 LOFT_NO_CACHE=1 loft --native-emit after.c main.loft
    splitdiff.py before.c after.c [--show N] [--no-table]

Per unit: its length and the number of lines the edit changed.  `--show N` prints the first
N changed lines of each unit.  `--no-table` leaves the program's type table (the field tables,
`loft_types`, `loft_ntypes`) out of both sides, so what is left is what a unit would still
change by with the table held in one unit only.
"""
import difflib
import sys

MARK = "/*@LOFT_UNIT "


def units(path: str) -> dict[str, list[str]]:
    out = {}
    with open(path, encoding="utf-8") as f:
        for part in f.read().split(MARK):
            if part:
                head, _, body = part.partition("*/\n")
                out[head.strip()] = body.splitlines()
    return out


def without_table(lines: list[str]) -> list[str]:
    start = next(
        (
            i
            for i, line in enumerate(lines)
            if line.startswith(("static const loft_fld loft_fields_", "static const loft_tdesc loft_types["))
        ),
        None,
    )
    if start is None:
        return lines
    end = next(i for i, line in enumerate(lines) if line.startswith("static const uint32_t loft_ntypes"))
    return lines[:start] + lines[end + 1 :]


def main() -> int:
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__.strip())
        return 0
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(args) < 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    show = int(sys.argv[sys.argv.index("--show") + 1]) if "--show" in sys.argv else 0
    if show:
        args = [a for a in args if a != str(show)]
    cut = "--no-table" in sys.argv
    before, after = units(args[0]), units(args[1])
    reached = 0
    for name, old in before.items():
        new = after.get(name)
        if new is None:
            print(f"{name:10} gone")
            continue
        if cut:
            old, new = without_table(old), without_table(new)
        changed = [
            line
            for line in difflib.unified_diff(old, new, lineterm="", n=0)
            if line[:1] in "+-" and line[:3] not in ("+++", "---")
        ]
        reached += bool(changed)
        print(f"{name:10} {len(old):6} lines  {len(changed):4} changed")
        for line in changed[:show]:
            print("      ", line[:150])
    print(f"{reached} of {len(before)} units reached")
    return 0


if __name__ == "__main__":
    sys.exit(main())
