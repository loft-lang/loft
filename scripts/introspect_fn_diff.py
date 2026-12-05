#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Which FUNCTIONS differ between two emissions of one program.

`scripts/introspect_diff.sh --per-fn` calls this for each file whose emission differs: it
splits both dumps into functions (the IR and bytecode of `loft introspect`, or the C writer's
definitions with `--c`) and prints one line per function that differs, is new, or is gone.
A function that holds a closure record local (`___clos_N`) is marked `closure`: @PLN239 P1c's
gate asks whether every difference lies in such a function.

    scripts/introspect_fn_diff.py BEFORE AFTER [--c]
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from runtime_lifetime import split_c, split_dump  # noqa: E402


def functions(path, c_mode):
    with open(path, encoding="utf-8", errors="replace") as fh:
        text = fh.read()
    if c_mode:
        return {fn: "\n".join(lines) for fn, lines in split_c(text).items()}
    parts, _origin = split_dump(text)
    out = {}
    for (fn, part), lines in parts.items():
        out[fn] = out.get(fn, "") + f"\n#{part}\n" + "\n".join(lines)
    return out


def main():
    if any(a in ("-h", "--help") for a in sys.argv[1:]):
        print(__doc__.strip())
        return
    args = [a for a in sys.argv[1:] if a != "--c"]
    if len(args) != 2:
        sys.exit(__doc__.strip().splitlines()[-1].strip())
    c_mode = "--c" in sys.argv[1:]
    old, new = functions(args[0], c_mode), functions(args[1], c_mode)
    for fn in sorted(set(old) | set(new)):
        a, b = old.get(fn), new.get(fn)
        if a == b:
            continue
        state = "new" if a is None else "gone" if b is None else "differs"
        mark = "  closure" if "___clos_" in (a or "") + (b or "") else ""
        print(f"  {state:7} {fn}{mark}")


if __name__ == "__main__":
    main()
