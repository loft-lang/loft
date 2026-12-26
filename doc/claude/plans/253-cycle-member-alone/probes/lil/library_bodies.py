#!/usr/bin/env python3
"""A library's stored bodies, read by a program that numbers its functions and types otherwise.

    library_bodies.py LOFT [NAME ...] [--jobs N] [--shift K]

Each body is written twice: in a generic, and in a function with a `&text` parameter, whose body a
caller copies.  A program builds it, then again with a library declared before it (`--shift`
functions and a struct move every number), then after an edit of the library, then interpreted, and
last as at first.  Each answer is held against one worked out by hand.

A row says WRONG for an answer that differs without a word, and `loud` for a build that fails.
LOFT must build per file: one that does not is refused (VOID), as nothing here would test it.
For the self-hosted compiler that is the executable of `selfhost/front/loft.loft`, with
LOFT_SELF_EXE, LOFT_LIL_STD_STORE and LOFT_RUNTIME_DIR set, and not the script
`lil_check.py --build-tool cli` writes.
"""

import argparse
import concurrent.futures
import os
import shutil
import subprocess
import sys
import tempfile

HEAD = '''struct P { v: integer }
pub struct G<T> { g: T }
fn a1(n: integer) -> integer { n + 100 }
fn num(n: integer) -> integer { n * 3 }
fn a2(n: integer) -> integer { n + 700 }
fn ap(f: fn(integer) -> integer, n: integer) -> integer { f(n) }
fn pick(b: boolean) -> fn(integer) -> integer { if b { a1 } else { num } }
const TAB = [5, 6, 7];
struct Pk { a: integer, b: text }
enum Sh { Ci { r: integer }, Sq { w: integer } }
struct Dr { z: integer }
operator drop(self: Dr) { println("drop {self.z}"); }
struct Hk { m: hash<Pk[b]> }
fn gens(n: integer) -> iterator<integer> { for i in 0..n { yield i; } }
fn mayb(n: integer) -> Pk? { if n > 2 { Pk { a: 3, b: "z" } } else { null } }
struct H { f: fn(integer) -> integer }
fn show(x: integer) -> integer { x + 1 }
fn show(x: text) -> integer { len(x) }
fn show<T: Printable>(x: T) -> integer { 40 + len("{x}") }
pub enum Co { Red, Blue }
enum Tw { Up { u: integer }, Sq { t: integer, w: integer } }
'''

