#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Does a file's C unit need the program's type table in its text?  (@PLN249)

Takes the C files of a split build, as the driver wrote them, and the role each was compiled
in, and writes each unit of the `USE` role again WITHOUT the type table: the field tables,
`loft_types` and `loft_ntypes` go, and the code that named them names the runtime's own
pointer to the table (`loft_T`, `loft_T_n`), which the one `OWN` unit sets.  Compile and link
the result with the same flags: the program must answer as the unchanged build does.

    table_once.py <dir-of-u-*.c> <cmds.txt> <out-dir>

`cmds.txt` holds one compiler command per line, as a logging wrapper named by `LOFT_CC`
records them during `LOFT_C_UNITS=1 LOFT_NO_CACHE=1 loft --native main.loft`.
"""
import os
import re
import sys


def main() -> int:
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__.strip())
        return 0
    if len(sys.argv) != 4:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    src, cmds, out = sys.argv[1:]
    os.makedirs(out, exist_ok=True)
    cut = kept = 0
    with open(cmds, encoding="utf-8") as f:
        for line in f:
            words = line.split()
            if "-c" not in words:
                continue
            name = os.path.basename(words[words.index("-c") + 1])
            with open(os.path.join(src, name), encoding="utf-8") as unit:
                lines = unit.read().split("\n")
            start = next(
                (
                    i
                    for i, text in enumerate(lines)
                    if text.startswith(
                        ("static const loft_fld loft_fields_", "static const loft_tdesc loft_types[")
                    )
                ),
                None,
            )
            if "-DLOFT_SPLIT_USE" in words and start is not None:
                end = next(i for i, text in enumerate(lines) if text.startswith("static const uint32_t loft_ntypes"))
                rest = [
                    re.sub(r"\bloft_types\b", "loft_T", re.sub(r"\bloft_ntypes\b", "loft_T_n", text))
                    for text in lines[end + 1 :]
                ]
                lines = lines[:start] + rest
                cut += 1
            else:
                kept += 1
            with open(os.path.join(out, name), "w", encoding="utf-8") as unit:
                unit.write("\n".join(lines))
    print(f"{cut} units written without the table, {kept} unchanged")
    return 0


if __name__ == "__main__":
    sys.exit(main())
