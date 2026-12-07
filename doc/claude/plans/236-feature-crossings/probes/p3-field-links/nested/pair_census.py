# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# pair_census.py DIR... — calls that hand two `&` parameters places of which one lies inside the other.
# Reads every .loft file: collects `fn name(params)` with the positions of its `&` parameters,
# then every call `name(args)` whose arguments at two of those positions are place paths
# (a.b[c].d) with one a strict prefix of the other, or equal.
import sys
if sys.argv[1:2] in (["-h"], ["--help"]):
    print('pair_census.py DIR... — calls that hand two `&` parameters places of which one lies inside the other.\nReads every .loft file: collects `fn name(params)` with the positions of its `&` parameters,\nthen every call `name(args)` whose arguments at two of those positions are place paths\n(a.b[c].d) with one a strict prefix of the other, or equal.')
    sys.exit(0)
import os, re, sys
defs = {}; files = []
for root in sys.argv[1:]:
    for d, ds, fs in os.walk(root):
        ds[:] = [x for x in ds if x not in ('.git', '.loft', 'native-auto', 'target', 'node_modules')]
        for f in fs:
            if f.endswith('.loft'): files.append(os.path.join(d, f))
def split_args(s):
    out, depth, cur = [], 0, ''
    for ch in s:
        if ch in '([{<' : depth += 1
        elif ch in ')]}>' : depth -= 1
        if ch == ',' and depth == 0: out.append(cur.strip()); cur = ''
        else: cur += ch
    if cur.strip(): out.append(cur.strip())
    return out
def paren(text, i):  # text[i] == '(' -> the inside, or None
    depth = 0
    for j in range(i, min(len(text), i + 2000)):
        if text[j] == '(': depth += 1
        elif text[j] == ')':
            depth -= 1
            if depth == 0: return text[i + 1:j]
    return None
texts = {}
for f in files:
    try: t = open(f, errors='replace', encoding="utf-8").read()
    except OSError: continue
    texts[f] = t
    for m in re.finditer(r'\bfn\s+([a-z_][a-z0-9_]*)\s*(?:<[^>]*>)?\s*\(', t):
        inside = paren(t, m.end() - 1)
        if inside is None: continue
        amp = [k for k, p in enumerate(split_args(inside)) if re.search(r':\s*(?:const\s+)?&', p)]
        if len(amp) >= 2: defs.setdefault(m.group(1), set()).update(amp)
two = len(defs)
path = re.compile(r'^[a-z_][a-zA-Z0-9_]*(?:\.[a-z_][a-zA-Z0-9_]*|\[[^\]]*\])*$')
hits = []; calls = 0
for f, t in texts.items():
    for m in re.finditer(r'(?<![a-zA-Z0-9_])(?:fn\s+)?([a-z_][a-z0-9_]*)\s*\(', t):
        if m.group(0).startswith('fn'): continue
        name = m.group(1)
        if name not in defs: continue
        inside = paren(t, m.end() - 1)
        if inside is None: continue
        args = split_args(inside); calls += 1
        # a method call puts the receiver first: shift
        pos = sorted(defs[name])
        cand = [(k, args[k]) for k in pos if k < len(args) and path.match(args[k])]
        for x in range(len(cand)):
            for y in range(len(cand)):
                if x == y: continue
                a, b = cand[x][1], cand[y][1]
                if b.startswith(a + '.') or b.startswith(a + '[') or (a == b and x < y):
                    hits.append((f, name, a, b))
print(f"files={len(files)} functions with two or more & parameters={two} calls to them={calls} nested or equal pairs={len(hits)}")
seen = set()
for f, n, a, b in hits:
    key = (os.path.basename(f), n, a, b)
    if key in seen: continue
    seen.add(key); print("  ", os.path.relpath(f, sys.argv[1]) if f.startswith(sys.argv[1]) else f, n, a, '|', b)
