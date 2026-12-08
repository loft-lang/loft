#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P5 — every form of expression in every operand position of a program's operator.

scripts/slot_matrix.py crosses the BUILT-IN operators with the forms of expression; a
program's own operator is `decl:` in its outside table and gets no cell.  This generates
that crossing: four kinds of operand type (a plain struct, a value struct, a struct with
a text field, an enum with fields), SLOTS (the operand positions of the forms) and FILLERS (the forms of
expression that give the operand).  Every filler gives the same value as the plain
variable `a`, so a slot has one answer; each filler bumps a counter once per helper it
calls, and writes `S` into a log, so a cell also says how OFTEN and WHEN its operand ran.

A cell is right when it prints `<answer> <calls> <log>` as computed HERE — the operators
are modelled in Python below, not read from a run — and, on the interpreter, when the
store checks stay silent.

  operand_matrix.py [--mode interp|w32|native|ship|html] [--kind plain|value|heap|enum] [--slot ID] [--jobs N]
  operand_matrix.py --show KIND SLOT        # print one generated program
"""
import argparse
import concurrent.futures
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
LOFT = os.environ.get("LOFT", os.path.join(HERE, "../../../../../../../target/debug/loft"))

KINDS = {
    "plain": ("struct T { x: integer, y: integer }", False),
    "value": ("value struct T { x: integer, y: integer }", False),
    "heap": ("struct T { x: integer, y: integer, tag: text }", True),
    "enum": ("enum T { Pt { x: integer, y: integer }, Nil }", False),
}


def lit(x, y, tag, kind):
    if kind == "enum":
        return f"Pt {{ x: {x}, y: {y} }}"
    if kind == "heap":
        return f'T {{ x: {x}, y: {y}, tag: "{tag}" }}'
    return f"T {{ x: {x}, y: {y} }}"


def world(kind):
    decl, heap = KINDS[kind]
    L = lambda x, y, tag: lit(x, y, tag, kind)
    if kind == "enum":
        get = ("fn gx(v: T) -> integer { match v { Pt { x, y } => x + y - y, Nil => 0 } }\n"
               "fn gy(v: T) -> integer { match v { Pt { x, y } => y + x - x, Nil => 0 } }\n")
    else:
        get = "fn gx(v: T) -> integer { v.x }\nfn gy(v: T) -> integer { v.y }\n"
    tg = (lambda e: e) if heap else (lambda e: '""')
    mkr = lambda x, y, tag: (f'T {{ x: {x}, y: {y}, tag: {tag} }}' if heap else L(x, y, ""))
    return f"""{decl}
{get}struct Score {{ n: integer }}
struct Ctr {{ calls: integer = 0, log: text = "" }}
struct Inner {{ one: T }}
struct Hold {{ vs: vector<T>, one: T, inn: Inner, n: integer }}
operator plus(self: T, o: T) -> T {{ {mkr('gx(self) + gx(o)', 'gy(self) + gy(o)', 'self.tag + o.tag')} }}
operator minus(self: T, o: T) -> T {{ {mkr('gx(self) - gx(o)', 'gy(self) - gy(o)', 'self.tag')} }}
operator times(self: T, k: integer) -> T {{ {mkr('gx(self) * k', 'gy(self) * k', 'self.tag')} }}
operator negate(self: T) -> T {{ {mkr('0 - gx(self)', '0 - gy(self)', 'self.tag')} }}
operator compare(self: T, o: T) -> Ordering {{ if gx(self) != gx(o) {{ gx(self) <=> gx(o) }} else {{ gy(self) <=> gy(o) }} }}
operator to_score(self: T) -> Score {{ Score {{ n: gx(self) * 100 + gy(self) }} }}
operator to_text(self: T) -> text {{ "<{{gx(self)}},{{gy(self)}}>" }}
fn bump(c: Ctr) {{ c.calls += 1; c.log += "S"; }}
fn at(c: Ctr, i: integer) -> integer {{ bump(c); i }}
fn yes(c: Ctr, b: boolean) -> boolean {{ bump(c); b }}
fn mk(c: Ctr) -> T {{ bump(c); {L(1, 2, 'm')} }}
fn same(c: Ctr, v: T) -> T {{ bump(c); v }}
fn held(c: Ctr, h: Hold) -> Hold {{ bump(c); h }}
fn pair(c: Ctr) -> (T, integer) {{ bump(c); ({L(1, 2, 'm')}, 7) }}
fn twin(self: T) -> T {{ {L('gx(self)', 'gy(self)', 'm')} }}
fn ob(c: Ctr) -> T {{ c.log += "b"; {L(10, 20, 'n')} }}
fn oj(c: Ctr) -> integer {{ c.log += "j"; 3 }}
fn sc(r: T) -> integer {{ gx(r) * 100 + gy(r){' + 10000 * len(r.tag)' if heap else ''} }}
fn total(r: T) -> integer {{ sc(r) }}
fn world() -> Hold {{
  Hold {{ vs: [{L(1, 2, 'm')}, {L(5, 6, 'k')}], one: {L(1, 2, 'm')},
         inn: Inner {{ one: {L(1, 2, 'm')} }}, n: 1 }}
}}
"""


# id, expression, bumps.  `<Z>` is the zero of the type (a literal), `<A>` the plain value.
FILLERS = [
    ("var", "a", 0),
    ("call", "mk(c)", 1),
    ("same", "same(c, a)", 1),
    ("field", "held(c, h).one", 1),
    ("field2", "held(c, h).inn.one", 1),
    ("elem", "h.vs[at(c, 0)]", 1),
    ("elem-neg", "h.vs[at(c, -2)]", 1),
    ("literal", "<LIT>", 1),
    ("if", "if yes(c, true) { a } else { b }", 1),
    ("match", "match at(c, 2) { 2 => a, _ => b }", 1),
    ("block", "{ bump(c); a }", 1),
    ("coal", "(h.vs[at(c, 9)] ?? a)", 1),
    ("method", "mk(c).twin()", 1),
    ("tuple", "pair(c).0", 1),
    ("update", "T { y: 2, ..mk(c) }", 1),
    ("op", "(mk(c) + <Z>)", 1),
    ("neg-neg", "(- -mk(c))", 1),
    ("paren", "(same(c, a))", 1),
]

# id, statement(s) around <S>, the log's letters around S, the model of the answer.
# a = (1, 2, "m"), b = (10, 20, "n"), j = 3.
A = (1, 2, "m")
B = (10, 20, "n")


def m_plus(p, q):
    return (p[0] + q[0], p[1] + q[1], p[2] + q[2])


def m_minus(p, q):
    return (p[0] - q[0], p[1] - q[1], p[2])


def m_times(p, k):
    return (p[0] * k, p[1] * k, p[2])


def m_neg(p):
    return (-p[0], -p[1], p[2])


def m_sc(p, heap):
    return p[0] * 100 + p[1] + (10000 * len(p[2]) if heap else 0)


def m_lt(p, q):
    return (p[0], p[1]) < (q[0], q[1])


SLOTS = [
    ("plus-left", "r = <S> + ob(c); s = sc(r);", "Sb", lambda h: m_sc(m_plus(A, B), h)),
    ("plus-right", "r = ob(c) + <S>; s = sc(r);", "bS", lambda h: m_sc(m_plus(B, A), h)),
    ("minus-left", "r = <S> - ob(c); s = sc(r);", "Sb", lambda h: m_sc(m_minus(A, B), h)),
    ("minus-right", "r = ob(c) - <S>; s = sc(r);", "bS", lambda h: m_sc(m_minus(B, A), h)),
    ("times-left", "r = <S> * oj(c); s = sc(r);", "Sj", lambda h: m_sc(m_times(A, 3), h)),
    ("negate", "r = -<S>; s = sc(r);", "S", lambda h: m_sc(m_neg(A), h)),
    ("lt-left", "if <S> < ob(c) { s = 1; } else { s = 2; }", "Sb", lambda h: 1 if m_lt(A, B) else 2),
    ("ge-right", "if ob(c) >= <S> { s = 1; } else { s = 2; }", "bS", lambda h: 1 if not m_lt(B, A) else 2),
    ("cmp3", "if (<S> <=> ob(c)) == Less { s = 1; } else { s = 2; }", "Sb", lambda h: 1),
    ("eq", "if <S> == a { s = 1; } else { s = 2; }", "S", lambda h: 1),
    ("as", "s = (<S> as Score).n;", "S", lambda h: 102),
    ("hole", 'o = "{<S>}"; s = len(o);', "S", lambda h: len("<1,2>")),
    ("compound-rhs", "acc = ob(c); acc += <S>; s = sc(acc);", "bS", lambda h: m_sc(m_plus(B, A), h)),
    ("compound-field", "h.one -= <S>; s = sc(h.one) + 7;", "S", lambda h: m_sc(m_minus(A, A), h) + 7),
    ("compound-elem", "h.vs[1] += <S>; s = sc(h.vs[1]);", "S", lambda h: m_sc(m_plus((5, 6, "k"), A), h)),
    ("chain", "r = ob(c) + <S> + ob(c); s = sc(r);", "bSb", lambda h: m_sc(m_plus(m_plus(B, A), B), h)),
    ("mixed", "r = ob(c) - <S> * oj(c); s = sc(r);", "bSj", lambda h: m_sc(m_minus(B, m_times(A, 3)), h)),
    ("argument", "s = total(<S> + ob(c));", "Sb", lambda h: m_sc(m_plus(A, B), h)),
    ("both", "r = <S> + <S2>; s = sc(r);", "SS", lambda h: m_sc(m_plus(A, A), h)),
    ("condition", "n = 0; while <S> < ob(c) and n < 2 { n += 1; } s = n;", "SbSbSb", lambda h: 2),
]


def cell_fn(name, kind, slot, filler):
    sid, stmt, _, _ = slot
    fid, expr, _ = filler
    expr = expr.replace("<LIT>", lit("at(c, 1)", 2, "m", kind)).replace("<Z>", lit(0, 0, "", kind))
    if sid == "hole" and expr.startswith("{"):
        expr = f"({expr})"          # `{{` in a format text is a brace, not a block
    body = stmt.replace("<S2>", expr).replace("<S>", expr)
    return f"""fn {name}() -> text {{
  h = world(); c = Ctr {{}};
  a = {lit(1, 2, 'm', kind)}; b = {lit(10, 20, 'n', kind)};
  s = 0;
  {body}
  if gx(a) != 1 or gx(b) != 10 {{ s = -999; }}
  "{{s}} {{c.calls}} {{c.log}}"
}}
"""


def expect(kind, slot, filler):
    _, heap = KINDS[kind]
    sid, stmt, log, model = slot
    bumps = filler[2]
    n = stmt.count("<S>") + stmt.count("<S2>")
    reps = log.count("S")
    # `condition` runs its operand three times; every other slot once per `<S>`.
    calls = bumps * reps
    return f"{model(heap)} {calls} {log.replace('S', 'S' * bumps)}"


def fillers_of(kind):
    """An update's base must be the variant's own type: no cell for the enum kind."""
    return [f for f in FILLERS if not (kind == "enum" and f[0] == "update")]


def program(kind, slot, fillers):
    src = world(kind)
    names = []
    for f in fillers:
        name = "c_" + re.sub(r"\W", "_", f[0])
        names.append((name, f))
        src += cell_fn(name, kind, slot, f)
    src += "fn main() {\n"
    for name, f in names:
        src += f'  println("{f[0]}: {{{name}()}}");\n'
    src += "}\n"
    return src


def run(src, mode):
    with tempfile.TemporaryDirectory() as t:
        p = os.path.join(t, "cell.loft")
        with open(p, "w", encoding="utf-8") as fh:
            fh.write(src)
        env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="300")
        strict = dict(LOFT_STRICT_STORES="1", LOFT_POISON="1")
        cmd = {"interp": [LOFT, "--interpret", p], "w32": [LOFT, "--interpret", "--width", "32", p],
               "native": [LOFT, "--native", p], "ship": [LOFT, "--native", "--ship", p],
               "html": [LOFT, "--html", "page.html", p]}[mode]
        if mode in ("interp", "w32"):
            env.update(strict)
        try:
            r = subprocess.run(cmd, cwd=t, env=env, capture_output=True, text=True, timeout=360)
            if mode != "html":
                return r.returncode, r.stdout, r.stderr
            page = next((q for q in (os.path.join(t, "page.html"), os.path.join(t, ".loft/page.html"))
                         if os.path.exists(q)), None)
            if page is None:
                return r.returncode or 1, "", r.stderr
            node = subprocess.run(["node", os.path.join(HERE, "../../p3-field-links/html_run.js"), page],
                                  cwd=t, capture_output=True, text=True, timeout=120)
            return node.returncode, node.stdout, node.stderr
        except subprocess.TimeoutExpired:
            return 124, "", "timeout"


def first_note(err):
    for line in err.splitlines():
        if re.match(r"(error|Error|warning)|.*panicked|.*NEVER FREED|.*does not carry", line):
            return line.strip()[:230]
    return (err.strip().splitlines() or [""])[0][:230]


def one(kind, slot, mode):
    """Every filler of one slot: together first, one by one when the program is refused."""
    out = []
    FILL = fillers_of(kind)
    rc, so, se = run(program(kind, slot, FILL), mode)
    got = dict(l.split(": ", 1) for l in so.splitlines() if ": " in l)
    if rc == 0 and len(got) == len(FILL):
        for f in FILL:
            out.append((kind, slot[0], f[0], got[f[0]], expect(kind, slot, f), ""))
        return out
    for f in FILL:
        rc, so, se = run(program(kind, slot, [f]), mode)
        got = dict(l.split(": ", 1) for l in so.splitlines() if ": " in l)
        note = "" if rc == 0 else f"rc={rc} {first_note(se)}"
        out.append((kind, slot[0], f[0], got.get(f[0], "-"), expect(kind, slot, f), note))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mode", default="interp")
    ap.add_argument("--kind")
    ap.add_argument("--slot")
    ap.add_argument("--jobs", type=int, default=3)
    ap.add_argument("--show", nargs=2)
    ap.add_argument("--all", action="store_true", help="print the right cells too")
    a = ap.parse_args()
    if a.show:
        slot = next(s for s in SLOTS if s[0] == a.show[1])
        print(program(a.show[0], slot, fillers_of(a.show[0])))
        return
    jobs = [(k, s) for k in KINDS for s in SLOTS
            if (not a.kind or k == a.kind) and (not a.slot or s[0] == a.slot)]
    right = wrong = 0
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as ex:
        for rows in ex.map(lambda j: one(j[0], j[1], a.mode), jobs):
            for kind, sid, fid, got, exp, note in rows:
                ok = got == exp and not note
                right += ok
                wrong += not ok
                if a.all or not ok:
                    print(f"{'ok  ' if ok else 'DIFF'} {kind:5} {sid:14} {fid:9} got[{got}] exp[{exp}] {note}")
            sys.stdout.flush()
    print(f"operand_matrix {a.mode}: {right} right, {wrong} not, of {right + wrong}")


if __name__ == "__main__":
    main()
