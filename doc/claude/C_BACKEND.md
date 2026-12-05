
// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

# The C backend

`src/c/` writes a loft program as C11 that `cc` builds into a standalone executable.  It is the
one compiled backend beside the interpreter (`@C170`): every compiled target — `--native`,
`--native-wasm`, `--html`, `--native-android` and a library's hosted unit — is built from its C.
It keeps the compiler's lowering backend-neutral (@PLN200 B5): it reads the same IR, the same
analyses (`use_analysis`, `scopes`) and the same store layouts as the bytecode writer, and it
edits none of them.  A program the backend does not carry yet is refused by name; it never
writes C that answers differently from the interpreter.

## Running it

```bash
loft --native-c prog.loft [args]   # emit, build with LOFT_CC / CC / cc, cache the binary in
                                   #   .loft/cache/native-c-<key>, run it (exit 2 on a refusal);
                                   #   --ship is -O3, --native-debug -O0 -g,
                                   #   --native-emit [out.c] writes the C; plain --native means this;
                                   #   LOFT_KEEP_NATIVE_C=1 keeps the .c; one program builds to
                                   #   the same C and executable anywhere: REPRODUCIBLE_OUTPUT.md
loft --native-android app.apk prog.loft  # the C built as an Android app by the NDK's clang
LOFT_C_LINT=1 loft --native-c p.loft  # compile afresh with -Wall -Wextra instead of -w and
                                   #   print the warnings; =strict makes each an error, =all also
                                   #   reports the runtime's helpers a unit does not call (a pragma
                                   #   around the runtime keeps those out otherwise).  Never in a
                                   #   build.  Masses of warnings hide the one that matters, so the
                                   #   count is held at zero: the writer names nothing it does not
                                   #   use (src/c/tidy.rs), `make c-lint-census` compiles the corpus
                                   #   so and exits 1 on any (ARGS="--sample 200"; "--runtime" adds
                                   #   the runtime's dead functions), and tests/c_emit.rs keeps
                                   #   three units that reach the converter, the engine host and
                                   #   `par` at zero (Linux, gcc — each compiler warns its own set)
loft --emit-c out.c prog.loft      # write the C; exit 2 with "does not carry this program
                                   #   yet: <fn>: <why>" for a construct not carried
cc -std=c11 out.c -o prog -lm && ./prog
python3 scripts/c_sweep.py         # every corpus program: C against the interpreter
python3 scripts/c_sweep.py --asan  # the same, built with AddressSanitizer + UBSan
python3 scripts/c_sweep.py --poison  # the store poison modes, against the interpreter's
python3 scripts/c_sweep.py --verbose FILE...   # both outputs of each differing program
python3 scripts/c_sweep.py --mode default      # one macro mode instead of all three
python3 scripts/c_sweep.py --all               # every refusal reason and program, not the top 25
python3 scripts/c_sweep.py --log               # the runtime log compared too: each side writes its
                                               #   own file and the records (timestamps aside)
                                               #   must agree — a recoverable fault's Warn line
                                               #   (`@FR-E-Report`) included
python3 scripts/c_sweep.py --stderr            # stderr compared too (a fault's message, location
                                               #   and chain), the driver's `advice:` notes aside
python3 scripts/c_sweep.py --shard K/N         # every N-th program from K: ci.yml's `c-sweep`
                                               #   runs four shards per PR, miri.yml the
                                               #   --poison and --asan sweeps nightly.  The PR's
                                               #   Test job and its Language suite job compile
                                               #   `--native` through the C (the default, on
                                               #   every leg)
make c-sweep ARGS="…"                          # the release loft built first, then the sweep
python3 scripts/image_probe.py                 # every corpus program: the C written from the
                                               #   program IMAGE (LOFT_EMIT_FROM_IMAGE=1) against
                                               #   the C written from memory, byte for byte (@PLN205)
./scripts/find_problems.sh --subject c         # the C backend's guards (c_emit, c_https) —
                                               #   run it before pushing a writer change as
                                               #   well as the sweep: c_emit COUNTS emitted
                                               #   constructs, and a new holder or twin moves
                                               #   a count while every output still matches
python3 scripts/c_sweep.py --wasm              # the C built for wasm32-wasi, run under wasmtime
python3 scripts/c_sweep.py --android \
  --baseline scripts/c_sweep_android.baseline  # each program as an Android app on the emulator adb
                                               #   reaches; the baseline lists what does not match
                                               #   yet (plans/106-android-build-target/c-backend.md)
python3 scripts/c_sweep.py --no-limit          # no kill at three times the last sweep's time
LOFT_C_WHERE=1 loft --emit-c out.c prog.loft   # a refusal also prints the statement it met
python3 bench/stats.py --lanes rust,c,cship    # every bench program as C, against its Rust twin
```

The C binary reads the run bounds itself: `LOFT_MEMORY_LIMIT` caps the bytes the stores' buffers
hold (`loft_heap_moved`, called before every resize of one; a growth past it stops the run with
101 and the report naming the type and the growth), and `LOFT_TIMEOUT` stops the run with 124
at the deadline (`alarm` under POSIX; without it the driver's own bound ends the program with
itself).

The log calls write what the interpreter's `Logger` writes (`loft_log.h`): the same config
search (`LOFT_LOG_CONF`, `.loft/log.conf`, `log.conf`), records, level overrides, rate limit,
rotation and reload, and `production = true` turns a failed assert or a panic into a logged
record the program continues past, the run then exiting 1.  The log file is opened at the first
record; the interpreter opens it at start, so only a program that never logs differs (no empty
`.loft/log.txt`).

`bench/stats.py`'s `c` lane builds each bench program as C (`-std=c11 -O3`) and requires its
result hash to be the Rust twin's — a disagreement fails the run — and reports its time over the
twin's; `cship` builds it under `LOFT_RELEASE_PASS_PROBE=1`, where the generator writes the
release-pass probe's forms (`loft_wrap_*` in `loft_rt.h`: the processor's arithmetic with every
wrap defined) — the ship tier's ceiling ([bench/README.md](../../bench/README.md) § The C lanes).

