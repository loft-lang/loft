#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Write both declaration orders of each @PLN236 C4 probe cell.

    python3 gen.py batch1.txt <outdir>
    scripts/probe-matrix <outdir> --backend both

A cell is `=== <name>`, its header lines, `--- ITEM` (the items declared late) and `--- USE`
(the code that uses them).  `<name>-above.loft` declares the items first, `<name>-below.loft`
after every use; the control cell (`z99-…`) is written in one order only.
"""
import os
import sys


def main():
    if len(sys.argv) != 3 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        return 0
    src, out = sys.argv[1], sys.argv[2]
    os.makedirs(out, exist_ok=True)
    with open(src, encoding="utf-8") as f:
        blocks = f.read().split("=== ")[1:]
    for blk in blocks:
        name, rest = blk.split("\n", 1)
        head, rest = rest.split("--- ITEM\n", 1)
        item, use = rest.split("--- USE\n", 1)
        hdr = f"// @FR-F-Order probe (@PLN236 C4) — {name}\n" + head
        for order, body in (("above", item + use), ("below", use + item)):
            if name.startswith("z99") and order == "above":
                continue
            with open(os.path.join(out, f"{name}-{order}.loft"), "w", encoding="utf-8") as f:
                f.write(hdr + body)
    print(len(os.listdir(out)), "cells")
    return 0


if __name__ == "__main__":
    sys.exit(main())
