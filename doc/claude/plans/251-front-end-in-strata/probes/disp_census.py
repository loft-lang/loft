#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (steps.md S4).  Usage: disp_census.py LOFT_BINARY FILE.loft [FILE.loft …]

Needs a build with `disp_census.patch`.  Counts the calls that go through an overload set, the
ones several definitions take, and for those what alternatives B, C and D of S4 would answer."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import os, subprocess, sys, collections
from concurrent.futures import ThreadPoolExecutor
loft, files = sys.argv[1], sys.argv[2:]
def one(p):
    env = dict(os.environ, LOFT_NO_CACHE='1', LOFT_TIMEOUT='200', LOFT_DBG_DISP='1')
    try:
        r = subprocess.run([loft, '--check', p], capture_output=True, text=True, timeout=400, env=env)
    except subprocess.TimeoutExpired: return p, []
    return p, [l.split('\t') for l in r.stderr.splitlines() if l.startswith('disp\t')]
with ThreadPoolExecutor(4) as ex: rows = list(ex.map(one, files))
tot = collections.Counter(); names = collections.defaultdict(collections.Counter); files_with = 0
for p, ls in rows:
    if ls: files_with += 1
    seen = collections.Counter(tuple(l) for l in ls)
    for l, n in seen.items():
        n = (n + 1) // 2          # a call is asked twice
        d = dict(x.split('=', 1) for x in l[2:])
        if d['takes'] == '1':
            tot['set-calls-one-takes'] += n
            tot['one-takes-' + ('exact' if set(d['ranks']) <= {'E'} else 'converted:' + ''.join(sorted(set(d['ranks']) - {'E'})))] += n
            continue
        tot['calls'] += n
        if d['today'] != 'one': tot['today-refused'] += n; continue
        kind = 'exact' if set(d['ranks']) <= {'E'} else 'ranked'
        tot[kind] += n
        if int(d['generic']): tot['with-generic'] += n
        for alt in 'BCD':
            if d[alt] != 'same':
                tot[alt + '-' + d[alt]] += n
                names[alt][(l[1], d['ranks'], d['generic'])] += n
print(f'# files {len(rows)}, with a call several definitions take: {files_with}')
print('# ' + ', '.join(f'{k} {v}' for k, v in sorted(tot.items())))
for alt in 'BCD':
    print(f'## {alt}: calls that would not reach the same definition, by name (ranks of the winner, generic members)')
    for (nm, rk, g), n in names[alt].most_common(25): print(f'  {n}\t{nm}\t{rk}\tgeneric={g}')
