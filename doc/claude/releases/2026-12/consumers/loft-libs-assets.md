<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-assets` — 2026-12 library review

Audited on `origin/main` @ `ca791ae` (2026-11-13; packages `assets`, `mesh3d`, `glb`).

## 1 — `lifted`: closed-bug workarounds & manifest metadata

- **`assets/src/assets.loft:196-203`:** `blob_put` executes `b[key] = null;` before `b[key] = Blob { ... }` to dodge a pre-fix text-keyed `hash` duplicate-record bug.  Once `assets`'s `loft` floor advances, collapse to single `b[key] = Blob { ... }`.
- **`glb/src/glb.loft:108-130, 284-300`:** Probe whether the 16-statement `result += ...` chain (written for an old `++` return-concat + `Vec3` type bug) and two-pass `mm_i` loop (`indexed-assignment OOB lint`) can simplify on 2026-12.  *(Note: `{qx:.6}` format-hole scope fix already landed in `glb 0.1.8` `ca791ae`.)*
- **`glb/loft.toml` & `mesh3d/loft.toml`:** Add missing `description`, `repository`, `categories`, and `width32`.

## 2 — `beliefs`

- `assets/src/assets.loft:215-216` use of `store_persist_copy` is confirmed intentional (compacting store pages for HTTP range-read locality).

## 3 — `canon`

- Rename `#915`-prefixed locals in `assets/src/assets.loft` (`oe_*`, `bb_*`, `pg_*`) and `mesh3d/src/{math,mesh}.loft` (`mul_*`, `mu_*`, `mf_*`); evaluate `@PLN234` `par` for `assets` sprite `band_boxes` / `opaque_extent` packing.

## 4 — `reinvented`

- None.

## Outcome

- Merged in <https://github.com/loft-lang/loft-libs-assets/pull/23> (`assets 0.5.3` single keyed write in `blob_put` + `#915` local renames, `mesh3d 0.1.6` & `glb 0.1.9` manifest metadata, `width32`, and local renames).
