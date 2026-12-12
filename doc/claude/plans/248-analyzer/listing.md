<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN248 `P1` — the listing, and its first count

What [`tools/analyze/listing.loft`](../../../../tools/analyze/listing.loft) reads, what the
first run over loft's own source counted, and what the count says about the phases after it.
The plan is [README.md](README.md).

## What is listed

A call of an operator that has a `Nullable` twin, at a position in the source.  The twin is
the compiler's own mark of a guarded site (`@FR-E-Report`), so the listing names no operator:
it lists the plain form of whatever has a twin in the image it is given.  Fifteen operators
have one today, in four kinds:

| Kind | Operators | The null it answers |
|---|---|---|
| `divide` | the integer, float and single divide | a zero divisor (a float one answers `inf`) |
| `remainder` | the three remainders | a zero divisor |
| `overflow` | the integer add, subtract and multiply | a result past the width |
| `index` | the vector, byte and character reads | an index out of range |

A compound assignment to a variable (`t += n`, `d /= n`) carries no span of its own, only its
line, so it is listed by line with no column.

Two things are not listed, by construction:

- **A call the compiler made.**  It stands under no span of its own — the prelude that hands
  `main` its arguments, a loop's own counter, the adds and index reads a `match` lowers to —
  and is no place in the source.
- **What a rewrite folded away.**  The image is the program after the rewrites, so
  `for e in v { t += e }`, which compiles to one library call, holds no add (`Q1`).

One thing is not listed yet and should be: **a compound assignment to a field or to an
element** (`p.x += n`, `v[i] *= 2`).  It has no span either, and its shape — a write whose
value is the operator over a read of the same place — is not matched yet.  The count below was
taken before compound assignments were listed at all, so it is low.

## The first count, 2026-12-12

A subset, because the whole of loft's own source is slow to compile one package part at a
time: four packages of the self-hosted compiler through their entries (`loft_ir`,
`loft_syntax`, `loft_vm`; `loft_bgen`'s entry did not compile on its own and is left out), the
formatter, and five library files.  44 files, 37,772 lines, 2 minutes 46 seconds:

| Kind | Sites | Per 1000 lines |
|---|---:|---:|
| `overflow` | 2,598 | 68.8 |
| `index` | 535 | 14.2 |
| `divide` | 62 | 1.6 |
| `remainder` | 40 | 1.1 |
| all | 3,235 | 85.6 |

```bash
scripts/analyze_listing.py --entry lib/loft_ir/src/loft_ir.loft lib/loft_ir/src   # one package
scripts/analyze_listing.py --list prog.loft                                      # every site
```

## What the count says

- **Divide and remainder can gate.**  102 sites in 37,772 lines is a list a person reads, and
  each is one of two things: a divisor already known non-zero, which a marker states, or a
  null nobody planned for.
- **Index needs the markers first.**  535 sites.  A sample of the same source by pattern
  search put most index reads behind `??` already; of the rest only one in ten is indexed by
  a loop variable, so a loop-range fact alone leaves most of them, and the enclosing test and
  the assertion carry the phase.
- **Overflow is a listing, not a check.**  2,598 sites is every add, subtract and multiply
  whose answer is not read at once.  It becomes useful only where a fact bounds the operands;
  until then `--dev-soft-halt` is the instrument for it, and its report names no position
  (`soft-halt: integer overflow: 7 * 9000000000000000000`), which `P2` gives it.
- **The assertions are missing where the sites are.**  The three compiler packages counted
  hold thousands of unguarded sites and almost no assertion; `lib/` holds nearly all of the
  roughly 120 there are.

## Fixtures

The guard (`the_listing_names_every_unguarded_site_and_no_guarded_one`,
`tests/exit_codes.rs`) holds a 14-line program to its five sites by line and kind, and then to
the run: the three positions `--dev-soft-halt` reports are lines of the listing.  The second
half is the one that can be surprised — a site the listing leaves out and a run reaches.
