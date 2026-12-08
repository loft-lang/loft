# `loft debug --serve` accepted a WebSocket from any web page

## What was wrong

`loft debug --serve` opens a local HTTP and WebSocket listener so a developer can step through a program and evaluate expressions in a browser. Before the fix, the listener upgraded any WebSocket handshake regardless of which site initiated it, evaluated loft code with the developer's full user permissions and file access, and allocated a buffer directly from a WebSocket frame's declared payload length without an upper bound.

## Who could reach it and how

Any web page a developer visited in a browser on the same machine while `loft debug --serve` was running. Because browsers allow scripts on any origin to attempt a WebSocket connection to `127.0.0.1` or `localhost` and attach the page's `Origin` header automatically, a hostile or compromised page could connect to the debugger port, send evaluation or file-write commands, or send an oversized frame header to exhaust memory.

## Cause in the code

`src/serve.rs` and `src/ws_handshake.rs` completed the RFC 6455 key exchange without inspecting the `Host` or `Origin` headers on the HTTP upgrade request, and the frame reader trusted the 64-bit extended length field before allocating the payload vector.

## Cure

`src/ws_handshake.rs` (`loopback_host` and `loopback_origin`) and `src/serve.rs` now verify that `Host` names `127.0.0.1`, `[::1]`, or `localhost` at the server's own port, and that `Origin` (when present) names the same loopback port over `http`. Inbound WebSocket frames are capped at 16 MiB before allocation.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `44294d01df` and `5c17b70758`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `tests/serve.rs` — `serve_refuses_another_sites_page` (verifies cross-origin `Origin`, mismatched port `Origin`, DNS-rebinding `Host`, and matching same-port loopback upgrades).
