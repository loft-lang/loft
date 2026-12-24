#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN253 census: a member's alone unit against its cut, exactly and then by kind of difference.

    unitdiff.py CUT ALONE

Prints `UNIT identical` or `UNIT differs`, then `KIND` lines: the mangling suffixes each holds,
functions only in one, linkage, return type and parameter count differences, type comments, and
the lines that differ once the mangling suffixes are normalised.
"""
import re
import sys

if len(sys.argv) != 3 or sys.argv[1] in ("-h", "--help"):
    print(__doc__.strip())
    sys.exit(0)
cut_b, alone_b = (open(p, "rb").read() for p in sys.argv[1:3])
if cut_b == alone_b:
    print(f"UNIT identical ({len(cut_b)} bytes)")
    sys.exit(0)
cut, alone = (b.decode("utf-8", "replace") for b in (cut_b, alone_b))
print(f"UNIT differs: cut {len(cut_b)} bytes, alone {len(alone_b)} bytes")
H = re.compile(r"_m[0-9a-f]{8}")
suffix_cut = set(H.findall(cut))
suffix_alone = set(H.findall(alone))
print(f"KIND mangling suffixes: cut {len(suffix_cut)}, alone {len(suffix_alone)}, shared {len(suffix_cut & suffix_alone)}")
nc, na = H.sub("_mH", cut), H.sub("_mH", alone)
if nc == na:
    print("KIND only the mangling suffixes differ")
    sys.exit(0)

PROTO = re.compile(r"^(static inline |LOFT_HOT_INLINE |static |LOFT_NOINLINE static |)([\w ]+?\**) ?\b(n_\w+|t_\w+)\((.*?)\);$", re.M)


def protos(t):
    d = {}
    for m in PROTO.finditer(t):
        d.setdefault(m.group(3), (m.group(1).strip(), m.group(2).strip(), m.group(4)))
    return d


pc, pa = protos(nc), protos(na)
only_c = sorted(set(pc) - set(pa))
only_a = sorted(set(pa) - set(pc))
link = [n for n in pc if n in pa and pc[n][0] != pa[n][0]]
ret = [n for n in pc if n in pa and pc[n][1] != pa[n][1]]
par = [n for n in pc if n in pa and pc[n][2] != pa[n][2]]
print(f"KIND functions only in cut {len(only_c)}: {' '.join(only_c[:6])}")
print(f"KIND functions only alone {len(only_a)}: {' '.join(only_a[:6])}")
print(f"KIND linkage differs {len(link)}: " + " ".join(f"{n}[{pc[n][0]}->{pa[n][0]}]" for n in link[:4]))
print(f"KIND return type differs {len(ret)}: " + " ".join(f"{n}[{pc[n][1]}->{pa[n][1]}]" for n in ret[:4]))
print(f"KIND parameters differ {len(par)}: " + " ".join(
    f"{n}[{pc[n][2].count(',') + 1}->{pa[n][2].count(',') + 1}]" for n in par[:6]))
tc = set(re.findall(r"^/\* @type .*$", nc, re.M))
ta = set(re.findall(r"^/\* @type .*$", na, re.M))
print(f"KIND type comments only in cut {len(tc - ta)}, only alone {len(ta - tc)}")
for t in sorted(tc - ta)[:2]:
    print("  cut:  ", t[:160])
for t in sorted(ta - tc)[:2]:
    print("  alone:", t[:160])
import subprocess, tempfile, os
with tempfile.TemporaryDirectory() as d:
    open(os.path.join(d, "c"), "w", encoding="utf-8").write(nc); open(os.path.join(d, "a"), "w", encoding="utf-8").write(na)
    r = subprocess.run(["diff", os.path.join(d, "c"), os.path.join(d, "a")], capture_output=True, text=True)
n = sum(1 for l in r.stdout.split("\n") if l[:2] in ("< ", "> "))
print(f"KIND lines differing after the mangling is normalised: {n}")
