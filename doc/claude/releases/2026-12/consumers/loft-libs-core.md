<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-core` — 2026-12 library review

Audited on `origin/main` @ `56dc055` (2026-11-25; packages `zttext`, `crypto`, `arguments`, `cbor`, `random`, `regex`, `script`).

## 1 — `lifted`: bugs, closed-issue workarounds & manifest gaps

- **`crypto/c/crypto_glue.c:180-185, 216` (CRITICAL 4-target parity defect):** `cr_random` returns `0` under `#if defined(__wasm__)`, causing `random_bytes(n)` (and `hpke_seal_base`, `ecdsa_p256_keygen`, `password_hash`) to return `""` on `--html` and `--native-wasm`.  Under 2026-12 WASI libc (`doc/loft-wasi.js` `random_get` → `crypto.getRandomValues` in browser; host CSPRNG in `wasmtime`), call `getentropy` / `__wasi_random_get` and publish `crypto 0.5.2`.
- **`zttext/src/zttext.loft:22`:** `zttext_version()` returns hardcoded `"0.1.3"` while `zttext/loft.toml` is `0.1.6`.
- **`zttext/src/zttext.loft:1437-1453` (closed `loft#338`):** `sort_spans` allocates a brand-new `ins: vector<Span>` on every outer iteration (`O(n²)` vector allocations) because in-place struct swap used to fail.  Rewrite as in-place insertion sort.
- **`crypto/src/crypto.loft:424-430` (closed `loft#2233`):** Inline `b64_decode(b64) ?? []` and drop the workaround local `r`.
- **`arguments/loft.toml`:** Add missing `description`, `repository`, `categories`, and `width32`.
- **`*/bench/bench.loft`:** Update `--native-release` header comments to `--ship`.

## 2 — `beliefs`: notes re-measured

- **`cbor/src/cbor.loft:93-102`:** Header claims `encode_map` must avoid marker arrays, vector element writes, and nested vectors for `--native` parity — lifted; all three work identically across interpreter and C backend.

## 3 — `canon`: `O(n²)` / per-char / per-byte loops & `-> &T`

- **`cbor/src/cbor.loft:93-145, 173`:** Replace `encode_map`'s second `O(n²)` rank scan and 1-byte-at-a-time `keybuf` / `CText` append loops with an in-place sorted index permutation and slice appends; add `get(m: const CborValue, key: text) -> const &CborValue` (`@PLN232`) for zero-copy map inspection.
- **`zttext/src/zttext.loft:15-20, 52-56, 121-147, 441-468, 1214-1335`:** Evaluate migrating `Doc.buf` / `buf_slice_text` from pre-`char_slice` `vector<character>` (`O(|doc|)` char-by-char copy per keystroke + `out += "{ch}"`) onto `text.char_slice`, and mutate `out[k].rect.x = cx` / `np[li].count += p.count` in place instead of reconstructing nested structs.

## 4 — `reinvented`

- Wire WASI CSPRNG in `crypto_glue.c` (`__wasm__` stub above).

## Outcome

- Merged in <https://github.com/loft-lang/loft-libs-core/pull/66> (`crypto 0.5.2` chunked WASI `__wasi_random_get` CSPRNG + `#2233` cleanup, `cbor 0.1.15` `encode_map` + `cbor::get -> const &CborValue`, `zttext 0.1.7` version string + in-place `sort_spans` + in-place field writes, `arguments 0.2.9` manifest metadata & `--ship` bench headers).
