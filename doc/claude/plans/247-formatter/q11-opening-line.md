<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q11: the opening line around an element that spans lines, the alternatives measured

Ruling `Q11` of [the validation pass](validation.md#rulings-the-owner-makes): when the only
or the last element of a call, a vector or a struct literal spans lines, does the container
keep its opening line —

```loft
opt_non_sentinel::walk(code, fn(n: ir::Node) {
  nodes += [n];
});
```

— or is it broken one element per line, as rule 2 of the enum ruling would have it?  The
alternatives were built on the variant that holds `Q1`–`Q4` and `Q10`, and run on every
fourth file of the code that is not a test (88 files, 81,711 lines); how the code writes
these by hand is counted over all 352 files.  Measured on the build of commit `5dc5ddbcf`.

## The alternatives

| | A container that holds an element spanning lines |
|---|---|
| **T** | keeps its opening line when all its characters, line ends included, are within the width — what the formatter does now (`D7`) |
| **S** | never keeps it: one element per line — rule 2, strictly |
| **O** | keeps it around an only element |
| **L** | keeps it around an only element, and around the last of several when the others fit on the opening line |
| **C** | L for a call; O for a vector and a struct literal |

Under every alternative but T, an element that spans lines and is followed by another puts
the container one element per line.

## How the code writes them

Containers that hold an element spanning lines, in the code that is not a test — kept on
the opening line / broken after the opener:

| | The only element | The last of several | Followed by another |
|---|---:|---:|---:|
| call | 10 / 0 | 192 / 0 | 32 / 0 |
| vector | 80 / 0 | 1 / 2 | 0 / 1 |
| struct literal | 28 / 123 | 4 / 5 | 2 / 13 |

Of the calls 178 end in a lambda; of the vectors 54 hold one struct literal and 18 one
comprehension.  The count of struct literals with one field includes patterns of a `match`
and is not relied on.

A call or a vector is never broken around such an element by hand: 315 of 318 keep the
opening line.

## What each one does

On the subset, the 122 such containers the source holds, and how many come out with the
layout they were written in:

| | T | S | O | L | C |
|---|---:|---:|---:|---:|---:|
| calls and vectors (83) | 0 | 0 | 21 | **77** | **77** |
| all (122) | 29 | 29 | 56 | **114** | 112 |
| lines (95,795 under T) | 95,795 | 95,873 | 95,366 | 94,794 | 94,858 |
| lines over 100 columns | 1,178 | 1,178 | 1,167 | 1,165 | 1,165 |

The six calls no alternative leaves as written hold a spanning element followed by another
argument.

## The premises, probed

- **"It is how the code is written."  Holds for a call and a vector**, without exception in
  the direction of breaking.
- **"`rustfmt` does it."  Holds, and it is C exactly**: a call keeps its line around a last
  closure (`apply(3, |x| {`), an array around an only struct literal (`[P {`), a call around
  an only argument that is such an array (`sum(&[P {`); a spanning argument followed by
  another puts the call one argument per line.
- **"Today's rule is at least a rule."  Does not hold** (`D7`): T keeps the line when the
  whole container counts under 100 characters, so the same call is kept or broken by the
  length of its lambda's body, and on these files it leaves none of the 83 as written.

## The owner's two rules, tried on this structure

- **Rule 2 does not fit a call or a vector.**  S leaves none of the 83 as written, and none
  of the 318 in all the code is written that way.  It fits where a spanning element is
  followed by another, and it fits a definition, where it was set.
- **Rule 1 is the shape of C**: the kind (the last argument of a call; the only element of a
  vector or a literal), the count (one element spans lines, and nothing follows it), and
  the fit (the opening line, with the elements before it, is within the width).

## Recommendation

**Ruled (owner, 2026-12-11): C.**  A call keeps its opening line around a last argument that spans lines when the
arguments before it fit on that line; a vector or a struct literal keeps it around an only
element; anything else that holds a spanning element is one element per line.  It is how
the code writes calls and vectors (315 of 318), it is `rustfmt`'s rule, and it takes 937
lines off the 95,795.

It amends `Q3` in one case: a vector whose only element is a struct literal that spans
lines keeps `[Name {` on the opening line (54 of 54 by hand) instead of going one element
per line.

L is the choice if a struct literal should also keep its line around a last field; the code
is split on it, 4 to 5.

## Re-running it

The variant is the formatter with `Q1`–`Q4` as ruled and one setting read from the
environment for this rule.  Each file is formatted through the harness
(`LOFT_FMT_FILE=<file> LOFT_FMT_PRINT=1 loft --interpret <variant>.loft`); a container
counts as left as written when it keeps its opening line in both or is broken after the
opener in both.
