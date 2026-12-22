#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN251 probe (steps.md O0, question Q6): which order are bodies walked in?

  walk_order.py census LOFT FILE…            the groups of each program, per graph
  walk_order.py twin   LOFT OUT_DIR FILE…    each program in each order, run on today's compiler

Three graphs over one program's functions, all read per FILE:

  B  mention   a body has an edge to every function whose NAME it holds (a call, a method, a
               function value, a local that happens to carry the name), and to every function it
               calls without naming it (an operator, a hook) — the design's mention graph
  D  narrowed  B less the names that are a parameter or an assigned local of the body
  D2 narrowed  B less those of D's names that the body never writes a `(` after, and less a
               name that stands only as a field: after a `.` or before a `:`, with no `(`
  C  resolved  the calls the compiler resolved: `loft --dump` with the inliners off, each
               function's IR read for the functions of the program it names.  A function value
               and a `par` worker are written there as the function's NUMBER, which the dump
               prints only with `probes/dump_numbers.patch` applied (`LOFT_DBG_DNR=1`); without
               it those two kinds of edge are missing from C

A GROUP is a strongly connected set of a graph: bodies that reach each other, or one that reaches
itself.  A group of B that is no group of C is a set of bodies the group rule treats worse than
it must.  What that costs is counted per resolved call of one body to ANOTHER, as the calls a
walk answers from the callee's lookahead row and not from its final one:

  late_A   today: the callee is declared below the caller
  late_B   the two are in one group of B        late_D, late_D2 likewise
  late_C   the two are in one group of C: real recursion, a lookahead read under every order
  back_B   of late_B, the calls whose callee is declared ABOVE the caller: answered from a final
           row today, and from a lookahead row once a group's members read each other alike
  back_C   the same of late_C

A TWIN is the program with every other item first, in its order, and then its functions in one
order.  So today's compiler, which walks bodies in source order, walks them in that order:

  h    source order                r    reversed
  hB   callee first over B         rB   callee first over B, from the reversed order
  hD   … over D                    rD   …
  hC   … over C                    rC   …

