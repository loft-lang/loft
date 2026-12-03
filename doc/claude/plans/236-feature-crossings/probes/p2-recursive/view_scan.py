"""Count, over .loft sources, the places that WRITE THROUGH an un-`&`'d view:
  (a) a local bound from a projection (x = a.b / x = v[i], no call, no &) and later written
      through (x.f = …, x.f += …, x[i] = …, x += …) in the same function;
  (b) a loop variable of `for x in <collection>` written through in the loop's body.
A regex scan: an order of magnitude, not a proof (types are not known; a shadowed name counts)."""
import re,sys,os,collections
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(__doc__.strip() + "\n\nusage: view_scan.py <dir> [<dir> ...]")
    sys.exit(0)
BIND=re.compile(r'^\s*([a-z_]\w*)\s*=\s*([A-Za-z_]\w*(?:\.\w+|\[[^\]\n]*\])+)\s*;\s*(?://.*)?$')
FOR=re.compile(r'\bfor\s+([a-z_]\w*)\s+in\s+([^{\n]+)\{')
def writes(name): return re.compile(r'(?<![\w.])'+re.escape(name)+r'(?:\.\w+|\[[^\]\n]*\])+\s*(?:[-+*/%]?=)(?!=)')
def fn_chunks(text):
    idx=[m.start() for m in re.finditer(r'^(?:pub\s+)?fn\s', text, re.M)]+[len(text)]
    for a,b in zip(idx,idx[1:]): yield text[a:b]
def block(text, open_at):
    d=0
    for i in range(open_at,len(text)):
        c=text[i]
        if c=='{': d+=1
        elif c=='}':
            d-=1
            if d==0: return text[open_at:i]
    return text[open_at:]
res=collections.defaultdict(lambda: [0,0,0,0,set(),set()])  # binds, written-through binds, for-loops, written-through loops
ex={'bind':[], 'loop':[]}
for root in sys.argv[1:]:
    for dp,_,fs in os.walk(root):
        if '/.loft' in dp or '/target' in dp or '/probes' in dp: continue
        for f in fs:
            if not f.endswith('.loft'): continue
            p=os.path.join(dp,f)
            try: text=open(p,encoding='utf-8',errors='replace').read()
            except OSError: continue
            text=re.sub(r'//[^\n]*','',text)
            r=res[root]
            for ch in fn_chunks(text):
                lines=ch.split('\n')
                for i,l in enumerate(lines):
                    m=BIND.match(l)
                    if not m: continue
                    name,rhs=m.groups()
                    if '(' in rhs: continue
                    r[0]+=1
                    rest='\n'.join(lines[i+1:])
                    if writes(name).search(rest):
                        r[1]+=1; r[4].add(p)
                        if len(ex['bind'])<6: ex['bind'].append(f"{p}: {l.strip()}")
                for m in FOR.finditer(ch):
                    var,src=m.group(1),m.group(2)
                    if '..' in src and '[' not in src: continue   # a range walk
                    r[2]+=1
                    body=block(ch,m.end()-1)
                    if writes(var).search(body):
                        r[3]+=1; r[5].add(p)
                        if len(ex['loop'])<6: ex['loop'].append(f"{p}: for {var} in {src.strip()}")
print(f"{'corpus':34} {'proj binds':>10} {'written':>8} {'files':>6} | {'coll loops':>10} {'written':>8} {'files':>6}")
for root,r in res.items():
    print(f"{root[-34:]:34} {r[0]:10d} {r[1]:8d} {len(r[4]):6d} | {r[2]:10d} {r[3]:8d} {len(r[5]):6d}")
print("\nexamples, bind:"); [print('  ',e[-150:]) for e in ex['bind']]
print("examples, loop:"); [print('  ',e[-150:]) for e in ex['loop']]
