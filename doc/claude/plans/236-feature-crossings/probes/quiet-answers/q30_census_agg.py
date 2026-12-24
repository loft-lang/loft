#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Q30's site count (`@FR-E-NullArg`): how many ordering operators have a `τ?` operand.

Apply `q30_census.patch` to a scratch build, run `LOFT_Q30_CENSUS=1 LOFT_NO_CACHE=1 loft
--check <file>` over each program with its stderr's `Q30SITE` lines kept as `out/<n>.txt`,
then run this in the directory that holds `out/`.  Each site is counted once, by corpus, read
from its path; a run that reaches the second pass always reports the standard library's own
sites, so a file with no lines at all never got there and is no measurement.
"""
import glob,re,collections,os
import argparse

argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
sites={}
for p in glob.glob('out/*.txt'):
    for l in open(p, encoding='utf-8', errors='replace'):
        m=re.match(r'Q30SITE (\w+) (\S+):(\d+) (\S+) L=(\w+) R=(\w+) lt=(.*) rt=(.*)$',l.strip())
        if not m: continue
        kind,f,line,op,lo,ro,lt,rt=m.groups()
        key=(f,int(line),op,lo,ro)
        sites[key]=(kind,lt,rt)
def corpus(f):
    if '/default/' in f: return 'stdlib default/'
    if '/loft-suite2/' in f: return 'language suite'
    m=re.search(r'/copies/([^/]+)/',f)
    if m:
        n=m.group(1)
        return 'game '+n if n in('moros','dryopea','tile-world-game') else 'published libs'
    if '/loft2/selfhost/' in f or re.search(r'/loft2/lib/loft_',f): return 'loft-in-loft'
    if '/loft2/lib/' in f: return 'in-tree libs'
    if '/loft2/tests/' in f: return 'loft2 tests'
    return 'other'
tot=collections.Counter(); opt=collections.Counter(); shape=collections.defaultdict(collections.Counter)
src={}
def text(f,n):
    if f not in src:
        try: src[f]=open(f, encoding='utf-8', errors='replace').read().split('\n')
        except: src[f]=[]
    s=src[f]; return s[n-1] if 0<n<=len(s) else ''
ex=collections.defaultdict(list)
for (f,line,op,lo,ro),(kind,lt,rt) in sites.items():
    c=corpus(f); tot[c]+=1
    if kind=='OPT':
        opt[c]+=1
        t=text(f,line)
        sh='element v[i]' if re.search(r'\w\[[^\]]+\]\s*[<>]|[<>]=?\s*\w+\[',t) else ('field' if re.search(r'\.\w+\s*[<>]|[<>]=?\s*\w+\.\w+',t) else 'other')
        shape[c][sh]+=1
        if len(ex[(c,sh)])<3: ex[(c,sh)].append(f"{os.path.basename(f)}:{line}: {t.strip()[:90]}")
print(f"{'corpus':22} {'orderings':>9} {'tau? operand':>12}  {'%':>5}  shapes")
for c in sorted(tot,key=lambda c:-tot[c]):
    print(f"{c:22} {tot[c]:9} {opt[c]:12}  {100*opt[c]/tot[c]:5.1f}  {dict(shape[c])}")
print('ALL',sum(tot.values()),sum(opt.values()))
for k,v in sorted(ex.items()):
    print(k); [print('   ',x) for x in v]
