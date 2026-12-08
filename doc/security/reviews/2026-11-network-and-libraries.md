# Servers, clients and the libraries — findings in depth

**Draft**, part of [the first review](2026-11-first-review.md); published with it.

The server, web and ssh natives in loft's C runtime, and the libraries that decode content or speak a protocol.

Each finding: what was wrong, who could use it, where the code is, and the cure. *Reproduced* means a program or file showed the defect before the fix; *read only* means it rested on a reading of the code.

## Fixed

### sec#4 — Server: an uncapped `Content-Length` aborted the process

- **What:** A request's `Content-Length` sized an allocation with no cap and a failed allocation called `abort()`.
- **Needs:** a remote stranger or a web page. Any client, no authentication.
- **Where:** `src/c/loft_server.h`
- **Cure:** Bodies above 16 MiB are answered `413` and dropped. `loft` `99ec82dc5b` (`78e3ba715`, `fc88eda72`). Test: `tests/server_natives.rs`, both backends.
- **Evidence:** reproduced.

### sec#5 — Server: one silent or slow peer froze the event pump

- **What:** The pump read a request with no overall deadline on the one thread that serves every client; timeouts were per read, and sends had none.
- **Needs:** a remote stranger or a web page. Any client, no authentication.
- **Where:** `src/c/loft_server.h`
- **Cure:** 500 ms initial read timeout, 5 s total request budget (`408` on expiry), and 5 s send timeout. `loft` `99ec82dc5b` (`8b07c3a16`, `fc88eda72`); trickle test in `9e84211ef8` (`de31aa067`). Test: `tests/server_natives.rs` (silent peer and `slow_peer_is_told_408`).
- **Evidence:** reproduced.

### sec#7 — HTTP client forwarded caller headers and bodies across redirects

- **What:** A redirect to another host carried the caller's headers (`Authorization`, `Cookie`) and on 307/308 its body; `https` could be redirected to `http`. (An initial check in `81da1ac83` read the redirect target after `free(h->head.p)`; caught when writing the downgrade test and fixed in `3403ce791`.)
- **Needs:** a position on the network or registry path. A server the client talks to, or an open redirect on it.
- **Where:** `src/c/loft_https.h`
- **Cure:** Cross-origin redirects strip caller headers; cross-origin bodies and `https`-to-`http` downgrades are refused. `loft` `99ec82dc5b` (`81da1ac83`) and `9e84211ef8` (`3403ce791`, `0d82e58af`). Test: `tests/web_natives.rs` (`STAY` / `DOWN` downgrade and cross-origin redirect checks).
- **Evidence:** reproduced.

### sec#12 — SSH client accepted any host key before sending the password

- **What:** The handshake verified the server's signature and accepted whichever host key made it, including across server-initiated rekeys.
- **Needs:** a position on the network or registry path. Anyone on the network path.
- **Where:** `src/c/tls/loft_ssh.c`; `loft-libs-net` `ssh/src/ssh.loft`
- **Cure:** `ssh_host_key` exposes the server's OpenSSH key fingerprint before login and locks it across rekeys; `ssh` `0.1.6` adds `connect_pinned` and `host_key`. `loft` `99ec82dc5b` (`33d699b02`) and `9e84211ef8` (`e3c19e2d0`); `loft-libs-net` `ee2474a250` (`tag: ssh-v0.1.6`). Tests: `tests/ssh_natives.rs` (`the_ssh_client_holds_the_host_key_it_accepted_on_{interpreter,c}`).
- **Evidence:** reproduced.

### sec#13 — `cbor`: a declared count kept the decoder looping

- **What:** An array or map head claiming `2^62` items looped the count after the first failed item.
- **Needs:** a remote stranger or a web page. Anyone who sends a CBOR message.
- **Where:** `loft-libs-core` `cbor/src/cbor.loft`
- **Cure:** Counts are held against remaining unread bytes; a failed item ends the loop. `loft-libs-core` `c0ae92ada7` (`tag: cbor-v0.1.14`). Test: `cbor/tests/cbor.loft`.
- **Evidence:** reproduced.

### sec#14 and sec#27 — `regex`: long repetition input overflowed the call stack

- **What:** The matcher recursed once per repetition: 80,000 characters under `\w+` overflowed an 8 MiB stack (`sec#14`), and a 50,000-call cap still overflowed 1 MiB secondary/Windows stacks (`sec#27`).
- **Needs:** someone who supplies a file. Anyone who controls the input (not the pattern).
- **Where:** `loft-libs-core` `regex/c/regex.c`
- **Cure:** Recursion depth capped in `regex` `0.6.2` (`c0ae92ada7`, `sec#14`), then replaced in `regex` `0.6.4` (`9a9a869c7e`, `sec#27`) by explicit heap-allocated backtracking state with a bounded budget so a 200,000-character input matches without growing the C stack. Test: `regex/tests/regex.loft` (`test_a_long_input_matches_and_does_not_overflow`).
- **Evidence:** reproduced.

