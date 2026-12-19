#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (steps.md S4).  Usage: disp_rules.py LOFT_BINARY SUITE_DIR FILE.loft [FILE.loft …]

Needs a build with `disp_census.patch`.  Per rule directory of the language suite: the calls
several definitions take that alternatives B, C and D of S4 would not leave where they are.
`pair`: every position is exact, so only a close pair (S1) is in the way; `rank`: a rank decides."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import os, pathlib, subprocess, sys, collections
from concurrent.futures import ThreadPoolExecutor
loft, root, files = sys.argv[1], sys.argv[2], sys.argv[3:]
def one(p):
    env = dict(os.environ, LOFT_NO_CACHE='1', LOFT_TIMEOUT='200', LOFT_DBG_DISP='1')
    try: r = subprocess.run([loft, '--check', p], capture_output=True, text=True, timeout=400, env=env)
    except subprocess.TimeoutExpired: return p, []
    return p, [l.split('\t') for l in r.stderr.splitlines() if l.startswith('disp\t')]
with ThreadPoolExecutor(4) as ex: rows = list(ex.map(one, files))
by = collections.defaultdict(collections.Counter); cells = collections.defaultdict(lambda: collections.defaultdict(set))
for p, ls in rows:
    rel = os.path.relpath(p, root); parts = pathlib.PurePath(rel).parts
    rule = '/'.join(parts[:3]) if parts[0] == 'rules' else parts[0]
    for l, n in collections.Counter(tuple(l) for l in ls).items():
        n = (n + 1) // 2; d = dict(x.split('=', 1) for x in l[2:])
        if d['takes'] == '1' or d['today'] != 'one': continue
        pair = set(d['ranks']) <= {'E'}          # every position exact: B refuses only a close pair
        for alt in 'BCD':
            if d[alt] != 'same':
                k = alt + ('-pair' if pair and alt != 'D' else '-rank')
                by[rule][k] += n; cells[rule][k].add(rel)
tot = collections.Counter(); totc = collections.defaultdict(set)
print('rule\tB-pair\tB-rank\tC-rank\tD-rank\tcells(B-rank)\tcells(D-rank)')
for rule in sorted(by):
    c = by[rule]
    print(f"{rule}\t{c['B-pair']}\t{c['B-rank']}\t{c['C-rank']}\t{c['D-rank']}\t{len(cells[rule]['B-rank'])}\t{len(cells[rule]['D-rank'])}")
    for k, v in c.items(): tot[k] += v; totc[k] |= cells[rule][k]
print(f"# total calls: B-pair {tot['B-pair']} B-rank {tot['B-rank']} C-pair {tot['C-pair']} C-rank {tot['C-rank']} D-rank {tot['D-rank']}")
print(f"# cells: B-pair {len(totc['B-pair'])} B-rank {len(totc['B-rank'])} C-rank {len(totc['C-rank'])} D-rank {len(totc['D-rank'])} any-B {len(totc['B-pair'] | totc['B-rank'])}")