`c_sweep.py` reads `target/release/loft` (or `LOFT_BIN`) for every program, so a rebuild while
it runs mixes two compilers into one result: build first, or point `LOFT_BIN` at a copy (the same holds for `bench/stats.py --loft`).  It
builds every carried program in the three macro modes (below) and puts it in one bucket: `match`, `differ`, `cc-error`, `sanitizer` (`--asan`), `slow` or `refused`, and ranks the
refusals by reason, each with the programs it refused (five, or all of them under `--all`; the
full list in `refused.tsv` beside the run's directories) — that ranking is the work list.  Each program gets a directory of its own
(its unit `p.c`, its binary, and a `tmp/` that is its `TMPDIR` in every run) under the sweep's
scratch, `<temp>/loft-c-sweep-<checkout>/<pid>/` (`scripts/run_scratch.py`): a program that
matched or was refused loses it at once, every other keeps it and the report prints its path
under the verdict, to read the C of a slow or differing program; the next sweep removes it
first.  Every run's time is filed per mode
set (`bench/portal/local/c_sweep/<modes>.tsv`, uncommitted); the next sweep of the same modes
gives each run three times its last time (never less than ten seconds over it) and kills it
past that as `slow` — a hang shows in seconds rather than at the 300 s bound, and its time is
not filed, so the limit holds until it is fixed (`--no-limit` runs to the bound).  Beside the
verdict it lists the runs three times slower than the last sweep and the compiled runs three
times slower than the interpreter — a report, never a verdict.  `--wasm` builds each unit with clang for
`wasm32-wasi` instead and runs it under wasmtime: setjmp through the exception-handling proposal
in its standard encoding (`-mllvm -wasm-enable-sjlj -mllvm -wasm-use-legacy-eh=false`, wasi-libc's
`-lsetjmp`, wasmtime's `-W exceptions=y`), `clock` and `signal` from WASI's emulation
libraries, an 8 MiB stack (wasm-ld's default is 64 KiB), the program's directory and the
temporary directory mapped under their own resolved paths, and the host's environment.  WASI
counts as POSIX in `loft_cc.h` for files, directories and the monotonic clock; what it lacks —
sockets, `mmap`, `realpath` — stands under `LOFT_POSIX_HOST`, so a mapped file is read and a
network fetch answers that the build has no transport.  It
needs clang, lld, wasi-libc and the wasm32 compiler-rt (Ubuntu: `clang lld wasi-libc
libclang-rt-dev-wasm32`); a program linking a `[c] shim` archive is refused, the archive being
built for the host.

**The browser page** (`--native-c --html`, @PLN203 C6).  The C writes the module and the one
`--html` page builder hosts it: fonts, `[[embed]]` files, library
`host_js`, the import stubs, `wasm-opt --asyncify`.  Three things make the module fit that page.
A library native the page supplies is a `loft_gl` import under its symbol, with the signature
`src/host_imports.rs` declares — one contract
(`c::browser_import_native`); one with no import, a text or heap answer, is refused at build.  The program starts from the exported `loft_start`
(`c::emit_browser_program`), which runs the libc's constructors once and flushes what it
printed, since a page never calls WASI's `_start`; beside it the unit reserves its own asyncify
save region and exports where it is (`loft_asyncify_data` / `_size` / `_ok`) — the page's
controller never picks an address.  And a unit that binds no lazy collection is
built without setjmp (`LOFT_NO_JUMPS`, `LOFT_JMP_BUF`/`LOFT_LONGJMP` in `loft_rt.h`), so without
wasm's exception handling, which asyncify cannot carry.  The page answers the WASI libc with
`doc/loft-wasi.js` — output into the page, clocks, randomness, and files over the page
filesystem preopened as `/` — which `tools/wasm_repro.mjs` loads too.  Guards:
`html_wasm::the_c_page_answers_what_the_rust_page_answers`,
`html_gl_imports::the_c_page_imports_the_vector_argument_host_import`,
`c_emit::native_c_html_page_runs_its_program`, and Brick Buster's C page under the browser
render gate (`html_render::brick_buster_c_page_renders_without_console_errors`, nightly in the
`gallery` job after `make game` draws the pack).  CI installs clang, lld, wasi-libc and the
wasm32 compiler-rt for these; without them each skips.
`differ`, `cc-error`, `sanitizer` and `slow` are defects of the backend and must stay at 0; a change
that grows `match` is measured by the sweep, by `--asan` and by `--poison` before it is
committed.  A sanitizer cannot see inside a store — a store is one allocation — so a read of a
freed store, of a record a growth moved, or of a claim nothing wrote is valid memory to it; the
poison modes are the store's own falsifiers, ported from `src/store.rs`: `-DLOFT_POISON` (a
freed store reads `0xDEADBEEF`, a growth moves the buffer and scribbles the one it leaves) and
`-DLOFT_POISON_CLAIM` (a claim and a grown tail read `0xDEADBEEF`, and `loft_claim` stops
zeroing), each against the interpreter under `LOFT_POISON=1` / `LOFT_POISON_CLAIM=1`.  A program
without `main` is its tests: the C runs every test the way `loft --tests` picks them, and the
two exit statuses are compared.  A printed `store_memory()` report is compared without its
lines, which name the interpreter's own stores (its value stack, its constants) and bytecode
positions; the programs that READ the report's counts — a store census before and after a
thousand rounds — are the sweep's leak check, since a release the C skips leaves a record
behind and nothing else fails.  `tests/c_emit.rs` is the cargo guard: a scalar program checked
against hand-computed values on both the interpreter and the C, a keyed program (hash, sorted,
index, a linked group) checked the same way, a refusal naming its construct, and the overflow
macros against Rust's checked arithmetic in every mode — and the memory model's replays: the
allocator, the hash, the index and the trees each run one seeded sequence through the Rust
module and the C header and compare every answer and every byte of the store.

## The parts

| file | holds |
|---|---|
| `mod.rs` | `Cx` (one per unit): the C shape of each loft type, the tuple structs, the copy table, the enum name tables, the record default images, the render functions; `emit_unit`, `emit_program`, the test `main` |
| `body.rs` | `FnWriter`: one function's body — statements, expressions, the copy rules, the operators |
| `show.rs` | the `{v}` rendering of a record or vector: one `loft_show{tp}` per type |
| `fnval.rs` | function values: the dispatcher of each signature, one arm per function used as a value |
| `body/keyed.rs` | the keyed collections: filing a record, a lookup by key, a walk over a key range, a removal, a whole-collection write |
| `body/generator.rs` | generators: the frame, the creator, the resume and the release of a function returning `iterator<T>` |
| `body/par.rs` | `par`: the worker over the rows of a `for … par(…)` loop, its results in a buffer the loop reads |
| `body/misc.rs` | the operators no family claims: `abs`, `**`, vector reverse and sort, a text's bytes |
| `body/files.rs` | files: a `File`'s description and text, a value written or read in its binary form, the filesystem operations |
| `files.rs` | the binary form of each record and vector type a program writes or reads: one `loft_ser{tp}` / `loft_de{tp}` pair; a vector whose element's written bytes are its stored bytes (`raw_width`: the builtin numbers and booleans, the 4-byte integers, plain bytes and enums) is written as one block where the order is the host's |
| `loft_cc.h` | the macro layer — the ONLY place the C names a compiler — pasted first into every unit |
| `loft_store.h` | `src/store.rs`' allocator, ported: the free tree, parked lists, lazy frees, tombstones |
| `loft_rt.h` | the C runtime, pasted after it |
| `loft_keys.h` | key parts, their compare, and the per-table SipHash-1-3 digest of `src/siphash.rs` |
| `loft_hash.h` | `src/hash.rs` and `src/arena.rs`, ported, and the `Stores` routines over a hash |
| `loft_btree.h` | `src/btree.rs`, ported: the index, and the `Stores` routines over it |
| `loft_radix.h` | `src/radix_tree.rs`'s layout and key bits: the constants, a key's composed bits, the Morton helpers |
| `loft_radix_walk.h` | the tree's walks (descend, seek, step, the box and prefix walks), pasted twice: over a store (`loft_rx_*`) and over a paged image (`loft_prx_*`), as the Rust walks are generic over `TreeNodes` |
| `loft_radix_db.h` | `radix_db.rs` and `trie_db.rs`, ported: the spatial and trie collections over a store |
| `loft_image.h` | store images: `store_persist_copy` and `store_load` (`Stores::persist_copy`, `load_path`) |
| `loft_paged.h` | `src/paged_reader.rs`, ported: an image read a page at a time, every read past its end 0 |
| `loft_paged_load.h` | the working-set loaders (`store_load_key`, `_keys`, `_key_text`, `_keys_text`, `_prefix`, `_box`, `_range`) and their relocating copy |
| `loft_keyed.h` | sorted and ordered (`src/vector.rs`), the walks, renders and keyed writes |
| `loft_json.h` | `src/json.rs`' `JParser` and the lexer's JSON mode, ported; the JsonValue tree in a store and its natives (`LOFT_JSON`, `LOFT_JV_*`) |
| `loft_parse.h` | `T.parse(text)` and `T.parse(JsonValue)`: the walks into a type, read from the `loft_ptypes` table `parse.rs` writes, and the per-store `#errors` (`LOFT_PARSE`) |
| `loft_upgrade.h` | the store upgrade (`src/database/upgrade_map.rs`, `upgrade.rs`, `layout_parse.rs`): a sidecar's dump read back, the upgrade map, the converter and the owed fills its drain takes (`LOFT_UPGRADE`) |
| `loft_io.h` | files and the filesystem |
| `loft_lazy.h` | lazy stores: the bindings, their pins, the fault channel, the miss path (`LOFT_LAZY`) |
| `loft_https.h` | the client connection (a socket, TLS over it), the one HTTP/1.1 client, the WebSocket handshake's SHA-1 and accept key |
| `loft_net.h` | loads over a URL: `file://`, an HTTP GET, a page by `Range`, SHA-256 (`LOFT_NET`) |
| `loft_web.h` | the web library's natives: HTTP, a WebSocket client, the pack builder (`LOFT_WEB`) |
| `deliver.rs` | `deliver(tag, value)`'s byte form: one walker per type the value reaches |

## The macro modes

`loft_cc.h` gives the emitted C three compile-time modes, and a mode changes speed, never a
value: `-DLOFT_STRICT` is pure ISO C11 (clean under `-std=c11 -pedantic -Werror`, every macro
its standard fallback); the default uses gcc / clang / MSVC extensions where it detects them;
`-DLOFT_VERIFY` checks every proof the generator relied on again and aborts naming the site.
Its sites are of three kinds: SAFE HINTS (`LOFT_HOT_INLINE`, `LOFT_LIKELY`, the overflow tests
`LOFT_ADD_OVF` / `LOFT_SUB_OVF` / `LOFT_MUL_OVF`), PROOF SITES (`LOFT_PROVED`, the
`LOFT_PLAIN_*` operators, emitted only where a rewrite proved the fact) and SHIP SITES
(`LOFT_SHIP_*`, @PLN201's dropped checks, wrapping through `uint64_t` because a C signed
overflow is undefined).  The runtime and the generator write these macros and never a raw
builtin or attribute.

No state is a thread-local (@PLN226).  What a thread of the program keeps of its own — its
store table, frames, fault and test jumps, held texts, text pool and scratch — is its **store
context**, `struct loft_cx` (`loft_cx.h`), which every runtime function and every emitted
function takes first as `cx`.  The main thread's is
`loft_main_cx`; a `par` worker's or `parallel` arm's is made by the thread that starts it
(`loft_par_job_init`: its table a copy of the caller's, the caller's stores read-only in it),
and `loft_cx_end` releases what it holds when the worker ends.  A hosted unit keeps one per
interpreter `Stores` that calls it (`HostedTable::cx_of`), a component (`libloft_net`) one of its
own per caller context (`loft_cx_make_v1`, handed to each symbol first).  The threads are the
host's — POSIX threads, the Windows CRT's — never C11's optional `<threads.h>`, and the runtime
uses no `<stdatomic.h>`: what threads share, they only read.  A strict unit builds as C99 too
and runs `par` on threads.

The OS beyond ISO C — a monotonic clock, a path's kind and size, directories, truncate, fsync — is
POSIX where `loft_cc.h` finds the platform to be one (`LOFT_POSIX`).  `-DLOFT_NO_POSIX` builds
against ISO C alone: the clock is `clock()`, a file is what `fopen` opens, a directory is
never seen, a listing is empty and the directory operations answer `Other`.

One safe hint carries a choice: a not-null test's else — a discharge's null path — opens with
`LOFT_COLD_PATH()` (an empty `asm volatile`), which keeps the branch a predicted jump rather than
a select in the dependency chain around it.  A float's discharge keeps it (without it bench 11
`par` ran 23–49 % slower); an integer falling back to a literal (`v[i] ?? 0`) goes unmarked, and
the compiler makes it a select (hex_form `boundary_loops` −36 % on clang, −9 % on gcc).
`LOFT_COLD_INT_LITERAL=1` marks those too (`FnWriter::int_literal_fallback_value`).

## Large functions are split into parts (`(R-CSplit)`)

A semantics build never hands the C compiler one huge function.  MSVC's `cl /O1` takes about
quadratic time above 400 runtime-call sites in one function, where gcc stays linear, so one
long test `main` can cost minutes.  `src/c/split.rs` therefore writes a function body over
300 runtime-call sites as a chain of `LOFT_NOINLINE` parts, `<fn>__part<k>`.  Each part holds
consecutive top-level statements, and the locals that live across parts share one frame
struct.  No part boundary falls inside a preprocessor conditional: one inside a statement
moves with that statement, a top-level `#if … #endif` region that only acts moves as one unit,
and a region that only declares makes its locals members declared under the same condition,
wherever they are written.  A body the pass cannot read for certain stays whole, and
`LOFT_TRACE_C_SPLIT=1` says why: a `setjmp`, a directive other than a conditional or `#line`,
a region with an `#else` or one that both declares and acts, a block comment over lines, or a
label it cannot place.  A split changes no answer.  The function is written both ways, the parts under `#if LOFT_C_SPLIT_ABOVE > 0 &&
<its sites> > LOFT_C_SPLIT_ABOVE` and the whole body under `#else`, so each C compiler takes
the parts above its own size (`loft_cc.h`):
- **MSVC: 300**, for `cl`'s optimiser time.
- **gcc and clang (clang-cl too): 2000**, for their memory: they stay linear in time, but the
  self-hosted elaborator's 165 000-site `assignment_inner` took `cc1 -O2` past 8.8 GB.  Below
  that size a split only costs a hot function its registers — every call builds the frame
  struct and makes two indirect calls (a recursive decoder ran 12× its Rust twin split and 2×
  whole).

- **Where it runs:** every semantics build — `--native-c`, `--native-debug`, `loft test`,
  `--emit-c`, the C sweep (`scripts/c_sweep.py`), and the non-`--ship` wasm and page builds.
- **Where it does not run by default:** a shipped artefact keeps every function whole, so its
  C is exactly what it would be without the pass (NATIVE.md § Optimisation tiers).  That
  covers a `--ship` run (`loft::c::ship_units`) and an ESP app (`emit_esp_program`), even under
  `LOFT_C_SPLIT`.  `LOFT_C_SPLIT_SHIP=1` writes a shipped unit's parts too, under the same
  per-compiler size: for a build that must fit a machine's memory, such as the gate's tools on
  a GitHub runner.
- **Switches:** `LOFT_C_SPLIT_ABOVE=<n>` sets the unit's size for every C compiler (`0` keeps
  every function whole there); `-DLOFT_C_SPLIT_ABOVE=<n>` does the same when compiling an
  `--emit-c` unit by hand.  `LOFT_C_SPLIT=<n>` sets the budget and writes the parts alone, for
  every compiler and size (`1` keeps the default; `0` turns the pass off), `LOFT_NO_C_SPLIT=1` turns it off over any setting (the bisect step), and
  `LOFT_TRACE_C_SPLIT=1` names each over-budget function, its parts and its frame size, or
  why it stayed whole.
