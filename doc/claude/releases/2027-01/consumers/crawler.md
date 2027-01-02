<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `crawler` — 2027-01 game review

Read at `ab73f53` (2026-12-30).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- **374 fields in 19 files still say `not null`.**  It has no effect and each one prints `advice[not-null-deprecated]`.  Removing the two
  words changes nothing else.
- `src/sim.loft:238,343,1259` and `src/unknowntest.loft:44` keep several large tables in one flat list (`flowd_data`) for loft#250 and
  loft#303.  Several large records held at once, and lists of lists, now keep their values: the natural shape can come back.
- The notes give `--native-release` in ten places: `--ship`.
- All cited loft issues (144 places) are closed.

## 2 — `beliefs`

- loft#392 (`hexscene.loft:180`, `farfield.loft:31`, `viewer.loft:119`: a list of `single` that a function answers, handed to the
  graphics card).  Not probed: it needs a screen.

## 3 — `canon`

The six index loops work through a list that grows or read a buffer with a position: right as they are.

## 4 — `reinvented`

None.

## Outcome

- Handoff to the project's own agent: nothing was changed in its repository.  In order: remove `not null`; `--ship`; try loft#392 on a screen; the flat tables in `sim.loft` with its own measurement.
