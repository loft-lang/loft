<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q8: blank lines between top-level items and around a section marker

Ruling `Q8` of [the comment rules](comments.md#rulings-the-owner-makes): where does the
formatter put a blank line itself, and where is it the writer's?  This rule moves blank
lines only, so nothing was built: every pair of neighbouring top-level items and every
section marker was counted from the source.  Whether an item spans lines is taken as the
rulings `Q1`–`Q4` leave it — a named `fn` with a body and a struct of two or more fields
do, whatever the source has — and that prediction was checked against the built variant of
those rulings: 13,724 of 13,805 items right.  Measured on commit `3edebbe87`.

## What the formatter does now

A run of blank lines becomes one; a blank line after an opening brace, before a closing
brace and at the end of the file is taken out; none is put in.  `rustfmt` does exactly the
same on the same probe.  So today a blank line is the writer's, zero or one.

## Between two top-level items

Blank lines written between two neighbouring items, the comment above the second counted
as part of it:

| The pair | | `selfhost/src`, `lib` | `default/` | `tools/` | Cells, kernels | Tests |
|---|---|---:|---:|---:|---:|---:|
| a body spans lines | none | 65 | 150 | 48 | 501 | 2,241 |
| | one | 11,217 | 81 | 434 | 294 | 4,486 |
| | more | 23 | 1 | 0 | 0 | 8 |
| a declaration with attribute lines, no body | none | 5 | 419 | 0 | 0 | 3 |
| | one | 38 | 49 | 15 | 0 | 2 |
| one line each, the same kind | none | 2,835 | 28 | 169 | 39 | 89 |
| | one | 39 | 1 | 13 | 0 | 9 |
| one line each, different kinds | none | 2 | 3 | 0 | 19 | 19 |
| | one | 62 | 0 | 12 | 0 | 10 |

Three ways of writing, by tree.

- **The compiler and the libraries put one blank line wherever a body spans lines**:
  11,217 of 11,305 pairs.  The 65 without one are in 6 files, 58 of them in
  `lib/lexer.loft` and `lib/parser.loft`.  Runs of `use` lines and constants are packed.
- **`default/` packs.**  Its declarations with `#rust` and `#loft` lines stand in families
  with no blank line inside a family (419 of 468), and it packs under doc comments too.
- **The cells and the tests pack one-line items** — `fn a() -> integer { 1 }`, a struct on
  a line.  Of their 2,742 packed pairs, 1,639 are two items written on one line each, which
  `Q4` now breaks over three or more lines.

## The alternatives

- **A — the writer's, zero or one.**  Today, and `rustfmt`.
- **B — one blank line between any two items.**
- **C — one where either item spans lines**, attribute lines counted; otherwise the
  writer's.  The plan's first recommendation.
- **C2 — one where either item has a body that spans lines; otherwise the writer's.**  A
  declaration with attribute lines is a one-line item.
- **D — C2, and one between one-line items of different kinds** (`use` then a constant).

Pairs that come out as written:

| | `selfhost/src`, `lib` (14,286) | `default/` (732) | `tools/` (691) | Cells, kernels (853) | Tests (6,867) |
|---|---:|---:|---:|---:|---:|
| A | 14,263 | 731 | 691 | 853 | 6,859 |
| B | 11,356 | 131 | 474 | 294 | 4,507 |
| C | 14,193 | 162 | 643 | 352 | 4,615 |
| **C2** | 14,198 | 581 | 643 | 352 | 4,618 |
| D | 14,195 | 547 | 643 | 333 | 4,599 |

What C2 adds: 65 lines to the compiler and the libraries, 150 to `default/` (2.7%), 48 to
`tools/`, 501 to the cells and kernels (7.4%), 2,241 to the tests (2.8%).

## Around a section marker

A section marker is a comment that opens with a run of rule characters
(`src/lsp.rs::is_section_marker`).

| | `selfhost/src`, `lib` | `default/` | `tools/` | Tests |
|---|---:|---:|---:|---:|
| markers between top-level items | 253 | 41 | 75 | 294 |
| … a blank line above | 246 | 21 | 73 | 146 |
| … a blank line below | 211 | 17 | 49 | 87 |
| … a comment touches it below | 40 | 24 | 26 | 165 |
| … both above and below | 208 | 17 | 49 | 83 |
| markers inside a body | 11 | 0 | 39 | 723 |
| … a blank line below | 1 | — | 0 | 4 |

- **M0 — the writer's.**
- **M1 — one blank line above and one below** a marker between top-level items.
- **M2 — one above; below is the writer's.**
- A marker inside a body is a label on the code under it — 5 of 773 have a blank line
  below — and no alternative touches it.

## Premises

- **"The formatter inserts no blank line anywhere."  Holds**, and neither does `rustfmt`:
  C2 and M2 are rules `rustfmt` does not have.
- **"One blank line between items that span lines is what the tree writes."  Holds where
  the code is written to be read** (99.2% in the compiler and the libraries) **and not in
  `default/`, the cells and the tests**, which pack.
- **"An item with attribute lines spans lines."  Does not hold as a rule.**  C puts 419
  blank lines into the families of `default/`; C2 leaves them.
- **"The packed pairs are a choice to pack."  Holds for 665 of the 2,742 in the cells and
  tests**, where both items are written over lines.  In 1,639 both were one line each, and
  in 438 one of the two was.
- **"A marker has a blank line on both sides."  Holds above** (246 of 253) **and not
  below**: 40 markers in the compiler head a comment that touches them.
- **`Q6` as worded puts a blank line above every comment block that documents a
  declaration.**  It was measured for the 42 blocks whose blank line moves.  As a rule for
  every block it would add 368 lines to `default/`; under C2 the blank line above a block
  follows the rule for the item the block belongs to.

## How the two enum rules fit

*Kind, count, then fit*: C2 is a kind rule — an item with a body that spans lines — with
no count and no fit; D adds a second kind test and changes 75 pairs for it.  *An element
that is more than one line by nature breaks what holds it* is the same thought one level
up: an item that spans lines is set apart from its neighbours.

## Recommendation

**Ruled (owner, 2026-12-11): C2 for the items, M2 for the markers.**  One blank line between two top-level items when
either has a body that spans lines, above the comment that belongs to the second; one
above a section marker between top-level items; everywhere else the blank line is the
writer's, zero or one.  It is what the compiler writes in all but 4 places, it keeps the
families of `default/` and the runs of `use` and constants together, and it follows from
`Q4`: a run of one-line functions that `Q4` breaks is no longer a run of one-line items.
The cost is that the formatter now puts lines in — 2,742 in the cells and the tests, 150
in `default/` — where `rustfmt` would leave the packing.  A is the alternative that costs
nothing and rules nothing.