- **Guards:** `tests/c_split.rs` runs the split cells on both backends at budget 4, and
  asserts that the default build splits under the per-compiler size and that a `--ship` unit
  holds a part only under `LOFT_C_SPLIT_SHIP=1`.  The rule is
  `(R-CSplit)` in [formal/rewrites.md](formal/rewrites.md); the plan and its measurements are
  [@PLN212](https://github.com/loft-lang/plans/issues/212).
- **The runtime stays in the unit:** every unit carries the whole C runtime and compiles
  alone, on every tier; no build compiles the runtime once and links it (`@C169`).  The
  function cap is what bounds a compile, not a smaller unit.

## An exit's releases are written once (`(R-CTail)`)

Every `return` of a function releases what the function still owns, so written at each exit
a body grows as exits × owned locals instead of with its source.  `src/c/tail.rs` reads the
finished body and keeps one copy of each release tail two exits share: an exit whose last
eight or more release statements are, text for text, the end of a tail already written keeps
its own statements that differ and jumps into the written one (`goto loft_rt<n>`), its
result in the function's one slot `loft_rv`.  Each exit runs the statements it ran before, in
the same order, so no answer, free or leak changes; the rule and its premises are
`(R-CTail)` in [formal/rewrites.md](formal/rewrites.md).

- **Where it runs:** every tier and every C compiler; the parts of `(R-CSplit)` keep each
  exit as written.
- **What it does not share:** tails that differ in the middle (one exit frees a local another
  does not own yet) share only the end after the difference.
- **Switches:** `LOFT_NO_C_TAIL=1` turns it off (the bisect step); `LOFT_TRACE_C_TAIL=1`
  names each function it shortened.
- **Guard:** `tests/c_tail.rs`.

The parts of `(R-CSplit)` cannot share tails, so `src/c/reltable.rs` writes their release runs
of eight or more as data (`(R-CTable)`): one `loft_release_run` call over a table of the
function's distinct releases, the same releases in the same order.  `LOFT_NO_C_RELTABLE=1`
turns it off; guard `a_parted_function_releases_through_its_table` in `tests/c_emit.rs`.

## The split build: one unit per source file (opt-in)

A big program's edit–build–test loop spends most of its gcc time recompiling C that did not
change.  `LOFT_C_UNITS=1` writes one C unit per `.loft` file, plus a shared unit and a unit for
the cold runtime.  The C driver compiles each unit to an object and links the objects
(`src/c/units.rs`, `c_driver::split_build`).  It is for DEVELOPMENT passes.  It gives up
inlining between files and whole-program optimisation (`-flto`), so a program built this way
can run somewhat slower.  `--ship`, a hosted unit, a page and a wasm module always build one
unit, whatever the switch says.

- **What a unit holds:** its file's functions, and only the head items it names: types,
  tables, constants and prototypes, and what those name in turn.  Every unit carries the hot
  runtime (its types, macros and inline-hinted helpers).  The cold runtime, the plain `static`
  functions, is one unit of its own: the exception to @C169.  An item the cut misses is a
  compile error in that unit, never a different program.
- **The runtime's state is one:** a file-scope variable is declared through `LOFT_STATE`. It is
  defined in the shared unit (`-DLOFT_SPLIT_OWN`) and `extern` in every other unit
  (`-DLOFT_SPLIT_USE`).  A pointer to constant data (`static const T *p`) is state too.  A
  mutable `static` left outside `LOFT_STATE` stops the build with an `#error` that names it.
- **The object cache:** each object is kept in `.loft/cache/units/` beside the program.  It is
  keyed by the unit's C text, the compiler and its identity, every flag and the unit's role.
  Only a unit whose C changed is compiled.  The key is the C, never the sources it came from: a
  unit carries other files' types and prototypes, so an edit to one file changes the C of every
  unit that names what it changed.  A unit's source is written as `u-<key>.c`, so the same
  program links the same bytes whatever the cache held.  The directory keeps the 4096 most
  recently used objects.  `LOFT_NO_CACHE` and a lint (`LOFT_C_LINT`) compile every unit.
- **Switches:** `LOFT_C_UNITS=1` turns it on.  `LOFT_C_UNITS_JOBS=<n>` sets how many units
  compile at once (default 4, largest first); a single large build sets it to its cores.
- **Guards:** `units::tests` (the cut, the linkage, the state check),
  `a_split_build_compiles_only_the_units_a_change_reaches` in `tests/c_emit.rs`, and the
  language suite run with `LOFT_C_UNITS=1`.

## The model

The C runtime's stores are the standard of [STORE_MODEL.md](STORE_MODEL.md) (@PLN206): one
model for both runtimes, its open divergences numbered there.

**Shapes.**  Every loft value has one C shape (`CType`): `int32_t` for a local whose type
fits 32 bits in a body written under the 32-bit regime (null `LOFT_NULL32`; widened where the
runtime takes `int64_t`, and computed in 32 bits where both operands are —
[WIDTH32.md § The C backend](WIDTH32.md#the-c-backend), `LOFT_NO_C_INT32=1` turns it off),
`int64_t` for every other integer
(null `LOFT_NULL`, a narrow range is enforced by `OpRangeDefault` and by the field setters),
`uint8_t` for a boolean (255 null) and a plain enum (255 null), `double` / `float` (NaN null),
`uint32_t` for a character (0 null), `loft_text` for an owned text and `loft_str` for a view,
`loft_ref` for a reference into a store, and a numbered tuple struct.  Every local and every
temporary is declared at the top of its function.

**Texts.**  A text local is an owned `loft_text`; a text parameter is a borrowed `loft_str`.
An owned temporary an expression makes is freed when its statement ends — and statements
written inside an expression (a compound, a result buffer) free only their own temporaries,
because the enclosing expression's are still to be read.  The epilogue frees every text the
function holds.  The null text is an identity, never a content (`@FR-L-Null-Text`): a view
with no pointer, an owned text with a pointer and neither length nor room — `loft_text.h`
holds the tests, as `text_null` does in the interpreter.

**Stores.**  `loft_rt.h` ports the store model the IR addresses: a store is an array of 8-byte
words, a record a run of words whose first word is its claimed size, a reference names a store,
a record and a byte position, and `rec == 0` is null.  Vectors keep their claim at byte 0, their
length at byte 4 and their elements from byte 8, with the interpreter's growth rule.  The memory
model is loft's ([@PLN200 B5](plans/200-backend-structure.md), owner): the allocator is
`src/store.rs`' (`loft_store.h`), and the routines above it that decide what is claimed and
deleted — `vector_add`, `clear_vector_release`, `remove_claims`, `Stores::clear` — are ported
with it.  The default bytes of a new record are captured by
running `Stores::set_default_value` on a scratch copy of the stores.

**Copies.**  Where the bytecode writer copies a record, the C copies it, decided by the same
questions: a whole-value bind (`record_copy_source`), a call result that is not fresh
(`call_copy`, with the argument stores protected as `protectable_ref_args` protects them), an
element bind.  A deep copy walks a table of the program's types (`loft_types`).

**`&` parameters and locals.**  A link is a pointer to the variable it names — the caller's, for
a parameter; the one `b = &a` names (`OpCreateStack(a)`), for a local — and every read and write
of it goes through the pointer; a re-point (`@FR-B-Ref-Repoint`) points it at another variable,
a tuple member, or what another link names.  A link into a STORE place (a field, a vector
element) is a store link: a `loft_ref` to the place, read and written through the place's own
get and set — a local bound only to places is one, and a call that hands a place to a `&`
parameter calls the callee's PLACE TWIN (`<name>_pl<mask>`, `--native`'s `_st` twins), the
function written again with that parameter a store link; the IR's own text instances
(`n_app@st1`, `parser/store_text.rs`) take their place the same way, and a function value's
dispatcher has a place variant per signature.  A link that moves between a variable and a
store place whose bytes ARE the C value (an 8-byte integer, a float, a character, a boolean, a
plain enum) holds the place's address, as `--native` does; a narrow or a text place reached
that way is refused.  A text result's hidden buffer is a link the caller makes for the call.  A
rebind of a `&` record releases the record it displaces.

**Held vectors.**  Before a loop the C asks native's loop verdict, `generation::hoist::hoistable`,
with native's tier switches (`lower::switches`), and holds each vector it names in a `loft_vh`
(store, record, length, element base); the loop's element reads, in-place writes and `len` go
through it.  The verdict names the vectors the body indexes and the ones an admitted callee —
store-free or writing only in place — indexes (`@FR-R-Inputs`): such a call goes to the callee's
`__inv` twin (`INV_BIT` in the twin mask), which takes the caller's headers as parameters and
serves its own accesses from them.  A loop that grows a store (a push, a mint, a text set) keeps
the record and the length, which no growth moves; it keeps the base only of a vector whose store
`StoreFacts` proves apart from every store it grows (`@FR-R-Base`), and derives every other
base again at each access (`loft_vh_fresh`, one load).  A loop that grows the return buffer and
would hold a parameter's vectors if their stores were apart is written twice (`@FR-R-Alias`'s
versioned clause, native's `distinct_version`): the copy assuming them apart runs when a test
of the store numbers says so at its entry, the plain one otherwise.  A path the verdict mints
records into (`mint_pushes`, `@FR-R-PushRec`) and no window serves takes a record push header,
`loft_ph` — record, length and room, no pointer, so two vectors of one store each keep theirs
while the other grows: a mint takes the slot past the length, one that does not fit grows the
record the runtime's way, and the finish writes the length back, so the store answers every
other read and no exit syncs anything; the group's reservation is then nothing.  A record
scalar the verdict proves no statement of the loop writes (`@FR-R-Scalar`) is read once into a
local before it.  Each held access carries
`LOFT_PROVED(loft_vh_same(…))`, so `LOFT_VERIFY` catches a held vector that changed.
`LOFT_NO_VECTOR_HOIST=1` holds none, `LOFT_NO_CALLEE_INPUTS=1` writes no twin,
`LOFT_NO_DISTINCT_VERSION=1` no second copy, `LOFT_NO_DISTINCT_GROWTH=1` keeps no base under
growth, `LOFT_NO_RECORD_PUSH=1` binds no push header and `LOFT_NO_SCALAR_HOIST=1` holds no
scalar; `tests/c_emit.rs`
(`a_loop_holds_its_callees_headers_and_rederives_a_base_under_growth`) counts each form against
hand-computed values under `LOFT_VERIFY` and AddressSanitizer.

**Adopted return buffers.**  A vector-returning function whose result local is delivered
through the hidden return buffer builds in that buffer (`@FR-R-RetAdopt`): the C reads the analysis
`opt::ret_adopt::ret_adopt`.  The local's bind is the buffer — minted
as its witness would have been when the caller offered none, emptied when it did — the witness
store is never minted, and the exit's clear-and-append copy emits nothing.  The held vectors
above stay sound beside it: the verdict knows the adopted local as the buffer (`StoreFacts`'
`adopted`), and a parameter's vector is held across the buffer's growth only in the versioned
copy, whose entry tested the stores apart.  `LOFT_NO_RETBUF_ADOPT=1` keeps the copies;
`tests/c_emit.rs` counts the adopted binds both ways against hand-computed values.

**A clear before a mint.**  A vector buffer cleared (`OpClearVector(x)`) directly before it is
minted again as a vector wrapper is not cleared: the mint empties the vector and releases what
its elements owned (`@FR-H-KeepRoom`'s prologue clause, `FnWriter::clear_before_mint`), and a
buffer a live generator frame names keeps its clear.  `LOFT_NO_PROLOGUE_CLEAR_DROP=1` writes
every clear.

**Push windows.**  A counted push loop the admission passes
(`opt::push_window::push_loop` + `push_window_ok`, or `mint_loop` + `mint_window_ok` for record mint groups)
reserves its pushes once and opens a `loft_win` on the vector — element 0's address, the length
reached, the room — and every push of that path is a compare, a store and a bump; a record mint
takes the window's next slot.  The record's length is written back at the loop's exit, and the
cold growth arm (a locked store, an absent vector) is the ordinary append.  `LOFT_VERIFY` checks
each push against a fresh derivation.  A mint of a type the IR proves every
literal writes completely copies no default image (`@FR-R-CompleteWrite`, `Definition::no_prefill`);
a record copy into such an element's field is flagged fresh there, and its null arm writes the
field's default image.  `LOFT_NO_PUSH_FILL=1`,
`LOFT_NO_PUSH_WINDOW=1`, `LOFT_NO_RECORD_PUSH=1` and `LOFT_NO_COMPLETE_WRITE=1` turn the pieces
off, as on native.  A loop the counted rule declines whose scalar pushes, at any depth, reach
ONE path takes a DEEP window where `hoist::deep_window_ok` admits it — the root exclusive,
nothing else in the body naming it or writing a store, no exit but the loop's own end — with no
reservation: a push that does not fit takes the growth arm.  Native builds its deep window on
a held push header, so it opens fewer; the soundness question is the analysis's, and the C
answers it the same.  `LOFT_NO_DEEP_WINDOW=1` keeps the counted windows only.  `[x; n]` fills
as the Rust runtime does: one exact resize, the template copied in doubling blocks — except a
scalar template of width 1, 2, 4 or 8, which is stored into every slot, so each is written
once and nothing is read back.  A counted
loop that is ONE fill over a held vector (`hoist::fill_loop`, `@FR-R-Fill`, its guarded clause
included) is one range test and one store run through the header (`loft_vh_fill_*`), the loop
its fallback and the counters left as the loop leaves them; `LOFT_NO_FILL_HOIST=1` and
`LOFT_NO_GUARDED_FILL=1` turn it off, as on native.  A `u32` element run fills here
(`loft_vh_fill_u32`) and stays the loop on native, which has no 4-byte unsigned fill; a single
`u32` element write through a held header is one 4-byte store (`loft_vh_set_u32*`), as an
8-byte one is.  A record copy of a type that owns no heap,
its source kept (`hoist::flat_copy`, `@FR-R-FlatCopy`), is `loft_copy_flat`: its bytes, a null
end and a parse result's root taking the general copy.  A function of one integer the compiler
can evaluate for every byte (`opt::tabulate`, `@FR-R-Tabulate`) answers a byte argument from a
function-local table of those evaluations; `LOFT_NO_TABULATE=1` keeps the body.  A local vector
consumed once as a field of an appended record literal is built inside the element
(`@FR-R-ElemFirst`, decided and applied in the IR by `opt::elem_first`; the C writes what it
receives): the element minted and its vector fields zeroed at the temp's declaration, the temp
bound to its field slot, the append keeping only its scalar sets and finish;
`LOFT_NO_ELEMENT_FIRST=1` turns it off.  An
innermost counted loop that calls a leaf's held-inputs twin — an accessor whose bounds tests
are linear in its arguments (`opt::version::leaf`, `@FR-R-Version`, `c::body::version`) —
decides at its prelude whether the leaf's precondition (`f__vp`) holds at the counter's first
and last values; the call is then `vg ? f__inv__vf(…) : f__inv(…)`, the `__vf` twin
([`VF_BIT`]) taking its decided tests, reading its elements at the proven index and doing the
tested arithmetic plain.  Fewer than eight counter values left: not versioned.
`LOFT_NO_VERSION=1` turns it off, `LOFT_TRACE_VERSION=1` names each leaf and call.  A counted
loop of at most eight trips with constant bounds is written once per trip, its counters set to
the trip's constant (`c::body::peel`, `@FR-R-Peel`), each copy its own label for a `break` or
`continue` in the body; `LOFT_NO_PEEL=1` writes every loop.  A record
value built by a producer, read and dropped (`c::body::transient`, `@FR-R-Transient`) is built in
a per-thread arena instead of a store: the producer's twin `f__tr…` holds its records as
`lt_<group>` structs, the site takes an arena mark where it binds the value and gives it back
where it frees it.  A twin writes only records it built, a copy seals its vectors, and an
operation the writer has no transient arm for declines the twin (the store form stays).
`LOFT_NO_TRANSIENT=1` turns it off, `LOFT_TRACE_TRANSIENT=1` names each twin and site.

**Held file cursors.**  A loop that reads one `File` through fixed-width integer reads, where
nothing else in it can see the record (`lower::file_hold::held_file`, `@FR-R-FileHold`), keeps
the record's cursor in a `loft_fcur`: the format, the handle and the position read once, the
bytes served from a 4 KB buffer that a miss refills with one `fread`, and the position given
back on every exit — the loop's end, a `break` or `continue` past it, a `return` (loft has no
exception, so these are all of them; Rust's guard does the same by its drop).  The stream's
own position is recorded as it stands, so a read through the record afterwards seeks to its
`#next`.  An unheld read of up to 15 bytes lands in a stack buffer.  `LOFT_NO_FILE_HOLD=1`
reads every value through the record, as on native.

**Text walks.**  Four native rewrites, each read from the analysis native uses.  A
`for p in t.split(c)` loop takes its pieces from the text through a `loft_ls`, with no vector
built (`@FR-R-LazySplit`, `hoist::lazy_splits`); a source the function writes is walked as a
copy.  A `parts = t.split(c)` read only by its length, its element reads and a walk keeps
the same pieces as slices of a copy of the text in a `loft_stab` (`@FR-R-SplitTable`,
`hoist::split_tables`): the vector is never built and its buffer never minted.  A walked
element, a `?` discharge of a table's element (`hoist::borrowed_discharge_temps`), or a text local every bind of which is a view shape (another
borrowed text or a text parameter, a literal, a field read, a block ending in one), is held as
a `loft_str` view instead of an owned copy (`@FR-R-TextBorrow`,
`opt::text_borrow::borrowed_text_walks` and the plain clause of `hoist::borrowed_store_texts`);
a bind that would view a temporary is refused by name, never left dangling.  A text FIELD that
is an operand of a comparison, an append, a format or a print, or the argument of a callee that
writes no store (`Cx::call_keeps_stores`), is read where the store holds it when no
later operand may write (`FnWriter::text_reads`, R-TextBorrow's operand clause); every other
field read copies (`LOFT_NO_FIELD_VIEW=1` copies them all).  A choice
between such views or literals, as a discharge writes it, is the view it picks, and a
formatted value is appended from its work buffer, as native borrows it.  A `for c in t`
walk takes an ASCII byte without decoding it and asks its null test once
(`@FR-R-CharWalk`, `opt::char_walk::char_walks`).  `LOFT_NO_LAZY_SPLIT=1`,
`LOFT_NO_SPLIT_TABLE=1`, `LOFT_NO_TEXT_BORROW=1` and `LOFT_NO_CHAR_WALK=1` turn them off,
as on native.

**Float text.**  `(F-Float-Text)` (@C156): a value of at most 15 significant digits (6 for a
single) between 1e-6 and 1e15 is the integer nearest |v|·10^k for the least k whose correctly
rounded quotient reads back — no `printf` (`loft_push_shortest_fast`); otherwise the shortest
form takes `printf`'s nearest p-digit candidate from 15 digits up (6 for a single; from one digit for a subnormal), else its
neighbour on the value's other side at the same length; `.P` up to 9 decimals is exact integer
arithmetic; a parse takes Clinger's fast path where the significand fits 2^53 and the power of
ten 10^22, and an integer in JSON is read in place.  Decimal integers are written digit by digit.
Where none applies, `printf` / `strtod` answer, so the C library must round
correctly — glibc and wasi-libc do (both sweeps).

**Keyed collections.**  A persisted image carries a collection's layout, so the layouts are
loft's.  A hash is `src/hash.rs` ported (`loft_hash.h`): the seeded table, inline and arena
entries, a linked type's borrowed records, and its `Stores` routines — the one-probe insert and
replace, `remove_owned`, `reserve_hash`, the copy and the release.  A function that makes two or more
keyed operations on one hash place of linked elements, or one in a loop, holds a table handle (`@FR-R-TableHandle`,
`loft_hh`): the decoded table, checked at every use against the place, the store's table
generation and the claim, and resolved again when stale; `LOFT_NO_TABLE_HANDLE=1` emits the
plain calls.  An index is `src/btree.rs`
ported (`loft_btree.h`): the node arena, the key parts and text prefixes, the walk's
record cursors.  A sorted is a vector kept in key order (`sorted_new`, `sorted_finish`), and an
`ordered` and an `array` a vector of record numbers (`ordered_finish`), each with the release
`remove_owned` and `remove_vector_at` give it.  A `spatial` and a `trie` are
`src/radix_tree.rs` ported (`loft_radix.h`) under `radix_db.rs`' Morton oracle and
`trie_db.rs`' text oracle, with their walks — the outward walk from a point, the box walk by
BIGMIN, the prefix walk — snapshotted as `build_rec_scratch` lays them out.  A hash with ONE
8-byte integer key looked up by that integer takes `loft_h_find_i64` (`@FR-R-TypedKeyed`): the
same digest, home bucket and walk as `loft_h_find`, the key compared in place; the digest of one
integer key, in every path that hashes one, is SipHash's two words and finish unrolled
(`loft_digest_i64`), which `the_c_hash_table_files_every_entry_where_hash_does` pins to
`hash.rs`'s placement.  `c[k…] = T{…}` is written into the element the collection claims for
it (`@FR-R-InPlaceLiteral`'s keyed clause, `loft_keyed_place_begin` / `_finish`), and over a
hash keyed by one to four integer parts whose element owns no heap, into the entry one probe
finds or files (`@FR-R-KeyedEntry`'s subscript clause, `loft_keyed_entry_ints`).

**Store images.**  `store_persist_copy` is `Stores::persist_copy` ported: the root deep-copied
into a scratch store (a type holding a stored reference goes through the store converter at the
program's own layout instead, `image_rebuild`, which re-points each reference at the copy), its
trees laid out in van Emde Boas order (`rtree_relayout`), the store
written from word 0 to past its last live record, padded to the 1024-word floor, and the
`.dschema` sidecar beside it — its text prepared at emit time per root type
(`LayoutIdentity::of_store`), the slot line filled in at run time.  `store_load` is `load_path`:
the sidecar gated (`classify`: the same hash and dump, `Release::admits`), the image adopted
into the slot as `Store::load` builds one (no parked lists, no lazy frees, the allocator state
re-derived from the blocks).  A file of another layout is converted, as the interpreter
converts it (`@FR-L-Sound`, `loft_upgrade.h`): the sidecar's dump read back into a layout
description, the upgrade map derived against the program's own description (`loft_up<tp>`, the
root and each `upgrade` routine's `old` struct, written beside the sidecar), and a new store
built record by record through the parse writer's `record_new` / `record_finish`; an added
field and an `upgrade` routine are owed to the `__upgrade_drain` the parser puts after every
load.  The URL loaders convert the same way, from the sidecar text their gate fetched.  Two
older layouts take a shorter path: one written before the null-first key order
(`placement::KEY_ORDER`), where the gate admits a layout that differs only by `,order=1` and
`loft_rekey_walk` files every `sorted`, `ordered` and `index` whose key moved again in this
build's order (a paged load still refuses it, as the interpreter's does), and tries written
under placement token 1, whose records `loft_trie_refile` files again (a paged load reads them
as written).  A store holding references has them re-pointed at its slot from the slot its
sidecar recorded (`rebase_stored_refs`), read off the image's bytes before it is adopted, so a
refusal leaves the store as it was; the load validates the block structure first
(`Store::validate_structure`) and walks the image's numbers before it adopts it (`@FR-S-Sound`,
@C178); compaction on load is not done (it declines for an image
`store_persist_copy` wrote, which is already dense).  `tests/c_emit.rs` crosses a file written
by each backend with every reader — the interpreter, the C, `--native` — on a store of every
collection kind, and checks the C's image and sidecar against the interpreter's byte for byte.

**Paged loads.**  The working-set loaders read an image a page at a time (`loft_paged.h`, the
port of `paged_reader.rs`): a 64 KiB page (`LOFT_PAGE_BYTES` names another size) is read
from the file when a walk first touches it,
a byte past the end reads as 0, and a size or a count is trusted only as far as the record that
holds it (`@FR-S-Paged`), so a malformed image answers and never faults.  A hash entry is found
by the port of `find_hash_entry`, a sorted range by its binary search; a trie or a spatial walk
is the C's own tree walk, the same source pasted over the paged reader, with the fuel and node
bound `PagedTrie` adds.  The entry is copied as `Stores::copy_entry` copies it — its bytes, its
texts and vectors relocated, then filed by the collection's own insert.  Which collections a
loader serves and which entry types it can copy is the Rust store's answer
(`collection_type_of_store`, `is_copyable_entry`), asked when the program is written to C; a
loader that cannot serve its collection runs and answers 0, saying why on stderr, as the
interpreter does.  An `http(s)://` image is read the same way, a page per `Range` GET
(`HttpRangeProvider`'s port: sized by a `bytes=0-0` probe, its signature read before anything
else, a host that ignores `Range` read through to the page) and gated by its fetched sidecar;
the Rust provider's concurrent batches are not ported, so each page is one round trip.
`LOFT_LOADER_STATS=1` prints each loader's `bytes_fetched` and `requests`, as the interpreter's
loaders do.
`tests/c_emit.rs` crosses every
loader with every writer and reader, and
`tests/scripts/2177-a-malformed-image-answers-every-paged-load.loft` mutates every record of
each image.  The key compare, the range search and the sorted insert are
ports of `keys::compare`, `vector::sorted_search` and `vector::sorted_finish`.  A record type
shared by several collections of one struct (`@FR-Col-Group`) turns its vector into an `array`
and its sorted into an `ordered`; a record finished into one member enters every member, and a
record a key collision displaces leaves every keyed member.  A walk over a hash walks a snapshot
in key order; an entry a write displaces or removes while the walk runs drops out of it.

**Mapped files.**  `file_map` answers a FOREIGN store, as `Stores::fs_file_map` does (@PLN174):
a store of its own whose root slot names the one synthetic record `LOFT_FOREIGN_REC`, the
file mapped read-only (`mmap`) behind it, the mapping released with the last span over it.
`loft_at` serves that record from the mapping — the header (size word, length) below byte 8,
the file's bytes past it — so every vector read, the hoisted ones included (`loft_vh.base` is
the element base, `Store::elem_base`), reads a mapping as it reads a record.  A slice bound to
a local of its own (`OpSliceView`) is a VIEW sharing the owner; a clear, a rebind or the free
drops it; a mapped vector copied as a record's field is copied element by element
(`@FR-Const-Foreign`).  Without POSIX the file is read as `read_bytes` reads it, as the
interpreter does without `mmap`.  The emitter defines `LOFT_FOREIGN` only for a unit that
reaches `file_map`, so no other program pays the record test in `loft_at`.

**JSON and `T.parse`.**  `loft_json.h` is `JParser` over the lexer's JSON mode, token for
token: the offsets, the JSON pointer and the message of every error are json.rs's, and
`tests/c_emit.rs` reads some 28 000 documents and their mutations through both, in both
dialects.  `json_parse` writes the tree into a store of its own at the program's JsonValue
layout, and its readers and builders follow `native.rs`.  `T.parse(text)` reads the text as it
writes the store (`read_into`), and `T.parse(json_parse(t))` walks the tree
(`struct_from_jsonvalue`); both read what each type takes, and what an absent or misfit value
leaves, from a table of the program's types (`parse.rs`: field names, declared nullability and
defaults, narrow encodings, variants).  The errors a parse files are the record's `#errors`,
kept per store and carried as the interpreter carries them — by a record copy into another
store's root, a bind, an exchange, and a whole-vector write.  A second differential in
`tests/c_emit.rs` parses some 1 750 documents into a record of every field kind, a vector of
records, the checked cast and the staged form, on the interpreter and as C.  A keyed
collection is read as `record_new` / `record_finish` read it, each element filed under its key
(a displaced one released through `loft_types`); a member of a linked group files every element
into every member, and its views take no absent value; a `vector<S?>` element reads a present
object as the `Some` variant's payload (`walk_parsed_into`'s @PLN25 E2 arm).

**Files.**  A `File` record keeps the interpreter's fields (size, positions, path, handle,
format); its handle indexes a table of open `FILE *`s, opened on first use, flushed after every
write (the interpreter writes unbuffered, so another handle on the path reads it), and turned
read-write when a write goes through a handle a read opened.  A relative path resolves against
the program's own directory, which the generated `main` passes in (`loft_set_anchor`;
`LOFT_SOURCE_DIR` overrides it, `#cwd` turns it off), after the interpreter's normal form
(`PathText::program`: separators, `.` and `..`, the names no platform takes).  A value written
or read hands the C the VARIABLE where the bytecode hands its stack slot (`OpCreateStack`).

