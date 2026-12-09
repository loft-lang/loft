#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P17 — a lambda inside a generic function: what it captures and what it
answers x the type `T` stands for.

  generic_matrix.py run [--native]      run the cells, print one row a shape
  generic_matrix.py show SHAPE TYPE     print one cell's program

A cell is `right` when it prints the value handed in and the store checks are silent,
`crash` when the run dies, `freed-twice` when a store is released twice, and `refused`
when the backend declines the program.  LOFT names the binary.
"""
import os
import subprocess
import sys
import tempfile

TYPES = {  # name: (the value handed in, how it is shown, what must print)
    "integer": ("7", "{r}", "7"), "float": ("7.5", "{r}", "7.5"), "boolean": ("true", "{r}", "true"),
    "text": ('"sv"', "{r}", "sv"), "tuple": ("(7, 8)", "{r.1}", "8"), "plain": ("P.Q", "{r == P.Q}", "true"),
    "struct": ("S { a: 7 }", "{r.a}", "7"), "vector": ("[7, 8]", "{r[1]}", "8"),
}
SHAPES = {  # every shape is called as `r = g(<value>)`
    "captures-T-answers-it":       "fn g<T>(x: T) -> T { f = fn() -> T { x }; f() }",
    "the-same-returned":           "fn mk<T>(x: T) -> fn() -> T { fn() -> T { x } }\n"
                                   "fn g<T>(x: T) -> T { f = mk(x); f() }",
    "captures-nothing-answers-T":  "fn g<T>(x: T) -> T { f = fn(v: T) -> T { v }; f(x) }",
    "captures-integer-answers-T":  "fn g<T>(x: T) -> T { n = 1; f = fn(v: T) -> T { if n == 1 { v } else { v } }; f(x) }",
    "captures-T-answers-integer":  "fn g<T>(x: T) -> T { y = x; f = fn() -> integer { z = y; 1 }; "
                                   "if f() == 1 { x } else { x } }",
    "takes-T-answers-integer":     "fn g<T>(x: T) -> T { n = 1; f = fn(v: T) -> integer { n }; "
                                   "if f(x) == 1 { x } else { x } }",
}


def program(shape, kind):
    val, show, _ = TYPES[kind]
    return ("struct S { a: integer }\nenum P { Q, R }\n" + SHAPES[shape]
            + f'\nfn main() {{ r = g({val}); println("{show}"); }}\n')


def run(shape, kind, native):
    loft = os.environ.get("LOFT", "loft")
    with tempfile.TemporaryDirectory() as d:
        p = os.path.join(d, "cell.loft")
        with open(p, "w", encoding="utf-8") as fh:
            fh.write(program(shape, kind))
        env = dict(os.environ, LOFT_NO_CACHE="1", LOFT_TIMEOUT="240")
        if not native:
            env.update(LOFT_STRICT_STORES="1", LOFT_POISON="1")
        r = subprocess.run([loft, "--native" if native else "--interpret", p],
                           capture_output=True, text=True, env=env, cwd=d)
        out = [ln for ln in r.stdout.splitlines() if ln.strip()]
        err = r.stderr + r.stdout
        if "freed twice" in err:
            return "freed-twice"
        if "does not carry this program" in err:
            return "refused"
        if "SIGSEGV" in err or "panicked" in err or r.returncode < 0:
            return "crash"
        if r.returncode == 0 and out and out[-1] == TYPES[kind][2] and "strict-store" not in err:
            return "right"
        return f"got[{out[-1] if out else ''} rc={r.returncode}]"


def main():
    a = sys.argv[1:]
    if a[:1] == ["show"]:
        print(program(a[1], a[2]), end="")
        return 0
    if a[:1] != ["run"]:
        print(__doc__)
        return 0 if a[:1] in (["-h"], ["--help"]) else 2
    native = "--native" in a
    cells = right = 0
    for shape in SHAPES:
        row = []
        for kind in TYPES:
            v = run(shape, kind, native)
            cells += 1
            right += v == "right"
            row.append(f"{kind}:{v}")
        print(f"{shape:27}", "  ".join(row))
    print(f"{cells} cells, {right} right, {cells - right} not")
    return 0


if __name__ == "__main__":
    sys.exit(main())
