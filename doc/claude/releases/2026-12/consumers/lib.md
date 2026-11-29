<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `lib` (in-tree) — 2026-12 library review

Audited at `9d7c5d515e` (`lib/{audience_crystal,engine_host,process,git,code.loft,lexer.loft,parser.loft,docs.loft,logger.loft,testlib.loft}` plus sibling proposed example `../loft-lib-mariadb`).

## 1 — `lifted`: closed `@P` workarounds, incident logs & manifests

- **`lib/audience_crystal/src/audience_crystal.loft:130-137, 581-595, 813-945` & `tests/03-crystal-incr.loft`:**
  - Remove ~50 lines of dated `2026-05-22` status prose for closed `@P311`–`@P318`.
  - Retire `@P290` parallel-array workaround in `CellSnap` (`L130-137`), dead Rust-borrowck `@P293` hoist in `pick_color` (`L581-595`), and 18 `#915`-prefixed loop vars.
- **`lib/engine_host/src/engine_host.loft:252-254`:** Update stale comment saying handler registry *"waits on collected closures (@P213/@P214)"* (both closed).
- **`lib/{audience_crystal,git,process,engine_host}/loft.toml`:** Add missing `description` fields.
- *(Note on unpublished `../loft-lib-mariadb`: its `loft.toml` declares Rust `[library] native` + `[native] crate`, which 2026-12 refuses — migrate to `[c] shim` + `#c` before reviving.)*

## 2 — `beliefs`

- None beyond `@P213/@P214` and `@P290/@P293` above.

## 3 — `canon`: `@PLN232` `-> &IByteCode` & `@PLN234` `par`

- **`lib/code.loft:265-312`:** `end_block`, `else_if`, and `end_if` repeat a 9-line index/re-write dance on `self.code[b]`; collapse via a `-> &IByteCode` place-returning helper (`@PLN232`).
- **`lib/audience_crystal/src/audience_crystal.loft:863-873`:** `crystal_incr_rebuild_chunks` is a direct `@PLN234` `par(...)` candidate over dirty chunks.

## 4 — `reinvented`

- Clean.

## Outcome

- Fixed and verified in `aeee2ee8ad` on `tuxedo-pr2700-next` (`lib/code.loft` OOB-safe `type_name`/`def_type`, `lib/audience_crystal` cleanup + `crystal_editor_gold` pass, `lib/engine_host` comment refresh, and `[package] description` across `lib/*/loft.toml`).
