#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Q29's site count (`@FR-C-Var`, `@FR-Op-EnumNum`): where a plain enum becomes an integer.

Apply `q29_prototype.patch` to a scratch build, run `LOFT_Q29_CENSUS=1 LOFT_NO_CACHE=1 loft --check
<file>` over each program with its stderr's `Q29` lines kept as `out/<n>.txt`, then run this in
the directory that holds `out/`.  A `Q29CONV` line is one implicit conversion and names the
compiler site that asked for it (`caller=`), which says what the program wrote there; a `Q29OP`
line is an operator with a plain-enum operand and both operand types.  Each site is counted once
by file, line and kind.  An operator site is SAME-ENUM when every operator on its line takes two
values of one enum (`a == b`, `a < b`) — no integer is in the program's text, and B keeps it.
"""
import glob, re, collections
import argparse

argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()

KIND = {
    'src/parser/call_args.rs:429': 'argument',
    'src/parser/call_args.rs:437': 'operator',
    'src/parser/control.rs:3116': 'return',
    'src/parser/objects.rs:10802': 'field of a literal',
    'src/parser/expressions.rs:10309': 'assignment',
    'src/parser/expressions.rs:3375': 'assignment',
    'src/parser/vectors.rs:8200': 'vector element',
    'src/parser/fields.rs:2859': 'index',
    'declared-bind': 'declared bind',
}

def corpus(f):
    if '/default/' in f: return 'stdlib default/'
    if '/loft-suite2/' in f: return 'language suite'
    m = re.search(r'/copies/([^/]+)/', f)
    if m: return 'game ' + m.group(1) if m.group(1) != 'libs' else 'published libs'
    if '/loft2/selfhost/' in f or re.search(r'/loft2/lib/loft_', f): return 'loft-in-loft'
    if '/loft2/lib/' in f: return 'in-tree libs'
    if '/loft2/tests/' in f: return 'loft2 tests'
    return 'other'

def is_test(f):
    return '/tests/' in f or '/loft-suite2/' in f or '/test/' in f

conv = set()
ops = collections.defaultdict(list)
for p in glob.glob('out/*.txt'):
    for l in open(p, encoding='utf-8', errors='replace'):
        l = l.strip()
        m = re.match(r'Q29CONV (\S+):(\d+) caller=(\S+)', l)
        if m:
            f, line, caller = m.groups()
            conv.add((f, int(line), KIND.get(caller, 'other:' + caller)))
            continue
        m = re.match(r'Q29OP (\S+):(\d+) (\S+) types=\[(.*)\]$', l)
        if m:
            f, line, op, types = m.groups()
            ens = re.findall(r'Enum\((\d+), false', types)
            n = len(re.findall(r'(?:Enum|Integer|Float|Single|Character|Text|Boolean|Long)\(', types))
            same = len(ens) == n and len(set(ens)) == 1
            ops[(f, int(line))].append((op, same))

rows = collections.Counter()
for f, line, kind in conv:
    k = kind
    if kind == 'operator':
        o = ops.get((f, line), [])
        if o and all(s for _, s in o): k = 'operator, two values of one enum'
        elif o and not any(s for _, s in o): k = 'operator, an enum against a number'
        elif o: k = 'operator, both on one line'
        else: k = 'operator, unary or compound (`-k`, `c += k`)'
    rows[(corpus(f), 'test' if is_test(f) else 'program', k)] += 1

kinds = sorted({k for _, _, k in rows})
cols = sorted({(c, t) for c, t, _ in rows})
print('| kind | ' + ' | '.join(f'{c} ({t})' for c, t in cols) + ' | all |')
print('|---' * (len(cols) + 2) + '|')
for k in kinds:
    vals = [rows[(c, t, k)] for c, t in cols]
    print(f'| {k} | ' + ' | '.join(str(v) for v in vals) + f' | {sum(vals)} |')
print(f'\n{len(conv)} conversion sites; {sum(1 for _ in glob.glob("out/*.txt"))} programs')
