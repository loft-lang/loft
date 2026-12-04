#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P3 — the link matrix from a HEAD NODE: the cursor starts at a child field of a node kept
in a holder, in a keyed element and in a vector element (300 cells).  The hand-written form of a
root in field shape (p3-field-links.md § The first design note, investigated).

    LOFT=<binary> link_matrix_headnode.py [--native] [-v]
"""
import sys
if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import link_matrix as m
m.HEAD = m.HEAD + "struct HS {{ root: L, n: integer }}\nstruct NS {{ name: text, root: L }}\nstruct BS {{ by: hash<NS[name]>, m: integer }}\n"
m.STARTS = {
  "hsent": ("h = HS { n: 7, root: L { v: 0, next: mk() } }; ", "h.root.next", "", "a child field of a head node stored in a holder"),
  "ksent": ('b = BS { by: [], m: 7 }; b.by += [NS { name: "x", root: L { v: 0, next: mk() } }]; ', 'b.by["x"].root.next', "", "a child field of a head node stored in a keyed element"),
  "vsent": ("hs = [HS { n: 7, root: L { v: 0, next: mk() } }, HS { n: 8, root: L { v: 50 } }]; ", "hs[0].root.next", "", "a child field of a head node stored in a vector element"),
}
m.SHOW.update({"hsent": "h.root.next", "ksent": 'b.by["x"].root.next', "vsent": "hs[0].root.next"})
sys.exit(m.run("--native" in sys.argv, "-v" in sys.argv, None, None, None))
