<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 247 — Q10: a container too wide for the line, the alternatives measured

Ruling `Q10` of [the validation pass](validation.md#rulings-the-owner-makes): when a call,
a parameter list, a struct literal or a vector does not fit the line, are its elements
written one per line, or packed in rows to the width?  A vector of scalars is packed
already.  The alternatives were built on the variant that holds the rulings `Q1`–`Q4` and
run on every fourth file of the code that is not a test (88 files, 81,711 lines, 3,158 of
them wider than 100 columns).  Measured on the build of commit `2ad4dc439`.

## The alternatives

| | Rule for a container that does not fit |
|---|---|
| **A** | one element per line — what the formatter does now |
| **K** | a container whose elements hold no bracket (names, numbers, texts, `a: 1`, `x + y`) is packed in rows to the width; any other is one element per line |
| **P** | any container is packed in rows when each element is on one line; one that holds an element that spans lines is one element per line |

```loft
// A                                    // K and P
r = long_function_name(                 r = long_function_name(
  1111111111 + 2222222222,                1111111111 + 2222222222, 3333333333 + 4444444444,
  3333333333 + 4444444444,                5555555555 + 6666666666
  5555555555 + 6666666666               );
);
// P alone
w = Wrap {
  name: "a name that is long enough to matter", p: Point { a: 1, b: 2, c: 3, d: 4 },
  v: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
};
```

K is the owner's rule that simple content does not take a line for itself, carried from a
vector of scalars to every container; it is also rule 1 of the enum ruling with the kind
stated and no count.

## What each one costs

| | Lines | Over the source | Lines over 100 columns | Hunks |
|---|---:|---:|---:|---:|
| as written | 81,711 | | 3,158 | |
| **A** | 95,795 | +17.2% | 1,178 | 3,847 |
| **K** | 93,519 | +14.5% | 1,178 | 3,855 |
| **P** | 91,703 | +12.2% | 1,178 | 3,876 |

Where K saves its 2,276 lines, by kind of container:

| Container, elements without a bracket | Count | Lines under A | Under K |
|---|---:|---:|---:|
| parameter list | 272 | 2,305 | 979 |
| call | 417 | 2,203 | 1,379 |
| struct literal | 301 | 1,049 | 924 |

Packing is a smaller lever than the growth suggested.  A line of 150 columns becomes an
opening line, its elements and a closing line under any rule, and with everything packed
the files are still 12% longer than written.

## The premises, probed

- **"When the code breaks a container by hand, it writes one element per line."  Holds.**
  In the code that is not a test, containers of two or more elements broken after the
  opener: 490 one per line, 31 in rows (parameter lists 44 and 0, calls 31 and 8, struct
  literals 305 and 21, vectors of literals 110 and 2).  A vector of scalars is the
  exception the formatter already makes: 3 and 9.
- **"The code breaks wide lines."  Does not hold.**  It leaves them wide: 3,158 lines of
  the 81,711 pass 100 columns as written.  So no alternative is "as written" here, and the
  hunks do not tell them apart.
- **"Packing costs a diff."  Holds**, as measured for `Q2`: an element added to a packed row
  rewrites every row after it; added to a column it is one line.
- **"`rustfmt` does it."**  One per line for a call, a parameter list and a struct literal;
  rows only for an array of short elements.  That is A.

## The owner's two rules, tried on this structure

- **Rule 1** is K: the kind is "elements without a bracket".  The trees give no count for
  it and do not follow it by hand outside vectors of scalars.
- **Rule 2** holds in every alternative: P and K fall back to one element per line when an
  element spans lines.

## Recommendation

**Ruled (owner, 2026-12-11): A — one element per line, with the vector of scalars packed as now.**  It is what the
code does when it breaks a container by hand (94%), it keeps an added argument a one-line
diff, and packing buys 2.4% of the lines for K and 4.3% for P.

K is the choice if the owner's rule for simple content should hold for every container;
its gain is mostly parameter lists, which the code writes one per line 44 times of 44.

What does reduce the growth is elsewhere, and measured in the same files: a condition
broken inside its own parenthesis (`D2`) is 365 containers and 1,527 lines for 365
elements; and `Q11`, whether a call keeps its opening line around a last argument that
spans lines.

## Re-running it

The variant is the formatter with `Q1`–`Q4` as ruled and one setting read from the
environment: one element per line, pack a container without brackets, or pack any container
whose elements are each on one line.  Each file is formatted through the harness
(`LOFT_FMT_FILE=<file> LOFT_FMT_PRINT=1 loft --interpret <variant>.loft`).
