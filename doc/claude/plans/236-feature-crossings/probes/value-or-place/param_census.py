#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 value-or-place — param_census.py ROOT…: whole writes to a record-typed plain parameter.

For every `fn`/`operator` in the `.loft` files under each ROOT: a parameter typed as a vector, a
keyed collection or a capitalised name (a struct or enum; a scalar alias is over-counted), not
spelled `&`, and every line of the body that writes the bare name: `p = …` or `p ⊕= …`.  Each hit
prints its kind, the shape of its right side and its line.  Comments, strings and character
literals are blanked before the braces are matched, so a `'{'` does not move a function's end.
A reading aid, not a parser: a shadowing local or a name in a nested lambda is counted.
`--value` lists the scalar and text parameters instead.

  python3 param_census.py ../../../../../.. ../../../../../../../loft-libs-* …
"""
import os, re, sys

SIG = re.compile(r'^\s*(?:pub\s+)?(?:fn|operator)\s+\w+[^(]*\((.*?)\)[^{;]*\{', re.S | re.M)
PARAM = re.compile(r'(\w+)\s*:\s*(const\s+)?(&?)\s*([A-Za-z_][\w<>,\s\[\]?]*)')

VALUE = ('integer', 'float', 'text', 'boolean', 'single', 'long', 'character',
         'i8', 'i16', 'i32', 'u8', 'u16', 'u32')
VALUE_MODE = False

def blank(src):
    """Comments, strings and character literals as spaces of the same length: lines keep their numbers."""
    def sp(m):
        return re.sub(r'[^\n]', ' ', m.group(0))
    src = re.sub(r'//[^\n]*', sp, src)
    src = re.sub(r'"(?:\\.|[^"\\\n])*"', sp, src)
    return re.sub(r"'(?:\\.|[^'\\\n])'", sp, src)

def kind(tp):
    tp = tp.strip()
    if VALUE_MODE:
        return ('text' if tp == 'text' else 'scalar') if tp in VALUE else None
    if tp.startswith(('vector<', 'sorted<', 'hash<', 'index<')):
        return tp.split('<')[0]
    return 'record' if tp[:1].isupper() else None

def body(src, start):
    depth, i = 1, start
    while i < len(src) and depth:
        depth += (src[i] == '{') - (src[i] == '}')
        i += 1
    return src[start:i]

def main(roots):
    files = hits = 0
    tally = {}
    for root in roots:
        for d, dirs, names in os.walk(root):
            dirs[:] = [x for x in dirs if x not in ('target', '.git', 'node_modules', '.loft', 'native-auto', 'value-or-place')]
            for n in names:
                if not n.endswith('.loft'):
                    continue
                path = os.path.join(d, n)
                try:
                    src = open(path, encoding='utf-8').read()
                except (UnicodeDecodeError, OSError):
                    continue
                files += 1
                raw = src.split('\n')
                src = blank(src)
                for m in SIG.finditer(src):
                    params = [(p.group(1), kind(p.group(4))) for p in PARAM.finditer(m.group(1)) if not p.group(3)]
                    params = [(a, k) for a, k in params if k]
                    if not params:
                        continue
                    b = body(src, m.end())
                    line0 = src.count('\n', 0, m.end()) + 1
                    for name, k in params:
                        for w in re.finditer(r'(?m)^[ \t]*(?:[^\n]*?[{;][ \t]*)?' + re.escape(name) + r'\s*([-+*/%]?)=(?!=)\s*(.*)$', b):
                            rhs = w.group(2).strip()
                            if w.group(1):
                                shape = 'p %s= …' % w.group(1)
                            elif re.match(re.escape(name) + r'\s*\+', rhs):
                                shape = 'p = p + …'
                            elif re.search(r'\+', rhs) and k != 'record':
                                shape = 'p = … + …'
                            else:
                                shape = 'p = other'
                            tally[(k, shape)] = tally.get((k, shape), 0) + 1
                            hits += 1
                            ln = line0 + b.count('\n', 0, w.start())
                            print('%-7s %-10s %s:%d  %s' % (k, shape, os.path.relpath(path), ln, raw[ln - 1].strip()[:90]))
    print('\n%d files, %d whole or compound writes to a %s plain parameter' % (files, hits, 'scalar or text' if VALUE_MODE else 'record-typed'))
    for (k, s), c in sorted(tally.items()):
        print('  %-7s %-10s %d' % (k, s, c))

if __name__ == '__main__':
    args = sys.argv[1:]
    if '--help' in args:
        print(__doc__)
        sys.exit(0)
    if '--value' in args:
        VALUE_MODE = True
        args.remove('--value')
    main(args or ['.'])
