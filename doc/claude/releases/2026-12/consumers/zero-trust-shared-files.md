<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `zero-trust-shared-files` — 2026-12 consumer review

Audited at `f77617a` (`docs-push-keepalive`, 1 doc commit ahead of `main` `4bdb7be`).

## 1 — `lifted`: required 2026-12 migrations, UTF-8 hazards & closed issues

| Site | Finding | Action |
|---|---|---|
| `loft-libs-core/crypto` (`crypto_glue.c:216`) | **Upstream library blocker:** `cr_random` returns `0` under `#if defined(__wasm__)`, making `random_bytes` / `hpke_seal_base` / `password_hash` return `""` in `--html` & `--native-wasm` | Wire WASI `getentropy` / `__wasi_random_get` in `loft-libs-core/crypto` and publish `crypto 0.5.2` first |
| 66 `loft.toml` + `loft.lock` files | Lockfiles pin deprecated Rust-native releases (`crypto 0.3.14`, `web 0.4.5`, `server 0.7.5`) refused by 2026-12 | Raise floors to `crypto >= 0.5.2`, `web >= 0.5.0`, `server >= 0.8.0` (`cbor >= 0.1.14`, `pluginabi >= 0.1.10`) and run `loft update` |
| `lib/ztfont/loft.toml:6-10`, `lib/ztpdf/loft.toml:6-10` | Declare Rust `[library] native` + `[native] crate` (`fontdue` / `ttf-parser`), refused by 2026-12 | Port both to **pure loft** (matching `graphics 0.14`'s pure-loft TTF table reader + `[[embed]]` for `DejaVuSans.ttf`, unlocking `ztpdf` on WASM too) or ANSI-C `[c] shim`s |
| `client/{boardui,notesui,sheetui,ztedit,ztkv,ztui}/loft.toml` | Declare Rust `[wasm.bridge] crate` + `[wasm.bridge.routes]`, no longer compiled or linked by `--html` | Replace each ~35-LOC Rust crate with a ~25-LOC `c/<pkg>.c` `[c] shim` (`#if defined(LOFT_BROWSER)` `import_module("loft_<pkg>")`) + `#c` bindings, keeping `wasm/host.js` |
| `plugins/parity_check.mjs:40-59` (+ duplicate `plugins/lwwplug/parity_check.mjs`) | Proxy `() => 0` stub for unknown imports leaves `*written = 0` on `wasi_snapshot_preview1.fd_write`, hanging WASI stdio | Load `loft-wasi.js` imports before `WebAssembly.Instance` (mirroring `tools/wasm_repro.mjs`) and deduplicate `lwwplug/parity_check.mjs` |
| **27 sites across 15 `.loft` files** (`client/docmodel`, `protocol/wrap`, `lib/ztident`, `plugins/oplog`, `server/{footprint,sync,invite,opsurface,directory}`, `tools/{ztbackup,syncagent,ztexport,ztclient,import/*}`) | `for i in 0..len(s) { ... s.byte_at(i) ... }` truncates multi-byte UTF-8 document lines, paths, and CRDT keys | Replace `len(s)` with `size(s)` in byte loops (`ztexport::byte_len` → `size(s)`), and replace custom `text_lt`/`text_le` with built-in `<` / `<=` |
| Closed `loft#2157`, `#2158`, `#672`, `#671`, `#660`–`#662`, `#651`, `#425`, `#338` | Defensive local copies & comments across `boardplug:188`, `ztjson:6-16,172,239`, `ztacme:146,208`, `notesui:61`, `ztcbor:56`, `docmodel:291`, `oplog:30` | Unwind defensive copies, return `text` directly from `ztjson::ser`, and refresh `README.md`, `DEPENDENCIES.md`, `doc/ROADMAP.md`, `doc/RUNNING.md`, `doc/LIBRARIES.md`, `upstream/LOFT_HANDOFF.md` |

Format-hole scope rules: audited; **0 violations**.  2026-12 `"\0"` valid 1-byte `text` fixes `\u0000` round-trips in `ztjson.loft:80-84` and binary-base64 bridges.

## 2 — `beliefs`: notes re-measured

- **`server/ztserve/src/ztserve.loft:48-50` & `doc/RUNNING.md:90-93`:** Parallel `ids: vector<text>` kept beside `conns: vector<ConnState>` for an unfiled `server 0.2.0` Rust-cdylib truncation belief — re-probe on `server 0.8.0` (`net` component) and collapse if clean.
- **`lib/ztfont/src/ztfont.loft:59` vs `client/ztedit/src/main.loft:27`:** Contradictory comments on top-level `FNT = load_bundled()` evaluation count — align after `ztfont` migration.

## 3 — `canon` & 2026-12 feature unlocks

- **Argon2id (`crypto 0.5.1` `password_hash` / `password_verify`):** Unlocks Roadmap P3 (`DECISIONS.md §8.2` user-chosen recovery passphrases) across host and WASM.
- **`plugins/oplog` `[sandbox]` admission:** Built-in `text` `<` eliminates `oplog::text_lt`'s `byte_at` call; rewriting `sorted_indices`'s `while` merge sort as bounded `for` passes makes `oplog` directly `[sandbox]`-admitted.
- **`-> &T` place returns (`@PLN232`) & `&Tree?`:** Replace whole-vector/struct cloning on every edit step in `ztedit`, `boardui`, `notesui`, `sheetui`, `boardplug`, and `ztserve`.
- **`par` on native + `--html` Web Workers (`@PLN227` + `@PLN234`) & `--ship`:** Enables parallel chunk encryption (`ztchunk`/`ztbackup`) and client search (`doc/SEARCH.md`), `server 0.8.0` `allow_origins` hardens `ztserve` against CSWSH, and `--ship` removes the `rustc` server requirement noted in Plan `#114`.

## 4 — `reinvented`

- Retire `text_lt` / `text_le` in `oplog`, `docmodel`, `footprint`, `sync` (use built-in `text` `<` / `<=`) and `ztexport::byte_len` (use `size(s)`).

## Outcome

- Merged in <https://github.com/jjstwerff/zero-trust-shared-files/pull/122> (`loft-2026-12-upgrade`, bumping manifests/lockfiles onto C-shim releases incl. `crypto 0.5.2`, porting `ztfont`/`ztpdf` and the 6 `client/*` wasm bridges off retired Rust crates, wiring `loft-wasi.js` in `parity_check.mjs`, and fixing all `0..len(s)` + `byte_at` UTF-8 truncation sites).
