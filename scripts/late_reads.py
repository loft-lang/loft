#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The reads a walk in mention order would make late (@PLN251 R3, design.md § One reader).

Every read one body's walk makes of another body's facts (`LOFT_TRACE_ROWS=all`), held
against the order the mention graph (`LOFT_TRACE_MENTIONS=1`) walks the program's bodies in:
the graph's groups callee first, the roots in source order.  A read is

  final   the body's group is walked before the reader's
  group   the body is in the reader's own group: the group rule
  late    the body is walked after its reader: a call the graph has no edge for
  no-node the body has no node in the graph

`late` and `no-node` must be zero over the corpus before the order is the default.  The
graph's edges, from the item index alone: a name reaches every definition of that name; an
operator symbol, `as`, `for` or a string literal reaches the `operator` forms it calls
without naming them (`Lexer::mention_of`); a type's name reaches its `operator` members,
whose hooks run where its values live.  A generic instance is walked after its template and
a lambda inside the body holding it, so each counts as that node; an interface's default
body is walked with its declaration, before every body; a dispatcher the compiler builds at
a call is ready once every definition it routes to is walked.

    scripts/late_reads.py                 # tests/scripts and tests/docs
    scripts/late_reads.py FILE …          # these programs (a suite cell by its path)
    scripts/late_reads.py --check         # exit 1 on any late or no-node read
"""
import argparse, collections, concurrent.futures as cf, glob, os, re, subprocess, sys

sys.setrecursionlimit(100000)
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CORPUS = ("tests/scripts/*.loft", "tests/docs/*.loft")
FORMS = {"+": ["#plus"], "+=": ["#plus"], "-": ["#minus", "#negate"], "-=": ["#minus"],
         "*": ["#times"], "*=": ["#times"], "/": ["#divided_by"], "/=": ["#divided_by"],
         "%": ["#remainder"], "%=": ["#remainder"], "as": ["#to_"], "for": ["#next"],
         '"': ["#lit", "#hole_"]}
for _t in ("<", "<=", ">", ">=", "==", "!=", "<=>"):
    FORMS[_t] = ["#compare"]
READ = re.compile(r"rows (first|final) (.+?) reads (.+?) (\S+) at (\S+)$")


def short(name):
    """The name a definition is mentioned by: `n_f`, `t_4Type_f` and `f_<spelling>_f` are `f`."""
    if name.startswith("n_"):
        return name[2:]
    m = re.match(r"[tf]_(\d+)", name)
    return name[len(m.group(0)) + int(m.group(1)):].lstrip("_") if m else name


def owner(name):
    """The type a method `t_<LEN><Type>_…` belongs to."""
    m = re.match(r"t_(\d+)", name)
    return name[len(m.group(0)):len(m.group(0)) + int(m.group(1))] if m else None


def node(name):
    """The node a read's body or reader counts as: an instance's template, a lambda's holder."""
    m = re.match(r"n___lambda_.*?_\d+_in_(.+)$", name)
    if m:
        return node(m.group(1))
    m = re.match(r"i_(\d+)", name)
    if m:
        name = name[len(m.group(0)) + int(m.group(1)):].lstrip("_")
    m = re.match(r"n___lambda_(.+)_\d+$", name)
    return "n_" + m.group(1) if m else name


def dispatched(name):
    """The name a dispatcher the compiler builds at a call routes: `n_f__dyn_<types>` (`Disp-Dynamic`)
    and an enum's `t_<LEN><Enum>_f` over its variants' `f` both route `f`."""
    return short(name).split("__dyn_")[0]


