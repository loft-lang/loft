# SSH client accepted any host key before sending the password

## What was wrong

The SSH client verified the server's signature over the key exchange, but accepted whichever host key made that signature. A program had no way to learn which key the server held, so it could not tell the real host from an impostor before `ssh_login` sent the password.

## Who could reach it and how

Anyone on the network path between a loft program and its SSH server. They could answer the connection with a host key of their own, complete the handshake, and receive the password the program then sent.

## Cause in the code

`src/c/tls/loft_ssh.c` checked that the server's signature over the exchange was valid for the host key the server sent, and stopped there. No key was kept or exposed to the caller, and a key exchange started later in the session (a rekey) could bring a different key without notice. The ssh library (`loft-libs-net`, `ssh/src/ssh.loft`) had nothing to compare against.

## Cure

`src/c/tls/loft_ssh.c` records the key the server proved it holds, named as OpenSSH names one (`SHA256:` and the unpadded base64 of the key blob's SHA-256). The new native `ssh_host_key(handle)` (`src/c/loft_ssh.h`, `src/c/components/net.c`) returns that name once `ssh_connect` answers and before `ssh_login` sends anything. A rekey that brings a different key ends the session.

The ssh library 0.1.6 (`loft-libs-net` commit `ee2474a`, tag `ssh-v0.1.6`, published 2026-11-23, requiring loft `>=2026.11.20261121`) adds `connect_pinned(host, port, key)`, which closes the connection when the server holds another key than the one named, and `session.host_key()` for a program that keeps its own list. Plain `connect` still accepts whatever key the server holds: a program is protected only when it uses `connect_pinned` or compares `host_key()` before it logs in. Users need both a loft with the native and ssh 0.1.6.

The native first reached loft `main` in `99ec82dc5b` (PR #2602). The rekey and key-retention tests landed in `9e84211ef8` (PR #2657).

Fixed on `main` in `9e84211ef8` (PR #2657), first in daily build `9e84211ef8` (2026-11-26), release v2026.12.0; library half in ssh 0.1.6.

## Tests that guard it

- `tests/ssh_natives.rs` — `the_ssh_natives_keep_their_promises_on_the_interpreter`, `the_ssh_natives_keep_their_promises_on_the_c` — the test works out the host key's `SHA256:` name itself from the test server's public point and requires `ssh_host_key` to report the same name before login; an unknown handle names no key.
- `tests/ssh_natives.rs` with `tests/fixtures/ssh_natives/host_keys.loft` — `the_ssh_client_holds_the_host_key_it_accepted_on_the_interpreter`, `the_ssh_client_holds_the_host_key_it_accepted_on_the_c` — a server-started rekey with the same key goes on; one with another key ends the session before anything more is read.
- `connect_pinned` against a live server has no test in `loft-libs-net`; its `ssh/tests/connect_fail.loft` covers only a failed session (a pinned connect to a closed port fails and names no key).
