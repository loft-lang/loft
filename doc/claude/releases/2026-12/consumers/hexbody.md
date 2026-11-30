<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `hexbody` — 2026-12 consumer review

Audited at `e2e04c5` (`main`; geometry extracted to `loft-libs-world`, repository holds 24 verification gates in `tests/*.loft` + `src/{corpusgen,houseshot}.loft`).

## 1 — `lifted`: manifest, imports & closed workarounds

- **Declare dependencies in `loft.toml` (`loft#337` closed):** Add `loft = ">=2026.12.0"` and explicit registry dependencies for the 12 `hex_*` packages (`hex_body >= 0.3.6`, `hex_field >= 0.1.11`, `hex_edge >= 0.2.7`, `hex_roof >= 0.1.10`, `graphics >= 0.14.4`, etc.), drop `--path /usr/local/share/loft/ --lib ../loft-libs-world/` from `Makefile:33`, and run `loft update`.
- **Migrate to `@C98` (`use hex_*::*;`) and `@C140`** (mark the 3 cross-file struct fields `pub` or add `#package`).
- **`tests/house.loft:42`:** Remove the explicit `return` workaround for `%` in tail position (old Rust-codegen `i8` cast bug, closed and retired).

## 2 — `beliefs`: notes re-measured

- Retire `Makefile:5-16` and `CLAUDE.md:197-205` warnings about `libloft.rlib` / rustc drift (`op_eq_text`), `CLAUDE.md:28` (`stores not freed` warning), and `CLAUDE.md:183,443` (`#915` / `H4`–`H6`).

## 3 — `canon`: native gate speed

- Switch `tools/run_tests.sh:19` from `--interpret` (~4 min, `tests/wall.loft` ~3 min) to default C `--native` (seconds).

## 4 — `reinvented`

- None remaining (geometry already extracted to `loft-libs-world`).  *(Note for sibling design-only repo `crew_punk`: update `HULLS.md:564-579` — `hex_roof 0.1.10` and `hex_way 0.1.7` have since shipped exact ridge primitives, `width32`, and round-trip fixes.)*

## Outcome

- Merged in <https://github.com/loft-lang/hexbody/pull/2> (updating dependencies to 2026-12 registry releases, switching `tools/run_tests.sh` default to C `--native`, retiring `tests/house.loft:42` `%` tail workaround and stale `libloft.rlib` notes, and verifying all 24 gates) and <https://github.com/jjstwerff/crew_punk/pull/1> (refreshing `HULLS.md` for `hex_roof 0.1.10` / `hex_way 0.1.7` / 2026-12 capabilities).
