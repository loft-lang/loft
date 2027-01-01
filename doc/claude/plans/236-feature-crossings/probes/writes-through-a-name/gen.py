"""A value read before a write, crossed with the name the write goes through (@FR-B-Copy).

Every program reads a value out of `h.l[0]`, then something writes 9 into `h.l[0].k`, and the value
is used after that: it must still answer 1.  `C` holds the ways a CALLED function writes it, `A` the
ways the value was read; `HE` and `HB` are the same two where the reader makes the link itself.
`python3 gen.py` writes the programs into `mx/`, `run.py` runs them.
"""
import sys,os
T='''struct P { k: integer, t: text }
enum E { A { p: P }, B }
struct H { l: vector<P>, p: P, n: integer, e: E }
fn setn(n: &integer) { n = 9; }
fn onn(n: &integer) { setn(n); }
fn setr(p: &P) { p.k = 9; }
fn setp(p: P) { p.k = 9; }
fn setl(l: vector<P>) { l[0]!.k = 9; }
fn setll(l: &vector<P>) { e = &l[0]!; e.k = 9; }
fn at(h: H) -> &P { h.l[0]! }
fn atk(h: H) -> &integer { h.l[0].k }
fn mk() -> H { H { l: [P { k: 1, t: "a" }, P { k: 2, t: "b" }], p: P { k: 5, t: "c" }, n: 3, e: A { p: P { k: 7, t: "d" } } } }
fn lit() -> H { H { l: [P { k: 1, t: "a" }, P { k: 2, t: "b" }], p: P { k: 5, t: "c" }, n: 3, e: B } }
fn all(h: H) -> vector<P> { h.l }
fn first(h: H) -> P { h.l[0]! }
fn pair(h: H) -> vector<P> { [h.l[0]!, h.l[1]!] }
fn some(h: H) -> vector<P> { [for e in h.l if e.k < 5 { e }] }
fn both(a: vector<P>, b: vector<P>) -> vector<P> { a + b }
fn runs(g: fn()) { g(); }
fn gen(l: vector<P>) -> iterator<P> { for o in l { yield o; } }
'''
W='w = &h.l[0]!; '; X=W+'x = &w.k; '
C={'direct':'h.l[0]!.k = 9;','copy':'c = h.l[0]!; setp(c);','x_set':X+'x = 9;','x_setn':X+'setn(x);','x_onn':X+'onn(x);','w_set':W+'w.k = 9;','w_setr':W+'setr(w);','w_setp':W+'setp(w);',
'w2_setn':W+'u = &w; x = &u.k; setn(x);','loop_setp':'for e in h.l { if e.k == 1 { setp(e); } }','loop_link':'for e in h.l { if e.k == 1 { x = &e.k; setn(x); } }',
'choice':'w = &h.l[1]!; if h.n == 3 { w = &h.l[0]!; } setr(w);','choice_x':'w = &h.l[0]!; u = &h.l[1]!; x = &u.k; if h.n == 3 { x = &w.k; } setn(x);',
'repoint':'w = &h.l[1]!; w = &h.l[0]!; setr(w);','repoint_x':W+'u = &h.p; x = &u.k; x = &w.k; setn(x);','repoint_loop':'w = &h.p; x = &w.k; for i in 0..2 { if i == 1 { setn(x); } z = &h.l[0]!; x = &z.k; }',
'at_set':'w = &at(h); w.k = 9;','at_setr':'w = &at(h); setr(w);','at_setp':'w = &at(h); setp(w);','at_arg':'setp(at(h));','atk_set':'x = &atk(h); x = 9;','atk_setn':'x = &atk(h); setn(x);',
'tuple':X+'t = (x, 1); t.0 = 9;','tuple_w':W+'t = (w, 1); setp(t.0);','tup_link':X+'t = (w, x); setn(x); if t.1 == 77 { println("no"); }',
'clos_x':X+'g = fn() { w.k = x + 8; }; g();','clos_w':W+'g = fn() { w.k = 9; }; g();','clos_wsetp':W+'g = fn() { setp(w); }; g();','clos_xsetn':X+'g = fn() { z = &w.k; setn(z); }; g();','clos_h':'g = fn() { setp(h.l[0]!); }; g();',
'two':X+'y = &w.k; if y == 1 { setn(x); }','two2':X+'y = &w.k; setn(y); if x != 9 { println("apart"); }','list_link':'v = &h.l; setll(v);','list_setl':'v = &h.l; setl(v);','fv':W+'f: fn(P) = setp; f(w);','fvx':X+'f: fn(&integer) = setn; f(x);',
'elem_arg':'setp(h.l[0]!);','insert':W+'setp(if h.n == 3 { w } else { h.p });','clos_nest':W+'g = fn() { j = fn() { w.k = 9; }; j(); }; g();','clos_run':W+'g = fn() { w.k = 9; }; runs(g);','clos_lst':'l = &h.l; g = fn() { l[0]!.k = 9; }; g();','clos_loop':'for e in h.l { g = fn() { if e.k == 1 { e.k = 9; } }; g(); }','clos_read':W+'g = fn() -> integer { w.k }; if g() == 77 { println("no"); }','read':W+'x = &w.k; if x == 77 { println("no"); }'}
# small record passed by itself / a payload: own askers
A={'lent':('fn f(h: H) -> integer { v = all(h); inside(h); v[0]!.k }','f(h)'),
'elem':('fn f(h: H) -> integer { q = h.l[0]!; inside(h); q.k }','f(h)'),
'whole':('fn f(h: H) -> integer { q = h; inside(h); q.l[0]!.k }','f(h)'),
'call':('fn f(h: H) -> integer { q = first(h); inside(h); q.k }','f(h)'),
'list':('fn f(h: H) -> integer { q = h.l; inside(h); q[0]!.k }','f(h)'),
'local':('fn f(h: H) -> integer { z = mk(); q = z.l[0]!; inside(z); q.k + h.n - 3 }','f(h)'),
'const':('fn f(h: H) -> integer { inside(lit()); lit().l[0]!.k + h.n - 3 }','f(h)'),
'const2':('fn f(h: H) -> integer { c = lit(); inside(c); d = lit(); d.l[0]!.k + h.n - 3 }','f(h)'),
'gen':('fn f(h: H) -> integer { s = 0; for e in gen(h.l) { if s == 0 { inside(h); s = e.k; } } s }','f(h)'),
'text':('fn f(h: H) -> integer { q = h.l[0]!; r = ""; for i in 0..2 { if i == 0 { inside(h); } r += "{q.k}"; } (r as integer?) ?? 0 }','f(h)'),
'pair':('fn f(h: H) -> integer { v = pair(h); inside(h); v[0]!.k }','f(h)'),
'some':('fn f(h: H) -> integer { v = some(h); inside(h); v[0]!.k }','f(h)'),
'both':('fn f(h: H) -> integer { v = both(h.l, h.l); inside(h); v[2]!.k }','f(h)'),
'held':('fn g(h: H) { inside(h); }\nfn f(h: H) -> integer { v = all(h); g(h); v[0]!.k }','f(h)'),
}
# the reader makes the link itself: prefix (before the bind), event (after it)
HB={'lent':('v = all(h);','v[0]!.k'),'elem':('v = h.l[0]!;','v.k'),'whole':('v = h;','v.l[0]!.k'),'call':('v = first(h);','v.k'),'list':('v = h.l;','v[0]!.k'),'pair':('v = pair(h);','v[0]!.k'),'some':('v = some(h);','v[0]!.k'),'both':('v = both(h.l, h.l);','v[2]!.k'),'two':('v = all(h); q = first(h);','v[0]!.k * q.k')}
HE={'setn':(X,'setn(x);'),'onn':(X,'onn(x);'),'set':(X,'x = 9;'),'setr':(W,'setr(w);'),'setp':(W,'setp(w);'),'wk':(W,'w.k = 9;'),'sett':(W+'z = &w.t; ','sett(z); w.k = 9;'),'u2':(W+'u = &w; x = &u.k; ','setn(x);'),
'gw':(W+'g = fn() { w.k = 9; }; ','g();'),'gsetp':(W+'g = fn() { setp(w); }; ','g();'),'gnest':(W+'g = fn() { j = fn() { w.k = 9; }; j(); }; ','g();'),'run':(W+'g = fn() { w.k = 9; }; ','run(g);'),'fv':(X+'f: fn(&integer) = setn; ','f(x);'),
'lend':('l = &h.l; ','setll(l);'),'lendp':('l = &h.l; ','setl(l);'),'at':('w = &at(h); ','setr(w);'),'late':('','w = &h.l[0]!; x = &w.k; setn(x);'),'loop':(X,'for i in 0..2 { if i == 1 { setn(x); } }'),'cst':(X,'n = peek(x); if n > 5 { println("no"); } h.l[0]!.k = 9;'),'self':('','h.l[0]!.k = 9;')}
def hprog(a,e):
    b,r=HB[a]; p,ev=HE[e]
    return T+f'fn sett(t: &text) {{ t = "zz"; }}\nfn peek(n: integer) -> integer {{ n + 1 }}\nfn run(g: fn()) {{ g(); }}\nfn f(h: H) -> integer {{ {p}{b} {ev} {r} }}\nfn main() {{ h = mk(); r = f(h); println("={{r}} {{h.l[0]!.k}} {{len(h.l)}}="); }}\n'
def want(a,c):
    one=1; 
    return 11 if a=='text' else 1
def prog(a,c):
    fns,call=A[a]; body=C[c]
    return T+f'fn inside(h: H) {{ {body} }}\n{fns}\nfn main() {{ h = mk(); r = {call}; println("={{r}} {{h.l[0]!.k}} {{len(h.l)}}="); }}\n'
def expect(a,c):
    wrote = 9 if c not in('copy','read','clos_read','tuple','tuple_w') else 1
    if a in('local','const','const2'): wrote=1
    return f'={want(a,c)} {wrote} 2='
if __name__=='__main__':
    if '--help' in sys.argv: print(__doc__); sys.exit(0)
    os.makedirs('mx', exist_ok=True)
    for a in A:
        for c in C: open(f'mx/{a}-{c}.loft','w',encoding='utf-8').write(prog(a,c))
    for a in HB:
        for e in HE: open(f'mx/H{a}-{e}.loft','w',encoding='utf-8').write(hprog(a,e))
    print(len(A)*len(C)+len(HB)*len(HE))
