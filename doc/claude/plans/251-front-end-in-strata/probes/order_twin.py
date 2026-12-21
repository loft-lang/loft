#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe, the seed of step T2 (steps.md).

Usage: order_twin.py LOFT_BINARY OUT_DIR FILE.loft [FILE.loft …]

For each program with a `fn main`, writes two twins whose top-level functions are in REVERSE
order — `all`: over every slot a function had; `runs`: inside each run of adjacent functions,
so no function moves past a struct or a constant — runs each beside the original on
`--interpret`, and prints one row per twin: `same`, `differs` (the output or the exit code), or
`refused` (the twin does not compile and the original does).  `@FR-F-Order` says every row is
`same`.  A first reading: it compares what a program prints, not how it is lowered, and it
reads a file by its braces, so a row is a place to look, not a verdict."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import os, re, subprocess, sys
from concurrent.futures import ThreadPoolExecutor

TOK = re.compile(r'//[^\n]*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'|[A-Za-z_][A-Za-z0-9_]*|\s+|.', re.S)

def spans(src):
    """(start, end) of every top-level `fn` / `operator` item that has a body."""
    toks = [(m.group(0), m.start(), m.end()) for m in TOK.finditer(src)]
    out = []; i = 0; depth = 0; n = len(toks)
    while i < n:
        t = toks[i][0]
        if t == '{': depth += 1
        elif t == '}': depth -= 1
        elif depth == 0 and t in ('fn', 'operator'):
            start = toks[i][1]
            b = i - 1
            while b >= 0 and toks[b][0].isspace(): b -= 1
            if b >= 0 and toks[b][0] == 'pub': start = toks[b][1]
            k = i + 1; par = 0
            while k < n and not (toks[k][0] in '{;' and par == 0):
                if toks[k][0] == '(': par += 1
                elif toks[k][0] == ')': par -= 1
                k += 1
            if k < n and toks[k][0] == '{':
                d = 0; e = k
                while e < n:
                    if toks[e][0] == '{': d += 1
                    elif toks[e][0] == '}':
                        d -= 1
                        if d == 0: break
                    e += 1
                if e < n:
                    out.append((annotated(src, start), toks[e][2])); i = e
        i += 1
    return out

def annotated(src, start):
    """`start` moved back over the `#test`-style lines that mark the function below them."""
    while True:
        head = src[:start].rstrip()
        line = head[head.rfind('\n') + 1:]
        if not line.lstrip().startswith('#'): return start
        start = head.rfind('\n') + 1

def twin(src, runs):
    """`runs` false: the functions reversed over all their slots, so a function can move above a
    struct or constant it was below.  True: reversed inside each run of functions that have
    nothing but blank lines and comments between them, so only functions change order."""
    sp = spans(src)
    if len(sp) < 2: return None
    texts = [src[a:b] for a, b in sp]
    if runs:
        out = []; run = [texts[0]]
        for n in range(1, len(sp)):
            gap = re.sub(r'//[^\n]*', '', src[sp[n - 1][1]:sp[n][0]])
            if gap.strip():
                out += run[::-1]; run = []
            run.append(texts[n])
        texts = out + run[::-1]
        if texts == [src[a:b] for a, b in sp]: return None
    else:
        texts = texts[::-1]
    out = []; at = 0
    for (a, b), t in zip(sp, texts):
        out.append(src[at:a]); out.append(t); at = b
    out.append(src[at:])
    return ''.join(out)

def run(loft, path):
    env = dict(os.environ, LOFT_TIMEOUT='60', LOFT_NO_CACHE='1')
    try:
        r = subprocess.run([loft, '--interpret', path], capture_output=True, text=True, errors='replace', timeout=120, env=env)
        return r.returncode, r.stdout, r.stderr
    except subprocess.TimeoutExpired:
        return 124, '', 'timeout'

def one(loft, out_dir, path):
    src = open(path, encoding='utf-8', errors='replace').read()
    if not re.search(r'^(pub\s+)?fn main\b', src, re.M): return None
    a = None; rows = []
    for runs in (False, True):
        tw = twin(src, runs)
        if tw is None: continue
        name = ('runs-' if runs else 'all-') + os.path.basename(path)
        tp = os.path.join(out_dir, name)
        open(tp, 'w', encoding='utf-8').write(tw)
        a = a or run(loft, path); b = run(loft, tp)
        kind = 'runs' if runs else 'all'
        if a[0] == b[0] and a[1] == b[1]:
            rows.append((path, kind, 'same', ''))
        elif a[0] == 0 and b[0] != 0 and not b[1]:
            rows.append((path, kind, 'refused', (b[2].strip().splitlines() or [''])[0][:150]))
        else:
            rows.append((path, kind, 'differs', f'exit {a[0]} -> {b[0]}'))
    return rows

def main():
    loft, out_dir, files = sys.argv[1], sys.argv[2], sys.argv[3:]
    os.makedirs(out_dir, exist_ok=True)
    with ThreadPoolExecutor(max_workers=os.cpu_count() or 2) as ex:
        rows = [r for rs in ex.map(lambda p: one(loft, out_dir, p), files) if rs for r in rs]
    count = {}
    for p, kind, verdict, why in sorted(rows):
        count[kind, verdict] = count.get((kind, verdict), 0) + 1
        if verdict != 'same': print(f'{verdict}\t{kind}\t{p}\t{why}')
    print('# ' + ', '.join(f'{k} {v}: {n}' for (k, v), n in sorted(count.items())))

if __name__ == '__main__':
    main()
