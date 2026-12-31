#!/usr/bin/env python3
"""Two files that use each other, generated: does each, built alone, equal its cut?

    cycle_pairs.py --loft BIN --dir WORK [--shape records|values|mixed|chains] [--open FILE] FROM TO

Per seed: write `r.loft`, `p.loft`, `q.loft` (a `use` cycle of `p` and `q`) and `whole.loft`;
build the program whole with its headers; then build `p` and `q` each as a lone job from the
other's header, and compare its unit with its cut byte for byte.  `records` makes enums, structs
with vectors and early returns; `values` makes vector builders, `&` parameters, small records,
texts and closures; `mixed` makes tuples, nullable records and texts,
keyed collections, generics, drop hooks and functions in fields (a capturing closure in a
field another file declares is not carried by per-file units yet); `chains` hands a record
on through locals of several functions of one file, on a circle with the other.  A seed that differs keeps its directory, with the cuts in `u/whole.*.c` and
the lone units in `k/`; the others are removed.  One line per seed, then the counts; the exit
code is 1 where a seed differs.  With `--open` the seeds of FILE (`chains-open.txt`) are known to
differ, and the exit code is 1 for any other that does and for one of them that no longer does.  A seed the compiler refuses is counted apart: it checks nothing.
"""
import argparse, os, random, shutil, subprocess, sys

UNITS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "units.py")


def records(seed, out):
    R = random.Random(seed)
    os.makedirs(out+'/lib',exist_ok=True)
    open(out+'/lib/r.loft','w', encoding="utf-8").write('pub enum Nd { Lf { pub n: integer }, Tx { pub t: text }, Kids { pub ks: vector<Nd> }, Nil }\npub struct Bx { pub n: integer, pub t: text, pub v: vector<integer> }\n')
    fns=[]; N=R.randint(4,7)
    for i in range(N):
        fns.append((f'g{i}',R.choice('pq'),R.choice(['int','nd','bx','vec','text','ndo'])))
    RT={'int':'integer','nd':'r::Nd','bx':'r::Bx','vec':'vector<integer>','text':'text','ndo':'r::Nd?'}
    def q(f,me): return f[0] if f[1]==me else f'{f[1]}::{f[0]}'
    def lit(t,c):
        return {'int':f'n + {c}','nd':R.choice([f'r::Lf {{ n: n + {c} }}',f'r::Tx {{ t: "k{{n}}" }}','r::Kids { ks: [r::Lf { n: n }, d] }']),'bx':f'r::Bx {{ n: n, t: "b{c}", v: [n, {c}] }}','vec':f'[n, {c}]','text':f'"t{{n}}{c}"','ndo':'null'}[t]
    def use(t,v):
        return {'int':v,'nd':f'r::weight({v})','bx':f'{v}.n + len({v}.v)','vec':f'len({v})','text':f'len({v})','ndo':f'(if {v} == null {{ 1 }} else {{ r::weight({v}!) }})'}[t]
    files={'p':'use r;\nuse q;\n','q':'use r;\nuse p;\n'}
    for i,f in enumerate(fns):
        name,me,rt=f; b=[]; k=0
        b.append(f'  if n <= 0 {{ return {lit(rt,i)}; }}'); b.append('  acc = 0;')
        for s in range(R.randint(2,5)):
            g=R.choice(fns); t=g[2]; call=f'{q(g,me)}(d, n - {R.randint(1,3)})'; v=f'x{s}'; c=R.randint(0,6)
            if c==0: b+= [f'  {v} = {call};',f'  acc += {use(t,v)};']
            elif c==1: b+= [f'  if n > {R.randint(1,3)} {{',f'    {v} = {call};',f'    acc += {use(t,v)};','  }']
            elif c==2 and t==rt: b+= [f'  if acc > {R.randint(3,30)} {{ return {call}; }}']
            elif c==3: b+= [f'  {v}: vector<integer> = [];',f'  for i in 0..n {{ {v} += [i + acc]; }}',f'  acc += len({v});']
            elif c==4 and t in('nd','bx'): b+= [f'  for i in 0..2 {{',f'    {v} = {call};',f'    acc += {use(t,v)} + i;','  }']
            elif c==5 and t in ('nd','bx'): b+= [f'  {v} = if n > 2 {{ {call} }} else {{ {lit(t,s)} }};',f'  acc += {use(t,v)};']
            else: b+= [f'  acc += {use(t,"("+call+")") if t!="bx" else "("+call+").n"};' if t!='ndo' else f'  {v} = {call};\n  acc += {use(t,v)};']
        same=[g for g in fns if g[2]==rt]
        e=R.randint(0,3)
        if e==0: b.append(f'  {q(R.choice(same),me)}(d, n - 1)')
        elif e==1 and rt!='ndo': b+= [f'  res = {q(R.choice(same),me)}(d, n - 2);',f'  acc += {use(rt,"res")};','  if acc < 0 { return '+lit(rt,3)+'; }','  res']
        elif rt in('nd','ndo') and e==2: b.append('  d')
        else: b.append({'int':'  acc','nd':'  r::Lf { n: acc }','bx':'  out = r::Bx { n: acc, t: "z", v: [] };\n  out.v += [acc];\n  out','vec':'  v9: vector<integer> = [];\n  v9 += [acc];\n  v9','text':'  "{acc}"','ndo':'  r::Lf { n: acc }'}[rt])
        files[me]+=f'pub fn {name}(d: r::Nd, n: integer) -> {RT[rt]} {{\n'+'\n'.join(b)+'\n}\n'
    open(out+'/lib/r.loft','a', encoding="utf-8").write('pub fn weight(d: Nd) -> integer {\n  match d { Lf { n: k } => k, Tx { t } => len(t), Kids { ks } => len(ks), Nil => 0 }\n}\n')
    for x in 'pq': open(f'{out}/lib/{x}.loft','w', encoding="utf-8").write(files[x])
    b='use r;\nuse p;\nuse q;\nfn main() {\n  d = r::Lf { n: 2 };\n'
    for f in fns: b+=f'  a_{f[0]} = {f[1]}::{f[0]}(d, 3);\n  println("{{a_{f[0]}}}");\n'
    open(out+'/whole.loft','w', encoding="utf-8").write(b+'}\n')


