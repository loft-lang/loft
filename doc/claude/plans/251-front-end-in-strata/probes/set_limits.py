#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (steps.md S4, alternative E).  Usage: set_limits.py [--tsv] DIR [DIR …]

Per file, the names with more than one definition, and which of three limits on such a set
each one passes:
  null     two definitions whose parameter types differ only by `?`
  width    two definitions whose parameter types differ only by the range of an integer
           (`u8` beside `integer`: `u8` is declared `integer limit(0, 255)`)
  generic  more than one definition with type parameters
Reads `fn` lines by a pattern, so a first reading.  `--tsv` prints one line per set."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import re, sys, os, collections
SIG = re.compile(r'^(?:pub\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(<[^>(]*>)?\s*\(([^{;]*?)\)\s*(?:->\s*[^{;]+)?[{;]', re.M | re.S)
INT = {'u8', 'i8', 'u16', 'i16', 'u32', 'i32', 'i64', 'integer'}; FLT = {'float', 'f64'}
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
def kind(t):
    return re.sub(r'[A-Za-z_][A-Za-z0-9_]*', lambda m: 'INT' if m.group(0) in INT else 'FLT' if m.group(0) in FLT else m.group(0), t)
def pairs(sigs, key):
    seen = {}; n = 0
    for s in sigs:
        k = tuple(key(t) for t in s)
        if k in seen and seen[k] != s: n += 1
        seen.setdefault(k, s)
    return n
args = [a for a in sys.argv[1:] if a != '--tsv']; tsv = '--tsv' in sys.argv
size = collections.Counter(); tot = collections.Counter(); rows = []
for root in args:
    for dp, dn, fs in os.walk(root):
        if '/.loft' in dp or '/target' in dp or 'native-auto' in dp: continue
        for f in fs:
            if not f.endswith('.loft'): continue
            p = os.path.join(dp, f); src = re.sub(r'//[^\n]*', '', open(p, encoding='utf-8', errors='replace').read())
            by = collections.defaultdict(list)
            for m in SIG.finditer(src): by[m.group(1)].append((bool(m.group(2)), params(m.group(3))))
            for name, ds in by.items():
                if len(ds) < 2: continue
                sigs = [s for _, s in ds]; gen = sum(g for g, _ in ds)
                nul = pairs(sigs, lambda t: t.replace('?', ''))
                wid = pairs(sigs, lambda t: kind(t.replace('?', ''))) - nul
                size[min(len(ds), 6)] += 1; tot['sets'] += 1
                tot['null'] += nul > 0; tot['width'] += wid > 0; tot['generic'] += gen > 1
                tot['any'] += nul > 0 or wid > 0 or gen > 1
                rows.append((p, name, len(ds), gen, nul, wid))
if tsv:
    for r in rows: print('\t'.join(str(x) for x in r))
else:
    print('names with more than one definition:', tot['sets'], '— by size', dict(sorted(size.items())), '(6 = six or more)')
    print('sets outside a limit: null', tot['null'], ' width', tot['width'], ' generic', tot['generic'], ' any', tot['any'])
