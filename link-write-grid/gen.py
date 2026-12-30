import os,sys
# holder: (field declaration, literal, path suffix, keyed)
HO={'ve':('c: vector<R>','c: [R { a: 1, l: K }, R { a: 2, l: K }]','.c',0),
 'ha':('c: hash<R[a]>','c: [R { a: 1, l: K }, R { a: 2, l: K }]','.c',1),
 'ix':('c: index<R[a]>','c: [R { a: 1, l: K }, R { a: 2, l: K }]','.c',1),
 'so':('c: sorted<R[a]>','c: [R { a: 1, l: K }, R { a: 2, l: K }]','.c',1),
 'gh':('g: vector<R>, c: hash<R[a]>','g: [R { a: 1, l: K }, R { a: 2, l: K }]','.c',1),
 'gv':('c: vector<R>, g: hash<R[a]>','c: [R { a: 1, l: K }, R { a: 2, l: K }]','.c',0),
 'tu':('t: (integer, vector<R>)','t: (0, [R { a: 1, l: K }, R { a: 2, l: K }])','.t.1',0),
 'en':('s: Shape','s: Box { c: [R { a: 1, l: K }, R { a: 2, l: K }] }',None,0)}
SH={h:'{x.c}' for h in HO}; SH['gh']=SH['gv']='{x.c} {x.g}'; SH['tu']='{x.t.0} {x.t.1}'; SH['en']='{x.s}'
# writes: text with @P (path of the collection), @D (the record), @K @V @N(new or old key)
W={'rec':'@P[@N] = R { a: @n, l: @V }','recc':'@P[@N] = mkr(@n, @V)','old':'@P[@K] = R { a: 1, l: @V }','null':'@P[@K] = null','fld':'@P[@K]!.l = @V','cmp':'@P[@K]!.l += @V',
 'lnk':'r = &@P[@K]!; r.l = 9','arg':'bump(@P[@K]!, @V)','app':'@P += [R { a: 3, l: @V }]','appc':'@P += [mkr(3, @V)]','whole':'@P = [R { a: 3, l: @V }]'}
WV={'ins':'@P.insert(@K, R { a: 3, l: @V })','insc':'@P.insert(@K, mkr(3, @V))','rem':'@P.remove(@K)'}
WS={'n':'@D.n = @V','ncmp':'@D.n += @V','tx':'@D.tx = "{@V}"','txa':'@D.tx += "{@V}"','l':'@D.l[@K] = @V','lcmp':'@D.l[@K] += @V','lapp':'@D.l += [@V]','lins':'@D.l.insert(@K, @V)','lrem':'@D.l.remove(@K)','lwh':'@D.l = [@V]','sub':'@D.r.l = @V','subw':'@D.r = R { a: 3, l: @V }','subc':'@D.r = mkr(3, @V)','lc':'@D.l.clear()','tw':'@D.tu.0 = @V'}
M={'call':'grow(e, @)','nest':'id(id(grow(e, @)))','name':'by_name(e, @)','inl':'{ e.ds += [d(3)]; @ }','cut':'cut(e, @)','repl':'repl(e, @)','clos':'adds(@)','deep':'deep(e, @)',
 # movers that change which record an index names, or write the record anew in its place
 'front':'front(e, @)','cutf':'cut_front(e, @)','rev':'turned(e, @)','sort':'sorted_down(e, @)','set':'renew(e, @)'}