def values(seed, out):
    R = random.Random(seed * 7919)
    os.makedirs(out+'/lib',exist_ok=True)
    open(out+'/lib/r.loft','w', encoding="utf-8").write('''pub struct Pt { pub x: integer, pub y: integer }
    pub struct Tr { pub name: text, pub kids: vector<Tr>, pub at: Pt }
    pub fn total(v: vector<integer>) -> integer { sum = 0; for e in v { sum += e; } sum }
    pub fn size(t: Tr) -> integer { n = 1; for k in t.kids { n += size(k); } n }
    ''')
    K=['vec','tr','pt','app','txt','trs','fnv']; N=R.randint(4,7)
    fns=[(f'g{i}',R.choice('pq'),R.choice(K)) for i in range(N)]
    SIG={'vec':'(v: vector<integer>, n: integer) -> vector<integer>','tr':'(t: r::Tr, n: integer) -> r::Tr','pt':'(a: r::Pt, n: integer) -> r::Pt','app':'(v: &vector<integer>, n: integer)','txt':'(s: text, n: integer) -> text','trs':'(t: r::Tr, n: integer) -> vector<r::Tr>','fnv':'(f: fn(integer) -> integer, n: integer) -> integer'}
    def q(f,me): return f[0] if f[1]==me else f'{f[1]}::{f[0]}'
    def call(g,me,m,c):   # statements that call g and add to acc
        k=g[2]; f=q(g,me); v=f'w{c}'
        if k=='vec': return R.choice([[f'{v} = {f}([n, {c}], {m});',f'acc += r::total({v});'],[f'acc += r::total({f}([n], {m}));'],[f'for e{c} in {f}([n, 1], {m}) {{ acc += e{c}; }}'],[f'{v} = [n];',f'{v} += {f}({v}, {m});',f'acc += len({v});']])
        if k=='tr': return R.choice([[f'{v} = {f}(mk(n), {m});',f'acc += r::size({v});'],[f'{v} = {f}(mk(n), {m});',f'{v}.kids += [mk({c})];',f'acc += len({v}.kids) + {v}.at.x;']])
        if k=='pt': return R.choice([[f'{v} = {f}(r::Pt {{ x: n, y: {c} }}, {m});',f'acc += {v}.x + {v}.y;'],[f'acc += {f}(r::Pt {{ x: n, y: {c} }}, {m}).x;']])
        if k=='app': return [f'{v}: vector<integer> = [];',f'{f}({v}, {m});',f'acc += len({v});']
        if k=='txt': return R.choice([[f'acc += len({f}("a{{n}}", {m}));'],[f'{v} = {f}("b", {m});',f'{v} += "x";',f'acc += len({v});']])
        if k=='trs': return R.choice([[f'for t{c} in {f}(mk(n), {m}) {{ acc += r::size(t{c}); }}'],[f'{v} = {f}(mk(2), {m});',f'acc += len({v});']])
        return R.choice([[f'acc += {f}(fn(z: integer) -> integer {{ z + {c} }}, {m});'],[f'b{c} = acc;',f'acc += {f}(fn(z: integer) -> integer {{ z + b{c} }}, {m});']])
    files={'p':'use r;\nuse q;\n','q':'use r;\nuse p;\n'}
    for me in 'pq': files[me]+='fn mk(n: integer) -> r::Tr {\n  r::Tr { name: "m{n}", kids: [], at: r::Pt { x: n, y: 0 } }\n}\n'
    for i,(name,me,k) in enumerate(fns):
        early={'vec':R.choice(['[n]','v']),'tr':R.choice(['t','mk(n)']),'pt':R.choice(['a','r::Pt { x: n, y: 1 }']),'app':'','txt':R.choice(['s','"e{n}"']),'trs':R.choice(['[t]','t.kids']),'fnv':'f(n)'}[k]
        b=[f'if n <= 0 {{ return {early}; }}' if early else 'if n <= 0 { return; }','acc = 0;']
        for c in range(R.randint(1,4)):
            g=R.choice(fns); st=call(g,me,f'n - {R.randint(1,3)}',c)
            if R.random()<.35: b+=[f'if n > {R.randint(1,2)} {{']+['  '+x for x in st]+['}']
            else: b+=st
        same=[g for g in fns if g[2]==k]; s=q(R.choice(same),me); e=R.randint(0,2)
        E={'vec':[[f'res = {s}(v, n - 1);','acc += len(res);','res'],['out: vector<integer> = [];','for i in 0..n { out += [i + acc]; }','out'],[f'{s}([acc], n - 1)']],
         'tr':[[f'res = {s}(t, n - 1);','acc += r::size(res);','if acc < 0 { return mk(1); }','res'],[f'r::Tr {{ name: t.name, kids: [mk(acc), {s}(t, n - 2)], at: t.at }}'],['o = mk(acc);',f'o.kids += [{s}(t, n - 1)];','o']],
         'pt':[[f'res = {s}(a, n - 1);','acc += res.x;','res'],['r::Pt { x: acc, y: a.x }'],[f'{s}(r::Pt {{ x: acc, y: n }}, n - 2)']],
         'app':[['v += [acc];'],[f'{s}(v, n - 1);','v += [acc];'],['for i in 0..n { v += [i]; }',f'{s}(v, n - 2);']],
         'txt':[['"{s}{acc}"'],[f'res = {s}(s, n - 1);','res += "{acc}";','res'],[f'{s}("{{acc}}", n - 1)']],
         'trs':[[f'res = {s}(t, n - 1);','acc += len(res);','res'],['out: vector<r::Tr> = [];','out += [mk(acc)];','for k in t.kids { out += [k]; }','out'],[f'{s}(mk(acc), n - 2)']],
         'fnv':[['f(acc)'],[f'{s}(f, n - 1) + acc'],['acc']]}[k][e]
        files[me]+=f'pub fn {name}{SIG[k]} {{\n'+'\n'.join('  '+x for x in b+E)+'\n}\n'
    for x in 'pq': open(f'{out}/lib/{x}.loft','w', encoding="utf-8").write(files[x])
    b='use r;\nuse p;\nuse q;\nfn mk(n: integer) -> r::Tr {\n  r::Tr { name: "w{n}", kids: [], at: r::Pt { x: n, y: 0 } }\n}\nfn main() {\n  acc = 0;\n  n = 3;\n'
    for c,f in enumerate(fns): b+=''.join(f'  {x}\n' for x in call(f,'w','3',c))
    open(out+'/whole.loft','w', encoding="utf-8").write(b+'  println("{acc}");\n}\n')


