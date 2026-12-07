# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# step_census.py DIR... — loops that move a LINK along its own field: by a step (`x = &x.f`) or by
# an unlink (`x = x.f`).  A link is a `&` parameter or a local bound with `x = &place`.
# For each `while` or `for` whose body moves a link, the loop is classed:
#   step      every move is a step
#   mixed     both forms (the remove-while-walking shape)
#   unlink    every move is an unlink; then: `cond` = under an `if`, `ahead` = the loop's
#             condition reads x.f, `drain` = the loop's condition reads x itself, `counted` = a for
import sys
if sys.argv[1:2] in (["-h"], ["--help"]):
    print("step_census.py DIR... — loops that move a LINK along its own field: by a step (`x = &x.f`) or by\nan unlink (`x = x.f`).  A link is a `&` parameter or a local bound with `x = &place`.\nFor each `while` or `for` whose body moves a link, the loop is classed:\n  step      every move is a step\n  mixed     both forms (the remove-while-walking shape)\n  unlink    every move is an unlink; then: `cond` = under an `if`, `ahead` = the loop's\n            condition reads x.f, `drain` = the loop's condition reads x itself, `counted` = a for")
    sys.exit(0)
import os, re, sys
def blocks(text, start):  # the {...} block starting at text[start] == '{'
    depth = 0
    for j in range(start, len(text)):
        c = text[j]
        if c == '{': depth += 1
        elif c == '}':
            depth -= 1
            if depth == 0: return text[start:j + 1]
    return text[start:]
def strip_comments(t): return re.sub(r'//[^\n]*', '', t)
rows = []; nfiles = 0; unlink_sites = 0; step_sites = 0
for root in sys.argv[1:]:
    for d, ds, fs in os.walk(root):
        ds[:] = [x for x in ds if x not in ('.git', '.loft', 'native-auto', 'target', 'node_modules')]
        for f in fs:
            if not f.endswith('.loft'): continue
            path = os.path.join(d, f); nfiles += 1
            try: t = strip_comments(open(path, errors='replace', encoding="utf-8").read())
            except OSError: continue
            for m in re.finditer(r'\bfn\s+[a-z_][a-z0-9_]*[^{;]*\{', t):
                head = m.group(0); body = blocks(t, m.end() - 1)
                links = set(re.findall(r'([a-z_][a-z0-9_]*)\s*:\s*&', head))
                links |= set(re.findall(r'(?<![.\w])([a-z_][a-z0-9_]*)\s*=\s*&', body))
                if not links: continue
                for x in links:
                    unlink_sites += len(re.findall(r'(?<![.\w])%s\s*=\s*%s\.[a-z_]\w*\s*;' % (x, x), body))
                    step_sites += len(re.findall(r'(?<![.\w])%s\s*=\s*&\s*%s\.[a-z_]\w*' % (x, x), body))
                for lm in re.finditer(r'\b(while|for)\b([^{]*)\{', body):
                    kind, cond = lm.group(1), lm.group(2); lb = blocks(body, lm.end() - 1)
                    for x in links:
                        steps = re.findall(r'(?<![.\w])%s\s*=\s*&\s*%s\.([a-z_]\w*)' % (x, x), lb)
                        unl = list(re.finditer(r'(?<![.\w])%s\s*=\s*%s\.([a-z_]\w*)\s*;' % (x, x), lb))
                        if not steps and not unl: continue
                        if steps and not unl: cls = 'step'
                        elif steps and unl: cls = 'mixed'
                        else:
                            # is every unlink at the top level of the loop body (not under an if/match)?
                            top = True
                            for u in unl:
                                pre = lb[1:u.start()]
                                if pre.count('{') != pre.count('}'): top = False
                            if not top: cls = 'unlink-cond'
                            elif kind == 'for': cls = 'unlink-counted'
                            elif re.search(r'(?<![.\w])%s\.[a-z_]' % x, cond): cls = 'unlink-ahead'
                            elif re.search(r'(?<![.\w])%s\b' % x, cond): cls = 'unlink-drain'
                            else: cls = 'unlink-other'
                        rows.append((cls, path, x, ' '.join((kind + cond).split())[:60]))
from collections import Counter
c = Counter(r[0] for r in rows)
print(f"files={nfiles} link moves: step sites={step_sites} unlink sites={unlink_sites}")
print("loops:", dict(sorted(c.items())))
if '-v' in sys.argv or True:
    for cls, path, x, cond in sorted(rows):
        if cls != "step": print("  ", cls, os.path.join(*path.split(os.sep)[-3:]), x, '|', cond)
