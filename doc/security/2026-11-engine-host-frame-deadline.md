# Multiplayer engine host had no overall deadline per WebSocket handshake or frame

## What was wrong

A single peer connecting to a multiplayer game host (`engine_host`) and dripping an HTTP upgrade header or WebSocket frame a byte at a time stalled the single-threaded game loop for every connected player.

## Who could reach it and how

Any remote peer able to reach a multiplayer game server's TCP port and send bytes slowly enough to reset each individual `recv` timeout without finishing a frame.

## Cause in the code

`src/engine_host.rs` and `src/c/loft_engine.h` relied on per-`recv` socket timeouts rather than a wall-clock deadline covering the entire WebSocket handshake header or inbound frame.

## Cure

`src/engine_host.rs` (`read_exact_by`) and `src/c/loft_engine.h` enforce a 5-second total wall-clock deadline for each WebSocket upgrade header and for each inbound frame on both the Rust and C engine-host kernels, dropping peers that exceed the budget.

Fixed in `loft` commit `05481eed9c` (PR #2604, merging `426fbeb8ff`), first installable from the `2026-11-21` daily build of `05481eed9c` (both-kernel trickle test added on `main` in `9e84211ef8`).

## Tests that guard it

- `tests/engine_host_kernel.rs` — `a_message_that_trickles_in_holds_the_kernel_no_longer_than_its_budget` (tests both Rust and C kernels against trickled upgrade headers and trickled frames while asserting a well-behaved peer is answered on time).
- `src/engine_host.rs` — `a_message_that_trickles_in_runs_out_of_budget`.
