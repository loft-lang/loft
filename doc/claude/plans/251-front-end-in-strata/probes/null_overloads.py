#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (design.md ruling R1).  Usage: null_overloads.py DIR [DIR …]

Counts, per file, the names with more than one definition and the pairs of definitions whose
parameter types differ only by `?`.  Reads `fn` lines by a pattern: a first reading."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import re, sys, os, collections
SIG = re.compile(r'^(?:pub\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<[^>]*>)?\s*\(([^{;]*?)\)\s*(?:->\s*[^{;]+)?[{;]', re.M | re.S)
def params(p):
    out = []; depth = 0; cur = ''
    for ch in p:
        if ch in '<([': depth += 1
        if ch in '>)]': depth -= 1
        if ch == ',' and depth == 0: out.append(cur); cur = ''
        else: cur += ch
    if cur.strip(): out.append(cur)
    tys = []
    for a in out:
        a = re.sub(r'=.*', '', a, flags=re.S)
        t = a.split(':', 1)[1] if ':' in a else a
        tys.append(re.sub(r'\s+', '', t))
    return tys
tot = 0; hits = []
for root in sys.argv[1:]:
    for dp, dn, fs in os.walk(root):
        if '/.loft' in dp or '/target' in dp or 'native-auto' in dp: continue
        for f in fs:
            if not f.endswith('.loft'): continue
            p = os.path.join(dp, f); src = open(p, encoding='utf-8', errors='replace').read()
            src = re.sub(r'//[^\n]*', '', src)
            by = collections.defaultdict(list)
            for m in SIG.finditer(src): by[m.group(1)].append(params(m.group(2)))
            for name, sigs in by.items():
                if len(sigs) < 2: continue
                tot += 1
                seen = {}
                for s in sigs:
                    k = tuple(t.replace('?', '') for t in s)
                    if k in seen and seen[k] != s: hits.append((p, name, seen[k], s))
                    seen.setdefault(k, s)
print('names with more than one definition in a file:', tot, '; pairs that differ only by `?`:', len(hits))
for h in hits[:40]: print(' ', h[0], h[1], h[2], h[3])
