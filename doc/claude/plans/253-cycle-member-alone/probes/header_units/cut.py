# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""cut.py UNIT.c OUTDIR full|bare [LIMIT]: cut the emitted C of bench/18_consumer_crawler into five units.

full: a function of at most LIMIT lines (60) and every special version stands in its owner's .h;
bare: the .h files hold declarations only, the control.  Prints what went where."""
import pathlib
import re
import sys

if "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)
src, out, mode = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
SMALL = int(sys.argv[4]) if len(sys.argv) > 4 else 60  # lines of the function's own body
FILES = {
 'grid': 'tile_at is_wall edge_wall_raw hex_to_px hex_neighbor hex_corner_offset hex_corner_px hex_edge_corners get_or_add add_edge rgba sim_hex_state'.split(),
 'heap': 'heap_swap heap_sift_up heap_sift_down weather_rub shed sort_floats'.split(),
 'read': 'glyph_w measure_text fit_text lit_float_body read_one_i16'.split(),
}
def owner(fn):
    fn = re.sub(r'__fr$', '', fn)
    if fn.startswith('t_') or fn in ('n_println', 'n_file', 'n_temp_dir') or fn.startswith('n_temp_dir'): return 'std'
    base = re.sub(r'^n_', '', fn); base = re.sub(r'__.*$', '', base)
    for f, l in FILES.items():
        if base in l: return f
    return 'main'
L = open(src, encoding='utf-8').read().split('\n')
head = re.compile(r'^(static inline|static|LOFT_HOT_INLINE)\s+(.*?)\b([nt]_\w+)\((loft_cx \*cx.*)\)\s*([;{])$')
first = next(i for i, l in enumerate(L) if head.match(l) and i > 45000)
top, protos, bodies, tail = L[:first], {}, {}, []
i = first
while i < len(L):
    m = head.match(L[i])
    if m and m[5] == ';': protos[m[3]] = m; i += 1; continue
    if m:
        j = i
        while L[j] != '}': j += 1
        bodies[m[3]] = (m, L[i:j + 1]); i = j + 1; continue
    tail.append(L[i]); i += 1
def base(fn): return re.sub(r'__fr$', '', fn)
size = {}
for f, (m, b) in bodies.items(): size[base(f)] = max(size.get(base(f), 0), len(b))
inl = {f for f in bodies if mode == 'full' and (size[base(f)] <= SMALL or bodies[f][0][1] != 'static')
       and base(f) != 'n_main'}
out.mkdir(parents=True, exist_ok=True)
names = ['std', 'grid', 'heap', 'read', 'main']
def sig(m, st): return f"{st}{m[2]}{m[3]}({m[4]})"
(out / 'common.h').write_text('\n'.join(top) + '\n', encoding='utf-8')
hdr = ['#include "common.h"']
for f, (m, b) in bodies.items():
    st = ('static inline ' if m[1] != 'LOFT_HOT_INLINE' else 'LOFT_HOT_INLINE ') if f in inl else ''
    hdr.append(sig(m, st) + ';')
(out / 'decl.h').write_text('\n'.join(hdr) + '\n', encoding='utf-8')
for n in names:
    h = [f'/* the small bodies of {n} */']; c = ['#include "decl.h"'] + [f'#include "{x}.h"' for x in names]
    for f, (m, b) in bodies.items():
        if owner(f) != n: continue
        st = ('static inline ' if m[1] != 'LOFT_HOT_INLINE' else 'LOFT_HOT_INLINE ') if f in inl else ''
        (h if f in inl else c).extend([sig(m, st) + ' {'] + b[1:])
    if n == 'main': c += tail
    (out / f'{n}.h').write_text('\n'.join(h) + '\n', encoding='utf-8')
    (out / f'{n}.c').write_text('\n'.join(c) + '\n', encoding='utf-8')
    print(n, '.h:', ' '.join(sorted({base(f) for f in inl if owner(f) == n})) or '-', '| .c:', ' '.join(sorted({base(f) for f in bodies if owner(f) == n and f not in inl})))
