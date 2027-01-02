<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `tile-world-game` — 2027-01 game review

Read at `ccbece0` (2026-12-30).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- `house.loft:431,442` build a list by appending because loft 2026.11 could not loop over a list of tuples that an `if` answers.  The
  natural form is right on both backends: write it once the project asks for loft 2026.12 or later (`loft.toml` says 2026.11).
- `tests/moves.loft:775` splits an assert for loft#2259.  Two equal calls in one assert are now right.
- All cited loft issues (70 places) are closed.

## 2 — `beliefs`

None that a probe contradicts; most of what the tool lists is about the game, not about loft.

## 3 — `canon`

- `rules.loft:656,667` keep a list in order by inserting, for a few items at a time: fine at that size.
- `stacks`, `chunks` and `layers` of the library `tile_world` are slow on a large world: see `loft-libs-world.md`.

## 4 — `reinvented`

The functions the tool names (`keys`, `move`, `write`, `field`) have another meaning here.

## Outcome

- Handoff to the project's own agent: nothing was changed in its repository.  The two places above, when it next raises its loft version.
