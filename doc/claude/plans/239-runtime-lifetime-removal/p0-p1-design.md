<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P0, P1, P1c — the design of the first three phases

Read from the code at `680a3c7028`; every `file:line fn` was read, and a claim marked
"(unverified)" was not.  Each step names its comparison and what goes red when it is wrong.

The comparisons every step reuses, all from outside the compiler (old binary against new):

- **C-dec**: the emitted-decider census of P0 S2, run with both binaries, then `--against`.
- **C-ir**: `scripts/introspect_diff.sh OLD NEW` (IR and bytecode), and again with `--c`.
- **C-run**: the suite with `--mode both-c`, under `LOFT_STRICT_STORES=1` and the leak gate.
- **C-own**: `scripts/own_sweep.py` on the step's chapters: CLEAN or CAUGHT, no MISS.
- **C-fal**: `make falsify GUARD=<cell>` on the cell holding the case the step removes.

## P0 — the complete register and the emitted-decider census

**Goal:** every known decider has a row and a pattern, and a census counts what each program emits.

### Current code

- `scripts/runtime_lifetime.py:33 MECHANISMS` holds M1–M11 and M13.  It has no M14 or M15
  row, though `RUNTIME_LIFETIME.md` lists both.
- M3's pattern already matches `"OpReleaseRecIfDistinct"`; M11's already matches
  `"OpFreeRefOrHandUp"` and `"OpFreeRefUnlessEntry"`.  The register's prose does not name
  them as M3 siblings.
- The interpreter's writer adds guarded frees with no IR node, at
  `src/state/codegen.rs:2840/2844 generate_set_inner`, `:3598/3600 free_stashed`,
  `:4246 release_caller_hidden_arg`, `:4625/4642 generate_call` and `:6565 set_var`.  M3's
  pattern counts them, because each one spells `add_op("OpFreeRefIfDistinct", …)`.
- The C writer's twin, `src/c/body.rs:6998/7013 link_rebind`, spells `loft_free_displaced`.
  No pattern matches it.  Nor does one match `loft_free_var_distinct`, the C spelling of
  `OpFreeRefIfDistinct` (`src/c/body.rs:11401 free_operator`).
- M13 matches only `loft_slice_give|loft_park_put`.  The other D4 caches are
  `loft_wpark_take`/`loft_wpark_put` (`src/c/loft_text.h:267/279`, emitted at
  `src/c/body.rs:1546/1552/1586`) and `loft_tp_take`/`loft_tp_give` (`src/c/loft_text.h:60/70`).
- M14: `loft_hash_owns_entries` (`src/c/loft_hash.h:1579`), read by `loft_h_release_removed`
  (`:1625`); the Rust twin is `hash::owns_entries` (`src/hash.rs:372`), read by
  `Stores::hash_owns_entries` (`src/database/search.rs:1006`) and in `src/database/allocation.rs`.
- M15: `Store::note_referenced` (`src/store.rs:2774`) and its field `referenced` (`:676`).
- `loft introspect` (`src/introspect.rs:441 emit_bytecode`) prints, per function, the IR
  (`Data::show_code`) and the bytecode (`compile.rs` `show_code`).  By default it lists only
  user `n_`/`t_` functions and leaves out `n___lambda_*` bodies; `--all-fns` includes them,
  and the stdlib too.
- In C, `OpDistinctStore` has no named helper.  It is written inline as
  `(a.store_nr != b.store_nr)` (`src/c/body.rs:11930`), the same text as other store tests.

### Steps

