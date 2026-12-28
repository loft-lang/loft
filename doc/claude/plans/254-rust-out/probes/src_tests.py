#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The `#[test]` functions inside `src/`, which the test ledger does not read (@PLN254 P3b).

    python3 doc/claude/plans/254-rust-out/probes/src_tests.py          the counts per subject
    python3 doc/claude/plans/254-rust-out/probes/src_tests.py --list   one line per test
    python3 doc/claude/plans/254-rust-out/probes/src_tests.py --ledger write src-ledger.tsv and count it

The ledger (G10) has a row per test: the property it guards and a verdict — `covered` by a test
that does not need the Rust, `made` (one has to be written), or `leaves`.  Properties and
verdicts are written by hand into `src-ledger-judged.tsv` (file, test, subject, verdict,
silent, property, by, note), which `--ledger` reads back and never overwrites; a test without
a line there is `open`.  A `covered` or `made` row is accepted only when its test goes red on
the defect, which is shown on a local checkout.

A test counts as `program` when its body holds loft source or starts a program, else as `rust`.
That is a reading of the text: it orders the work and gives no verdict.
"""
import collections
import os
import re
import subprocess
import sys

PROGRAM = re.compile(r'"[^"]*\bfn \w+\s*\(|r#"|parse_str|\.loft|Parser::new|Command::new')


def tests(path):
    """`(name, body)` of each `#[test]` function of one file."""
    with open(path, encoding="utf-8", errors="replace") as fh:
        lines = fh.read().splitlines()
    i = 0
    while i < len(lines):
        if not re.match(r"\s*#\[test\]", lines[i]):
            i += 1
            continue
        head = i + 1
        while head < len(lines) and not re.match(r"\s*(pub )?(async )?fn ", lines[head]):
            head += 1
        if head == len(lines):
            return
        end = head
        if not lines[head].rstrip().endswith("}"):
            close = lines[head][: len(lines[head]) - len(lines[head].lstrip())] + "}"
            end = next((n for n in range(head + 1, len(lines)) if lines[n].startswith(close)), len(lines) - 1)
        name = re.search(r"fn (\S+?)\(", lines[head])
        yield name.group(1) if name else "?", "\n".join(lines[i:end + 1])
        i = end + 1


def main():
    files = subprocess.run(["git", "ls-files", "src/*.rs"], capture_output=True, text=True, check=True).stdout.split()
    rows = [(f, name, "program" if PROGRAM.search(body) else "rust") for f in files for name, body in tests(f)]
    if not rows:
        sys.exit("src_tests: no test found under src/: run it from the root of the repository")
    if "--ledger" in sys.argv:
        plan = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        judged = {}
        path = os.path.join(plan, "src-ledger-judged.tsv")
        if os.path.exists(path):
            for line in open(path, encoding="utf-8"):
                parts = line.rstrip("\n").split("\t")
                if len(parts) >= 4 and not line.startswith("#"):
                    judged[(parts[0], parts[1])] = parts[2:]
        gone = sorted(k for k in judged if k not in {(f, n) for f, n, _ in rows})
        with open(os.path.join(plan, "src-ledger.tsv"), "w", encoding="utf-8") as out:
            out.write("file\ttest\tkind\tsubject\tverdict\tsilent\tproperty\n")
            for f, name, kind in rows:
                j = judged.get((f, name))
                out.write("\t".join([f, name, kind] + (j[:4] if j else ["—", "open", "—", "—"])) + "\n")
        verdicts = collections.Counter(judged[(f, n)][1] if (f, n) in judged else "open" for f, n, _ in rows)
        print(f"{len(rows)} tests in src/: " + ", ".join(f"{n} {k}" for k, n in verdicts.most_common()))
        silent = sum(1 for (f, n, _) in rows if (f, n) in judged and judged[(f, n)][1] == "made" and judged[(f, n)][2] == "silent")
        print(f"  made, and a fault would be silent: {silent}")
        if gone:
            print(f"  {len(gone)} judged lines name a test that is gone: {gone[:3]}")
        return
    if "--list" in sys.argv:
        print("\n".join("\t".join(r) for r in rows))
        return
    per = collections.defaultdict(collections.Counter)
    for f, _, kind in rows:
        per["/".join(f.split("/", 2)[:2])][kind] += 1
    print(f"{len(rows)} tests in src/: {sum(c['rust'] for c in per.values())} rust, {sum(c['program'] for c in per.values())} program")
    for d, c in sorted(per.items(), key=lambda x: -x[1]["rust"]):
        print(f"{c['rust']:5} rust {c['program']:5} program  {d}")


if __name__ == "__main__":
    main()
