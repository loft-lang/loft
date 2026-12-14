#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P15 — the operand-order matrix: one operand READS a variable and another WRITES it.

The slot matrix (scripts/slot_matrix.py) counts how often an operand runs and in which order
its effects come.  It keeps one axis constant: no operand reads what another operand writes.
This matrix varies that axis.  By `formal/operational.md` (E-Left) an operand is reduced to a
VALUE before the next one starts, so a read written BEFORE the writer answers the old
contents and a read written AFTER it the new ones — for a bare variable as for a field of it.

    kinds     integer, text, vector<integer>, a struct
    forms     call arguments, a method's receiver, a record literal, a tuple, a format
              string, a vector literal, a binary operator, a comparison
    writers   through a `&` parameter and by a block in the operand; replacing the value,
              changing a part of it, growing it
    both orders: the read first (`rw`), the writer first (`wr`)

The expected answer is the model above, written per cell; no loft run supplies it.

    order_matrix.py list
    order_matrix.py run [interp|native|w32|ship]
"""
import os, subprocess, sys, tempfile
if sys.argv[1:2] in (["--help"], ["-h"]):
    print(__doc__ or open(__file__, encoding="utf-8").read().split("\nimport", 1)[0])
    sys.exit(0)

HERE = os.path.dirname(os.path.realpath(__file__))
LOFT = os.environ.get("LOFT", os.path.join(HERE, "../../../../../../target/debug/loft"))

PRELUDE = '''struct P { a: integer, t: text }
struct HI { r: integer, w: integer }
struct HT { r: text, w: integer }
struct HV { r: vector<integer>, w: integer }
struct HP { r: P, w: integer }
fn dp(p: P) -> text { "{p.a}{p.t}" }
fn wi(x: &integer) -> integer { x += 100; 1 }
fn wt(s: &text) -> integer { s = "NEW"; 1 }
fn wta(s: &text) -> integer { s += "+"; 1 }
fn wtt(s: &text) -> text { s = "NEW"; "ret" }
fn wto(s: &text) -> text { s = "NEW"; "old" }
fn wtn(s: &text) -> text { s = "NEW"; "NEW" }
fn wve(v: &vector<integer>) -> integer { v[0] = 900; 1 }
fn wvr(v: &vector<integer>) -> integer { v = [9, 9]; 1 }
fn wva(v: &vector<integer>) -> integer { v += [4]; 1 }
fn wvv(v: &vector<integer>) -> vector<integer> { v[0] = 900; [5] }
fn wvo(v: &vector<integer>) -> vector<integer> { v[0] = 900; [1, 2, 3] }
fn wvn(v: &vector<integer>) -> vector<integer> { v[0] = 900; [900, 2, 3] }
fn wpf(p: &P) -> integer { p.a = 900; 1 }
fn wpr(p: &P) -> integer { p = P { a: 900, t: "NEW" }; 1 }
fn wpp(p: &P) -> P { p.a = 900; P { a: 5, t: "ret" } }
fn wpo(p: &P) -> P { p.a = 900; P { a: 7, t: "old" } }
fn wpn(p: &P) -> P { p.a = 900; P { a: 900, t: "old" } }
fn ci_rw(r: integer, w: integer) -> text { "{r}/{w}" }
fn ci_wr(w: integer, r: integer) -> text { "{w}/{r}" }
fn ct_rw(r: text, w: integer) -> text { "{r}/{w}" }
fn ct_wr(w: integer, r: text) -> text { "{w}/{r}" }
fn cv_rw(r: vector<integer>, w: integer) -> text { "{r}/{w}" }
fn cv_wr(w: integer, r: vector<integer>) -> text { "{w}/{r}" }
fn cp_rw(r: P, w: integer) -> text { "{dp(r)}/{w}" }
fn cp_wr(w: integer, r: P) -> text { "{w}/{dp(r)}" }
fn mi(self: integer, w: integer) -> text { "{self}/{w}" }
fn mt(self: text, w: integer) -> text { "{self}/{w}" }
fn mv(self: vector<integer>, w: integer) -> text { "{self}/{w}" }
fn mp(self: P, w: integer) -> text { "{dp(self)}/{w}" }
operator plus(self: P, other: P) -> P { P { a: self.a + other.a, t: self.t + other.t } }
'''

# kind: (init, var, digest of an expression, old, [(writer id, int writer, new)],
#        [(id, same-type writer, new, what it returns)], comparison writers (rw, wr))
D = lambda e: "{" + e + "}"
KINDS = {
    "I": dict(init="x = 7;", var="x", dig=D, old="7", h="HI", c="ci", m="mi",
              w=[("fn", "wi(x)", "107"), ("blk", "{ x += 100; 1 }", "107")],
              wk=[("fn", "wi(x)", "107", "1"), ("blk", "{ x += 100; 1 }", "107", "1")],
              binop=("x + {W}", "8", "{W} + x", "108"),
              cmp=("x < wi(x) * 50", "wi(x) * 107 == x")),
    "T": dict(init='s = "old";', var="s", dig=D, old="old", h="HT", c="ct", m="mt",
              w=[("fn-set", "wt(s)", "NEW"), ("fn-app", "wta(s)", "old+"),
                 ("blk-set", '{ s = "NEW"; 1 }', "NEW"), ("blk-app", '{ s += "+"; 1 }', "old+")],
              wk=[("fn", "wtt(s)", "NEW", "ret"), ("blk", '{ s = "NEW"; "ret" }', "NEW", "ret")],
              binop=("s + {WK}", "oldret", "{WK} + s", "retNEW"),
              cmp=("s == wto(s)", "wtn(s) == s")),
    "V": dict(init="v = [1, 2, 3];", var="v", dig=D, old="[1,2,3]", h="HV", c="cv", m="mv",
              w=[("fn-elm", "wve(v)", "[900,2,3]"), ("fn-set", "wvr(v)", "[9,9]"),
                 ("fn-app", "wva(v)", "[1,2,3,4]"), ("blk-elm", "{ v[0] = 900; 1 }", "[900,2,3]"),
                 ("blk-set", "{ v = [9, 9]; 1 }", "[9,9]"), ("blk-app", "{ v += [4]; 1 }", "[1,2,3,4]")],
              wk=[("fn", "wvv(v)", "[900,2,3]", "[5]"), ("blk", "{ v[0] = 900; [5] }", "[900,2,3]", "[5]")],
              binop=None, cmp=("v == wvo(v)", "wvn(v) == v"), share=True),
    "P": dict(init='p = P { a: 7, t: "old" };', var="p", dig=lambda e: "{dp(" + e + ")}", old="7old",
              h="HP", c="cp", m="mp",
              w=[("fn-fld", "wpf(p)", "900old"), ("fn-set", "wpr(p)", "900NEW"),
                 ("blk-fld", "{ p.a = 900; 1 }", "900old"),
                 ("blk-set", '{ p = P { a: 900, t: "NEW" }; 1 }', "900NEW")],
              wk=[("fn", "wpp(p)", "900old", "5ret"),
                  ("blk", '{ p.a = 900; P { a: 5, t: "ret" } }', "900old", "5ret")],
              binop=None, cmp=("p == wpo(p)", "wpn(p) == p"), share=True,
              extra=[("opr-rw", "fn", "q = p + wpp(p); return dp(q);", "12oldret"),
                     ("opr-wr", "fn", "q = wpp(p) + p; return dp(q);", "905retold")]),
    # a READ of a part: a scalar taken where it stands
    "PA": dict(init='p = P { a: 7, t: "old" };', var="p.a", dig=D, old="7", h="HI", c="ci", m="mi",
               w=[("fn-fld", "wpf(p)", "900"), ("fn-set", "wpr(p)", "900"),
                  ("blk-fld", "{ p.a = 900; 1 }", "900"), ("blk-set", '{ p = P { a: 900, t: "NEW" }; 1 }', "900")],
               wk=[], binop=None, cmp=("p.a < wpf(p) * 50", "wpf(p) * 900 == p.a"),
               extra=[("bin-rw", "fn", 'r = p.a + wpf(p); return "{r}";', "8"),
                      ("bin-wr", "fn", 'r = wpf(p) + p.a; return "{r}";', "901")]),
    "VE": dict(init="v = [1, 2, 3];", var="v[0]", dig=D, old="1", h="HI", c="ci", m="mi",
               w=[("fn-elm", "wve(v)", "900"), ("fn-set", "wvr(v)", "9"),
                  ("blk-elm", "{ v[0] = 900; 1 }", "900"), ("blk-set", "{ v = [9, 9]; 1 }", "9")],
               wk=[], binop=None, cmp=("v[0] < wve(v) * 50", "wve(v) * 900 == v[0]"),
               extra=[("bin-rw", "fn", 'r = v[0] + wve(v); return "{r}";', "2"),
                      ("bin-wr", "fn", 'r = wve(v) + v[0]; return "{r}";', "901")]),
    "VL": dict(init="v = [1, 2, 3];", var="len(v)", dig=D, old="3", h="HI", c="ci", m="mi",
               w=[("fn-app", "wva(v)", "4"), ("fn-set", "wvr(v)", "2"),
                  ("blk-app", "{ v += [4]; 1 }", "4"), ("blk-set", "{ v = [9, 9]; 1 }", "2")],
               wk=[], binop=None, cmp=("len(v) < wva(v) * 4", "wva(v) * 4 == len(v)"),
               extra=[("bin-rw", "fn", 'r = len(v) + wva(v); return "{r}";', "4"),
                      ("bin-wr", "fn", 'r = wva(v) + len(v); return "{r}";', "5")]),
    "TL": dict(init='s = "old";', var="len(s)", dig=D, old="3", h="HI", c="ci", m="mi",
               w=[("fn-app", "wta(s)", "4"), ("blk-app", '{ s += "+"; 1 }', "4")],
               wk=[], binop=None, cmp=("len(s) < wta(s) * 4", "wta(s) * 4 == len(s)"),
               extra=[("bin-rw", "fn", 'r = len(s) + wta(s); return "{r}";', "4"),
                      ("bin-wr", "fn", 'r = wta(s) + len(s); return "{r}";', "5")]),
    # a READ through a link: the link is followed where the operand stands
    "LI": dict(init="x = 7; r = &x;", var="r", dig=D, old="7", h="HI", c="ci", m="mi",
               w=[("fn", "wi(x)", "107"), ("fn-lnk", "wi(r)", "107"), ("blk", "{ x += 100; 1 }", "107")],
               wk=[], binop=None, cmp=("r < wi(x) * 50", "wi(x) * 107 == r"),
               extra=[("bin-rw", "fn", 'q = r + wi(x); return "{q}";', "8"),
                      ("bin-wr", "fn", 'q = wi(x) + r; return "{q}";', "108"),
                      ("call-rw", "own", "return ci_rw(x, wi(r));", "7/1"),
                      ("call-wr", "own", "return ci_wr(wi(r), x);", "1/107")]),
    "LT": dict(init='s = "old"; r = &s;', var="r", dig=D, old="old", h="HT", c="ct", m="mt",
               w=[("fn-set", "wt(s)", "NEW"), ("fn-app", "wta(s)", "old+"), ("fn-lnk", "wt(r)", "NEW"),
                  ("blk-set", '{ s = "NEW"; 1 }', "NEW")],
               wk=[], binop=None, cmp=("r == wto(s)", "wtn(s) == r"),
               extra=[("bin-rw", "fn", 'q = r + wtt(s); return "{q}";', "oldret"),
                      ("bin-wr", "fn", 'q = wtt(s) + r; return "{q}";', "retNEW")]),
}

def cells():
    out = []
    def add(kind, form, wid, body, exp):
        out.append(dict(id=f"{kind}.{form}.{wid}", kind=kind, body=KINDS[kind]["init"] + " " + body, exp=exp))
    for kind, k in KINDS.items():
        X, dig, o = k["var"], k["dig"], k["old"]
        for wid, W, n in k["w"]:
            # (F-ParamHeap): a struct or vector PARAMETER shares the caller's store, so what a
            # later argument writes is seen through it; every other kind is its value here.
            seen = n if k.get("share") else o
            add(kind, "call-rw", wid, f"return {k['c']}_rw({X}, {W});", f"{seen}/1")
            add(kind, "call-wr", wid, f"return {k['c']}_wr({W}, {X});", f"1/{n}")
            add(kind, "meth-rw", wid, f"return {X}.{k['m']}({W});", f"{seen}/1")
            add(kind, "rec-rw", wid, f"h = {k['h']} {{ r: {X}, w: {W} }}; return \"{dig('h.r')}/{{h.w}}\";", f"{o}/1")
            add(kind, "rec-wr", wid, f"h = {k['h']} {{ w: {W}, r: {X} }}; return \"{{h.w}}/{dig('h.r')}\";", f"1/{n}")
            add(kind, "tup-rw", wid, f"t = ({X}, {W}); return \"{dig('t.0')}/{{t.1}}\";", f"{o}/1")
            add(kind, "tup-wr", wid, f"t = ({W}, {X}); return \"{{t.0}}/{dig('t.1')}\";", f"1/{n}")
            if not W.startswith("{"):       # `{{` in a format string is the escaped brace
                add(kind, "fmt-rw", wid, f"return \"{dig(X)}/{{{W}}}\";", f"{o}/1")
                add(kind, "fmt-wr", wid, f"return \"{{{W}}}/{dig(X)}\";", f"1/{n}")
        for wid, WK, n, ret in k["wk"]:
            add(kind, "vec-rw", wid, f"l = [{X}, {WK}]; return \"{dig('l[0]')}/{dig('l[1]')}\";", f"{o}/{ret}")
            add(kind, "vec-wr", wid, f"l = [{WK}, {X}]; return \"{dig('l[0]')}/{dig('l[1]')}\";", f"{ret}/{n}")
            if k["binop"]:
                rw, erw, wr, ewr = k["binop"]
                key = "{WK}" if "{WK}" in rw else "{W}"
                add(kind, "bin-rw", wid, f"r = {rw.replace(key, WK)}; return \"{{r}}\";", erw)
                add(kind, "bin-wr", wid, f"r = {wr.replace(key, WK)}; return \"{{r}}\";", ewr)
        add(kind, "cmp-rw", "fn", f"c = {k['cmp'][0]}; return \"{{c}}\";", "true")
        add(kind, "cmp-wr", "fn", f"c = {k['cmp'][1]}; return \"{{c}}\";", "true")
        for form, wid, body, exp in k.get("extra", []):
            add(kind, form, wid, body, exp)
    return out

def run_loft(src, mode):
    with tempfile.TemporaryDirectory() as d:
        p = os.path.join(d, "m.loft"); open(p, "w", encoding="utf-8").write(src)
        env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="240")
        args = {"interp": ["--interpret"], "w32": ["--interpret", "--width", "32"],
                "native": ["--native"], "ship": ["--native", "--ship"]}[mode]
        if mode in ("interp", "w32"): env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
        try:
            r = subprocess.run([LOFT] + args + [p], capture_output=True, text=True, env=env, cwd=d, timeout=300)
        except subprocess.TimeoutExpired:
            return 124, "", "error: timeout"
        return r.returncode, r.stdout, r.stderr

def program(cs):
    fns = "".join(f"fn c{i}() -> text {{ {c['body']} }}\n" for i, c in enumerate(cs))
    main = "".join(f'  println("{c["id"]} {{c{i}()}}");\n' for i, c in enumerate(cs))
    return PRELUDE + fns + "fn main() {\n" + main + "}\n"

def first_error(err, rc):
    lines = [l for l in err.splitlines() if l.lower().startswith("error") or "panicked" in l or "double free" in l.lower()]
    return (lines[0] if lines else f"rc={rc}")[:120]

def run(mode, only=None):
    cs = [c for c in cells() if only is None or only in c["id"]]
    bad = []
    by = {}
    for c in cs: by.setdefault(c["kind"], []).append(c)
    for kind, group in by.items():
        rc, out, err = run_loft(program(group), mode)
        got = dict(l.split(" ", 1) for l in out.splitlines() if " " in l)
        if rc != 0 or len(got) != len(group):
            got = {}
            for c in group:
                rc1, out1, err1 = run_loft(program([c]), mode)
                line = [l for l in out1.splitlines() if l.startswith(c["id"] + " ")]
                got[c["id"]] = line[0].split(" ", 1)[1] if line and rc1 == 0 else "ERR " + first_error(err1, rc1)
        for c in group:
            if got.get(c["id"]) != c["exp"]:
                bad.append((c, got.get(c["id"])))
    for c, g in bad:
        print(f"DIFF {c['id']:22} want {c['exp']:14} got {g}")
    print(f"{mode}: {len(cs)} cells, {len(cs) - len(bad)} ok, {len(bad)} not")
    return len(bad)

if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else "list"
    if cmd == "list":
        for c in cells(): print(f"{c['id']:22} {c['exp']:14} {c['body']}")
        print(len(cells()), "cells")
    else:
        sys.exit(1 if run(sys.argv[2] if len(sys.argv) > 2 else "interp", sys.argv[3] if len(sys.argv) > 3 else None) else 0)
