#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P17 — what a capture is: every kind of captured value x every order of
reads and writes on the two sides of a closure.

  capture_matrix.py run [--native] [--kind K] [--scene S]   run the cells, print each answer
  capture_matrix.py show KIND SCENE                         print one cell's program

A cell prints what the closure answers and what the outer name holds afterwards, and
which of three candidate rules that answer fits (`models`): A one variable, B taken
at the build when only read and a link when the closure writes it, C the formal
chapter as written.  B is the rule (P17-R1); the last line counts the cells as ruled.
LOFT names the binary.
"""
import os
import subprocess
import sys
import tempfile

S = "struct S { a: integer }\n"
KINDS = {
    # name: (class, declarations, bind x to 10, read as integer, whole write, bump by one, write into it)
    "integer":  ("scalar", "", "x = 10;", "x", "x = {n};", "x += 1;", None),
    "integer?": ("scalar", "", "x: integer? = 10;", "(x ?? -1)", "x = {n};", "x = (x ?? -1) + 1;", None),
    "float":    ("scalar", "", "x = 10.0;", "(x as integer)", "x = {n}.0;", "x += 1.0;", None),
    "text":     ("scalar", "", 'x = "10";', "(x as integer ?? -1)", 'x = "{n}";',
                 'x = "{{(x as integer ?? -1) + 1}}";', None),
    "tuple":    ("value", "", "x = (10, 7);", "x.0", "x = ({n}, 7);", "x = (x.0 + 1, 7);", "x.0 = {n};"),
    "value":    ("value", "value struct V { a: integer }\n", "x = V {{ a: 10 }};".format(), "x.a",
                 "x = V {{ a: {n} }};", "x = V {{ a: x.a + 1 }};", "x.a = {n};"),
    "struct":   ("record", S, "x = S { a: 10 };", "x.a", "x = S {{ a: {n} }};", "x = S {{ a: x.a + 1 }};",
                 "x.a = {n};"),
    "enum":     ("record", "enum E { A { a: integer }, B }\n"
                 "fn ea(e: E) -> integer { match e { A { a } => a, B => -2 } }\n",
                 "x: E = A { a: 10 };", "ea(x)", "x = A {{ a: {n} }};", "x = A {{ a: ea(x) + 1 }};", None),
    "vector":   ("collection", "", "x = [10];", "x[0]", "x = [{n}];", "x = [x[0] + 1];", "x[0] = {n};"),
    "records":  ("collection", S, "x = [S { a: 10 }];", "x[0].a", "x = [S {{ a: {n} }}];",
                 "x = [S {{ a: x[0].a + 1 }}];", "x[0].a = {n};"),
}
TYPES = {"integer": "integer", "integer?": "integer?", "float": "float", "text": "text",
         "tuple": "(integer, integer)", "value": "V", "struct": "S", "enum": "E",
         "vector": "vector<integer>", "records": "vector<S>"}

FN = "fn() -> integer"
RULED = "B"   # P17-R1 (owner, 2026-12-08): a written capture is a link


def fmt(t, n):
    return t.format(n=n) if "{n}" in t or "{{" in t else t


def scenes(kind):
    cls, _, decl, rd, w, bump, mut = KINDS[kind]
    wr = lambda n: fmt(w, n)                    # noqa: E731
    mu = (lambda n: fmt(mut, n)) if mut else None
    bp = fmt(bump, 0)
    read = f"g = {FN} {{ {rd} }};"
    count = f"c = {FN} {{ {bp} {rd} }};"
    out = {}
    show = lambda *v: 'println("' + " ".join("{" + e + "}" for e in v) + '");'   # noqa: E731
    out["read"] = f"{decl} {read} a = g(); " + show("a")
    out["outer-whole"] = f"{decl} {read} {wr(100)} a = g(); o = {rd}; " + show("a", "o")
    out["inner-whole"] = f"{decl} h = {FN} {{ {wr(50)} {rd} }}; a = h(); o = {rd}; " + show("a", "o")
    out["count-twice"] = f"{decl} {count} a = c(); b = c(); o = {rd}; " + show("a", "b", "o")
    out["count-outer-count"] = (f"{decl} {count} a = c(); {wr(100)} b = c(); o = {rd}; "
                                + show("a", "b", "o"))
    out["outer-count"] = f"{decl} {count} {wr(100)} a = c(); o = {rd}; " + show("a", "o")
    out["reader-and-counter"] = (f"{decl} {read} {count} a = c(); b = g(); o = {rd}; "
                                 + show("a", "b", "o"))
    if mu:
        out["outer-into"] = f"{decl} {read} {mu(100)} a = g(); o = {rd}; " + show("a", "o")
        out["inner-into"] = f"{decl} m = {FN} {{ {mu(50)} {rd} }}; a = m(); o = {rd}; " + show("a", "o")
        out["into-count"] = f"{decl} {count} {mu(100)} a = c(); o = {rd}; " + show("a", "o")
    return out


def program(kind, scene):
    cls, pre, decl, rd, w, bump, mut = KINDS[kind]
    bp = fmt(bump, 0)
    if scene == "escape":
        return (f"{pre}fn mk() -> {FN} {{ {decl} {FN} {{ {bp} {rd} }} }}\n"
                'fn main() { c = mk(); a = c(); b = c(); println("{a} {b}"); }\n')
    if scene == "parameter":
        return (f"{pre}fn f(x: {TYPES[kind]}) -> integer {{ c = {FN} {{ {bp} {rd} }}; a = c(); b = c(); "
                f"a * 100 + b + {rd} * 10000 }}\n"
                f"fn main() {{ {decl} r = f(x); o = {rd}; " + 'println("{r} {o}"); }\n')
    return f"{pre}fn main() {{ {scenes(kind)[scene]} }}\n"


def all_scenes(kind):
    return list(scenes(kind)) + ["escape", "parameter"]


def models(kind, scene):
    """The answer of each candidate rule for one cell.

    A  one variable: a captured name IS the outer variable; either side sees every write.
    B  read: taken at the build, as an argument is; written whole by the closure: a link
       to the outer variable.
    C  formal/closures.md as written: a scalar's write lands outside and the outer's later
       write is not seen (L-CapWrite); a record or collection written whole inside replaces
       the shared contents, and the outer name rebound moves to a store of its own
       (L-CapRebind).
    """
    cls = KINDS[kind][0]
    value = cls in ("scalar", "value")          # a value: copied where it is handed on
    same = lambda v: {"A": v, "B": v, "C": v}   # noqa: E731
    if scene in ("read",):
        return same("10")
    if scene in ("inner-whole", "inner-into"):
        return same("50 50")
    if scene == "count-twice":
        return same("11 12 12")
    if scene == "escape":
        return same("11 12")
    if scene == "outer-whole":
        return {"A": "100 100", "B": "10 100", "C": "10 100"}
    if scene == "count-outer-count":
        return {"A": "11 101 101", "B": "11 101 101", "C": "11 12 12" if value else "11 12 100"}
    if scene == "outer-count":
        return {"A": "101 101", "B": "101 101", "C": "11 11" if value else "11 100"}
    if scene == "reader-and-counter":
        return {"A": "11 11 11", "B": "11 10 11" if value else "11 11 11",
                "C": "11 10 11" if value else "11 11 11"}
    if scene == "outer-into":
        return {"A": "100 100", "B": "10 100", "C": "10 100"} if value else same("100 100")
    if scene == "into-count":
        return {"A": "101 101", "B": "101 101", "C": "11 11"} if value else same("101 101")
    if scene == "parameter":
        return same("121112 10")
    raise KeyError(scene)


def run(kind, scene, native):
    loft = os.environ.get("LOFT", "loft")
    with tempfile.TemporaryDirectory() as d:
        p = os.path.join(d, "cell.loft")
        with open(p, "w", encoding="utf-8") as fh:
            fh.write(program(kind, scene))
        env = dict(os.environ, LOFT_TIMEOUT="240", LOFT_NO_CACHE="1")
        if not native:
            env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
        cmd = [loft, "--native", p] if native else [loft, "--interpret", p]
        r = subprocess.run(cmd, capture_output=True, text=True, env=env, cwd=d)
        outl = [ln for ln in r.stdout.splitlines() if ln.strip()]
        errl = [ln for ln in (r.stderr + r.stdout).splitlines()
                if ln.startswith(("error", "warning", "Error", "panic", "thread"))
                or "freed twice" in ln or "leak" in ln.lower() or "defect" in ln]
        ans = outl[-1].strip() if outl and r.returncode == 0 else f"rc={r.returncode}"
        return ans, (errl[0][:150] if errl else "")


def main():
    a = sys.argv[1:]
    if a[:1] == ["show"]:
        print(program(a[1], a[2]), end="")
        return 0
    if a[:1] != ["run"]:
        print(__doc__)
        return 0 if a[:1] in (["-h"], ["--help"]) else 2
    native = "--native" in a
    only_k = a[a.index("--kind") + 1] if "--kind" in a else None
    only_s = a[a.index("--scene") + 1] if "--scene" in a else None
    tally, ruled, cells = {}, 0, 0
    for kind in KINDS:
        if only_k and kind != only_k:
            continue
        for scene in all_scenes(kind):
            if only_s and scene != only_s:
                continue
            ans, note = run(kind, scene, native)
            m = models(kind, scene)
            fits = "".join(k for k in "ABC" if m[k] == ans) or ("refused" if ans.startswith("rc=") else "none")
            tally[fits] = tally.get(fits, 0) + 1
            ruled += RULED in fits
            cells += 1
            want = " ".join(f"{k}[{m[k]}]" for k in "ABC") if len(set(m.values())) > 1 else f"all[{m['A']}]"
            print(f"{kind:9} {scene:19} {fits:8} got[{ans}] {want}" + (f"  {note}" if note else ""))
    print("; ".join(f"{v} {k}" for k, v in sorted(tally.items())))
    print(f"{cells} cells, {ruled} as ruled ({RULED}), {cells - ruled} not")
    return 0


if __name__ == "__main__":
    sys.exit(main())
