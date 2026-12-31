# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""hand.py: in WORK, from one.c and nocopy.c, write h_rgba.c, h_read.c and h_both.c, the two hand edits.

h_read: the owner writes a version of `read_one_i16` that takes the held file cursor, and the loop holds it.
h_rgba: the loop of `build_vis_texture` is split as in one.c, with `rgba` left a call."""
import os
import re
import sys

if "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)
os.chdir(os.environ["WORK"])
def fn(s,name):
    m=re.search(r'^(?:static|LOFT_HOT_INLINE)[^\n;]*\b'+name+r'\([^\n]*\{\n.*?^\}\n',s,re.M|re.S); return m[0]
A=open('one.c', encoding='utf-8').read(); B=open('nocopy.c', encoding='utf-8').read()
t=fn(A,'n_build_vis_texture__fr')
t,k=re.subn(r'( +)(t\d+) = loft_shl_at\(cx, INT64_C\(255\), INT64_C\(24\)[^\n]*\n(?:[^\n]*\n){4} +(t\d+) = loft_or\(cx, t\d+, INT64_C\(0\)\);\n',
  r'\1\3 = n_rgba(cx, v10_b, INT64_C(0), INT64_C(0), INT64_C(255));\n',t); print('rgba calls',k)
r=fn(A,'n_read_i16_vec__fr')
r,k2=re.subn(r'v6__il__read_1_6 = LOFT_NULL;\n +loft_fcur_read\(cx, &fc1, &fc1p, 2, 1, &v6__il__read_1_6\);','v6__il__read_1_6 = n_read_one_i16__cur(cx, &fc1, &fc1p);',r); print('reader',k2)
cur='static inline int64_t n_read_one_i16__cur(loft_cx *cx, loft_fcur *fc, loft_fpos *fp) {\n    int64_t v = LOFT_NULL;\n    loft_fcur_read(cx, fc, fp, 2, 1, &v);\n    return v;\n}\n\n'
for which,o in ((('t',),'h_rgba.c'),(('r',),'h_read.c'),(('t','r'),'h_both.c')):
    s=B
    if 't' in which: s=s.replace(fn(B,'n_build_vis_texture__fr'),t)
    if 'r' in which: s=s.replace(fn(B,'n_read_i16_vec__fr'),cur+r)
    open(o, 'w', encoding='utf-8').write(s)
