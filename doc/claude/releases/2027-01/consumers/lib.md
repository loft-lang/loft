<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `lib` — 2027-01 in-tree review

Read at `dd11a21f3` (`laptop-superinstructions`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- The cited issues say why a line is as it is, and the code is the port of the compiler: they stay.
- `engine_host`, `git` and `process` were reported for a retired manifest key.  A false alarm: `in_binary = true` is the current form.
  The tool no longer reports it.

## 2 — `beliefs`

None: the lines found describe the compiler.

## 3 — `canon`

The index loops work through a list that grows or hold a position of their own.

## 4 — `reinvented`

- `lib/loft_cgen/src/cgen_reltable.loft` had its own `trim_end`: removed, the standard one is used.
- `audience_crystal::hex_distance` measures in a library that loads only `gridmesh`: it stays.

## Outcome

- Changed in the commit that adds this page: `trim_end` in `cgen_reltable.loft`, and the false alarm in `scripts/consumer_review.py`.
