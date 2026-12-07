#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P4 — whole writes to a loop variable inside its own loop body.

    python3 loopvar_census.py ROOT …     every `for x in … { … x = … }` under the roots

Comments and string literals are dropped before the braces are matched; a `for` inside a
comprehension and a second loop over the same name are counted as written.  The list is
for reading: what the write holds tells a working value from a write meant for the element.
"""
import os, re, sys
FOR = re.compile(r'\bfor\s+([a-z_][a-z0-9_]*)\s+in\b')
SKIP = ('.git', 'target', 'node_modules', '.loft', 'native-auto', 'probes')


def scan(path):
    try:
        src = open(path, encoding='utf-8', errors='replace').read()
    except OSError:
        return []
    src = re.sub(r'//[^\n]*', '', src)
    src = re.sub(r'"(?:\\.|[^"\\\n])*"', '""', src)
    src = re.sub(r"'(?:\\.|[^'\\\n])'", "' '", src)
    hits = []
    for m in FOR.finditer(src):
        var = m.group(1)
        if var == '_':
            continue
        i = src.find('{', m.end())
        if i < 0:
            continue
        depth, j = 0, i
        while j < len(src):
            if src[j] == '{':
                depth += 1
            elif src[j] == '}':
                depth -= 1
                if depth == 0:
                    break
            j += 1
        for w in re.finditer(r'(?:[;{}]\s*|\n\s*)' + re.escape(var) + r'\s*=(?!=)\s*([^;]{0,60})', src[i:j]):
            hits.append((path, var, ' '.join(w.group(1).split())))
    return hits


def main():
    if not sys.argv[1:] or sys.argv[1] in ('-h', '--help'):
        print(__doc__.strip())
        return 0
    files = n = 0
    for root in sys.argv[1:]:
        for d, ds, fs in os.walk(root):
            ds[:] = [x for x in ds if x not in SKIP]
            for f in fs:
                if f.endswith('.loft'):
                    files += 1
                    for path, var, what in scan(os.path.join(d, f)):
                        n += 1
                        print(f'{path}: {var} = {what}')
    print(f'{files} files, {n} whole writes to a loop variable')
    return 0


if __name__ == '__main__':
    sys.exit(main())