**Generators.**  A function returning `iterator<T>` becomes a frame struct holding every local
and temporary, a creator that fills it from the arguments (a text argument copied, since the
generator outlives the caller's view), a resume function and a release.  The resume function
restores the locals from the frame, jumps to the label after the last `yield`, and at the next
`yield` saves them and returns the value through its `out` pointer; the body between is written
as any other function's.  An iterator value is a handle into the runtime's generator table
(`loft_gen_*`), released by `OpFreeRef` like a store, and held anywhere a value is
(`(G-Hold)`): a step on a handle in a field, an element, a tuple member or a keyed record reads
the handle's type off the place.  A frame holds the store of every heap argument for its life
(`@FR-G-Arg-Rebind`, `Stores::hold_for_frame`): a free of a held store orphans it, the last
release frees it, and a re-mint or an exchange of one takes a fresh store, so a caller's whole
rebind after the call is not seen.  A tuple holding texts is yielded member by member, the
consumer's texts its own copies.

**Closures.**  A closure record's release (`OpDropFnRef`) runs the record type's drop cascade,
which runs the drop hooks of what it captured; the unit brings the cascade of every lambda it
reaches, and `loft_drop_closure` picks it by the value's definition.

**`par`.**  A `for x in v par(r = f(x), n)` loop's queue call runs the worker over the rows one
after another — each row's result is the one a thread would compute — into a buffer on a stack
the loop reads by row and pops (`loft_par_*`).  A row goes to the worker by its stored bits
(1, 4 or 8 bytes by the element's width) or as a reference, as `worker_row_arg` hands it; a
vector result gets a fresh buffer per row, a record result mints its own; a tuple row is read
member by member at its `__tuple<…>` record's offsets, a function row is its definition
number.  `par_fold` is `run_parallel_fold`'s arithmetic: the rows in `min(threads, rows)`
slices as `parallel_workers` splits them, each folded from `init`, the partials folded from
`init` in slice order.  On a POSIX or Windows host (not `-DLOFT_NO_POSIX` or WASI) a site whose worker answers a scalar, a text, nothing, or a struct or struct-enum record
runs on threads (`loft_par_run`, plan 203 C4): each worker from a copy of the caller's store
table.  After the join, a record row's store is taken into the caller's table and every stored
reference the row reaches is renumbered (`loft_par_move_rows`), as the interpreter adopts a
worker's stores (STORE_MODEL D46).  `LOFT_TRACE_PAR_WORKERS` reports the workers each loop ran.

**Linked groups.**  A record type several collections of one struct share (`@FR-Col-Group`)
enters every member (`loft_group_finish`); an element write through the vector member hands
the record to the others again (`OpLinkRecord`), a whole vector is indexed into each view
(`OpIndexGroup`, `settle_group`), and a record a repeated key displaces leaves every keyed and
tree member, released when no vector member holds it (`settle_displaced`).  A copy of a record
holding a group copies the vector member and indexes the views over the copy
(`relink_group_views`).

**Removed records.**  The allocator never reuses a record, but one a collection removes keeps
its claim word negated, so a stored reference to it reads null (`@FR-H-Removed`) — today the
records a `clear()` or a kept range drops from a vector of shared records.

**The evaluation-stack tail.**  `[value, frees…, return null]` returns the value: the scopes
pass leaves it on the bytecode's stack for `OpReturn`.  The C captures it into a temporary
(`FnWriter::tail_capture`).

**Tests.**  A failed `assert` in a test returns to the test `main` (`setjmp`/`longjmp`), which
prints `FAIL <name>` and exits 1 when any test failed.  A test annotated `@EXPECT_FAIL` passes
only by failing with one of its messages — the annotations are read by the same parser
`loft --tests` uses (`test_runner::parse_annotations`).

## A library as a hosted unit

A `use`d library runs under the interpreter as a **hosted unit** — the default: its functions compiled through
this writer into a shared library that works on the interpreter's own stores
(@PLN206; design in `plans/206-one-store-model/p3-p4-design.md` and `p5-design.md`).  A store
is one `#[repr(C)]` layout on both sides (`Store` begins with `loft_store_t`), so the unit reads
and writes the records the interpreter holds; a store's birth and death go through the
interpreter (`HostTable::hosted`), and the unit reads the store table in place
(`host_abi::TableView`).

- **Built** by `loft build-native <package>` (it reports `backend: c`, `loft_exe_id`,
  `host_abi`, `cc`, and each public function it leaves interpreted as `interpreted: <name>\t<why>`),
  or by the first run that adopts the library.  A release ships each published library's unit
  for each platform (`scripts/release-lib-artifacts.sh`, P6), which `loft install` fetches, so a
  machine with no C compiler runs it compiled.  With no C compiler and no unit, the library
  interprets.  A library never resolves to a Rust-built artifact
  (`tests/lib_rustc_free.rs`).  A `[c] shim` package needs a C compiler for its shim on any
  backend; a `[native] component` is a C library the unit calls.  A package's own Rust
  native library (`[library] native`, `[native] crate`) is refused where its manifest is read
  (@PLN225).  The unit lands in the package's `native-auto/` under a
  name that carries the loft binary, the library's sources and the build switches; any program
  run by that loft adopts it, whichever built it, and the directory keeps the newest eight.
- **Generated from the library alone** (`native_artifact::parse_library_alone`, the program
  `use <name>;`), so the unit is the same text wherever it is built: its sources are named from
  the package's parent directory (`Cx::source_name`), its constants built with it.  Its types
  are that program's numbers; where one crosses into a shared store — a store's root type
  (`known`) and a root record's tag — it is translated by key (`lib_ids`) through
  `loft_tp_out` / `loft_tp_in`, which the runtime reaches only by `LOFT_KNOWN` /
  `LOFT_SET_KNOWN` (a raw one is marked `LOFT_RAW_KNOWN`).
- **An open unit** (`Cx::open`): its exports are called by an interpreter the writer never
  sees, so it takes no whole-program rewrite that changes a signature (value records), and a
  text field rewritten keeps the text it replaced until its store dies
  (`@FR-H-TextReplace` is admitted by facts about every caller).
- **A `[c] shim` is one image**: the unit links the shim's shared library the parse built
  (the one the interpreter opened), never a copy from its archive.  A run with no compiler
  finds a built shim by its sources key (`c_shim::source_key`, the `.src` beside it).
- **What crosses the bridge** (`hosted::bridge`, one `loft_shared_<name>` per export over
  `LibArg`):
  - in: scalars, texts, records and vectors, a tuple of scalars (one slot per leaf), a `&`
    argument (its slot, read and written back in the interpreter's `DbRef` layout:
    `loft_slot_ref`), and a function value — tagged `LOFT_HOST_FN`, since it names the
    program's function, and called back in the interpreter (`HostTable::call_ref`, one
    `loft_up<n>` per signature);
  - out: a scalar, a text (its bytes, which the dispatcher copies into the caller's
    destination), a record or a vector (the caller's buffer), a tuple of scalars, a generator
    of scalars, texts or references (its frame handed to the interpreter's coroutine table,
    `HostedTable::gen_adopt`, and stepped through the unit's `loft_shared_gen_next`).
  - Each text work slot of a call is a buffer of its own.  A unit parks no store across calls
    (`loft_no_park`): no program end drains a unit's parks.
  - A function value carries the interpreter's function number (`loft_fhost`, by key at
    `loft_shared_init`); a dispatcher finds the unit's own by it (`loft_funit`) and calls any
    other back.  A `par` loop or `parallel` block runs on the calling thread.  Relative paths
    and `source_dir()` are the program's (`HostedTable::source_dir`).
  - Not carried: an iterator argument (the interpreter's frame is not the unit's to drive), a
    tuple with a text or a record inside.  Such a function interprets, answering the same.
    A library the writer declines whole interprets too.
  - Not carried either: a function of a source that reads a struct the PROGRAM lays out
    otherwise than the library parsed alone does — a fn field holding a capturing closure
    written outside the struct's own source takes its closure half from the program
    (`@FR-L-Escape`, loft#2749).  The unit is the library's, so its field is four bytes there;
    the program's run interprets those sources (`c::hosted::program_laid_out_sources`).
- **Coverage**: `scripts/hosted_coverage.py` builds each package and holds what stays
  interpreted to a baseline that only shrinks (`scripts/hosted_coverage.baseline`; the guard
  `tests/hosted_coverage.rs`, the nightly `lib-main-health.yml`).  Library CI's **Hosted C**
  step builds each package's unit and runs its tests adopted with no compiler
  (`library-ci-reusable.yml`).

| Switch / tool | What it does |
|---|---|
| `LOFT_HOSTED_VERIFY=1` | each call into a compiled library artifact also runs interpreted, on a copy of the world taken before it; the stores (bytes, then value, then root type) and the answer must agree.  Reports the unit's reach and the calls compared.  Compares each function's first 64 calls, then its 128th, 256th, …; `=all` compares every call.  A call reaching state outside the stores (a C function, a file, the clock) is made once and counted |
| `LOFT_HOSTED_VERIFY_CONTROL=1` | the verify's control: the call interpreted on both sides, so a difference is the copy's |
| `LOFT_HOSTED_PLANT=1` | builds a unit whose first record call writes one stray byte: the verify must name that call |
| `LOFT_POISON_CLAIM=1` | a unit fills a claim's unwritten bytes as the interpreter does, which the verify compares by |
| `LOFT_STORE_DUMP=<file>` | every store's bytes as it is freed and at exit, on either runtime (`scripts/store_diff.py`) |
| `LOFT_NO_HANDOVER=1` | builds a unit without its loop-head safepoints: a debugger pause waits for the compiled routine to return (a bisect step; the safepoints cost about 4% on a one-operation loop) |
| `LOFT_TRACE_HANDOVER=1` | says each time the interpreter took a paused compiled routine over or refused it, and why (a local it holds that the unit does not offer, a loop it keeps no head for); under `loft debug --native`, how many of the program's functions its unit carries |
| `LOFT_C_TRACE_SITES=1` | an emitted unit records every statement's line, so `LOFT_ALLOC_TRACE` names each store by the line that made it |
| `scripts/hosted_suite.py` | a library's tests interpreted and adopted under the verify; `--prebuilt` with no compiler |

## Adding a construct

1. Take the top reason of `c_sweep.py`'s refusal ranking.
2. Read how the interpreter executes it — the `#rust` template in `default/01_code.loft`, the
   op in `src/fill.rs`, the store method it calls — and port that, nulls and edge cases
   included.  A constant operand (a type number, a format) is read at emit time.
3. Probe it in a scratch program on both: the interpreter's output and the C's must be
   byte-identical, and under `-fsanitize=address,undefined` the C must be silent.
4. Sweep, then sweep with `--asan` and `--poison`; all at 0 `differ`, 0 `cc-error`, 0
   `sanitizer`.
5. A sweep that turns up a `differ` is a defect to fix before going on — it is usually an
   older rule the new construct now reaches.

**Port, never reinvent (owner).**  The C carries loft's design, not a new one: a counter, a
cache, a fallback or a gate the C needs is the one the interpreter already has, ported.  A mechanism made up for the C is, in almost every case, a
regression.  Where loft's own design is the flaw — a thread-local, a reference count — the
cure is that design's fix on every backend, never a C variant of it: thread-locals and
reference counts hide bugs and are almost never needed (@PLN226: per-thread state is a field
of the `Stores` a worker is handed).

**Lazy stores.**  `store_bind_lazy` binds a collection to a `.store` image (`LAZY_STORES.md`):
a keyed lookup that misses on a bound collection fetches that one key through the paged
loader the collection's kind takes — a hash's and a trie's key, a spatial's point as the
degenerate box — and looks again, so the collection stays the only authority on what is
resident.  The binding pins the source (length, modification time, inode) and a fetch after
it moved refuses; the fault channel (`store_lazy_error`, `_faults`, `_clear`, `_fail`) keeps
every failure's count and the first reason.  A kind an image cannot page is refused at the
bind.  A `sqlite:` source is driven as core drives it: the binding carries its collection type's
plan, derived when the unit is written by the same `sql_query::derive_select` the interpreter
calls (the equality query, the filter's prefix, the range query, each column's field), and the
runtime opens SQLite read-only through the system's library, checks the schema once per binding
(columns, affinity, an index serving the lookup), and files each row with the collection's own
insert; `store_lazy_query` and `store_lazy_range` materialise every row not yet resident.  A
program's own driver (`fn lazy_fetch…`) is called on a miss through an adapter per element type,
a fault inside it contained, as on the interpreter; a driver scheme with no driver answers
unreachable.  The miss hook is written only into a unit that binds.

**URL loads.**  `store_load_url` and `store_load_url_trusted` fetch the sidecar and the image
(`file://` from the filesystem, `http://` and `https://` as one HTTP/1.1 GET), gate the layout
as `store_load` does, pin the bytes by SHA-256 for the first, and adopt them validated.

**HTTPS.**  Every fetch of the runtime — the URL loads, the paged loaders' range reads and
`http_fetch` — runs through one HTTP/1.1 client over one client connection (`loft_https.h`: a
socket, or TLS over it; redirects followed, connecting and every read bounded by 30 seconds).  The TLS client is
`src/c/tls/loft_tls.c` over BearSSL's engine, vendored unmodified under `src/c/tls/bearssl/` from
the upstream the crypto library vendors its primitives from.  It is not part of the unit:
`src/c/tls.rs` builds it once per compiler into an archive under `~/.loft/c-tls/` and a unit that
fetches over a URL or pages an image names it on a `link:` line (`LOFT_HTTPS`).  It keeps `src/tls.rs`'s promise —
the machine's trust (`SSL_CERT_FILE` / `SSL_CERT_DIR`, else the system bundle), every chain
validated, the name always checked (a DNS name by BearSSL, an IP address against the
certificate's iPAddress names by `loft_tls.c`) — with two differences: TLS 1.2 only (BearSSL has
no 1.3, so a 1.3-only server refuses the handshake), and no bundled roots (a machine without a
trust store refuses every server, naming where it looked).  `tests/c_https.rs` is the guard.

**`#c` bindings.**  A function bound to a C symbol (`#c "abs" "int(int)"`) is a wrapper that
declares the callee with the author's own signature text — so it agrees with a system header
that declares it too — passes each scalar cast to its declared type, each text as a
NUL-terminated copy and each vector as its element pointer with a count where the signature has
one (`loft_cvec_ptr`, @C107; the C may write through it), and reads the result as `c_call`
does: an integer widened by its signedness, a `char *` copied to its NUL (NULL the null text,
invalid UTF-8 replaced), a handle as the pointer's value.  A package's **`[c] shim`** is its
own `cc` + `ar` archive (`c_shim::cc_archive`) the unit names in a `/* link: */` line, its
sources in `/* shim-source: */` lines for a wasm build; a declared `[c] libs` entry is linked,
the file the package ships by name with a run path to its directory, a system library by its
soname; an `[c] optional-libs` entry is never linked but opened when its package's first symbol
is called (`loft_c_lazy_sym`).  A program written out with `--out` (@PLN195) links none of the
libraries its packages ship: the unit lists each one's package, version and file
(`loft_cboundlibs`), and at start the runtime opens them through `native_bind`'s search order —
`LOFT_LIB_PATH`, the executable's directory, `LOFT_HOME/.loft/lib/<package>-<version>/`, the
system root — or exits 1 with its message, naming the package, the version and every directory
searched (`loft_c_bind_libraries`, POSIX hosts).  A shim stays inside a `--static` program (the
`--ship` default), linked whole; a `--dynamic` one opens the shim's own library beside it.  The
release tier (`--ship`, a GNU-dialect compiler, not `--dynamic`) compiles the shim's sources
with the unit under `-flto` instead of linking its archive, so a shim's small functions inline
into their callers (`c_driver::release_shim_lto`; random `rand`, whose `% (hi - lo + 1)` folds
on constant bounds: −45 %); `bench/stats.py`'s ship lane builds it the same way, and
`LOFT_NO_SHIM_LTO=1` links the archive.  A unit of 16 MB or more built by gcc, in any tier,
compiles under `-flto=auto`, so the back end of one huge unit runs on every core instead of one
(`c_driver::parallel_unit`; the loft-written elaborator, 63 MB at `-O1`: 382 s → 260 s);
`LOFT_NO_PARALLEL_UNIT=1` keeps the single-threaded compile.  A
call into an opened library finds its symbol once (`loft_c_bound_sym`).  This is how a library
ships its native part without a Rust crate: ANSI C beside its loft, one source for all three
backends.  A `#native` function — a Rust cdylib's — is NOT reached: the C answers every call
with the interpreter's unloaded-library panic, so a library a C program needs is one whose
native part is a `[c] shim`, a prebuilt C library or a component.  A C build therefore never
builds a Rust cdylib (`native_build::c_target`, set for `--emit-c` and an explicit
`--native-c`; guard `a_c_build_builds_no_rust_native_crate`).  A default run that the C
backend refuses falls back to the interpreter, which loads them, so the C default alone does
not set it.  A prebuilt library is asked for a native through its
`loft_register_v1` table first, which may name another symbol (`loft_save_png => n_save_png`),
then by the native's own name (`loft_ffi_lookup`).

**The libraries inside loft's binary.**  A `#native` of an `in_binary` library (`[native]
in_binary = true`: its natives live in loft's own binary, `native::FUNCTIONS`) is a call into
the C runtime when the runtime carries it (`in_binary_native` in `mod.rs`), and refuses the unit
by name when it does not — never the "not loaded" stub, which the interpreter cannot give for a
native of its own binary.  `loft_rt.h` carries web's byte builder and reader (`pack_*`,
`byte_at`): a buffer in the store context, where the component call cost a crossing per
byte.  A `main(args: vector<text>)` is called with the program's
arguments (`loft_arguments()`), as the interpreter calls it.  `loft_process.h` carries `lib/process` (`process_run`: one `poll`
drains every pipe, a child leads its own process group, the timeout stops the tree) and
`lib/git` (`git_query`).  The web, server and ssh libraries' natives are not the runtime's:
they are the `net` component (`loft_web.h`, `loft_server.h`, `loft_ssh.h` and the HTTP client
compiled into `libloft_net` by `src/c/component.rs`), which a C unit calls through the loft-ffi
ABI as it calls any prebuilt library (`tests/web_natives.rs`, `tests/server_natives.rs`,
`tests/ssh_natives.rs` the guards; § The SSH client).  `loft_engine.h` carries `lib/engine_host`'s kernel: the listener and
the connector over WebSockets, the UDP state-sync channel, the events, ticks and `post`, the
`D!:` debug channel, and `http_fetch` on a worker thread over the runtime's HTTP client
(above).  It carries the build swap and the background rebuild too (`swap_world`, `swap_start`,
`rebuild_*`, and the channel's `rebuild`, `rebuild?` and `swap`), on POSIX hosts:
`rebuild_start` runs the driver's `--check --native-c` as a child, its output in files, and
`rebuild_status` reads the artifact off its `ok` line (requeued when the source moved during
the build); the swap step writes the world as a store image (`loft_image_write`, or JSON for a
world that shares its store), boots the new build in a session of its own with `LOFT_RESUME`
and `LOFT_SWAP_READY`, keeps mechanics alive while meaning waits, and retires once the new
build touches the ready file — or rolls back.  `swap_world` restores a handed-over image
through `store_load`, so a changed layout converts (`loft_upgrade.h`); its call site supplies
the world type's sidecar and JSON render (`swap_world_call`).  The live tier — a flip, a live
edit, a breakpoint's eval — runs the interpreter inside the program, which a C build has not
got: `live_flip` answers false, and the edit loop runs interpreted.  A development game moves
between the two with its world (`engine_host::swap_start`'s comment): `swap fast` from the
interpreter into the shipped build `rebuild fast` made (`--ship`; refused for a semantics
build, whose speed is not the one a game ships at), `swap dev` from the C back to the program
interpreted again (`loft_sw_dev_next`: the driver, `--interpret`, the libraries and the source
from `LOFT_LIVE_*`); a build at full speed carries `LOFT_LIVE_SHIP=1`, so its own rebuilds stay
shipped (`tests/engine_host_kernel.rs` `a_dev_game_switches_to_full_speed_and_back`).  All of it on every host
with sockets (`loft_sock.h`: POSIX and Windows), the swap and the rebuild on POSIX only; a
Windows listener does not share its port, as `platform::bind_tcp_handover` binds there.  The kernel closes its sockets at exit, as the Rust kernel's drop does: Windows resets a
socket a process leaves open, discarding what the peer had not read
(`tests/c_emit.rs` `an_engine_host_seat_talks_to_its_listener_on_the_c_and_the_interpreter`).

**`deliver`.**  `deliver(tag, value)` prints the loopback host's line: the value's bytes as
`read_via_descriptor` reads them through its layout, as hex, or the refusal of the first
store-internal kind it reaches.  `expose` and `release` lock and unlock the value's store; a
walk over a hash in a locked store keeps its snapshot in a store of its own
(`build_rec_scratch`).

### The SSH client

`src/c/tls/loft_ssh.c`, built into the TLS archive from the vendored BearSSL, is the ssh
library's client; `src/c/loft_ssh.h` puts it behind the library's eight natives in the `net`
component.  It speaks the slice of SSH-2 an interactive shell needs: curve25519-sha256 with
strict kex, and rekeys the server starts; host keys ssh-ed25519 (an Ed25519 of its own, which
BearSSL lacks), ecdsa-sha2-nistp256 and rsa-sha2-512/256; aes256/128-gcm@openssh.com, else
AES-CTR with HMAC-SHA2-256/512 (encrypt-then-MAC first); password login; one session channel with
a pty, a shell, window-change and flow control both ways.  Every blocking step has a 30 s
deadline and `ssh_recv` never waits.  The host key's signature over the exchange is always
verified, and `ssh_host_key` names the key the server proved it holds (`SHA256:` and the
unpadded base64 of the key blob's SHA-256, as OpenSSH prints it) once the handshake is done and
before a password is sent: the caller compares it and closes the session, which is what the
ssh library's `connect_pinned` does.  A key that changes at a rekey ends the session.  No store
of known hosts is kept: which key is the right one is the program's to know.  `LOFT_SSH_TRACE=1` prints why a connect, a login or a shell failed.

Two instruments, for two questions:

- **The interactions** — `tests/ssh_natives.rs` runs `tests/fixtures/ssh_natives/interact.loft`
  on the interpreter and the C against `test_sshd.c`, a small server built on
  the client's own packet layer: a refused password, the pty size and a resize, the 256 byte
  values, 3 000 000 bytes past the client's window, 200 000 bytes through an 8 KiB window, the
  exit, and every call on a closed handle a no-op.  It agrees with the client by construction,
  so it says nothing about the protocol.  Where `cl` links units the server is not built.
- **The protocol** — OpenSSH.  `sshd -d -f <config>` runs non-root on a high port with its own
  host keys, one connection per run; pinning `HostKeyAlgorithms`, `Ciphers` and `MACs` in the
  config and answering a bad password covers every host key × cipher × MAC.  A full login needs
  an account with a password, which a Linux runner has: `gh workflow run linux-probe.yml -f
  run=…` that adds one (`useradd`, `chpasswd`, `PasswordAuthentication yes`), runs
  `make components`, and runs `tests/fixtures/ssh_natives/session.loft` with `SSH_HOST`,
  `SSH_PORT`, `SSH_USER`, `SSH_PW` on each backend: login, `stty size` before and after a
  resize, 3 MB out, 200 KB in through a raw-mode reader, and the exit.

## Not carried yet

The work that makes this backend the only compiled target — a driver, diagnostics parity, the
stdlib census, `par` with threads, libraries and hosts, the wasm targets, a perf lane, three
platforms — is [@PLN203](plans/203-c99-default-backend.md), with the measured position it
starts from.

No program of the corpus is refused.  What the C runtime does not have, it answers at run time
the way a build without it answers: HTTPS on a host without
sockets (wasm) or whose compiler could not build the TLS client; SQLite where the system has no
`libsqlite3`.  Refused at emit time: a link re-pointed to a narrow or a text store place,
and a par row of a tuple holding a reference — each by name.  Not
refused and not carried: a `#native` function (above).

### What switching to C loses (@PLN206 P0b)

The capabilities the interpreter's runtime has and the C runtime does not, each with what it
is for (**R**eliability, **E**fficiency, **O**bservability), what C already has in its
place, and the verdict: **port** it to C, **covered** (the C equivalent named, with the check
that shows it catches what the original catches), or **drop** (loft does
not need it, with the reason).  Every row has its verdict; no **port** is open.  The store rows are also numbered in
[STORE_MODEL.md](STORE_MODEL.md).

| Capability (interpreter switch) | For | C has | Verdict | Check |
|---|---|---|---|---|
| use-after-free generations (`LOFT_UAF`, `LOFT_UAF_GEN`) | R | `LOFT_STRICT_STORES` (`-DLOFT_STRICT_STORES`, the driver's build under the variable): no freed slot made again, an access through a freed store named at `loft_store_of` together with the free that killed it (the frame and line each slot was freed at — the interpreter's `strict_note_free`, a C unit having no pc), a store live at exit named, either one exit 1 — the interpreter's ground truth rather than the generation stamps (those ride its operand stack, which a C unit does not have) | **ported** | `tests/c_emit.rs` `a_strict_store_c_build_names_a_use_after_free_and_a_store_never_freed`; `scripts/c_sweep.py --strict-stores` over the corpus against the interpreter under the same switch |
| the re-free census (`LOFT_DOUBLE_FREE`) | R | `-DLOFT_DOUBLE_FREE` (the driver's build under the variable): each re-free of an already-free slot classified by whether its site is the first free's, and each FREED slot made again through a reference that still named it (`loft_database`'s adoption — where a stale reference re-initialises a slot another store may hold), each line naming both sites; the counts at exit | **ported** | `tests/c_emit.rs` `a_strict_store_c_build_names_the_free_that_killed_a_store_and_the_census_its_sites` |
| frame-slot verification (`LOFT_VERIFY_STACK`) | R | a unit has no frame slots: a named local is a C variable initialised where it is declared, and a temporary read before it is written is a compiler warning | **covered** | `scripts/c_lint_census.py`: the corpus built `-Wall -Wextra`, every warning — an uninitialised read included — held at zero |
| keyed fast-path verifier (`LOFT_KEYED_VERIFY`) | R | `-DLOFT_KEYED_VERIFY` (the driver's build under the variable): each keyed fast path the C has — the index's exact descent, the typed hash lookups, the one-probe entry and insert — checked against its general form, a disagreement stops the run naming both answers; the interpreter-only fast paths (pre-resolved comparison, decorated sort, inline key-order walk) have no C twin to check | **ported** | `tests/c_emit.rs` `a_keyed_verify_c_build_names_a_fast_path_that_answers_wrong` (corrupted descent and typed lookup) and the hash differential built with it (corrupted insert bucket and duplicate); `scripts/c_sweep.py --keyed-verify` |
| key-list verifier (`LOFT_KEY_LIST_VERIFY`) | R | the emitter writes each type's keys as a constant table (`static const loft_key loft_keys<N>[]`) | **drop** (decided): the cached list it re-derives (`@FR-R-KeyList`) does not exist in a C unit | — |
| prefill elision verifier (`LOFT_PREFILL_VERIFY`) | R | `LOFT_POISON_CLAIM` | covered | the field_append cells under `LOFT_POISON_CLAIM` (they pass on C) |
| the copy check (`LOFT_COPY_CHECK`) | R | `-DLOFT_COPY_CHECK` (the driver's build under the variable): after every deep copy — a bind's, `OpCopyRecord`'s, `OpReplaceKeyed`'s — each nested collection's length compared with its source's, a difference named by its field path, warn and continue | **ported** | `tests/c_emit.rs` `a_copy_check_c_build_names_a_copy_that_lost_elements`; `scripts/c_sweep.py --copy-check` |
| the live rebuild's world check (`LOFT_CHECK_WORLD`) | R | — a step of the `loft` driver, not of the runtime: it refuses a build the running world cannot be converted into before any code is generated, for every backend | **covered** (by the driver) — it exists for live rebuild, whose C form is the live-reload row's | — |
| zero-on-claim switch (`LOFT_ZERO_CLAIM`) | R | no claim zeroes, on either runtime (D17, closed in [STORE_MODEL-history.md](STORE_MODEL-history.md)) | **covered** | `LOFT_POISON_CLAIM`, the falsifier the verify compares by |
| schema-id strictness (`LOFT_STRICT_SCHEMA_IDS`) | R | the type table is a static array the emitter writes (`static const loft_tdesc loft_types[…]`) | **drop** (decided): the start-up replay it guards does not exist in a C unit | — |
| the store-memory ceiling (`LOFT_STORE_LIMIT`, every test run) | R | `LOFT_MEMORY_LIMIT` | **ported** (D19c): the runner hands its test ceiling to every compiled child | `tests/store_memory_limit.rs` `the_default_ceiling_reaches_a_compiled_test` |
| store watch, lock backtrace (`LOFT_WATCH_STORE`, `LOFT_LOCK_BT`) | O | `LOFT_STRICT_STORES` (the free that killed a store), `LOFT_LEAK_SITES` (the site that made a kept one) | **drop** (decided): no C defect of P3–P7 needed it; the two named answer what a watch was read for | — |
| leak sites (`LOFT_LEAK_SITES`) | O | `-DLOFT_LEAK_SITES` (the driver's build under the variable): each store remembers the function, file and line it was made at (`loft_note_site`, the frames kept), and the leak report groups the stores left by site and type, most first — a file and line where the interpreter names a pc | **ported** | `tests/c_emit.rs` `a_leak_site_c_build_names_where_a_kept_store_was_made` |
| store log, tags, allocation report (`LOFT_STORE_LOG`, `LOFT_STORE_TAG`, `LOFT_ALLOC_REPORT`) | O | `LOFT_ALLOC_TRACE`, `LOFT_NATIVE_LEAK_CHECK` | **drop** (decided): the allocation trace and the leak report, sites included, answer what these were read for | — |
| allocator policy switches — the allocator's own (`LOFT_NO_PARK`, `NO_LAZY_FREE`, `NO_TOMBSTONE`, `NO_FREE_FOOTER`, `NO_WILD_BUMP`, `NO_CARVE_IN_PLACE`, `NO_WILDERNESS`) | E | `-DLOFT_NO_PARK` … `-DLOFT_NO_WILDERNESS` in `loft_store.h`, each the policy turned off as `Store` turns it off | **ported**, all seven: the allocator differential runs once per switch with `Store` under the variable and the C under the define, byte for byte (`NO_WILD_BUMP` lays out the same bytes by construction — a fast path to the block the best fit takes); `NO_WILDERNESS` keeps the tail in the tree and a fresh store untracked, its first claim the chain walk (`loft_claim_scan`), as `Store` does.  The runtime's other `LOFT_NO_*` policies (exact copy claim, compaction on load, clear release, prefill image, …) are their own rows when a C defect needs them; the hash layout policy (`LOFT_NO_HASH_TAG`, `LOFT_NO_HASH_INLINE`, `LOFT_TRACE_HASH_LAYOUT`, `@FR-Col-Layouts`) is ported (`loft_h_policy`, `tests/store_persist_loft.rs` `every_hash_layout_lives_beside_the_others_in_one_store`) | `tests/c_emit.rs` `a_store_allocator_switch_answers_alike_on_both_runtimes` |
| the live debugger (`loft debug`, `--rpc`) | O | the C debug tier's `#line` markers: the loft file and line of every C line in the binary's debug information, for gdb, lldb, a profiler and a backtrace (`emit_program_with_source_lines`, DEBUG.md § A C build in gdb or lldb) | **covered** (owner, decided): the full debugger is the interpreter's, for development, as live editing is; a bug only the C build shows is debugged on its binary by loft line | `tests/c_emit.rs` `the_c_debug_build_names_loft_lines_in_its_line_table` |
| live reload / live dispatch (`LOFT_LIVE_RELOAD`, `LOFT_LIVE_FLIP`, the engine host's `flip`) | E | — the C engine host answers `flip false` | **covered** (owner, decided): changing a running program needs the interpreter, so live editing is the interpreter's — development runs with it around, as the full debugger already does, with the libraries running as C inside it (P4) | — |
| the live build swap and background rebuild (`swap_world`, `swap_start`, `rebuild_*`, the channel's `rebuild` / `swap`) | E | carried on POSIX hosts (`loft_engine.h`), every incarnation a C build | **carried** (owner, asked for) — `tests/engine_host_kernel.rs` `s5_c_*`, the listener, connector and local roles | — |
| the profilers (`make profile`) | E | time: any native profiler (perf, Instruments) through the debug tier's loft lines; `bench/portal/c_profile.py` per routine (Linux).  Heap by line: the interpreter's `LOFT_ALLOC_SITES`, whose allocations the C build matches event for event or by a named C-only rewrite (`scripts/c_alloc_diff.py`); a C build's own kept stores by site (`LOFT_LEAK_SITES`) | **covered** | `tests/c_emit.rs` `the_c_debug_build_names_loft_lines_in_its_line_table`; `c_alloc_diff.py --self-test` |
| wasm and browser targets (`--native-wasm`, `--html`) | — | C to wasm through clang (@PLN203) | **covered** by @PLN203 | @PLN203's browser lane |
| the ship and lean tiers (`--ship`, `--lean`) | E | the `cship` lane | **covered** | `bench/stats.py --lanes c,cship`, the perf portal's `cship` column |
| native rewrites the C writer does not apply | E | the C writer's own `R-` rules | **drop** (decided, owner): the rules only the retired rustc writer applied went with it, not ported ([formal/rewrites-history.md § Retired with the rustc writer](formal/rewrites-history.md#retired-with-the-rustc-writer-pln225-r5)) | — |
| mmap-backed stores (`@FR-S-Mapped`) | E | `loft_mapped.h`: `loft_st_open_mapped`, growth and the cut with the file, unmapped on release (POSIX, Windows) | **ported** (D23) | `tests/c_emit.rs` `a_store_bound_to_a_file_holds_the_same_bytes_on_both_runtimes` |
