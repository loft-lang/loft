<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-graphics` — 2026-12 library review

Audited on `origin/main` @ `1cca065` (2026-11-24; 17 packages: `drawing`, `stage`, `graphics`, `scene3d`, `text2d`, `gpu*`, `imaging`, `gridmesh`, `shapes`, `tiles`, `tween`).

## 1 — `lifted`: closed-issue workarounds & retired flags

- **`stage/src/stage.loft:2035-2046, 2555-2580` (closed `loft#1017`):** `layer_at` and `view_at` construct a fresh `Layer` / `View` copying every field on each call (`view_camera_x`/`y` allocate and drop a `View` to read one `float`).  Replace with `-> const &Layer` / `-> const &View` (`@PLN232`) or direct return; also retire the closed `loft#1013` comment at `stage.loft:2148-2154`.
- **`drawing/src/drawing.loft:1076-1079` (closed `loft#1086`):** Replace `pub tol: float = 0.02` + ICE warning with `pub tol: float = DEFAULT_TOL` (declaring `DEFAULT_TOL` above `Check`).
- **`loft#2598` floor notes** in `{drawing,stage,text2d,scene3d,gpu_host,gpu_paint}/loft.toml`: `loft#2598` is closed on `main`; future API-unchanged data bumps no longer need to raise `api_compatible_with`.
- **Missing `description` in `loft.toml`:** Add to `gridmesh/loft.toml` and `shapes/loft.toml`.
- **`drawing/bench/compare.py` & `*/bench/bench.loft`:** Replace `--native-release` with `--ship`.

## 2 — `beliefs`: stale anti-loft benchmark prose

- **`drawing/README.md:175-239`:** Still carries a 2026-09-07 `rustc -O` / `libloft.rlib` table declaring **FAIL (4.3x–262x slower than Rust)** across every routine.  Move historical numbers out or refresh against 2026-12 C `--ship` (`laptop.tsv` median `1.30x`, `0` routines > `3x`).

## 3 — `canon`: `(Perf-Teach)` local naming, `-> &T`, and `par`

- **Remove `#915`-era function-initials local prefixing in teaching corpus (`55` functions):** `41` functions across `drawing/src/{brush,drawing,raster}.loft` (`lock_ribbons` has 41 `lr_*` locals, `lock_layer` 40 `ll_*`, `fronds` 38 `fd_*`), `12` in `graphics/src/{graphics,on_gpu}.loft`, and `2` in `shapes/src/shapes.loft`.
- **`@PLN232` `-> &T` showcase in `stage/src/stage.loft`:** Add `node(self: Stage, idx: integer) -> &StageNode`, `layer(...) -> &Layer`, `view(...) -> &View` (plus `const` variants), and bind `nd = &self.st_nodes[i]` in transform/clip propagation (`stage.loft:380-454`, currently indexing `self.st_nodes[i]` 19 times in one loop).
- **`@PLN234` `par` candidates:** `graphics::resample` (Lanczos/bicubic row passes) and `drawing`'s `lock_layer` / `composite_layer` over read-only brush/coeff structs.

## 4 — `reinvented`

- `stage/src/stage.loft:609-632` duplicates `UiRect`/`DrawRect` from `lavition_ui` (`@PLN145 D0`, blocked on `lavition_ui` 0.1.0/0.1.1 being yanked in `loft-registry`).

## Outcome

- Opened with auto-merge armed in <https://github.com/loft-lang/loft-libs-graphics/pull/129> (`stage 0.21.3` `#1017` copy removal + `-> &StageNode` place accessors, `drawing 0.5.4` `DEFAULT_TOL` + 2026-12 C `--ship` README & bench refresh + `#915` renames, `graphics 0.14.5` `@P390` `draw_bezier` slice fix, `gridmesh 0.2.9` & `shapes 0.5.6` manifest metadata).