def mixed(seed, out):
    R = random.Random(seed * 104729)
    os.makedirs(out + '/lib', exist_ok=True)
    open(out + '/lib/r.loft', 'w', encoding="utf-8").write("""pub struct Row { pub key: text, pub n: integer }
pub struct Bag { pub rows: hash<Row[key]>, pub log: vector<text> }
pub struct Act { pub run: fn(integer) -> integer, pub at: integer }
pub struct Held { pub id: integer }
pub fn drop(self: Held) { if self.id < 0 { println("never"); } }
pub const STEP = 3;
pub fn pick<T>(v: vector<T>, i: integer) -> T { v[i % len(v)]! }
pub fn bag(n: integer) -> Bag { Bag { rows: [Row { key: "k{n}", n: n }, Row { key: "z", n: 1 }], log: ["b{n}"] } }
pub fn weigh(b: Bag) -> integer { s = len(b.log); for r in b.rows { s += r.n; } s }
""")
    kinds = ['tup', 'opt', 'bag', 'act', 'held', 'gen', 'link', 'otx']
    fns = [(f'g{i}', R.choice('pq'), R.choice(kinds)) for i in range(R.randint(4, 7))]
    sig = {'tup': '(a: integer, n: integer) -> (integer, text)',
           'opt': '(b: r::Row, n: integer) -> r::Row?',
           'bag': '(b: r::Bag, n: integer) -> r::Bag',
           'act': '(a: integer, n: integer) -> r::Act',
           'held': '(a: integer, n: integer) -> r::Held',
           'gen': '(v: vector<r::Row>, n: integer) -> r::Row',
           'link': '(b: &r::Bag, n: integer)',
           'otx': '(s: text, n: integer) -> text?'}

    def named(f, me):
        return f[0] if f[1] == me else f'{f[1]}::{f[0]}'

    def call(g, me, m, c):
        f, k, v = named(g, me), g[2], f'w{c}'
        if k == 'tup':
            return R.choice([[f'({v}a, {v}b) = {f}({c}, {m});', f'acc += {v}a + len({v}b);'],
                             [f'{v} = {f}(n, {m});', f'acc += {v}.0;'],
                             [f'acc += len({f}(n, {m}).1);']])
        if k == 'opt':
            row = f'r::Row {{ key: "o{{n}}", n: {c} }}'
            return R.choice([[f'{v} = {f}({row}, {m});', f'if {v} != null {{ acc += {v}!.n; }}'],
                             [f'{v} = {f}({row}, {m}) ?? r::Row {{ key: "d", n: 7 }};', f'acc += {v}.n;']])
        if k == 'bag':
            return R.choice([[f'{v} = {f}(r::bag({c}), {m});', f'acc += r::weigh({v});'],
                             [f'{v} = {f}(r::bag(n), {m});', f'{v}.rows += [r::Row {{ key: "a{{n}}", n: n }}];',
                              f'acc += r::weigh({v});'],
                             [f'acc += r::weigh({f}(r::bag({c}), {m}));']])
        if k == 'act':
            return R.choice([[f'{v} = {f}(n, {m});', f'acc += {v}.run({v}.at);'],
                             [f'acc += {f}({c}, {m}).at;']])
        if k == 'held':
            return R.choice([[f'{v} = {f}(n, {m});', f'acc += {v}.id;'], [f'acc += {f}({c}, {m}).id;']])
        if k == 'gen':
            rows = f'[r::Row {{ key: "g", n: {c} }}, r::Row {{ key: "h{{n}}", n: n }}]'
            return [f'{v} = {f}({rows}, {m});', f'acc += {v}.n + len({v}.key);']
        if k == 'link':
            return [f'{v} = r::bag({c});', f'{f}({v}, {m});', f'acc += r::weigh({v});']
        return R.choice([[f'{v} = {f}("t{{n}}", {m});', f'acc += len({v} ?? "none");'],
                         [f'if {f}("u", {m}) == null {{ acc += 1; }}']])

    files = {'p': 'use r;\nuse q;\n', 'q': 'use r;\nuse p;\n'}
    for name, me, k in fns:
        early = {'tup': ['(a, "e")', '(n, "x{a}")'], 'opt': ['null', 'b'], 'bag': ['b', 'r::bag(n)'],
                 'act': ['r::Act { run: fn(z: integer) -> integer { z + 2 }, at: n + a }'],
                 'held': ['r::Held { id: 1 }'], 'gen': ['r::pick(v, 0)', 'v[0]!', 'r::Row { key: "e", n: n }'],
                 'link': [''], 'otx': ['null', 's', '"e{n}"']}[k]
        b = [f'if n <= 0 {{ return {R.choice(early)}; }}'.replace(' ;', ';'), 'acc = r::STEP;']
        for c in range(R.randint(1, 4)):
            st = call(R.choice(fns), me, f'n - {R.randint(1, 3)}', c)
            b += [f'if n > {R.randint(1, 2)} {{'] + ['  ' + x for x in st] + ['}'] if R.random() < .3 else st
        s = named(R.choice([g for g in fns if g[2] == k]), me)
        b += R.choice({
            'tup': [['(acc, "t{acc}")'], [f'{s}(acc, n - 1)'], [f'res = {s}(a, n - 1);', '(res.0 + acc, res.1)']],
            'opt': [['if acc > 40 { null } else { b }'], [f'{s}(b, n - 1)'],
                    [f'res = {s}(b, n - 1);', 'if res == null { return b; }', 'res'],
                    ['r::Row { key: "r", n: acc }']],
            'bag': [['b.log += ["l{acc}"];', 'b'], [f'res = {s}(b, n - 1);', 'res.log += ["m"];', 'res'],
                    [f'{s}(r::bag(acc), n - 2)']],
            'act': [['r::Act { run: fn(z: integer) -> integer { z * 2 }, at: a + acc }'], [f'{s}(acc, n - 1)'],
                    [f'res = {s}(a, n - 1);', 'acc += res.run(1);', 'if acc < 0 { return '
                     'r::Act { run: fn(z: integer) -> integer { z }, at: 0 }; }', 'res']],
            'held': [['r::Held { id: acc + a }'], [f'res = {s}(a, n - 1);', 'acc += res.id;', 'res'],
                     [f'{s}(acc, n - 2)']],
            'gen': [['r::pick(v, acc)'], [f'res = {s}(v, n - 1);', 'acc += res.n;', 'res'],
                    [f'{s}([r::Row {{ key: "n", n: acc }}], n - 1)']],
            'link': [['b.log += ["{acc}"];'], [f'{s}(b, n - 1);', 'b.rows += [r::Row { key: "y{n}", n: acc }];']],
            'otx': [['if acc > 30 { null } else { s }'], [f'{s}("{{s}}{{acc}}", n - 1)'],
                    [f'res = {s}(s, n - 1);', 'res ?? "z{acc}"']]}[k])
        files[me] += f'pub fn {name}{sig[k]} {{\n' + '\n'.join('  ' + x for x in b) + '\n}\n'
    for x in 'pq':
        open(f'{out}/lib/{x}.loft', 'w', encoding="utf-8").write(files[x])
    b = 'use r;\nuse p;\nuse q;\nfn main() {\n  acc = 0;\n  n = 3;\n'
    for c, f in enumerate(fns):
        b += ''.join(f'  {x}\n' for x in call(f, 'w', '3', c))
    open(out + '/whole.loft', 'w', encoding="utf-8").write(b + '  println("{acc}");\n}\n')


