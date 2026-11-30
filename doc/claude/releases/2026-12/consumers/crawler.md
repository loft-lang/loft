<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `crawler` — 2026-12 consumer review

Audited at `72150af` (`combat`, already migrated to `@C98` imports and block-scoped locals).

## 1 — `lifted`: required 2026-12 migrations & unblocked native viewer

- **Retired flags & `@C140` visibility:**
  - Replace `--native-release` with `--ship` in `Makefile:299` (`ovshot`), `Makefile:425` (`viewer-release`), and `tools/run_tests.sh:67,91,156,249,320`; retire `E0514` / `libloft.rlib` notes in `Makefile:229-237`.
  - Add `#package` to `src/*.loft` and `bundles/*/*.loft` or run `scripts/pub_migrate.py` across 546 private struct fields (`@C140`), and `loft update` all 10 registry dependencies (`graphics 0.9.4 → 0.14.4`, `hex_field 0.1.3 → 0.1.11`, `hex_edge 0.2.1 → 0.2.7`, `hex_roof 0.1.5 → 0.1.10`, `random 0.3.3 → 0.5.3`).
- **Headline blocker in `UPSTREAM-PLANS.md:17-36` & `Makefile:390-432` cleared:**
  - `make viewer-release` (`src/viewer.loft`) was blocked on `loft#396`, `loft#274` (rustc SVH `StableCrateId` collision), and `E0514`. All are retired by `--ship` C linking, and `engine_host` live rebuild/hot-swap (`src/story.loft:170`, `loft#352`) now works on the C backend.
- **Closed-issue code workarounds:** `loft#336` (`catalog.loft:59`, `items.loft:361`, `playtest.loft:137`), `loft#338` (`sprite_draw.loft:66` selection-sort copy, `realworld/hydro.loft:33` parallel heap vectors), `loft#339` (`chunkmesh.loft:60`), `loft#320` (`LOFT-NOTES.md:119`), `loft#496` (`view3d.loft:456`); re-probe `loft#392` (`view3d.loft:128,167`) on C backend.

## 2 — `beliefs`: notes re-measured

- `LOFT-HANDOFF.md` `H13` (`loft#1426` `drawing` 10–50x behind Rust) and `G5` (`p.z = 3` diagnostic) are both fixed on 2026-12 (`drawing` sprite/text blits at 1.5–2.0x Rust; `Unknown field P.z`).

## 3 — `canon`: `-> &T` and `par` unlocks

- **`@PLN232` `-> &T`:** Replace index-passing and `rc_*`/`wdam` copy workarounds in `src/sim.loft` with `-> &Mob` / `-> &Tile` place accessors.
- **`@PLN234` + `@PLN227` `par`:** Parallelize `ovshot.loft` (1350x910 overland pixel sampling over `const Overland`, currently ~35s serial) and chunk-LOD meshing in `viewer.loft` / `story.html`.

## 4 — `reinvented`

- Consume `drawing 0.5.3` directly instead of maintaining duplicated rasterizer code in `src/sprite_draw.loft`.

## Outcome

- Merged in <https://github.com/jjstwerff/crawler/pull/23> (`loft-2026-12-upgrade`, migrating `--native-release` → `--ship`, unblocking standalone C `make viewer-release`, updating registry dependencies to 2026-12 releases, and unwinding closed `#336`/`#338`/`#339`/`#496` workarounds + `-> &Mob` / `-> &Tile` place accessors).
