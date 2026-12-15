#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P4 — a WHOLE write to a name that is a view, against what the write holds.

    LOFT=<binary> python3 view_matrix.py run [--native]   every cell, classified
    python3 view_matrix.py show <view> <expr> <rec>       one cell's program

A cell binds a name `e` to a record that lives elsewhere (the PLACE), writes `e` whole, and
prints two numbers: what `e.x` reads after the write, and what the place holds after it.
The place held 10 and the write holds 90, so a cell answers one of

    90 90   WRITES  the whole write went to the place
    REFUSED         the compiler refuses the write, naming the binder and its cure

and anything else is wrong.  The rule (@C194, value-or-place-build.md VP-R1): a plain name
that views a place — a loop variable, a capture, a parameter — is not assigned
(`@FR-I-LoopNoAssign`, `@FR-P-CapNoAssign`, `@FR-F-ParamNoAssign`), and only a `&` name, a
link or a `&` parameter, WRITES its place.  The last line counts the cells
that answer as ruled; the exit code is 1 while any does not.
"""
import os, subprocess, sys, tempfile

RECS = {
    "S": ("struct R { k: integer, x: integer }", "R {{ k: {k}, x: {x} }}", ""),
    "T": ("struct R { k: integer, x: integer, t: text }", 'R {{ k: {k}, x: {x}, t: {t} }}', '"b"'),
}
EXPRS = {  # name -> (prelude in the scope of the write, expression)
    "lit": ("", lambda lit: lit.format(k="1", x="90", t='"b"')),
    "lit-self": ("", lambda lit: lit.format(k="e.k", x="e.x + 80", t="e.t")),
    "upd": ("", lambda lit: "R { x: 90, ..e }"),
    "upd-self": ("", lambda lit: "R { x: e.x + 80, ..e }"),
    "var": ("w = mk(1); ", lambda lit: "w"),
    "call": ("", lambda lit: "mk(1)"),
    "call-self": ("", lambda lit: "mk(e.k)"),
}
VIEWS = ["loop-vector", "loop-hash", "capture", "parameter", "link", "ref-parameter"]
MUST = {"link": "WRITES", "ref-parameter": "WRITES", "parameter": "REFUSED",
        "loop-vector": "REFUSED", "loop-hash": "REFUSED", "capture": "REFUSED"}


def program(view, expr, rec):
    decl, lit, _ = RECS[rec]
    pre, ef = EXPRS[expr]
    e = ef(lit)
    first = lit.format(k="1", x="10", t='"a"')
    second = lit.format(k="2", x="20", t='"a"')
    head = f"{decl}\nfn mk(k: integer) -> R {{ {lit.format(k='k', x='90', t=chr(34) + 'b' + chr(34))} }}\n"
    if view in ("loop-vector", "loop-hash", "link"):
        col = "hash<R[k]>" if view == "loop-hash" else "vector<R>"
        place = "h.d[1].x ?? -1" if view == "loop-hash" else "h.d[0].x"
        if view == "link":
            body = f"  e = &h.d[0];\n  {pre}e = {e};\n  ins = e.x;\n"
        else:
            body = f"  ins = 0;\n  for e in h.d {{ if e.k == 1 {{ {pre}e = {e}; ins = e.x; }} }}\n"
        return (head + f"struct H {{ d: {col}, n: integer }}\nfn main() {{\n  h = H {{ d: [], n: 0 }};\n"
                f"  h.d += [{first}, {second}];\n{body}  println(\"{{ins}} {{{place}}}\");\n}}\n")
    if view == "capture":
        return (head + "struct O { e: R, n: integer }\nfn main() {\n"
                f"  o = O {{ e: {first}, n: 0 }};\n  ins = 0;\n"
                f"  match o {{ O {{ e, n }} => {{ {pre}e = {e}; ins = e.x + n; }} }}\n"
                "  println(\"{ins} {o.e.x}\");\n}\n")
    amp = "&" if view == "ref-parameter" else ""
    return (head + f"fn f(e: {amp}R) -> integer {{ {pre}e = {e}; e.x }}\nfn main() {{\n"
            f"  a = {first};\n  ins = f(a);\n  println(\"{{ins}} {{a.x}}\");\n}}\n")


def run(view, expr, rec, native):
    loft = os.environ.get("LOFT", "loft")
    with tempfile.TemporaryDirectory() as d:
        f = os.path.join(d, "cell.loft")
        open(f, "w", encoding="utf-8").write(program(view, expr, rec))
        env = dict(os.environ, LOFT_TIMEOUT="240", LOFT_NO_CACHE="1")
        if not native:
            env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
        try:
            r = subprocess.run([loft, "--native" if native else "--interpret", f], cwd=d, env=env,
                               capture_output=True, text=True, timeout=300)
        except subprocess.TimeoutExpired:
            return "", "timeout", 1
        out = [l for l in r.stdout.splitlines() if l.strip()]
        err = [l for l in r.stderr.splitlines() if l.startswith(("error", "warning", "advice")) or "panicked" in l]
        return (out[-1] if out else ""), (err[0][:110] if err else ""), r.returncode


def classify(view, last, rc, diag=""):
    if rc != 0:
        return "REFUSED" if diag.startswith("error") and "is not assigned" in diag else "FAILS"
    kind = {"90 90": "WRITES"}.get(last, "WRONG")
    if kind == "WRITES" and kind != MUST[view]:
        return kind + ", ruled " + MUST[view]
    return kind


def main():
    a = sys.argv[1:]
    if a[:1] == ["show"] and len(a) == 4:
        print(program(a[1], a[2], a[3]), end="")
        return 0
    if a[:1] != ["run"]:
        print(__doc__)
        return 0 if a[:1] in (["-h"], ["--help"]) else 2
    native = "--native" in a
    tally, right, cells = {}, 0, 0
    for view in VIEWS:
        for expr in EXPRS:
            for rec in RECS:
                last, diag, rc = run(view, expr, rec, native)
                kind = classify(view, last, rc, diag)
                tally[kind] = tally.get(kind, 0) + 1
                cells += 1
                right += kind == MUST[view]
                print(f"{view:14} {expr:10} {rec}  {kind:32} [{last}] {diag}", flush=True)
    print("; ".join(f"{n} {k}" for k, n in sorted(tally.items())))
    print(f"{cells} cells, {right} as ruled, {cells - right} not")
    return 0 if right == cells else 1


if __name__ == "__main__":
    sys.exit(main())
