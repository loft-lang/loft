<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-graphics` — 2027-01 library review

Read at `f6022d9` (`origin/main`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- `imaging/src/imaging.loft:15` and `imaging/tests/worked-examples.loft:124` say "silently" about loft#914, as in `loft-libs-game`.
- `canvas/tests/text_height.loft` and `drawing/tests/parse.loft:157` name cured issues as what they guard: they may stay.
- `asan/selftest/loft.toml` has no `description`.  It is a package for the repository's own test: no change needed.

## 2 — `beliefs`

None that a probe contradicts.

## 3 — `canon`

None outside the benches.

## 4 — `reinvented`

- `drawing/src/brush.loft:95-106` writes `clampf`, `clampi` and `floor_i` by hand.  `v.clamp(lo, hi)` and `floor(v)` do the same.
  The bench `bench/12_drawing` copies them, so it follows in the same step.

## Outcome

- Not changed from here: this session may not write to the `loft-libs-*` repositories.  Handed to an agent with a checkout of them: the three helpers in `drawing`, with the bench row measured before and after; the two comments in `imaging`.