def chains(seed, out):
    """Records answered through chains of calls: a local bound from a call, given a new record or
    not, and answered from several places, most of the chain in one file."""
    R = random.Random(seed)
    os.makedirs(out + '/lib', exist_ok=True)
    open(out + '/lib/r.loft', 'w', encoding="utf-8").write(
        'pub enum Nd { Lf { pub n: integer }, Kids { pub ks: vector<Nd> }, Nil }\n'
        'pub struct Ex { pub code: Nd, pub n: integer }\n'
        'pub struct Env { pub last: vector<Nd>, pub hits: integer }\n'
        'pub fn ex(c: Nd, n: integer) -> Ex { Ex { code: c, n: n } }\n'
        'pub fn kept(x: Ex, n: integer) -> Ex { if n > 2 { return ex(Nil, n); } x }\n'
        'pub fn weight(d: Nd) -> integer { match d { Lf { n: k } => k, Kids { ks } => 10 + len(ks), Nil => 0 } }\n')
    n = R.randint(4, 8)
    fns = [(f'g{i}', 'p' if i < n - 2 or R.random() < 0.3 else 'q') for i in range(n)]
    fns[-1] = (fns[-1][0], 'q')
    files = {'p': 'use r;\nuse q;\n', 'q': 'use r;\nuse p;\n'}
    for i, (name, me) in enumerate(fns):
        # The next function of the ring first, so that the calls are a circle over both files.
        def call(j=None):
            g = fns[(i + 1) % n if j is None else j]
            return ('' if g[1] == me else g[1] + '::') + f'{g[0]}(e, x, n - {R.randint(1, 2)})'
        b = [f'  if n <= 0 {{ return {R.choice(["r::ex(r::Lf { n: " + str(i) + " }, n)", "r::Ex { code: r::Nil, n: " + str(i) + " }", "x"] if R.random() < 0.3 else ["r::ex(r::Lf { n: " + str(i) + " }, " + str(i) + ")"])}; }}']
        if R.random() < 0.4:
            b += [f'  if e.hits == {R.randint(1, 9)} {{', f'    k = {R.choice([call(R.randrange(n)), "r::ex(r::Nil, n)"])};', '    k.n += 1;', f'    return {R.choice(["k", "r::kept(k, n)"])};', '  }']
        b.append(f'  y = {R.choice([call(), call(), "r::kept(" + call() + ", n)", "r::ex(r::Nil, n)"])};')
        for s in range(R.randint(0, 3)):
            c = R.randint(0, 5)
            if c == 0:
                b += [f'  if len(e.last) > {R.randint(0, 2)} {{', '    y = r::ex(r::Kids { ks: e.last + [y.code] }, y.n);', '    e.last = [];', '    return y;', '  }']
            elif c == 1:
                b.append(f'  if e.hits > {R.randint(1, 9)} {{ return y; }}')
            elif c == 2:
                b.append(f'  y.code = r::Kids {{ ks: [y.code, r::Lf {{ n: n }}] }};')
            elif c == 3:
                b.append(f'  if n > {R.randint(1, 3)} {{ return {call(R.randrange(n))}; }}')
            elif c == 4:
                b.append(f'  if n > {R.randint(1, 3)} {{ y = {call(R.randrange(n))}; }}')
            else:
                b += [f'  z{s} = {call(R.randrange(n))};', f'  e.hits += r::weight(z{s}.code);']
        b.append(R.choice(['  y', '  y', '  r::kept(y, n)', f'  if n > 1 {{ r::kept(y, n) }} else {{ y }}', f'  r::kept({call()}, n)', '  r::ex(y.code, y.n + 1)', f'  {call(R.randrange(n))}']))
        files[me] += f'pub fn {name}(e: r::Env, x: r::Ex, n: integer) -> r::Ex {{\n' + '\n'.join(b) + '\n}\n'
    for x in 'pq':
        open(f'{out}/lib/{x}.loft', 'w', encoding="utf-8").write(files[x])
    b = 'use r;\nuse p;\nuse q;\nfn main() {\n  e = r::Env { last: [], hits: 0 };\n  x = r::ex(r::Nil, 7);\n'
    for name, me in fns:
        b += f'  a_{name} = {me}::{name}(e, x, 4);\n  println("{{r::weight(a_{name}.code)}} {{a_{name}.n}} {{e.hits}}");\n'
    open(out + '/whole.loft', 'w', encoding="utf-8").write(b + '}\n')


