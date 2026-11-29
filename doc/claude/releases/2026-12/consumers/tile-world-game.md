<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `tile-world-game` — 2026-12 consumer review

Audited at `18429cf` (`main`, 2026-11-18 — already conforms to `@C98`, `@C140` `pub` fields, `#width 32`, `[c] shim`, and `--ship`).

## 1 — `lifted`: packaging & 12 closed November `loft#` workarounds

- **Replace `fetch-libs.sh` tarball-from-`main` bootstrap with a root `loft.toml`:** All 26 upstream packages fetched by `fetch-libs.sh:11-38` (`tile_world 0.14.1`, `gpu 0.4.3`, `gpu_gl 0.3.6`, `gpu_record 0.3.1`, `scene3d 0.6.2`, `screen 0.2.1`, `tiles 0.7.2`, `audio 0.2.8`, `input 0.3.1`, `hex_ground 0.1.3`, etc.) are now published in the registry; only `local/raster3d` stays `{ path = "local/raster3d" }`.
- **Drop redundant `--native-c` flag & hardcoded binary path:** `--native` and `--html` use C unconditionally (`play-web.sh:23`, `README.md:21`, `BROWSER_EDITOR.md:24`, `tools/gpu_compare.loft:4`); default `LOFT` in `play-log.sh:15`, `play-web.sh:15`, `checks/playlog.sh:9` to `loft`.
- **All cited November `loft#` blockers are closed on `main`:**
  - `loft#2507` & `#2510` (`tiles::clear` / `tile_world::clear` interpreter symbol collision) — restore `tiles::clear` in `tools/scene3d.loft` and enable `--interpret` runs on `main.loft` and `checks/game.loft`.
  - `loft#2509` (`hexterrain.loft` / `render3d.loft` renamed inner loop locals), `#2508` (ARM64 >8th narrow C arg), `#2489` (7 `*_doc = json_parse(..)` locals), `#2494` (`intent.loft` `hall_rooms` side-as-int workaround), `#2492`.
  - `loft#2234` + `#2700` (`--tests` with `--lib` `[c] shim`): `checks/game.loft` and `checks/view3d.loft` can move into `tests/`; retire `repro/loft-element-frees-owner` (`#2404`) and `repro/loft-interp-copyout` (`#2265`).

## 2 — `beliefs`: notes re-measured

- `HANDOFF.md` and `HANDOFF_FROM_LOFT.md` open-bug sections (`#2507`–`#2510`, `#2489`–`#2494`) are all resolved on `main`.

## 3 — `canon`: `-> &T` and `par` shard building

- **`@PLN232` `-> &Fighter` / `-> &Cell`:** Directly supports `BUILD.md:94`'s "One fighter" hero/enemy unification (`hurt(fighter_at(lv, id), dmg)`).
- **`@PLN234` + `@PLN227` `par`:** Parallelize 32x32 hex shard / 8x8 tile mesh generation (`18429cf`) across cores and browser Web Workers.

## 4 — `reinvented`

- Finish `HANDOFF_FROM_LOFT.md:110-129` step L8: port `render3d.loft` (first-person view) from legacy `graphics::Window`/`Shader`/`GpuMesh` onto `gpu` + `scene3d` alongside `fixedview.loft` (fixing dual-window X11 focus and enabling headless `gpu_record` tests), and add `gpu_metal` / `gpu_vulkan` / `gpu_host`.

## Outcome

- Merged in <https://github.com/loft-lang/tile-world-game/pull/1> (`loft-2026-12-upgrade`, replacing `fetch-libs.sh` with root `loft.toml` + `loft.lock` + `.loft/api/` over published registry packages, retiring redundant `--native-c` flags and closed November `loft#` workarounds/repros, and verifying all 536 tests + `--html` web build).
