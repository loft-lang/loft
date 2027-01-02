#!/usr/bin/env python3
# Copyright (c) 2027 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The circles of calls between files in the largest group of loft in loft's own files.

    call_circles.py          how many functions and files stand in such a circle, and how many files of the
                             group hold none of them, so that moves alone can take them out
    call_circles.py --list   those functions, file by file
    call_circles.py --cuts   which function, once no file calls it by name, leaves the fewest in a circle;
                             then the next one, until none is left

Run it from the root of the repository.  Calls are read from the text: `file::name`, and a bare name in its own
file or through `use file::*`.  A call of a method or of a function held in a value is not seen.
"""

import collections
import pathlib
import re
import sys

from use_groups import groups, read


def calls():
    """Each function `(file, name)` of the largest group with the functions of the group it names."""
    group = set(groups(read()[0])[0])
    text = {}
    for top in ("lib", "selfhost"):
        for f in sorted(pathlib.Path(top).rglob("src/*.loft")):
            if f.stem in group:
                text[f.stem] = re.sub(r"//[^\n]*", "", f.read_text(encoding="utf-8"))
    body = {}
    for m, t in text.items():
        starts = [(x.start(), x.group(1)) for x in re.finditer(r"^(?:pub )?fn (\w+)", t, re.M)]
        for i, (s, n) in enumerate(starts):
            end = starts[i + 1][0] if i + 1 < len(starts) else len(t)
            close = t.find("\n}", s, end)
            body[m, n] = body.get((m, n), "") + t[s : close if close > 0 else end]
    star = {m: re.findall(r"^\s*(?:pub )?use (\w+)::\*", t, re.M) for m, t in text.items()}
    out = {}
    for (m, n), b in body.items():
        to = {(q, x) for q, x in re.findall(r"(?<![\w:])([a-z]\w*)::(\w+)", b) if (q, x) in body}
        for x in set(re.findall(r"(?<![\w:.])(\w+)", b)):
            if (m, x) in body:
                if x != n:
                    to.add((m, x))
            else:
                to |= {(s, x) for s in star[m] if (s, x) in body}
        out[m, n] = sorted(to)
    return group, out


def across(graph):
    """The circles that stand in more than one file, largest first."""
    found = [c for c in groups(graph) if len({m for m, _ in c}) > 1]
    return sorted(found, key=lambda c: (-len(c), min(c)))


def without(graph, name):
    """The graph once nothing calls `name` by its name."""
    return {f: [t for t in to if t != name] for f, to in graph.items()}


def main():
    group, graph = calls()
    found = across(graph)
    held = {m for c in found for m, _ in c}
    for c in found:
        print(f"{len(c)} functions in {len({m for m, _ in c})} files call around")
    print(f"{len(group)} files in the group; {len(group - held)} hold none of these functions")
    if "--list" in sys.argv:
        for c in found:
            per = collections.defaultdict(list)
            for m, n in sorted(c):
                per[m].append(n)
            for m in sorted(per, key=lambda m: (-len(per[m]), m)):
                print(f"  {m} ({len(per[m])}): {' '.join(per[m])}")
    if "--cuts" in sys.argv:
        graph = {f: [t for t in graph[f]] for f in graph}
        while found:
            live = {f for c in found for f in c}
            graph = {f: [t for t in to if t in live] for f, to in graph.items() if f in live}
            count = collections.Counter(t for to in graph.values() for t in to)
            tried = sorted(count, key=lambda t: (-count[t], t))[:45]

            def left(t):
                c = across(without(graph, t))
                return sum(len(x) for x in c), max([len(x) for x in c] or [0]), t

            total, largest, name = min(left(t) for t in tried)
            print(f"{'::'.join(name)} ({count[name]} callers): {total} left, {largest} in the largest circle")
            graph = without(graph, name)
            found = across(graph)


if __name__ == "__main__":
    main()
