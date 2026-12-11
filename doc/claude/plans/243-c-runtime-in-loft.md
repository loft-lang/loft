<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 243 — The C runtime's algorithms and collections rewritten in Loft

## Status

Future (`@PLN243`, [loft-lang/plans#243](https://github.com/loft-lang/plans/issues/243)) — design
and file-by-file `src/c/` census complete; **not started**, and explicitly sequenced **after** the
base self-hosting bootstrap (`@PLN91` Stage 4) finishes.  Vendored BearSSL
(`src/c/tls/bearssl/*`, `138` files, `48,710` lines) and its TLS glue (`src/c/tls/loft_tls.c`,
`876` lines) are **out of scope** and remain an audited constant-time C archive.

## Goal

Rewrite `~43,700` lines (`~95%`) of Loft's own `45,938`-line C runtime (`src/c/loft_*.h`) as Loft
modules compiled to equivalent C by `cgen` (shared by both backends and pruned by call-graph
reachability): first the `~36,400` lines (`~79%`) of non-OS, non-Floor-0 parsers, codecs, protocol
state machines, and store collections (Waves 1–3), and then — as a later phase over safe
`lib/bits` + `lib/simd` packages and a `native_ffi`-gated `lib/sys` low-level library (outside the
base language so [@C135](../DESIGN_DECISIONS.md) holds) — `~7,300` lines (`~16%`) of FFI/target-shim
algorithms and Floor-0 store/text/vector primitives (Wave 4), leaving only the `~2,200`-line
irreducible OS/syscall/ABI/macro skin in handwritten C.

## Held to the coding standard (owner, 2026-12-11)

Two rules from [@PLN244 § The ten NASA/JPL rules](244-steady-state-allocation-reuse.md#the-ten-nasajpl-rules-and-the-part-this-plan-measures):

- **A routine arrives in loft already meeting the standard** — a loop with no end of its own
  annotated or asserted, a reason on a routine over 100 lines, `const` on a parameter it only
  reads, no dropped result.  A C function of two thousand lines is not ported as one loft
  routine of two thousand lines.
- **The skin that stays in hand-written C is held to the standard, with annotations.**  It is
  where the target conditionals of the rewritten part end up (`platform #if never enters
  .loft`), so each conditional names the target it serves and each variadic or multi-line macro
  says why a function would not do.  The C this plan rewrites is left as it is until its wave.

## Effort + design

- **Effort:** VH (seven bounded `S`–`H` sub-arcs across Waves 1–4, taken one routine family at a time after `@PLN91` Stage 4)
- **Design:** ✓ (all `188` files / `94,648` lines of `src/c/` inventoried; `#floor(1)` and `#no_store` stratification, `lib/sys` hooks, and `(Perf-Cure)` parity gate specified)
- **Last touched:** 2026-12-09

## Probed baseline and single-home invariant

**Invariant:** every computing, parsing, protocol, collection, or allocator routine above the thin
OS/ABI/compiler-macro skin has **one** implementation in Loft ([Goal E](../GOALS.md)), replaces its
`src/c/loft_*.h` twin only when its `cgen`-emitted C matches the twin's answers (differential +
ASan/UBSan + store-poison sweeps) and speed within run-to-run spread
([formal/performance.md](../formal/performance.md) `(Perf-Cure)`), and is checked at compile time
against calling any runtime operation above its own floor (`#floor(1)` for Wave 3, `#no_store` for
Wave 4).

Measuring `src/c/` (`188` files, `94,648` lines) establishes four clean buckets:

1. **Out of scope — Vendored BearSSL (`139` files, `49,586` lines):** `src/c/tls/bearssl/*`
   (`48,710` lines) + `src/c/tls/loft_tls.c` (`876` lines).  Constant-time cryptography requires
   guaranteeing that neither compiler rewrites nor C optimisers introduce secret-dependent branches
   or table lookups; BearSSL stays an external C archive.
2. **Irreducible OS / syscall / C-ABI / compiler-macro skin (`~2,200` lines, `~5%` of Loft's own C):**
   - *Compiler dialect & width macros (`~800` lines):* `loft_cc.h` (`474`), `loft_width.h` (`71`),
     `loft_os.h` (`51`), and the `loft_cx` context layout / `setjmp` macro layer in `loft_cx.h`.
   - *Stack/control-flow & foreign entry ABIs (`~500` lines):* `setjmp`/`longjmp` fault frames
     (cannot wrap in a helper call without invalidating the jump frame), generator `switch` frame
     glue, `android/loft_android_main.c` (`378`), macOS `CFRunLoop` trampoline, ESP `app_main` /
     `esp_vfs_t` struct registration, and `#c` per-arity FFI trampolines.
   - *Thin OS syscall & signal leaves (`~900` lines):* `loft_sock.h` (`369`), `loft_mapped.h`
     (`216`), and raw POSIX/Win32 `open`/`fread`/`poll`/`fork`/`pthread`/`dlopen`/`sigaction`
     leaves, where `errno`/`WSAGetLastError()`, target-varying OS structs (`struct stat`), and
     [HARDWARE_BACKENDS.md](../HARDWARE_BACKENDS.md)'s rule keeping platform `#if` out of `.loft`
     belong.
3. **Wave 1–3 convertible without new low-level hooks (`~36,400` lines, `~79%` of Loft's own C):**
   - **Wave 1 — Pure parsers, upgraders, formatters & stdlib kernels (`~10,600` lines):**
     `loft_upgrade.h` (`2,284`), `loft_parse.h` (`1,839`), `loft_json.h` (`1,388`), `loft_lex.h`
     (`1,333`), pure path/buffered-cursor logic in `loft_io.h` (`~1,000`), `log.conf`
     parser/rate-limiter in `loft_log.h` (`~650`), and Ryū/Clinger float text (`425`), stdlib
     native kernels (`996`), loopback hex `deliver` (`505`), and Unicode tables (`88`) in
     `loft_rt.h`.
   - **Wave 2 — Protocol, paged-store & engine state machines (`~7,400` lines):** `loft_engine.h`
     (`~2,000` of `2,566`), `tls/loft_ssh.c` + `loft_ssh.h` (`1,550`, calling BearSSL C functions
     for crypto), `loft_server.h` (`705`), `loft_https.h` (`536`), `loft_web.h` (`452`),
     `loft_net.h` + `components/net.c` (`642`), `loft_paged_load.h` + `loft_paged.h` (`845`), and
     `loft_lazy.h` (`~650` above thin `libsqlite3` FFI).
   - **Wave 3 — Floor-1 store collections, image persistence & deep copy (`~18,400` lines):**
     `loft_hash.h` (`2,302`), `loft_keyed.h` (`2,281`), `loft_image.h` (`2,099`), `loft_btree.h`
     (`1,018`), `loft_radix_db.h` + `loft_radix.h` + `loft_radix_walk.h` (`912`), `loft_keys.h`
     (`437`), `loft_ledger.h` (`276`), `loft_reflect.h` (`221`), `loft_par_move.h` (`108`), and
     table-driven deep copy (`1,905`), active-walk position tracking (`426`), content equality
     (`135`), and hosted-table helpers in `loft_rt.h`.
4. **Wave 4 (later phase) — Low-level target shims & Floor-0 allocator/runtime over `lib/sys` (`~7,300` lines, `~16%` of Loft's own C):**
   - **Wave 4a — FFI bridge & target-shim byte/pipe logic (`~1,500` lines):** cross-store copy and
     claim-log tracking in `loft_ffi_host.h` (`~380` of `443`), length-prefixed argv codec and
     multi-pipe drain state machine in `loft_process.h` (`~700` of `1,285`), in-memory asset VFS
     path/FD table in `loft_esp.h` (`~200` of `354`), and 16-byte free-list allocator + string/format
     routines in `wasm/loft_wasm_libc.c` (`~250` of `281`).
   - **Wave 4b — `#no_store` Floor-0 allocator, text pool & vector/diagnostic runtime (`~5,800` lines):**
     `loft_store.h` (`~1,550` of `1,664`: LLRB free-tree, `park[17]`, `lazy_free`, `loft_bits`,
     wilderness/footer coalescing, `loft_st_usage`), `loft_text.h` (`~350`: `ctz`-indexed `tp_blocks`
     pool & `loft_push`), and `loft_rt.h`'s remaining vector growth, slice pool, integer/record
     formatters, and strict-store/leak/double-free tables (`~3,900`).

### Probed design for Wave 4 (`lib/bits`, `lib/simd`, `lib/sys` + two compiler hooks)

Probing a non-store word allocator written in a Loft library (`--interpret` + `--native-emit`) and
comparing against Rust, Go, Zig, and Java Panama / C# established the exact trust and portability
boundaries:

- **What already works:** `#c` (`calloc`/`free`) + `#c_twin` (`peek_i32`/`poke_i32`/`ctz64`, as used
  in `selfhost/crt`) over scalar handles emits zero `loft_database*` / `loft_store*` / `loft_text*`
  calls and agrees across `--interpret` and `--native`.
- **Falsified assumption 1 (`value struct` inside tuples and `open_world` / `loft debug`):**
  returning `(Arena, integer)` where `Arena` is a `value struct` declines
  [`@FR-R-ValueRecord`](../../../src/value_record.rs) and falls back to `loft_database_typed` (a
  `Store` claim, which would self-recurse inside `loft_store.h`), and `@FR-R-ValueRecord` also turns
  itself off on `open_world` / hosted debug units ([src/c/mod.rs](../../../src/c/mod.rs)).  Wave 4
  therefore makes flat `value struct` unboxing (including tuple elements and 1-field handles) the
  **canonical representation in both runtimes** — flat scalar slots in bytecode, C struct/scalars
  across `@PLN206` hosted bridges, and decomposed scalar entries in `P7c` `hov[]` mid-loop debugger
  handover ([p7-design.md](206-one-store-model/p7-design.md)) — enforced by `#no_store`.
- **Falsified assumption 2 (`#c_twin` inlining outside `--ship` GNU LTO):** `release_shim_lto`
  (`src/c_driver.rs`) only inlines `[c] shim` twins under `--ship` with `-flto`.  Wave 4 adds
  `[c] inline_header = "shim/sys.h"` so `#c_twin` primitives emit `LOFT_HOT_INLINE` definitions
  directly into every C unit across `--native`, `--ship`, MSVC, ESP-IDF, and Wasm, while keeping
  their Loft bodies for `--interpret` and `loft debug` `:step`.
- **Trust split — safe CPU math vs unsafe raw memory (`@C135` preserved):**
  - **`lib/bits` & `lib/simd` (memory-safe, *no* `native_ffi` required):** `ctz`/`clz`/`popcnt`/
    `bswap`/`rotl`/`mul_hi_u64`, float-bit casts (`f32_to_bits`/`f64_to_bits`), and portable
    `value struct` vector lanes (`f32x4`, `i32x4`, `u8x16`) with bounds-checked `vector<T>`
    load/store over `#c_twin`.  Pure-Loft libraries (`imaging`, `drawing`, `cbor`, `gridmesh`,
    `audio_bus`) use them inside the sandbox and `--html` browser builds.
  - **`lib/sys` (`native_ffi`-gated under [SANDBOX.md](../SANDBOX.md)):** `sys::mem` (`alloc`,
    `alloc_aligned(bytes, align)` for SIMD/cache-line/ESP32 DMA alignment, `realloc`, `free`, typed
    `peek_*`/`poke_*`, `copy`/`move`/`zero`/`cmp`, pinned byte spans) and `sys::atomic`
    (`load_acquire`, `store_release`, `cas`, `fetch_add`, `fence`, `spin_hint`, `once_begin`/`once_end`).
- **Three-layer diversification rule (backend checks structurally impossible):**
  1. *Backend checks (`is_interpreted` / `is_native`) are impossible:* beyond
     [@C170](../DESIGN_DECISIONS_PLATFORM.md) and `c_sweep.py`, under `loft debug` (`@PLN206 P7`,
     [DEBUG.md](../DEBUG.md)) a single activation can start in compiled C, pause at a loop head
     (`loft_ho_commit`), hand its locals (`hov[]`) to the interpreter (`P7c`), and finish
     interpreted while calling compiled callees; `#c_twin` covers native instruction specialisation.
  2. *OS and device SDK APIs stay exclusively in `[c] shim`:* platform `#if` never enters `.loft`
     ([HARDWARE_BACKENDS.md](../HARDWARE_BACKENDS.md)); Win32, Cocoa/AppKit, GLX, WebGL `loft_gl`,
     and ESP-IDF `badge-bsp` headers stay behind one platform-free `.loft` API.
  3. *Hardware budgets & host toolchain conventions are typed Loft queries (every branch parses and
     type-checks on every machine):* safe resource queries (`word_bits()`, `cpu_threads()`,
     `cache_line_bytes()`, `has_threads()`, `has_filesystem()`) for sizing chunks/arenas across
     32-bit handhelds, Wasm, and desktop; plus `env#read`-gated host convention queries
     (`enum OsFamily { Linux, Macos, Windows, Android, Esp, Wasm }`, `dylib_ext()`, `exe_ext()`,
     `path_sep()`) so pure-Loft CLI/toolchain code (`selfhost` `c_driver`, `lib/process`, `@PLN179`)
     needs no C shim while placed/sandboxed libraries stay host-independent ([PLACEMENT.md](../PLACEMENT.md)).

## Composition matrix — Stage A

Before Wave 3 (`#floor(1)` runtime modules) starts, sub-arc **C0** probes and gates three
compile-time and runtime axes across `--interpret` and `--native-c`:

1. **Floor-stratification / non-recursion gate:** a `#floor(1)` module calling a high-level
   collection (`hash`, `index`, `sorted`, `spatial`, `trie`), `T.parse`, `json_parse`, or implicit
   deep record copy is **refused at compile time**; a `#floor(1)` module using scalars, fixed-width
   wrapping ops (`@PLN217`), and Floor-0 raw store-word/byte-span accessors compiles to direct
   Floor-0 calls with zero self-recursion.
2. **Exact layout, placement & fault parity:** every converted routine passes `scripts/c_sweep.py`
   (`default`, `--asan`, `--poison`, `--log`, `--stderr`, `--wasm`), and Wave 3 collections preserve
   exact record/bucket placement (`the_c_hash_table_files_every_entry_where_hash_does`, cross-reader
   `.store` byte identity in `tests/c_emit.rs`).
3. **Emitted-C performance & unit-size parity:** every converted routine's `cgen` output on
   `bench/stats.py --lanes c,cship` runs within run-to-run spread of the handwritten C it replaces,
   and `cgen` reachability prunes unused runtime routines so a minimal program's emitted `.c`
   shrinks toward the `~3.5k`-line Floor-0 kernel (relaxing `@C169` for Loft-compiled runtime
   routines).

## Sub-arcs

| Item | Effort | Scope & design | Verify (goes red if wrong) | Status |
|---|---|---|---|---|
| **C0 — Runtime census ratchet and `#floor(1)` intrinsics** | S | Add `scripts/c_runtime_census.py` classifying every non-BearSSL file/section of `src/c/` into `os-abi`, `floor0`, or `convertible` with a shrink-only ceiling on `convertible`; add `#floor(1)` compile-time stratification check and zero-overhead Floor-0 store-word / borrowed-byte-span intrinsics (building on `selfhost/crt/src/crt.loft`'s `#c_twin` accessors). | Planting a `hash` lookup or record deep copy inside a `#floor(1)` test cell fails compilation (`make falsify`); adding a line to `convertible` C headers fails `c_runtime_census.py --check`. | Future |
| **C1 — Wave 1a: Lexer, JSON, `T.parse`, and `.dschema` upgrader** | M | Port `loft_lex.h`, `loft_json.h`, `loft_parse.h`, and `loft_upgrade.h` (`~6,967` C lines) to Loft modules shared by the interpreter and `cgen`, then delete the four C headers. | `tests/c_emit.rs` 28,000-doc JSON differential, 1,750-doc `T.parse` differential, and cross-layout `.dschema` upgrade matrix pass byte-identically across `--interpret`, `--native-c`, `--asan`, and `--wasm`; JSON/parse bench rows hold within spread. | Future |
| **C2 — Wave 1b: Float text, stdlib kernels, log config, cursors, and `deliver`** | M | Port Ryū/Clinger `(F-Float-Text)` formatting/parsing, stdlib native kernels, Unicode tables, loopback hex `deliver`, `loft_log.h` config/rate-limit/formatting, and `loft_io.h` path normalisation + 4 KiB cursor buffering (`~3,650` C lines) to Loft over thin OS hooks. | `(F-Float-Text)` round-trip cells, `c_sweep.py --log --stderr`, `LOFT_VERIFY` file-cursor guards, and `bench/stats.py --lanes c,cship` match the retired C within spread; census ratchet drops by `~3.6k` lines. | Future |
| **C3 — Wave 2: HTTP/WS/SSH-2 framing, paged loaders, and `engine_host`** | MH | Port `loft_https.h`, `loft_web.h`, `loft_server.h`, `loft_net.h`, `loft_ssh.{c,h}` SSH-2 packet/KEX/channel state machines (keeping BearSSL + Ed25519 crypto primitives in C), `loft_paged*.h`, `loft_lazy.h`, and `loft_engine.h` event/swap state machines (`~7,400` C lines) to Loft over raw `loft_sock.h` / `loft_process.h` / `libsqlite3` hooks. | `tests/c_https.rs`, `tests/web_natives.rs`, `tests/server_natives.rs`, `tests/ssh_natives.rs` (incl. 3 MB window flow control), `tests/engine_host_kernel.rs`, and `tests/scripts/2177-a-malformed-image-answers-every-paged-load.loft` pass on both backends + ASan/UBSan. | Future |
| **C4 — Wave 3: `#floor(1)` store collections, persistence, and deep copy** | H | Port `loft_hash.h`, `loft_keyed.h`, `loft_btree.h`, `loft_radix*.h`, `loft_keys.h`, `loft_image.h`, `loft_par_move.h`, `loft_reflect.h`, `loft_ledger.h`, and `loft_rt.h`'s deep-copy / active-walk / content-eq routines (`~18,400` C lines) to `#floor(1)` Loft emitted on demand by `cgen` reachability. | `the_c_hash_table_files_every_entry_where_hash_does`, `.store` cross-backend persistence matrix, `c_sweep.py --asan --poison --wasm`, and `bench/stats.py --lanes c,cship` green with zero regressions; minimal program `.c` output shrinks to Floor-0 + OS headers (`< 10k` lines). | Future |
| **C5 — Wave 4a: Safe `lib/bits` + `lib/simd`, capability/host queries, `native_ffi` `lib/sys`, `#no_store` unboxing, and FFI/target-shim algorithms** | MH | Ship safe `lib/bits` (bit/word/float-bit ops + hardware-budget queries) and `lib/simd` (checked `f32x4`/`i32x4`/`u8x16` `#c_twin` lanes), `env#read`-gated `OsFamily`/toolchain-convention queries, and `native_ffi`-gated `lib/sys` (`sys::mem` incl. `alloc_aligned`, `sys::atomic`); add `[c] inline_header` and `#no_store` + canonical both-runtime flat `value struct` unboxing (covering tuples, 1-field handles, `open_world` hosted bridges, and `P7c` `hov[]` handover); port the algorithmic halves of `loft_ffi_host.h`, `loft_process.h`, `loft_esp.h`, and `wasm/loft_wasm_libc.c` (`~1,500` C lines). | `lib/bits` + `lib/simd` pass inside a `native_ffi`-denied sandbox and `--html` while `lib/sys` without `native_ffi` and `OsFamily` without `env#read` are refused (`make falsify`); planting a `Store`/`loft_text` claim inside `#no_store` fails compile; `loft debug --native` `:step` (`P7a`) and mid-loop pause handover (`P7c`) over `f32x4` / `#no_store` `value struct` locals pass with zero `Store` claims; `--native-emit`, FFI, process, ESP-header, and Wasm suites pass. | Future |
| **C6 — Wave 4b: `#no_store` Floor-0 store allocator, text pool, and vector/diagnostic runtime** | H | Port `loft_store.h` (`~1,550` lines: LLRB free-tree, `park[17]`, `lazy_free`, `loft_bits`, wilderness/footer coalescing, `loft_st_usage`), `loft_text.h` (`~350` lines: `tp_blocks` pool & `loft_push`), and `loft_rt.h`'s remaining Floor-0 vector/slice/format/diagnostic routines (`~3,900` lines) to `#no_store` Loft over `lib/sys`, leaving only the `~2,200`-line OS/ABI/macro skin in C. | `.store` mapped-file byte-identity guard (`a_store_bound_to_a_file_holds_the_same_bytes_on_both_runtimes`), allocator replay matrix, `c_sweep.py` (`default`, `--asan`, `--poison`, `--wasm`, `LOFT_WIDTH=32`), and `bench/stats.py --lanes c,cship` match retired `loft_store.h` / `loft_text.h` within spread; `c_runtime_census.py --check` ratchets total non-BearSSL C below `2,300` lines. | Future |

## Phase ordering

1. **Wait gate:** nothing in this plan starts until `@PLN91` Stage 4 (Loft compiling itself from
   Loft sources without Rust) and `@PLN242` (compiler/runtime libraries) are green.
2. **C0 → C1 → C2** first: Wave 1 (`~10.6k` lines) sits above `vector`/`text`, needs no Floor-1
   collection bootstrapping, and immediately deletes four large C headers (`loft_lex.h`,
   `loft_json.h`, `loft_parse.h`, `loft_upgrade.h`).
3. **C3** next: isolates `src/c/`'s networking, SSH framing, paged readers, and `engine_host` down
   to thin POSIX/Win32 socket and process wrappers.
4. **C4** after Wave 2: replaces the `~18.4k`-line store-collection and persistence C layer under
   `#floor(1)` compile-time stratification and cuts per-unit emitted C header size by ~75%.
5. **C5 → C6** as the final phase: lands safe `lib/bits` + `lib/simd`, typed capability/host
   queries, `native_ffi`-gated `lib/sys`, `[c] inline_header`, and `#no_store` unboxing against
   non-allocator target/FFI logic first (`C5`, `~1.5k` lines across four targets), then replaces
   Floor-0 `loft_store.h`, `loft_text.h`, and `loft_rt.h` (`C6`, `~5.8k` lines) down to the
   `~2.2k`-line OS/syscall/ABI/macro skin.

## Open design questions

1. **Precompiling Floor-1/Floor-0 runtime libraries vs emitting per unit (`@C169`):** emitting only
   reachable Loft runtime functions keeps every `.c` unit standalone (`@C169`), while packaging
   Waves 1–4 as prebuilt `@PLN242` / `LOFT_C_UNITS=1` objects avoids recompiling even reachable
   collection or allocator helpers.  Measure both on `c_sweep.py` build wall-time in C1 before
   reopening `@C169`.
2. **Ed25519 inside `loft_ssh.c`:** `src/c/tls/loft_ssh.c` currently carries a small standalone
   Ed25519 implementation because BearSSL lacks Ed25519.  In C3, move that Ed25519 primitive beside
   `loft_tls.c` in the constant-time C crypto archive while moving the SSH-2 packet/channel/KEX
   state machine to Loft.
3. **`lib/simd` lane widths across 32-bit targets:** `f32x4` / `i32x4` / `u8x16` map cleanly to
   128-bit SSE2, NEON, and `wasm_simd128`, whereas ESP32-P4 (`--native-esp`) uses PIE / scalar
   fallback; keep the `#c_twin` inline header's `#else` branch portable ISO C over four scalars so
   every target compiles from one `lib/simd` API ([HARDWARE_BACKENDS.md](../HARDWARE_BACKENDS.md)).

## Cross-arc dependencies

- **[@PLN91](91-self-host/README.md) (Self-hosting epic — prerequisite):** Strand 9 names moving
  computing routines from the C runtime to Loft; this plan executes that strand **after** Stage 4
  bootstrap closes so the self-hosted compiler + `cgen` is the single compiler building those
  routines.
- **[@PLN242](242-compiler-libraries.md) (Compiler and runtime layers as Loft libraries):** provides
  the library packaging and per-library caching used by the Wave 1–4 runtime modules, `lib/bits`,
  `lib/simd`, and `lib/sys`.
- **[@PLN216](https://github.com/loft-lang/plans/issues/216) (Libraries' shared C rewritten in
  Loft):** sibling plan applying the identical "only hardware/OS stays C; algorithms move to Loft
  once `cgen` matches C speed" rule across `loft-libs-*`, and a direct consumer of `lib/bits`,
  `lib/simd`, and `lib/sys` (`C5`).
- **[@PLN217](217-one-source-two-widths.md) (One source, two widths):** supplies the native-width
  and wrapping fixed-width integer lowering Wave 1–4 bit/hash/codec/allocator loops rely on.

## Documentation

- `doc/claude/C_BACKEND.md` — update runtime header map, `#floor(1)` and `#no_store` stratification
  rules, and any `@C169` revision as Waves 1–4 retire `loft_*.h` headers.
- `doc/claude/PACKAGES_C_BINDING.md`, `doc/claude/SANDBOX.md`, and `doc/claude/PLACEMENT.md` —
  document `[c] inline_header` for `#c_twin`, the trust split between safe `lib/bits` + `lib/simd`
  (sandbox/browser-safe), `env#read` host convention queries, and `native_ffi`-gated `lib/sys`
  (`@C135`).
- `doc/claude/LIBRARIES.md` (`make libcatalogue`), `doc/claude/STDLIB.md`, and
  `doc/claude/HARDWARE_BACKENDS.md` — publish `lib/bits`, `lib/simd`, and `lib/sys` API references
  and the three-layer diversification rule (fast instructions via `bits`/`simd`, resource scaling
  via typed capability queries, OS/SDK APIs strictly in `[c] shim`; backend checks forbidden).
- `doc/claude/STORE_MODEL.md` — point allocator, collection, persistence, and upgrade rules to their
  single Loft runtime homes once C1, C4, and C6 land.
- `doc/claude/PERFORMANCE.md` and `doc/claude/KERNELS.md` — record the C-runtime-to-Loft parity bar
  and retired C kernels.
- `doc/claude/DESIGN_DECISIONS.md` — update or supersede `@C169` if Waves 3–4 link precompiled
  runtime units or prune runtime routines by reachability.
- `CHANGELOG.md` and `doc/claude/CHANGELOG_TECHNICAL.md` — record each wave's retired C headers,
  `lib/bits` / `lib/simd` / `lib/sys` releases, and unit-size / compile-time reductions.

## See also

- [loft-lang/plans#243](https://github.com/loft-lang/plans/issues/243) (`@PLN243`)
- [plans/91-self-host/README.md](91-self-host/README.md) — `@PLN91` Strand 9 & Stage 4 bootstrap
- [plans/242-compiler-libraries.md](242-compiler-libraries.md) — `@PLN242` compiler/runtime Loft libraries
- [loft-lang/plans#216](https://github.com/loft-lang/plans/issues/216) — `@PLN216` rewriting `loft-libs-*` shared C in Loft
- [plans/217-one-source-two-widths.md](217-one-source-two-widths.md) — `@PLN217` fixed-width integer lowering
- [PACKAGES_C_BINDING.md](../PACKAGES_C_BINDING.md) — `#c` and `#c_twin` native binding contract
- [HARDWARE_BACKENDS.md](../HARDWARE_BACKENDS.md) — one Loft API, platform `#if` only in C shims
- [C_BACKEND.md](../C_BACKEND.md) — C11 backend and runtime architecture
- [STORE_MODEL.md](../STORE_MODEL.md) — unified store layout across runtimes
- [formal/performance.md](../formal/performance.md) — `(Perf-Cure)` parity rule
