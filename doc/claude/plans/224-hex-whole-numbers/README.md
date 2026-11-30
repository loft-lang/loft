<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 224 — hex_edge and hex_shape decide in whole numbers

Tracker: [@PLN224](https://github.com/loft-lang/plans/issues/224).  The design — the
inventory of every float decision, the whole-number form of each, the boundary rule, the
API and the tests — is [design.md](design.md).  This file is the outcome.

## Status

**DONE 2026-11-30** (`status:finished`).  Every discrete decision in `hex_edge` and
`hex_shape` is made in whole numbers on `hex_field`'s sub-lattice; both packages declare
`width32` and pass their tests at either width, interpreter and C.  The design record is
[design.md](design.md); the contract now lives in the code and the docs below.

| Part | Release | Merged in loft-libs-world |
|---|---|---|
| F1 the sub-lattice (`SUB`, `sub_of_x/y`, `sub_x/y`, `cube_round_frac`, `cell_at_sub`) | hex_field 0.1.13 | #66 (65f86ff) |
| S0–S12 boxes, walls, snaps, `line_hexes`; `width32` | hex_shape 0.1.12 | #65 (1488695) |
| E0–E10 `sweep_sub`, the sweeps, `sight_clear`, `q1024` comparisons; `width32` | hex_edge 0.2.9 | #67 (21dfe7a) |
| P4's measured bound in the docs | — | #68 (7cfb77c) |

**Where the contract lives now:** `hex_field/src/hex_field.loft` § THE SUB-LATTICE (the
lattice, the door, the tie rule); `hex_shape/README.md` § The same answer on a 32-bit device;
`hex_edge/README.md` § Whole numbers (the walk, the skin, the limit);
[LIBRARY_WIDTH32.md](../../LIBRARY_WIDTH32.md) § What to write (the method, as the worked
example of "decide in whole numbers").

## What changed at 64 bits

As design.md § What changes at 64 bits listed: a sweep's positions are rounded to about a
millimetre; a start outside the handed cell crosses at once; one sub-step is a skin that
holds anywhere; sight is blocked where a clipped corner or the height at the crossing says
so; values within 1/1024 tie; exact ties (a click on a hex centre, a target between two run
ends, an angle halfway between two directions) have one answer.

## The probes

| # | Result |
|---|---|
| P2 | S0 red at 32 bits before S6, green after; the threading test far out red before E3 |
| P3 | the six-way tie at a hex centre is decided by float noise: `nearest_vertex` at cell (1, 2) gave (3, 9) at 64 bits and (9, 6) at 32; the integer scan gives (9, 6) on both |
| P4 | at 32 bits a position lands on its own sub-step out to x ≈ 9,460 world units (k = 10,924, about 5,460 cells) and y = 8,192 (m = 16,384, row 5,461) — the float's step doubling at 2¹³; past it about one value in five lands a sub-step off.  Interpreter and C agree; at 64 bits nothing fails to k, m = 200,000.  The design's "680 cells" was eight times too cautious |
| P5 | the first integer walk cost 463 ns per cell compiled (`--ship`) against 137 for floats; rewritten as six linear sums per cell (design.md § The walk's arithmetic) it is 96 ns, and 4.7 µs per op interpreted against 8.4.  The bench hash agrees across the interpreter, `--ship` and the Rust twin |
| P6 | `loft compat check --full` passes for hex_shape |
| P7 | the `box_fill` sweep widened to 1..24 at the origin and at (40, 40) holds at both widths |
| P8 | `round` is half away from zero and `i64` products hold, at both widths, interpreter and C |

P5's rewrite is design.md § The walk's arithmetic: the compiled sweep is faster than the
float one it replaced (96 against 137 ns per cell).

## Documentation

- [x] each library's README — hex_shape (#65), hex_edge (#67), the measured bound (#68)
- [x] hex_edge's § on the skin, rewritten in E3 (#67)
- [x] LIBRARY_WIDTH32.md § What to write — the sub-lattice as the worked example (this commit)

## Not in this plan

- `hex_way`'s decisions of the same class (`hex_way/src/hex_way.loft:302, 325, 349`).
- The four float decisions the ports left (`hex_place::disk_hit` on a rim,
  `hex_fit::feature_fits` with `==`, `hex_draw::feature_t_num` on a tie, a rig's digits).
- `hex_field::hex_at` following `cell_at_sub` — a change to a third package's published
  answers near a boundary, and its own decision (design.md § API).
- A mover whose position is accumulated in floats still drifts between machines; a game
  that needs agreement holds positions in sub-steps and calls `sweep_sub`.
