# HTTP server response helpers allowed CR/LF header injection in content types and header lines

## What was wrong

Passing a `content_type` containing `\r\n` to `respond_typed`, or a header line containing a bare `\r` or embedded newline to `respond_with_headers`, emitted raw control bytes onto the HTTP wire and started arbitrary response headers or prematurely ended the header block.

## Who could reach it and how

A client of any loft HTTP server that echoed part of a request path, query parameter, or header into a response header or `content_type`.

## Cause in the code

`src/c/loft_server.h` joined caller-supplied header strings on `\n` and formatted `Content-Type` directly into the response head without stripping or rejecting CR, LF, or other control bytes.

## Cure

`src/c/loft_server.h` truncates `content_type` at the first control byte (`< 0x20` or `0x7f`) and omits any custom response header line containing `\r` or other control bytes so a caller header can never inject a second header line or split the HTTP response.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `9ca02ede54`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/server_natives.rs` — `the_server_natives_answer_the_same_on_the_interpreter` and `the_server_natives_answer_the_same_on_the_c` (checks `Content-Type` containing `\r\nInjected:` and custom header lines containing bare `\r`).
