<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 — the families of the whole language

[p1-inventory.md](p1-inventory.md) cuts the surface of the two latest cycles into the eleven
families passes P2–P12 cross.  This page is the list for the WHOLE language: every formal rule
assigned to exactly one family, every catalogue feature beside it, and what examination each
family has had.  It is what the owner's directive asks for
([STABILITY_ROADMAP.md § The owner's directive](../../STABILITY_ROADMAP.md)): a family is
locked when its crossing set has been crossed with nothing left open, and the base language is
a list of families.  Which families ARE the base is the owner's call; § The rings is a
proposal.

## How it was built

- **Rules**: the 668 rules `scripts/rule_tags.py` reads from `doc/claude/formal/`, each
  assigned once.  A family is whole formal chapters, plus the named rules of the three
  chapters that hold several subjects (`types.md`, `operational.md`, `grammar.md`) and a few
  rules that sit in one chapter and belong to another family's surface.  The column `rules`
  below is that definition.
- **Features**: the 128 entries of the catalogue (`index/features.json`), by reading.  **No
  catalogue entry cites a rule** — 0 of 128 bodies carry an `@FR-` tag — so this half is a
  judgement, and a catalogue entry that named its family would make it a lookup.
- **`cited`**: rules a `src/` site cites.  **`cells`**: rules with at least one cell in the
  language suite, and the cells under them.  **`pairs`**: how many of the other 19 surface
  families this one has a row with in the crossings ledger
  ([RULE_CROSSINGS-history.md](../../RULE_CROSSINGS-history.md), 254 rows).
- Measured on main at `0526fcd0e`, the suite at `b98eece` (2026-12-03).

## The families

| # | Family | Rules it holds | n | cited | with cells / cells | pairs | Catalogue |
|---|---|---|---:|---:|---:|---:|---|
| 1 | Types and conversion | `types.md` C-, I-, T-, W- (less C-Never, C-Tuple, T-Recursive, T-Chk-Lam) | 25 | 25 | 18 / 43 | 4 | F3 F4 F5 F45 F46 F97 F107 |
| 2 | Absence: null, `??`, `x?`, `x!`, narrowing | `types.md` N-, C-Never; `operational.md` E-Coalesce, E-Default, E-Null, E-NullArg, E-Uncomp*, E-Truthy*, E-And, E-Or, E-Assert; `layout.md` L-Null*; `grammar.md` G-Lex-Coal, G-Post-Default | 43 | 42 | 41 / 195 | 12 | F1 F2 F38 F96 F129 |
| 3 | Records and enums | `types.md` D-, T-Recursive; E-Field, E-Record, E-Is; L-Struct, L-Enum, L-Tuple, L-OutOfLine, L-Ref-Slot; F-Default-Field | 19 | 19 | 15 / 32 | 7 | F12 F13 F14 F15 F95 |
| 4 | Tuples | `tuples.md`; C-Tuple | 12 | 11 | 8 / 27 | 4 | F11 |
| 5 | Binding, copies and `&` | `binding.md` B-, Const-; E-Asgn*, E-Once; G-Amp-* | 35 | 30 | 29 / 187 | 11 | F18 F21 F106 |
| 6 | Ownership and store lifetime | `ownership.md`; `heap.md` | 74 | 66 | 58 / 331 | 12 | F104 F115 F119 F126 |
| 7 | Functions, calls and dispatch | `calls.md` (less F-Package, F-Visible, F-Surface, F-Default-Field); `dispatch.md` | 33 | 27 | 31 / 130 | 11 | F16 F17 F19 F20 F109 F122 |
| 8 | Closures and function values | `closures.md`; T-Chk-Lam | 15 | 14 | 15 / 72 | 5 | F22 F23 |
| 9 | Generics and interfaces | `interfaces.md` | 15 | 13 | 15 / 79 | 6 | F25 F26 F113 |
| 10 | Operators on a program's own type | `operators.md` | 17 | 15 | 15 / 37 | 2 | F37 F114 F124 |
| 11 | Expressions and evaluation order | the rest of `operational.md` (E-Op, E-Left, E-IfT, E-Seq, E-Eq, E-Index, …) and of `grammar.md` (G-Prec, G-Assoc, G-Lex-Num) | 15 | 9 | 13 / 33 | 6 | F27 F31 F37 |
| 12 | Matching | `matching.md`; `types.md` P-; `binding.md` P-Cap-*; G-Pat-* | 41 | 33 | 35 / 84 | 5 | F29 F30 F99 |
| 13 | Iteration and the combinators | `iteration.md` | 19 | 17 | 16 / 55 | 3 | F10 F24 F28 F32 F111 |
| 14 | Collections and slices | `collections.md` | 35 | 33 | 29 / 68 | 6 | F6 F7 F8 F9 F98 |
| 15 | Text and formatting | `formatting.md` | 20 | 17 | 13 / 33 | 3 | F35 F36 F94 F105 F125 |
| 16 | Generators | `coroutines.md` | 13 | 11 | 12 / 42 | 4 | F34 |
| 17 | `par` and parallel arms | `concurrency.md` | 12 | 12 | 5 / 13 | 3 | F33 |
| 18 | Modules, packages and libraries | F-Package, F-Visible, F-Surface; `paths.md`; `artifacts.md` | 13 | 12 | 8 / 21 | 0 | F47 F55 F87 F92 F101 F128 |
| 19 | Stored data: layout, images, upgrade | the rest of `layout.md`; `structures.md`; `allocator.md` | 51 | 47 | 16 / 28 | 2 | F93 F108 F123 F127 |
| 20 | Capabilities | `capabilities.md` | 8 | 8 | 8 / 19 | 0 | F82 |
| — | The cost layer: rewrites, facts, performance | `rewrites.md`; `facts.md`; `performance.md` | 153 | 135 | 113 / 305 | — | — |

**Outside the rules altogether** (catalogue entries with no formal chapter):

| Group | Catalogue | What that means for a pass |
|---|---|---|
| The standard library's services | F39 math, F40 files and directories, F41 environment and arguments, F42 JSON (one rule, `D-Json`), F43 random, F44 logging, `assert` and `panic`, F88 stack traces, F118 time | a probe's answer cannot be called a defect without a rule to hold it against; their contract today is STDLIB.md's prose and their tests |
| The tools | F48 the CLI, F49 REPL, F50 introspection, F51 debugger, F52 formatter, F53/F54/F102 the targets, F56 live reload, F89 the test runner, F100 and F110 the lints and suggestions, F103 `deliver` | a command-line surface, frozen by [COMPATIBILITY.md](../../COMPATIBILITY.md), not a language family |
| The implementation | the 37 `infra` entries (F57–F91, F116, F117, F120, F121) | not surface |

## What each family has had

The rule-led walk built the cells above.  The crossing pass has reached this much:

| Family | Crossing pass so far | Queued here |
|---|---|---|
| 1 Types and conversion | none | P14 |
| 2 Absence | none | P6 presence and narrowing; P9 (`N-Store`) |
| 3 Records and enums | none | P2 recursive types, P3 field links, P4 record update |
| 4 Tuples | none | P16 |
| 5 Binding, copies and `&` | `-> &T` (@PLN231 W0a) | P3, P4 (`B-Copy`), P9 (`B-View-Base`); six `B-RefType-Return` pairs owed from P0 |
| 6 Ownership and store lifetime | none of its own; most defects of every pass land here | P9 (`H-Write-Else`) |
| 7 Functions, calls and dispatch | declaration order (C4) | P8 recursion depth |
| 8 Closures and function values | none | P17 |
| 9 Generics and interfaces | default bodies (@PLN231 W0c), the generics lifts (W8a–W8d) | — |
| 10 Operators on a program's own type | none | P5 |
| 11 Expressions and evaluation order | none | P15 |
| 12 Matching | none | P7 match completeness |
| 13 Iteration and the combinators | the combinators over every source (@PLN231 W0d), the shared cursor (C10) | — |
| 14 Collections and slices | none | P10 (`Col-Unordered`, `contains`) |
| 15 Text and formatting | one rendering (C11) | — |
| 16 Generators | none | P18 |
| 17 `par` and parallel arms | context arguments (@PLN231 W0b) | — |
| 18 Modules, packages and libraries | none | P11 |
| 19 Stored data | none | P19 |
| 20 Capabilities | none | — |
| The cost layer | — | P12, and with each family it acts on |

## What the list says

1. **No family is locked.**  Every pass so far crossed one FEATURE, not a family: `-> &T` is
   one rule of family 5's thirty-five.
2. **Six families have no pass done**, and had none queued until 2026-12-07: types and
   conversion, tuples, closures, expressions, generators and stored data.  P2–P12 were cut
   from the last two cycles' additions, and these families' surface is older.  They have
   had the rule-led walk only.  They are P14–P19
   ([p14-older-families.md](p14-older-families.md)).
3. **Most family pairs have never been crossed.**  Of the 190 pairs of surface families, 53
   have a row in the crossings ledger and 137 have none.  Absence and ownership each meet 12
   of their 19 neighbours; operators meet 2, iteration and text 3, and modules and capabilities
   meet none.  P0 found 28 of 30 defects by putting a feature beside a neighbour, so this
   column is where a pass's yield is.
4. **Four families are thin under the walk itself**: `par` (5 of 12 rules have a cell), stored
   data (16 of 51), text and formatting (13 of 20), types and conversion (18 of 25).
5. **The standard library's services have no rules.**  Eight catalogue entries a program
   meets in its first hour — files, JSON, math, time — are held by prose and tests alone.
6. **The catalogue cannot be joined to the rules.**  No entry cites one.  A `family:` line in
   each feature issue would make this page's last column a generated one.

## A family's crossing set — what "crossed" counts

The directive needs a pass to end on a count.  With this list the count exists:

- **Neighbours**: one cell at least with each other family of its ring (below) — the family's
  value as the neighbour's operand, and the neighbour's as its own.  The `pairs` column is the
  starting position; a pass raises it to the size of the ring.
- **Idioms**: the rows of `00-vs-rust.html`, [OCAML_BAR.md](../../bars/OCAML_BAR.md) and
  [LUA_BAR.md](../../bars/LUA_BAR.md) that touch the family, each translated in its natural
  spelling.
- **Configurations**: every probe on every row of
  [STABILITY_METHOD.md § The feature crossing pass](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft).
- **Its own rules**: none left without a cell, and each crossing written into the formal text
  and the ledger.

A family is LOCKED when those four are complete with nothing open.  A defect found is fixed
inside the pass and does not reopen what was crossed before it.

## The rings — a proposal for the owner

| Ring | Families | Why |
|---|---|---|
| **1 — the base** | 1–15 and 18 | what any program writes: values, absence, records, binding, ownership, calls, closures, generics, operators, expressions, matching, iteration, collections, text, and how files become a program.  515 of the 668 rules are surface; these hold 431, ring 2 holds 76 |
| **2 — locked after the base** | 16 generators, 17 `par`, 19 stored data | each rests on ring 1 (a generator's frame, a worker's stores, a record's layout) and is used by fewer programs; `par` and stored data are also the two thinnest under the walk |
| **outside** | 20 capabilities; the cost layer; the tools; the services until they have rules | the capability chapter calls itself aspirational; a rewrite is crossed with the family it acts on (P12) and promises speed, not meaning; a tool is a CLI surface |

A suggested order inside ring 1, by where the neighbours are missing and the surface is
oldest: 1 types and conversion, 11 expressions, 4 tuples, 8 closures, then the families
P2–P11 already open.  As queued, the four are P14–P17 and follow P12, since P2–P5 had
run by then; taking one of them before P6 is the owner's call.

## See also

[README.md](README.md) · [p1-inventory.md](p1-inventory.md) · [p0-premise.md](p0-premise.md) ·
[../../formal/README.md](../../formal/README.md) · [../../RULE_CROSSINGS.md](../../RULE_CROSSINGS.md)
