#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (steps.md S5).  Usage: conv_matrix.py LOFT_BINARY WORK_DIR [--native]

For each pair of types, stores a value of the first into a slot of the second WITHOUT an
`as`, at six positions — a declared local, a parameter, a return, a field of a literal, a
vector element and an assignment to a field — each with the slot dense and nullable, and
prints what each does: the value printed, `refused`, or `warns` with the value.  A pair whose
row is not one answer is accepted or refused by where it is written."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import os, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
loft, work = sys.argv[1], sys.argv[2]; mode = '--native' if '--native' in sys.argv else '--interpret'
PRE = 'enum D { North, East }\nenum S { Circle { r: integer }, Square { w: integer } }\n'
SRC = {'integer': 'a: integer = 300;', 'u8': 'a: u8 = 200;', 'float': 'a: float = 2.7;', 'single': 'a: single = 1.5f;',
       'character': "a = '€';", 'text': 'a = "x";', 'boolean': 'a = true;', 'D': 'a = East;', 'Circle': 'a = Circle { r: 2 };',
       'S': 'a: S = Circle { r: 2 };', 'integer?': 'a: integer? = 5;'}
PAIRS = [('u8', 'integer'), ('u8', 'u16'), ('single', 'float'), ('Circle', 'S'), ('integer', 'integer?'),
         ('integer', 'float'), ('integer', 'single'), ('character', 'integer'), ('D', 'integer'),
         ('integer', 'u8'), ('character', 'u8'), ('float', 'single'), ('float', 'integer'), ('integer?', 'integer'),
         ('integer', 'boolean'), ('float', 'boolean'), ('text', 'boolean'), ('character', 'boolean'), ('D', 'boolean'),
         ('integer', 'character'), ('boolean', 'integer'), ('character', 'float'), ('integer', 'D'), ('S', 'Circle'),
         ('integer', 'text'), ('character', 'text'), ('text', 'character')]
INIT = {'integer': '1', 'u8': '1', 'u16': '1', 'float': '1.0', 'single': '1.0f', 'boolean': 'false', 'character': "'z'",
        'text': '"t"', 'D': 'North', 'S': 'Square { w: 1 }', 'Circle': 'Circle { r: 1 }'}
def show(dst): return '{b.r}' if dst.rstrip('?') in ('S', 'Circle') else '{b}'
def prog(src, dst, pos):
    s, sh = SRC[src], show(dst); st = src; opt = pos.endswith('?'); pos = pos.rstrip('?')
    if opt: dst += '?'
    init = 'null' if dst.endswith('?') else INIT[dst]
    if pos == 'local':  return PRE + f'fn main() {{ {s} b: {dst} = a; println("r|{sh}"); }}\n'
    if pos == 'param':  return PRE + f'fn p(b: {dst}) -> text {{ "{sh}" }}\nfn main() {{ {s} println("r|{{p(a)}}"); }}\n'
    if pos == 'return': return PRE + f'fn q(a: {st}) -> {dst} {{ a }}\nfn main() {{ {s} b = q(a); println("r|{sh}"); }}\n'
    if pos == 'field':  return PRE + f'struct F {{ f: {dst} }}\nfn main() {{ {s} x = F {{ f: a }}; b = x.f; println("r|{sh}"); }}\n'
    if pos == 'element': return PRE + f'fn main() {{ {s} v: vector<{dst}> = [a]; b = v[0]; println("r|{sh}"); }}\n'
    if pos == 'assign': return PRE + f'struct F {{ f: {dst} }}\nfn main() {{ {s} x = F {{ f: {init} }}; x.f = a; b = x.f; println("r|{sh}"); }}\n'
POS = ['local', 'param', 'return', 'field', 'element', 'assign', 'local?', 'param?', 'return?', 'field?', 'assign?']
def one(job):
    src, dst, pos = job
    p = os.path.join(work, f'{src}_{dst}_{pos}.loft'.replace('?', 'q'))
    if dst.endswith('?') and pos.endswith('?'): return job, '-'
    open(p, 'w', encoding='utf-8').write(prog(src, dst, pos))
    env = dict(os.environ, LOFT_NO_CACHE='1', LOFT_TIMEOUT='120')
    try: r = subprocess.run([loft, mode, p], capture_output=True, text=True, errors='replace', timeout=200, env=env)
    except subprocess.TimeoutExpired: return job, 'timeout'
    out = [l[2:] for l in r.stdout.splitlines() if l.startswith('r|')]
    warn = any(l.startswith('warning') and 'never' not in l for l in r.stderr.splitlines())
    if not out: return job, 'refused' if 'error' in r.stderr else f'exit {r.returncode}'
    return job, ('warns ' if warn else '') + out[0]
os.makedirs(work, exist_ok=True)
jobs = [(s, d, p) for s, d in PAIRS for p in POS]
with ThreadPoolExecutor(4) as ex: res = dict(ex.map(one, jobs))
print('pair\t' + '\t'.join(POS) + '\tone answer')
for s, d in PAIRS:
    row = [res[s, d, p] for p in POS if res[s, d, p] != '-']
    full = [res[s, d, p] for p in POS]
    kinds = {'refused' if x == 'refused' else 'warns' if x.startswith('warns') else 'taken' for x in row}
    print(f'{s} -> {d}\t' + '\t'.join(full) + '\t' + ('yes' if len(kinds) == 1 else 'NO'))