Roots are taken in the base order, a group's members stay in the base order.  The verdict is the
exit code and the standard output against `h`."""
import sys as _sys
if len(_sys.argv) < 2 or _sys.argv[1] in ("-h", "--help"):
    print(__doc__)
    _sys.exit(0)
import os, re, subprocess, sys, zlib
from concurrent.futures import ThreadPoolExecutor
sys.setrecursionlimit(100000)

TOK = re.compile(r'//[^\n]*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'|[A-Za-z_][A-Za-z0-9_]*|\s+|.', re.S)
IDENT = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')
NO_INLINE = {'LOFT_NO_WRAPPER_INLINE': '1', 'LOFT_NO_INLINE_LEAF': '1',
             'LOFT_NO_INLINE_APPENDER': '1', 'LOFT_NO_INLINE_READER': '1'}

class Item:
    __slots__ = ('start', 'end', 'name', 'kind', 'first', 'params', 'idents', 'locals', 'called', 'bare')

def in_string(tok):
    """The identifiers inside the `{…}` parts of a format string."""
    out = []
    for part in re.findall(r'(?<!\{)\{([^{}]*)\}', tok): out += IDENT.findall(part)
    return out

def annotated(src, start):
    """`start` moved back over the `#test`-style lines directly above the function."""
    while True:
        head = src[:start]
        if not head.endswith('\n') or head.endswith('\n\n'): return start
        line = head[head.rfind('\n', 0, len(head) - 1) + 1:]
        if not line.lstrip().startswith('#'): return start
        start = len(head) - len(line)

def items(src):
    """Every top-level `fn` / `operator` that has a body."""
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
            j = i + 1
            while j < n and toks[j][0].isspace(): j += 1
            k = j; par = 0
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
                    it = Item(); it.start = annotated(src, start); it.end = toks[e][2]
                    it.name = toks[j][0]; it.kind = t
                    head = [x[0] for x in toks[j + 1:k] if not x[0].isspace()]
                    it.params = {head[q] for q in range(len(head) - 1) if head[q + 1] == ':' and IDENT.fullmatch(head[q])}
                    it.first = ''
                    if ':' in head:
                        q = head.index(':') + 1
                        while q < len(head) and head[q] in ('&', 'const', 'mut'): q += 1
                        if q < len(head): it.first = head[q]
                    body = [x[0] for x in toks[k:e] if not x[0].isspace() and not x[0].startswith('//')]
                    it.idents = {x for x in head if IDENT.fullmatch(x)}; it.locals = set(); it.called = set()
                    it.bare = set(it.idents)        # the names that stand where an expression can
                    for q, x in enumerate(body):
                        if x.startswith('"'):
                            for part in (it.idents, it.called, it.bare): part.update(in_string(x))
                        elif IDENT.fullmatch(x):
                            it.idents.add(x)
                            nxt = body[q + 1] if q + 1 < len(body) else ''
                            if nxt == '(': it.called.add(x)
                            elif not (body[q - 1] == '.' or (nxt == ':' and body[q + 2:q + 3] != [':'])): it.bare.add(x)
                            aft = body[q + 2] if q + 2 < len(body) else ''
                            if nxt == '=' and aft != '=': it.locals.add(x)
                            if q and body[q - 1] == 'for': it.locals.add(x)
                    out.append(it); i = e
        i += 1
    return out

def resolved(loft, path, its):
    """C: item -> items, from the IR `--dump` prints.  None when the program does not compile."""
    env = dict(os.environ, LOFT_TIMEOUT='60', LOFT_NO_CACHE='1', LOFT_DBG_DNR='1', **NO_INLINE)
    try:
        r = subprocess.run([loft, '--dump', path], capture_output=True, text=True, errors='replace', timeout=120, env=env)
    except subprocess.TimeoutExpired:
        return None
    text = r.stderr + r.stdout
    fns = {}; cur = None; number = {}; here = {os.path.abspath(path), os.path.realpath(path)}
    for line in text.splitlines():
        m = re.match(r'fn ([^\s(]+)\(', line)
        if m: cur = m.group(1).split('@')[0]; fns.setdefault(cur, []); continue
        if line.startswith('byte-code for'):
            # a function of another file of the program is no node here
            if cur is not None and not any(line.startswith(f'byte-code for {h}:') for h in here): fns.pop(cur, None)
            cur = None
        m = re.match(r'def (\d+) (\S+)$', line)
        if m: number[int(m.group(1))] = m.group(2); continue
        if cur is not None: fns[cur].append(line)
    if not fns: return None
    by_name = {}
    for n, it in enumerate(its): by_name.setdefault(it.name, []).append(n)
    def home(m):
        """The items a dumped function was written as; () for one the compiler made."""
        while m.startswith('i_'):
            g = re.match(r'i_(\d+)', m)
            if not g: break
            m = m[g.end() + int(g.group(1)) + 1:]
        if m.startswith('n___lambda_'):
            return tuple(by_name.get(m[len('n___lambda_'):].rsplit('_', 1)[0], ()))
        if m.startswith('n_'): return tuple(by_name.get(m[2:], ()))
        g = re.match(r'[tf]_(\d+)', m)
        if g:
            ty = m[g.end():g.end() + int(g.group(1))].split('#')[0]
            name = m[g.end() + int(g.group(1)) + 1:].lstrip('#')
            return tuple(n for n in by_name.get(name, ()) if its[n].first == ty)
        return ()
    word = re.compile(r'[A-Za-z_][^\s()\[\]:;@]*')        # `n_f@cp1(…)` is a call of `n_f`
    lit = re.compile(r'(?<![A-Za-z0-9_.])(\d+)i32\b')
    raw = {}
    for f, lines in fns.items():
        ir = [line for line in lines if not re.match(r'\s*\d+\[\d+\]: ', line)]
        raw[f] = {w for line in ir for w in word.findall(line) if w in fns}
        raw[f] |= {number[int(x)] for line in ir for x in lit.findall(line) if number.get(int(x)) in fns}
    def reach(f, seen):
        """The items `f` reaches, through the functions the compiler made (a dispatch stub)."""
        out = set()
        for g in raw[f]:
            if g.startswith('n___lambda_'): continue      # its calls are its function's already
            h = home(g)
            if h: out.update(h)
            elif g not in seen: seen.add(g); out |= reach(g, seen)
        return out
    edges = {n: set() for n in range(len(its))}
    for f in fns:
        for n in home(f): edges[n] |= reach(f, {f})
    return edges

def graphs(loft, path, src, its):
    by_name = {}
    for n, it in enumerate(its): by_name.setdefault(it.name, []).append(n)
    c = resolved(loft, path, its) if loft else None
    b = {}; d = {}; d2 = {}; implicit = lost = lost2 = 0
    for n, it in enumerate(its):
        b[n] = {t for m in it.idents for t in by_name.get(m, ())}
        d[n] = {t for m in it.idents - it.params - it.locals for t in by_name.get(m, ())}
        d2[n] = {t for m in (it.bare | it.called) - ((it.params | it.locals) - it.called) for t in by_name.get(m, ())}
        if c is not None:
            extra = c[n] - b[n]
            implicit += len(extra); b[n] |= extra; d[n] |= extra; d2[n] |= extra
            lost += len(c[n] - d[n])            # a call D's narrowing took the edge of
            lost2 += len(c[n] - d2[n])
    return b, d, c, (implicit, lost, d2, lost2)

def sccs(order, edges):
    """Strongly connected sets, callee first; roots and successors in `order`."""
    rank = {v: n for n, v in enumerate(order)}
    idx = {}; low = {}; st = []; on = set(); res = []; c = [0]
    def go(v):
        idx[v] = low[v] = c[0]; c[0] += 1; st.append(v); on.add(v)
        for w in sorted(edges[v], key=rank.get):
            if w not in idx: go(w); low[v] = min(low[v], low[w])
            elif w in on: low[v] = min(low[v], idx[w])
        if low[v] == idx[v]:
            comp = []
            while True:
                w = st.pop(); on.discard(w); comp.append(w)
                if w == v: break
            res.append(sorted(comp, key=rank.get))
    for v in order:
        if v not in idx: go(v)
    return res

def groups(edges):
    return {frozenset(g) for g in sccs(sorted(edges), edges) if len(g) > 1 or g[0] in edges[g[0]]}

def text_of(src, its, order):
    rest = []; at = 0
    for it in its:
        rest.append(src[at:it.start]); at = it.end
    rest.append(src[at:])
    return ''.join(rest).rstrip() + '\n\n' + '\n\n'.join(src[its[n].start:its[n].end] for n in order) + '\n'

def run(loft, path):
    env = dict(os.environ, LOFT_TIMEOUT='60', LOFT_NO_CACHE='1')
    try:
        r = subprocess.run([loft, '--interpret', path], capture_output=True, text=True, errors='replace', timeout=120, env=env)
        return r.returncode, r.stdout, (r.stderr.strip().splitlines() or [''])[0][:140]
    except subprocess.TimeoutExpired:
        return 124, '', 'timeout'

def census_one(loft, path):
    src = open(path, encoding='utf-8', errors='replace').read()
    its = items(src)
    if not its: return None
    b, d, c, (implicit, lost, d2, lost2) = graphs(loft, path, src, its)
    gb, gd, gd2 = groups(b), groups(d), groups(d2)
    gc = groups(c) if c is not None else None
    late = ['-'] * 5
    if c is not None:
        def inside(gs):
            of = {n: g for g in gs for n in g}
            return sum(1 for u in c for v in c[u] if u != v and u in of and of[u] is of.get(v))
        late = [sum(1 for u in c for v in c[u] if v > u), inside(gb), inside(gd), inside(gd2), inside(gc)]
    size = lambda gs: sum(len(g) for g in gs)
    late += [size(gb), size(gd2), size(gc) if gc is not None else '-']
    if c is not None:
        def back(gs):
            of = {n: g for g in gs for n in g}
            return sum(1 for u in c for v in c[u] if v < u and u in of and of[u] is of.get(v))
        late += [back(gb), back(gc)]
    else: late += ['-', '-']
    fwd = lambda e: sum(1 for n in e if any(t > n for t in e[n]))
    names = lambda gs: ' '.join(sorted('+'.join(sorted({its[n].name for n in g})) for g in gs))
    row = [path, len(its), fwd(b), fwd(d), fwd(c) if c is not None else '-', len(gb), len(gd),
           len(gc) if gc is not None else '-', len(gb - gc) if gc is not None else '-',
           len(gd - gc) if gc is not None else '-', implicit if c is not None else '-',
           lost if c is not None else '-', len(gd2), len(gd2 - gc) if gc is not None else '-',
           lost2 if c is not None else '-', *late,
           names(gb - gc) if gc is not None else '']
    return row

def twin_one(loft, out_dir, path):
    src = open(path, encoding='utf-8', errors='replace').read()
    if not re.search(r'^(pub\s+)?fn main\b', src, re.M): return None
    its = items(src)
    if len(its) < 2: return None
    b, d, c, _ = graphs(loft, path, src, its)
    src_order = list(range(len(its))); rev = src_order[::-1]
    flat = lambda base, e: [n for g in sccs(base, e) for n in g]
    orders = {'h': src_order, 'r': rev, 'hB': flat(src_order, b), 'hD': flat(src_order, d),
              'rB': flat(rev, b), 'rD': flat(rev, d)}
    if c is not None: orders['hC'] = flat(src_order, c); orders['rC'] = flat(rev, c)
    stem = os.path.basename(path)[:-5] + '.' + format(zlib.crc32(os.path.abspath(path).encode()) & 0xffff, '04x')
    seen = {}; got = {}
    for kind, order in orders.items():
        key = tuple(order)
        if key not in seen:
            tp = os.path.join(out_dir, f'{stem}.{kind}.loft')
            open(tp, 'w', encoding='utf-8').write(text_of(src, its, order))
            seen[key] = run(loft, tp)
        got[kind] = seen[key]
    orig = run(loft, path); h = got['h']
    def verdict(a, x):
        if a[0] == x[0] and a[1] == x[1]: return 'same'
        if a[0] == 0 and x[0] != 0 and not x[1]: return 'refused'
        if a[0] != 0 and x[0] == 0: return 'runs'
        return 'differs'
    row = [path, verdict(orig, h)] + [verdict(h, got[k]) if k in got else '-' for k in ('hB', 'hD', 'hC', 'r', 'rB', 'rD', 'rC')]
    why = next((got[k][2] for k in ('rB', 'rD', 'rC', 'r', 'hB') if k in got and verdict(h, got[k]) != 'same'), '')
    return row + [why]

def main():
    mode, loft = sys.argv[1], sys.argv[2]
    if mode == 'census':
        files = sys.argv[3:]
        with ThreadPoolExecutor(max_workers=os.cpu_count() or 2) as ex:
            rows = [r for r in ex.map(lambda p: census_one(loft, p), files) if r]
        print('file\tfns\tfwd_B\tfwd_D\tfwd_C\tgroups_B\tgroups_D\tgroups_C\tB_not_C\tD_not_C\timplicit\tD_lost\tgroups_D2\tD2_not_C\tD2_lost\tlate_A\tlate_B\tlate_D\tlate_D2\tlate_C\tin_B\tin_D2\tin_C\tback_B\tback_C\tB_not_C_names')
    else:
        out_dir, files = sys.argv[3], sys.argv[4:]
        os.makedirs(out_dir, exist_ok=True)
        with ThreadPoolExecutor(max_workers=os.cpu_count() or 2) as ex:
            rows = [r for r in ex.map(lambda p: twin_one(loft, out_dir, p), files) if r]
        print('file\th\thB\thD\thC\tr\trB\trD\trC\twhy')
    for r in sorted(rows): print('\t'.join(str(x) for x in r))

if __name__ == '__main__':
    main()
