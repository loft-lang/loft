<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `moros-economy` — 2026-12 consumer review

Audited at `70f4cdc` (`jurjen/loft-perf-handoff`, packages `loft_planet` and `loft_eval`).

## 1 — `lifted`: required 2026-12 migrations & closed issues

- **Retired flags & rustc scripts:**
  - Replace `--native-release` with `--ship` across all 6 scripts in `loft_planet/tools/perf/{_common,codegen_switches,profile_stages,rustc_flags,stage_ladder,store_churn}.sh` and 18 `.loft` usage headers.
  - Retire `rustc_flags.sh` and `--native-emit "$RS"` in `codegen_switches.sh:26-28` (`--native-emit` writes C99 `.c`).
- **Manifests & visibility:**
  - Add `#package` to `loft_planet/src/*.loft` or mark cross-file fields `pub` (829 private fields, `@C140`), update `use` to `@C98`, and relax `graphics = "^0.8.0"` in `loft_planet/loft.toml:11` to `>=0.14.4` (+ `imaging >= 0.5.6`).
- **Closed performance & lifetime blockers:**
  - `loft#1507` (`Store::init` O(n²) claims bitmap, 22.5% of grid-127 profile) and `loft#1508` (`get_elem_hoisted` outlining, 11.9%) — both closed; re-run the grid 31..511 ladder on `--ship`.
  - `loft#907` (`save_png` returning `false` natively) — closed; drop `--interpret` mandates on `render_planet.loft`, `render_climate.loft`, `render_dispersal.loft`, `render_s0s1.loft`, `dump_s0s1.loft`, `dump_dispersal.loft`.
  - `loft#1393` (`loft_planet/src/run.loft:174` comprehension snapshot workaround), `loft#1194` (`breakoff.loft:333`), `loft#1184` (`dispersal.loft:826`), `loft#941`/`#953` (`dispersal.loft:1847`), `loft#869` (`loft_planet.loft:140`), `loft#940` (`stats.loft:85` `clamp`).

## 2 — `beliefs`: notes re-measured

- `docs/HANDOFF_LOFT_PERF.md:17-20` ("`--native` requires a source checkout with `libloft.rlib`") is lifted: shipped `loft` compiles through any system C compiler.

## 3 — `canon`: `par` over planet grids (`@PLN234`)

- `loft_planet`'s plate, climate, moisture, and ocean-streamline stages operate over 40,962–655,362 tiles reading immutable `Grid` / `Plate` / `Terrain` structs; `@PLN234` allows passing those `const` structs directly into `par(...)` workers on native and `--html` Web Workers.

## 4 — `reinvented`

- Retire local `clamp` workarounds (`loft_planet/src/stats.loft:85`, `w0_interior_wetting.loft:63`) in favor of stdlib `clamp`.

## Outcome

- Delivered branch `loft-2026-12-upgrade` and opened <https://github.com/hstellingwerff-jpg/Moros-Economy-Development/pull/16> for separate maintainer approval (migrating `--native-release` → `--ship`, updating `graphics >= 0.14.5` / `imaging >= 0.5.6`, enabling native PNG rendering `#907`, unwinding closed `#1393`/`#1194`/`#1184`/`#940` workarounds, and verifying `loft_planet`, `loft_eval`, and `probes/loft_bugs`).
