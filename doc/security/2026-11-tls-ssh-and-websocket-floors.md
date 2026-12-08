# C TLS offered SHA-1 CBC suites, SSH accepted 1024-bit RSA host keys, and WebSockets accepted weak/missing client masks

## What was wrong

Four protocol-floor weaknesses sat in the network stack: the C BearSSL client and TLS server listener offered legacy non-AEAD CBC/SHA-1 cipher suites; the SSH client accepted RSA host keys shorter than 2048 bits; WebSocket client frame masks were drawn from a clock-seeded PRNG in C and from payload length in the engine-host client; and WebSocket server endpoints accepted unmasked client frames in violation of RFC 6455 § 5.1.

## Who could reach it and how

An on-path network attacker against legacy TLS/SSH peers, or a cross-origin browser script attempting cache-poisoning frame injection through predictable or omitted WebSocket client masks.

## Cause in the code

`src/c/tls/loft_tls.c` registered BearSSL's full default suite profile including CBC suites; `src/c/tls/loft_ssh.c` checked RSA signature validity without enforcing a 2048-bit modulus floor; `src/c/loft_web.h` and `src/c/loft_https.h` generated client frame masks without OS CSPRNG bytes; and `src/c/loft_server.h`, `src/c/loft_engine.h`, `src/engine_host.rs`, and `src/serve.rs` did not close connections when a client frame arrived with the mask bit cleared.

## Cure

`src/c/tls/loft_tls.c` restricts both the C TLS client and TLS server listener to forward-secret ECDHE + AES-GCM / ChaCha20-Poly1305 AEAD suites; `src/c/tls/loft_ssh.c` refuses RSA host keys under 2048 bits; WebSocket clients draw frame masks from OS entropy (`getentropy` / `RtlGenRandom` in C, per-thread random key in Rust); and every WebSocket server listener (`loft_server.h`, `loft_engine.h`, `engine_host.rs`, and `serve.rs`) closes connections that send an unmasked client frame.

Fixed in `loft` commit `e6d995a7af` (PR #2606, merging `d358afdfdf` and `797d8a76f1`), first installable from the `2026-11-21` daily build of `e6d995a7af` (wire-level cipher-suite, RSA-1024, and unmasked-frame tests added on `main` in `9e84211ef8`).

## Tests that guard it

- `tests/server_natives.rs` — `suites_offered_by_a_listener` (verifies EC and RSA TLS listeners reject CBC-only `ClientHello` and accept AEAD).
- `tests/web_natives.rs` — `the_client_offers_only_aead_suites`.
- `tests/ssh_natives.rs` — `the_ssh_client_holds_the_host_key_it_accepted_on_the_interpreter` and `the_ssh_client_holds_the_host_key_it_accepted_on_the_c` (verifies RSA-1024 host key refusal and RSA-2048 login).
- `tests/engine_host_kernel.rs` — `an_unmasked_client_frame_closes_the_connection`.