def walk_order(src, ment):
    """Each node's group, and each group's place in the walk."""
    def pos(d):
        m = re.search(r"\bfn\s+" + re.escape(short(d)) + r"\b", src)
        return m.start() if m else 1 << 40
    nodes = sorted(ment, key=lambda d: (pos(d), d))
    place = {d: i for i, d in enumerate(nodes)}
    named = collections.defaultdict(set)
    for d in nodes:
        named[short(d)].add(d)

    def targets(n):
        out = set(named.get(n, ()))
        for form in FORMS.get(n, ()):
            out |= {d for d in nodes if short(d).startswith(form)}
        return out | {d for d in nodes if owner(d) == n and short(d).startswith("#")}
    edges = {a: sorted({b for n in ment[a] for b in targets(n)}, key=place.get) for a in nodes}
    index, low, stack, on, comp = {}, {}, [], set(), {}

    def tarjan(v):
        index[v] = low[v] = len(index)
        stack.append(v)
        on.add(v)
        for w in edges[v]:
            if w not in index:
                tarjan(w)
                low[v] = min(low[v], low[w])
            elif w in on:
                low[v] = min(low[v], index[w])
        if low[v] == index[v]:
            while True:
                w = stack.pop()
                on.discard(w)
                comp[w] = v
                if w == v:
                    break
    for v in nodes:
        if v not in index:
            tarjan(v)
    members = collections.defaultdict(list)
    for v in nodes:
        members[comp[v]].append(v)
    order = {}

    def visit(g):
        if g in order:
            return
        order[g] = None
        for v in members[g]:
            for w in edges[v]:
                if comp[w] != g:
                    visit(comp[w])
        order[g] = len([o for o in order.values() if o is not None])
    for v in nodes:
        visit(comp[v])
    return comp, order, named


def census(loft, path):
    """`(kind, line)` for every read the program's check makes of another body."""
    try:
        r = subprocess.run([loft, "--check", path], capture_output=True, text=True, errors="replace",
                           cwd=ROOT, timeout=600,
                           env=dict(os.environ, LOFT_TRACE_ROWS="all", LOFT_TRACE_MENTIONS="1",
                                    LOFT_NO_CACHE="1"))
    except subprocess.TimeoutExpired:
        return [("timeout", "")]
    ment, reads = {}, set()
    for line in r.stderr.splitlines():
        if line.startswith("mentions "):
            head, _, rest = line.partition("\t")
            # bodies of one name in several files (each library's `main`) are one node, as a
            # read names its reader and body by name only
            ment.setdefault(head[len("mentions "):], set()).update(rest.split())
        elif READ.match(line):
            reads.add(line)
    if not ment:
        return []
    with open(os.path.join(ROOT, path), encoding="utf-8", errors="replace") as fh:
        comp, order, named = walk_order(fh.read(), ment)

    def before(b, r):
        return comp[b] == comp[r] or order[comp[b]] < order[comp[r]]
    out = []
    for line in sorted(reads):
        _, reader, body, _, _ = READ.match(line).groups()
        r0, b0 = node(reader), node(body)
        if b0.startswith("n___iface_dflt_"):
            kind = "final"
        elif r0 not in comp:
            kind = "outside"  # a walk of the standard library: no mention graph is printed for it
        elif b0 not in comp:
            # a dispatcher is built whole at the call: ready when what it routes to is walked
            routes = named.get(dispatched(b0), ())
            kind = ("no-node" if not routes else
                    "final" if all(before(m, r0) for m in routes) else "late")
        elif comp[r0] == comp[b0]:
            kind = "group"
        elif order[comp[b0]] < order[comp[r0]]:
            kind = "final"
        else:
            kind = "late"
        out.append((kind, line))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("files", nargs="*")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    files = a.files or sorted(os.path.relpath(f, ROOT) for g in CORPUS
                              for f in glob.glob(os.path.join(ROOT, g)))
    loft = os.path.abspath(a.loft)
    counts, bad = collections.Counter(), []
    with cf.ThreadPoolExecutor(a.jobs) as pool:
        for path, found in zip(files, pool.map(lambda f: census(loft, f), files)):
            for kind, line in found:
                counts[kind] += 1
                if kind in ("late", "no-node", "timeout"):
                    bad.append(f"{kind}\t{path}\t{line}")
    for line in bad:
        print(line)
    if bad or not a.check:
        kinds = ", ".join(f"{k} {counts[k]}" for k in ("final", "group", "late", "no-node", "timeout"))
        print(f"{len(files)} programs: {kinds}", file=sys.stderr if a.check else sys.stdout)
    return 1 if a.check and bad else 0


if __name__ == "__main__":
    sys.exit(main())
