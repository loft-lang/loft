# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# update_census.py DIR... — record updates (`T { f: e, ..base }`) and where each one's result goes.
# Each update is classed by what the text shows of its base:
#   self     the target of the statement IS the base: `u = T { .., ..u }`, `v[i] = T { .., ..v[i] }`
#   result   the update is a function's result and its base is a parameter of that function
#   temp     the base is a call or a literal: nothing else can read it afterwards
#   other    the base is another place: a copy may be meant
import sys
if sys.argv[1:2] in (["-h"], ["--help"]):
    print("update_census.py DIR... — record updates (`T { f: e, ..base }`) and where each one's result goes.\nEach update is classed by what the text shows of its base:\n  self     the target of the statement IS the base: `u = T { .., ..u }`, `v[i] = T { .., ..v[i] }`\n  result   the update is a function's result and its base is a parameter of that function\n  temp     the base is a call or a literal: nothing else can read it afterwards\n  other    the base is another place: a copy may be meant")
    sys.exit(0)
import os, re, sys
def strip(t): return re.sub(r'//[^\n]*', '', t)
def block(text, start):
    depth = 0
    for j in range(start, len(text)):
        if text[j] == '{': depth += 1
        elif text[j] == '}':
            depth -= 1
            if depth == 0: return j
    return len(text) - 1
rows = []; nfiles = 0; by_root = {}
for root in sys.argv[1:]:
    for d, ds, fs in os.walk(root):
        ds[:] = [x for x in ds if x not in ('.git', '.loft', 'native-auto', 'target', 'node_modules')]
        for f in fs:
            if not f.endswith('.loft'): continue
            path = os.path.join(d, f); nfiles += 1
            try: t = strip(open(path, errors='replace', encoding="utf-8").read())
            except OSError: continue
            for m in re.finditer(r'\bfn\s+[a-z_][a-z0-9_]*\s*(?:<[^>]*>)?\s*\(([^)]*)\)[^{;]*\{', t):
                params = set(re.findall(r'([a-z_][a-z0-9_]*)\s*:', m.group(1)))
                end = block(t, m.end() - 1); body = t[m.end() - 1:end + 1]
                for u in re.finditer(r'[,{]\s*\.\.\s*(\(?[a-z_][^}\];]*?)\s*\}', body):
                    base = u.group(1).strip()
                    # the literal's opening brace, then the statement it sits in
                    depth = 0; j = u.start()
                    while j > 0:
                        if body[j] == '}': depth += 1
                        elif body[j] == '{':
                            if depth == 0: break
                            depth -= 1
                        j -= 1
                    stmt_start = max(body.rfind(';', 0, j), body.rfind('{', 0, j), body.rfind('}', 0, j)) + 1
                    head = body[stmt_start:j]
                    tm = re.match(r'\s*([a-z_][\w.\[\]"#]*)\s*(?::[^=]*)?=\s*[A-Z]\w*(?:<[^>]*>)?\s*$', head)
                    tail = body[u.end():u.end() + 12].strip()
                    if tm and tm.group(1) == base: kind = 'self'
                    elif re.search(r'[({]', base) and not re.match(r'^\(?[a-z_][\w.]*( as \w+)?\)?$', base): kind = 'temp'
                    elif re.match(r'^\(?([a-z_]\w*)', base) and re.match(r'^\(?([a-z_]\w*)', base).group(1) in params and \
                         (re.match(r'\s*(return\s+)?[A-Z]\w*(?:<[^>]*>)?\s*$', head) and (tail.startswith('}') or tail.startswith(';') or head.strip().startswith('return'))):
                        kind = 'result'
                    else: kind = 'other'
                    rows.append((kind, path, base, ' '.join(body[stmt_start:u.end()].split())[:150]))
                    by_root.setdefault(root, {}).setdefault(kind, 0); by_root[root][kind] += 1
print(f'{nfiles} files, {len(rows)} record updates')
for r, k in by_root.items(): print(' ', r, dict(sorted(k.items())))
if '-v' in sys.argv or os.environ.get('V'):
    for k, p, b, s in sorted(rows): print(f'{k:7} {p}: {s}')
