<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `bench` (project zero) — 2026-12 consumer review

Audited at `9d7c5d515e` (`bench/`).

## 1 — `lifted`: closed-issue notes & retired flag mentions

- **`bench/portal/analysis/apart.md:97` & `over-9x.md:29,160`:** Notes that `draw_bezier`'s bench copy still carries the closed `@P390` self-slice-assign temp-vector copy (`bz_tx = bz_sx[0..bz_top]; bz_sx = bz_tx`), removing two stores per subdivision once updated in `graphics` and re-synced.
- **`bench/portal/analysis/alloc-temp.md:160` & `records.md:615`:** Notes `pluginabi` `pa_decode` local-copy workaround for closed `loft#425` / `#651` (tracked in `loft-libs-plugins.md`).
- **`bench/portal/analysis/handoff-2026-11-15.md:61` & `handoff-2026-11-16.md:68-69`:** Historical handoff notes mentioning `LOFT_NATIVE_BACKEND` / `--native-rust` (record docs; no live bench harness calls `--native-rust` or `--native-release`).

## 2 — `beliefs`, 3 — `canon`, & 4 — `reinvented`

- `bench/stats.py` and `bench/portal/` now benchmark the C `--ship` lane directly (`laptop.tsv`: 220 routines, `1.30x` median, `0` routines > `3x`).  Keep bench programs synced as `#915` prefixes and `@P390` / `#425` workarounds are removed from `drawing`, `graphics`, and `pluginabi` so `(Perf-Teach)` canon stays clean.

## Outcome

- No code changes needed in `bench/` directly (the `@P390` `draw_bezier` temp-slice copy and `pluginabi` double-decode noted in `bench/portal/analysis/` were retired upstream in `loft-libs-graphics` pull/129 and `loft-libs-plugins` pull/12).
