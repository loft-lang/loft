<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-assets` — 2027-01 library review

Read at `52094f9` (`origin/main`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- `glb/src/glbread.loft:154` reads the 16-bit indexes by hand for loft#2757.  A plain `vector<u16>` read from a file now keeps
  values above 32767 (probed with 40000 and 65535): write the plain read.
- `glb/src/glbread.loft:542` qualifies a variant for loft#2768.  A bare variant in a function that answers an enum now compiles:
  drop the note.
- `assets/tests/proxy.loft:26` cites loft#1660, closed.  It says what the test guards, so it may stay.

## 2 — `beliefs`

None that a probe contradicts.

## 3 — `canon`

The only index loops are the argument loops of the benches.

## 4 — `reinvented`

None.

## Outcome

- Not changed from here: this session may not write to the `loft-libs-*` repositories.  Handed to an agent with a checkout of them: the two places in `glb`.