def loft(binary, work, args, **env):
    e = {**os.environ, "LOFT_NO_CACHE": "1", "LOFT_C_UNITS": "1",
         "LOFT_TIMEOUT": "60", **env}
    return subprocess.run([binary, "--lib", "lib", "--native-emit", *args], cwd=work, env=e,
                          capture_output=True, text=True)


def cut(work, tag, unit):
    subprocess.run([sys.executable, UNITS, "u", tag, unit], cwd=work, check=True,
                   stdout=subprocess.DEVNULL)


def read(path):
    return open(path, encoding="utf-8").read() if os.path.exists(path) else None


def check(binary, work):
    """`ok`, `refused: …`, or the files whose lone unit differs."""
    for d in ("hdr", "u", "k"):
        os.makedirs(f"{work}/{d}")
    r = loft(binary, work, ["whole.c", "whole.loft"], LOFT_WRITE_HEADERS="hdr")
    if r.returncode or not os.path.exists(f"{work}/whole.c"):
        # A program the C backend does not carry runs interpreted, and leaves no C.
        said = r.stderr.split("\n")
        why = [l for l in said if l.startswith(("error", "internal", "loft: "))]
        return "refused: " + (why[0] if why else "no C, and no reason given")
    cut(work, "whole", "whole.c")
    with open(f"{work}/root.loft", "w", encoding="utf-8") as f:
        f.write("use per_file_unit_0;\n\nfn main() {\n}\n")
    bad = []
    for m in "pq":
        shutil.rmtree(f"{work}/held", ignore_errors=True)
        shutil.copytree(f"{work}/hdr", f"{work}/held")
        for h in os.listdir(f"{work}/held"):
            if h.startswith(m + ".hdr"):
                os.remove(f"{work}/held/{h}")
        r = loft(binary, work, ["alone.c", "root.loft"], LOFT_PLACE_OVER_PARSED="1",
                 LOFT_LONE_MEMBER="1", LOFT_HEADERS="held",
                 LOFT_UNIT_USE=f"per_file_unit_0={m}={work}/lib/{m}.loft")
        if r.returncode:
            bad.append(m + " fails alone")
            continue
        cut(work, "alone", "alone.c")
        alone = read(f"{work}/u/alone.{m}.c")
        if alone is not None:
            with open(f"{work}/k/{m}.c", "w", encoding="utf-8") as f:
                f.write(alone)
        if alone != read(f"{work}/u/whole.{m}.c"):
            bad.append(m + " differs")
    return ", ".join(bad) or "ok"


