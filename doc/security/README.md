<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->
# Security write-ups

Each finding fixed in this repository is written up here once its fix has been installable
for a week ([SECURITY.md](https://github.com/loft-lang/loft/blob/main/SECURITY.md)): what was
wrong, who could reach it and how, the cause, the cure, and the tests that guard it.  Each of
those tests names its write-up.  `sec#N` is the number a finding had while it was private;
the reviews below cite findings by it.

| sec# | Write-up | Published issue |
|---|---|---|
| 1 | [`loft debug --serve` accepted a WebSocket from any web page](2026-11-debug-serve-origin.md) | [loft#2823](https://github.com/loft-lang/loft/issues/2823) |
| 2 | [Game debug control channel trusted any loopback connection](2026-11-debug-control-origin.md) | [loft#2805](https://github.com/loft-lang/loft/issues/2805) |
| 3 | [Registry index signature waived by default on `loft install` and bypassed by malformed `.sig`](2026-11-registry-index-signature.md) | [loft#2806](https://github.com/loft-lang/loft/issues/2806) |
| 4 | [HTTP server allocated uncapped `Content-Length` and aborted on failure](2026-11-server-content-length-cap.md) | [loft#2807](https://github.com/loft-lang/loft/issues/2807) |
| 5 | [HTTP server event pump stalled indefinitely on a silent or trickle peer](2026-11-server-slow-peer-timeout.md) | [loft#2787](https://github.com/loft-lang/loft/issues/2787) |
| 6 | [`loft self-update` re-read its verified archive through a predictable `/tmp` path](2026-11-self-update-staging.md) | [loft#2808](https://github.com/loft-lang/loft/issues/2808) |
| 7 | [HTTP client forwarded the caller's headers and body across redirects, and followed https to http](2026-11-http-redirect-credential-forwarding.md) | [loft#2788](https://github.com/loft-lang/loft/issues/2788) |
| 8 | [Saved store record numbers and element lengths were trusted without record-level bounds](2026-11-store-image-soundness.md) | [loft#2824](https://github.com/loft-lang/loft/issues/2824) |
| 9 | [Torn or damaged store files had no optional integrity guard](2026-11-store-image-guard.md) | [loft#2825](https://github.com/loft-lang/loft/issues/2825) |
| 10 | [C `.dschema` layout reader overflowed its work stack on wide structs and repeated `group=` lines](2026-11-c-layout-reader-overflow.md) | [loft#2789](https://github.com/loft-lang/loft/issues/2789) |
| 11 | [Vector `[x; n]` size arithmetic wrapped on large counts](2026-11-vector-fill-capacity-overflow.md) | [loft#2790](https://github.com/loft-lang/loft/issues/2790) |
| 12 | [SSH client accepted any host key before sending the password](2026-11-ssh-host-key-not-checked.md) | [loft#2791](https://github.com/loft-lang/loft/issues/2791) |
| 16 | [`json_parse` overflowed the call stack on deeply nested arrays or objects](2026-11-json-parse-nesting-limit.md) | [loft#2809](https://github.com/loft-lang/loft/issues/2809) |
| 17 | [Multiplayer engine host had no overall deadline per WebSocket handshake or frame](2026-11-engine-host-frame-deadline.md) | [loft#2792](https://github.com/loft-lang/loft/issues/2792) |
| 19 | [C HTTP client had no cap on response body size and signed-wrapped large chunk lengths](2026-11-http-client-response-cap.md) | [loft#2810](https://github.com/loft-lang/loft/issues/2810) |
| 20 | [WebSocket upgrade checked no Origin and gave the program no request headers](2026-11-websocket-upgrade-origin-allowlist.md) | [loft#2826](https://github.com/loft-lang/loft/issues/2826) |
| 21 | [`tools/viewer` served arbitrary filesystem paths and stdlib lacked a root-containment path helper](2026-11-path-inside-and-viewer-traversal.md) | [loft#2793](https://github.com/loft-lang/loft/issues/2793) |
| 22 | [Shipped `--html` exports accepted `LOFT_*` environment switches from the page URL](2026-11-html-ship-url-switches.md) | [loft#2811](https://github.com/loft-lang/loft/issues/2811) |
| 24 | [Store soundness walk skipped index B-trees, spatial/trie radix trees, and stored references](2026-11-store-soundness-trees-and-refs.md) | [loft#2827](https://github.com/loft-lang/loft/issues/2827) |
| 25 | [Interpreter store block copies checked bounds only in debug builds](2026-11-interpreter-block-copy-bounds.md) | [loft#2812](https://github.com/loft-lang/loft/issues/2812) |
| 30 | [`read_bytes` of a file over 4 GiB wrote past the vector it read into](2026-11-read-bytes-4gib-overflow.md) | [loft#2794](https://github.com/loft-lang/loft/issues/2794) |
| 31 | [Typed JSON `$ref` pointers resolved without checking target type or record liveness](2026-11-json-ref-type-and-liveness.md) | [loft#2813](https://github.com/loft-lang/loft/issues/2813) |
| 34 | [`loft update`, `pin`, `bundle export`, `registry sync`, and `compat` accepted unsigned registry indexes by default](2026-11-registry-sibling-commands-strict.md) | [loft#2814](https://github.com/loft-lang/loft/issues/2814) |
| 35 | [A validly signed but old registry index or advisory feed was accepted, and an unreadable feed read as no advisories](2026-11-registry-feed-rollback-and-freshness.md) | [loft#2795](https://github.com/loft-lang/loft/issues/2795) |
| 36 | [Registry index and advisory feed signatures lacked domain separation](2026-11-registry-signature-domains.md) | [loft#2828](https://github.com/loft-lang/loft/issues/2828) |
| 37 | [`loft bundle import` copied an offline bundle's index and advisories into the cache without verifying signatures](2026-11-bundle-import-verification.md) | [loft#2815](https://github.com/loft-lang/loft/issues/2815) |
| 38 | [Package tarballs missing a `<pkg>-<version>/` top directory unpacked into the registry cache root](2026-11-tarball-root-directory-containment.md) | [loft#2816](https://github.com/loft-lang/loft/issues/2816) |
| 39 | [Downloaded prebuilt native library artifacts were placed on their load path before SHA-256 verification](2026-11-binary-artifact-verify-before-write.md) | [loft#2817](https://github.com/loft-lang/loft/issues/2817) |
| 40 | [`store_load_url` pinned the store image SHA-256 without pinning its `.dschema` layout sidecar](2026-11-store-load-url-sidecar-pin.md) | [loft#2818](https://github.com/loft-lang/loft/issues/2818) |
| 41 | [A paged remote store's page table wrapped on a 32-bit target, and paged reads trusted their transport unsaid](2026-11-paged-store-page-table-wrap.md) | [loft#2829](https://github.com/loft-lang/loft/issues/2829) |
| 42 | [HTTP server response helpers allowed CR/LF header injection in content types and header lines](2026-11-server-response-header-crlf.md) | [loft#2819](https://github.com/loft-lang/loft/issues/2819) |
| 43 | [C HTTP client wrote raw spaces and control characters in URLs/headers and dropped same-origin headers on default ports](2026-11-http-client-control-chars-and-default-port.md) | [loft#2820](https://github.com/loft-lang/loft/issues/2820) |
| 44 | [A library file in the working directory outranked the version the lock pins](2026-11-working-directory-outranked-lock-pins.md) | [loft#2796](https://github.com/loft-lang/loft/issues/2796) |
| 45 | [Native builds and other staging used predictable paths in the shared temp directory](2026-11-shared-temp-scratch-paths.md) | [loft#2797](https://github.com/loft-lang/loft/issues/2797) |
| 46 | [Debug server and control channels accepted any local connection](2026-11-debug-channel-run-token.md) | [loft#2798](https://github.com/loft-lang/loft/issues/2798) |
| 47 | [`LOFT_LEGACY_REGISTRY` bypassed index signatures and package SHA-256 verification](2026-11-legacy-registry-env-removed.md) | [loft#2799](https://github.com/loft-lang/loft/issues/2799) |
| 49 | [Without HOME, the cache fell back to the shared temp directory with no owner check](2026-11-homeless-cache-shared-temp.md) | [loft#2800](https://github.com/loft-lang/loft/issues/2800) |
| 50 | [A submitted library's tests ran on the machine that holds the registry signing key](2026-11-library-vetting-beside-a-signing-key.md) | [loft#2830](https://github.com/loft-lang/loft/issues/2830) |
| 51 | [A `--ship` Android build was signed with the debug keystore](2026-11-android-ship-debug-keystore.md) | [loft#2801](https://github.com/loft-lang/loft/issues/2801) |
| 52 | [Exported `--html` web games on the same origin shared one `localStorage` save key](2026-11-html-per-page-save-key.md) | [loft#2821](https://github.com/loft-lang/loft/issues/2821) |
| 54 | [Three C runtime defects on inputs at the edge of their range](2026-11-c-runtime-edge-guards.md) | [loft#2802](https://github.com/loft-lang/loft/issues/2802) |
| 55 | [`f#read(n) as text` constructed unvalidated `String` values from arbitrary file bytes](2026-11-file-read-text-utf8-validation.md) | [loft#2822](https://github.com/loft-lang/loft/issues/2822) |
| 56 | [Engine host UDP state sync identified a peer by its source address](2026-11-engine-host-udp-datagram-auth.md) | [loft#2803](https://github.com/loft-lang/loft/issues/2803) |
| 58 | [C TLS offered SHA-1 CBC suites, SSH accepted 1024-bit RSA host keys, and WebSockets accepted weak/missing client masks](2026-11-tls-ssh-and-websocket-floors.md) | [loft#2804](https://github.com/loft-lang/loft/issues/2804) |
| 61 | [A text of exactly one NUL byte was the null text, so input could null a whole result](2026-11-lone-nul-text-read-as-null.md) | [loft#2782](https://github.com/loft-lang/loft/issues/2782) |
| 62 | [Reference to a `hash` element kept reading a displaced or reused slot when its key was inserted again](2026-11-displaced-hash-entry-reference.md) | [loft#2784](https://github.com/loft-lang/loft/issues/2784) |
| 63 | [Hoisted vector loops trusted an unwalked store's vector length word past its record room](2026-11-hoisted-vector-header-room-bound.md) | [loft#2785](https://github.com/loft-lang/loft/issues/2785) |
| 64 | [The store soundness walk did not check a hash table's layout against its records](2026-11-store-walk-hash-layout.md) | [loft#2783](https://github.com/loft-lang/loft/issues/2783) |
| 66 | [C hoisted vector loops read and wrote past the record when a loaded length word claimed more than it held](2026-11-c-held-vector-room-bound.md) | [loft#2786](https://github.com/loft-lang/loft/issues/2786) |

## Reviews

Each batch of findings came from a review, published with it:

- [The first security review of loft — November 2026](reviews/2026-11-first-review.md)
- [Servers, clients and the libraries — findings in depth](reviews/2026-11-network-and-libraries.md)
- [The package registry — findings in depth](reviews/2026-11-registry.md)
- [Stores and the runtime — findings in depth](reviews/2026-11-stores-and-runtime.md)
- [Developer tooling and the environment — findings in depth](reviews/2026-11-tooling-and-environment.md)
