<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `routing` — 2026-12 consumer review

Audited at `a475b96` (`loft-2026-10-cures`, 2026-10-25).

## 1 — `lifted`: required 2026-12 migrations & closed-issue workarounds

| Site | Finding | Action |
|---|---|---|
| `lib/{web,server,imaging}/loft.toml` | Vendored 0.2.x Rust-native crates (`[library] native`, `[native] crate`, `[wasm.bridge]`) are refused in 2026-12 (`@PLN225`), and carry pre-DN1 `return null` bodies on non-null return types | Delete `lib/{web,server,imaging}`, declare registry `web >= 0.5.0`, `server >= 0.8.0`, `imaging >= 0.5.5` in `loft.toml`, replace `web::http_get_file` at `server/server.loft:609` with `web::http_get` + `write_bytes`, and drop `'lib/web/src'` from `browser/build-store-kernel.mjs:39` |
| `Makefile:79-120`, `tools/build-blocks.sh:188`, `tools/build-base.sh:154`, `tools/refresh-region.sh:82,94` | `--native-release` is refused; `check-rustc` requires `rustc` | Replace `--native-release` with `--ship` and check for a C compiler (`loft --version` line 2) instead of `rustc` |
| `browser/store-kernel.mjs:230-536`, `browser/loft-deliver.js` | C-compiled `--html` `.wasm` links `wasi-libc` (`wasm32-wasip1`) and writes `println` via `wasi_snapshot_preview1.fd_write(1, ...)` instead of `loft_host_print` | Wire `wasi_snapshot_preview1` imports (mirroring `doc/loft-wasi.js`), route `fd_write` on `fd == 1` to `outBuf`, re-vendor `doc/loft-deliver.js` (`loftTextDecoder`), and rebuild `browser/store-kernel.wasm` |
| `.github/workflows/ci.yml:30-100`, `tools/{kernel,app}_headless_test.sh:40-41` | Installs `wasm32-wasip2` `libloft.rlib`; `make test-wasm` marked `continue-on-error: true` for closed `loft#521`; `wasmtime` lacks exception-handling flag for C `setjmp` | Install `clang`, `lld`, `wasi-libc`, `binaryen`, run `make components`, pass `-W exceptions=y` to `wasmtime`, and drop `continue-on-error` |
| `tools/loft_bug_gate.sh:124-139` (`loft#2180`) | Same-named `pub fn cell_ix` across `basemap` and `routing_kernel` | Closed upstream; promote status check to blocking regression gate |
| `lib/routing_kernel/src/routing_kernel.loft:1032-1049` (`loft#699`), `server/server.loft:361-400` | `= []` default-param wrapper `build_graph_barriers` and old `rustc E0308` locals | Closed / retired with rustc codegen; optional cleanup |
| `client/`, `tools/` (34 files) | `for x in arguments() { a += [x]; }` copy loop | Optional cleanup to `a = arguments();` |

Format-hole scope rules (`{x:spec}`) and `\0` text semantics: audited across all 28 `{var:spec}` sites; **0 violations** (`tools/name_probe.loft:55` already hoisted `best_lat`/`best_lon`).

## 2 — `beliefs`: notes re-measured

- **`docs/loft-feedback.md:2352-2361` & `server/server.loft:663-669` (`holds` — upstream candidate):** `store_bind_lazy` on a local `.store` with a mismatched `.dschema` returns `true` and only surfaces the mismatch in `store_lazy_error`, forcing whole-file `store_load` at startup.
- **`client/web_basemap_kernel.loft:407-422` (`holds`):** `expose(tag, layout)` pins the store read-only; unpinning before `store_load_keys` remains required.

## 3 — `canon`: place returns (`-> &T`) and `par` unlocks

- **`@PLN232` `-> &PTile?` place returns:** `ensure_tile` (`client/basemap/build_store.loft:51-56`, 6 double-lookup call sites) and `want_tile` (`tools/build_overview.loft:117-125`) return an integer key and immediately re-hash `idx[key]` to dodge whole-struct copy loss; both can now return `-> &PTile?` directly.
- **`@PLN234` + `@PLN227` parallel routing:** Once `@PLN234` admits read-only `const` struct/vector context args in `par(...)`, Pass 1 (`denoise_anchor` at `routing_kernel.loft:2023`, `m` local Dijkstras), Pass 2 (`assemble_stretch` at `:2029`, `m - 1` local Dijkstras), and the 26-route `network_probe.loft` / `corpus_tube.loft` gates become direct `par` loops across native threads and (with COOP/COEP + `loft-thread.js`) browser Web Workers.
- **2026-12 index-bounds elision:** Directly speeds up `heap_push`/`heap_pop` (`routing_kernel.loft:1474-1509`) and CSR walks (`dijkstra_win` `:1725-1761`).

## 4 — `reinvented`

- Un-vendoring `lib/{web,server,imaging}` retires three forked library copies (`web::http_get_file` is 2 lines over `web::http_get` + `write_bytes`).

## Outcome

- Merged in <https://github.com/jjstwerff/routing/pull/74> (`loft-2026-12-upgrade`, un-vendoring `lib/{web,server,imaging}` onto registry C-shim releases, migrating `--native-release` → `--ship`, wiring `wasi_snapshot_preview1` in `browser/store-kernel.mjs`, adopting `@PLN232` `-> &PTile?` in `ensure_tile` / `want_tile`, and passing live GitHub CI + WASM parity gate).