# name: (body, what it answers for n = 4)
BODIES = {
    'ctab': ('TAB[1] + n', 10),
    'hook': ('{ d = Dr { z: n }; d.z = 7; } n', 'drop 7 4'),
    'vv': ('v = [[P { v: n }]]; v[0][0].v', 4),
    'vtup': ('v = [(P { v: n }, "a")]; v[0].0.v', 4),
    'vopt': ('v: vector<P?> = [null, P { v: n }]; if v[1] == null { 0 } else { len(v) + 2 }', 4),
    'sorted': ('s: sorted<Pk[b]> = [Pk { a: n, b: "k" }]; t = 0; for e in s { t += e.a; } t', 4),
    'index': ('s: index<Pk[b]> = [Pk { a: n, b: "k" }]; t = 0; for e in s { t += e.a; } t', 4),
    'vkey': ('s: vector<Hk> = [Hk { m: [Pk { a: n, b: "k" }] }]; s[0].m["k"]!.a', 4),
    'ven': ('v: vector<Sh> = [Sq { w: n }]; len(v) + 3', 4),
    'dots': ('v: vector<Sh> = [Sq { w: 1 }]; t: vector<Tw> = [Sq { t: n, w: 2 }]; k = match t[0] { Sq { t: a, w } => a + w, _ => 0 }; k - len(v) - 1', 4),
    'vsm': ('v: vector<u8> = [7]; w: vector<Co> = [Red, Blue]; len(v) + len(w) + 1', 4),
    'capv': ('v = [n]; f = fn(k: integer) -> integer { len(v) + k }; f(3)', 4),
    'sortv': ('v = [9, n]; sort(v); v[0]', 4),
    'comp': ('v = [for i in 0..n { P { v: i } }]; v[3].v + 1', 4),
    'json': ('"{P { v: n }}".len() as integer', 5),
    'parse': ('p = P.parse("{{v:4}}"); p.v', 4),
    'coro': ('t = 0; for g in gens(n) { t += g; } t - 2', 4),
    'fold': ('t = 0; for i in 0..n { if i == 2 { continue; } t += i; } t', 4),
    'optr': ('w = mayb(n); if w == null { 0 } else { w!.a + 1 }', 4),
    'gdrop': ('{ g = G { g: Dr { z: 7 } }; g.g.z = 7; } n', 'drop 7 4'),
    'gnest': ('g = G { g: G { g: n } }; g.g.g', 4),
    'capg': ('g = G { g: [n] }; f = fn(k: integer) -> integer { len(g.g) + k }; f(3)', 4),
    'vdrop': ('{ v = [Dr { z: 7 }]; v[0].z = 7; } n', 'drop 7 4'),
    'tdrop': ('{ v = (Dr { z: 7 }, 1); v.1 = 2; } n', 'drop 7 4'),
    'data': ('c = Sq { w: n }; match c { Ci { r } => r, Sq { w } => w * 2 }', 8),
    'keyed': ('h: hash<Pk[b]> = [Pk { a: n, b: "k" }]; h["k"]!.a', 4),
    'text': ('len("abc{n}")', 4),
    'lamcap': ('c = n + 1; f = fn(k: integer) -> integer { num(k) + c }; f(n)', 17),
    'local': ('f = num; f(n)', 12),
    'arg': ('ap(num, n)', 12),
    'field': ('h = H { f: num }; h.f(n)', 12),
    'vec': ('v = [num, a2]; v[0](n)', 12),
    'if': ('f = if n > 100 { a1 } else { num }; f(n)', 12),
    'tuple': ('t = (num, 1); t.0(n)', 12),
    'map': ('s = 0; for k in map([n], num) { s += k; } s', 12),
    'ret': ('pick(false)(n)', 12),
    'call': ('num(n)', 12),
    'rec': ('p = P { v: n }; p.v', 4),
    'recs': ('p = [P { v: n }, P { v: 9 }]; p[1].v + len(p)', 11),
    'enum': ('c = Blue; if c == Blue { n } else { 0 }', 4),
    'lit': ('f = num; v = 938; w = 939; f(n) + v - w', 11),
    'lam': ('f = fn(k: integer) -> integer { num(k) }; f(n)', 12),
    'reduce': ('reduce([1, n], 0, fn(a: integer, b: integer) -> integer { a + num(b) })', 15),
    'par': ('s = 0; for i in [n, 1] par(r = num(i), 2) { s += r; } s', 15),
    'coal': ('f: fn(integer) -> integer = a1; f = num; f(n)', 12),
    'match': ('f = match n { 1 => a1, _ => num }; f(n)', 12),
}

# Bodies that read the type variable; a pair is the answer for an integer and for a struct.
GENERIC = {
    'tname': ('len(type_name(x)) + n', (11, 6)),
    'size': ('sizeof(T) + n', (12, 12)),
    'tyof': ('len(type_of(x).name) + n', (11, 6)),
    'opt': ('y: T? = x; if y == null { 0 } else { n }', 4),
    'defT': ('v: vector<T> = [x]; v += [x]; len(v) + n', 6),
    'over': ('show(x) + n', 8),
    'gen': ('g = G { g: x }; y = g.g; show(y) + n', 8),
    'fmt': ('len("{x}{x}") + n', 6),
    'vecT': ('v = [x, x]; len(v) + show(v[0]) + n', 10),
}

PAIRS = ("tname", "size", "tyof", "opt", "defT")
HEADER = "struct M { a: text }\nstruct Mn { z: integer }\n"


