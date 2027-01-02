<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `bench` — 2027-01 in-tree review

Read at `dd11a21f3` (`laptop-superinstructions`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

The issues are cited in the analysis pages, which are records: they stay.

## 2 — `beliefs`

None.

## 3 — `canon`

- Each bench reads its `--n` argument with the same index loop.  It runs once, outside what is measured, and a change would touch every
  row: it stays.

## 4 — `reinvented`

`12_drawing` copies `clampf`, `clampi` and `floor_i` from the library `drawing`, and changes with it (`loft-libs-graphics.md`).

## Outcome

No code changes needed.
