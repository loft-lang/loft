<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q3: a vector that holds struct literals, the alternatives measured

Ruling `Q3` of [the validation pass](validation.md#rulings-the-owner-makes): the formatter
writes a vector one element per line as soon as it holds a struct literal, whatever its
size — `args: [buf, ir::NdInt { n: 0 }]` takes four lines.  Each alternative was built as a
setting of one variant of the formatter and run over the 736 files that hold such a vector
(4,519 vectors), and the two rules the owner set for an enum definition were tried on this
structure.  Measured on the build of commit `5dc5ddbcf`.

## The alternatives

Each is the condition under which `render_container` (`tools/fmt/whole.loft`) lets a `[…]`
that holds a struct literal try the line; a vector that does not qualify, or does not fit,
is one element per line.

| | Rule |
|---|---|
| **A** | never: one element per line — what the formatter does now |
| **B** | when it fits |
| **B2** | when no element spans lines, and it fits |
| **E 3,2** | at most three elements, each literal of at most two fields, no element that spans lines, and it fits — the enum's bounds |
| **E 4,4** | the same at four elements and four fields — bounds read off the table below, which keep 98% of what is written on one line |
| **W 60** | when the vector itself is at most 60 columns, no element spans lines, and it fits — `rustfmt`'s shape |

## What each one changes

Vectors whose line structure comes out as it was written:

| Tree | Vectors | A | B | B2 | E 3,2 | E 4,4 | W 60 |
|---|---:|---:|---:|---:|---:|---:|---:|
| code that is not a test | 3,189 | 13 | 2,628 | **2,628** | 2,259 | 2,577 | 2,139 |
| test programs | 1,330 | 560 | 1,138 | **1,139** | 1,020 | 1,120 | 1,101 |
| **all** | **4,519** | 573 | 3,766 | **3,767** | 3,279 | 3,697 | 3,240 |

The lines they take (3,738 as written in the code, 1,824 in the tests):

| Tree | A | B | B2 | E 3,2 | E 4,4 | W 60 |
|---|---:|---:|---:|---:|---:|---:|
| code that is not a test | 15,799 | 7,040 | 7,070 | 8,223 | 7,292 | 8,886 |
| test programs | 3,806 | 1,747 | 1,771 | 2,121 | 1,894 | 2,099 |

Today's rule is the largest single source of the growth the census shows: it leaves 13 of
the code's 3,189 vectors as they are and writes four times their lines.  No alternative
reaches the lines as written, because 483 of the code's vectors sit on a line wider than 100
columns and are broken by any rule.

## The owner's two rules, tried on this structure

**Rule 1 — kind, count, then fit — finds no bound here.**  Of the vectors that fit a line:

| Code that is not a test | 1 field | 2 | 3 | 4 | 5 or more |
|---|---:|---:|---:|---:|---:|
| 1 element | 596 / 0 | 475 / 1 | 137 / 0 | 82 / 0 | 28 / 1 |
| 2 | 557 / 0 | 16 / 0 | 1 / 0 | | |
| 3 | 592 / 0 | 3 / 0 | | | |
| 4 | 101 / 0 | | | | |
| 5 or more | 26 / 0 | | | | |

*written on one line / written broken; fields of the widest literal.*

2,614 of the 2,616 are written on one line, at every count and every size, up to 94 columns
wide.  An enum had a count where the trees switch layout; a vector has none, so a bound can
only rewrite vectors that are on one line and recovers nothing: the enum's bounds break 369
of them in the code and 123 in the tests, four and four break 51 and 21, and 60 columns
breaks 489 and 58.  In the tests 130 vectors that would fit are written broken; they are 15
to 27 columns wide — small tables the author stacked — and no bound tells them from the
ones left inline.

What rule 1 does keep is the kind: the rule is for a vector that holds struct literals; a
vector of scalars is packed to the width, as now.

**Rule 2 — an element that spans lines breaks what holds it — fits.**  B2 against B: 15
vectors in the code and 12 in the tests are laid out differently, 30 and 24 lines more, and
the count of vectors left as written does not move.  It removes `}), 2];` (`D7`).

## The premises, probed

- **"It is how the tree is written."  Holds**, more strongly than for any ruling so far:
  99.9% in the code, 90% in the tests.
- **"`rustfmt` does it."  Holds in kind, not in number.**  `rustfmt` keeps
  `[P { a: 1, b: 2 }, P { a: 3, b: 4 }]` on one line and breaks an array wider than 60
  columns.  loft code builds syntax trees in vectors (`args: [a, ir::NdInt { n: 0 }]`) and
  writes them wider: a fifth of the one-line vectors in the code pass 60 columns.
- **"Today's rule is at least applied alike."  Does not hold** (`D8`): a literal is
  recognised by a type name with a lower-case letter, so `[P { a: 1 }]` stays inline where
  `[Pt { a: 1 }]` is broken.  405 vectors in the tests escape today's rule that way.

## The literal that holds a literal

The same line of the formatter breaks a struct literal one field per line when a field's
value is itself a struct literal (`Q { p: Pt { a: 1, b: 2 }, n: 5 }` takes four lines).
Run with B2 extended to it: of the 969 such literals in the code 422 come out as written
against 233, of the 800 in the tests 385 against 222, and 47 more vectors do.

## Recommendation

**Ruled (owner, 2026-12-11): B2, for the vector and for the literal that holds a literal: it stays on one line when no
element spans lines and it fits; otherwise one element per line.**  The trees give no count
to state, so the precise part of this rule is its kind and rule 2, and the width is what
decides.  It leaves 3,767 of 4,519 vectors as written where today's rule leaves 573.

E at 4 and 4 is the choice if a stated bound is wanted here as well: it costs 72 vectors
now written on one line.  The enum's bounds and the 60-column bound each cost about 500.

## Re-running it

One variant reads the bounds from the environment: the greatest number of elements, the
greatest number of fields of a literal, whether an element that spans lines is refused, and
the greatest width of the vector itself.  Each file is formatted through the harness
(`LOFT_FMT_FILE=<file> LOFT_FMT_PRINT=1 loft --interpret <variant>.loft`); a vector counts
as left as written when its lines, with white space, commas and comments removed, are the
lines of the source.