### sec#15 — `audio`: an OGG's stated length wrapped the buffer size on 32-bit

- **What:** `frames * channels * sizeof(float)` wraps where `size_t` is 32 bits; the decoder then writes the full length.
- **Needs:** someone who supplies a file. Anyone supplying an OGG file to a browser or Tanmatsu build.
- **Where:** `loft-libs-game` `audio/c/audio_engine.c`
- **Cure:** Frame counts above `2^28` are refused before multiplication. `loft-libs-game` `a8d8c33981` (`tag: audio-v0.2.5`); crafted-OGG test in `8225ce9d8f`. Test: `audio/tests/stated_length.loft` (`test_a_stated_length_past_the_bound_is_no_clip`).
- **Evidence:** reproduced.

### sec#17 — Engine host: no deadline per handshake or frame

- **What:** Timeouts were per `recv`, so one trickling peer stalled the single-threaded game host.
- **Needs:** a remote stranger or a web page. Any peer reaching a game's port.
- **Where:** `src/c/loft_engine.h`, `src/engine_host.rs`
- **Cure:** One 5-second wall-clock deadline per WebSocket upgrade head and per frame in both Rust and C kernels. `loft` `05481eed9c` (`426fbeb8f`); trickle test in `9e84211ef8` (`5dca7ca2f`). Test: `tests/engine_host_kernel.rs` (`a_message_that_trickles_in_holds_the_kernel_no_longer_than_its_budget`).
- **Evidence:** reproduced.

### sec#18 — `server` library logged a whole malformed frame

- **What:** A malformed WebSocket frame of up to 16 MiB was logged in full, control characters included.
- **Needs:** a remote stranger or a web page. Any client of a loft-built server.
- **Where:** `loft-libs-net` `server/src/server.loft`
- **Cure:** Logs only the dropped frame's byte size. `loft-libs-net` `be97835912` (`tag: server-v0.7.7`); log test in `75e326b3a8`. Test: `server/tests/dropped_frame_log.loft` (`test_a_dropped_frame_is_logged_by_its_size`).
- **Evidence:** reproduced.

### sec#19 — HTTP client: no cap on a response's size

- **What:** Responses grew memory until `abort()`, and chunk sizes `>= 2^63` wrapped signed parsing.
- **Needs:** a remote stranger or a web page. Any server a loft program fetches from.
- **Where:** `src/c/loft_https.h`, `src/c/loft_web.h`
- **Cure:** Enforces `LOFT_MAX_DOWNLOAD` (512 MiB default) and rejects chunk lengths past `INT64_MAX`. `loft` `05481eed9c` (`3a7d92357`). Test: `tests/web_natives.rs`.
- **Evidence:** reproduced.

### sec#20 — WebSocket upgrade checked no `Origin` and exposed no request headers

- **What:** The server pump upgraded any request carrying `Sec-WebSocket-Key` before handler code ran, and `WsEvent` exposed no headers for the application to inspect.
- **Needs:** a remote stranger or a web page. Cross-site WebSocket hijacking against local tools.
- **Where:** `src/c/loft_server.h`, `src/server_native.rs`; `loft-libs-net` `server/src/server.loft`
- **Cure:** Native `ws_allow_origins` origin allow-list on listeners plus request headers on connect events in `server` `0.8.0`. `loft` `05481eed9c` (`6d655a839`); `loft-libs-net` `ee2474a250` (`tag: server-v0.8.0`). Tests: `tests/server_natives.rs` and `loft-libs-net` `server/tests/`.
- **Evidence:** reproduced.

### sec#21 — No safe path helper; `tools/viewer` served raw request paths

- **What:** `tools/viewer` passed URL request paths straight to `file()`, allowing `..` and leading-slash escapes.
- **Needs:** a remote stranger or a web page reaching the local viewer.
- **Where:** `default/02_files.loft`, `tools/viewer/src/main.loft`
- **Cure:** Added `path_inside(root, path)` (`@FR-Path-Inside`) to stdlib and gated every viewer file route on it. `loft` `05481eed9c` (`2a7b262ec`, `0a73428d6`); viewer test in `9e84211ef8` (`b385ccc28`). Tests: `tests/path_inside.rs`, `tests/viewer_markdown.rs` (`the_viewer_serves_only_paths_under_the_project_root`).
- **Evidence:** reproduced.

### sec#26 — `imaging`: PNG decode had no pixel budget

