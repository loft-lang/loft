#!/usr/bin/env python3
# Copyright (c) 2027 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The groups of loft in loft's own files that `use` each other, and what cuts them apart.

    use_groups.py          each group: how many files and lines
    use_groups.py --cuts   which file, once it uses no other file of its group, makes the group smallest;
                           then the next one, up to fourteen

Run it from the root of the repository.  It reads the `use` lines of the files below `selfhost` and `lib`.
"""

import pathlib
import re
import sys


def read():
    """Each module with the modules it uses, and its number of lines."""
    where = {}
    for top in ("lib", "selfhost"):
        for f in sorted(pathlib.Path(top).rglob("src/*.loft")):
            where[f.stem] = f.read_text(encoding="utf-8")
    uses = {m: [u for u in re.findall(r"^use (\w+)", t, re.M) if u in where] for m, t in where.items()}
    return uses, {m: t.count("\n") for m, t in where.items()}


def groups(uses):
    """The sets of files that reach each other, largest first (Tarjan)."""
    number, low, stack, on, out = {}, {}, [], set(), []

    def visit(m):
        number[m] = low[m] = len(number)
        stack.append(m)
        on.add(m)
        for u in uses[m]:
            if u not in number:
                visit(u)
                low[m] = min(low[m], low[u])
            elif u in on:
                low[m] = min(low[m], number[u])
        if low[m] == number[m]:
            group = []
            while not group or group[-1] != m:
                group.append(stack.pop())
                on.discard(group[-1])
            if len(group) > 1:
                out.append(group)

    for m in uses:
        if m not in number:
            visit(m)
    return sorted(out, key=len, reverse=True)


def cuts(uses, group):
    """Names the file to take loose first, and the largest group that is left."""
    inside = set(group)
    now = {m: [u for u in uses[m] if u in inside] for m in group}
    for _ in range(14):
        left = groups(now)
        if not left or len(left[0]) < 10:
            return
        best = None
        for m in sorted(left[0]):
            tried = {k: ([] if k == m else v) for k, v in now.items()}
            rest = groups(tried)
            size = len(rest[0]) if rest else 0
            if best is None or size < best[0]:
                best = (size, m, tried)
        print(f"    {best[1]}, which uses {len(now[best[1]])} of them: {best[0]} left together")
        now = best[2]


def main():
    if "--help" in sys.argv[1:]:
        print(__doc__)
        return
    sys.setrecursionlimit(20000)
    uses, lines = read()
    found = groups(uses)
    print(f"{sum(map(len, found))} of {len(uses)} files in {len(found)} groups")
    for g in found:
        print(f"{len(g):5} files {sum(lines[m] for m in g):7} lines: {', '.join(sorted(g)[:4])}")
        if "--cuts" in sys.argv[1:] and len(g) >= 10:
            cuts(uses, g)


if __name__ == "__main__":
    main()
