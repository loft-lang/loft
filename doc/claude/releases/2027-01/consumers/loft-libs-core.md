<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-core` — 2027-01 library review

Read at `04fd217` (`origin/main`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

Only `cbor/tests/cbor.loft:79`, which names a cured issue as what it guards: it may stay.

## 2 — `beliefs`

- `crypto/tests/es256.loft:26-30` says that a literal or a function's answer handed straight to a native call arrives as null.  It no
  longer does: a test with literals, built texts and nested calls passes for all three ES256 functions.  Drop the note; the locals may
  stay.
- `regex`: a closure cannot cross to a library that runs in another place.  Holds, by design (PLACEMENT.md § 3).

## 3 — `canon`

The index loops in `script` walk two positions at once; no natural form says that better.

## 4 — `reinvented`

- `crypto/c/crypto_glue.c:219` was reported as a stub for WebAssembly.  It is not one: it calls the real random source of WASI.

## Outcome

- Not changed from here: this session may not write to the `loft-libs-*` repositories.  Handed to an agent with a checkout of them: the note in `es256.loft`.
