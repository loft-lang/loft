<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Design decisions — backends, execution and libraries

The entries of the [decision register](DESIGN_DECISIONS.md) about the two backends, the browser and `par`, the C boundary, and how libraries ship and bind.  Each states
the decision, its reason and what would reopen it; its **record** link opens the question, the
trade-offs and the evidence in [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md).

---

## C3 — WASM `par()` runs sequentially

**Decision.** In the browser a program that uses `par` gets the THREADED runtime — Web Workers
over a `SharedArrayBuffer` — and runs its bodies in parallel; `--threads` / `--no-threads`
override the choice.  Where that runtime is not available (no COOP/COEP headers, or a build
without a WASI sysroot for `wasm32-wasip1-threads`, which the build says) `par` runs
sequentially with the same answer.  A page's main thread never waits — a wasm wait there traps
— so the page starts a pool of workers before the program runs, a `par` on the main thread
hands every slice to the pool and spins until they are done, and any other thread start on a
page runs its work where it is.  **Why.** Bundle size, worker start-up and COOP/COEP are costs
paid only by a page that uses `par`, and a page without the headers still runs.

**Revisit when.** A browser lets a page's main thread wait: the pool could then start on demand
and the main thread run a slice itself.  Decided 2026-04, changed by @PLN117 and carried to the
C backend by @PLN227 — [record](DESIGN_DECISIONS-history.md#c3--wasm-par-runs-sequentially).
**Holds at:** `@C3` — `src/c/loft_keyed.h` (the page pool), `doc/loft-thread.js` (its page half),
`tests/wasm/html-thread-proof.sh`, `tests/wasm/par-ui-responsive.sh` (the `browser-threads`
workflow).
**Catalogue:** @F33 (par), @F54 (WASM/browser target).

## C70 — No per-library IR snapshot / cache

**Decision.** Only whole-prefix bundles are cached (core, and core plus a script's sorted
library set); a library never ships or caches its own IR.  **Why.** The IR's definition and type
numbers are global and parse-order dependent, so a lone library image would need relocation by
name — the brittlest mechanism available; and the `.loft` source is the better artefact, parsed
as fast as serialized IR loads.

**Revisit when.** First-run parse of a never-seen `use` set is measured to be a real bottleneck
AND a relocation scheme is prototyped without the global-index brittleness.  Decided 2026-06-02 — [record](DESIGN_DECISIONS-history.md#c70--no-per-library-ir-snapshot--cache).

## C71 — Native libraries compile, scripts interpret — the steady-state execution model

**Decision.** Stable libraries compile to native once, cached per library and keyed on the loft
build fingerprint (the loft build's identity, target, features — never git HEAD or
mtime); the user's script interprets.  The choice is automatic: code that cannot cross falls back to
the interpreter silently.  WASM and `--html` stay whole-program compiled.  **Why.** Native speed
where code is stable, no C compile per edit, and the shared store heap passes `DbRef`s unmarshalled.

**Revisit when.** A dispatch-coverage audit shows the boundary cannot express a critical class
of library API without marshalling cost that erases the speed gain, measured for a real
consumer.  Decided 2026-06-04 — [record](DESIGN_DECISIONS-history.md#c71--native-libraries-compile-scripts-interpret--the-steady-state-execution-model).
**Holds at:** [BROADENING.md § Native-library execution model](BROADENING.md#native-library-execution-model--the-steady-state-design).
**Catalogue:** @F53 (native backend), @F55 (package management).

## C72 — REPL session resume does not persist RNG generator state

**Decision.** Resume restores stored values verbatim but not the random generator's state; the
generator continues fresh, seeded from entropy as on any launch.  A reproducible stream is an
explicit `rand_seed`.  **Why.** A saved generator state would let anyone who reads the session
file predict future `rand()` output, and an explicit seed already covers determinism.

**Revisit when.** A non-security use case needs byte-identical RNG continuation across resume
that an explicit seed cannot give.  Decided 2026-06-08 — [record](DESIGN_DECISIONS-history.md#c72--repl-session-resume-does-not-persist-rng-generator-state).
**Holds at:** the session records definitions and binding VALUES, never a statement
(`src/repl.rs`, `record_input`); `tests/repl_session.rs::a_resumed_session_does_not_continue_the_random_stream`.
**Catalogue:** @F49 (REPL), @F43 (random numbers).

## C78 — The Rust-engine ↔ loft-library boundary: mechanism not genre, and no black boxes above the engine

**Decision.** The Rust core ships mechanism, never a genre: an opinionated game model (the hex
streaming world) stays an optional, replaceable, unprivileged loft library.  The line is "should a
game developer ever need to open this?" — no (codegen, type checker, allocator) goes to Rust; yes
(world model, gameplay primitives, rendering composition) stays loft, even when hard.  Libraries are
kits of primitives lifted one at a time; needing to move game-facing code into Rust is a language
bug to fix in loft.  **Why.** A genre in the compiler taxes every other author, and Rust code is a
black box the developer cannot read or fork.  Orthogonal to @C71 (how a library runs).

**Revisit when.** A genre-neutral mechanism in a library (likely the streaming substrate) is a
measured bottleneck only the engine can fix, and moving it buries neither a worldview nor a
primitive a developer needs to read.  "Hard" or "reused" alone is not enough.
Decided 2026-06-23 — [record](DESIGN_DECISIONS-history.md#c78--the-rust-engine--loft-library-boundary-mechanism-not-genre-and-no-black-boxes-above-the-engine).

## C84 — `server` ships as minimal TCP/WS primitives, not a fully-featured HTTP framework

**Decision.** `server` ships transport primitives and nothing above them: HTTP `listen` (TLS
included) / `next` / `respond*`, single-client WebSocket and a multi-client event pump.  A program
may route with its own `match` on the request path.  A framework — a route table, middleware,
authentication, sessions, certificate automation — is a SEPARATE library over `server`, never
folded into it; @PLN148 builds that stack as `webapp`, `auth`, `acme` and `sql`
([WEB_STACK.md](WEB_STACK.md)).  **Why.** Every consumer of `server` needs "answer a request" and
"run a WebSocket"; auth, certificates and routing are each a library-sized problem, and one that
lives in `server` forces its dependencies on every program that only answers requests.

**Revisit when.** A primitive `server` lacks blocks a library above it; then add that primitive
(as @PLN148's `reload_tls`), not the layer.  Decided 2026-07-02, amended
2026-09-29 — [record](DESIGN_DECISIONS-history.md#c84--server-ships-as-minimal-tcpws-primitives-not-a-fully-featured-http-framework).
**Holds at:** `@C84` — `loft-libs-net` `server/tests/c84_surface.loft` (the package's public
surface is the transport set; a new name fails its CI until someone adds it on purpose).
**Catalogue:** the `server` library (`loft-lang/loft-libs-net`).

## C87 — `#rust"..."` template path is KEPT; do NOT migrate it away to per-Op emitters (@PLN81 closed)

**Decision.** The `#rust"..."` template path stays as the STANDARD LIBRARY's way to write an
operator or builtin in one line: the interpreter's operator source (`src/create.rs` generates
`src/fill.rs` from it) and the marker of a primitive `src/native.rs` registers.  It is not a
library route: outside `default/`, `#rust` and `#iterator` are refused by name, and a library's
native part is C — a `[c] shim` with each function bound by `#c`.  A native part bridges a
capability loft lacks; it is never a speed-up for a routine loft can express (`(Perf-Cure)`, [formal/performance.md](formal/performance.md)).
**Why.** Migrating the ~200 templates to per-Op emitters makes a new operator cost a struct and a
registration instead of one line; the emission-bug class is better served by hardening the path.

**Revisit when.** Emission genuinely needs one source of truth — then fold the few hand-written
emitters INTO `#rust`, never the reverse.  Decided 2026-07-08, amended 2026-09-25 and 2026-09-29 — [record](DESIGN_DECISIONS-history.md#c87--rust-template-path-is-kept-do-not-migrate-it-away-to-per-op-emitters-pln81-closed).
**Holds at:** `@C87` — `tests/scripts/c87-a-rust-template-outside-the-stdlib-names-native.loft`
(the refusal and its cure) and `stdlib_rust_templates_resolve_on_wasm` (the stdlib's templates).

## C93 — A `par` worker's captured parent state is read-only; a write to it is a compile error

**Decision.** State a `par` worker captures from its parent is read-only inside the worker; a
write to it, direct or through a call that writes an aliased argument, is a compile error at the
write.  The worker may read captured state, use its own locals and element, do host I/O and PRNG,
and return a value that is folded sequentially.  `par` is deliberately strict: a possibly benign
write is refused too.  **Why.** A data race has no defined value that a null could stand for, so
the only faithful answer is to make it unexpressible.

**Revisit when.** Never by loosening `par`; broader shared-mutation parallelism would be a new,
inherently safe construct, and none is envisioned.  Decided 2026-07-14 — [record](DESIGN_DECISIONS-history.md#c93--a-par-workers-captured-parent-state-is-read-only-a-write-to-it-is-a-compile-error).
**Catalogue:** @F2 (operators) / threading. Instances the platform rule *no runtime errors, ever* (DESIGN_DECISIONS [@C80](DESIGN_DECISIONS_FAILURE.md#c80--the-spreadsheet-fault-model-nothing-stops-a-running-calculation)): we do not fault at runtime — we either DISALLOW what cannot work (a compile error) or make it work in a lesser state (null). A `par` data race cannot be made to "work" as null, so it is DISALLOWED. Sibling of the sandbox host-data read-only model.

## C96 — Library shipping is keyed on trust-root presence: a key-present machine ships autonomously, a key-absent one defers

**Decision.** A machine holding the trust-root key signs and ships (validate, package, sign artifact
and index, append, push); one without it validates and defers through a submission PR to
`submissions/`, which a key-holding ship pass folds in and signs.  Each artifact is signed alone,
the index is append-only and written with its `.sig`, and shipping is single-writer with a
compare-and-swap push.  `scripts/registry-sign.sh` signs with a card when a PKCS#11 module is
present, else with the key file after a typed `yes` or under `--expect <pkg>@<ver>`.  **Why.** The
key must never enter CI, and one human signing every release would bottleneck shipping.

**Revisit when.** Unattended CI publishing becomes a real need (a scoped, delegated CI key).
Decided 2026-07-15, amended 2026-09-25 — [record](DESIGN_DECISIONS-history.md#c96--library-shipping-is-keyed-on-trust-root-presence-a-key-present-machine-ships-autonomously-a-key-absent-one-defers).
**Catalogue:** @F/registry (publishing). Fixes the trust model of the file-based registry ([PKG_REGISTRY.md](PKG_REGISTRY.md), [REGISTRY_SUBMIT.md](REGISTRY_SUBMIT.md)) at contract 1: the reliable surface (a signed, immutable, append-only index) may only grow, and shipping into it must not bottleneck on one human.

## C102 — a release binary says nothing when it falls back to the interpreter

**Decision.** A run without a usable C compiler falls back to the interpreter silently; the
explanation prints only when native was explicitly asked for (`--native`), and stays in `--help`
and the release `QUICKSTART.md`.  So does a plain run of a program the C backend refuses, however it
was built: no whole build is made in place of one file by file.  Asked for native code (`--native`,
`--ship`, `--out`), a refusal stops the command with exit 2, the file, the function and the reason.  Every fallback still records `native_fallback_reason`, which
`LOFT_REQUIRE_NATIVE=1` turns into a hard error.  A source checkout without a C compiler still
explains itself, because there the message is actionable.  The developer's own moments name a
missing C compiler instead of staying silent: the second line of `loft --version`
(`c_driver::native_toolchain`) and the `loft test` summary (which otherwise suggests `loft test
--native`).  **Why.** Someone who downloaded a release chose not to install a toolchain, so
"install a compiler" on a run that succeeds is noise, not a warning; gating on a per-user marker
file was rejected because a fresh container has no `~/.loft`.

**Revisit when.** No trigger recorded.  Decided 2026-07-24 — [record](DESIGN_DECISIONS-history.md#c102--a-release-binary-says-nothing-when-it-falls-back-to-the-interpreter).
**Holds at:** `src/main.rs`'s fallback arm (`BuildError::NoCompiler`); `c_driver::native_toolchain`;
`tests/exit_codes.rs::a_missing_c_compiler_falls_back_to_the_interpreter_unless_native_is_required`
and `::a_missing_c_compiler_is_named_where_the_developer_looks`; the two refusal arms beside
`per_file_build::refusal`; `lil_cli.loft`'s `refused_run`;
`tests/per_file_build.rs::a_refused_build_says_where_and_why_and_builds_nothing_else`.

## C106 — `#c` has ONE arity ceiling for both backends, and it was raised rather than lowered

**Decision.** `MAX_C_ARITY = 32` C slots on both backends.  A declaration is checked in code you own
(stdlib or entry project), a call site everywhere, so an unused over-ceiling binding in a dependency
does not fail your build; past 32, write an ANSI-C shim.  The diagnostic keeps its code
`c-binding-not-interpretable`.  **Why.** A backend-specific ceiling is a portability trap that fires
downstream.  Arity is refused at the declaration
(unlike `#c` on wasm, at the call) because an over-ceiling binding works on no target.

**Revisit when.** A real C API needs more than 32 integer-class slots; the ceiling then moves for
both backends at once.  Float-by-value does not reopen it.  Decided 2026-08-10 — [record](DESIGN_DECISIONS-history.md#c106--c-has-one-arity-ceiling-for-both-backends-and-it-was-raised-rather-than-lowered).
**Catalogue:** @F92 (direct C binding), @F53 (native backend)

## C107 — the C signature decides whether a `vector` carries a count, not the loft type

**Decision.** A `vector` parameter crosses `#c` as a bare element pointer where the C signature has
no integer for it, else as pointer-then-count.  `c_signature::plan` derives the assignment once
(lookahead, not greedy), read by the declaration check, the interpreter's `dispatch` and `--native`
emission.  **Why.** BLAS/LAPACK-style libraries take bare pointers and a by-reference `n`; the
assignment is provably unique when it exists.  Cost: a signature omitting a count the C function
takes is accepted, like any wrong `#c` signature.

**Revisit when.** loft grows an address-of, so a by-reference scalar no longer needs a 1-element
vector.  Decided 2026-08-10 — [record](DESIGN_DECISIONS-history.md#c107--the-c-signature-decides-whether-a-vector-carries-a-count-not-the-loft-type).
**Holds at:** `src/c_signature.rs::every_reachable_shape_has_at_most_one_reading`.
**Catalogue:** @F92 (direct C binding)

## C108 — a `vector<T>` and the C pointee are two spellings of ONE layout

**Decision.** A `vector<T>` binds to a C pointer only when the pointee has one loft element's width
and class (integer vs float); signedness is not checked.  `void *`, and any unresolved pointee, is
opaque and always accepted.  `vector<i8>` / `vector<i16>` (stored offset by their minimum) and
`vector<text>` do not cross.  One home: `CElement::of_loft` reads `data::element_storage_size`;
`c_signature::options` is the only matcher.  **Why.** The vector crosses as a pointer into loft's
own element bytes, so a width mismatch reads plausible wrong numbers or writes past the allocation;
a converting copy would hide the LP64/ILP64 question and defeat calling BLAS.

**Revisit when.** A `#c` declaration can name the library's integer model, so the ILP64 question
is asked once per package.  Decided 2026-08-10 — [record](DESIGN_DECISIONS-history.md#c108--a-vectort-and-the-c-pointee-are-two-spellings-of-one-layout).
**Catalogue:** @F92 (direct C binding)

## C109 — a float RETURN crosses `#c`; a float ARGUMENT still does not

**Decision.** A C `double` return binds to loft `float` and a C `float` return to loft `single`,
exactly (no widening).  A float argument stays refused; pass it through a pointer.  **Why.** The
return has one axis (the value is in `xmm0` or not), so it costs one more expansion of the same
trampoline arity list; an argument would need a rung per subset of positions.  Without it every
level-1 BLAS function and every LAPACK routine that answers a number needed a C shim.

**Revisit when.** Someone needs a float argument badly enough to pay for an SSE-aware ladder; it
moves for both backends at once, as @C106 requires.  Decided 2026-08-10 — [record](DESIGN_DECISIONS-history.md#c109--a-float-return-crosses-c-a-float-argument-still-does-not).
**Catalogue:** @F92 (direct C binding)

## C122 — The contract is semantics; a rewrite is free wherever its conditions are validated, and a library API is the one boundary

**Decision.** The contract is what a program computes and can observe — values, faults, effect order
— never representation or copy count.  A rewrite needs only its conditions, validated on the IR, and
declines otherwise.  A construction escaping the unit keeps the promised representation; which API
is a boundary is a BUILD fact (`--ship` compiles its loft libraries into the unit; a
native function, live reload, a stored layout and a placed library stay boundaries).  **Why.** What a
program cannot observe is the compiler's; what it can is the language's (@C120, other side).

**Revisit when.** Not stated.  Decided 2026-09-15 — [record](DESIGN_DECISIONS-history.md#c122--the-contract-is-semantics-a-rewrite-is-free-wherever-its-conditions-are-validated-and-a-library-api-is-the-one-boundary).
Holds at `(R-Escape)`, [formal/rewrites.md](formal/rewrites.md).

## C135 — loft has no unsafe construct; representation is observable only at a native boundary or a file-backed store

**Decision.** No loft construct lets a program observe how a value is represented: no address,
no raw buffer, no layout, no `unsafe` block.  A Rust body belongs to the standard library
(`#rust`, @C87); a package binds native code only through `#c` and its C `[c] shim`.
Representation is observable at exactly two boundaries: a package's native code, and a store
whose bytes persist or are mapped from a file — there the store layout IS the contract, read
back by another run, process or tool.  Everywhere else a value's representation is the
compiler's (@C122).  Reports of representation — `store_memory()`, the `LOFT_TRACE_*` switches —
describe the build, not the program; their output is not part of the contract.  **Why.** Every
representation rewrite (`(R-Escape)`, `(R-ValueRecord)`, the store rewrites, the proposed
`(R-Apart)` in [APART_VALUES.md](APART_VALUES.md)) is sound only because a program cannot tell
the forms apart.  Rust's optimiser stays conservative because `unsafe` code may depend on a
`Vec`'s layout; loft keeps Rust's guarantees underneath without that door on top.

**Revisit when.** A use case needs a program to observe representation that neither a native
package nor a file-backed store serves.  Opening that door makes every representation rewrite a
soundness question at once, so the proposal must name each rewrite it invalidates.  Decided
2026-10-04 — [record](DESIGN_DECISIONS-history.md#c135--loft-has-no-unsafe-construct-representation-is-observable-only-at-a-native-boundary-or-a-file-backed-store).
**Holds at:** `@C135` — the `#rust` refusal in `src/parser/definitions.rs` (with @C87),
`(R-Escape)` in [formal/rewrites.md](formal/rewrites.md); guard
`loft-suite/attic/scripts/c135-representation-is-observable-only-at-a-boundary.loft`; the file-backed
boundary by the store format's guard (`tests/layout_golden.rs`).

## C136 — A routine over 3× its Rust twin is a defect; a class whose median is over 3× is a systemic one

**Decision.** On the reference host, a routine whose `--ship` time is over 3× its
like-for-like Rust twin is a defect.  When its mechanism class's median is at or under 3×, it is
an ordinary `performance` issue.  When the class median is over 3×, the class is the defect and
its plan owns the routine.  `bench/stats.py`'s 2× stays the stricter "ok" line of that report and
the portal's goal.  **The stable release** waits only on routines over **5×**: a routine between
3× and 5× is still a defect, and is worked after stability, because every optimisation also
moves code the release must hold still.  The bar does not narrow which cures are taken: the work
toward it removes mechanisms as the rest of this entry says, and the instability that work
brings is accepted while it runs.  **Why.** loft is not inherently slower than rustc: checked arithmetic, null
handling and the store protocol cost something, and known layouts, a static type for every value
and ordered stores give something back.  Overhead past 3× is therefore a mechanism in loft costing
more than it should.  Removing that mechanism brings every routine using it closer to rustc, not
only the one measured.  The bar is set where the excess is
a symptom, not where loft should end up.

**Revisit when.** Every class median is under 2× on the reference host (tighten the bar), or a
class is shown to carry a cost the contract requires that Rust does not pay — that class then
gets its own recorded bar here, with the cost named.  And when contract-1 stability is reached:
optimisation after it needs a way to reduce its risk beyond running the test suite, which is
not enough then (owner) — not designed yet.  Decided 2026-10-04 —
[record](DESIGN_DECISIONS-history.md#c136--a-routine-over-3-its-rust-twin-is-a-defect-a-class-whose-median-is-over-3-is-a-systemic-one).
**Holds at:** `@C136` — the bar in `bench/portal/outliers.py`; guard
`tests/doc_hygiene.rs::the_outlier_report_reproduces_the_hand_count`; PERFORMANCE.md § What
makes a slow routine a bug.

## C133 — A development build uses the startup cache; LOFT_NO_CACHE=1 turns it off

**Decision.** The whole-program startup cache is on for every build — `cargo run`, `cargo test`
and a binary under `target/` as much as an installed `loft` — and `LOFT_NO_CACHE=1` is the one
switch that turns it off, shown in `loft --help`, STARTUP_CACHE.md, DEBUG.md and
RUNNING_TESTS.md.  **Why.** Every dev run and every test that runs the binary paid the full
stdlib parse, to guard against a stale bundle answering for a changed compiler; both cache keys
fold in the build signature, so a rebuild already invalidates.  What no key sees — a compiler
instrumented without a rebuild, a test measuring a cold parse — is what the switch is for.

**Revisit when.** A warm run is measured answering differently from the cold run it stands in
for, on a dev build.  Decided 2026-09-30 — loft#1762.
**Guard:** `tests/arc_e_program_cache.rs::a_development_build_caches_unless_told_not_to`.
**Catalogue:** STARTUP_CACHE.md § Default-on behaviour and the off switch · `src/cache.rs`
`cache_decision`.

## C138 — Every scalar in a store sits on its natural boundary; the bytecode stays byte-packed

**Decision.** A record's size is rounded up to a multiple of its alignment, and a tuple's
members each sit at the next position their alignment divides, so every field of every record —
standalone, inlined, or the n-th element of a collection — is naturally aligned (`(L-Align)`).
The compiler checks that alignment once, at compile time (`Stores::validate_all_layouts`
reports a misaligned place as a `type layout:` error); nothing re-tests it at run time.  The
store's `read` and `write` claim no alignment (`read_unaligned` / `write_unaligned`): on x86-64
the same single `mov`, and defined at any offset, so a layout defect can never become undefined
behaviour.  Only `addr` / `addr_mut`, which hand out a reference, assert alignment per call, and
they are off every per-element path.  `sizeof(T)` answers the padded size.  A binary file written with `f#write`
keeps the WIRE width — the field widths summed, no padding — so a file's format does not move
with the layout.  The interpreter's bytecode stream stays byte-packed and is read unaligned, and
so do its stack frames, which the frame allocator lays out.
**Why.** A packed record left every field aligned only by accident (an `i64` field at all seven
non-zero remainders), so the store could not hand Rust a reference into itself: a native `&`
link panicked or was undefined behaviour (loft#1481).  Aligned data is what Rust's pointer rules,
C structs and the C boundary (@C108) assume.  The check belongs where the offsets are made, not
on the access: a per-access test re-asks a fact the layout settled, and on the store's hottest
path it cost 11–13 % on native keyed and vector-build routines.  The cost falls only on collections of small records
and on inlined records: a standalone record is claimed in whole 8-byte words anyway.  The
bytecode is the other way round: one cursor decodes it in order, its operands are never
referenced, and a smaller stream stays in cache — CPython and Lua use fixed instruction units,
the JVM, CIL and Wasm decode packed byte streams, and none of them pads an operand to its
alignment.

**Revisit when.** A program's memory is measured to be dominated by the padding in a collection
of small records — the remedy then is an opt-in packed collection kind, not packed records
everywhere; or a target that faults on an unaligned load runs the interpreter.  Decided
2026-10-06 — [record](DESIGN_DECISIONS-history.md#c138--every-scalar-in-a-store-sits-on-its-natural-boundary-the-bytecode-stays-byte-packed).
**Holds at:** `@C138` — `calc::calculate_positions` (the size rounding), `Stores::validate_all_layouts`
(the compile-time check), `data::element_storage_offsets` (the restated tuple view);
the rule `(L-Align)` in [formal/layout.md](formal/layout.md); guards `tests/layout_alignment.rs`,
`loft-suite/rules/layout/L-Tuple/a-stored-tuple-is-a-record-packed-like-a-struct-keeping-its-written-positions.loft` and the unit test
`validate_all_layouts_reports_a_misaligned_field`.
**Catalogue:** `formal/layout.md` `(L-Struct)` `(L-Tuple)` `(L-Ref)` `(L-Sound)` · LOFT_DATA.md
§ Sizeof

## C144 — A nullable value record carries a presence word; an absent one holds its fields' nulls

**Decision.** On `--native`, a `-> S?` of a record `(R-ValueRecord)` admits returns the tuple of
`S`'s fields followed by one `bool`, the PRESENCE word: `(f₁, …, fₙ, present)`.  An absent tuple
holds every field's null (`i64::MIN`, `NAN`, `false`) and `false`.  A field read is the same tuple
index as on the dense tuple; a presence test reads the last element.  The dense and the nullable
layout are two keys, so no site is handed the other's tuple.
**Why.** `(N-Road)`: the `?` is a marker over τ's storage and must not select the slower road.
A tuple has no spare bit for absence, and a field's own null cannot stand for it, because a
present record may hold null fields.  Filling an absent tuple with field nulls makes every field
read answer exactly what a read off the null record answers, with no test of its own.
**Revisit when.** A record whose heap field is a view leaf must be nullable too — its absence is
a REPORTED null, which this tuple does not spell — or the interpreter's IR value record
(@PLN180) takes the nullable road and needs a presence spelling of its own.  Decided 2026-10-09
(loft#1952) — [record](DESIGN_DECISIONS-history.md#c144--a-nullable-value-record-carries-a-presence-word-an-absent-one-holds-its-fields-nulls).
**Holds at:** `@C144` — `ValueTuple::absent` / `presence` and `NULLABLE_LAYOUT`
(`src/opt/value_records/layout.rs`), `ref_ops::PresenceEmitter`, `formal/rewrites.md` `(R-ValueRecord)`
nullable clause, guard `tests/scripts/a-nullable-record-returns-its-fields-in-registers.loft`.
**Catalogue:** `formal/types.md` `(N-Road)` · NATIVE_SWITCHES.md `LOFT_NO_NULLABLE_VALUE_RECORD`.

## C153 — What the interpreter can use lives in `opt`, a compiled target's decisions in `lower`; a backend only spells

**Decision.** Code that analyses or rewrites the IR is placed by who can use it.  An analysis or
a rewrite the interpreter can use, and every analysis more than one backend asks, lives in `opt`,
the layer below the interpreter and every compiled target.  A decision only a compiled target
makes (which records travel as values, which loops hoist a vector header, which walks stream)
lives in `lower`, as data.  A backend (`c`) holds only how those decisions are
spelled.  The interpreter and the compiled targets are siblings: neither names the other.
**Why.** A compiled target must share the decisions without reaching into another writer, and
every optimisation the interpreter can use must still reach it.  An analysis kept inside one writer is either copied by the next writer or pulls the next
writer into the first.
**Revisit when.** A compiled target needs an analysis whose answer differs per target in a way
data cannot carry; or the split costs measured speed at a boundary that an opt-in `#inline`
cannot win back.  Decided 2026-10-23 (@PLN200) — [record](DESIGN_DECISIONS-history.md#c153--what-the-interpreter-can-use-lives-in-opt-a-compiled-targets-decisions-in-lower-a-backend-only-spells).
**Holds at:** `@C153` — `scripts/crate_layers.py` (`LAYERS`, `SIBLINGS`, `BUDGET`),
`src/opt/mod.rs`, `src/interp.rs` (the interpreter's one entry),
[CODEGEN_METHOD.md § Where an analysis lives](CODEGEN_METHOD.md#where-an-analysis-lives),
[INTERMEDIATE.md § The interpreter's contract](INTERMEDIATE.md#the-interpreters-contract);
guard `tests/extraction_hygiene.rs` `library_modules_keep_their_layers`.
**Catalogue:** @I64 (the bytecode compiler, whose analyses `opt` holds).

## C158 — A library declares no C compile or link flags; its C reaches the system by `dlopen`

**Decision.** A package's `[c]` section names its shim sources and the C libraries it binds
(`shim`, `libs`, `optional-libs`); it carries no `cflags`, `ldflags` or per-platform section.
A shim compiles with loft's fixed flags (`c_shim.rs`), configures itself with `#if` on the
platform macros, includes its vendored code by a path relative to the source, and opens a
system library at run time with `dlopen` rather than linking it.
**Why.** Surveyed 2026-10-29: no published package needs a flag.  The seven that ship a shim
(crypto with 49 vendored BearSSL and Monocypher files, random, regex, audio, input, screen,
imaging) all build on the fixed flags — `screen` reaches X11 through `dlopen`, so it builds
wherever a C compiler exists and fails only when its first function is called.  None of the 46
registry packages declares `[c] libs` or `optional-libs`, and the Rust-crate libraries (graphics,
server, ssh, web) state their system libraries in `[native] runtime-libs`.  A flags mechanism
would have no consumer to be designed against.
**Revisit when.** A library must link a system library it cannot `dlopen` — a macOS framework,
a static-only vendor archive, a header found only through `pkg-config`.  The shape priced then:
`[c] cflags` applied to that package's shim sources alone (in the shim's cache key), `[c] ldflags`
appended to the final link on lines of their own (not `/* link: */`, whose inputs are files),
and `[c.<os>]` sections adding to the base.  Decided 2026-10-29.
**Holds at:** `@C158` — `src/manifest.rs` (the `[c]` keys), `src/c_shim.rs` (the fixed flags).


## C164 — An app carries the files its program names, by one rule on every target

**Decision.** A build that packs a program's files with it — the ESP app (`--native-esp`), the
C page (`--native-c --html` with no `[[embed]]`) and the Android app (`--native-c
--native-android`) — packs the ones the program names, or the ones `--assets a,b` lists
instead.  "Named" is `app_files::named_assets`: a path the program writes as a constant, a path
written in a file already packed, or a directory and an extension the program writes as
constants of their own (`"{dir}/levels/{name}.json"`).  The constants are those the program and
its libraries write, in a statement or in a constant table (`app_files::program_texts`): a
string of the runtime names no file, nor does
the source name that a log line, an `assert` or a fault carries.  `loft.toml`, `loft.lock` and a
loft source go in only where the program itself names them, never because a packed file does.  A
file the `[android]` table signs with (its `keystore`, a `file:` password) is never packed, and
`--assets` or an `[[embed]]` that names one is refused: what is packed can be read by everyone
who has the app or the page.  Each file keeps its path relative to the
program, so a relative path finds on the device what it found on the PC.  A path that would
leave the program's directory is refused.  `app_files::carried_files` is the rule's one home;
each target only stores what it returns, and writes a report of what went in and why.
**Why.** A program written once should find the same files on every target it is built for:
three rules would make a file present on the page and missing on the phone.  A list in
`loft.toml` was weighed for Android and set aside, because the device and the page already
needed none, and the report answers what a list would have made explicit.
**Revisit when.** A program needs a file it names nowhere (a path read from user input, a file
chosen by a library at run time): `--assets` serves it today, and a shared manifest key for all
three targets would be the next step, never one per target.  A `#cwd` program resolves its paths
against the working directory, which an app does not have; its files are not packed.  Decided
2026-11-15.
**Holds at:** `@C164` — `src/app_files.rs` (`carried_files`), `src/esp_app.rs`,
`src/main.rs` (the page), `src/android.rs` (`app_assets`, and its tests), the loft half
`selfhost/src/lil_app_files.loft` (`selfhost/tests/android_test.loft`, `esp_test.loft`),
`tests/html_embed.rs` (the page);
`tests/android/b3_text/` (an app that lists nothing and opens its font and image).
## C165 — A shim includes a declared dependency's header by the dependency's name

**Decision.** A package's shim may write `#include "<dependency>/<header>.h"` for a package
its `loft.toml` declares as a dependency.  loft puts that dependency's headers — the `*.h`
files beside the dependency's own `[c] shim` sources — under the dependency's name in the
directory every shim compile already searches (`loft_width.h`'s).  The headers are those of the
copy the program resolved, they join the shim's cache key, and the startup cache carries them
for a compile after a warm start.  A package still declares no flags (@C158): the dependency
list is the declaration.
**Why.** A library that exposes a C interface to its dependants — a table of functions a
backend fills in, a struct both sides lay out — needs both sides to compile against one header.
A path relative to the including source reaches it only while the two packages sit side by
side under their plain names; installed, a package's directory is `<name>-<version>`, and the
version is not known when the C is written.  The alternative, a copy of the header in each
dependant, is one rule in N places, and a stale copy calls through a table of another shape
without a word.
**Bounds.** Only a declared dependency's headers, only the directory of its shim sources (not
below it), only `.h` files.  A shim that names none builds as before, to the same artefact.  A
dependency that did not load is an error naming it.  At install time such a shim is not
pre-built: which copy of the dependency a program loads is that program's resolution.
**Revisit when.** A dependency's public headers need a directory apart from its sources, or a
header must reach a dependant of a dependant.  Decided 2026-11-15.
**Holds at:** `@C165` — `src/c_shim.rs` (`declare_dep_headers`, `put_dep_headers`, the cache
key), `src/parser/packages.rs` (which dependencies a shim waits for), `src/startup_cache.rs`
(the `chdr` lines), `src/esp_app.rs`, `scripts/thirdparty.py` (the publish gate builds a shim
with its dependencies' headers staged the same way, and names the cure for a path out of the
package); guard `a_backend_finds_the_layers_header_wherever_the_two_are_installed`
(`tests/c_emit.rs`).

## C166 — A published library's range stays in the API line of its floor

**Decision.** A version range declared by a published release — a dependency of a package
from the registry, or the project's own ranges when the project is itself a published release
(a library tested from the registry cache, as registry validation tests it) — resolves to the
newest release that satisfies it and does not declare a break past its floor: no release whose
`api_compatible_with` is above the range's lower bound (`>=0.9.0`, `^0.9` and `~0.9` alike
name 0.9.0).  A range the project declares for itself, or for a package it pulls in
transitively, and a lock pin, resolve as before: the newest that satisfies.  Where no release
is left in the line, the range resolves to the newest that satisfies, so the rule moves which
release a range lands on and never refuses one that resolved.
**Why.** A library compiled against its floor; a release that declared a break past it is not
what it asked for.  381 of the 382 dependency ranges published libraries declare are open
floors, so without the rule every library release that breaks its API broke every library that
depended on it: audio_bus 0.1.3, input 0.2.6 and stage 0.18.10 resolved graphics 0.12.1 and
failed, and on graphics 0.9.12, the newest in their line, they pass.  The contract keeps a
working library working; a dependant keeps working only if it keeps getting what it was built
against.
**Bounds.** The line is read from `api_compatible_with`; a release that declares none is in
every line, as `find_compatible_version` already treats it.  A release from before the
contract boundary can sit in a line yet no longer build on this loft (a language change since
— drawing 0.4.3 gets imaging 0.3.3, which today's field-visibility rule refuses); the contract
forbids that from the boundary on.
**Revisit when.** A library needs to follow a dependency across its breaks automatically: it
then declares a range that names the new line.  Decided 2026-11-16 (owner).
**Holds at:** `@C166` — `src/registry_index.rs` (`api_line_floor`, `find_in_api_line`,
`is_published_release_dir`, `newest_cached_loadable_in_line`), `src/install.rs`
(`resolve_declared`), `src/parser/packages.rs` (`library_api_line`, the cache lookups); guards
`a_library_dependency_stays_in_its_floors_api_line`, `a_projects_own_range_takes_the_newest`,
`a_project_declaring_the_dependency_chooses_for_the_tree`,
`a_floor_with_no_release_in_its_line_takes_the_newest`,
`the_top_package_keeps_the_line_its_caller_found` (`src/install.rs`) and
`a_ranges_api_line_floor_is_its_lower_bound` (`src/registry_index.rs`).


## C167 — A `security_critical` advisory refuses the package release it names

**Decision.** When the signed advisory feed names a package release, installing it and building
or running a program that loads it follow one verdict (`registry_advisories::assess`):
`security_critical` refuses — the install stops before fetching, a build is a compile error —
naming the advisory and the fixed release, unless `LOFT_SECURITY_OVERRIDE` lists the advisory
id; `security_high` warns, and refuses under `LOFT_STRICT_SECURITY=1`; `security_low`, `bug` and
`deprecated` print one line.  Only a verified feed counts; the install refreshes the cached feed
when it is stale, and a build or run reads the cache and never fetches.  A build that ships
(`--ship`) is the exception: it refreshes a stale cache first, on a machine that holds a
registry package and at most once an hour, always parses its sources, and keys its cached
binary on the feed, so an unchanged program is held against the advisories known at the time.
**Why.** A security hole or a hardware failure in a release must stop a project that pins it,
which the `deprecated` field (held for a pin) does not.  The advisory channel was built for this —
affected ranges, the fixed release, a severity, its own signature and a 24-hour refresh — and
refused only for the loft binary itself: a package's critical advisory printed a block and the
program went on.  A shipped build is the copy that leaves the machine and is not rebuilt when
an advisory lands, and its author may not have installed anything since.  Refusing by default with an audited override keeps what the earlier warn-by-
default was for — running a vulnerable release while porting off it — and writes the choice down
where it is made.
**Revisit when.** An advisory needs a tier between warning and refusal (a release that may run
but not be newly installed), or a project needs a standing exception kept in its manifest
rather than the environment.  Decided 2026-11-16 (owner).
**Holds at:** `@C167` — `src/registry_advisories.rs` (`assess`, `assess_with`,
`verified_cached_feed`, `refresh_cached_feed`), `src/main.rs` (the `--ship` refresh, the
cache key and the cold parse), `src/install.rs` (`install_resolved`), `src/parser/packages.rs`
(`check_advisory`); guards `an_advisory_refuses_or_warns_by_its_severity`,
`security_high_refuses_only_when_strict` (`src/registry_advisories.rs`) and
`a_security_critical_advisory_refuses_the_install`,
`a_security_critical_advisory_refuses_the_load` and
`a_shipped_build_asks_for_the_advisory_feed` (`tests/registry_e2e.rs`).

## C169 — A C unit carries its whole runtime; no build compiles the runtime apart

**Decision.** Every C unit loft writes — a semantics build and a shipped one alike — starts with
the whole C runtime and compiles alone, with one compiler call.  No tier compiles the runtime
once into a cached object and links it in.  **Except the opt-in split build** (`LOFT_C_UNITS`,
@PLN229 B1): there every unit carries the HOT runtime — its types, its macros and its
inline-hinted helpers — and the cold runtime, the plain `static` functions, is one unit of its
own (`units::split_runtime`).  The line between the two is the one the writers already draw:
the inline hint.  A one-unit build, semantics or shipped, is as above.
**Why.** One unit has one failure mode: the C compiler's.  A runtime object apart adds a cache
keyed by compiler and flags, a second link step, and a line between what stays inline in the
unit and what moves out — a line every rewrite that expects a helper inlined would have to
respect.  What it would buy is compile time on MSVC alone, where the runtime costs a small
program under a second of `cl /O1` — about two minutes of a nightly sweep shard; gcc and clang
drop the unused runtime at no cost.  The cost that did take programs past the compile limit, one
huge function, is closed by `(R-CSplit)`.
**Revisit when.** The runtime's share of a compiler's time on a small program passes the
program's own on a compiler a PR gate runs, or a sweep shard nears its limit with no function
over the split budget.  Reopened by the owner for one change: the hot
runtime becomes a header that the units of a build share (loft#3597).  This entry changes with the code
that does it; until then it holds as written.  Decided 2026-11-19 — [record](DESIGN_DECISIONS-history.md#c169--a-c-unit-carries-its-whole-runtime-no-build-compiles-the-runtime-apart).
**Holds at:** `@C169` — `src/c/mod.rs` (`RUNTIME`, written at the head of every unit);
`src/c/units.rs` (`split_runtime`, the split build's exception; guard
`the_cold_runtime_is_one_unit_and_the_hot_part_stays_in_every_unit`);
[C_BACKEND.md](C_BACKEND.md) § Large functions are split into parts; guard
`a_unit_carries_its_runtime_and_compiles_alone` (`tests/c_split.rs`).

## C170 — A backend stays only while it is semantically equal to the others

**Decision.** Every backend answers every program the same.  When keeping a backend would need
a choice between that equality and the backend — a language change it cannot carry without
rewriting what it emits — the backend retires; the language does not bend to it, and no
deviation is recorded for it.  Applied to the rustc writer, which is retired (@PLN225), and with
it every rewrite only that writer applied: `--native-rust` and `LOFT_NATIVE_BACKEND=rust` are
refused with a message naming `--native`, and a library's native part is a C `[c] shim`.  The
two backends are the interpreter and the C.  Libraries stay compiled, through the C backend.
The `#rust "…"` templates in `default/*.loft` stay: they are the interpreter's operator source
(`src/create.rs` generates `src/fill.rs`) and mark a primitive `src/native.rs` registers.
**Why.** Two backends that disagree make every answer conditional on the build, and a recorded
deviation is a promise nobody keeps.  The rustc writer held an owned text as a `String`, which
has no spelling for an absent text other than a content; making a null text an identity
(security #61) would mean converting every text operation it emits, for a backend the C backend
already replaces on every target.
**Revisit when.** A backend is needed for a target no other backend reaches, and keeping it equal
costs less than reaching that target another way.  Decided 2026-11-21 — [record](DESIGN_DECISIONS-history.md#c170--a-backend-stays-only-while-it-is-semantically-equal-to-the-others).
**Holds at:** `@C170` — the refusal of `--native-rust`, `--show-rust` and
`LOFT_NATIVE_BACKEND=rust` in `src/main.rs`; the CI legs that compile every `--native` test
through the C (`.github/workflows/ci.yml`); [plans/225-retire-rustc-writer/](plans/225-retire-rustc-writer/README.md),
which removed the writer; guard
`tests/c_emit.rs::a_scalar_program_written_as_c_answers_what_the_interpreter_answers` (both
backends held to hand-computed values).

## C172 — A debug session answers only whoever holds its run's token

**Decision.** Every debug channel that listens on a port — `loft debug --serve`'s page and
socket, a game's control listener and agent commands on its game port, on the interpreter and
the C build alike — answers only a client whose opening request names the run's token as
`?t=<token>` in its URL.  The token is 128 bits from the operating system's random source,
drawn once per process; it is printed on the line that gives the port, and handed to a process
the session starts (`--serve`'s game, a swapped-in build) in `LOFT_DEBUG_TOKEN`.  No random
source, no channel.  Channels over standard input and output (`--rpc`, the DAP adapter) need no
token, and a wasm build opens no listener.
**Why.** A loopback port is reachable by every account on the machine, and these channels
evaluate code and edit frames with the user's rights; the address and the `Origin` check say
nothing about which account connects.  One mechanism holds on every OS and in every client a
browser can be: a URL is the one part of a WebSocket request a page can set.  A token kept in a
file only its owner can read was set aside: the permission that makes it private differs per
operating system, and a browser page has no file to read.
**Revisit when.** A client cannot be handed the token on the launcher's output or in the
environment, or a channel moves off loopback.  Decided 2026-11-25 (owner).
**Holds at:** `@C172` — `src/debug_token.rs`, `src/serve.rs` (`run_serve`, `serve_connection`),
`src/engine_host.rs` (`ws_upgrade`, `bind_ctl_listener`, `handle_debug_control`, `listen_impl`,
`swap_successor`), `src/repl.rs` (`launch_game`), `src/c/loft_engine.h`
(`loft_eh_debug_token`, `loft_eh_admits`, `loft_eh_ws_upgrade`); [DEBUG_CHANNELS.md](DEBUG_CHANNELS.md);
guards `an_agent_command_on_the_game_port_needs_the_runs_token`,
`s5_client_swap_under_running_world`, `s5_c_client_swap_under_running_world`
(`tests/engine_host_kernel.rs`) and `serve_refuses_another_sites_page` (`tests/serve.rs`).

## C173 — A library loads from what the run says, then what the project declares, then what lies in a directory

**Decision.** A `use` takes the first copy in this order: the importing package's own name;
a `--lib` directory of the command line; a `{ path = … }` dependency, a module beside the
importing file, the lock's pin; and only for a name nothing pins, the implicit places — a
`lib/` or a same-named file in the working directory or beside the script, sibling packages,
`LOFT_LIB`, `~/.loft/lib`, the registry.  A `--lib` copy that replaces a pinned or declared
library says so (`advice[lib-flag-override]`); it never rebinds a module beside the importing
file.  `loft develop <name>` turns a library the project uses into an editable copy declared
as a path dependency, and `--done` restores the declaration it replaced.
**Why.** A pin is how a user says a library must not change, and before this a file that
merely lay in the directory a program was run from replaced it in silence — including a
directory someone else supplied.  The opposite need holds as firmly: whoever hits a bug in a
library must always be able to debug and fix it, and `--lib` lost to a project `lib/`
without a word (`lib-flag-outranked` only reported it).  Ranking the explicit over the
declared over the implicit answers both with one rule: the restriction applies only where
the user pinned, and the override is one word on the command line or one command in the
project.
**Revisit when.** A user who does not pin needs the same protection without a lock, or a
library must be overridden in a way neither `--lib` nor a path dependency can say.
Decided 2026-11-25 (owner).
**Holds at:** `@C173` — `src/parser/packages.rs` (`lib_path`, `probe_flag_lib_dirs`,
`lib_flag_overrides`, `locked_dep_root`), `src/parser/imports.rs` (`trigger_map`,
`flag_dep_root`), the `--lib` plumbing in `src/main.rs`, `src/native_artifact.rs`,
`src/test_runner.rs` and `src/repl.rs`, and `src/develop.rs`; [PACKAGES.md § Resolution
order](PACKAGES.md#resolution-order) and § Developing a library you use; guards
`tests/lib_flag_override.rs` and `tests/loft_develop.rs`.

## C178 — Every loader walks what it loads, so no access tests a length; a write tests a lock only where a lock set at run time can reach it

**Decision.** Every loader runs `@FR-S-Sound`'s walk on what it binds before anything reads it —
`store_load` (the one local loader: `store_load_untrusted` is removed), both URL loaders, and the lazy and paged loaders for each
record they bring in — and refuses an image that fails.  So no vector's length ever claims more
than its record holds, and an access through a held header is held to the length alone
(`@FR-R-Header` THE ROOM); the room check is gone from every program.  A constant and data the
program does not own are never written (refused when the program is built; a constant handed to
a writing parameter is a copy), so a write through a held header tests the lock only where its
store can be one a `#lock = true` reaches (`@FR-H-WriteLocked-Static`).  An element write at a
counter proven in `[0, len)` is the proven write (`@FR-R-Base`'s counter clause).  Nothing is
decided per program: no line elsewhere in a program changes the code a loop is written with.
**Why.** The checks guarded only bytes loaded without the walk and stores locked at run time,
yet every access in every program paid for them.  Paying instead at the load — once, in
proportion to the data, by the code that loads — keeps the program itself quick: a program
feels quick by its loops, not by its loads.  A switch over the whole program (one `store_load`
anywhere making every loop slower) was proposed and rejected for exactly that.
**Risk.** The every-load walk is the whole argument for the room.  A way for bytes from outside
to enter a store without the walk — a new loader, a mapped file, a native library's bytes —
lets a length that lies reach code that trusts it: reads and writes outside the store's memory,
a crash or a silent overwrite rather than a wrong value.  Each such entry point runs the walk
before anything reads what it bound, and its guard loads a changed image and expects the
refusal.  On the lock side, a new way for a store to become read-only at run time joins
`#lock`, or a refused write becomes a silent successful one.
**Revisit when.** A source of outside bytes cannot be walked before it is read.  The walk's
cost at load is open work: the owner's bound is a load up to 20 % slower, which a large image
does not meet yet (the record has the numbers), accepted for now while the walk is made cheaper.
Decided 2026-12-02 (owner) — [record](DESIGN_DECISIONS-history.md#c178--every-loader-walks-what-it-loads-so-no-access-tests-a-length-a-write-tests-a-lock-only-where-a-lock-set-at-run-time-can-reach-it).
**Holds at:** `@C178` — [structures.md](formal/structures.md) `(S-Sound)` (the walk at every
load, and the risk), [rewrites.md](formal/rewrites.md) `(R-Header)` THE ROOM and `(R-Base)`'s
counter clause, [heap.md](formal/heap.md) `(H-WriteLocked-Static)`; guard
`tests/store_image_sound.rs` (a changed image refused by `store_load` on every backend).  Built:
every loader walks, `store_load_untrusted` is gone; a held header carries no room and no access
tests one (`src/c/loft_rt.h` `LOFT_VH_LEN`); an element write at a range counter inside its
held vector takes no index test (`loft_vh_put_*`).  Not built yet: every write through a held
header still tests the lock.  Owed: the lock test only on writes into a store a `#lock` can
reach — decided per store, never by a construct elsewhere in the program — a `#lock`ed store's
write still refused, a guard that every loader the standard library defines walks, and a
cheaper walk.

## C179 — `#lock` is removed: a value is made read-only by `const`, refused when the program is built

**Decision.** `x#lock = …` and `x#lock` are removed from the language; writing either is an error
that names the cure — declare the value `const`.  A value is read-only only by construction: a
`const` binding or parameter, a constant, a mapped file or a foreign buffer, a `par` worker's
copy of its parent's data; and every write into one is refused when the program is built (the
constant-write refusal, `@FR-Const-Foreign`, the `par` worker refusal through every call).  The
one store still made read-only at run time is a value `expose` pins for a host (@PLN105); not
writing it until `release` is the program's contract, as a driver's is not to write a device
mid-transfer.  The run-time lock test on writes is then a defect check, not a feature: a release
C build carries none, and the interpreter and the C verify build (`LOFT_VERIFY`) keep it.
**Why.** A lock set at run time made every write in every program pay a test (21 % on
`record_update`), and the only way to make that test local — a lock decided per store — needs
whole-program reach, which a far `#lock` would turn into a slow loop elsewhere.  `const` gives
the same protection with none of the cost, and earlier: the write is refused before the
program runs, wherever it would have happened.  No program, library or game used `#lock`.
**Risk.** A new way for a store to become read-only at run time would meet writes that are no
longer tested.  A release build that writes an exposed value — a field, or a push, insert, clear
or text append that may move its bytes — hands the host stale or changed data, unreported; the
interpreter and the verify build report it (tests/locked_writes.rs, one cell per kind), and the
build warns at each such write a function makes itself (`exposed-write`), so a library that
misuses `expose` hears it from its own build.  Each read-only source is listed here, and its refusal is a build-time guard
(tests/locked_writes.rs, tests/constant_writes.rs, the `par` worker cells); the verify build's
assertion catches a write the compiler let through.
Records: C178 (the cost this removes), (H-WriteLocked); (R-NoLocks), retired.

## C214 — A package is refused, to its own author, for a name its `loft.toml` may not hold

**Decision.** Every section and name a `loft.toml` may hold stands in one list,
`index/manifest_names.tsv`, with the loft it came with.  A name that is not on it is an error
(`unknown-manifest-name`), and so is a dependency without a `path` that neither this machine nor
the registry's index knows (`unknown-dependency`).  A name that changes how a package is built or
run also asks that the package's `loft` floor reach the loft it came with
(`manifest-name-above-floor`); a name that only describes the package (`width32`,
`description`) does not.  Only the package the program lies in is judged.
**Why.** A mistyped name was read as if it were not there: `[c] shims` was passed over without a
word.  Two readers with a list each had already parted: one asked for `optional_libs`.  The
author can cure it on the spot; a program that uses the package cannot, and a release that is out
cannot be changed, so neither hears of it.
**Risk.** A name a reader starts to use without a line in the list is refused to every author.
`scripts/manifest_names.py check` holds the readers in Rust, in loft and in our scripts against
the list, both ways.  The index is read as it lies on the machine and never fetched for this, so a
package published since the last fetch is unknown until the next one, and a program that ran is
served from its start-up cache: an index that comes later is asked when the program or its
manifest changes.
Guards: `selfhost/tests/manifest_judge_test.loft`, whose cases the Rust twin answers too;
`tests/manifest_names.rs`.

## C197 — `file_map` trusts other programs not to change the file while its vector lives

**Decision.** `file_map` keeps the file mapped, on every platform, with no check and no copy.
It assumes that no other program changes the file while the vector lives.  When one does, a
rewrite in place shows through: the `const` vector's bytes change.  A read past the end of a
file another program shortened ends the program with a bus error (`SIGBUS`), and both
backends' crash reports name that cause.  A program that reads a file other programs may
change uses `read_bytes`, which copies.
**Why.** Every cure depends on the platform and needs its own testing there.  A length check
on every read costs about 260 times a mapped read and still races the shortening.  A fault
handler that maps zeros turns the crash into a silent wrong answer.  `MAP_POPULATE` and private
pages the program has written do not survive the shortening.  Linux refuses `F_SEAL_SHRINK`
on a regular file.  A Linux read lease works only on a file the program owns and has no
macOS counterpart.  Like every mmap, `file_map` states the trust instead: Rust's
`memmap2` marks its mapping `unsafe` for the same reason.
**Risk.** A program that maps a file another program writes reads changed bytes without a
diagnostic, or ends with a bus error.  STDLIB_FILES.md and `file_map`'s own documentation
state the trust.  tests/native.rs `a_read_past_a_shortened_mapped_file_names_its_cause` checks
the crash report on both backends.  A robust `file_map` that survives other writers is a
separate change, tested platform by platform.
Records: C179 (a mapped file is one of the read-only sources).

## C222 — `self-update` follows the kind of loft that runs; a version by name is the user's choice

**Decision.** A version whose last part is a day of eight digits is a daily build.  Without a version, `loft self-update`
moves a release to the newest release only, and a daily build to the newest of the newest daily build and the newest
release, upwards only.  With a version it installs exactly that one, also an older one and also of the other kind; an
advisory against it is told first.  A release comes from the signed index.  A daily build comes from the page of its own
version, checked against the checksum on that page, and the command says that no signature vouches for it.
**Why.** Whoever installed a daily build asked for the code of `main`, and whoever installed a release did not.  The
index chooses upwards only, so that a registry rolled back cannot walk a user onto a flagged release; a user who names a
version has chosen it.  The files on the page of a version never change, where those of `daily` may be replaced while they
are fetched.
**Risk.** The checksum of a daily build stands beside the build itself: it finds a broken download and not a page that
somebody took over.
**Revisit when** daily builds get a signature.
Decided 2026-12-31 (loft#3663).
