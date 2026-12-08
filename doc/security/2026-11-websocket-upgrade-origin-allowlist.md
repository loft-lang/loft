# WebSocket upgrade checked no Origin and gave the program no request headers

## What was wrong

The server's event pump upgraded any request that carried a `Sec-WebSocket-Key` before the program's own handler ran, and the connect event it then delivered carried no headers. A program could not refuse a WebSocket opened by another site's page, because it never saw the request's `Origin`.

## Who could reach it and how

Any web page that a user of a loft-built local tool or server visits: the browser lets a page open a WebSocket to any host, including `127.0.0.1`, and names the page's origin in the request. For a plain-HTTP listener, DNS rebinding gives a remote site the same reach under a name of its choosing.

## Cause in the code

`src/c/loft_server.h` completed the WebSocket handshake for every upgrade request it parsed, with no list of allowed origins on the listener, and set the connect event's payload to empty, so the request's headers were dropped before the program could read them.

## Cure

A listener can now name the origins whose pages may open a WebSocket: the native `ws_allow_origins(handle, origins)` (`src/c/loft_server.h` `loft_srv_allow_origins` and `loft_srv_origin_allowed`, `src/c/components/net.c`), one origin per line, compared whole and case-insensitively. With a list, an upgrade that names another origin is answered `403 Forbidden` and never becomes a client. An upgrade without an `Origin` (a client that is not a browser) is taken, and so is every upgrade while the list is empty, as before. A connect event now carries the upgrade request's headers as its payload, so a program can decide about a client by what it sent.

The library half is server 0.8.0 (`loft-libs-net` commit `ee2474a`, tag `server-v0.8.0`, published 2026-11-23, requiring loft `>=2026.11.20261121`): `srv.allow_origins([...])` and `ev.header(name)`. Users need both that loft and server 0.8.0, and a program is protected only once it names its origins.

Fixed on `main` in `05481eed9c` (PR #2604), first in daily build `05481eed9c` (2026-11-21), release v2026.12.0; library half in server 0.8.0.

## Tests that guard it

- `tests/server_natives.rs` — `the_server_natives_answer_the_same_on_the_interpreter`, `the_server_natives_answer_the_same_on_the_c` — the pump's listener allows two origins; an upgrade from `http://attacker.example` is answered `403`; a client with no origin and a page of an allowed origin connect, and the program reads the `X-Probe` header off the connect event (`welcome 1 probe`).
- The server library's own tests do not open a socket for `allow_origins`; the behaviour is tested only on the loft side above.
