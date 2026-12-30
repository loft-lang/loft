# every way an answer that holds the record its reference names is filled again: right (70) or refused
import os,itertools
H='''struct Doc { n: integer }
struct Held { label: text, doc: reference<Doc> }
struct Bag { h: Held, k: integer }
fn lit(i: integer) -> Bag { Bag { h: Held { label: "m", doc: Doc { n: i * 35 } }, k: 5 } }
fn relay(i: integer) -> Bag { lit(i) }
fn same(b: Bag) -> Bag { b }
fn pick(c: boolean, b: Bag, i: integer) -> Bag { if c { b } else { lit(i) } }
fn maybe(i: integer) -> Bag? { if i > 90 { null } else { lit(i) } }
fn early(i: integer) -> Bag { if i == 77 { return lit(0); } b = lit(i); b }
fn rebinds(i: integer) -> Bag { b = lit(i + 1); b = lit(i); b }
fn twice(i: integer) -> Bag { a = lit(i); b = lit(i + 1); if i < 50 { a } else { b } }
fn deep(n: integer, i: integer) -> Bag { if n == 0 { lit(i) } else { deep(n - 1, i) } }
fn arm(i: integer) -> Bag { match i { 1 => lit(1), 2 => lit(2), _ => lit(3) } }
fn mderef(i: integer) -> Bag? { b = maybe(i); b }
fn tup(i: integer) -> (integer, Bag) { (i, lit(i)) }
fn lst(i: integer) -> vector<Bag> { [lit(i)] }
fn loopy(i: integer) -> Bag { b = lit(0); for j in 0..i + 1 { b = lit(j); } b }
fn coal(i: integer) -> Bag { maybe(i) ?? lit(1) }
'''
calls={'lit':'lit(X)','relay':'relay(X)','same':'same(lit(X))','pick':'pick(X > 9, lit(0), X)','maybe':'maybe(X)!','maybec':'maybe(X) ?? lit(1)','early':'early(X)','rebinds':'rebinds(X)','twice':'twice(X)','deep':'deep(2, X)','arm':'arm(X)','mderef':'mderef(X)!','tup':'tup(X).1','lst':'lst(X)[0]!','loopy':'loopy(X)','coal':'coal(X)','fv':'f(X)','lam':'g(X)','if':'if X > 9 { lit(0) } else { lit(X) }','ifm':'if X > 9 { lit(0) } else { maybe(X)! }','nest':'same(relay(X))','cp':'same(same(maybe(X)!))'}
ctx={
'for':'b = lit(0); for i in 1..3 { b = C(i); } R = b.h.doc.n;',
'last':'b = lit(0); for i in 1..4 { if i < 3 { b = C(i); } } R = b.h.doc.n;',
'two':'b = lit(0); b = C(1); b = C(2); R = b.h.doc.n;',
'while':'b = lit(0); w = 0; while w < 2 { w += 1; b = C(w); } R = b.h.doc.n;',
'inner':'b = lit(0); for j in 0..2 { for i in 1..3 { b = C(i); } } R = b.h.doc.n;',
'first':'for i in 1..3 { b = C(i); if i == 2 { R = b.h.doc.n; } }',
'opt':'b: Bag? = null; for i in 1..3 { b = C(i); } R = b!.h.doc.n;',
'holder':'o = Out { b: lit(0), z: 1 }; for i in 1..3 { o.b = C(i); } R = o.b.h.doc.n;',
'listel':'l = [lit(0)]; for i in 1..3 { l[0] = C(i); } R = l[0]!.h.doc.n;',
'listadd':'l: vector<Bag> = []; for i in 1..3 { l += [C(i)]; } R = l[1]!.h.doc.n;',
'other':'b = lit(0); c = lit(0); for i in 1..3 { c = C(i); b = c; } R = b.h.doc.n;',
'kept':'b = lit(0); first = lit(0).h; for i in 2..5 { b = C(i); if i == 2 { first = b.h; } } R = first.doc.n;',
'keptw':'b = lit(0); first = lit(0); for i in 2..5 { b = C(i); if i == 2 { first = b; } } R = first.h.doc.n;',
}
import re
os.makedirs('programs',exist_ok=True)
for (k,c),(x,t) in itertools.product(calls.items(),ctx.items()):
    b=re.sub(r'C\((\w)\)',lambda m:c.replace('X',m[1]),t).replace('R =','r =')
    # `r` must be an outer name
    b='r = 0; '+b
    used=b; need=set()
    fn={re.match(r'fn (\w+)',l)[1]:l for l in H.split('\n') if l.startswith('fn ')}
    def add(s):
        for n in fn:
            if re.search(rf'\b{n}\(',s) and n not in need: need.add(n); add(fn[n].split('{',1)[1])
    add(b+' lit(')
    HH='\n'.join(l for l in H.split('\n') if not l.startswith('fn ') or re.match(r'fn (\w+)',l)[1] in need)
    open(f'programs/{k}-{x}.loft','w').write(HH+'struct Out { b: Bag, z: integer }\nfn main() {\n  f = lit; g = fn(q: integer) -> Bag { lit(q) };\n  '+b+'\n  z = [Doc { n: 7 }, Doc { n: 1 }]; y = lit(9);\n  println("r={r} {z[0]!.n + y.k} {f(1).k + g(1).k}");\n}\n')
