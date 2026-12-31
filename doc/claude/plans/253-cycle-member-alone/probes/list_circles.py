# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Circles of functions over a list: loft's answers against the same steps over plain Python lists.

    LOFT=<binary> WORK=<empty directory> python3 list_circles.py SEED COUNT

Each program runs on both backends, with the cure of loft#3582 and loft#3586 and without it
(`LOFT_NO_LATE_BORROWS=1`).  With the cure, no program may be wrong.
"""
import os,sys,random,subprocess,multiprocessing
if "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)
LOFT=os.environ["LOFT"].split(); seed,N=int(sys.argv[1]),int(sys.argv[2]); D=f"{os.environ['WORK']}/lists{seed}"; os.makedirs(D,exist_ok=True)
sys.setrecursionlimit(5000)
def build(i):
    r=random.Random(seed+i); n=r.randint(2,4); kind=r.choice(["vector<R>","vector<integer>","H"]); F=[]
    for j in range(n):
        st=[]
        for _ in range(r.randint(0,2)): st.append((r.choice(["ret_p","ret_new","ret_call","ret_loc"]),r.randrange(4),r.randrange(n)))
        F.append((st,r.choice(["p","call","loc","bind","cond","callcp"]),r.randrange(n),r.randrange(n)))
    return r,n,kind,F
def val(F,j,p,k,d):
    st,t,a,b=F[j]
    if d<=0: return p
    def new(p,k): return p+[k]
    for s,c,g in st:
        if k%4==c:
            if s=="ret_p": return p
            if s=="ret_new": return new(p,k)
            return val(F,g,p,k+1,d-1)
    if t=="p": return p
    if t in("call","loc","bind"): return val(F,a,p,k+1,d-1)
    if t=="callcp": return val(F,a,new(p,k),k+1,d-1)
    return val(F,a,p,k+1,d-1) if k>3 else val(F,b,p,k+1,d-1)
def src(i):
    r,n,kind,F=build(i)
    el=(lambda e:f"R {{ n: {e} }}") if kind!="vector<integer>" else (lambda e:e)
    lit=lambda es:("H { rs: [%s] }" if kind=="H" else "[%s]")%", ".join(map(el,es))
    cp={"vector<R>":"q = [for r in p { R { n: r.n } }]; q += [R { n: k }];","vector<integer>":"q = [for r in p { r }]; q += [k];","H":"q = H { rs: [for r in p.rs { R { n: r.n } }] }; q.rs += [R { n: k }];"}[kind]
    out=[]
    for j,(st,t,a,b) in enumerate(F):
        s=f"fn f{j}(p: {kind}, k: integer, d: integer) -> {kind} {{\n  if d <= 0 {{ return p; }}\n"
        for x,c,g in st:
            b_={"ret_p":"return p;","ret_new":cp+" return q;","ret_call":f"return f{g}(p, k + 1, d - 1);","ret_loc":f"l = p; return f{g}(l, k + 1, d - 1);"}[x]
            s+=f"  if k % 4 == {c} {{ {b_} }}\n"
        s+="  "+{"p":"p","call":f"f{a}(p, k + 1, d - 1)","loc":f"l = p; f{a}(l, k + 1, d - 1)","bind":f"z = f{a}(p, k + 1, d - 1); z","callcp":cp+f" f{a}(q, k + 1, d - 1)","cond":f"if k > 3 {{ f{a}(p, k + 1, d - 1) }} else {{ f{b}(p, k + 1, d - 1) }}"}[t]+"\n}\n"
        out.append(s)
    r.shuffle(out)
    sh={"vector<R>":"t = \"\"; for r in p { t += \"{r.n},\"; } t","vector<integer>":"t = \"\"; for r in p { t += \"{r},\"; } t","H":"t = \"\"; for r in p.rs { t += \"{r.n},\"; } t"}[kind]
    m="struct R { n: integer }\nstruct H { rs: vector<R> }\n"+f"fn show(p: {kind}) -> text {{ {sh} }}\nfn main() {{ for k in 0..5 {{\n"; exp=[]
    c=r.randrange(n); c2=r.randrange(n)
    m+=f"  s = {lit(['1','2'])}; a = f{c}(s, k, 4); println(\"{{show(s)}} {{show(a)}}\"); s = f{c2}(s, k, 3); x = {lit(['7'])}; println(\"{{show(s)}} {{show(x)}}\");\n}} }}\n"
    S=lambda v:"".join(f"{e}," for e in v)
    for k in range(5): exp+= [S([1,2])+" "+S(val(F,c,[1,2],k,4)), S(val(F,c2,[1,2],k,3))+" "+S([7])]
    return m+"".join(out),"\n".join(exp)
def one(i):
    s,e=src(i); f=f"{D}/{i}.loft"; open(f,"w",encoding="utf-8").write(s); o={}
    for m in("--interpret","--native"):
        for sw in("","LOFT_NO_LATE_BORROWS"):
            env=dict(os.environ,LOFT_NO_WARNINGS="1",LOFT_NO_CACHE="1",LOFT_TIMEOUT="30",LOFT_STRICT_STORES="1"); 
            if sw: env[sw]="1"
            a=subprocess.run(LOFT+[m,f],env=env,capture_output=True,text=True)
            er=[l for l in a.stderr.splitlines() if l.startswith("error") or "strict" in l]
            o[m,sw]="ok" if a.returncode==0 and not er and a.stdout.strip()==e else ("BAD "+(er[0][:70] if er else "value"))
    return i,o
if __name__=="__main__":
    with multiprocessing.get_context("fork").Pool(8) as p: X=p.map(one,range(N),chunksize=4)
    import collections; print("seed",seed,"programs",N)
    for m in("--interpret","--native"): print(m,collections.Counter((o[m,""][:3].strip(),"without the cure "+o[m,"LOFT_NO_LATE_BORROWS"][:3].strip()) for _,o in X))
    new=[x for x in X if any(x[1][m,""]!="ok" and x[1][m,"LOFT_NO_LATE_BORROWS"]=="ok" for m in("--interpret","--native"))]
    print("NEW BY THE CURE",len(new)); [print("  ",i,o) for i,o in new[:6]]
    print("wrong in both, first:",[(i,o["--interpret",""]) for i,o in X if o["--interpret",""]!="ok"][:6])
