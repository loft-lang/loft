<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q1: a block of one statement, the alternatives measured

Ruling `Q1` of [the validation pass](validation.md#rulings-the-owner-makes): does
`if k == 88 { break; }` stay on one line, or is it broken over three?  Each alternative was
built as a variant of the formatter and run over the trees, and each premise the
recommendation rested on was probed.  Measured on the build of commit `98c9862de`.

## The alternatives

Each is one condition in `render_block` (`tools/fmt/whole.loft`): when a block that is not a
function body, holds no nested block and no comment, and fits the line, stays inline.

| | Rule | Inline when |
|---|---|---|
| **A** | a statement takes its own line; a value stays inline | the block holds no `;` |
| **B** | one statement stays inline — what the formatter does now | the block holds at most one `;` |
| **C** | the author's choice is kept | as B, and the block was written on one line |
| **D** | A, but a lone jump stays inline (`{ break; }`, `{ continue; }`, `{ return x; }`) | no `;`, or one `;` after `break`, `continue` or `return` |

On one function, written partly inline and partly broken:

```loft
// A                           // B                                // D
for x in v {                   for x in v {                        for x in v {
  if x == 88 {                   if x == 88 { break; }               if x == 88 { break; }
    break;                       t += x;                             t += x;
  }                            }                                   }
  t += x;                      if t > 100 { return 0; }            if t > 100 { return 0; }
}                              while t > 50 { t -= 1; }            while t > 50 {
if t > 100 {                                                         t -= 1;
  return 0;                                                        }
}
while t > 50 {
  t -= 1;
}
```

`s = if t > 3 { 1 } else { 2 };` stays on one line under all four.  C writes whichever of
these the author wrote, block by block.

## What each does to the trees

Hunks the formatter changes, all rules together; only the block rule differs between rows.
*Joined* is a block the author broke and the formatter puts on one line; *broken* the
reverse.  *Lines* is the formatted size.

| Tree (files, lines as written) | | Hunks | Joined | Broken | Lines |
|---|---|---:|---:|---:|---:|
| `selfhost/` (572; 298,756) | A | 14,971 | 469 | 4,666 | 368,425 |
| | B | 27,239 | 12,949 | 3,183 | 328,108 |
| | C | 13,477 | 5 | 3,937 | 364,759 |
| | D | 22,519 | 8,055 | 3,824 | 346,086 |
| `lib/` (19; 5,366) | A | 283 | 3 | 126 | 5,942 |
| | B | 253 | 83 | 12 | 5,340 |
| | C | 157 | 1 | 12 | 5,656 |
| | D | 256 | 35 | 72 | 5,712 |
| `default/` + `tools/` (41; 19,103) | A | 1,456 | 26 | 269 | 21,779 |
| | B | 1,265 | 83 | 89 | 20,049 |
| | C | 1,186 | 2 | 89 | 20,384 |
| | D | 1,379 | 33 | 212 | 21,043 |
| `tests/scripts` + `tests/docs` (732; 80,881) | A | 5,654 | 67 | 3,260 | 99,994 |
| | B | 4,009 | 191 | 1,566 | 93,705 |
| | C | 3,845 | 0 | 1,569 | 94,348 |
| | D | 5,463 | 89 | 3,087 | 99,086 |

Over the trees the CI check holds (`selfhost/`, `lib/`, and `default/` + `tools/` at
cutover): **A 16,710 hunks, B 28,757, C 14,820, D 24,154.**

## The premises, probed

| Premise | Probe | Result |
|---|---|---|
| A statement on its own line is a line the debugger stops at | `loft debug` on a loop whose body is `if x == 88 { t += 100; }`, written on one line and broken | **Holds.**  A breakpoint on the one-line form stops once, before the loop, with `x` not yet set.  On the broken form's body line it stops when the condition holds, with `y = 88` in the frame. |
| It is `rustfmt`'s rule | the same function through `rustfmt` | **Holds.**  Every statement block is broken, a lone `break;` and `return 0;` included; `if t > 3 { 1 } else { 2 }` stays on one line. |
| It is how the tree is written | *joined* under B against *broken* under A, per tree | **Holds for `selfhost/` only.**  There about nine one-statement blocks in ten are written broken (12,949 the formatter joins, about 1,500 it would newly break).  In `default/` and `tools/` the habit is the other way, about 180 written inline to 80 broken, and in the tests about nine in ten are inline.  `selfhost/` decides the total by its size. |
| A lone jump is the natural exception (D) | *joined* under D in `selfhost/` | **Fails.**  8,055 of the blocks the tree writes broken are a lone `break`, `continue` or `return`; D joins them all: 7,548 more hunks than A in `selfhost/`, against 104 fewer in `lib/`, `default/` and `tools/` together. |
| Whether a block is a statement can be told by its `;` | statement blocks left inline under A | **Nearly.**  About 60 blocks in the checked trees end without a `;` and are a jump or an assignment (`{ return x }`, `{ t += 1 }`); the syntax tree of phase T tells them exactly. |
| A can be switched on by itself | lines that start with `}` and go on with a statement | **Fails.**  Statements that share a source line stay together, so breaking their blocks writes `} if x < 0 {`: 50 new such lines in the checked trees and 179 in the tests.  A needs defect `D4` (one statement a line) fixed first. |
| One layout per program | the same function in two layouts | A, B and D decide from the tokens and the width.  C does not: it keeps a broken block broken and an inline one inline in the same function, which is the property this plan exists to remove. |

## What it costs

- **A against B**: 12% more lines in `selfhost/`, 9% in `default/` + `tools/`.  It rewrites
  the standard library's and the tools' habit (about 180 blocks) where B rewrites
  `selfhost/`'s (12,949).
- **Not from this ruling**: every alternative leaves `selfhost/` about 10% longer than it is
  written, or more.  That growth comes from the container rules — enum variants one per line,
  vectors of struct literals exploded — which are `Q2` and `Q3`.
- **Width** does not move: lines over 100 columns are within 8% of each other under all four.

## Recommendation

**Ruled (owner, 2026-12-11): A, after `D4`.**  It changes 42% fewer places than today's rule in the trees held to the
format and is within 13% of C, the floor for a rule that touches blocks at all; it is the
one alternative that gives every statement a line the debugger and a diff can name; and it
is the rule a reader arriving from Rust expects.  Its cost is vertical space and the
standard library's terser habit.

B is the choice if a short guard on one line is valued above a stoppable line.  D loses to
A where the code is.  C is not a format.

## Re-running it

The four variants are the one-line conditions in the table.  Each file is formatted with a
variant through the harness
(`LOFT_FMT_FILE=<file> LOFT_FMT_PRINT=1 loft --interpret <variant>.loft`) and the result is
compared with the source as `scripts/fmt_census.py` compares it.