**S1 — the register rows and patterns (XS). DONE.**  Measured: M3 136 → 153 sites, M13 4 → 26,
M14 11, M15 23; every site listed below is matched.  Add M14 (`loft_hash_owns_entries|
hash::owns_entries|hash_owns_entries`) and M15 (`note_referenced`) to `MECHANISMS`.  Widen M3
with `loft_free_var_distinct|loft_free_displaced|loft_release_rec_if_distinct`.  Widen M13
with `loft_wpark_(take|put)|loft_tp_(take|give)|loft_slice_take|loft_park_take`.  In
`RUNTIME_LIFETIME.md`, name the M3 siblings and the writers' synthesized frees in the M3 and
M11 rows, and the four caches in the M13 row.  Nothing in the compiler or runtime changes.
*Comparison:* `--sites` for every widened id, read against the sites listed above and in
inventory.md; each widened pattern's count against the old pattern's on the same tree (`--against`
applies one pattern at both refs, so it reads +0 for a widening and cannot go red here).  *Red:* a pattern that
misses a listed site, or matches a line that decides nothing (a comment counts as a site, by
the script's own rule; a recogniser in an optimiser is reported as +0).

**S2 — the emitted-decider census (S). DONE.**  Measured: c1, c3 and e1 read 3, 1 and 0
deciders in the IR and the bytecode.  A closure built as a call argument inside a loop
(`for k in 0..3 { s += apply(fn() { len(v) + k }) }`) reads 0, and 5 (M2 2, M4 3) under
`LOFT_NO_ARGUMENT_CLOSURE_CONFINED=1`.  The C writer's runtime helpers (`loft_*`, copied into
every unit) are one `<runtime>` row, beside `<stdlib>`.  Two IR-to-bytecode gaps, read on the
@PLN239 P4 probes: the bytecode's extra M3 are the writer's synthesized frees
(`src/state/codegen.rs` `set_var`, `generate_set_inner`, …: a whole write through `&` in
`n_reset`), and its extra M2 is the null-out half of an interpreter M3 free (the test after
`FreeRefIfDistinct` that resets the variable, `codegen.rs:4631`), not a decider of its own.
The design as written:  A new mode, `runtime_lifetime.py --emitted --bin
LOFT [--c] [--out TSV]`, runs over `scripts/corpus_files.sh`:

- Interpreter: `loft introspect --all-fns <prog>` with `LOFT_NO_CACHE=1` and
  `LOFT_TIMEOUT=120`, run from the program's directory as `introspect_diff.sh` does.  The
  census splits each function's dump into its IR part and its bytecode part.
- C: `loft --emit-c <out.c> <prog>`, as `introspect_diff.sh --c` runs it.
- A function whose header names a `default/` file goes to one row, `<stdlib>`, counted once
  per census and not once per program.