- **What:** An 8 KB PNG header declaring `8000 x 8000` (1-bit grey) expanded to 790 MB peak across the RGBA decode buffer, byte vector and `Image`.
- **Needs:** someone who supplies an image file.
- **Where:** `loft-libs-graphics` `imaging/c/imaging_png.c`
- **Cure:** Inspects dimensions with `lodepng_inspect` first and refuses images exceeding the pixel budget before allocating. `loft-libs-graphics` `1cca065f97` (`tag: imaging-v0.5.6`). Test: `imaging/tests/`.
- **Evidence:** reproduced.

### sec#28 — `crypto`: `sha256` and `hmac_sha256` over `text` stopped at the first NUL byte

- **What:** `sha256("abc\0def")` hashed only `"abc"`, and `hmac_sha256` truncated both message and key at the first NUL byte.
- **Needs:** someone who supplies input holding NUL bytes or holds one valid `(prefix, MAC)` pair.
- **Where:** `loft-libs-core` `crypto/c/crypto_glue.c`; `#c` binding docs in `loft`
- **Cure:** Passes explicit byte lengths across `#c` for text inputs and keys. `loft` `e6d995a7af` (`3e570e858`) and `loft-libs-core` `9a9a869c7e` (`crypto` `0.4.5` / `tag: crypto-v0.5.0`). Test: `crypto/tests/crypto.loft`.
- **Evidence:** reproduced.

### sec#29 — `regex`: input text was cut at the first NUL byte

- **What:** `strlen(input)` at the C boundary let `"abc\0<script>".matches("^[a-z0-9]+$")` answer `true`.
- **Needs:** someone supplying input validated by a regex pattern.
- **Where:** `loft-libs-core` `regex/c/regex.c`
- **Cure:** Passes the explicit byte length of the subject text to the C matcher and matches across embedded NUL bytes. `loft-libs-core` `9a9a869c7e` (`regex` `0.6.3` / `tag: regex-v0.6.4`). Test: `regex/tests/regex.loft` (`test_the_input_is_matched_past_a_nul`).
- **Evidence:** reproduced.

### sec#32 — `graphics`: TrueType composite glyphs had no total component budget

- **What:** Nesting depth was capped at 32, allowing exponential component fan-out: a 1.4 KB font kept `rasterize` busy past 60 seconds.
- **Needs:** someone supplying a `.ttf` font file.
- **Where:** `loft-libs-graphics` `graphics/src/`
- **Cure:** Caps total visited outlines per glyph at 256 (0.35 s on the fan-out fixture). `loft-libs-graphics` `1cca065f97` (`tag: graphics-v0.14.4`). Test: `graphics/tests/` with `graphics/tests/fonts/composite-fanout.ttf`.
- **Evidence:** reproduced.

### sec#33 — `audio`: vendored `stb_vorbis` trailed upstream v1.25 bounds

- **What:** Shipped `stb_vorbis` v1.23 lacked upstream v1.24/v1.25 bounds on residue `alloca` size and granule positions.
- **Needs:** someone supplying an OGG file.
- **Where:** `loft-libs-game` `audio/c/vendor/stb_vorbis/`
- **Cure:** Updated to `stb_vorbis` v1.25 keeping the local `CVE-2023-45682` sparse guard, pinned in `VENDOR.md`. `loft-libs-game` `56b756efe8` (`tag: audio-v0.2.8`) and `da58777`. Guarded by `scripts/thirdparty.py --check`.
- **Evidence:** confirmed against upstream commits.

### sec#42 — Server response headers accepted CR/LF

- **What:** `respond_typed` wrote `content_type` raw and `respond_with_headers` joined lines on `
` without rejecting `
`.
- **Needs:** a client of a server that echoes request data into response headers.
- **Where:** `src/c/loft_server.h`
- **Cure:** Truncates `content_type` at the first control byte and drops any header line containing control bytes. `loft` `e6d995a7af` (`9ca02ede5`). Test: `tests/server_natives.rs`.
- **Evidence:** reproduced.

### sec#43 — HTTP client: control bytes/spaces in URLs and headers, and default-port redirect stripping

- **What:** URL paths and header lines were written raw in C, and `example.com` → `example.com:443` counted as cross-origin.
- **Needs:** application-interpolated URLs/headers; servers redirecting to explicit default ports.
- **Where:** `src/c/loft_https.h`
- **Cure:** Refuses URLs with whitespace/control bytes and headers with control bytes; normalizes ports `80` and `443` on redirects. `loft` `e6d995a7af` (`c2fc31b76`). Test: `tests/web_natives.rs`.
- **Evidence:** confirmed and tested.

### sec#48 — `graphics`: X11 input-method text over 63 bytes read past a stack buffer

