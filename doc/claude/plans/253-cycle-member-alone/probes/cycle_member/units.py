#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Write each file's unit of a split C file to its own file, byte for byte.

    units.py OUTDIR TAG FILE.c

Each `/*@LOFT_UNIT file …*/` unit of FILE.c (the text from its marker to the next) goes to
OUTDIR/TAG.<file>.c, so two builds' units compare with `cmp`.
"""
import os
import sys


def main():
    if len(sys.argv) != 4 or sys.argv[1] in ("-h", "--help"):
        print(__doc__.strip())
        return
    out, tag, src = sys.argv[1:]
    with open(src, "rb") as f:
        text = f.read()
    os.makedirs(out, exist_ok=True)
    for part in text.split(b"/*@LOFT_UNIT ")[1:]:
        head, body = part.split(b"*/\n", 1)
        if not head.startswith(b"file "):
            continue
        name = head[5:].decode("utf-8").rstrip().replace("\\", "/").rsplit("/", 1)[-1]
        name = name.removesuffix(".loft")
        with open(os.path.join(out, f"{tag}.{name}.c"), "wb") as f:
            f.write(body)


if __name__ == "__main__":
    main()
