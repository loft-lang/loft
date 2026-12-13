#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The probe program of @PLN249: MODULES files of FUNCTIONS functions and one struct each,
and a main file that uses them all.  Every function builds a vector, folds it, makes a record
and reads it back, so each file names its own type and the runtime's type table.

    gen_program.py <dir> [modules=8] [functions=40]

With the defaults the program prints 3553.  Run it from <dir>: `loft --lib lib main.loft`.
"""
import os
import sys


def module(k: int, functions: int) -> str:
    out = [f"// module {k}", f"pub struct Rec{k} {{ id: integer, name: text, score: float }}"]
    for j in range(functions):
        out += [
            f"pub fn f{j}(a: integer) -> integer {{",
            f"  v = [for i in 0..a {{ i * {j + 1} + {k} }}];",
            "  t = 0;",
            f"  for e in v {{ if e % {j + 2} == 0 {{ t += e; }} else {{ t -= 1; }} }}",
            f'  r = Rec{k} {{ id: t, name: "m{k}f{j} {{t}}", score: 1.5 }};',
            "  len(r.name) + r.id",
            "}",
        ]
    return "\n".join(out) + "\n"


def main_file(modules: int, functions: int) -> str:
    out = [f"use m{k};" for k in range(modules)]
    out += ["fn main() {", "  t = 0;"]
    for k in range(modules):
        out += [f"  t += m{k}::f{j}(7);" for j in range(0, functions, 5)]
    out += ['  println("{t}");', "}"]
    return "\n".join(out) + "\n"


def main() -> int:
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__.strip())
        return 0
    if len(sys.argv) < 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    root = sys.argv[1]
    modules = int(sys.argv[2]) if len(sys.argv) > 2 else 8
    functions = int(sys.argv[3]) if len(sys.argv) > 3 else 40
    os.makedirs(os.path.join(root, "lib"), exist_ok=True)
    for k in range(modules):
        with open(os.path.join(root, "lib", f"m{k}.loft"), "w", encoding="utf-8") as f:
            f.write(module(k, functions))
    with open(os.path.join(root, "main.loft"), "w", encoding="utf-8") as f:
        f.write(main_file(modules, functions))
    return 0


if __name__ == "__main__":
    sys.exit(main())
