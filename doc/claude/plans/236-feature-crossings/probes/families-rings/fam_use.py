# Which consumer projects and published libraries write each family's marker (families.md § The rings).
# Reads sibling checkouts under /home/user; the paths in units() are the only machine-specific part.
import os, re, sys, glob
if sys.argv[1:2] in (["--help"], ["-h"]):
    print(__doc__ or open(__file__, encoding="utf-8").read().split("\nimport", 1)[0])
    sys.exit(0)
M = {
 '2 absence ??/x?': r'\?\?',
 '3 records': r'^\s*(pub\s+)?(struct|enum)\s+[A-Z]',
 '4 tuples': r'->\s*\(\s*\w+\s*,|^\s*\(\s*[a-z_]+\s*,\s*[a-z_]+.*\)\s*=[^=]',
 '5 & binding': r':\s*&\s*[a-zA-Z]|=\s*&[a-z_]',
 '8 closures': r'\|[a-z_][a-z_0-9, :]*\|\s*[{a-z(]|\bfn\s*\(',
 '9 generics': r'\bfn\s+\w+\s*<|\bstruct\s+\w+\s*<|^\s*(pub\s+)?interface\s',
 '10 operators': r'^\s*(pub\s+)?operator\s+\w+',
 '12 match': r'\bmatch\b',
 '13 for': r'\bfor\s+\w+[^\n]*\bin\b',
 '14 keyed coll': r'\b(hash|index|sorted)<',
 '15 fmt spec': r'"[^"\n]*\{[^}"\n]*:[^}"\n]*\}',
 '16 generators': r'\byield\b|\biterator<',
 '17 par': r'\bpar\s*\(',
 '18 use lib': r'^\s*use\s+\w',
 '19 stored/reference': r'\breference<',
}
def units():
    H='/home/user'
    for p in ['jjstwerff/crawler','jjstwerff/moros','lavition/lavition','loft-lang/tile-world-game']:
        yield 'consumer', p, H+'/'+p
    for root in ['loft-libs-core','loft-lang/loft-libs-game','loft-lang/loft-libs-graphics','loft-lang/loft-libs-world']:
        for d in sorted(os.listdir(H+'/'+root)):
            full=H+'/'+root+'/'+d
            if os.path.isdir(full) and glob.glob(full+'/**/*.loft',recursive=True):
                yield 'library', os.path.basename(root)+'/'+d, full
def files(full):
    for f in glob.glob(full+'/**/*.loft',recursive=True):
        rel=f[len(full):]
        if re.search(r'/(tests?|native-auto|\.loft|target|examples?)/|_test\.loft$|test_',rel): continue
        yield f
rows=[]
for kind,name,full in units():
    txt=''.join(open(f,encoding='utf-8',errors='replace').read()+'\n' for f in files(full))
    hit={k:bool(re.search(v,txt,re.M)) for k,v in M.items()}
    rows.append((kind,name,hit,len(txt.splitlines())))
for kind in ['consumer','library']:
    R=[r for r in rows if r[0]==kind]
    print(f'== {kind}s: {len(R)} units, {sum(r[3] for r in R)} lines')
    for k in M:
        users=[r[1] for r in R if r[2][k]]
        print(f'{k:22} {len(users):3}  ' + (' '.join(os.path.basename(u) for u in users) if len(users)<=8 else ''))
