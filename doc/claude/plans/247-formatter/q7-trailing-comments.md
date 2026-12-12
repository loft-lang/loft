<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q7: trailing comments in a column

Ruling `Q7` of [the comment rules](comments.md#rulings-the-owner-makes): a comment after
code on its line — one space after the code, or lined up with the comments on the lines
around it?  This rule moves spaces only, so nothing was built: each alternative was
computed from the source, comment by comment, as the gap it would write, and compared with
the gap that is written.  The formatter today, `rustfmt` and `gofmt` were each run on one
probe file.  Measured on commit `f7f38ce73`.

## What is written now

A trailing comment is a `//` comment with code before it on its line.  A *run* is two or
more of them on consecutive lines of the same kind; a *column* is a run whose comments
start at one column although the code before them differs in length.

| | Code CI checks | `tools/` | Tests |
|---|---:|---:|---:|
| lines | 290,528 | 13,568 | 80,881 |
| trailing comments | 77 | 234 | 380 |
| … one space after the code | 68 | 10 | 119 |
| … on a field, a variant or a list element | 58 | 61 | 2 |
| … on a statement | 19 | 167 | 370 |
| … after an opening brace or an unfinished expression | 0 | 6 | 8 |
| runs | 12 | 38 | 81 |
| … written as a column | 0 | 12 | 43 |
| … of those, on statements | — | 10 | 42 |

"Code CI checks" is `selfhost/src` and the source of `lib/`; `default/` has one trailing
comment, the cells and kernels none.

Two styles, split by tree.  The code the check runs over writes one space and no column:
11 runs, 45 lines — the longest is the 18 fields at `selfhost/src/ir.loft:304` — are
written ragged.  The demos under `tools/` and the tests pad by hand: 55 columns, 52 of
them on statements.  A hand-made column is rarely at the nearest column: of the 168 lines
in one, 17 have the comment one space after the longest line, 57 two spaces, 94 further.

## The alternatives

- **A — one space after the code, never a column.**  What the formatter does today.
- **B — every run is a column**, one space after its longest line.  `gofmt`.
- **C — a run of fields, variants or list elements is a column; a comment on a statement
  takes one space.**  `rustfmt`.
- **D — a run of fields or variants in a definition is a column; anything else one
  space.**  The owner's enum rule 1 tried here: a kind and a count.
- **K — the gap is left as written.**

Comments that come out with the gap they are written with:

| | Code CI checks (77) | `tools/` (234) | Tests (380) |
|---|---:|---:|---:|
| **A** | 68 | 10 | 119 |
| B | 37 | 10 | 106 |
| C | 39 | 11 | 119 |
| D | 39 | 11 | 119 |

What each does to the 55 hand-made columns, and to the width:

| | Columns that stay a column | Comment lines past 100 columns, checked code |
|---|---|---:|
| as written | 55 | 6 |
| **A** | 0 | 6 |
| B | 55, 49 of them moved to the nearest column | 12 |
| C, D | 2 | 12 |
| K | 44 of the 52 that could be followed | 6 |

K is not a format: two writers' files differ after it.  And where the formatter closes up
hand-padded code on the lines of a column, the code moves unevenly and the kept gap leaves
a column that no longer lines up — 8 of the 12 in `tools/`, none of the 40 that could be
followed in the tests.

## Premises

- **"`rustfmt` does not align."  Does not hold.**  It lines up the comments of consecutive
  commented elements in every list — struct fields, enum variants, parameters, arguments,
  match arms, array elements — and stops the run at an element without one.  It does not
  align comments on statements.  `gofmt` aligns both.
- **"The tree has 83 trailing comments and pads 15."  Restated.**  The checked code has 77
  and pads 9; all trees together have 692.
- **"Too rare to carry a rule."  Holds for the checked code** — one trailing comment in
  3,800 lines — **not for the demos and tests**, one in 150.
- **"A column makes a one-line change rewrite its neighbours."  Holds.**  A fourth, longer
  variant added to a three-variant enum with comments is 3 lines removed and 4 added under
  `rustfmt`; under A it is 1 added.
- **"Writers want the column where `rustfmt` gives one."  Does not hold here.**  Runs on
  fields, variants and list elements: 10 in the checked code, none a column; 12 in
  `tools/`, 2 of them a column.  The columns writers do make are on statements (52 of 55),
  which only B keeps, and B leaves 6 of the 55 where they are.
- **"One space" against two.**  198 trailing comments are written with one space, 77 with
  two, 412 with more, 5 with none.

## How the two enum rules fit

*Kind, count, then fit* is alternatives C and D.  It finds no kind for which a column is
what is written: the candidate kind, the commented fields of a definition, is written
ragged in every run of the checked code.  *An element that is more than one line by nature
breaks what holds it* does not apply — a trailing comment is one line; a statement the
formatter breaks over lines keeps its comment after the last line
([comments.md](comments.md) rule 5).

## Next to this ruling

A comment after an opening brace — `if a > 0 {   // why` — is not kept there: the
formatter makes it the first line of the block, as `rustfmt` does.  Four sites, none in
the checked code.

## Recommendation

**Ruled (owner, 2026-12-11): A.**  One space, never a column.  It is what the checked code
writes (68 of 77), it costs no line of width and a one-line change stays one line.  C is `rustfmt`'s rule, and
this ruling leaves it: C rewrites 29 more comments in the checked code
than A, doubles the comment lines past 100 columns, and gives the demos and tests nothing —
their columns are on statements.  The cost of A is the 55 hand-made columns in `tools/`
and the tests, which no rule but B keeps and B moves.
