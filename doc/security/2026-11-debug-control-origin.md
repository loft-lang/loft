# Game debug control channel trusted any loopback connection

## What was wrong

When a game ran with `LOFT_DEBUG_CONTROL=1`, any WebSocket peer connecting from the local machine could send `D!:` control commands to read or overwrite variables, stop the game, or launch an executable named in the message.

## Who could reach it and how

Any web page open in the developer's browser while a local game session ran with `LOFT_DEBUG_CONTROL=1`. A browser tab connecting to `ws://127.0.0.1:<port>` originates from a loopback socket address, so an address-only check treated the page as a trusted local tool.

## Cause in the code

`src/engine_host.rs` and `src/c/loft_engine.h` gated `D!:` control frames only on whether the peer's TCP socket address was loopback, ignoring the HTTP `Origin` header sent during the WebSocket upgrade.

## Cure

`src/ws_handshake.rs` (`foreign_origin`), `src/engine_host.rs` (`ws_upgrade`), and `src/c/loft_engine.h` now inspect the `Origin` header during upgrade. Connections carrying a non-loopback `Origin` are refused on the dedicated client control endpoint and marked as foreign on the game port so any `D!:` control frames they send are dropped.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `16f31d42bc`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `tests/engine_host_kernel.rs` — `s7_client_debug_over_its_own_endpoint` (via `ws_refused_as`, checking foreign `Origin` refusal on the control endpoint).
- `tests/serve.rs` — `serve_game_debug_control_end_to_end`.
