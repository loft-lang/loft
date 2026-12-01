<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-world` — 2026-12 library review

Audited on `origin/main` @ `a18065b` (2026-11-20; 16 packages: `hex_*` family + `tile_world`).

## 1 — `lifted`: closed-issue workarounds & manifest metadata

- **`tile_world/src/tile_world.loft:117-147` (closed `loft#2216`):** `TerrainKind` and `ThingKind` are identical structs kept apart solely because two keyed collections of one record type in a struct used to share records.  Unify into one internal kind record.
- **`hex_field/src/hex_field.loft:1226-1236, 1324-1336` & `hex_form/src/formtext.loft:94-98` (closed `loft#982`):** Restore early `if !seen { return st; }` / `if n == 0 { return f; }` returns in `stencil_rotate`, `stencil_mirror`, and `form_canon` so empty inputs stop allocating 5 fresh stores per call.
- **`hex_recover/src/formcensus.loft:68-84` (closed `loft#338`):** Retire stale `#338` comment and sort `sort_keys` in place rather than copying into `out`.
- **14 `loft.toml` manifests missing `description` / `repository` / `categories`:** Populate metadata across `hex_body`, `hex_draw`, `hex_edge`, `hex_field`, `hex_fit`, `hex_form`, `hex_place`, `hex_recover`, `hex_roof`, `hex_shape`, `hex_terrain`, `hex_way`, `hex_world` (+ `repository`/`categories` on `hex_grid`), and trim closed `loft#2566` boilerplate comments; update `--native-release` → `--ship` in `*/bench/bench.loft`.

## 2 — `beliefs`

- `@PLN224` (`hex_edge` / `hex_shape` integer sub-lattice for 32/64-bit float rounding parity) delivered 2026-11-30: hex_field 0.1.13, hex_shape 0.1.12 and hex_edge 0.2.9 published, both declaring `width32` (loft-libs-world#65–#68).

## 3 — `canon`: `#915` prefixes, `-> &T`, and `par`

- Rename `#915`-prefixed locals in `hex_world/src/hex_world.loft:114-182, 366` and `9` `*/bench/bench.loft` files.
- Evaluate `@PLN234` `par` on `hex_terrain` (erosion/moisture), `hex_ground` (`ground_height`/`ground_sharpen`), and `hex_recover` (`formcensus`).  *(Note: SoA parallel vectors in `pub struct Rig` / `hex_edge` are public API/data shapes — revisit only on a planned major bump.)*

## 4 — `reinvented`

- None across `origin/main` (shared lattice primitives already sit in `hex_grid` and `hex_field`).

## Outcome

- Merged in <https://github.com/loft-lang/loft-libs-world/pull/63> (`tile_world 0.14.2`, `hex_field 0.1.12` & `hex_form 0.1.10` empty-input early returns `#982`, `hex_recover 0.1.8` in-place `sort_keys` `#338`, `hex_world 0.2.4` local renames, and all 14 `hex_*` `loft.toml` manifests populated from `registry/index.json`).
