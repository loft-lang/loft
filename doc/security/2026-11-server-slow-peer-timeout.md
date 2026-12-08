# HTTP server event pump stalled indefinitely on a silent or trickle peer

## What was wrong

One TCP client that connected and sent nothing — or dripped a request one byte at a time — blocked the single-threaded HTTP server event pump and kept every other client waiting.

## Who could reach it and how

Any unauthenticated client able to open one TCP connection to a loft HTTP server and either remain silent or send bytes slowly inside the per-call `recv` timeout.

## Cause in the code

`src/c/loft_server.h` read the HTTP request synchronously inside the single-threaded accept/event pump using only per-`recv` socket timeouts rather than an overall request deadline, and set no send timeout on responses.

## Cure

`src/c/loft_server.h` gives a newly accepted peer 500 ms to deliver its first bytes, enforces a 5-second total wall-clock budget for the full HTTP request (answering `408 Request Timeout` and closing the socket when exceeded), and sets a 5-second send timeout per socket write.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `8b07c3a16c` and `fc88eda72f`), first installable from the `2026-11-20` daily build of `99ec82dc5b` (trickle-peer test added on `main` in `9e84211ef8`).

## Tests that guard it

- `tests/server_natives.rs` — `the_server_natives_answer_the_same_on_the_interpreter` and `the_server_natives_answer_the_same_on_the_c` (silent-peer check and `slow_peer_is_told_408`, which drips one byte per 100 ms and asserts `408` within budget).