def main():
    a = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    a.add_argument("--loft", required=True)
    a.add_argument("--dir", required=True)
    a.add_argument("--shape", choices=("records", "values", "mixed", "chains"), default="records")
    a.add_argument("--open", metavar="FILE", help="seeds known to differ, one a line; the list may only shrink")
    a.add_argument("first", type=int)
    a.add_argument("last", type=int)
    o = a.parse_args()
    known = {int(l) for l in read(o.open).split()} if o.open else set()
    known &= set(range(o.first, o.last + 1))
    differ, equal = set(), set()
    count = {}
    for seed in range(o.first, o.last + 1):
        work = os.path.join(os.path.abspath(o.dir), f"{o.shape}-{seed}")
        shutil.rmtree(work, ignore_errors=True)
        os.makedirs(work)
        {"records": records, "values": values, "mixed": mixed, "chains": chains}[o.shape](seed, work)
        got = check(os.path.abspath(o.loft), work)
        kind = got if got == "ok" else "refused" if got.startswith("refused") else "differs"
        count[kind] = count.get(kind, 0) + 1
        {"ok": equal, "differs": differ}.get(kind, set()).add(seed)
        if kind != "ok" and seed not in known:
            print(f"{seed}: {got}", flush=True)
        if kind != "differs":
            shutil.rmtree(work)
    print(f"{o.shape} {o.first}..{o.last}: " + ", ".join(f"{n} {k}" for k, n in sorted(count.items())))
    cured = sorted(known & equal)
    if cured:
        print("equal now, take from the list: " + " ".join(map(str, cured)))
    return 1 if differ - known or cured else 0


if __name__ == "__main__":
    sys.exit(main())
