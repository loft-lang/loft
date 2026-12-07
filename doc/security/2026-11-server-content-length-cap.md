# HTTP server allocated uncapped `Content-Length` and aborted on failure

## What was wrong

A single HTTP request declaring a multi-gigabyte `Content-Length` caused a loft-built server to attempt an allocation of that exact size and terminate the process when allocation failed.

## Who could reach it and how

Any unauthenticated remote client or browser page able to open a TCP connection to a server built with loft's HTTP server natives. Only the request header line needed to be sent; the client did not need to transmit the body bytes.

## Cause in the code

`src/c/loft_server.h` parsed the `Content-Length` header without an upper bound and passed the requested byte count straight to the heap allocator, calling `abort()` on out-of-memory.

## Cure

`src/c/loft_server.h` caps request bodies at 16 MiB (`LOFT_SERVER_MAX_BODY`). Any request declaring or streaming a body above 16 MiB is answered with `413 Payload Too Large` and its connection is closed without allocating the body buffer.

Fixed in `loft` commit `99ec82dc5b` (PR #2602, merging `78e3ba7156` and `fc88eda72f`), first installable from the `2026-11-20` daily build of `99ec82dc5b`.

## Tests that guard it

- `tests/server_natives.rs` — `the_server_natives_answer_the_same_on_the_interpreter` and `the_server_natives_answer_the_same_on_the_c` (verifies oversized `Content-Length` receives `413` while subsequent requests still succeed).
