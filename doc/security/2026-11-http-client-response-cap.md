# C HTTP client had no cap on response body size and signed-wrapped large chunk lengths

## What was wrong

Fetching from an HTTP server that streamed an unbounded response body grew the C HTTP client's buffer until allocation failed and aborted the process, and a chunked transfer-encoding header naming `2^63` or more bytes wrapped signed integer parsing.

## Who could reach it and how

Any remote HTTP server (or redirect target) that a compiled loft program fetched data from using the `web` / HTTP client natives.

## Cause in the code

Unlike `src/net.rs` (`read_capped` in Rust), `src/c/loft_https.h` and `src/c/loft_web.h` accumulated response bytes without enforcing `LOFT_MAX_DOWNLOAD` and parsed chunk hex lengths without rejecting values past `INT64_MAX`.

## Cure

`src/c/loft_https.h` and `src/c/loft_web.h` enforce the `LOFT_MAX_DOWNLOAD` ceiling (default 512 MiB, configurable via environment) on both `Content-Length` and streamed/chunked bodies, and terminate chunk parsing cleanly if a chunk size overflows `INT64_MAX`.

Fixed in `loft` commit `05481eed9c` (PR #2604, merging `3a7d923577`), first installable from the `2026-11-21` daily build of `05481eed9c`.

## Tests that guard it

- `tests/web_natives.rs` — `the_web_natives_answer_the_same_on_every_backend` (verifies a response at the configured `LOFT_MAX_DOWNLOAD` byte ceiling succeeds and a response one byte larger is refused on both backends).
