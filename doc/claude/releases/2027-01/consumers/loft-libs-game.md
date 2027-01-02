<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-game` — 2027-01 library review

Read at `5ef5b37` (`origin/main`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- `fixstep/src/tick_bank.loft:77`, `tick_clock.loft:179` and `tick_timer.loft:79` say that an omitted struct field takes its default
  "silently" (loft#914).  loft now reports it (`advice[omitted-field-zero]`): correct the three comments.

## 2 — `beliefs`

None that a probe contradicts.

## 3 — `canon`

`replay/src/replay.loft:235` and `:328` stop at a position they keep: no gain in another form.

## 4 — `reinvented`

- `screen/c/screen.c:275` was reported as a stub for WebAssembly.  It is not one: it asks a question that only macOS answers with yes,
  and every other target answers 0.

## Outcome

- Not changed from here: this session may not write to the `loft-libs-*` repositories.  Handed to an agent with a checkout of them: the three comments in `fixstep`.
