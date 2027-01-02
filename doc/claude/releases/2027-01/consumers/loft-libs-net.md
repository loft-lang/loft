<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-net` — 2027-01 library review

Read at `68a6962` (`origin/main`).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

- The headers of four benches give the retired flag `--native-release`: `game_protocol/bench/bench.loft:8`, `server/bench/bench.loft:9`,
  `ssh/bench/bench.loft:9`, `web/bench/bench.loft:9`.  Write `--ship`: loft refuses the old one as an unknown option.

## 2 — `beliefs`

None that a probe contradicts.

## 3 — `canon`

None outside the benches.

## 4 — `reinvented`

- `ssh::byte_at(idx, data)` and `web::byte_at(idx, t)` do what the standard `t.byte_at(i)` does, with the arguments the other way round.
  Both are public, so they are marked as deprecated first and removed in a later major version.

## Outcome

- Not changed from here: this session may not write to the `loft-libs-*` repositories.  Handed to an agent with a checkout of them: the four headers; the deprecation of the two `byte_at` functions.
