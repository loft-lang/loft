<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q4: a function body and a struct definition on one line, the alternatives measured

Ruling `Q4` of [the validation pass](validation.md#rulings-the-owner-makes): the formatter
breaks every function body and every struct definition, so `fn dbl(x: integer) -> integer
{ x * 2 }` and `struct Pt { x: integer, y: integer }` take three and four lines.  The two
rules the owner set for an enum definition were tried on both.  Measured on the build of
commit `2ad4dc439`.

**How it was measured.**  A run of one setting over all 1,364 files takes eight minutes, so
the variant was run on a subset: every sixth file of the code that is not a test and every
tenth test program, 161 files.  The figures for the whole trees are counted from the source
— what each definition and body holds, and whether it is written on one line — and the
subset shows that this count is what the built variant does: for a struct of at most two
fields in 282 of 282 definitions, for a lambda in 2,763 of 2,764 bodies.  Where the count
and the variant differ it is said.

## A function body

The alternatives, each a condition on the body of a `fn`, a lambda (`fn(x: T) -> U { … }`)
or an `operator`:

| | Rule |
|---|---|
| **A** | always broken — what the formatter does now for `fn` and a lambda (an `operator` body is not forced, `D6`) |
| **V** | a body that is one value — no statement, no block inside — stays on one line when it fits, whatever it belongs to |
| **K** | V for a lambda and an `operator`; a named `fn` is always broken |

Bodies whose layout comes out as written, in the trees held to the format (`selfhost/`,
`lib/`):

| | Bodies | On one line as written | A | V | K |
|---|---:|---:|---:|---:|---:|
| named `fn` | 11,936 | 367 | **11,569** | 10,524 | **11,569** |
| lambda | 233 | 51 | 182 | **218** | **218** |

V's figure for a named `fn` counts every value body as fitting; on the subset 128 of 2,764
did not, so it is a floor, and the subset measured 1,954 of 2,021 against A's 2,016.

An `operator` is written in the standard library: of 33 bodies in the code that is not a
test, 26 are one value and 18 of those are on one line (`pub operator plus(self: integer,
other: integer) -> integer { self + other }`); in the tests 20 of 22.

What decides is the kind of function, not a count:

- **A named `fn` is written broken** even when its body is one value: 1,162 broken against
  117 on one line, all but one of them in the cells.  The 250 other one-line bodies hold a
  statement or a block, which `Q1` breaks.
- **A lambda whose body is one value is written on one line**: 36 of 36.  With a block
  inside, 170 of 173 are broken.
- **An `operator` whose body is one value is written on one line** in the standard library.

## A struct definition

The enum's rule, with the bound as a parameter: on one line when it holds at most *N*
fields, no comment and no field that spans lines, and it fits; otherwise one field per line.
*N* = 0 is what the formatter does now.

| Tree | Definitions | On one line as written | N = 0 | 1 | 2 | 3 |
|---|---:|---:|---:|---:|---:|---:|
| held to the format (`selfhost/`, `lib/`) | 1,084 | 276 | 808 | **873** | 791 | 671 |
| code that is not a test | 957 | 87 | **870** | 868 | 672 | 530 |
| test programs | 1,485 | 1,184 | 301 | 508 | 1,015 | **1,149** |

On the subset the built variant gave, of 154 definitions in the code and 128 in the tests:
143 and 33 at 0, 141 and 37 at 1, 107 and 81 at 2, 87 and 89 at 3, and 71 and 94 with no
bound at all.

By fields, written on one line / broken, definitions without a comment:

| | 1 field | 2 | 3 | 4 | 5 | 6 or more |
|---|---:|---:|---:|---:|---:|---:|
| code that is not a test | 27 / 29 | 27 / 223 | 18 / 160 | 7 / 115 | 6 / 46 | 2 / 152 |
| test programs | 329 / 122 | 626 / 119 | 177 / 43 | 29 / 6 | 16 / 5 | 7 / 5 |

The code breaks a struct of two fields nine times in ten; it is even at one field.  The
tests write a struct on one line at every size.

## The owner's two rules, tried on these structures

- **Rule 1 — kind, count, then fit.**  For a body the kind decides and the count is one: one
  value, in a lambda or an operator.  For a struct the trees held to the format give a bound
  of one field; two is the bound only if `tests/`, which is not formatted, is counted.
- **Rule 2 — an element that spans lines breaks what holds it.**  Fits both: a struct with a
  comment on a field comes out one field per line at every bound (145 of the code's 957
  definitions carry one, 1 of the tests' 1,485), and a body with a block inside is not a
  value.

## The premises, probed

- **"`rustfmt` does it."**  It breaks every struct definition and every named function's
  body, and keeps a closure of one value on its line (`|x: i64| x + 1`).  That is A for a
  struct and K for a body.
- **"A broken body is a line the debugger can stop at."  No argument here.**  `loft debug`
  stops on the line of `fn dbl(x: integer) -> integer { x * 2 }` inside the function with
  `x` set, as it does on the broken form.  The argument that carried `Q1` is about
  statements.
- **"One-line functions are how the tests are written."  Holds, and V does not serve it.**
  1,666 of the tests' 7,452 named bodies are on one line, but 597 of them are one value; the
  others hold statements.  V leaves 205 more of them as written and rewrites 1,122 in the
  code.

## Recommendation

**Ruled (owner, 2026-12-11): both as recommended.**

1. **A function body: K.**  A lambda or an operator whose body is one value stays on one
   line when it fits; a named `fn` is always broken, and so is any body that holds a
   statement or a block.  `D6` is then not a defect: an operator's one-line body is the
   standard library's layout, and the rule states it.
2. **A struct definition: the enum's rule with a bound of one field.**  It is the best
   bound for the trees held to the format (873 of 1,084 as written, against 808 now) and
   moves two definitions net in the code that is not a test.

Two fields is the choice if `struct Pt { x: integer, y: integer }` should stay on a line as
the tests write it: it leaves 1,687 of all 2,442 definitions as written against 1,376, and
puts 223 two-field structs of the code on one line.  A is the choice if a struct is to have
one layout.

## Re-running it

One variant reads three settings from the environment: the rule for a body (always broken,
a value stays, a value stays in a lambda), whether an `operator` is treated as a `fn`, and
the greatest number of fields of a struct kept on one line.  Each file is formatted through
the harness (`LOFT_FMT_FILE=<file> LOFT_FMT_PRINT=1 loft --interpret <variant>.loft`); a
body or a definition counts as left as written when it is on one line in both or broken in
both.
