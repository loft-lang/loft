<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `dryopea` — 2026-12 consumer review

Audited at `fd06171` (`main`, 2026-08-31).

## 1 — `lifted`: migrations & 16+ closed `loft#` workarounds

- **2026-10 / 2026-11 / 2026-12 surface updates:**
  - Add `#package` to internal `src/*.loft` modules or run `scripts/pub_migrate.py` across 411 private struct fields (`@C140`), update bare `use` to `use m::*;` (`@C98`), drop unused `moros_map` path entry in `loft.toml:84`, and `loft update` all 8 registry deps (`graphics 0.9.4 → 0.14.4`, `imaging 0.2.2 → 0.5.6`, `hex_body 0.3.2 → 0.3.6`, etc.).
  - Flip `Makefile:155-159`, `scripts/build_maps.sh:44`, `scripts/validate.sh:57`, and `scripts/validate_gl.sh:52` from forced `--interpret` (kept for closed `loft#866`) to C `--native` / `--ship`; change `Makefile:231` `--native-emit *.rs` to `loft --check`.
  - Update `CLAUDE.md:1135-1145` / `src/persist.loft:36` (`store_persist_bind` was retired in 2026-11 in favor of `store_persist_copy` + `.dschema`).
- **Closed-issue workarounds ready to unwind:** `loft#894` (`carry.loft:337`, `errand.loft:1281`, `poi.loft:627,1039`), `loft#974` (`pose.loft:248-264`, `poi.loft:468-1144`), `loft#877`/`#880` (`flow.loft:78`, `passable.loft:545`, `spawn.loft:2840`), `loft#918` (bottom-up fn ordering in 7 files), `loft#955`/`#962` (`scenario.loft:104`, `moat.loft:241`, `tower.loft:99`), `loft#915` (122 of 131 loops prefixed), `loft#876` (`damage.loft:498` 6-field cap).

## 2 — `beliefs`: notes re-measured

- **`src/spawn.loft:1375-1408` ("NEVER bind a FlowField to a local — 2250x copy"):** **Lifted** (measured in `@PLN231` probes 55–60: 18–34 ms vs 26–30 ms on C; zero-copy with `-> const &FlowField`).
- **`docs/LOFT_GOTCHAS.md` (13 cited `loft#` issues):** Every cited issue is closed on `main`.

## 3 — `canon`: `-> &T` and `par` unlocks

- **`@PLN232` `-> &T` / `-> const &T`:** Restore `field_of(fields, kind) -> const &FlowField` (`spawn.loft:1375`), `partset_get(...) -> const &Part` (`part.loft:250`), and mutable entity accessors (`-> &Enemy`, `-> &Helper`, `-> &Tower`, `-> &Carry`).
- **`@PLN234` `par` on `flow_build` / `errand_fields` (`docs/PROFILING.md:49-55`, ~69% of suite time):** Independent per-class and per-POI BFS sweeps over read-only `(PaintedWorld, HeightLayer)` structs can now run in parallel across cores.

## 4 — `reinvented`

- Migrate raw OpenGL calls in `ground_gl.loft`, `entity_gl.loft`, `play_view.loft` onto `gpu` + `gpu_record` / `scene3d` + `screen` (eliminating `xvfb-run` from `validate_gl.sh`), and evaluate `tween 0.1.3` for `render_camera.loft:550`.

## Outcome

- Merged in <https://github.com/jjstwerff/dryopea/pull/6> (`loft-2026-12-upgrade`, merging `graphics-0.14` onto `main`, flipping `validate.sh` and `validate_gl.sh` onto C `--native` / `--ship`, restoring `field_of -> const &FlowField` and `partset_get -> const &Part`, and clearing closed `loft#` workarounds).
