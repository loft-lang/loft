<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q2: the variants of an enum, the alternatives measured

Ruling `Q2` of [the validation pass](validation.md#rulings-the-owner-makes): are the
variants of an enum definition written one per line, packed to the width, or on one line
when they fit?  Each alternative was built as a variant of the formatter and run over every
file that defines an enum (185 files, 254 definitions), and each premise was probed.
Measured on the build of commit `2ad4dc439`.

## The alternatives

Each is one function, `render_enum`, called for the `{` that follows `enum Name`
(`tools/fmt/whole.loft` sends that group to the struct-definition branch today).

| | Rule |
|---|---|
| **A** | one variant per line, always — what the formatter does now, and its rule for a struct's fields |
| **B** | an enum whose variants all have no fields, and that holds no comment, is packed to the width like a vector of scalars; any other enum is A |
| **C** | inside any enum, a run of variants with no fields is packed to the width; a variant with fields, and a comment, takes its own line |
| **D** | the whole definition on one line when it fits and holds no comment; otherwise A |
| **E** | on one line when it has at most *N* variants, each with at most *M* fields, holds no comment and no variant that spans lines, and fits; otherwise A |

E is the owner's shape for this definition ([validation.md § Rulings](validation.md#rulings-the-owner-makes)):
what it holds and how many, and then that it fits — not that it fits alone.
It was built with *N* and *M* as parameters and run at three settings.  A variant that is
more than one line by nature breaks the definition whatever the bounds say: `enum E { A { x:
integer, // why ⏎ y: integer }, B }` comes out one variant per line under D and E alike.

```loft
// A                    // B and C                 // D
enum Hue {              enum Hue {                 enum Hue { Red, Green, Blue }
  Red,                    Red, Green, Blue,
  Green,                }
  Blue,
}
```

C on an enum that mixes the two kinds:

```loft
enum Tok {
  // punctuation
  Colon, Scope, Dot, DotDot, Comma, LBrace, RBrace, LParen, RParen, LBracket, RBracket, Semi, Bang,
  Ne, Plus, PlusEq, Minus, MinusEq, Star,
  // names
  Ident { name: text },
  Int { v: integer, zero: boolean },
  LineEnd, Bad, End,
}
```

## What each one changes

Enum definitions whose line structure comes out as it was written (spacing and a trailing
comma added are not counted as a change):

| Tree | Definitions | A | B | C | D | E 2,2 | E 3,1 | E 3,2 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `selfhost/src` | 13 | 11 | 11 | 7 | 10 | 11 | 11 | 11 |
| `lib/` | 5 | 5 | 2 | 2 | 3 | 5 | 3 | 3 |
| `default/` + `tools/` | 14 | 14 | 10 | 8 | 5 | 14 | 13 | 13 |
| **code that is not a test** | **32** | **30** | 23 | 17 | 18 | **30** | 27 | 27 |
| `selfhost/front/cells` + `selfhost/kernels` | 57 | 1 | 1 | 1 | 54 | 35 | 42 | 53 |
| `tests/scripts` + `tests/docs` | 165 | 76 | 56 | 55 | 98 | 89 | 97 | 100 |
| **test programs** | **222** | 77 | 57 | 56 | 152 | 124 | 139 | **153** |
| **all** | **254** | 107 | 80 | 73 | 170 | 154 | 166 | **180** |

*E N,M*: at most *N* variants of at most *M* fields each.

The two trees disagree, and each agrees with itself.  Code that is not a test writes an enum
one variant per line — also the twelve that would fit a line (`Ordering`, `Format`,
`FileResult`, `CoroutineStatus`, `Level`, `Status`, the formatter's own `Node`).  A test program writes it on
one line (`enum Hue { Red, Green, Blue }`) because the enum is scaffolding there.

What the one-line enums have in common is what E states.  Of the 139 definitions written on
one line, none has more than five variants, 132 have at most three, and none has a variant
of more than two fields; their median width is 49 columns.  The seven definitions in the
trees with a variant of three fields or more that would still fit a line are all written
one variant per line.  So E at 3 and 2 leaves more definitions as written than D does, and
rewrites three in the code that is not a test (`Ordering`, `Level`, `Status`, each three
variants without fields) where D rewrites twelve.

The two definitions A does not leave as written:

- `selfhost/src/lex.loft` `Tok` — the one enum in code that is not a test whose plain
  variants are packed in rows: 92 variants in 32 lines.  A writes 102 lines; C writes 31.
- `selfhost/src/syntax.loft` `Syn` — changed by all four alike (115 lines to 289), and not by
  this ruling: 28 of its variants are wider than 100 columns and are broken one field per
  line (`Q10`).

The lines an alternative writes for all the definitions of a tree:

| Tree | As written | A | B | C | D | E 2,2 | E 3,2 |
|---|---:|---:|---:|---:|---:|---:|---:|
| code that is not a test | 709 | 953 | 925 | 713 | 902 | 953 | 941 |
| `selfhost` cells and kernels | 63 | 257 | 247 | 247 | 72 | 149 | 77 |
| tests | 464 | 1,027 | 708 | 702 | 520 | 759 | 587 |

## The premises, probed

- **"A token enum should pack like a vector of scalars" — the recommendation this plan
  started with.  Does not hold.**  It rested on `Tok`.  The larger plain enum next to it,
  `selfhost/src/lower.loft` `Code` (161 variants, 216 lines, 53 comment lines), is written
  one per line, and C rewrites it to 100 lines.  C leaves 17 of the 32 definitions as written
  where A leaves 30.
- **"Packing costs a diff."  Holds.**  One variant added in the first row of `Tok`: A's
  output changes by 1 line; C's by 4 removed and 4 added, every row after the insertion
  until the next comment.
- **"A comment on a variant needs the variant's own line."  Holds, and it is common.**
  14 of the 32 definitions outside the tests hold a comment; 1 of the 222 in the tests does.
  Under B and D a first comment added to an enum re-lays the whole definition (a
  three-variant enum: D from 1 line to 6, B from 3 to 6).
- **"It is `rustfmt`'s rule."  Holds.**  `rustfmt` writes `enum Hue { Red, Green, Blue }`
  over five lines, keeps a short variant with fields on one line (`Num { v: i64 },`) and
  breaks a wide one a field per line.
- **"It is the struct rule."  Holds.**  The formatter writes `struct P { x: integer,
  y: integer }` over four lines; a definition has one layout whatever it defines.  D for
  enums alone would be the only definition that stays inline, so D is a ruling on `Q4` too.

## What it costs

- **A**: 194 lines added to the 50 test cells and kernels under `selfhost/` (their one-line
  enums take four or five lines each), and `Tok` grows by 70 lines.  Nothing else in the
  code that is not a test moves.
- **D**: rewrites 12 of the 32 definitions outside the tests into one line, the standard
  library's among them, and gives a definition two layouts that a comment or one more
  variant switches between.
- **B, C**: leave no more definitions as written than A in any tree, and fewer than D in
  the tests.
- **E**: a definition has two layouts, and the bound is where it switches: a fourth variant
  added to a one-line enum of three, or a first comment, rewrites 1 line into 6.  Under A
  either is a diff of one line.  At 3 and 2 it puts `Ordering`, `Level` and `Status` on one
  line; at 2 and 2 it moves nothing in the code that is not a test and breaks 19 of the
  cells' 54 one-line enums.

## Recommendation

**Ruled (owner, 2026-12-11): E, with the bounds at 3 and 2: an enum of at most three variants, each of at most two fields, with no
comment, stays on one line when it fits; every other enum is one variant per line.**  It
leaves 180 of the 254 definitions as written, against 107 for A and 170 for D, and it is the
only alternative that is right for both trees: the large and the commented enums of the code
stay one per line (27 of 32, with `Tok` and `Syn` the other two), and a test's scaffolding
enum stays on its line (153 of 222).  The bounds are read from how the trees are written, not
chosen: seven of the 139 one-line definitions pass them, all by having four or five
variants.

A is the choice if one layout for a definition is valued above the cells' brevity; it was
the recommendation before E was built.  E at 2 and 2 is the choice if the standard library's
three-variant enums must not move.  D, B and C lose to E in every tree.

Packing is withdrawn whichever is ruled: the plan's first recommendation, to pack variants
without fields like scalars, rested on `Tok` alone.

## Re-running it

`render_enum` in each variant is the rule in the table; E reads its two bounds from the
environment, so one build gives every setting.  Each file is formatted with a
variant through the harness
(`LOFT_FMT_FILE=<file> LOFT_FMT_PRINT=1 loft --interpret <variant>.loft`); a definition
counts as left as written when its lines, with white space, commas and comments removed,
are the lines of the source.
