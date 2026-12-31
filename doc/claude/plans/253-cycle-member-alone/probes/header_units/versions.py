# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""versions.py UNIT.c: the special versions in one emitted unit, and which files call a small body of another."""
import collections as C
import re
import sys

if "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)
L=open(sys.argv[1],encoding='utf-8',errors='replace').read().split('\n')
head=re.compile(r'^(static inline|static|LOFT_HOT_INLINE|LOFT_NOINLINE static|static LOFT_NOINLINE)\s+.*?\b([nt]_\w+?)__fr\((loft_cx \*cx.*)\)\s*\{$')
wrap=re.compile(r'^.*?\b([nt]_\w+)\((loft_cx \*cx.*)\)\s*\{$')
push=re.compile(r'loft_frame_push\(cx, "[^"]*", "([^"]*)"')
suf=re.compile(r'(__(?:dv|inv|nk|apr|apv|kh|nn[0-9a-f]+|ap|d|vf|rg|vp|wr|dvw|dv))+$|(_pl\d+)')
size={};calls={};file={};i=0
while i<len(L):
    m=head.match(L[i]); w=None if m else wrap.match(L[i])
    if m or w:
        n=(m[2] if m else w[1]); j=i+1
        while j<len(L) and L[j]!='}': j+=1
        b='\n'.join(L[i+1:j])
        if m: size[n]=j-i+1; calls[n]=set(re.findall(r'\b([nt]_\w+?)(?:__fr)?\(cx',b))
        p=push.search(b)
        if p: file[n]=p[1]
        i=j
    i+=1
base=lambda n: suf.split(n)[0] if suf.search(n) else n
k=C.Counter(); per=C.defaultdict(list)
for n in size:
    b=n
    while True:
        m=re.search(r'(__(?:dv|inv|nk|apr|apv|kh|nn[0-9a-f]+(?:_\d+)*|ap|d|vf|rg|vp|wr|dvw)|_pl\d+)$',b)
        if not m: break
        k[re.sub(r'[0-9a-f]+$','#',m[1]) if m[1].startswith(('__nn','_pl')) else m[1]]+=1; b=b[:m.start()]
    if b!=n: per[b].append(n)
print('functions with a body',len(size),'plain',len(size)-sum(map(len,per.values())),'versions',sum(map(len,per.values())),'of',len(per),'functions; kinds',dict(k))
print('most versions of one function',sorted(((len(v),b) for b,v in per.items()),reverse=True)[:6]); print('spread',sorted(C.Counter(len(v) for v in per.values()).items()))
for lim in (60,90):
    small={n for n in size if size[n]<=lim}
    use=C.defaultdict(set); cross=0
    for n,cs in calls.items():
        for c in cs:
            if c in small and c in file and n in file and file[c]!=file[n]: use[c].add(file[n]); cross+=1
    cnt=sorted(len(v) for v in use.values()); f=C.defaultdict(set)
    for c,v in use.items(): f[file[c]]|=v
    ff=sorted(len(v) for v in f.values())
    ns=[n for n in small if n in file]
    q=lambda a,p: a[min(len(a)-1,int(len(a)*p))] if a else 0
    print(f'limit {lim}: small {len(ns)} of {len([n for n in size if n in file])}, used from another file {len(use)}; files that rebuild when one changes: middle {q(cnt,.5)}, 90 % {q(cnt,.9)}, most {cnt[-1] if cnt else 0}; any small body of a file: middle {q(ff,.5)}, 90 % {q(ff,.9)}, most {ff[-1] if ff else 0}; files {len(set(file.values()))}')
    print('  lines in headers', sum(size[n] for n in ns), 'of', sum(size[n] for n in size if n in file), '; most used', sorted(((len(v),c,file[c]) for c,v in use.items()),reverse=True)[:5])