def write(d, name, text):
    with open(os.path.join(d, name), "w", encoding="utf-8") as f:
        f.write(text)


def run(loft, d, mode):
    env = {**os.environ, "LOFT_TIMEOUT": "60", "PWD": d}
    r = subprocess.run([loft, mode, "--lib", "lib", "main.loft"], cwd=d, env=env,
                       capture_output=True, text=True, encoding="utf-8")
    if r.returncode == 0:
        return " ".join(r.stdout.split())
    return "rc%d %s" % (r.returncode, [x for x in r.stderr.split("\n") if x.strip()][:2])


def one(loft, shape, name, body, want, shift):
    """The row of one body, or None where every answer is right."""
    d = tempfile.mkdtemp(prefix="library-bodies-")
    try:
        os.makedirs(os.path.join(d, "lib"))
        moved = "".join("pub fn e%d(n: integer) -> integer { n }\n" % i for i in range(shift))
        write(d, "lib/b.loft", moved + "pub struct Bs { z: text }\n"
              "pub fn b1(n: integer) -> integer { n }\n"
              "fn show(x: integer) -> integer { x + 5000 }\nfn show(x: text) -> integer { 6000 }\n")
        if shape == "generic":
            lib = HEAD + "pub fn two<T: Printable>(x: T, n: integer) -> integer { %s }\n" % body
            call = 'println("{q::two(3, 4)}");'
            if name in PAIRS:
                call += ' println("{q::two(Mn { z: 1 }, 4)}");'
                want = " ".join(map(str, want if isinstance(want, tuple) else (want, want)))
            want = str(want)
        else:
            lib = HEAD + 'pub fn two(o: &text, n: integer) { r = { %s }; o += "{r}"; }\n' % body
            call = 'm = M { a: "s" }; q::two(m.a, 4); println(m.a);'
            want = "drop 7 s4" if str(want).startswith("drop") else "s%s" % want
        write(d, "lib/q.loft", lib)
        alone = "use q;\n" + HEADER + "fn main() { %s }\n" % call
        after = "use b;\nuse q;\n" + HEADER + 'fn main() { %s println("{b::b1(1)}"); }\n' % call
        write(d, "main.loft", alone)
        got = [run(loft, d, "--native")]
        if not os.path.isdir(os.path.join(d, ".loft", "per-file")):
            return "VOID"
        write(d, "main.loft", after)
        got.append(run(loft, d, "--native"))
        write(d, "lib/q.loft", lib + "// x\n")
        got += [run(loft, d, "--native"), run(loft, d, "--interpret")]
        write(d, "main.loft", alone)
        got.append(run(loft, d, "--native"))
    finally:
        shutil.rmtree(d, ignore_errors=True)
    right = [want, want + " 1", want + " 1", want + " 1", want]
    off = [i for i in range(5) if got[i] != right[i]]
    if not off:
        return None
    silent = any(not got[i].startswith("rc") for i in off)
    return "%s %s %s at %s: %s, not %s" % (
        "WRONG" if silent else "loud", shape, name, off, got[off[0]][:160], right[off[0]])


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    ap.add_argument("loft")
    ap.add_argument("names", nargs="*")
    ap.add_argument("--jobs", type=int, default=8)
    ap.add_argument("--shift", type=int, default=1)
    o = ap.parse_args()
    loft = os.path.abspath(o.loft)
    rows = [(s, n, b, w) for s in ("generic", "reftext")
            for n, (b, w) in {**BODIES, **(GENERIC if s == "generic" else {})}.items()
            if not o.names or n in o.names]
    with concurrent.futures.ThreadPoolExecutor(o.jobs) as pool:
        found = [r for r in pool.map(lambda r: one(loft, *r, o.shift), rows) if r]
    if "VOID" in found:
        sys.exit("VOID: %s does not build per file, so nothing was tested" % loft)
    print("\n".join(found + ["%d of %d bodies right" % (len(rows) - len(found), len(rows))]))
    sys.exit(1 if found else 0)


if __name__ == "__main__":
    main()
