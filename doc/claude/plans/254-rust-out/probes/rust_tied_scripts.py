#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN254 P3: the scripts of @PLN179's work list that lose their subject when the Rust leaves.

Reads doc/claude/plans/179-scripts-in-loft/WORKLIST.md and writes, for every Python or bash
script that names `cargo` or `rustc` among its tools or holds a `.rs` name in its text, one row:

  order  tie  tranche  script  lines  callers  contract  status

`tie` is `cargo`, `rs` or `cargo+rs`; `order` is 1 for a gate, a CI caller or a hook, 2 for the
rest.  A `.rs` in a comment counts: the row is a candidate, read before it is acted on.

  python3 doc/claude/plans/254-rust-out/probes/rust_tied_scripts.py > doc/claude/plans/254-rust-out/rust-tied-scripts.tsv
"""
import os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))))
WORKLIST = os.path.join(ROOT, "doc/claude/plans/179-scripts-in-loft/WORKLIST.md")
ROW = re.compile(r"\| `([^`]+)` \| (\w+) \| (\d+) \| ([^|]*)\| ([^|]*)\| ([^|]*)\| ([^|]*)\| ([^|]*)\|")


def main():
    tranche, rows = None, []
    for line in open(WORKLIST, encoding="utf-8"):
        m = re.match(r"## (T\d)", line)
        if m:
            tranche = m.group(1)
        m = ROW.match(line)
        if not (m and tranche):
            continue
        path, lang, lines, tools, _mods, callers, contract, status = (x.strip() for x in m.groups())
        if lang == "loft":
            continue
        try:
            text = open(os.path.join(ROOT, path), encoding="utf-8", errors="ignore").read()
        except OSError:
            continue
        cargo = bool(re.search(r"\b(cargo|rustc)\b", tools))
        rs = bool(re.search(r"\.rs\b", text))
        if not (cargo or rs):
            continue
        tie = "+".join(k for k, on in (("cargo", cargo), ("rs", rs)) if on)
        first = "gate" in contract or "ci" in callers or "hook" in callers
        rows.append((1 if first else 2, tie, tranche, path, int(lines), callers, contract, status))
    rows.sort(key=lambda r: (r[0], r[2], r[3]))
    print("order\ttie\ttranche\tscript\tlines\tcallers\tcontract\tstatus")
    for r in rows:
        print("\t".join(str(x) for x in r))
    print(f"{len(rows)} scripts, {sum(1 for r in rows if r[0] == 1)} in order 1", file=sys.stderr)


if __name__ == "__main__":
    main()
