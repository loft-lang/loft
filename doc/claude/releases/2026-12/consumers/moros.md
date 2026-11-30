<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `moros` — 2026-12 consumer review

Audited at `425f2c5` (`plan/7-hex-editor`, 2026-09-08; also covers snapshot checkout `lavition`).

## 1 — `lifted`: migrations & closed-issue workarounds

- **2026-10 / 2026-11 / 2026-12 surface updates:**
  - Add `#package` to intra-package modules and `pub` to cross-package fields across 1,075 private struct fields (`@C140`), remove 2 remaining `not null` field modifiers, and update bare `use` to `@C98` rules (retiring `tools/basenames.sh` written for closed `loft#912`/`#949`/`#976`).
  - Relax exact pins `mesh3d = "0.1.1"` (`lib/glb_read/loft.toml:6` → `>=0.1.5`) and `hex_body = "0.3.1"` (`lib/moros_sim/loft.toml` → `>=0.3.6`), add `loft = ">=2026.12.0"` floor to `lib/glb_read/loft.toml`, and `loft update` all locked packages (`graphics 0.8.0 → 0.14.4`, `server 0.5.0 → 0.8.0`, `web 0.3.4 → 0.5.0`, `crypto 0.3.7 → 0.5.2`, `hex_*`).
- **All 7 `⛔ OPEN` rows in `doc/claude/LOFT_HANDOFF.md:45-51` are closed upstream:** `loft#948`, `#949`, `#976`, `#1012`, `#1027`, `#1045`, and **`#950`** (`--html` `RuntimeError: unreachable` on part thumbnails — retired with rustc wasm codegen; re-enable `make probe-p6` / thumbnail rows at `Makefile:694,717`).
- **Closed-issue code workarounds:** `loft#774`/`#775`/`#796` (`src/editor_server.loft:3588-6937`, `lib/hex_editor/src/session.loft:62`), `loft#772` (`water.loft:192`), `loft#744` (`meta.loft:12`), `loft#1090` (`gesture.loft:8134`), `loft#1164` (`editor_run.loft:638`).

## 2 — `beliefs`: notes re-measured

- `Makefile:157` and `CLAUDE.md:711-720` notes about rustc native codegen and wasm thumbnail traps are lifted under 2026-12's C backend.

## 3 — `canon`: `-> &T` and `par` unlocks

- **`@PLN232` `-> &T`:** Replace local copy-and-writeback ceremony in `src/editor_server.loft:3588-4734` (`loft#774`) and `moros_map` hex lookups with `-> &Session` / `-> &Hex` place accessors.
- **`@PLN227` + `@PLN234` `par`:** Chunk meshing (`lib/hex_mesh`) and part thumbnail generation (`part_thumb_wire` over 20 parts) can run in parallel across native threads and `--html` Web Workers (when served with COOP/COEP).

## 4 — `reinvented`

- Deduplicate `moros_map`'s `hex_distance` against `hex_grid`, un-yank/republish `lavition_ui` (`0.1.2` with `char_slice` cleanup) so `moros` and `stage` share one UI rect package, and evaluate migrating `editor_client.loft` / `hex_mesh` onto `gpu` + `scene3d` + `screen` + `input 0.3.1`.

## Outcome

- Merged in <https://github.com/jjstwerff/moros/pull/30> (`loft-2026-12-upgrade`, updating dependencies across `lib/moros_*` onto C-shim `graphics 0.14.5` / `server 0.8.0` / `web 0.5.0` / `crypto 0.5.2`, re-enabling `#950` `--html` part thumbnails, cleaning `lavition_ui` `char_slice`, and unwinding closed `#774`/`#775` session copy-backs).
