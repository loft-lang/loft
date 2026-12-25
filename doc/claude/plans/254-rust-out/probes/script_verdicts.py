#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""@PLN254 R6: a first verdict for every script of rust-tied-scripts.tsv, from how it uses Rust.

  python3 doc/claude/plans/254-rust-out/probes/script_verdicts.py

Reads rust-tied-scripts.tsv and each script's text, and writes script-verdicts.tsv:

  order  verdict  uses  script  lines  callers  evidence

`uses` lists every way the script touches Rust, found in its CODE (comment lines and docstrings
are set apart); `verdict` is the heaviest of them:

  retarget   reads Rust sources of the compiler or runtime (`src/…rs`): the audit is made to
             read the port (`selfhost/`, `lib/loft_*`, `src/c/`) before it is ported (R6)
  tests      names `tests/*.rs` files: follows the test ledger — each name moves when its
             row of test-ledger.tsv closes
  leaves     runs a tool that exists only for Rust code (clippy, rustfmt, miri, coverage,
             fuzz, audit, rustdoc, crates.io): nothing to port; what it guarded is asked of
             the C and loft tooling in P6
  drop-rust-half  covers the port or other subjects already: only its Rust branch is deleted
  runner     runs `cargo test`: calls the loft test runner on the same subjects instead
  twin       builds a performance twin with `rustc`: the C twin (P5)
  binary     only builds or finds the `loft` binary through cargo: takes the seed-built one
  text       names Rust only in comments or messages: an edit of the text
  record     a probe under a plan's directory: the record of a measurement, kept as it is —
             it goes to the archive with the tree (R4) and is not ported

A verdict is where the reading of a script starts, not its outcome; `script-verdicts-ruled.tsv`
(script, verdict, note), written by hand, overrides it and is never overwritten.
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

RUST_ONLY = re.compile(r"\bcargo\s+(?:\+\w+\s+)?(clippy|fmt|miri|llvm-cov|tarpaulin|fuzz|audit|deny|udeps|doc|publish|"
                       r"bloat|tree|metadata|expand|install|update)\b|\b(rustfmt|rustdoc|clippy-driver|rustup)\b")
CARGO_TEST = re.compile(r"\bcargo\s+(?:\+\w+\s+)?(?:test|nextest)\b")
CARGO_BUILD = re.compile(r"\bcargo\s+(?:\+\w+\s+)?(?:build|run|check|rustc)\b|target/(?:release|debug)/|CARGO_\w+")
RUSTC = re.compile(r"\brustc\b")
BARE_SRC = re.compile(r"[\"']src[\"'/]")
SRC_RS = re.compile(r"\bsrc/[\w/.*{},-]*\.rs\b|\bsrc/[\w/]*\*\*?/?\*?\.rs|\bglob\((?![^)]*tests)[^)]*\.rs|rglob\((?![^)]*tests)[^)]*\.rs"
                    r"|--include[= ]['\"]?\*\.rs|\b(?:loft-ffi|plugin-api|wasm-sync)\b")
TESTS_RS = re.compile(r"\btests/[\w/.*-]*\.rs\b|[\"']tests[\"'].*\.rs|\bdoc_hygiene\b")
ANY_RS = re.compile(r"[\w/*-]+\.rs\b")
ORDER = ("retarget", "drop-rust-half", "tests", "leaves", "runner", "twin", "binary", "text", "record")


def split(text, path):
    """(code, comments) — comment lines and Python docstrings set apart."""
    code, comment, in_doc = [], [], None
    for line in text.split("\n"):
        t = line.strip()
        if in_doc:
            comment.append(line)
            if in_doc in t:
                in_doc = None
            continue
        if path.endswith(".py") and (t.startswith('"""') or t.startswith("'''") or t.startswith('r"""')):
            q = '"""' if '"""' in t else "'''"
            comment.append(line)
            if t.count(q) < 2:
                in_doc = q
            continue
        (comment if t.startswith("#") else code).append(line)
    return "\n".join(code), "\n".join(comment)


def main():
    ruled, read = {}, {}
    rp = os.path.join(PLAN, "script-verdicts-ruled.tsv")
    if os.path.exists(rp):
        for line in open(rp, encoding="utf-8"):
            p = line.rstrip("\n").split("\t")
            if len(p) >= 2 and not line.startswith("#"):
                ruled[p[0]] = p[1]
                read[p[0]] = p[2:]
    rows = []
    for line in list(open(os.path.join(PLAN, "rust-tied-scripts.tsv"), encoding="utf-8"))[1:]:
        order, _tie, _tranche, path, lines, callers, _contract, _status = line.rstrip("\n").split("\t")
        text = open(os.path.join(ROOT, path), encoding="utf-8", errors="ignore").read()
        code, _comment = split(text, path)
        uses, evidence = [], []

        def note(kind, m):
            if m and kind not in uses:
                uses.append(kind)
                evidence.append(re.sub(r"\s+", " ", m.group(0))[:40])
        if path.startswith("doc/claude/plans/"):
            # A plan's probe is the record of a measurement, not live tooling.
            rows.append((int(order), ruled.get(path) or "record", "record", path, lines, callers or "—", "a plan's probe", "pattern"))
            continue
        note("retarget", SRC_RS.search(code) or (BARE_SRC.search(code) if ANY_RS.search(code) else None))
        note("tests", TESTS_RS.search(code))
        note("leaves", RUST_ONLY.search(code))
        note("runner", CARGO_TEST.search(code))
        if "bench" in path or "bench.rs" in code:
            note("twin", RUSTC.search(code))
        note("binary", CARGO_BUILD.search(code) or (RUSTC.search(code) if "twin" not in uses else None))
        if not uses:
            # A `.rs` name in code that none of the above places: read as a source read.
            m = ANY_RS.search(code)
            if m:
                note("retarget", m)
            else:
                uses.append("text")
                evidence.append("comments only")
        verdict = ruled.get(path) or next(k for k in ORDER if k in uses)
        how = "read" if path in read else "pattern"
        rows.append((int(order), verdict, "+".join(uses), path, lines, callers or "—", " · ".join(evidence), how))
    rows.sort(key=lambda r: (r[0], ORDER.index(r[1]) if r[1] in ORDER else 9, r[3]))
    with open(os.path.join(PLAN, "script-verdicts.tsv"), "w", encoding="utf-8") as out:
        out.write("order\tverdict\tuses\tscript\tlines\tcallers\tevidence\tby\n")
        for r in rows:
            out.write("\t".join(str(x) for x in r) + "\n")
    print(f"{len(rows)} scripts")
    for o in (1, 2):
        c = collections.Counter(r[1] for r in rows if r[0] == o)
        n = collections.Counter()
        for r in rows:
            if r[0] == o:
                n[r[1]] += int(r[4])
        print(f"  order {o}: " + " · ".join(f"{k} {c[k]} ({n[k]} lines)" for k in ORDER if c[k]))


if __name__ == "__main__":
    main()
