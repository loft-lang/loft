#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P15 — the precedence matrix: every ordered pair of binary operators as
`a op1 b op2 c`, held against the grouping `formal/grammar.md` (G-Prec) and (G-Assoc) give.

The expected value is computed HERE from the table and loft's arithmetic rules
(E-Op-IntDivMod), never from a loft run.  Operand values are searched so that the two
groupings differ wherever both are typed, so a cell cannot pass under the wrong grouping.

    prec_matrix.py list            the cells and their expected answers
    prec_matrix.py run [interp|native|w32|ship]   run, print every cell that is not ok
LOFT names the binary (default: target/debug/loft of this checkout).
"""
import itertools, os, subprocess, sys, tempfile
if sys.argv[1:2] in (["--help"], ["-h"]):
    print(__doc__ or open(__file__, encoding="utf-8").read().split("\nimport", 1)[0])
    sys.exit(0)

HERE = os.path.dirname(os.path.realpath(__file__))
LOFT = os.environ.get("LOFT", os.path.join(HERE, "../../../../../../target/debug/loft"))
LEVEL = {"||": 1, "or": 1, "&&": 2, "and": 2, "==": 3, "!=": 3, "<": 3, "<=": 3, ">": 3, ">=": 3,
         "|": 4, "^": 5, "&": 6, "<<": 7, ">>": 7, "+": 8, "-": 8, "*": 9, "/": 9, "%": 9, "**": 10}
KIND = {o: ("log" if l <= 2 else "cmp" if l == 3 else "int") for o, l in LEVEL.items()}
OPS = list(LEVEL)

def tdiv(a, b):
    q = abs(a) // abs(b)
    return q if (a < 0) == (b < 0) else -q

def ev(op, a, b):
    """One operator by loft's rules; None where the operand set must not be used."""
    if KIND[op] == "log":
        return (a or b) if op in ("||", "or") else (a and b)
    if op == "==": return a == b
    if op == "!=": return a != b
    if op == "<": return a < b
    if op == "<=": return a <= b
    if op == ">": return a > b
    if op == ">=": return a >= b
    if op == "|": return a | b
    if op == "^": return a ^ b
    if op == "&": return a & b
    if op in ("<<", ">>"):
        if not 0 <= b < 16 or a < 0: return None
        return a << b if op == "<<" else a >> b
    if op == "+": return a + b
    if op == "-": return a - b
    if op == "*": return a * b
    if op in ("/", "%"):
        if b == 0: return None
        return tdiv(a, b) if op == "/" else a - tdiv(a, b) * b
    if op == "**":
        if not 0 <= b < 8 or abs(a) > 20: return None
        return a ** b

def want(kind):           # the operand type an operator takes, the type it gives
    return {"log": ("bool", "bool"), "cmp": ("int", "bool"), "int": ("int", "int")}[kind]

def grouping(o1, o2):
    """'L', 'R' or 'refused', from the table alone."""
    if LEVEL[o2] > LEVEL[o1]: return "R"
    if LEVEL[o2] < LEVEL[o1]: return "L"
    if LEVEL[o1] == 3: return "refused"
    return "R" if o1 == "**" else "L"

def typed(o1, o2, g):
    """The leaf types of `a o1 b o2 c` under grouping g, or None when it is ill-typed."""
    (i1, r1), (i2, r2) = want(KIND[o1]), want(KIND[o2])
    if g == "L":                       # (a o1 b) o2 c
        return (i1, i1, i2) if r1 == i2 else None
    return (i1, i2, i2) if r2 == i1 else None      # a o1 (b o2 c)

def value(o1, o2, g, a, b, c):
    if g == "L":
        x = ev(o1, a, b)
        return None if x is None else ev(o2, x, c)
    x = ev(o2, b, c)
    return None if x is None else ev(o1, a, x)

