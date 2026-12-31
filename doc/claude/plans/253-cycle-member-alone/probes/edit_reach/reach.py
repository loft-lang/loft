#!/usr/bin/env python3
"""Which other files ask an answer that an edit of one file moves (@PLN253, claim 7).

usage: reach.py TREE HDR BEFORE AFTER EDITED STEM

HDR holds the headers of the whole build, BEFORE and AFTER those alone.sh wrote for the file STEM
(as selfhost.el_ex_loop) without and with the edit, EDITED its source then.  An answer is a header line about one
function (@fact, @params, @returns, @swept, @buffer, @writes, ...).  A file asks one when it calls the function: too many
for a file that asks another answer of it, too few for one that asks without a call.
Prints: how many files, how many functions whose answers move, and those another file calls.
"""
import collections
import glob
import os
import re
import sys

NOT_ANSWERS = {"@mentions", "@calls", "@declared", "@use", "@alias", "@vector", "@source", "@file", "@build",
               "@api", "@components", "@import", "@bodied"}


def read(tree, headers, only="*", source=None):
    answers, callers, unnamed = collections.defaultdict(set), collections.defaultdict(set), 0
    for path in glob.glob(os.path.join(headers, only + ("" if only == "*" else ".hdr") + ".keys")):
        pkg = os.path.basename(path).split(".hdr")[0].replace(".", "::")
        with open(path, encoding="utf-8", errors="replace") as fh:
            rows = [ln.rstrip("\n").split(" ") for ln in fh]
        src = next((" ".join(r[1:]) for r in rows if r[0] == "@file"), "")
        at = [p for p in (f"{tree}/selfhost/{src}", f"{tree}/lib/{src}") if os.path.exists(p)]
        text = open(source or at[0], encoding="utf-8").read().split("\n") if at or source else []
        name = {}
        for r in rows:
            if r[0] == "@calls":
                name[r[1]] = r[2]
                for c in r[3:]:
                    callers[c].add(pkg)
        for r in rows:
            if r[0] == "@mentions" and r[1] not in name and int(r[2]) <= len(text):
                m = re.search(r"\bfn\s+(\w+)", text[int(r[2]) - 1])
                if m:
                    name[r[1]] = f"{pkg}::n_{m[1]}"
        for r in rows:
            if r[0].startswith("@") and r[0] not in NOT_ANSWERS and len(r) > 2 and r[1].isdigit():
                if r[1] not in name:
                    unnamed += 1
                kind = r[2] if r[0] == "@fact" else r[0] + (r[2] if r[0] == "@params" else "")
                answers[(pkg, name.get(r[1], f"{pkg}#{r[1]}"))].add((kind, " ".join(r[2:])))
    # A method's key is `t_<LEN><Type>_<name>`: found by its end among the functions somebody calls.
    methods = collections.defaultdict(set)
    for c in callers:
        pkg, _, fn = c.rpartition("::")
        if fn.startswith("t_"):
            for i in range(3, len(fn)):
                if fn[i] == "_":
                    methods[f"{pkg}::n_{fn[i + 1:]}"] |= callers[c]
    for k in list(methods):
        if k not in callers:
            callers[k] = methods[k]
    return answers, callers, unnamed


def main():
    if sys.argv[1:] in (["-h"], ["--help"]):
        print(__doc__)
        return
    if len(sys.argv) != 7:
        sys.exit(__doc__)
    tree, base, before, after, edited, stem = sys.argv[1:]
    _, callers, _ = read(tree, base)
    old, _, _ = read(tree, before, stem)
    new, now, _ = read(tree, after, stem, edited)
    pkg = stem.replace(".", "::")
    asks, why, moved = {}, collections.Counter(), {}
    for k in set(old) | set(new):
        d = {a for a, _ in old.get(k, set()) ^ new.get(k, set())}
        if d:
            moved[k[1]] = d
            if k in old and k in new:
                fs = {f for f in callers[k[1]] | now[k[1]] if f != pkg}
                if fs:
                    asks[k[1]] = fs
                    why.update({a: len(fs) for a in d})
    fs = set().union(*asks.values()) if asks else set()
    print(f"{len(fs)}\t{len(moved)}\t" + "; ".join(f"{k.rsplit('::', 1)[-1]} ({'+'.join(sorted(moved[k]))}) asked in {' '.join(sorted(x.split('::')[-1] for x in v))}" for k, v in sorted(asks.items())))


main()
