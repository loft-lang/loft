# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 C10 L1 — every `for x in v` over a variable of a type with `operator next`, and
whether `v` is read after the loop in the same function (the copy rule's only observable)."""
import re, sys, glob, os
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(__doc__ + "\n    python3 l1_forcopy_scan.py <root> [<root> ...]")
    sys.exit(0)
roots = sys.argv[1:]
files = []
for r in roots:
    files += [f for f in glob.glob(r + '/**/*.loft', recursive=True) if '/.loft/' not in f and '/target/' not in f]
types = set()
src = {}
for f in files:
    try: s = open(f, encoding='utf-8', errors='replace').read()
    except Exception: continue
    src[f] = s
    for m in re.finditer(r'operator next\(self: (\w+)\)', s): types.add(m.group(1))
print('types with operator next:', len(types), sorted(types)[:40])
hits = 0
for f, s in src.items():
    if not any(t in s for t in types): continue
    lines = s.split('\n')
    # variables bound to a cursor type: `v = T {`, `v: T =`, a parameter `v: T`
    curvars = set()
    for m in re.finditer(r'\b(\w+)\s*(?::\s*&?(\w+))?\s*=\s*(\w+)\s*\{', s):
        if m.group(3) in types: curvars.add(m.group(1))
    for m in re.finditer(r'\b(\w+):\s*&?(\w+)\b', s):
        if m.group(2) in types: curvars.add(m.group(1))
    for i, l in enumerate(lines):
        m = re.search(r'\bfor\s+\w+\s+in\s+(\w+)\s*\{', l)
        if not m or m.group(1) not in curvars: continue
        v = m.group(1)
        # find the loop's end by brace depth from this line
        depth = 0; j = i; started = False
        for j in range(i, len(lines)):
            for ch in lines[j]:
                if ch == '{': depth += 1; started = True
                elif ch == '}': depth -= 1
            if started and depth <= 0: break
        # reads of v after the loop until the function ends (next top-level `fn`)
        after = []
        for k in range(j + 1, len(lines)):
            if re.match(r'^(pub )?fn |^operator |^struct |^enum ', lines[k]): break
            if re.search(r'\b' + v + r'\b', lines[k]): after.append(k + 1)
        hits += 1
        print(f"{f}:{i+1}: for over `{v}`; read after the loop at: {after[:6] or 'never'}")
print('loops over a cursor variable:', hits)