- Output TSV: `program  backend(ir|bc|c)  function  group  count`.  The groups are
  `M2` (`OpDistinctStore`), `M3` (`OpFreeRefIfDistinct`, `OpReleaseRecIfDistinct`),
  `M3-G8` (`OpFreeRefIfDistinct(x, OpNullRefSentinel())`), `M4` (`OpStoreLive`),
  `M5` (`OpFnRefDetachShared`), `M8` (`n_protect_store_frees`), `M10` (`OpCoroutineRetain`),
  `M11` (`OpFreeRefOrHandUp`, `OpFreeRefUnlessEntry`), and `builds` (a `___clos_N`
  record local's build) as the denominator P1c and P5 read.  For C, the runtime names of S1
  plus `loft_store_live` and `loft_fnref_*`.
- `--against OLD.tsv` prints each group's delta in total and per program, and exits 1 when a
  group the caller did not name with `--falls G` rises.

Each op's bytecode spelling and a null witness's IR text are pinned on c1 first (unverified).
*Comparison:* the census of c1, c3 and e1 (`probes/confine/`) reads 3, 1 and 0 deciders, as
the README's table states.  Then the instrument is checked to be able to fail: a probe with a
closure built as a call ARGUMENT inside a loop reads 0 deciders, and reads more under
`LOFT_NO_ARGUMENT_CLOSURE_CONFINED=1` (`closure_keep.rs:1274`).  *Red:* either reading wrong.
A gap between a group's IR and bytecode counts is read, not assumed: it names a writer site.

**S3 — the C count of `OpDistinctStore` (XS). DONE, as a macro.**  A `loft_distinct_store`
function changed the compiled code: the C split counts `loft_*(` calls as runtime-call sites
(`src/c/split.rs` `call_sites`), so the helper moved some functions over their split threshold
and two gained a split form (42 units differed in `#if LOFT_C_SPLIT_ABOVE`).  The writer
emits `LOFT_DISTINCT_STORE(a, b)`, a `#define` to the old expression, which the split does not
count.  Measured over 3723 programs: IR and bytecode IDENTICAL; every C unit identical after
expanding the macro back (11,137 uses), one unit's two lines carrying redundant parentheses.
The C writer's own identity tests, with no IR node (keep lists of its synthesized frees, and
`@FR-R-Alias`'s versioned loop test, which decides no lifetime), are the census's `M2-w` trend
group.  The design as written:  `src/c/body.rs:11930` writes
`loft_distinct_store(a, b)`, a `static inline` in `src/c/loft_rt.h` with the same body, so
the census can count it.  *Comparison:* C-ir with `--c`: every difference is exactly that
substitution (the diff is empty after one `sed`); IR and bytecode IDENTICAL.  *Red:* any
other difference, or a C compile error in C-run.  (Open question 2.)

**S4 — `introspect_diff.sh --per-fn` (XS).**  For a differing file, the script names each
differing function and says whether it holds a `___clos_` local.  P1c's gate reads this
answer.  *Comparison:* the old and new binary built from one tree reads IDENTICAL.  A binary
with one known emission change in one function (S3's) names exactly the functions that
change.  *Red:* a vacuous IDENTICAL on a known difference.

**S5 — the baseline (XS). DONE** ([inventory.md § What the corpus emits](inventory.md#what-the-corpus-emits--the-p0-baseline)).
Every group the inventory lists as emitted has reach, and none appears that it does not list.
Its gaps found two census faults, fixed before the recorded run: closure builds counted in the
bytecode (a displaced copy has the closure's type; now IR only) and a split C function counted
whole and in parts (now whole only).  The design as written:  Run S2 over the corpus at P0's sha, both backends.  Record
in inventory.md, for each group, the programs that emit it (its reach), and per closure build
the count S2 attributes.  The committed table is a record, not an input: every later phase
measures both binaries fresh.  *Red:* a group with zero reach that inventory.md lists as
emitted, or the reverse.

## P1 — the facts the compiler already has, at IR level, on both backends

**Goal:** a guard whose answer a fact already proves becomes the plain release, or nothing, in
the IR both writers read.

### Current code

- `Parser::callee_buffer_exits` (`src/parser/expressions.rs:3826`) answers `Some(false)` when
  every exit answers the callee's buffer, and `Some(true)` when some exit answers a store the
  caller never owns.  It answers `None` when the callee may not be placed.  Its readers are the
  `(R-Place)` admission (`:3781`), `callee_fills_its_buffer` (`:3816`) and the report
  `contract_report` (`src/parser/contract.rs:44`).  No release reads it.  It has no "never
  answers its buffer" half.
- `StoreFacts::distinct` (`src/opt/push_window.rs:151`) proves two locals' records in
  different stores.  Its readers are analyses only: `apart_calls` (`src/c/body.rs:864`, line
  882) drops releases in a COPY of the statements it inspects, never in the emitted code;
  `src/c/body/deferred.rs:473`, `src/c/body.rs:2554` and `src/opt/apart.rs:701` decide
  copies and hoists.  **No release on either backend is demoted by it today.**  Its inputs
  (`placed`, `hosts`, `adopted` from `opt::ret_adopt`, `assumed`) are opt-layer facts both
  writers can reach (`src/state/codegen.rs:1845 retbuf_adopt`).
- The C demotions are representation facts.  `vr_operator` (`src/c/body/value.rs:129-143`)
  turns `OpFreeRefIfDistinct` into `OpFreeRef` when the witness is a value local or a
  phantom buffer (`vr_storeless`, `:86`), and into nothing when the placeholder is storeless or
  dead (`vr_dead`, `:92`, from `opt::value_records::dead_buffers`).  `tr_operator`
  (`src/c/body/transient.rs:1550-1568`) does the same for transient values.  In the
  interpreter a value local and a dead buffer are real stores.
- M3-G8: `free_unless_null` (`src/parser/match_fields.rs:1414`) spells
  `OpFreeRefIfDistinct(r, OpNullRefSentinel())` because `generate_call`
  (`src/state/codegen.rs:4538-4545`) drops a plain `OpFreeRef` of a `skip_free` local.
  `for_jump` (`src/opt/tail_self.rs:324`, lines 341-346) rewrites `OpFreeRefIfDistinct` and
  `OpFreeRefOrHandUp` to the null-witness form; its `OpFreeRefUnlessEntry` arm becomes
  `OpFreeRefIfDistinct(a, entry)`, a real decider, not G8.
- The runtime: `Stores::free_displaced` (`src/database/allocation.rs:1440`) skips a free when
  the two stores are one, when the placeholder is null, and when the store is
  free-protected (M8, `:1457`).  `Stores::free_named` (`:1733`) skips null (`@FR-H-FreeNull`)
  but does not read the protection.  So a respelled guard also drops an M8 test.
- The test-only injection: `get_free_vars.rs:784-789` emits `OpFreeRefIfDistinct(v, v)` for
  the never-free local `LOFT_OWN_INJECT_FREE_SKIPFREE` names (`inject_free_skipfree`, `:94`),
  read by `tests/ownership_oracle.rs`.
- IR rewrites that both backends read run in `compile::close_program` (`src/compile.rs:47`),
  in order; `opt::tail_self::rewrite_program` is at `:77`.

### Steps

**S1 — M3-G8 as a free of a present value (S). DONE, lowered in the writers.**  A free of
null is a no-op on both runtimes (`@FR-H-FreeNull`; `loft_free_ref` returns on `0xFFFF`), so
`OpFreeRefIfDistinct(v, OpNullRefSentinel())` IS the plain free.  The IR keeps that spelling
as the KEPT free, and both writers lower it to `OpFreeRef` and its reset — the interpreter
before its `skip_free` drop (`generate_call`), C as `loft_free_var` — with no identity or
protection test; `LOFT_NO_KEPT_FREE=1` writes the guarded free.  Not respelled in the IR: the
sub-rule answer `r` is `skip_free` by the parser's own hand, so a plain `OpFreeRef` of it is
dropped by the interpreter's chokepoint, and a marker the drop could read is a new op (a
surface renumbering) or a new variable field (an IR-store schema change) — for 24 sites in 7
cells.  `tail_self`'s placeholder is an owning local; only the sub-rule needs the kept form.
Measured: the bytecode's M3 falls by 24 and C's by 25 (C writes five monomorph instances of
1880's three), nothing rises; IR and bytecode differ in 4 of 3723 files, in exactly the
functions holding a G8 site once code addresses are normalised; the 92 cells of P-Rule,
G-Mono, O-Buffer and R-TailSelf pass on both backends; own_sweep CLEAN on matching (66) and
rewrites (318) and on the three other G8 cells.  The design as written:  `free_unless_null` and `for_jump`'s null
form emit the null test of the value before its own release (allowed by RUNTIME_LIFETIME.md):
`if OpConvBoolFromRef(r) { OpFreeRef(r) }`, with the `skip_free` drop in `generate_call` not
applied to a free the parser marked kept (how the C writer treats it is unverified).  The injection keeps its `(v, v)` spelling and
its own test.  *Comparison:* C-dec: `M3-G8` falls to 0 and nothing else rises; C-ir: every
differing function holds a former G8 site; C-run; C-own on the match and tail-call chapters;
`tests/ownership_oracle.rs` still reports the injected leak.  *Red:* a G8 site whose store
was protected (a leak or a use after free in C-run, from the lost M8 test), or a kept free
the writer still drops (a leak).

**S2 — WITHDRAWN, measured: `StoreFacts::distinct` is no proof for a guard.**  Built as
designed (`opt::known_guards`, after `tail_self`) with a report mode first: 6274 sites over the
corpus (954 programs), most of them a call buffer `__ref_N` against the local the call's result
was bound to (`b`, `x`, `m`, …).  With the rewrite on, the language suite fails 268 runs that
pass without it (134 cells × both backends; none the other way), in O-Buffer, O-Move,
O-Witness, F-Ret and H-Free: double frees (`164-adopt-buffer-reuse` r15/r16/r19/r20).  The
premise is false — a local bound from a call has no dependency on the buffer the callee may
have handed back, so `fresh` calls it a store of its own; that question is R3 and needs the
callee's summary.  The sound remainder — both chain ends written only by a mint or a null,
never by a call, a raw slot write or as an argument — is about 70 sites (0.5 % of the IR's
M3), not worth a pass of its own: it goes with P4, whose callee summaries decide every such
guard.  The pass was not kept.  The design as written:  A new IR rewrite,
`opt::known_guards::rewrite_program`, runs in `close_program` after `tail_self`.  It builds
`StoreFacts` per function from the opt-layer inputs and rewrites
`OpFreeRefIfDistinct(a, w)` to `OpFreeRef(a)` where `distinct(a, w)` holds.  *Comparison:*
C-dec: `M3` falls by the rewritten count, on both `ir` and `c`; C-ir: every differing
function contains a rewritten site; C-run; C-own over all chapters; C-fal on a cell where
`a` and `w` are one store (an adoption), checked to FAIL on a build that demotes every guard.
*Red:* a wrong proof frees a store the witness still names: a re-free or a use after free
under `LOFT_STRICT_STORES`.  A protected placeholder shows the same way.

**S3 — WITHDRAWN with S2**: the same premise, at `OpDistinctStore`; its sites go to P4 and
P5 with the R3 and R4 questions they ask.  The design as written:  The same pass rewrites
`if OpDistinctStore(a, w) { X } else { Y }` to `X` where `distinct(a, w)` holds.  A separate
step, because its sites (M2's groups A–F) differ from S2's.  *Comparison and red:* as S2,
with `M2` the falling group.

**S4 — CLOSED, nothing to move.**  The probe (`p = mk(i)` of a flat record, in a loop and
once) shows the value-record pass (`src/value_record.rs`, run in `close_program` for both
backends) already makes the carrier a tuple and writes its buffer's guard as the plain free
(`Part::Free`: "a tuple never is" the result) — the interpreter has what C's `vr_operator`
arm gives.  That arm's other half, the phantom return buffer, is a C signature fact with no
interpreter twin.  And the premise "a value local is apart from every placeholder" would
fail as S2's did wherever such a local were a store bound from a call.  The design as
written:  The hypothesis: a local that
`opt::value_records` admits as a value local is named by no other local, so in the
interpreter its store is apart from every placeholder but itself.  If it holds, the pass of
S2 also rewrites `OpFreeRefIfDistinct(a, w)` to `OpFreeRef(a)` for such a `w`.  The dead-buffer
half stays in the C writer: in the interpreter that buffer is minted, and its free is real.
*Comparison:* first a probe matrix on `--interpret` (a value local that is also viewed through
`OpGetField`, the case `vr_operator` serves at `value.rs:160-182`); then as S2.  *Red:* the
interpreter answers "same store" for a value-local witness in any corpus run, shown as a
re-free in C-run.

**S5 — DONE, by the caller's own fact: the guard over an always-null buffer
(`opt::buffer_guards`, after `tail_self`).**  Measured first: the callee summary
(`buffer_exits`, now a free function both the parser and a pass read) decides only 163 guards
in 52 programs, because a common callee mints into its buffer parameter when handed null and
the summary excludes such callees.  The caller hands the buffer BY VALUE, so a buffer it never
fills is null at every guard, whatever the callee does: `OpFreeRefIfDistinct(buf, res)` frees
null — nothing — and `OpFreeRefIfDistinct(res, buf)` is the plain free of `res`.  "Never
fills" is a whitelist: mentioned only by its null inits, ONE named call's buffer argument, its
guards and its own free (a mint, a raw slot write, an `&` pass, a placement, a capture, a call
through a function value whose buffer C parks, a lazy buffer — each keeps the guard); an
answer that is `skip_free` keeps its guard.  `LOFT_NO_BUFFER_GUARDS=1` keeps every guard;
`LOFT_BUFFER_GUARDS=report` lists the decided ones.  Measured against P0's baseline (with S1):
IR M3 13370 → 7545, bytecode M3 18377 → 12552 and its M2 17494 → 11779 (the null-out halves),
C M3 14529 → 9001; nothing rises.  The suite on both backends fails the same 162 cells with
the rule on and off (the tree's own; none new); a build that removes EVERY buffer guard fails
12 more cells in O-Buffer/O-Move/O-Witness/F-Ret (double frees, a leak), so the whitelist is
what makes it sound; own_sweep CLEAN on ownership (160), calls (103), heap (171).  The design
as written:  The guard
`OpFreeRefIfDistinct(v, av)` (`src/scopes/buffers.rs:26` names its contract; the emitting
site is unverified) declines exactly when the callee handed the buffer back.  Where the
callee answers `Some(false)` and `av` is minted before the call, the guard never frees, and
the pass removes it.  A null-handed buffer keeps the guard: there the callee's mint is a
fresh store the caller owns.  The "never answers" half does not exist, and goes to P4.
*Comparison:* C-dec `M3` falls; C-ir; C-run; C-own; C-fal on a cell with a null-handed
buffer.  *Red:* a leak in C-run where the buffer was not minted before the call.

## P1c — confined and single-holder closures take the plain path

**Goal:** one class per closure build, and no decider on a build in the first two classes.

### Current code

- `pass_confined_records` (`src/scopes/closure_keep.rs:1212`) answers the closure RECORD
  TYPES confined to one pass of a loop.  `ConfinementWalk::confined` (`:1448`) admits a build
  only with a loop id: builds are recorded only where `loop_id != usize::MAX` (`:1404`), and
  argument builds the same (`:1415`).  **A build outside every loop is never confined**,
  which is why c1 and c3 emit deciders and c2 none.  Readers: `rebound_captures.rs:122`,
  `capture_builds.rs:383`, `closure_keep.rs:955`, `get_free_vars.rs:1819`.
- `returns_or_calls` (`closure_keep.rs:1586`) and `ConfinementWalk::only_called` (`:1435`)
  judge a callee's use of a fn parameter.  `kept_here` (`src/parser/closure_flow.rs:39`)
  finds the parameters a callee keeps; `check_closure_keeps` (`:163`) refuses those
  (`(L-Escape)`).
- c1's three deciders and where they come from:
  1. The pre-build guard: probably `emit_lambda_code_in` (`src/parser/vectors.rs:2672`; the
     guard at `:2877`, `if exists(w) { OpFreeRefIfDistinct(w.slot, fill) }`).  Unverified
     which emitter c1's guard comes from; S1 pins it.
  2. `OpDistinctStore(OpFnRefClosure(f), ___clos_1)`: `fnref_stand_down`
     (`src/scopes/get_free_vars.rs:1631`).  It guards the fn-ref's release against a closure
     written into `f` through a `&fn` link (loft#1463).
  3. `OpStoreLive(___clos_1)` before the cascade: `ReleaseOps::guarded`
     (`src/scopes/capture_adoption.rs:440`), placed by `cascade_before_record_frees` (`:170`).
     The test exists because some release routes free a record twice.

### The classification

One fact per closure build, keyed by its record local `___clos_N`, computed by one pure
function `closure_class(data, function, code)` beside `pass_confined_records`, from the same
`ConfinementWalk`.  Like that walk, it is asked before and after the scope pass, and the two
answers must agree.

- **Confined:** every holder of the record is a local of the scope the build is in.  Each
  holder is set only in that scope (the function body counts as a scope, `usize::MAX`), is
  never read as a value, and is never written through a `&fn` link.  The record is only
  called, or handed to a callee for which `only_called` or `returns_or_calls` holds.
- **One known holder:** on every path the record leaves to exactly one place the compiler
  names: the function's return (e1), one outer local set unconditionally once, or one link.
  The release is that holder's.
- **Per-run holders:** anything else (e2's conditional keep, e3's copy out of a field).  Its
  lowering is unchanged until P5.

The plain lowering of the first two classes: the record and its captures are released where
their owner ends, unconditionally; the fn-ref that names the record releases nothing of its
own; a cascade runs once, guarded at most by the record's own null test.

### Steps

**S1 — the classification, reported (S). DONE.**  `closure_classes` (`src/scopes/closure_keep.rs`)
reads the same walk as `pass_confined_records`, now built by one `confinement_walk` and settled
by one `settle` (the `held_in` fixpoint): a build in a loop takes the per-pass verdict as it
stands (flows and captures included), a build at function scope the same reading at its own
scope, a build the walk does not recognise (a field's child record, `OpChildRec`) is `PerRun`.
`loft introspect --show-ownership` prints `build ___clos_N class=…` (with `pass` where today's
verdict admits the record type); the census counts `class-*` per function.  Measured: the six
probes read c1/c2/c3 Confined, e1 OneHolder, e2/e3 PerRun, as the table; 2273's sixteen builds
PerRun (stored in or copied out of fields) and 2747's factory OneHolder, by hand; corpus-wide
1508 builds — 890 Confined, 65 OneHolder, 553 PerRun — and none that today's verdict admits is
lost (two the first cut lost were flows, `g = callee(fn…)`, now settled by the shared verdict);
IR, bytecode and C IDENTICAL on 3723 programs.  The design as written:  `closure_class` exists, and `loft introspect
--show-ownership` prints one line per build (`build ___clos_1 class=confined`).  No emission
reads it yet; the census of P0 S2 counts builds per class.  *Comparison:* C-ir IDENTICAL
(the section is opt-in); the class of every build in `probes/confine/` and in the 2273 and
2747 cells matches a hand-written table; every record type `pass_confined_records` admits
is `confined` (none is lost).  *Red:* a mismatch in the table, or a type confined today that
the new function classifies otherwise.

**The two readings agree (measured after S2).**  The classes the scope pass reads (before it,
`LOFT_TRACE_CLOSURE_CLASS=1`) and the ones `--show-ownership` prints (after it) first differed
on 67 of 1508 builds, all in how a closure leaves: the scope pass turns a body's tail closure
into `return`, and `return fn…` into `__ret = fn…; return { …; __ret }`; and it lifts a call a
function-scope fn-ref flows into, which the walk then reads as a flow, not a value read.  Now
one reading: the body's tail leaves as a `return` does, a holder set once and read only by
returning it (through blocks and inserts) is OneHolder, and a function-scope holder that flows
into a call is PerRun on both sides.  Corpus: 0 of 1508 disagree, 869 Confined, 200 OneHolder,
439 PerRun, none that today's per-pass verdict admits lost; S2 re-verified on these classes
(the same 162 suite failures on and off, closures sweep CLEAN).

**S2 — the fn-ref's stand-down (S). DONE.**  `ClosureKeep` carries the classes read before the
scope pass (one early return dropped them, so c1's was lost: fixed); `fnref_stand_down` writes
no fn-ref release where every record the fn-ref carries is Confined or OneHolder
(`LOFT_NO_CLASSED_STAND_DOWN=1` keeps the guard).  A build into a `&fn` PARAMETER is PerRun
(it lands in the caller's variable): 1463's `write_through`, which the first cut read as
Confined.  Measured: c1 prints `3 4 2 4` on both backends with its `OpDistinctStore` gone;
census M2 −375 (IR, bytecode), −374 (C), nothing rises; the suite fails the same 162 cells on
and off; own_sweep closures CLEAN (71); every function differing in IR, bytecode (code
addresses normalised) and C holds a `___clos_` local, apart from C's program tables
`loft_init`/`loft_call0`.  The design as written:  `fnref_stand_down` drops the fn-ref's release for a
confined or one-holder build (its closure IS the record) instead of guarding it.
*Comparison:* C-dec `M2` on c1 falls 1 → 0 and no group rises; C-ir `--per-fn`: every
differing function holds a `___clos_` local; C-run; C-own on the closures chapter; C-fal on a
cell that writes `f` through a `&fn` link, which must stay per-run.  *Red:* the link cell
leaks (the linked closure is never released) or answers wrong.

**S3 — the cascade guard (S). DONE, with the checker's half.**  `cascade_before_record_frees`
reads the classes of the code it patches and writes `if OpConvBoolFromRef(r) cascade(r)` for a
Confined or OneHolder record (`LOFT_NO_CLASSED_CASCADE=1` keeps `OpStoreLive`).  Measured: c1
and c3 lose their M4 (c3 emits no decider now), values `3 4 2 4`, `9 5`, `3 4` on both
backends; census M4 −763 (IR, bytecode), −772 (C); the suite fails the same 162 cells on and
off.  The store-records checker then read one cell STATIC (`unbound-and-chained-closures…`
`n_cond_unbound`: a record built on one arm only): its null test, unlike the live test's dead
arm, did not rule out the record's slot holders, rightly for a record another name may have
taken over.  A Confined or OneHolder record is taken over by none, so `decide.rs` now treats
its null arm as the dead arm; closures sweep CLEAN (71), and with `LOFT_NO_FNREF_STAND_DOWN`
CAUGHT 30 / CLEAN 41, as before the change.  (Census M2 +7 between S2's and S3's binaries is
the agreement fix's caution, measured on its own binary.)  The design as written:  `ReleaseOps::guarded` writes
`if OpConvBoolFromRef(r) { cascade(r) }` for a confined or one-holder record.  *Comparison:*
C-dec `M4` on c1 and c3 falls to 0; then as S2.  *Red:* a cascade that runs twice: a re-free
under `LOFT_STRICT_STORES` (the record was released on a second route after all).

**S4 — the pre-build guard (S). DONE, by the build's own fact.**  The guard is
`emit_lambda_code_in`'s (`src/parser/vectors.rs:2877`, `if <w holds a store>
OpFreeRefIfDistinct(OpGetDbRef(w, off), fill)` ahead of the build's mint).  `opt::prebuild_guards`
(after `tail_self`, whose jump re-runs a body as a loop) removes the guards right before the
one mint of a `___clos_N` local minted at ONE site outside every loop and written otherwise
only with nulls: that local holds no store when the site runs, on any run (a recursion is a
new frame, a generator resumes).  It needs no class.  `LOFT_NO_PREBUILD_GUARDS=1` keeps them.
Measured: c1 now emits no decider (c1, c3, e1 read 0); census M3 −529 (IR, bytecode), −527
(C); suite the same 162 on and off; closures sweep CLEAN.  A closure built each pass of a loop
keeps its guard (probe: `66 22` on both backends); `R-TailSelf` declines a body that builds a
closure over a record (probe: the recursion stays a call, `15`), so the loop case is the
guard's only re-run.  C's M2 "+10" was a census fault: a split function's dispatcher shares
its name with the whole form, and both were counted; now only the last definition is.  The
design as written:  S1's census names the emitter of c1's first decider.  A
build outside every loop, whose record local is set once, never finds a record present at
the build, so its displaced-slot release is dead; that emitter writes none there.
*Comparison:* C-dec `M3` on c1 falls 1 → 0; then as S2.  *Red:* a function that re-runs the
build (a recursion re-entering its own frame is a new frame and is not a case; a `goto`-like
tail-self jump from `R-TailSelf` is) leaks the displaced capture.

**S5 — the one-holder residue (XS). DONE: no lowering survives; two class repairs kept.**
The residue S1's census names on classed builds is the keep's stand-down test
(`closure_keep_stand_down`: `if OpDistinctStore(OpFnRefClosure(v), r) … else v = null`).  The
first cut answered it from the class: "same" for the record's own build target, "distinct" for
any other fn-ref.  The premise is false: a class says where a record ENDS, not how many names
it has.  `g = pass(f)` inside a pass, a lambda passed and handed back, and an `f` another
closure captures are each confined and still name the record twice: three closure cells freed
it twice and a fourth leaked, on both backends.  Gated by `ClosureKeep::kept_elsewhere` (no
fn-ref other than the build's targets may hold it), the stand-down fires on no corpus program
(census on and off identical), because every frame the keep tracks has a second fn-ref.  It is
removed, with its switch.  The commit keeps two repairs to the class itself: a frame the keep
does not gate still carries its classes, so S2 now reaches it (M2 −288 IR and bytecode, −308
C; 1408 falls 31 → 10, and `LOFT_NO_CLASSED_STAND_DOWN=1` restores 31); and a holder written
twice is PerRun (M4 +26 IR, +23 C, all 18 functions in rebinding programs, whose release
order is P5's).  Classes: 855 Confined, 181 OneHolder, 475 PerRun.

**S6 — the gate (S). Two of three criteria hold; the third was stated too wide.**  P1's end
against P1c's end, the C-ir `--per-fn` diff: 180 of 3724 programs differ, and after
normalising code addresses, every differing function in IR and bytecode holds a `___clos_`
local; in C only `loft_init` (the program tables) differs outside them.  c1, c3 and e1 read 0
deciders and graduate as `(L-CapOwn)`'s `a-closure-confined-to-its-frame-or-returned-takes-the-plain-release`
(`3 4 2 4`, `9 5`, `3 4`, hand-computed; falsified with `LOFT_NO_FNREF_STAND_DOWN=1`, which
frees c1's record twice on both backends).  The suite fails the same 162 cells as at P1's end;
closures sweep CLEAN (72).  The census criterion, "zero deciders on confined and one-holder
builds", does not hold: 392 tests in 14 shapes still name a classed record.  None tests the
record's holders, which is what the class decides.  Each one tests a CAPTURED LOCAL: whether a
record's capture slot still holds the local's store after a rebind (`(L-CapRebind)`,
`once_lit`: `c` rebound after `f = fn { tot(c) }`), the owner witness's hand-back
(`(O-Witness)`, `__own_`), the keep's hand-over (`__fkeep`, `__fdisp`), and the cascade's
liveness test where a captured local is rebound.  The phase table already places them: the
witness in P3, the keep and `(L-CapRebind)` in P5.  P1c removed every test the class can
answer.

## Open questions

1. **M3-G8's spelling — settled in S1:** the writers lower the null-witness form to the plain
   free; a dedicated op waits for the next surface renumbering.  The M8 test is gone at these
   sites, and the four rules' cells pass and sweep CLEAN.
2. **The C census's name for `OpDistinctStore` — settled in S3:** `LOFT_DISTINCT_STORE`, a
   macro (a `loft_` function moved the split); the writer's unnamed identity tests are the
   `M2-w` trend group.
3. **M14 and M15 — settled in S1: watched, not deciders** (`RUNTIME_LIFETIME.md` § Watched).
   M14's release point is static and the bit picks only the route (arena slot or record
   delete).  M15 releases nothing: it is how `(H-Removed)` (a link to a removed record reads
   null) is met, and which record a removal ends is data.  The script counts both and never
   fails on them.
4. **`StoreFacts::distinct` demotes nothing — settled by S2's measurement:** it is a growth
   fact (where a record lives), not a release fact; S2 and S3 are withdrawn into P4.
5. **The "never answers its buffer" half** of `callee_buffer_exits` does not exist.  P1 S5
   takes only the "always" half; the other half is P4's must-summary.
6. **Where the IR rewrite lives:** after `tail_self` in `close_program` (whose `for_jump` writes
   guards), or in the scope pass, which runs before the `RetAdopt` that `StoreFacts` reads?
7. **P5's gate and the residue — the owner's condition, open.**  P5's gate keeps the emission
   of "every function whose closures are all confined or single-holder" byte-identical.  Of
   the 720 such functions in the corpus, 555 carry no decider, and 165 still do (the captured
   locals' tests in S6), which P3 and P5 exist to remove.  Read literally, the gate forbids
   that.  The reading that keeps the condition's intent ("the simple cases carry none of the
   cost") is: the gate covers the functions P1c left with no decider.
