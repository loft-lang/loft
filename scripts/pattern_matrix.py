#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Every pattern form at every pattern position: does the same pattern mean the same thing?

A `match` pattern is written at several POSITIONS — the arm, a variant's field, a plain
struct's field, a tuple element, a slice element before or after a `..` — and comes in several
KINDS: a literal, a range, an alternation, a capture, a constant, a variant.  This script
writes one program per (kind, position), runs it, and compares what it prints with the answer
the KIND fixes: `7 | 8` hits 7 and 8 wherever it stands.  A cell is

    ok        the program prints the expected line on every backend asked for
    WRONG     it compiles and prints another line (a pattern that means something else here)
    refused   it does not compile; `--list` shows the first diagnostic

It is a report, never a gate (doc/claude/bars/OCAML_BAR_PATTERNS.md § The position matrix).

    scripts/pattern_matrix.py                      the three tables, interpreter and --native
    scripts/pattern_matrix.py --modes interpret    one backend
    scripts/pattern_matrix.py --list               each cell that is not `ok`, with its diagnostic
    scripts/pattern_matrix.py --keep DIR           write the cell programs to DIR and keep them
"""
import argparse
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

# ---- an integer under the pattern ----------------------------------------------------------
INTS = [7, 8, 15, 4, -7, 10]  # 15 is `7 | 8` computed as a bitwise or
INT_KINDS = {  # kind -> (pattern, the inputs it takes)
    "7": {7},
    "-7": {-7},
    "7..=8": {7, 8},
    "7..8": {7},
    "7 | 8": {7, 8},
    "(7 | 8)": {7, 8},
    "4 | 7..=8": {4, 7, 8},
    "n: 7..=8": {7, 8},
    "n: 7 | 8": {7, 8},
    "n: (7 | 8)": {7, 8},
    "K": {7},  # K = 7, a file-scope constant
}
INT_PRE = (
    "K = 7;\nenum O { Nope, Val { v: integer } }\nstruct P { v: integer, w: integer }\n"
    "struct H { items: vector<integer> }\nstruct Q { v: (integer, integer) }\n"
)
INT_POS = {  # position -> the body of `fn f(x: integer) -> text`
    "arm": 'match x { PAT => "h", _ => "-" }',
    "variant field": 'o = Val { v: x }; match o { Val { v: PAT } => "h", _ => "-" }',
    "struct field": 'p = P { v: x, w: 0 }; match p { P { v: PAT } => "h", _ => "-" }',
    "tuple element": 'match (x, 0) { (PAT, _) => "h", _ => "-" }',
    "slice `[p]`": 'v = [x]; match v { [PAT] => "h", _ => "-" }',
    "slice `[p, ..]`": 'v = [x, 0]; match v { [PAT, ..] => "h", _ => "-" }',
    "slice `[.., p]`": 'v = [0, x]; match v { [.., PAT] => "h", _ => "-" }',
    "slice in a field": 'hh = H { items: [x, 0] }; match hh { H { items: [PAT, ..] } => "h", _ => "-" }',
    "slice in a tuple": 'v = [x, 0]; match (v, 0) { ([PAT, ..], _) => "h", _ => "-" }',
    "slice in a slice": 'v = [[x, 0]]; match v { [[PAT, ..], ..] => "h", _ => "-" }',
    "tuple in a field": 'q = Q { v: (x, 0) }; match q { Q { v: (PAT, _) } => "h", _ => "-" }',
    "tuple in a tuple": 'match ((x, 0), 0) { ((PAT, _), _) => "h", _ => "-" }',
}

# ---- an enum value under the pattern -------------------------------------------------------
ENUMS = ["A", "B", "C { x: 1 }", "C { x: 2 }"]
ENUM_KINDS = {
    "A": {0},
    "A | B": {0, 1},
    "C { x }": {2, 3},
    "C { x: 1 }": {2},
    "B | C { x }": {1, 2, 3},
    "A | C { x: 2 }": {0, 3},
    "w: C { x }": {2, 3},
    "w: A | B": {0, 1},
    "(A | B)": {0, 1},
    "w: (A | B)": {0, 1},
    "A | w: B": {0, 1},
    "E::A": {0},
}
ENUM_PRE = (
    "enum E { A, B, C { x: integer } }\nenum O { Nope, Val { v: E } }\n"
    "struct P { v: E, w: integer }\nstruct H { items: vector<E> }\n"
)
ENUM_POS = {
    "arm": 'match e { PAT => "h", _ => "-" }',
    "variant field": 'o = Val { v: e }; match o { Val { v: PAT } => "h", _ => "-" }',
    "struct field": 'p = P { v: e, w: 0 }; match p { P { v: PAT } => "h", _ => "-" }',
    "tuple element": 'match (e, 0) { (PAT, _) => "h", _ => "-" }',
    "slice `[p]`": 'v = [e]; match v { [PAT] => "h", _ => "-" }',
    "slice `[p, ..]`": 'v = [e, A]; match v { [PAT, ..] => "h", _ => "-" }',
    "slice `[.., p]`": 'v = [B, e]; match v { [.., PAT] => "h", _ => "-" }',
    "slice in a field": 'hh = H { items: [e, A] }; match hh { H { items: [PAT, ..] } => "h", _ => "-" }',
    "slice in a tuple": 'v = [e, A]; match (v, 0) { ([PAT, ..], _) => "h", _ => "-" }',
    "tuple in a tuple": 'match ((e, 0), 0) { ((PAT, _), _) => "h", _ => "-" }',
}

# ---- a text under the pattern --------------------------------------------------------------
TEXTS = ['"x"', '"y"', '"z"']
TEXT_KINDS = {
    '"x"': {0},
    '"x" | "y"': {0, 1},
    't: "x"': {0},
    't: "x" | "y"': {0, 1},
}
TEXT_PRE = "enum O { Nope, Val { v: text } }\nstruct P { v: text, w: integer }\n"
TEXT_POS = {
    "arm": 'match s { PAT => "h", _ => "-" }',
    "variant field": 'o = Val { v: s }; match o { Val { v: PAT } => "h", _ => "-" }',
    "struct field": 'p = P { v: s, w: 0 }; match p { P { v: PAT } => "h", _ => "-" }',
    "tuple element": 'match (s, 0) { (PAT, _) => "h", _ => "-" }',
    "slice `[p, ..]`": 'v = [s, "q"]; match v { [PAT, ..] => "h", _ => "-" }',
    "slice `[.., p]`": 'v = ["q", s]; match v { [.., PAT] => "h", _ => "-" }',
}

# ---- a value that may be absent under the pattern, per type (`null` first, then a present one)
NULL_TYPES = {
    "integer": "0", "float": "0.0", "text": '""', "boolean": "false", "character": "'a'",
    "E": "A", "V": "Q", "R": "R { k: 0 }", "vector<integer>": "[]",
}
NULL_POS = {
    "arm": 'match x { null => "h", _ => "-" }',
    "variant field": 'o = Val { v: x }; match o { Val { v: null } => "h", _ => "-" }',
    "struct field": 'p = P { v: x, w: 0 }; match p { P { v: null } => "h", _ => "-" }',
    "tuple element": 'match (x, 0) { (null, _) => "h", _ => "-" }',
    "slice `[p, ..]`": 'v: vector<TYPE?> = [x, x]; match v { [null, ..] => "h", _ => "-" }',
    "slice `[.., p]`": 'v: vector<TYPE?> = [x, x]; match v { [.., null] => "h", _ => "-" }',
}


def null_cells():
    """`null` takes the absent value and nothing else, of every type at every position."""
    for ty, present in NULL_TYPES.items():
        pre = (
            "enum E { A, B }\nenum V { Q, W { n: integer } }\nstruct R { k: integer }\n"
            f"enum O {{ Nope, Val {{ v: {ty}? }} }}\nstruct P {{ v: {ty}?, w: integer }}\n"
        )
        for pos, body in NULL_POS.items():
            src = (
                f"{pre}fn f(x: {ty}?) -> text {{\n  {body.replace('TYPE', ty)}\n}}\n"
                f'fn main() {{ a = f(null); b = f({present}); println("{{a}} {{b}}"); }}\n'
            )
            yield "null", ty, pos, src, "h -"


FAMILIES = {
    "integer": (INT_PRE, "integer", "x", INT_KINDS, INT_POS, [str(i) for i in INTS], INTS),
    "enum": (ENUM_PRE, "E", "e", ENUM_KINDS, ENUM_POS, ENUMS, list(range(len(ENUMS)))),
    "text": (TEXT_PRE, "text", "s", TEXT_KINDS, TEXT_POS, TEXTS, list(range(len(TEXTS)))),
}


def cells():
    """Yield (family, kind, position, source, expected line)."""
    for fam, (pre, ty, name, kinds, poss, inputs, keys) in FAMILIES.items():
        for pos, body in poss.items():
            for kind, hits in kinds.items():
                # The calls are bound first: a struct literal inside a format hole is its own
                # subject, and a cell asks one question.
                binds = " ".join(f"r{k} = f({arg});" for k, arg in enumerate(inputs))
                holes = " ".join(f"{{r{k}}}" for k in range(len(inputs)))
                src = (
                    f"{pre}fn f({name}: {ty}) -> text {{\n  {body.replace('PAT', kind)}\n}}\n"
                    f'fn main() {{ {binds} println("{holes}"); }}\n'
                )
                expected = " ".join("h" if k in hits else "-" for k in keys)
                yield fam, kind, pos, src, expected
    yield from null_cells()


def run_cell(loft, modes, path, expected):
    """One verdict for the cell over every mode, and the first diagnostic line seen."""
    verdicts, note = [], ""
    for mode in modes:
        env = {**os.environ, "LOFT_TIMEOUT": "90"}
        try:
            p = subprocess.run(
                [loft, mode, path], capture_output=True, text=True, timeout=200, env=env, check=False
            )
        except subprocess.TimeoutExpired:
            verdicts.append("refused")
            note = note or "timed out"
            continue
        diag = next((l for l in p.stderr.splitlines() if l.startswith(("error", "panic"))), "")
        if p.returncode != 0:
            verdicts.append("refused")
            note = note or diag
        elif p.stdout.strip() == expected:
            verdicts.append("ok")
        else:
            verdicts.append("WRONG")
            note = note or f"printed `{p.stdout.strip()}`, expected `{expected}`"
    verdict = verdicts[0] if len(set(verdicts)) == 1 else "/".join(verdicts)
    return verdict, note


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--loft", default="target/release/loft")
    ap.add_argument("--modes", default="interpret,native", help="backends, comma-separated")
    ap.add_argument("--list", action="store_true", help="each cell that is not ok, with its diagnostic")
    ap.add_argument("--keep", metavar="DIR", help="write the cell programs here and keep them")
    ap.add_argument("--jobs", type=int, default=3)
    args = ap.parse_args()
    modes = ["--" + m.strip("-") for m in args.modes.split(",")]

    out = args.keep or tempfile.mkdtemp(prefix="pattern_matrix_")
    os.makedirs(out, exist_ok=True)
    work = []
    for n, (fam, kind, pos, src, expected) in enumerate(cells()):
        path = os.path.join(out, f"cell_{n:03d}.loft")
        with open(path, "w", encoding="utf-8") as f:
            f.write(src)
        work.append((fam, kind, pos, path, expected))
    with ThreadPoolExecutor(args.jobs) as ex:
        results = list(ex.map(lambda w: run_cell(args.loft, modes, w[3], w[4]), work))

    table, count = {}, {}
    for (fam, kind, pos, path, _), (verdict, note) in zip(work, results):
        table[(fam, kind, pos)] = verdict
        count[verdict] = count.get(verdict, 0) + 1
        if args.list and verdict != "ok":
            print(f"{fam:8s} {pos:18s} {kind:16s} {verdict:8s} {note[:150]}  [{os.path.basename(path)}]")
    if not args.list:
        tables = [(fam, kinds, poss) for fam, (_, _, _, kinds, poss, _, _) in FAMILIES.items()]
        for fam, kinds, poss in [*tables, ("null", NULL_TYPES, NULL_POS)]:
            print(f"\n**{fam}**\n")
            print("| pattern | " + " | ".join(poss) + " |")
            print("|---|" + "---|" * len(poss))
            for kind in kinds:
                shown = kind.replace("|", "\\|")
                print(f"| `{shown}` | " + " | ".join(table[(fam, kind, pos)] for pos in poss) + " |")
    total = sum(count.values())
    print("\n" + ", ".join(f"{v} {k}" for k, v in sorted(count.items())) + f" of {total} cells", file=sys.stderr)


if __name__ == "__main__":
    main()
