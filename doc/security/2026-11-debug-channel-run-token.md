# Debug server and control channels accepted any local connection

## What was wrong

`loft debug --serve` (its page and WebSocket), a game's control listener (`LOFT_DEBUG_CONTROL`) and agent debug commands on a game's own port refused a page of another site by its `Origin`, but took any other connection from loopback. These channels evaluate code and read and edit the program's frames with the rights of the user who started the session.

## Who could reach it and how

Another local account on the same machine while a debug session or game with a control channel runs. Every process can connect to a loopback port, whatever account runs it, and a client that is not a browser sends no `Origin`.

## Cause in the code

`src/serve.rs`, `src/engine_host.rs` and the C engine `src/c/loft_engine.h` checked the `Origin` header (and, for agent commands on the game port, only that the peer was on loopback), with no credential tying a connection to the session.

## Cure

Each process that opens a debug channel draws a 128-bit token once from the operating system's random source (`getrandom` in Rust, `src/debug_token.rs`; `RtlGenRandom` or `/dev/urandom` in the C engine) and answers only a request whose URL names it (`ws://127.0.0.1:<port>/ws?t=<token>`), compared in constant time. The token is printed on the line that already gives the port, which only the launcher reads, and passed to processes the session starts in `LOFT_DEBUG_TOKEN`, so one session keeps one token; the page `--serve` serves carries it. A host whose random source fails opens no channel. `--rpc` and the DAP adapter run over stdio and need no token. This holds on the interpreter and the C engine alike (design decision `@C172`, `doc/claude/DEBUG_CHANNELS.md`).

Fixed on `main` in `7c6972f869` (PR #2640), first in daily build `fb49c3f12c` (2026-11-25), release v2026.12.0.

## Tests that guard it

- `src/debug_token.rs` — `only_the_runs_token_admits`, `the_request_target_is_the_first_lines_second_word` — only the exact token admits a request.
- `tests/serve.rs` — `serve_refuses_another_sites_page` — the `--serve` page without the run's token, the page with another token, and the socket without the token are answered `403`.
- `tests/engine_host_kernel.rs` — `s5_client_swap_under_running_world`, `s5_c_client_swap_under_running_world` — the control listener refuses a peer with no token and one with another token, on the interpreter's kernel and the C build's.
- `tests/engine_host_kernel.rs` — `an_agent_command_on_the_game_port_needs_the_runs_token` — on the game port a debug command is answered only for a peer that named the run's token, on both backends.