INTS = [7, 3, 2, 12, 5, 1, 9, 4, 6, 10]
def cell(o1, o2):
    g = grouping(o1, o2)
    if g == "refused":
        return dict(id=f"{o1}.{o2}", expr=f"7 {o1} 3 {o2} 2", exp="refused", typed="-")
    t = typed(o1, o2, g)
    if t is None:
        return None
    other = "R" if g == "L" else "L"
    t_other = typed(o1, o2, other)
    dom = [INTS if k == "int" else [True, False] for k in t]
    pick, split = None, False
    for a, b, c in itertools.product(*dom):
        v = value(o1, o2, g, a, b, c)
        if v is None or (isinstance(v, int) and not isinstance(v, bool) and abs(v) > 10 ** 9):
            continue
        if t_other == t:               # both groupings are typed alike: they must differ
            w = value(o1, o2, other, a, b, c)
            if w is None or w == v:
                continue
            pick, split = (a, b, c, v), True
            break
        if pick is None:
            pick = (a, b, c, v)
            if t_other is None:
                break
    if pick is None:
        return None
    lit = lambda x: ("true" if x else "false") if isinstance(x, bool) else str(x)
    a, b, c, v = pick
    return dict(id=f"{o1}.{o2}", expr=f"{lit(a)} {o1} {lit(b)} {o2} {lit(c)}", exp=lit(v),
                typed="both" if split else ("one" if t_other is None else "same"))

def cells():
    out, skipped = [], 0
    for o1 in OPS:
        for o2 in OPS:
            c = cell(o1, o2)
            if c is None: skipped += 1
            else: out.append(c)
    return out, skipped

def run_loft(src, mode):
    with tempfile.TemporaryDirectory() as d:
        p = os.path.join(d, "m.loft"); open(p, "w", encoding="utf-8").write(src)
        env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="240")
        args = {"interp": ["--interpret"], "w32": ["--interpret", "--width", "32"],
                "native": ["--native"], "ship": ["--native", "--ship"]}[mode]
        if mode in ("interp", "w32"): env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
        r = subprocess.run([LOFT] + args + [p], capture_output=True, text=True, env=env, cwd=d)
        return r.returncode, r.stdout, r.stderr

def program(cs):
    body = "".join(f'  println("{c["id"]} {{{c["expr"]}}}");\n' for c in cs)
    return "fn main() {\n" + body + "}\n"

def run(mode):
    cs, skipped = cells()
    bad, n = [], 0
    ok_cells = [c for c in cs if c["exp"] != "refused"]
    by = {}
    for c in ok_cells: by.setdefault(c["id"].split(".")[0], []).append(c)
    for o1, group in by.items():
        rc, out, err = run_loft(program(group), mode)
        got = dict(l.split(" ", 1) for l in out.splitlines() if " " in l)
        if rc != 0 or len(got) != len(group):       # one cell breaks the batch: run them apart
            got = {}
            for c in group:
                rc1, out1, err1 = run_loft(program([c]), mode)
                line = [l for l in out1.splitlines() if l.startswith(c["id"] + " ")]
                got[c["id"]] = line[0].split(" ", 1)[1] if line and rc1 == 0 else \
                    "ERR " + next((l for l in err1.splitlines() if l.lower().startswith("error")), f"rc={rc1}")[:110]
        for c in group:
            n += 1
            if got.get(c["id"]) != c["exp"]:
                bad.append((c, got.get(c["id"])))
    for c in [c for c in cs if c["exp"] == "refused"]:
        n += 1
        if mode != "interp": continue                 # a parse-time refusal: one front end
        rc, out, err = run_loft(program([c]), mode)
        if rc == 0:
            bad.append((c, out.strip().split(" ", 1)[-1]))
    for c, g in bad:
        print(f"DIFF {c['id']:9} `{c['expr']}` want {c['exp']} got {g}")
    print(f"{mode}: {n} cells, {n - len(bad)} ok, {len(bad)} not; {skipped} pairs ill-typed under the table")
    return len(bad)

if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else "list"
    if cmd == "list":
        cs, skipped = cells()
        for c in cs: print(f"{c['id']:9} {c['typed']:5} {c['expr']:28} {c['exp']}")
        print(f"{len(cs)} cells; {skipped} pairs ill-typed under the table")
    else:
        sys.exit(1 if run(sys.argv[2] if len(sys.argv) > 2 else "interp") else 0)
