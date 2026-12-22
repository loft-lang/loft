#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (steps.md S4, the crossing).  Usage: cross_sets.py [--tsv] DIR [DIR …]

Two definitions of one name CROSS when each is the closer one at a different position:
`two(Fire, Ent)` beside `two(Ent, Ice)`, `m(integer, float)` beside `m(float, integer)`.  A
call at the MEET — `(Fire, Ice)`, `(integer, integer)` — is taken by both and neither is
closer.  Per file this counts the sets that hold a crossing, and whether a definition for
the meet is written.  "Closer" at a position: a variant against its enum, an integer against
`float` or `single`, `single` against `float`, `τ` against `τ?`.  Reads `fn` and `enum` lines
by a pattern, so a first reading; generic definitions are left out."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import re, sys, os, collections
SIG = re.compile(r'^(?:pub\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(<[^>(]*>)?\s*\(([^{;]*?)\)\s*(?:->\s*[^{;]+)?[{;]', re.M | re.S)
ENUM = re.compile(r'^(?:pub\s+)?enum\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{(.*?)^\}', re.M | re.S)
INT = {'u8', 'i8', 'u16', 'i16', 'u32', 'i32', 'i64', 'integer'}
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
        tys.append(re.sub(r'\s+|^&|^const', '', t))
    return tys
def variants(body):
    out = []; depth = 0; cur = ''
    for ch in body:
        if ch in '{(<[': depth += 1
        if ch in '})>]': depth -= 1
        if depth == 0 and ch in ',}':
            out.append(cur); cur = ''
        elif depth == 0: cur += ch
        elif depth == 1 and ch == '{': pass
    out.append(cur)
    return [m.group(0) for v in out for m in [re.match(r'\s*[A-Za-z_][A-Za-z0-9_]*', v)] if m]
def closer(a, b, parent):
    """-1: a is the closer type, 1: b is, 0: the same, None: unrelated."""
    if a == b: return 0
    for x, y, r in ((a, b, -1), (b, a, 1)):
        xb, yb = x.rstrip('?'), y.rstrip('?')
        if xb == yb and y.endswith('?'): return r
        if parent.get(xb) == yb: return r
        if xb in INT and yb in ('float', 'f64', 'single'): return r
        if xb == 'single' and yb in ('float', 'f64'): return r
    return None
def meet(a, b, parent):
    return tuple(x if closer(x, y, parent) in (-1, 0) else y for x, y in zip(a, b))
args = [a for a in sys.argv[1:] if a != '--tsv']; tsv = '--tsv' in sys.argv
tot = collections.Counter(); rows = []
for root in args:
    for dp, dn, fs in os.walk(root):
        if '/.loft' in dp or '/target' in dp or 'native-auto' in dp: continue
        for f in fs:
            if not f.endswith('.loft'): continue
            p = os.path.join(dp, f); src = re.sub(r'//[^\n]*', '', open(p, encoding='utf-8', errors='replace').read())
            parent = {v.strip(): m.group(1) for m in ENUM.finditer(src) for v in variants(m.group(2))}
            by = collections.defaultdict(list)
            for m in SIG.finditer(src):
                if not m.group(2): by[m.group(1)].append(tuple(params(m.group(3))))
            for name, sigs in by.items():
                if len(sigs) < 2: continue
                tot['sets'] += 1; cross = []
                for i, a in enumerate(sigs):
                    for b in sigs[i + 1:]:
                        if len(a) != len(b): continue
                        c = [closer(x, y, parent) for x, y in zip(a, b)]
                        if None in c or -1 not in c or 1 not in c: continue
                        cross.append((a, b, meet(a, b, parent) in sigs))
                if cross:
                    kind = 'enum' if any(t.rstrip('?') in parent for a, b, _ in cross for t in a + b) else 'number'
                    open_ = sum(not m for _, _, m in cross)
                    tot['crossing'] += 1; tot['no meet'] += open_ > 0; tot[kind] += 1
                    rows.append((p, name, len(sigs), len(cross), open_, kind))
if tsv:
    for r in rows: print('\t'.join(str(x) for x in r))
else:
    print(f"sets: {tot['sets']}; with a crossing: {tot['crossing']} (over an enum {tot['enum']}, over numbers {tot['number']}); a crossing with no definition for its meet: {tot['no meet']}")