LATE=('front','cutf','rev','sort','set')
HEAD='''struct R { a: integer, l: integer }
enum Shape { Dot, Box { c: vector<R> } }
struct D { id: integer, n: integer, tx: text, l: vector<integer>, r: R, tu: (integer, integer), %s }
struct E { ds: vector<D>, hits: integer }
fn d(k: integer) -> D { D { id: k, n: k, tx: "t", l: [k, k], r: R { a: 0, l: k }, tu: (k, k), %s } }
fn mkr(a: integer, l: integer) -> R { R { a: a, l: l } }
fn show(x: D) -> text { "[{x.id} {x.n} {x.tx} {x.l} {x.r} {x.tu.0} %s]" }
fn bump(r: R, by: integer) { r.l = by; }
fn id(i: integer) -> integer { i }
fn pick(e: E, i: integer) -> &D { e.hits += 1; e.ds[i]! }
fn grow(e: E, i: integer) -> integer { for q in 0..40 { e.ds += [d(q)]; } i }
fn deep(e: E, i: integer) -> integer { grow(e, i) }
fn by_name(e: E, i: integer) -> integer { ds = &e.ds; for q in 0..40 { ds += [d(q)]; } i }
fn cut(e: E, i: integer) -> integer { e.ds.remove(1); i }
fn front(e: E, i: integer) -> integer { e.ds.insert(0, d(8)); i }
fn cut_front(e: E, i: integer) -> integer { e.ds.remove(0); i }
fn turned(e: E, i: integer) -> integer { e.ds.reverse(); i }
fn sorted_down(e: E, i: integer) -> integer { e.ds.sort_by(fn(x: D) -> integer { 0 - x.id }); i }
fn renew(e: E, i: integer) -> integer { e.ds[0] = d(8); i }
fn repl(e: E, i: integer) -> integer { e.ds = [d(5), d(6), d(7)]; i }
fn main() {
  e = E { ds: [d(5), d(6)], hits: 0 };
%s  %s;
  o = ""; for q in e.ds { o += show(q); }
  println("{e.hits} {len(e.ds)} {o}");
}
'''
OUT=sys.argv[1]; os.makedirs(OUT,exist_ok=True); n=0
def put(name,ho,pre,st):
    dec,lit,_,_=HO[ho]
    clo='  adds = fn(i: integer) -> integer { e.ds += [d(3)]; i };\n' if 'adds(' in pre+st else ''
    open(f'{OUT}/{name}.loft','w').write(HEAD%(dec,lit.replace('K','k'),SH[ho],clo+pre,st))
for ho,(dec,lit,suf,keyed) in HO.items():
    ws=dict(W)
    if not keyed: ws.update(WV)
    if ho=='ve': ws.update(WS)
    for w,t in ws.items():
        if (ho,w) in (('en','rem'),('en','whole')) or ho=='gh' and w in('rec','old','recc'): continue  # no form of it compiles
        haskey='@K' in t or '@N' in t; hasval='@V' in t
        for slot in ('k','v','b'):
            if slot in 'kb' and not haskey or slot in 'vb' and not hasval: continue
            for m,mt in M.items():
                if slot=='b' and m not in('call','name','inl'): continue
                K='1' if keyed else '0'; N='3' if keyed else '0'
                mv=lambda x: mt.replace('@',x)
                def fill(k,v,nn):
                    s=t.replace('@n','3').replace('@N',nn).replace('@K',k).replace('@V',v).replace('@D','pick(e, 0)')
                    if suf is None: return 'if pick(e, 0).s is Box { c } { '+s.replace('@P','c')+' }'
                    return s.replace('@P','pick(e, 0)'+suf)
                kx=mv(K) if slot in 'kb' else K; nx=mv(N) if slot in 'kb' else N; vx=mv('9') if slot in 'vb' else '9'
                nm=f'{ho}-{w}-{slot}-{m}'
                put(nm+'.w',ho,'',fill(kx,vx,nx))
                pre=''
                usesN='@N' in t
                if m in LATE:
                    # The place comes first, so the write reaches the record found before the move.
                    z=f'z = {mt.replace("@","0")};\n'
                    st=fill(K,'9',N)
                    # A record written anew stands where the old one did, so a write to it comes after `renew`.
                    # An element of the list it held is gone with that list, as is what a capture names, and
                    # `op=` reads its old value first (E-Asgn, E-Asgn-Compound, P-Cap-View).
                    gone=ho=='en' or slot=='v' and (w in ('fld','cmp','arg','l','lcmp') or w in ('rec','recc') and not keyed)
                    if m=='set' and w in ('ncmp','txa'):
                        at='pick(e, 0).'+('n' if w=='ncmp' else 'tx')
                        put(nm+'.t',ho,'  was = '+at+';\n  '+z,at+(' = was + 9' if w=='ncmp' else ' = "{was}9"'))
                    elif m=='set' and not gone: put(nm+'.t',ho,'  '+z,st)
                    else: put(nm+'.t',ho,'',st+';\n  '+z.rstrip(';\n'))
                    put(nm+'.b',ho,'  '+z,'y = pick(e, 0).id')
                    n+=1
                    continue
                if slot in 'kb': pre+=f'  k = {nx if usesN else kx};\n'
                if slot in 'vb': pre+=f'  v = {vx};\n'
                put(nm+'.t',ho,pre,fill('k' if slot in 'kb' else K,'v' if slot in 'vb' else '9','k' if slot in 'kb' else N))
                put(nm+'.b',ho,pre,'z = pick(e, 0).id')
                n+=1
print(n)