- **What:** `Xutf8LookupString` returns the required byte length on `XBufferOverflow` without filling the 64-byte stack buffer, and the handler copied `n` bytes from the stack buffer anyway.
- **Needs:** a local X11 input method or process committing >63 bytes of text.
- **Where:** `loft-libs-graphics` `gpu_gl/c/gl_base.h`, `gpu_vulkan/c/x11_host.h`
- **Cure:** Re-allocates and retries `Xutf8LookupString` on `XBufferOverflow`. `loft-libs-graphics` `1cca065f97` (`tag: gpu_gl-v0.3.6`, `tag: gpu_vulkan-v0.2.4`); ASan CI checks in `1a283f6dfc` (`gpu_gl/tests/x11_key_text.c`, `gpu_vulkan/tests/x11_key_text.c` in `sanitize.yml`).
- **Evidence:** reproduced under AddressSanitizer.

### sec#56 — Engine host UDP state sync trusted source IP after a plaintext handshake

- **What:** UDP peers bound a seat via a plaintext `H:<cookie>` datagram and were thereafter identified solely by source IP/port.
- **Needs:** an on-path attacker on a multiplayer game's network.
- **Where:** `src/engine_host.rs`, `src/c/loft_engine.h`
- **Cure:** Issues a random 32-byte per-connection session key over the WebSocket upgrade and authenticates every UDP datagram with a keyed MAC and sequence check on both Rust and C kernels. `loft` `9e84211ef8` (`d64be8dd2`, `60acdddde`, `0c122ca5a`). Tests: `tests/engine_host_kernel.rs`, `tests/c_emit.rs` (`a_seat_and_a_listener_on_different_backends_share_the_sealed_datagram`).
- **Evidence:** reproduced.

### sec#57 and sec#65 — `crypto`: missing safe primitives, small-order X25519 keys, and unbounded Argon2id verify cost

- **What:** Callers had no `constant_time_equal`, `hmac_sha256_verify`, or password KDF, `x25519_dh` accepted small-order points yielding all-zero shared secrets (`sec#57`), and `password_verify` initially accepted encoded Argon2id parameters up to 1 GiB and 64 passes (`sec#65`). Also, pre-`0.5.2` WASM `cr_random` returned `0` until wired to `__wasi_random_get` (`crypto` `0.5.2`, `bd18dfe`).
- **Needs:** callers building authentication or verifying untrusted password hashes.
- **Where:** `loft-libs-core` `crypto/`
- **Cure:** Added `constant_time_equal`, `hmac_sha256_verify`, Argon2id `password_hash`/`password_verify`, and all-zero `x25519_dh` rejection in `crypto` `0.5.0` (`9a9a869c7e`), and capped `password_verify` stored parameters to 256 MiB and 10 passes in `crypto` `0.5.1` (`56dc055757`). Test: `crypto/tests/crypto.loft`.
- **Evidence:** reproduced.

### sec#58 — TLS, SSH and WebSocket protocol floors

- **What:** BearSSL offered CBC/SHA-1 suites; SSH accepted 1024-bit RSA host keys; WebSocket client masks used clock/length values and servers accepted unmasked client frames.
- **Needs:** an on-path attacker or cross-origin browser script.
- **Where:** `src/c/tls/loft_tls.c`, `src/c/tls/loft_ssh.c`, `src/c/loft_web.h`, `src/c/loft_https.h`, `src/c/loft_server.h`, `src/c/loft_engine.h`, `src/engine_host.rs`, `src/serve.rs`
- **Cure:** Forward-secret AEAD suites only in TLS client and listener; RSA >= 2048 bits in SSH; OS CSPRNG WebSocket client masks and mandatory client-mask enforcement across all four WebSocket server implementations. `loft` `e6d995a7af` (`d358afdfd`, `797d8a76f`); wire tests in `9e84211ef8`. Tests: `tests/server_natives.rs` (`suites_offered_by_a_listener`), `tests/web_natives.rs` (`the_client_offers_only_aead_suites`), `tests/ssh_natives.rs`, `tests/engine_host_kernel.rs` (`an_unmasked_client_frame_closes_the_connection`).
- **Evidence:** reproduced.

### sec#59 — Docs: stale skip-verify comment and `random` library warning

- **What:** `web.loft` had mentioned a non-existent `LOFT_WS_INSECURE_SKIP_VERIFY` switch (already removed in `loft-libs-net` `cd99f3a`), and `random` did not state that PCG64 is non-cryptographic.
- **Needs:** misleads callers choosing a generator for secrets.
- **Where:** `loft-libs-core` `random/src/random.loft`
- **Cure:** Documented in `random` `0.5.3` (`9a9a869c7e`) that `random` is not for keys, tokens or salts (directing callers to `crypto`).
- **Evidence:** confirmed by reading.
