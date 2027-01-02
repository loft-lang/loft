<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-world` — 2027-01 library review

Read at `0a162d3` (`origin/main`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- `hex_terrain/src/hex_terrain.loft:2636` waits with `par` for loft#3048.  A `par` loop over 120,000 rows whose workers answer lists is
  now right on both backends.  `par` can come in once the library asks for the January release, which is the first with that cure.
- `hex_body` cites loft#914 in two places for what an absent field means.  Still true, and now also reported by loft.

## 2 — `beliefs`

- `hex_form`: "the brackets must not stand round the cast".  Holds: `(s as integer) ?? 7` is refused (`text-parse-may-fail`), and
  `s as integer ?? 7` is the form to write.
- `hex_form`: a negative index reads from the end.  Holds.

## 3 — `canon`

- **`tile_world/src/tile_world.loft:299-395` — `layers`, `chunks`, `stacks` and `ground_layers` keep their answer in order by inserting
  each item by hand.**  The time grows with the square of the count.  Against three calls of `sort_by` over the same stacks, in a copy
  of the package:

  | stacks | interpreter, by hand | `sort_by` | `--native`, by hand | `sort_by` |
  |---|---|---|---|---|
  | 1,000 | 15 ms | 15 ms | under 1 ms | 1 ms |
  | 4,000 | 353 ms | 104 ms | 8 ms | 5 ms |
  | 16,000 | 5,395 ms | 480 ms | 134 ms | 24 ms |

  These numbers are from the `laptop-superinstructions` branch, not `main`: until the January release `sort_by` on a list of
  tuples answers wrong in the interpreter and does not compile with `--native`.  So this waits for that release, or sorts a list of
  records.
- The loops `while at < len(sq)` in `hex_draw/src/cellrooms.loft` and the like work through a list that grows: they are right as they are.

## 4 — `reinvented`

- `hex_draw/src/cellopen.loft` writes `open_min` and `open_max` by hand: `min` and `max`.

## Outcome

- Not changed from here: this session may not write to the `loft-libs-*` repositories.  Handed to an agent with a checkout of them: the four sorts in `tile_world` and `par` in `hex_terrain`, both after the January release; `min` and `max` in `hex_draw`.
