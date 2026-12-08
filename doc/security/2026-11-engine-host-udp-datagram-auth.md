# Engine host UDP state sync identified a peer by its source address

## What was wrong

After the WebSocket handshake, the engine host's UDP state-sync channel identified a client by the source address of its datagrams. The cookie that bound a UDP path to a connection travelled in a plaintext upgrade header and again in the client's plaintext `H:<cookie>` hello, and it stayed valid for the whole session. Anyone who saw it could bind the seat to their own address. And a single datagram with a forged source address, `S:9223372036854775807:<payload>`, installed the attacker's payload as the newest sample and made every genuine update after it stale, freezing that player.

## Who could reach it and how

Someone on the network path of a game, who can read the cookie and take the seat. The freeze needs no cookie and no path position, only the ability to send a UDP datagram with a client's source address. Forged keepalives from a client's address also held a path open past its timeout.

## Cause in the code

`src/engine_host.rs` (the UDP loop) and the C kernel `src/c/loft_engine.h` accepted any datagram whose source address matched a bound path, took its sequence number as given, and let `conflate_slot` drop every later sample with a lower sequence number. The hello carried the cookie in the clear, and the cookie was never cleared after binding.

## Cure

At the WebSocket upgrade each connection gets a random 32-byte session key from the operating system (`getrandom` in Rust, `loft_eh_os_random` in C), sent with the connection id in the `X-Loft-UDP` header of the 101 response. Every datagram in both directions is sealed: kind, connection id, sequence number, payload, and a 16-byte HMAC-SHA256 tag under that key over a direction byte and everything before the tag (`mod seal` in `src/engine_host.rs`, `loft_eh_open` and its twins in `src/c/loft_engine.h`). A datagram whose tag does not open, or whose sequence number the 64-wide replay window has already seen, changes no slot, path or keepalive. Only an authenticated sequence number advances a slot. The source address is a routing hint: the newest authenticated datagram moves the path (NAT rebinding). The hello carries no secret. Both runtimes speak the same format.

The seal is as strong as the channel that carried the key: under `ws://` the key crosses the network in plain text, so such a session is protected against off-path forgery but not against an observer of the WebSocket upgrade; the module documentation calls it LAN-grade. The UDP payload is authenticated, not encrypted. The datagram format changed, so a client and server of different versions do not bind UDP and stay on the WebSocket.

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0.

## Tests that guard it

- `tests/engine_host_udp.rs` — `a_forged_max_seq_sample_freezes_no_slot` — a sample claiming the highest sequence number from the client's own address, under another key, reflected, or untagged, is not applied and does not make the next genuine sample stale; on `--interpret` and `--native-c`.
- `tests/engine_host_udp.rs` — `a_replayed_hello_from_another_address_takes_no_seat` — a captured hello replayed from another socket takes no seat.
- `tests/engine_host_udp.rs` — `forged_keepalives_do_not_hold_a_path_open` — forged, reflected, untagged and replayed keepalives do not keep a path alive past its timeout.
- `tests/engine_host_udp.rs` — `a_genuine_datagram_from_a_new_address_moves_the_path` — an authenticated datagram from a new address rebinds the path.
- `tests/c_emit.rs` — `a_seat_and_a_listener_on_different_backends_share_the_sealed_datagram` — a C listener with an interpreted seat and the reverse exchange sealed datagrams.
- `src/engine_host.rs` — `seal::tests::hmac_sha256_matches_rfc_4231`, `a_sealed_datagram_opens_only_under_its_key_and_direction`, `the_replay_window_takes_each_seq_once`, `an_offer_round_trips` — the seal's own unit tests. The wire format is written independently for the tests in `tests/common/udp_wire.rs`.
