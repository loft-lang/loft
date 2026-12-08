# HTTP client forwarded the caller's headers and body across redirects, and followed https to http

## What was wrong

When the HTTP client followed a redirect, it sent the caller's headers unchanged to whatever server the `Location` named, so an `Authorization` or `Cookie` header meant for one server went to another. On a 307 or 308 it also sent the request body there. A redirect from `https` to plain `http` was followed, so the request continued over an unencrypted channel.

## Who could reach it and how

A server the client talks to, or anyone who can make that server redirect (an open redirect on it), by answering with a `Location` that points at another host or at an `http://` URL. A network attacker on the path of the plain-http leg could then read what the downgraded request carried.

## Cause in the code

`src/c/loft_https.h` (`loft_http_open`) rebuilt the next URL from the `Location` value and called itself again with the same `headers` argument and, unless the redirect turned the request into a `GET`, the same `body`. Nothing compared the redirect's scheme and authority with the server the caller named.

The first fix added the downgrade check but read the `Location` value after `free(h->head.p)`, the response head it points into. It compared freed memory, so the redirect from https to http was still followed.

## Cure

`src/c/loft_https.h` now decides whether a redirect stays with the same server (a relative `Location`, or the same scheme and authority). A redirect to another server is followed without the caller's headers. A redirect that would carry the body to another server, and any redirect from `https` to `http`, is refused with `Redirect Refused`. The scheme is read from the `Location` before the head that holds it is freed. A redirect on the same server is followed as before.

The header and body half first reached `main` in `99ec82dc5b` (PR #2602). The https-to-http refusal only took effect with the use-after-free fix in `9e84211ef8` (PR #2657).

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/web_natives.rs` — `the_web_natives_answer_the_same_on_every_backend` — a redirect on the same server keeps the caller's header (`HOP 200 [GET  v2]`); a redirect to a second local test server arrives without it (`AWAY 200 [GET  ]`); a 307 that would carry the body there is refused (`AWAY307 0`); over https, a redirect on the same server is followed (`STAY 200 secure`) and one to plain http is refused (`DOWN 0`). The test servers are in `tests/common/web_server.rs` and the test file itself (the TLS one).
