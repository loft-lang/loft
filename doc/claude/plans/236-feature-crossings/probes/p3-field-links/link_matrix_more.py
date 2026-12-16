#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN236 P3 — the link matrix on what the first batch did not cross.

    LOFT=<binary> link_matrix_more.py starts [--native] [-v]   the cursor starts in a variant's field, in a
                                                               tuple member's child and at a `vector<L?>` element
    LOFT=<binary> link_matrix_more.py tree   [--native] [-v]   the six starts of link_matrix.py on a node with a
                                                               SECOND child: what the walk leaves must keep it
    LOFT=<binary> link_matrix_more.py w32    [--native] [-v]   link_matrix.py's cells in a `#width 32` file

`--cells FILE` runs only the cells named in FILE.

The expected lines come from link_matrix.py's list model; `tree` carries each node's second child along.
"""
import sys
if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import link_matrix as m
def tree_variant():
    """The six starts on a node with a SECOND child (`other`): the model carries it along."""
    m.HEAD = m.HEAD.replace("struct L {{ v: integer, next: L? }}", "struct L {{ v: integer, next: L?, other: L? }}") \
        .replace('fn show(l: L?) -> text {{ if l == null {{ return "."; }} "{{l.v}},{{show(l.next)}}" }}',
                 'fn ov(l: L?) -> text {{ if l == null {{ return ""; }} "[{{l.v}}]" }}\n'
                 'fn show(l: L?) -> text {{ if l == null {{ return "."; }} "{{l.v}}{{ov(l.other)}},{{show(l.next)}}" }}') \
        .replace("fn mk() -> L {{ L {{ v: 1, next: L {{ v: 2, next: L {{ v: 3 }} }} }} }}",
                 "fn mk() -> L {{ L {{ v: 1, other: L {{ v: 10 }}, next: L {{ v: 2, other: L {{ v: 20 }}, next: L {{ v: 3, other: L {{ v: 30 }} }} }} }} }}")
    assert "other: L?" in m.HEAD and "fn ov" in m.HEAD and "v: 30" in m.HEAD
    def model(depth, op):
        xs, got = [(1, "[10]"), (2, "[20]"), (3, "[30]")], 0     # a node and its second child
        if op == "read":
            got = xs[depth][0] if depth < 3 else -1
        elif op == "fieldwrite":
            xs[depth] = (9, xs[depth][1])                         # the node stays, with its second child
        elif op == "insert":
            xs.insert(depth, (9, ""))
        elif op == "replace":
            xs[depth:] = [(9, "")]
        elif op == "unlink":
            del xs[depth]                                         # the node goes, and its second child with it
        elif op == "clear":
            xs[depth:] = []
        elif op in m.STEPS:
            xs[depth:] = [(8, ""), (9, "")]
        return f"{got} " + "".join(f"{v}{o}," for v, o in xs) + "."
    m.model = model

def main():
  what = sys.argv[1] if len(sys.argv) > 1 else ""
  if what == "starts":
      m.HEAD = m.HEAD + "enum E {{ Empty, Wrap {{ n: integer, head: L? }} }}\n"
      m.STARTS = {
        "variant": ("wr = Wrap { n: 7, head: mk() }; ", "wr.head", "", "an `L?` field of an enum variant held in a local"),
        "tuple":   ("t = (7, L { v: 0, next: mk() }); ", "t.1.next", "", "a child field of a record that is a tuple member"),
        "velemq":  ("vs: vector<L?> = [mk(), null]; ", "vs[0]", "", "an element of a `vector<L?>`"),
      }
      m.SHOW.update({"variant": "wr.head", "tuple": "t.1.next", "velemq": "vs[0]"})
  elif what == "tree":
      tree_variant()
  elif what == "w32":
      m.HEAD = m.HEAD.replace("struct L {{", "#width 32\nstruct L {{", 1)
      assert "#width 32" in m.HEAD
  else:
      print(__doc__); sys.exit(2)
  pick = m.arg(sys.argv, "--cells")
  pick = set(open(pick, encoding="utf-8").read().split()) if pick else None
  sys.exit(m.run("--native" in sys.argv, "-v" in sys.argv, None, None, pick))

if __name__ == "__main__":
    main()
