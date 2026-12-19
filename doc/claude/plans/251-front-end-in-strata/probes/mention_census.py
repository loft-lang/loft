#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (design.md finding 11).  Usage: mention_census.py DIR [DIR …]

Mention census: per .loft file, the functions it declares, the names each body mentions,
whether any body mentions a function declared BELOW it, and the groups (SCCs) of the mention graph.
A reading by NAME inside one file: every overload of a name is one node set, a local named like a
function is an edge.  So it over-counts edges, as the design's mention order would."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import re, sys, os, collections
sys.setrecursionlimit(100000)
TOK = re.compile(r'//[^\n]*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'|[A-Za-z_][A-Za-z0-9_]*|[{}()]|.', re.S)
def items(src):
    toks = [m.group(0) for m in TOK.finditer(src)]
    out = []; i = 0; depth = 0; n = len(toks)
    while i < n:
        t = toks[i]
        if t == '{': depth += 1
        elif t == '}': depth -= 1
        elif depth == 0 and t in ('fn', 'operator'):
            j = i + 1
            while j < n and toks[j].isspace(): j += 1
            name = toks[j] if j < n else '?'
            if t == 'operator': name = 'operator ' + name
            k = j; par = 0
            while k < n and not (toks[k] == '{' and par == 0) and not (toks[k] == ';' and par == 0):
                if toks[k] == '(': par += 1
                elif toks[k] == ')': par -= 1
                k += 1
            if k < n and toks[k] == '{':
                d = 0; e = k
                while e < n:
                    if toks[e] == '{': d += 1
                    elif toks[e] == '}':
                        d -= 1
                        if d == 0: break
                    e += 1
                body = [x for x in toks[k:e] if re.match(r'[A-Za-z_]', x) and not x.startswith('//')]
                out.append((name, set(body)))
                i = e
        i += 1
    return out
def sccs(nodes, edges):
    idx = {}; low = {}; st = []; on = set(); res = []; c = [0]
    def go(v):
        idx[v] = low[v] = c[0]; c[0] += 1; st.append(v); on.add(v)
        for w in edges[v]:
            if w not in idx: go(w); low[v] = min(low[v], low[w])
            elif w in on: low[v] = min(low[v], idx[w])
        if low[v] == idx[v]:
            comp = []
            while True:
                w = st.pop(); on.discard(w); comp.append(w)
                if w == v: break
            res.append(comp)
    for v in nodes:
        if v not in idx: go(v)
    return res
tot = fwd = 0; fn_tot = fn_fwd = 0; hist = collections.Counter(); biggest = []
for root in sys.argv[1:]:
    for dp, dn, fs in os.walk(root):
        if '/.loft' in dp or '/target' in dp: continue
        for f in fs:
            if not f.endswith('.loft'): continue
            p = os.path.join(dp, f)
            try: its = items(open(p, encoding='utf-8', errors='replace').read())
            except RecursionError: continue
            if not its: continue
            tot += 1
            pos = collections.defaultdict(list)
            for n, (name, _) in enumerate(its): pos[name].append(n)
            edges = {n: set() for n in range(len(its))}
            anyf = False
            for n, (name, body) in enumerate(its):
                f_here = False
                for m in body:
                    for t in pos.get(m, ()):
                        edges[n].add(t)
                        if t > n: f_here = True
                fn_tot += 1
                if f_here: fn_fwd += 1; anyf = True
            if anyf: fwd += 1
            for comp in sccs(list(range(len(its))), edges):
                if len(comp) > 1 or comp[0] in edges[comp[0]]:
                    hist[min(len(comp), 50) if len(comp) < 50 else 50] += 1
                    if len(comp) >= 8: biggest.append((len(comp), p))
print(f"files with a function: {tot}; with a body that mentions a function declared below it: {fwd} ({100*fwd//max(tot,1)}%)")
print(f"bodies: {fn_tot}; mentioning one declared below: {fn_fwd} ({100*fn_fwd//max(fn_tot,1)}%)")
print("groups by size (1 = a function that mentions itself; 50 = 50 or more):", sorted(hist.items()))
for n, p in sorted(biggest, reverse=True)[:8]: print(f"  group of {n}: {p}")
