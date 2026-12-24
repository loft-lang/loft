#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN253 census: one file's diagnostics in the whole build's stderr against an alone build's.

    diags.py WHOLE_ERR ALONE_ERR FILE

Prints `DIAG whole N alone M; only whole X, only alone Y` and the first of each side's own.
"""
import re,sys
def diags(p, f):
    out=[];prev=None
    for l in open(p, encoding='utf-8', errors='replace'):
        if re.match(r'^(warning|advice|error)', l): prev=l.strip()[:70]
        m=re.search(r'--> \S*/'+re.escape(f)+r'\.loft:(\d+):(\d+)', l)
        if m and prev: out.append(f"{m.group(1)}:{m.group(2)} {prev}"); prev=None
    return out
if len(sys.argv) != 4 or sys.argv[1] in ('-h', '--help'):
    print(__doc__.strip())
    sys.exit(0)
a,b,f=sys.argv[1:4]
da,db=diags(a,f),diags(b,f)
from collections import Counter
ca,cb=Counter(da),Counter(db)
print(f"DIAG whole {len(da)} alone {len(db)}; only whole {sum((ca-cb).values())}, only alone {sum((cb-ca).values())}")
for x in sorted((ca-cb).elements())[:5]: print("  only whole:", x)
for x in sorted((cb-ca).elements())[:5]: print("  only alone:", x)
