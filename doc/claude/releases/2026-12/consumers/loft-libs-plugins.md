<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-plugins` — 2026-12 library review

Audited on `origin/main` @ `66fabda` (2026-11-02; package `pluginabi`).

## 1 — `lifted`: dependency floor & closed `loft#651` note

- **`pluginabi/loft.toml`:** Bump `crypto = ">=0.3.11"` floor to `">=0.5.2"` (C-shim `crypto` with wasm CSPRNG fix) so fresh resolves cannot pick a deprecated 0.3.x release.
- **`pluginabi/tests/pluginabi.loft:66-72`:** Remove stale comment claiming `loft#651` *"fires reliably as a standalone program"* (closed in `763fc179f`).

## 2 — `beliefs`

- **`pluginabi/src/pluginabi.loft:54-58`:** Re-verify comment claiming private helpers must be prefixed `pa_*` to avoid cross-library symbol collisions (file/module scoping `@C139` / `@PLN2180` fixed symbol isolation).

## 3 — `canon`: double decode & `@PLN232` `-> const &CborValue`

- **`pluginabi/src/pluginabi.loft:68-86, 183-219`:** `reply_is_ok` and `check_request` decode the entire CBOR frame twice (`pa_decode_ok(frame)` then `pa_decode(frame)`), and `pa_get` deep-copies `CborValue` on lookup.  Once `cbor` exposes `get(m: const CborValue, key: text) -> const &CborValue` (`@PLN232`), decode once and inspect fields by place.

## 4 — `reinvented`

- Delegate map lookup (`pa_get`) to `cbor` once `cbor::get` lands.

## Outcome

- Merged in <https://github.com/loft-lang/loft-libs-plugins/pull/12> (`pluginabi 0.1.11` single-pass CBOR frame decode in `reply_is_ok` / `check_request`, `crypto >= 0.5.1` & `cbor >= 0.1.14` floors, retired `#651` / `pa_*` notes).
