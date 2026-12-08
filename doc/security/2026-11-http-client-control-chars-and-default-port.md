# C HTTP client wrote raw spaces and control characters in URLs/headers and dropped same-origin headers on default ports

## What was wrong

In the C HTTP client, spaces or control characters (`\r`, `\n`, NUL, `< 0x20`) in a request URL or caller-supplied header were written verbatim into the outbound HTTP request line or header block, and a redirect between `https://example.com` and `https://example.com:443` (or `http` and `:80`) was treated as cross-origin and stripped caller headers.

## Who could reach it and how

Any remote caller input interpolated by an application into an outbound HTTP URL or header (enabling HTTP request/header injection in the C backend), and legitimate servers redirecting between implicit and explicit default ports.

## Cause in the code

`src/c/loft_https.h` formatted request paths and header lines without rejecting ASCII control bytes or spaces (unlike the interpreter's `ureq` client), and compared redirect authorities by raw port text without normalizing default ports `80` and `443`.

## Cure

`src/c/loft_https.h` rejects any URL containing whitespace or control bytes and any header line containing control bytes before opening or writing to a socket, and normalizes implicit/explicit ports `80` (`http`) and `443` (`https`) when comparing authorities across redirects.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `c2fc31b76d`), first installable from the `2026-11-21` daily build of `e6d995a7af`.

## Tests that guard it

- `tests/web_natives.rs` — `the_web_natives_answer_the_same_on_every_backend` (`CTRL` and `SPACE` test cases verifying control-byte and space refusal on both backends).
