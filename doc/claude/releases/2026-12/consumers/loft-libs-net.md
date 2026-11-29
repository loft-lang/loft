<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `loft-libs-net` — 2026-12 library review

Audited on `origin/main` @ `ee2474a` (2026-11-23; packages `web`, `server`, `ssh`, `game_protocol`, `plugin_runtime`).

## 1 — `lifted`: closed-issue comments & 2026-12 NUL-text notes

- **`web/src/web.loft:293-344`, `web/docs/01-getting-started.loft:89-95`, `web/tests/worked-examples.loft:18`:** Refresh NUL-byte prose for 2026-12 (`CHANGELOG.md:63-69`): `character(0)` remains `character`'s null sentinel, whereas `text` now holds `"\0"` and `text_from_bytes([0u8])` without turning into `null`.
- **`server/src/server.loft:45`:** Remove stale pre-two-pass comment `Types (must come before all functions)`.
- **`game_protocol/examples/{hello_client.loft:12-17, tictactoe_server_v2.loft:56-59}`:** Remove stale `@P213` / `@P220` workaround comments.
- *(Verified: `[native] component = "net"` in `web`, `server`, and `ssh` is the built-in C runtime component, not a retired Rust crate.)*

## 2 — `beliefs` & 3 — `canon`

- Clean on `origin/main`.

## 4 — `reinvented`

- **`web::byte_at(idx, t)` (`web.loft:316-336`):** Reverses argument order relative to stdlib `t.byte_at(idx)` and pairs with stateful `pack_reset`/`pack_u8`/`pack_take() -> text`; consider adding `vector<u8>` WebSocket binary frame helpers matching `server::tcp_respond_bytes`.

## Outcome

- No code changes needed on `origin/main` (`web 0.5.0`, `server 0.8.0`, and `ssh 0.1.6` already run on the C `net` runtime component; prose-only NUL-byte doc refresh tracked for the next `web` doc pass under `LIBRARY_DOC_REVIEW.md`).
