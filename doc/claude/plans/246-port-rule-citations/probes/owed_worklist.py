#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN246 — the work list of what the port owes: every `the port owes it:` register line, classed.

  python3 doc/claude/plans/246-port-rule-citations/probes/owed_worklist.py

Writes owed-worklist.tsv beside the plan (class, Rust file, citation, what is owed) and prints
the count per class.  The class is read from the line's own reason, so it is where a reader
starts, not a ruling:

  holdout-gone      the reason names a loft-in-loft holdout that is no longer held: the evidence
                    for the gap is gone, and the line is judged again before anything is built
  refuses           the port stops on a program the Rust runs or diagnoses
  other             the port answers or lowers differently, by the line's own words
  emission          the answer is the same; what is written or worded differs
  diagnostic-extra  a warning, advice, cure or fix the port does not give; the answer is the same
  instrument        a checker, a census, a trace or a report the port does not have
  driver            the trigger map, per-file compilation, the registry, a library bridge
"""
import collections
import os
import re
import sys

if "--help" in sys.argv:
    print(__doc__)
    sys.exit()

HERE = os.path.dirname(os.path.abspath(__file__))
PLAN = os.path.dirname(HERE)
ROOT = os.path.abspath(os.path.join(PLAN, "..", "..", "..", ".."))
ORDER = ("holdout-gone", "refuses", "other", "emission", "diagnostic-extra", "instrument", "driver")


def held():
    out = set()
    for f in ("loft_in_loft.fails.tsv", "loft_in_loft.attic.fails.tsv"):
        for line in open(os.path.join(ROOT, "selfhost", "bench", f), encoding="utf-8"):
            if line.strip() and not line.startswith("#"):
                out.add(os.path.basename(line.split("\t")[0].strip()))
    return out


def klass(why, holdouts):
    m = re.search(r"holdouts? ((?:loft-suite|tests|lib)/\S+\.loft)", why)
    if m:
        return "holdout-gone" if os.path.basename(m.group(1)) not in holdouts else "refuses"
    if re.search(r"missing (advice|warning|note|fix|error cure|cure)|carries no edit", why):
        return "diagnostic-extra"
    if re.search(r"store records|checker|verif|census|trace|profil|instrument|debug|hang guard|report", why):
        return "instrument"
    if re.search(r"refuses|refused|stops|does not parse", why):
        return "refuses"
    if re.search(r"trigger map|per-file|registry|library|package|cache|lock file|install", why):
        return "driver"
    if re.search(r"answers? (is|are) the same", why):
        return "emission"
    return "other"


def main():
    holdouts = held()
    rows = []
    base = os.path.join(ROOT, "selfhost", "citations", "src")
    for d, _, files in os.walk(base):
        for f in sorted(files):
            for line in open(os.path.join(d, f), encoding="utf-8"):
                a = line.rstrip("\n").split("\t")
                if a[0] == "registered" and len(a) > 2 and a[2].startswith("the port owes it:"):
                    why = a[2][len("the port owes it:"):].strip()
                    rust = os.path.relpath(os.path.join(d, f), os.path.join(ROOT, "selfhost", "citations"))[:-4]
                    rows.append((klass(why, holdouts), rust, a[1], why))
    # A gap whose citation a port file of the register cites for another site: the register
    # cannot hold both, so the gap is kept in owed-displaced.tsv.
    for line in list(open(os.path.join(PLAN, "owed-displaced.tsv"), encoding="utf-8"))[1:]:
        a = line.rstrip("\n").split("\t")
        rows.append((klass(a[2], holdouts), a[0], a[1], a[2] + " (displaced)"))
    rows.sort(key=lambda r: (ORDER.index(r[0]), r[1], r[2]))
    with open(os.path.join(PLAN, "owed-worklist.tsv"), "w", encoding="utf-8") as out:
        out.write("class\trust\tcitation\towed\n")
        for r in rows:
            out.write("\t".join(r) + "\n")
    c = collections.Counter(r[0] for r in rows)
    print(f"{len(rows)} owed lines: " + " · ".join(f"{k} {c[k]}" for k in ORDER if c[k]))


if __name__ == "__main__":
    main()
