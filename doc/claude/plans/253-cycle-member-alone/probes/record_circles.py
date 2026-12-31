# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Circles of functions over a record: does a caller free a record it was only lent?

    LOFT=<binary> WORK=<empty directory> python3 record_circles.py [--absent] SEED COUNT [REFERENCE]

Each program runs on the interpreter with the store checks on, and on `--native`.  It is wrong when
a run fails, when a store check speaks, or when the two backends answer differently.  With a
REFERENCE binary its answers are compared too.  `--absent` makes other programs: a function may
answer nothing, its answer is taken inside a block or a loop, and a literal ends in a choice.
"""
import multiprocessing
import os
import random
import subprocess
import sys

if "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)
ABSENT = "--absent" in sys.argv
if ABSENT:
    sys.argv.remove("--absent")
LOFT, REFERENCE = os.environ["LOFT"].split(), sys.argv[3:]
SEED, COUNT = int(sys.argv[1]), int(sys.argv[2])
DIR = f"{os.environ['WORK']}/{'absent' if ABSENT else 'records'}{SEED}"
os.makedirs(DIR, exist_ok=True)
H='''enum N { Leaf { v: integer }, Span { inner: vector<N>, w: integer }, Pair { items: vector<integer>, w: integer } }
fn show(n: N) -> text { match n { Leaf { v } => "L{v}", Span { inner, w } => "S{w}({show(inner[0]!)})", Pair { items, w } => "P{items}{w}", _ => "-" } }
fn use_it(k: integer, d: integer) -> integer { if d <= 0 { return 0; } s = Pair { items: [k, 4], w: 6 }; r = CALLER(s, k, d - 1); t = Pair { items: [7, 8, 9], w: 5 }; e = "{show(s)}{show(r)}{show(t)}"; len(e) }
fn main() { for k in 0..7 {
  s = Pair { items: [k, 4], w: 6 }; r = f0(s, k, 5); t = Pair { items: [7, 8, 9], w: 5 }; r2 = f1(t, k + 1, 4);
  u = Span { inner: [Pair { items: [k], w: 1 }], w: k }; r3 = f2(u, k, 5); x = Leaf { v: 90 + k };
  println("{show(s)} {show(r)} {show(t)} {show(r2)} {show(u)} {show(r3)} {show(x)} {use_it(k, 3)}"); } }
'''
def body(r,me,n):
    o=lambda:f"f{r.choice([j for j in range(n)])}"
    st=["if k == %d { return Leaf { v: k }; }"%r.randint(0,6),"if k == %d { return p; }"%r.randint(0,6),"if k == %d { return %s(p, k + 1, d - 1); }"%(r.randint(0,6),o()),
     "if k == %d { return Pair { items: [k, d], w: 2 }; }"%r.randint(0,6),"match p { Span { inner, w } => { return Span { inner: [%s(inner[0]!, k, d - 1)], w: w }; }, _ => {} }"%o(),
     "if k == 5 && use_it(k, d - 3) > 900 { return p; }","l = Pair { items: [k], w: 9 }; m = %s(l, k, d - 1); if show(m) == \"P[2]9\" { return m; }"%o()]
    stop=r.choice(["return p;","return Leaf { v: d };","return Pair { items: [d], w: 0 };"])
    tail=r.choice(["%s(p, k, d - 1)"%o(),"%s(p, k, d - 1)"%o(),"p","if k > 3 { %s(p, k, d - 1) } else { %s(p, k, d - 1) }"%(o(),o()),"z = %s(p, k, d - 1); z"%o(),"match p { Leaf { v } => Leaf { v: v + 1 }, _ => %s(p, k, d - 1) }"%o()])
    return "fn f%d(p: N, k: integer, d: integer) -> N { if d <= 0 { %s } %s %s }"%(me,stop," ".join(r.sample(st,r.randint(0,3))),tail)


HA = H.replace(", w: integer }, Pair", ", w: integer }, Last { w: integer, kids: vector<N> }, Pair").replace(", _ =>", ", Last { w, kids } => \"K{w}({show(kids[0]!)})\", _ =>")
HA += '''struct G { n: N, k: integer }
fn lent(p: N, k: integer) -> G? { if k == 6 { return null; } G { n: p, k: k } }
'''


def absent_body(r, me, n, optional):
    """Function `me` of `n`; the ones in `optional` answer `N?`."""
    def call(arg, k="k", d="d - 1"):
        o = r.randrange(n)
        c = f"f{o}({arg}, {k}, {d})"
        return f"({c} ?? {r.choice(['p', 'Leaf { v: 40 }'])})" if o in optional else c

    def taken(arg):
        o = r.randrange(n)
        c = f"f{o}({arg}, k, d - 1)"
        q = "q = Pair { items: [8, k], w: 3 }; "
        if o in optional:
            return f"wn = {c}; if wn != null {{ {q}if show(q) != \"\" {{ return wn!; }} }}"
        return f"w = {c}; {q}if show(q) != \"\" && k != 2 {{ return w; }}"

    def last():
        return "Last { w: k, kids: %s }" % r.choice(
            ["[p]", "if k > 2 { [p] } else { [Leaf { v: k }] }", f"[{call('p')}]", "if k > 3 { [p, p] } else { [%s] }" % call("p")])

    k = lambda: r.randint(0, 6)
    st = [f"if k == {k()} {{ return p; }}", f"if k == {k()} {{ return {call('p', 'k + 1')}; }}",
          f"if k < {k()} {{ {taken('p')} }}", f"for i in 0..2 {{ if i + k == {k()} {{ {taken('p')} }} }}",
          f"if k == {k()} {{ return {last()}; }}", f"l = Leaf {{ v: k }}; if k == {k()} {{ {taken('l')} }}",
          "h = lent(p, k); if h != null && k > 3 { return %s; }" % r.choice(["h!.n", call("h!.n")])]
    if me in optional:
        st.append(f"if k == {k()} {{ return null; }}")
    stop = r.choice(["return p;", "return Leaf { v: d };", "return Last { w: d, kids: [Leaf { v: d }] };"])
    tail = r.choice([call("p"), "p", last(), f"if k > 3 {{ {call('p')} }} else {{ {last()} }}", f"z = {call('p')}; z",
                     f"g = lent(p, k) ?? G {{ n: Leaf {{ v: 41 }}, k: 1 }}; {call('g.n')}"])
    mark = "?" if me in optional else ""
    return f"fn f{me}(p: N, k: integer, d: integer) -> N{mark} {{ if d <= 0 {{ {stop} }} {' '.join(r.sample(st, r.randint(1, 3)))} {tail} }}"


def absent_program(r, n):
    optional = {j for j in range(3, n) if r.random() < 0.7}
    fns = [absent_body(r, j, n, optional) for j in range(n)]
    r.shuffle(fns)
    return HA.replace("CALLER", "f1") + "\n".join(fns) + "\n"


def one(i):
    r = random.Random(i + SEED)
    n = r.randint(3, 5)
    if ABSENT:
        text = absent_program(r, n + 1)
    else:
        fns = [body(r, j, n) for j in range(n)]
        r.shuffle(fns)
        text = H.replace("CALLER", f"f{r.randrange(n)}") + "\n".join(fns) + "\n"
    path = f"{DIR}/{i}.loft"
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(text)
    env = dict(os.environ, LOFT_NO_WARNINGS="1", LOFT_NO_CACHE="1", LOFT_TIMEOUT="30")
    run = lambda cmd, **more: subprocess.run(cmd + [path], env=dict(env, **more), capture_output=True, text=True)
    a, b = run(LOFT + ["--interpret"], LOFT_STRICT_STORES="1"), run(LOFT + ["--native"])
    said = [l for x in (a, b) for l in x.stderr.splitlines() if l.startswith("error") or "strict" in l]
    if a.returncode or b.returncode or said:
        return i, (said or ["it failed"])[0][:120]
    if a.stdout != b.stdout:
        return i, "the backends answer differently"
    if REFERENCE and run(REFERENCE + ["--interpret"]).stdout != a.stdout:
        return i, "the reference answers differently"
    return None


if __name__ == "__main__":
    with multiprocessing.get_context("fork").Pool(8) as pool:
        wrong = [x for x in pool.map(one, range(COUNT), chunksize=4) if x]
    print(f"seed {SEED}: {COUNT} programs, {len(wrong)} wrong")
    for x in wrong[:8]:
        print("  ", *x)
