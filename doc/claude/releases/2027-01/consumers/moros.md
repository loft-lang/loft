<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `moros` — 2027-01 game review

Read at `51e5173` (2026-12-31).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- `doc/claude/LOFT_LIBRARIES.md` shows about 80 signatures with the retired `not null`.  The modifier has had no effect since a type is
  non-null by default; the code itself no longer has it.
- The five cited loft issues are all closed.

## 2 — `beliefs`

None that a probe contradicts.

## 3 — `canon`

- The prefix on each local name (loft#915) in `moros_render` and its neighbours is no longer needed: a local ends with its block.

## 4 — `reinvented`

None.

## Outcome

- Handoff to the project's own agent: nothing was changed in its repository.  In order: the signatures in `LOFT_LIBRARIES.md`, then new code without the prefixes.
