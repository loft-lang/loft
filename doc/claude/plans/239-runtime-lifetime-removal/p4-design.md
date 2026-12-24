<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P4 — callee summaries, conventions, and the reuse caches: the steps

P4 (R3, D4's A1) of [README.md](README.md), split from [p2-p4-design.md](p2-p4-design.md), which
holds P2, P3, the step gate, the one technique, the order and the open questions.  Each `file:line
fn` was read on this tree: the line is the decider's, the function the one enclosing it.

## The phase

**Goal:** what a callee does with its arguments and buffer is a compile-time summary, and the
caller's use of the result (D2) picks a lowering — and a compiled body — that needs no test.

### Current code

| Group | Sites | What it decides at run time |
|---|---|---|
| G1 — did the callee fill my buffer? | `get_free_vars.rs:970` (`paired_witness`), `:1057` (`witness_buffer`) `get_free_vars`; `:1481` `pair_literal_buffers`; `scan_set.rs:3081` `kept_displaced_free`; `free_vars.rs:1080` (`return <call>`); `codegen.rs:2844`, `:3600` (buffer half, `OpFreeRefUnlessEntry`); `src/host_store.rs:215`, `:223` `literal_clause`; `src/parser/members.rs:359` `write_back_call`; `src/return_field.rs:515` `apply`; `src/host_result.rs:576` `undo_view_returns` | free the buffer unless the result is it |
| G2 — did the callee rebind its parameter? | `src/parser/expressions.rs:5276` `rebind_local_heap_param`, `:5367` `rebind_param_through_link`; `objects.rs:7726` `parse_object_inner`; `src/parser/vectors.rs:9496` `vector_db_init`; `src/parser/work_buffer.rs:494` `promote_one`; `get_free_vars.rs:1421`, `:694`; `free_vars.rs:876`; `codegen.rs:4246` `release_caller_hidden_arg` | free the parameter unless it is the entry store (`(F-ParamRebind)`) |
| G3 — did the call answer its argument? | `get_free_vars.rs:913`; `scan_set.rs:1464`, `:2142` `scan_set` (`lift_join_witness`, `Own::Join`) | free the bound result unless it is the argument |
| M2-D | `members.rs:359`; `src/parser/match_fields.rs:1498` `subrule_run`; `vectors.rs:8257` `new_record`; `drops.rs:219` `vector_call_rebind`; `args.rs:951` `scan_args` (`amp_writeback`) | the same three questions at a write-back, a rule match, an element, a vector rebind, a link argument |
| M5 (callee half) | `src/scopes/closure_keep.rs:831` `fnref_call_rebind` | `f = keep(f)`: did `keep` hand back the same closure (`OpFnRefDetachShared`) |
| M8 | `src/native.rs:1602` `n_protect_store_frees`; `src/c/loft_rt.h:4114` `loft_protect`, read by `loft_free_displaced`; emitted at `expressions.rs:9473` (`parse_assign_op_inner`), `args.rs:926` (`amp_foreign`), `args.rs:1050`, `codegen.rs:4319` `gen_set_first_ref_call_copy` | a per-store count that declines a free while a `const` argument is protected |
| M11 | `src/state/mod.rs:736` `fnref_bufs`, `:2011` `hand_up_returned`, `:2071` `release_fnref_bufs`; `loft_rt.h:4222–4293` `loft_fnref_*`; `free_vars.rs:765` `OpFreeRefOrHandUp` | which frame owns a store a call through a function value returned |
| D4 | `loft_rt.h:2276` `loft_slice_give` (scanned inside `loft_free_ref`, `:2355`), `:3539` `loft_slice_take`, `:4144`/`:4165` `loft_park_take`/`put`; `src/c/loft_text.h:70` `loft_tp_give`, `:267`/`:279` `loft_wpark_*`; emitters `c/body.rs:1546`/`:1552`/`:1586` (work-text park), `:5757`/`:5774` (fn-ref park), `:11470` (slice carrier) | reuse of released memory, by a table |

The summary to extend: `Parser::callee_buffer_exits` (`expressions.rs:3826`; callers `:3781`,
`src/parser/contract.rs:44`) — whether every exit answers the buffer, whether one answers a
foreign store; chain calls recursed with a cycle guard.  The tree shape has a partial static
form with deciders of its own: `@FR-R-HostStore` (`host_store.rs`, `host_result.rs`, @PLN219)
hands `t.left = insert_rec(t.left, k)` a buffer in `t`'s store, then frees by identity
(`literal_clause`) and releases by record identity (`OpReleaseRecIfDistinct`).  P4 S4 replaces it.

### The lowerings (D2, the use decides)

| Use at the call | Callee body | Caller | Tests left |
|---|---|---|---|
| read (`find(t,k).v`) | as today | frees its buffer unconditionally after the read | none |
| bound, the summary says every exit answers the buffer | as today | adopts the buffer | none (P1 for the known cases) |
| stored back / bound with the argument dead after | **move body**: parameter `i` owned; each exit that does not answer it frees it (P2's per-exit placement); fresh results minted owned, no buffer | moves the place into the call (place nulled), stores the result | none |
| bound with the argument live after | **copy body**: the exit that answers parameter `i` copies it into the buffer | adopts the buffer | none |

A callee gets one body per use that occurs; the census counts them (README § D2).

### Steps

**S1 — the summary, with its first consumer: G3 for decided callees (S).** Extend
`callee_buffer_exits` into a per-(callee, parameter) summary: `answers` ∈ {always the buffer,
always fresh, always parameter `i`, mixed}, `rebinds(i)` ∈ {never, always, on some path},
`writes(i)`, `stores(i)` (kept elsewhere), computed on the callee's final IR with the existing
cycle guard (a cycle reads "mixed").  Its first consumer, so the step can go red: a bind of a
call whose callee answers "always fresh" or "always parameter `i`" takes the plain adopt or the
plain borrow instead of the `lift_join_witness` leg (`scan_set.rs:1464`, `:2142`,
`get_free_vars.rs:913`).  Byte-identical: every call to a mixed callee.  Compare: the gate; the
summary also printed beside `callee_buffer_exits` by `loft introspect` for every callee, and the
two read against each other where both answer.  Red: a use after free in the loft#1257 and
loft#2648 cells when "always parameter" is wrong, a leak when "always fresh" is wrong.

*S1 measured (2026-12-05), before building:* the call-buffer group's largest shape is the
answer's free `OpFreeRefIfDistinct(v, __ref_N)` (1706 sites over `tests/scripts` and the suite,
read by a census run where `opt::buffer_guards` runs; the guard over an always-null buffer is
already gone, P1 S5).  By what binds `v` (one bind at 1520 of them):

| `v` is bound from | sites | the question S1 must answer |
|---|---|---|
| a call handed `__ref_N` as its buffer | 745 | does the callee answer its buffer on every exit? Deps: none 409, the hidden buffer only 323, `buffer_exits` already `Some(false)` 13 |
| a call returning a parameter (`either(a, b)`), the buffer reached through an argument | 606 | "always parameter `i`", and is argument `i` the buffer's store |
| a construction into the reuse buffer (`_comp_1 = {…; __ref_p2_1}`, minted only while null) | 147 | none: `v` names the buffer, the guard never frees |
| no `Set` but its null: minted in place (`cv = null; OpDatabase(cv, …)`) | 90 | none where the witness is the function's own return-buffer parameter: a store `v` minted is never the caller's, the guard always frees |
| two or more binds | 186 | mixed; kept |

`buffer_exits` is not the summary S1 needs: it answers "mixed" for every callee that MINTS into
its buffer parameter (it decides placement, where a mint over a place is wrong), and that is
nearly all of the 745.  The fact S1 needs is the reuse one: a callee whose every exit answers
the store it minted into its buffer parameter answers the CALLER'S store whenever the caller's
buffer is live at the call (`OpDatabase` on a live store re-initialises it in place, both
backends), so over a pooled buffer (`scopes/buffers.rs`, allocated once and refilled) the
guard never frees and is dropped; over a buffer that may be null on some run it stays.  That
is a hypothesis, falsified first on `164-adopt-buffer-reuse` r15/r16/r19/r20 (P1 S2's double
frees) before the rewrite is built.  The 147 and 90 rows need no summary and go first: an XS
step over facts the IR states — once the census counts every way a local is bound, not only
its `Set`s: the 90 row was first read as "null only", and its locals are minted by
`OpDatabase(v)`; a raw `OpPutRef(v, …)` and a callee's `&` write are the other spellings to
count before any guard is dropped.

*The XS step, built (2026-12-05).*  `opt::buffer_guards` decides two more guards
(`LOFT_NO_ANSWER_GUARDS=1` keeps them; `tests/answer_guards.rs`).  **The answer is the buffer:**
`v = {…; buf}` then `OpFreeRefIfDistinct(v, buf)` in the same statement list, neither slot
written between, goes — 64 sites over `tests/scripts` and the suite.  **The minted pair:** a local
whose slot only ever receives nulls and its own mints, guarded against a witness of the same kind
or a by-value parameter never rebound, is the plain free — 838 sites, 6 of them the standard
library's.  The 90 row was a narrow view of this class: its widest shapes are a call buffer, a
vector backing or a reuse buffer guarded against the function's own return buffer (159, 136,
122).  "Written" counts every spelling (`writes_slot`: a `Set`, a mint, an init, a free, a clear,
an append, `OpPut*`, `OpCreateStack`, a `&` argument, a call through a function value).  A guard
that goes is REMOVED from its statement list: replaced by `null` it was the value of
`{v = …; OpEqInt(…); guard}` on the C backend (`E-Eq/a-value-struct-with-methods-…` answered
false), and the always-null rule now removes too.  Over the 205 suite files and 56 scripts the
two rules reach: both backends green on and off, `own_sweep` 522 runs CLEAN.  Not reached: a
local whose `&` is passed between the bind and the guard (`899-unbound-file-read-temp`), and
every function that calls through a function value.

*S1, the reuse summary, built (2026-12-06).*  The hypothesis held: `opt::buffer_guards`
removes the guard over `v = f(…, b)` when `b` is made live just before the call (the pooled
`if b null { OpDatabase(b) } else { OpClear(b) }`, the mint arm an `Insert`) and `f` answers
its buffer on every exit (`answers_live_buffer`; `LOFT_NO_LIVE_BUFFER_GUARDS=1` keeps them).
The summary accepts an exit that is the buffer, a local all of whose binds answer it, a block
or branch whose every tail answers it, the field-0 view of such a value, or a call handing the
buffer on to a callee with the same summary (recursive, a cycle reads no).  It rejects a callee
that mints into its buffer without the null guard (a mint over a live store would be a second
store), writes the slot any other way, or frees it outside the rebound-parameter release
`if OpDistinctStore(buf, w) { … }` against its entry witness `w = OpRefAlias(buf)`, which never
runs over a live buffer.  A rebind of the buffer to a value that answers it is accepted.
138 guards over the 3061-program corpus.  The guard script is
`tests/scripts/239-a-call-over-a-live-buffer-answers-it.loft` (IR pins in
`tests/answer_guards.rs`).  Gate: the emission diff differs only in removed guards and their
consequences (IR 54 of 640 programs, C 138 of 3798: the guard, the temporary-arena reset its
statement carried, a bind read only by the guard, layout); the suite on both backends, as off.
Kept, by reason (`LOFT_LIVE_BUFFER_MISSES=1`): the buffer is not live at the call 247 (a buffer
that may be null keeps its guard), an unguarded mint 62, an exit that answers another store 26,
a rebind to another store 24, other 3.  The 606 row (a call returning a parameter) is next.

*S1b, the null answer, built (2026-12-09).*  The live-buffer rule's largest miss over
`tests/scripts`, `tests/docs` and `examples` was "an exit answers another store" (51 of 115
kept guards).  Read per callee, those exits answer a parameter, a field of a local of the
callee's, or null.  Null is decidable for the ANSWER's guard only: `OpFreeRefIfDistinct(v, b)`
over a null `v` frees nothing (`@FR-H-FreeNull`), while `(b, v)` frees the buffer.  So the
summary gains a mode that admits a null exit, asked for the answer's guard
(`LOFT_NO_NULL_ANSWER_GUARDS=1` keeps the strict one).  The null must be the exit's own value: a
local's null init is followed by a mint into the slot (`OpDatabase`, not a `Set`), and reading
it as a null answer dropped the free of a record the callee built — the first build leaked one
store per call, and that mistake is the cell's falsifier.  Reach: 4 guards in 4 programs (IR M3
519 → 514 with the 5th from a chain).  A coinductive reading of recursion (a cycle taken to
answer as claimed) and a tail-self loop read as no exit were built beside it, reached nothing
in that corpus, and were taken out again.  The other misses are the variant work's (a callee
answering a parameter) and P3's (a field of an owned local).  Cell:
`rules/ownership/O-Buffer/a-call-answering-its-live-buffer-or-null-…`.

*Probe (2026-12-09) — do (L)'s answers decide the lift witnesses?  No.*  A `__lift_N` is the
temporary that owns an inline call's result where the call is itself an argument or a read
(`scopes/scan.rs` `new_lift_var`), not a snapshot around a `&` argument.  Over `tests/scripts`,
`tests/docs` and `examples`, after S2c and S1b: 127 lift guards, none handed to a `&` parameter
(the detector finds the 45 `&` calls of the q5 cell, which has no lift guard of its own).  77
guard a lift only read (`OpGetInt`, `OpGetField`, `OpGetEnum`) against the lift's own call
buffer, and most of the 50 handed on by value do too: that is S1's live-buffer family, kept for
S1's miss reasons (an exit answering another store, an unguarded mint, a buffer not live).  18
guard the lift against the outer call's answer; the callee's return type may answer that
argument in 14 (`fn id2(p: S) -> S["p"]`), which the per-use borrowing body (D2, S3/S5) decides,
and in 2 it cannot.  So the lifts are P4's, not P3 S5's: inventory.md's attribution by name
counted them there.

*Probe (2026-12-09) — why S3 keeps the read-only lifts.*  40 lift guards are only read and
guarded against their own call buffer (the 77 of the probe above counted every lift not handed
to a call, whatever its witness).  S3 reports a reason for 26: the callee answers another store
(13), rebinds its buffer (6), mints into it without the null guard (4), frees it (3).  It never
reaches 14, in three shapes of the walk, not of the callee: the lift bound in a loop's
condition (`while self.peek() is Star`) — its break-arm guard has no earlier statement in its
own list, and its body-end guard sees the break arm's guard as a second write of the lift
(`binding_call` counts `OpFree*`); a guard in a `match` arm's exit block below the binding's
list; the lift of `&&`'s or `||`'s second operand, bound in an arm (null on the path that skips
the call, so its guard frees nothing there).  8 of the 14 sit on callees that fail the summary
anyway, 6 of them on `peek` for its unguarded mint.  That refusal is wider than the runtime:
`OpDatabase` over a live store remakes it in place on both backends (`alloc_record_at`,
`loft_database`), so the callee still answers the caller's store — except a store a live
generator frame holds, which gets a fresh one (`@FR-G-Arg-Rebind`).  Dropping the refusal
decides 12 more guards (6 lifts) in 6 programs; `peek`'s other 6 also need the walk's fixes.

*S1c, the unguarded mint, built (2026-12-09).*  The summary refused a callee that mints its
buffer's record without the null guard (an element copied into the buffer,
`fn peek(self) -> Tok { t = self.toks[self.pos] ?? End; t }`), reading the mint as a fresh
store.  It is not: `OpDatabase` over a live store makes that store again in place on both
backends (`alloc_record_at`, `loft_database`).  The exception is a store a live generator frame
holds, which mints fresh (`@FR-G-Arg-Rebind`); a frame holds the stores of the arguments it is
handed, so `remint_keeps_store` asks that neither the buffer nor any heap local assigned from it
(the entry witness, the answer local) is handed to a call — but the buffer as a chain call's
own buffer — a function value or an iterator.  No program found reaches that exception: the
buffer is not nameable in source.  Reach: 12 guards (6 lifts) in 6 programs, the parser
example's `peek` among them (`LOFT_NO_REMINT_BUFFER_GUARDS=1`).  Cell:
`rules/ownership/O-Buffer/a-call-that-copies-into-its-live-buffer-…`, falsified on the
interpreter by a mint that makes a fresh store while the caller keeps the old one.

*S3b, the walk's three shapes, built (2026-12-09) — as one rule.*  The three shapes the list
walk misses (a loop's condition, `||`'s right side, a `match` arm's early exit) share one
fact, so one function-wide rule replaces three walk patches: `answer_slots` proves a slot
only ever holds null or its buffer's store — every write of it a null or a call handed the
live buffer (its state read at the `Set`, through a first collecting walk) whose callee answers
its buffer or null; every write of the buffer a mint, a clear, a release, or a null among the
body's opening statements — and every guard `OpFreeRefIfDistinct(v, b)` over such a pair goes,
on any path and any pass.  The answer-first order only: `(b, v)` frees the buffer when `v` is
null.  Reach: 11 pairs (6 of lifts) in 7 programs, the parser example's 6 loop-condition guards
among them (`LOFT_NO_ANSWER_SLOT_GUARDS=1`); `n_flag_num` stays, correctly — `dec` rebinds its
buffer.  Cell: `rules/ownership/O-Buffer/a-call-read-on-any-path-answering-only-its-buffer-…`
(9 guards decided, a keeping twin), falsified on the interpreter by dropping the callee clause.

*The pass's compile time (2026-12-09).*  `opt::buffer_guards` took 328 s of the self-host
stage `lil_elab`'s 390 s `close_program`: each body-wide question was asked per guard — the
always-null test per pair, the minted pair's slot writes per pair, `decide_list`'s search for
the binding statement re-walking every earlier statement per guard, `answer_slots` walking the
body twice per binding.  Each is now gathered in one walk per function and read per guard
(`Writes`, `always_null_slots`, `SlotWrites`; the write rule has one home,
`use_analysis::slots_written_here`).  5.7 s; the optimised IR of 2867 programs (the corpus and
the suite) byte-identical.  `opt::loop_record` took the next 41 s, all in `loop_records`: each
candidate's walk lowered every `Set(dst, call)` again (`call_bind_owns_store` →
`bind_lowering::first_arm`), an answer that reads the node, not the candidate.  Asked once per
node now: 5.4 s, the same 2867 programs byte-identical; `close_program` 390 s → 31 s, its
largest part `value_record` (12 s).  `LOFT_TIMING` splits `loop_record` by step.

*Record (2026-12-12) — the element guard, tried and backed out.*  `vectors.rs` `new_record`
(M2-D) builds a call's answer in the element it creates (`@FR-R-ElemFirst`), then `if
OpDistinctStore(r, e) OpCopyRecord(r, e, …)`: 209 corpus sites, 116 in bench 20's setup, all
answering "same" at run time.  Decided in `opt::buffer_guards` by `answers_live_buffer`
(−207), it failed 10 suite cells on C only: the C writer's value-record plan, computed after
this pass and only there, makes the callee return a tuple and lands its fields through this
copy (`vr_copy`), so without it the element keeps its default (I-Comp 2678 `record: [0]`, under
`--tests`; the same tests called from `main` pass).  The guard hands the answer from the buffer
convention to the value convention, so it stays until the IR owns the value-record plan for
element sites.

**S2 — a rebound parameter not handed out (S).** The common case of G2: a parameter rebound in
the body and not returned on any exit.  The rebind writes the fresh store to a parameter owner
slot (its previous store freed plainly — null on the first rebind), the parameter views it, and
the exit frees the owner slot plainly; `get_free_vars.rs:1421` and the rebind-site frees
(`expressions.rs:5276`, `:5367`, `objects.rs:7726`, `vectors.rs:9496`, `work_buffer.rs:494`),
one site per sub-step.  A parameter that an exit returns keeps today's code until S5.
Byte-identical: every function with no rebound parameter.  Compare: the gate; cells loft#1295,
loft#1871, the `F-ParamRebind` rule cells.  Red: forty-calls-forty-leaks (loft#1295's shape) or
a freed caller store.

*S2, a rebound parameter's store owned by its entry witness, built (2026-12-06).*
`opt::param_rebind` takes a by-value heap parameter `c` with its entry witness `w`
(`OpPutRef(w, c)` at entry) when every rebind of `c` gives it a store of the callee's own — a
mint, a record or vector literal, or a call that answers a fresh buffer of the callee's
(`answers_live_buffer`) — and `c` is read nowhere after a release that is not a rebind (the
tail jump of `@FR-R-TailSelf` reads a parameter after its exit guard).  The entry put goes,
`w` is saved after each rebind (`OpPutRef(w, c)`, moved on past every statement that neither
names `w` nor leaves the list, so the C writer still reads a mint, its inits and its pushes as
one run; never past a value block's value), and every guard `OpFreeRefIfDistinct(c, w)` is
`OpFreeRef(w)`: the caller's store is never in `w`.
`LOFT_NO_PARAM_REBIND_OWNER=1` keeps the guards; `LOFT_PARAM_REBIND=report|misses` lists the
decisions.  The witness was `skip_free`; the pass clears that, or the interpreter's codegen
dropped the free and leaked.  Three C rewrites matched the old witness shape and are taught the
new one: a work buffer's empty init (`empty_slot::buffer_init`, which `@FR-R-Apart`'s inline
buffer and the length locals read) admits the witness's free and save; a put into a local's
frame slot grows no store (`opt::writes::blocks_header_hoist`, which `@FR-R-RecPtr` and the
headers ask — alone, with S2 off, it adds pins in 13 programs, all clean under strict stores,
poison and both leak checks); and the witness of a dead buffer of a transient twin is dead too
(`dead_witnesses`).  181 parameters over the 3061-program corpus.  Kept, by reason: the witness
is used otherwise 18 (a returned parameter: S5), a rebind to a store the caller may hold 11, no
rebind 7, read after its release 6, written otherwise 1.  The freshness check is
conservative where the rebind is a bind: a bind copies (`@C181`), so `c = d` and
`c = pick(c, d, t)` give `c` a fresh store at run time — the falsify run with the check off
answers right on both backends — and the 11 are S2b.  The guard script is
`tests/scripts/239-a-rebound-parameter-owns-its-store.loft` (IR pins in
`tests/answer_guards.rs`).  Gate (S2 off against on, one binary): census M3 −792 IR, −792
bytecode, −772 C, M2 −792 bytecode, nothing up; the emission diff is the guard turned into the
plain free and the save moved, and nothing else, in 129 of 3822 programs (IR, bytecode and C);
the suite on both backends as off (strict stores and poison: the two `@STORE_LIMIT` cells, as
off).

**S2b — the rebinds S2 keeps as "a store the caller may hold" (S).**  S2 leaves a run-time
guard on 11 parameters over the corpus whose rebind it cannot show fresh from the IR.  By
source shape:

| shape | functions (corpus file) | the way to take it |
|---|---|---|
| a bind of another parameter, `t = o` | `rebind`, `rb` (the record-address cells) | a bind copies (`@C181`): the copy is a store of the callee's own; S2's verdict reads the bind as fresh where the copy is certain |
| a call that may answer an argument, `p = step(p, 5)` | `rebind_param` (`a-rebind-is-taken-only-by-an-owned-local`) | the same, if the bind copies a call's borrowed answer; else it waits for S5's return conventions |
| a call into a fresh record, `p = mk(p.a + 1)` | `rebound_from_call`, `rebound_in_a_loop` (1312) | read why `fresh_rebind` declines (the buffer argument or the callee's summary) and admit it |
| an enum variant or hash literal, `s = Q { … }`, `_h = [ … ]` | `body_writes`, `param_rebuilt`, `pe`, `ph` | the literal's mint shape, which `rebind_at` does not match yet |
| null, `p = null` | `clear` (153-p4) | a rebind to null makes no store: the save is null and the guard is the plain free |
| a generic instance | `i_1S_n_setg` | read its IR first |

The reason each declines is a claim until read from its IR (`LOFT_PARAM_REBIND=misses`), one
shape per sub-step.  Byte-identical: every parameter S2 already takes.  Compare: the gate;
S2's guard script gains one case per shape, its kept k1/k2 among them.  Red: a freed caller
store (strict stores and poison on the 1312 and record-address cells), or a leak of the
copy.  Done when `misses` lists no "a store the caller may hold".

*S2b built (2026-12-06).*  `fresh_rebind` reads four more values as fresh, each built after
`OpInitRefSentinel(c)` has emptied the slot: `null` (no store; for a keyed or vector local one
minted into the empty slot, `gen_keyed_null`); another variable where `bind_lowering::re_bind`
answers the copy (`ReArm::VarCopy`, the one decision both backends emit, `OpBindOrCopy` with the
source as its own witness and `loft_bind_copy`, so a fresh store or null: `@C181`), which takes
`t = o` and every call whose answer is bound through a temporary (`p = step(p, 5)`,
`p = mk(…)`, `pick`); and a construction block whose result is a local only ever minted into
(an enum variant's literal).  The hash literal is the `null` case followed by the inserts.
The generic instance was the copy.  `misses` lists no "a store the caller may hold" over the
corpus; what stays is the witness used otherwise 29 (S5), no rebind 8, read after its release
6, written otherwise 3.  The guard script gains r11 (a call handed the parameter), r12 `null`,
r13 a variant literal and r14 a hash literal, and its k1/k2 are rewritten now; k3 (a returned
parameter) is the kept case.  Gate (S2 against S2b, one binary with a temporary switch): census
M3 −78 IR, −78 bytecode, −78 C, M2 −78 bytecode, nothing up; the emission diff in 18 of 3822
programs is only the guard turned plain free and the save moved (and an unused struct
declaration in 1312's C).

**S2c — a parameter never rebound (XS), built (2026-12-09).**  The scope pass takes an entry
witness for every heap parameter a release may name, and guards each release
`if OpDistinctStore(c, w) OpFreeRefIfDistinct(c, res) else null`.  A callee that only hands its
return buffer on (`fn chain(i) -> V { make(i) }`) never rebinds it, so the compare is false at
every release after the entry put — the store records already answered it "same"
(`decide.rs`), the IR still asked.  `param_rebind::fold_kept_params` folds it where
`rebinds_slot` sees no write of `c` once those releases are taken out (`@FR-O-Buffer`'s new
sentence; `LOFT_NO_KEPT_PARAM_GUARDS=1` keeps them).  Measured over `tests/scripts`,
`tests/docs` and `examples`: 102 of the 123 rebind-witness guards were of this kind, and the
IR's M2 and M3 each fall by 51 (273 → 222, 570 → 519); bytecode M2 700 → 598, M3 1351 → 1300.
The C writer then drops the witness itself.  The other 21 parameters are rebound (a mint into
a promoted local, a building chain) and keep the compare.  Cell:
`rules/ownership/O-Buffer/a-callee-that-never-rebinds-its-buffer-…`, falsified on both
backends by the fold without its rebind check (`c3`'s minted store leaks); the
`tests/scripts` programs 1990 and 2016 catch the same patch.

**S3 — read use: the caller frees its buffer unconditionally (S).** Where the call's result is
only read (no bind, no store, no return), every G1 leg that frees the buffer unless it is the
result becomes a plain free after the read; the buffer halves of `codegen.rs:2844`/`:3600` and
the promoted buffer's entry witness (`free_vars.rs:840`) for such calls.  One site per sub-step,
in the table's order.  Byte-identical: every call whose result is bound or stored.  Red: a read
of a freed buffer when the read is not the last use (the use classifier is wrong).

*S3 built (2026-12-06), as the read use's guard read by the buffer's state.*  A call whose
answer is only read is lifted into a temporary (`__lift_N`, `__ncc_N`, `__ref_p2_N`) inside the
statement that reads it — an assert's condition, a format string, an inline container — while
its pooled buffer is made live in an ENCLOSING list, so S1's same-list rule kept the guard
(`not live`: 322 of 497 kept guards, 157 of them read-use temporaries).  The guard has only the
two answers S1 names: over a live buffer from a callee answering it on every exit the answer
IS the buffer (the guard goes); over a buffer still null at the call the callee minted a store
of its own (the guard is the plain free).  `opt::buffer_guards` now decides each guard, not
each call: the answer bound by the last earlier statement of the guard's list that writes
either slot, the call reached only through positions that statement always evaluates
(`binding_call`), and the buffer's state read back through every enclosing list (`state_at`:
a loop on the way that writes the buffer anywhere makes it unknown); the mint-if-absent `if
OpRefIsNull(b) { OpDatabase(b) } else null` counts as live.  `LOFT_NO_BUFFER_AT_CALL=1` keeps
S1's reach.  The null half is not built: the plain free over a buffer null at the call is
P1 S5's always-null rule, and the widened walk finds one guard (`a-hook-runs-once-on-every-
path-out-of-a-scope`, `in_match`) that rule misses, too few for a rule beside it — the guard
stays and frees right.  The plan's sites `codegen.rs:2844`/`:3600` and `free_vars.rs:840` are
bind sites a read never reaches; they stay with S5.  The guard script is
`tests/scripts/239-a-read-of-a-call-over-a-live-buffer-frees-nothing.loft` (IR pins in
`tests/answer_guards.rs`; k2 is the null buffer, which a build reading null as live leaks).
Gate (S3 off against on, one binary): census over the 39 of 3061 programs whose emission
changes, IR M3 −94, bytecode M3 −94 and M2 −22 (the guard's own slot reset), C M3 −188, nothing
up; every IR change is a removed guard, every C change the guard, the temporary-arena reset its
statement carried, a bind read only by the guard, a null test on a `??` value the guard no
longer ended, or layout (part splits, release-run tables); the 39 programs on both backends
under strict stores, poison and both leak checks, off and on: all exit 0, the same output.
Kept now (`LOFT_LIVE_BUFFER_MISSES=1`): an unguarded mint 190, an exit answering another store
100, a rebound buffer 93, not live 53.

**S4 — the move body, stored-back use first (M).** The variant machinery: a definition compiled
once per use kind that occurs, named apart, emitted by both writers.  The machinery (adopted 2026-12-06) is a registry
shared with @PLN236 C13's by-index form, its modes chosen for all of a call's parameters at once
([p4-variant-registry.md](p4-variant-registry.md)).  First consumer:
`t.left = insert_rec(t.left, k)` and `t = rebalance(t)` — the caller nulls the place, calls the
move body, stores the result.  Then `write_back_call` (`members.rs:359`), `vector_call_rebind`
(`drops.rs:219`), `fnref_call_rebind` (`closure_keep.rs:831`, M5's `f = keep(f)`), and
`@FR-R-HostStore`'s rewrites (`host_store.rs`, `host_result.rs`), each its own sub-step.  The move is
`(F-ParamHeap)` implemented, not a rule beside it (question 3): it is taken only where no other
name reaches the argument's store during the call, and `@FR-R-HostStore` is restated as it
(question 6).  Compare:
the gate, plus `probes/d2-tree/bench.loft` on the tester laptop with `--ship`, hashes equal per
size: `build_rec` against `tree_insert`, the floor (README § D2); and
`probes/p4/q3-sibling-store-back.loft` answering `50 20 2`, falsified by a build that moves
without the sibling check.  Red: a leak of the moved
subtree on an exit that answers a fresh node, or a node freed while the tree still links it;
falsified by a build that frees the moved parameter on the exit that answers it.

*Record (2026-12-07) — S4a, the local stored back, built* (tuxedo-performance).  `t = f(t)` names
`f@mv<mask>` (`src/variants.rs`; `Assumption::Moved`, the mask read back from the name by
`Definition::moved_params`, as `@st<mask>` is, so it survives the program cache).  The
variant binds the parameter at entry to an owned local (`_mv_N = OpRefAlias(p)`) and reads
that local where the body read the parameter, so the scope pass frees it on every exit that
does not answer it without a new rule; its return no longer names the parameter.  The
caller's bind displaces nothing (`bind_lowering::moves_in`).  The rewrite runs first in
`scopes::check`, on the parser's final bodies, closed under the variants' own calls.
Taken only where (`LOFT_MOVED_VARIANT=report` names each decline): the local owns its store
(deps empty or only itself), is handed once at a by-value record parameter, no other argument
reaches its store, the call's buffer is never made live in the caller, and the callee answers
the parameter only whole — not a view of it, not in an arm of a value `if` (the join
temporary's bind copies an owned local), never rebinding it (`(F-ParamRebind)` keeps an entry
store forever), and on at least one exit (an always-fresh answer gains nothing).
`@FR-R-Rebind` has the first claim: where the local's own record can be the buffer, the write
is in place and costs no store.  Its other conditions are read on the settled IR only, so
`variants::decide` leaves it every non-null local handed to a callee that fills an unpromoted
`__retbuf` (a variant made there and then not called was dead code the census counted: M2/M3
rose by 13 in the first build).  What S4a takes is therefore the nullable local
(`t: Tree? = insert_rec(t, k)`) and callees with no such buffer.  Guard
`tests/scripts/239-a-local-stored-back-moves-its-store-into-the-callee.loft` (m1–m5 moved,
r1–r3 in place, k1–k8 declined, v1), IR and byte-code pins in `tests/answer_guards.rs`.  m4: an
early `return p` in a callee with a call buffer reaches the exit through a return temporary,
which in a moved variant takes the local's store (`bind_return_temp`), never a record copy that
leaves it unreleased (the C writer copied, the interpreter moved only by an unset use count);
m5: `_mv_N` carries the parameter's use count, so a copy of it in the callee is no move.  The
store records read the move too (STORE_RECORDS.md, the "moved in" origin), receipt
`tests/falsified/239-a-local-stored-back-moves-its-store-into-the-callee.patch` (the caller
still releasing the displaced store).  Switch: `LOFT_NO_MOVED_VARIANT=1`.

*Record (2026-12-07) — S4b, the field store-back's release, built* (tuxedo-performance).  The
sentinel question first: a write-back host is never a stack record, but it is null at run time
where its type is nullable — a write to a field of null does nothing, the callee's buffer is
null and it mints its own store, which the `if OpDistinctStore(r, h) OpFreeRefIfDistinct(r,
__ref_N)` after the adopt releases.  So that release goes (`host_store::answer_in_host`) where
the host is not null at the call — by its type, or by a leading `if h == null { return … }`
after which nothing writes `h` (`guarded_after`; this covers a moved variant's `_mv_N` as well
as a parameter) — and the callee never writes the argument's slot (a rebound argument answers a
store of the callee's own).  Guard
`tests/scripts/239-a-field-stored-back-in-a-non-null-host-keeps-no-store-test.loft` (s1, s2
removed; k1–k5 kept: a null host in a loop, a late guard, a rebound host, a host handed
through, a rebinding callee), pin in `tests/answer_guards.rs`, receipt
`tests/falsified/239-a-field-stored-back-in-a-non-null-host-keeps-no-store-test.patch` (every
host taken as non-null: the null host's minted store leaks).  Switch:
`LOFT_NO_HOST_STORE_STATIC=1`.  q3 answers `50 20 2` on both backends.
*S4a + S4b gate (2026-12-07, one binary, `LOFT_NO_MOVED_VARIANT=1 LOFT_NO_HOST_STORE_STATIC=1`
off):* the emitted census falls in every group but one — byte code M2 8002 → 7996, M8 1810 →
1804, M11 1094 → 1080; C M2 6916 → 6906, M3 3961 → 3955, M2-w 19856 → 19806; IR M2 5844 → 5839,
M3 3357 → 3356 — and byte code M2-J rises by 1 in the guard's `dup`, whose every call is moved:
the original's body is still emitted beside the variant's.  `records_lifetime_ratchet` passes
over the corpus and the suite; the checker reports each guard's defect with its cure off
(`own_sweep` CAUGHT).  `probes/d2-tree/bench.loft --ship`: hashes equal per size, `build_rec`
149.5 ns per node at 2000 against 153.2 off (noise), `tree_insert` 61.9: `insert_rec`'s root
store-back is moved and its field write-backs keep no store test, so what is left between the two
is the recursion, not a decider.
*Record (2026-12-07) — `vector_call_rebind`, built: the producers own the value.*  The move
does not reach it.  Its deciders ask which of the caller's buffers names the displaced value's
store, not what the callee answered: `copy-of-droppable` refuses a droppable vector's `return
w`, so the answer is always fresh.  The probe that released the displaced value's elements and
left its store to the buffer failed on two axes.  A loop re-running a call that does not read
`v` hands the callee the very buffer `v` names (#1596 `g6`, `g7`).  A value that came from a
literal is released by its backing too (#1582 `g2`).  The fact the deciders stood in for is
which producer holds the value, and that is made static instead: `@FR-O-Owner`, one producer
names the value and every other holds the sentinel (`backings::producer_owned_vectors`,
`Scopes::producer_owned_rebind`).  A call rebind takes the site's buffer aside before the call,
points it at the new value by a raw slot write (`OpPutRef`: a `Set` of an owning reference
releases its old store first on the interpreter), and releases the taken value and every other
buffer through its own cascade; a literal rebind releases the buffers as it does the backings;
a buffer's exit hook runs over the buffer.  The parser stops rotating a droppable vector's
buffers.  `LOFT_NO_PRODUCER_OWNED=1` keeps the identity form.  It fixes two defects main has on
both backends: a literal before a loop that runs no pass dropped its elements twice, and a local
scoped in a loop body never dropped or freed its first value from pass two on.  Guard:
`tests/scripts/239-a-droppable-vector-rebind-releases-its-producers-by-name.loft` (s1, g8, z0,
c1–c10); IR pin `a_droppable_vector_rebind_asks_no_store_identity`; the #1596 and #1582 cells
and the matrix on both backends under strict stores, poison and both leak checks; the records
ratchet passes.  The checker reads the double drop only with `LOFT_RECORDS_HOOK_TWICE=1` and
misses the loop-body leak (STORE_RECORDS.md § Open work).
*Record (2026-12-07) — `fnref_call_rebind`, built.*  A fn-ref rebind asked one question at
run time, in both its forms (`closure_keep_rebind`'s `__fkeep` and `fnref_call_rebind`'s
`OpFnRefDetachShared`): is the new value the closure it displaced?  Over the corpus no site hands
the local to its own call; every right-hand side is a function constant, a call handed nothing
that holds a closure, a field copy or a closure build.  Two static facts now answer it.  A
function constant, null, or a call none of whose arguments is the local or of a type that can
carry a fn-ref answers another closure, and the displaced one is released plainly
(`Scopes::rhs_is_another_closure`, `LOFT_NO_FRESH_FNREF_REBIND=1` keeps the test).  A call
handed the local, `f = keep(f)`, takes the moved body: `variants` now moves a fn-ref parameter
too, bound at entry to an owned fn-ref local that the scope pass frees on the exits that do not
answer it, and the caller releases nothing.  Unlike a record, a fn-ref moves when no exit
answers it, and a call through a fn-ref is not read as a write of a parameter no closure of
the callee captured.  The frame's other holders and its closure records are still compared at
run time; they are P5's (`(L-CapKeep)`).  Guard
`tests/scripts/239-a-fn-ref-stored-back-releases-what-it-displaced-once.loft` (k1–k7), IR pin
`a_fn_ref_stored_back_asks_no_store_identity`.  Found on the way, on main: a callee whose
returned closure captures its fn-ref parameter does not name the parameter in its return, so
`f = wrapc(f)` frees the closure the new one reads (`(L-CapOwn)` says the result borrows the
argument; loft#2831).  Such a callee is refused the move and keeps the run-time test until that
is fixed.
*Built — `host_result`, the last S4 sub-step.*  Reach: 2 programs, both the clause's own guard
cells (`R-HostStore/a-result-built-in-its-hosts-store-…`, `…/a-call-inside-an-answered-literal-…`):
`simplify` carried 3 `OpStoreBufOnly` and 9 `OpReleaseRecIfDistinct`, `dbl` 4.  The clause rested
on the buffer's run-time kind (`STORE_BUF_BIT`) and on which result of a path was null first:
the first result bound on a path decided the store of every later one, so a null first result
sent the rest into stores of their own, and each release had to ask which case it met.  An
admitted function now gets two bodies, and the kind is a compile-time fact:
- the STORE body `f@hs` is only ever handed a live store buffer.  Every call to itself is
  handed that buffer, every answered literal is claimed in its store, so each result and
  literal of the recursion is a record of that one store, never its root and never another
  result's record.  A dropped result is released as a record (`OpFreeRecordIn`, null-guarded),
  and the free of an answered literal's work ref goes (it names the answer or nothing);
- the ENTRY body `f` makes the store (`OpDatabase` on a local of its own, whose root no answer
  is), calls the store body; the answer is never null (an `Optional` return is not
  admitted), so the store goes with it.
A function some caller hands a store buffer (the field and literal clauses of `host_store`) is
declined: its entry body would ignore the buffer.  None is known to reach it — those clauses
admit a callee only where every answer is its argument or its buffer.  `LOFT_NO_HOST_RESULT_STATIC=1`
keeps the one body with the run-time tests.  Guard
`tests/scripts/239-a-recursion-answering-its-own-results-builds-them-in-one-store.loft` (s1–s9,
d1), IR pin `a_recursion_answering_its_own_results_asks_no_store_kind`; the two suite cells,
the guard and a field/literal/rebind probe hold under strict stores, poison and both leak
checks on both backends, with the switch on and off; `own_sweep` reads both cells CLEAN.
Not removed: `OpAdoptChildRec` still tests the value's store, now always true in the store
body.  The moved variant takes
record parameters only, and a callee whose every call is moved still emits its original body.

**S5 — bound use: the move body when the argument is dead after, the copy body when it is live
(M).** The rest of G1 and G3 (`get_free_vars.rs:970`, `:1057`, `pair_literal_buffers`,
`free_vars.rs:1080`, `scan_set.rs:3081`, `return_field.rs:515`), the rebound parameter that an
exit returns (`get_free_vars.rs:694`, `free_vars.rs:876`, `codegen.rs:4246`), `subrule_run`
(`match_fields.rs:1498`), `new_record` (`vectors.rs:8257`).  Liveness is the scope pass's last
use (`src/scopes/last_use.rs`).  Compare: the gate; the census counts bodies per callee.  Red:
the bound result reading the caller's argument after it was freed, or a copy missing so a write
through the result reaches the argument (P2-R1's r07–r09 cells).

*S5a — the move body for a bound use (as built).*  `u = f(t)`, `t` an author's record local
handed as exactly one argument, takes `f@mv<mask>` (S4's variant) when `variants::decide_bound`
admits it: `t` owns its store (no dep), owns no droppable (its hook would run early,
`(H-Drop)`), no other local's deps name it, the parameter is answered whole or not at all
(`answers_param_whole`), and `t` is read nowhere after the statement — `spent::read_after_move`
runs the `(H-Spent)` flow walk with the call as the one candidate move.  After the statement
the caller lets go (`variants::LET_GO`, a block of bare nulls, which release nothing): `t`, and
the hidden return buffer of the binding of `t` that reaches the call — in a loop that buffer
keeps its store across the passes (`OpClear`, one free after the loop), so it lets go too and
the next pass mints afresh.  The scope pass passes the block through (`scopes::scan`), renamed
to the binding the pass split the name into; a loop record handed to a moved parameter is not
kept across passes (`opt::loop_records`).  `LOFT_NO_BOUND_MOVE=1` turns it off.  Reach: 11
corpus programs, a handful of the 623 run-time joins (`OpBindOrCopy`).  What declines the rest
at a join site: a compiler temporary or a caller parameter as the argument, no single record
local handed, another local viewing the store, an exit answering a view — none of which the
copy body cares about.  The flow walk also declines a call whose statement it never meets (a
loop body written on one line).

*S5b — the copy body (the mass of S5).*  Every other bound use of a callee that may answer
parameter `i` takes `f@cp<mask>`: the same body, except that each exit answering parameter `i`
as itself copies it into the hidden return buffer — the exit the parser already writes for a
returned view (`materialized_view_return`: the buffer minted, `OpCopyRecord`, the buffer
answered).  The variant's return no longer names `i`, so every exit answers the buffer or a
fresh store, and the caller adopts plainly: the join's run-time test has nothing left to
decide, and `OpFreeRefIfDistinct(__ref_N, __ret_N)` meets a callee that always answers its
buffer (S1's plain adopt).  The copy is the one the join made at run time in exactly that case,
so nothing is copied that was not before.  Admission: a hidden return buffer; parameter `i` a
record, answered whole or not at all (as for the move); the use is not a store-back (S4) and
the move declines.  Neither the argument's liveness nor whether it is a parameter or a
temporary matters.  Red: r07–r09; a value written through `u` reaching `t`, a leak where the
copy and the caller's buffer both stay.  As built (`variants::decide_copy`, `LOFT_NO_COPY_VARIANT=1` turns it
off): a site is admitted where the caller's bind is a join (`ownership_of` reads `Own::Join`,
the shape `bind_lowering::join_base` lowers to `OpBindOrCopy`); a null parameter answers null,
so each answering exit is `if p == null { null } else { copy p into the buffer; the buffer }`,
and the caller's bind of the variant's answer is the plain adopt (`LOFT_TRACE_BIND`: F9b).

**S6 — `&` arguments own their place; the protect count goes (S).** Question 5's (L): a
whole-value write through a `&` parameter replaces the place's contents, in the place's own
store, so a sibling parameter given the same place sees it and nothing is displaced while a
name can see it.  Where `StoreFacts::distinct` (`src/opt/push_window.rs:151`) proves no other
name shares the place, the write may swap stores instead (unobservable).  A `const text` that
may share a `&text` place reads through the place.  A sibling naming a part the write removes
is refused (`(B-Ref-Reshape)`, extended from the direct `&vector` case to an element of a
field, cell q3c).  A plain parameter forwarded to `&` (`(F-ParamRebind)`, loft#1287) is decided
at the call site, which knows it does not own the binding: a fresh place or the swap body that
leaves the entry store alone.  The meaning change (the record cells q1, q2, q5, q8, q9, q10,
q13, q15) carries `freeze:broken` and a CHANGELOG line, after P0's census counts the programs
that reach the shape.  The call-copy bracket
(`expressions.rs:9473`, `codegen.rs:4319`) goes with S5: the free-source bit only where the
callee never answers that argument.  `amp_writeback` (`args.rs:951`) by `rebinds(i)` (unverified
for a link into a vector element).  Then the protect count goes: `n_protect_store_frees`,
`loft_protect`, `loft_free_protected`.  Compare: the gate; the q5 cells (`probes/p4q5/`, every (L) value); cells P290, loft#2145,
`B-Ref-Write/a-whole-value-written-through-a-link-parameter-…`, G-Mono's `addi([], 4)`.  Red: a
`const` argument read after its store was freed.

*S6 as measured (2026-12-08) — the record meaning shipped with @C185; what is left is M8's
five emitters.*  The record cells already answer (L) (q1 `0 0 fresh`, q2 `1/new/1`, q8 `0 5`, q9
`15`, q10 `198 99`, q13 `0 0 0 0`, q15 `0/fresh`; q3c refused): @C185 (@PLN236 P3-R1) writes a
whole record INTO the place a `&` names, and @C188 copies a plain parameter before a hand-off.
The protect count is emitted at five sites; an env-gated trace over the corpus (643 programs)
and the suite (2528 cells) counted each, by the callee's return ownership (`return_ownership`):

| site | emitter | corpus | suite | what it guards |
|---|---|---|---|---|
| A | keyed replace bracket, `parser/expressions.rs` (`OpReplaceKeyed` source-free) | 0 | 50 | a callee answering a keyed argument |
| B | copy rebind, `state/codegen.rs` (`OpCopyRecord`/`OpCopyRefOrNull` `0x8000`) | 49 | 238 | the copy's source-free reaching an argument's store |
| C | copy first bind, `state/codegen.rs` | 56 | 195 | the same, first bind |
| D | `&`-foreign bracket, `scopes/args.rs` (loft#1287) | 0 | 0 | a swap through `&` displacing a plain parameter's store |
| E | displaced keep, `scopes/args.rs` (loft#2195) | 0 | 0 | a swap displacing a record a sibling argument reads |

By ownership (A–C): Borrowed 432 — the callee never mints, so the source-free never has a store
to free; Owned 94 — it never answers an argument's store (50 of them where the return dep's
proxy says borrow and the oracle says owned: `1368`'s `pick` copies each arm itself); Join 70 —
S5b's copy variant declined them (26 answer a view of the parameter or the parameter in an
inner arm, 14 name several parameters, 20 were no join when the variant pass ran, 4 single
reasons); Unknown 7 (fn-ref calls).  D and E fire only where a `&` place is still SWAPPED, which
@C185 left in three shapes: `r = null` through `&S?`, a whole write through a `&` keyed
collection (`materialized_amp_keyed`), and a `&` handed to a function value
(`nested_ref_args::swaps_ref_param`).  The first two still answer (V) (`probes/p4q5/e1-swaps.loft`:
`k_opt(t, t)` reads `5`, `k_hash(h, h)` reads `len 2`), the meaning (L) changes; a function
value's body writes into the place as any body does (`k_fn` reads the new record).

The sub-steps, each gated alone:
- **S6a — the copy bind's source-free from the oracle (built, `83a5e833c6`).**  B and C (and A's keyed twin) set the
  `0x8000` bit and bracket the arguments only where the site's ownership is a Join or Unknown;
  Borrowed binds with the bit off, Owned with the bit on, neither bracketed.  Red: a leak where
  the oracle says Borrowed and a path mints; a re-free where it says Owned and a path answers an
  argument.
- **S6b — the Join sites take a copy variant.**  `variants::decide_copy` widened: several
  answered parameters (a mask with more bits), an exit answering a view of the parameter (the
  view copied into the buffer, `materialized_view_return`'s exit), and the copy decided where
  the bind lowers to a copy (B/C), not only where the variant pass meets a join.  The 7 Unknown
  sites (fn-ref calls) are S7's: a call through a value adopts its buffer by type.
  *As measured after S6a:* 207 call sites still bracket (corpus + suite, unique caller/callee):
  Borrowed 95, Join 67, Owned 44, Unknown 1.  Part 1 (`9dd0a664b9`) reads two more exit shapes
  as answering only the caller's stores — one of several parameters through its own `return`s,
  and a checked element read's view local (`h.ds[i]!`) — and leaves 145 (Borrowed 33, Join 67,
  Owned 44, Unknown 1).  The oracle's Owned is not trusted alone: a self tail call
  (`pick(a, b, n) { if n == 0 { a } else { pick(b, a, n - 1) } }`) reads Owned while it answers
  an argument, and unbracketed the copy freed the caller's record (R-TailSelf's swapped-pair
  cell).  The remaining Borrowed callees mint on some path (`min_of`'s element copy, a tail call
  to a borrowing callee, @C188's `__hoc_` copy).  So every one of the 145 is a callee that may
  answer an argument OR mint, which is the copy variant's shape: part 2 widens `decide_copy` to
  the B/C bind sites, to several parameters, to an exit answering a view, and to an exit that is
  a call (the inner call takes its callee's copy variant, a self call the variant itself).
  *Part 2 as built (`LOFT_NO_COPY_BRACKET=1` switches it off):* `decide_copy` admits a
  bracketed bind, several answered parameters in one mask, and an exit answering a projection
  of one or a local typed as its view, which `copy_leaf` copies into the buffer.  A call leaf
  counts as fresh only where its callee may answer no borrow by the type and the oracle (a
  self tail call reads Owned and answers an argument).  The copy mints through the literal's
  guarded mint, and a dense answer copies without a null test, so every exit answers the buffer
  and `answers_live_buffer` drops the caller's guard over a buffer it made live.  Measured over
  corpus + suite: 23 programs change, 18 bracket pairs fall, and the callers lose 10
  `OpCopyRefOrNull`, 10 `OpDistinctStore` and 3 `OpBindOrCopy`.  Declined, and bracketed
  still: a parameter answered in an arm of a value `if` (`if c { a } else { b }`), the common
  shape — the scope pass delivers each arm through a join temporary that copies already
  (`__lift_1 = a`), so the variant would copy twice; a view local bound from a value `if` is
  that shape too.
  *The arm shape (part 3):* the parser's join local (`___ret_join_1 = if c { a } else { b }`,
  compiler-made, read only as an exit, deps on copied parameters only) is a `join_locals`
  entry: each arm of its bind is copied into the buffer (`copy_joins`) and the local is retyped
  onto the buffer, so the scope pass's join needs no temporary that copies an arm.  Over corpus
  + suite the bracket lines fall from 806 to 702 (52 more pairs), `OpCopyRefOrNull` by 19 more;
  every changed program (31) clean on both backends under strict stores + poison + leak check.
  Two costs, both narrow, owed: an arm that makes a record builds it in a work buffer the
  parser placed for the shared callee, so that exit answers another store and the caller keeps
  its guard over the answer; and a local first bound to a literal and rebound from a variant
  (store_swap's `ANSWER_COPIED`, `a-rebound-literal-local-copies-a-call-answering-an-argument`)
  copies the literal where the shared callee's join handed it over (8 stores for 6) — the
  parser places the literal in a buffer from the shared callee's facts, and with the variant
  the local is owned, so the scope pass's flatten binds it by copy.  Both want the variant
  decided before the parser places a literal.  Also owed: dropping an original body no call
  reaches.  `LOFT_NO_COPY_BRACKET=1` switches parts 2 and 3 off.
  *Two holes closed on the way (part 4's first cut).*  A struct-enum answer (`-> Shape`) is
  a record: `copy_variant` now copies a view of a parameter into the buffer for it too —
  before, `ret` read only `Type::Reference`, so `return c.shape` stayed a view of the argument
  while the variant's return no longer named it (`OpFreeRefIfDistinct` met a view, a
  non-root ref, so nothing showed).  And the parser's `return_source` exit (a call's answer
  bound, the buffer re-made, the answer copied in, `copy_source_may_be_buffer` read from the
  shared callee) is no place for a variant: a callee with such an exit gets none, and a call
  bound inside one stays shared.  Copying the struct-enum view exposed it: a variant fills
  the caller's live buffer in place, the re-make dropped that store, and a self tail call
  (`shape_tail(c.next, k)`) answered null at depth 2 with the caller's buffer freed
  (`N-Road/a-record-copied-from-a-calls-answer-is-absent-where-the-answer-is` read `-1`).
  *Part 4: taken, by time.*  The 332 protect lines left (corpus + suite) were attributed to
  the variant pass's decline reasons (`LOFT_MOVED_VARIANT=report` joined to the bracketed
  calls of the bytecode).  Four shapes hold them, and the copy variant now takes each:
  a call no `Set` binds whose answer an enclosing scalar call reads
  (`weight(pick(a, b, k))`: `sites` and `retarget` walk such an argument as a site); a call
  stored back (`ft = join(ft, b)`, which the move declines: the copy is tried next, except
  at `@FR-R-Rebind`'s site — a local's, or the frame's own return buffer promoted onto a
  named local, `fills_plain_retbuf`, which the rebind writes in place); a struct-enum parameter or answer (`copied_record`); a
  parameter answered in an arm of a value `if` or `match` (`copy_leaf_answers` with
  `Leaves::arms`).  The last two — the wider shapes — are taken only where the bind keeps a
  protect bracket and is no join on ONE base: such a first bind lowers to the run-time join
  (`bind_lowering::first_arm`, `CallJoin`), which carries no bracket, and a variant there
  only adds a copy into a buffer minted per call.

  Counting checks is the wrong measure: the three cost the C compiler very differently.  The
  protect bracket is `cx->stores[nr].protect++`/`--` around the call and a read of it in the
  copy's source-free — stores through a pointer that the callee reads, so gcc and clang keep
  every one.  `DistinctStore` is `a.store_nr != b.store_nr` on two values in registers, which
  folds where both are known; `BindOrCopy` is the same compare with a copy on one side.  No
  guard shows in a profile.  What costs is copy WORK, and the rule above keeps out the two
  places it appeared.  Over the 39 programs that change (protect over the whole corpus
  332 → 224):

  | | protect | DistinctStore | BindOrCopy | CopyRecord | Database |
  |---|---|---|---|---|---|
  | part 4 off | 137 | 301 | 203 | 215 | 443 |
  | part 4 | 29 | 359 | 180 | 273 | 449 |

  Timed on `--ship` (median of 5, answers computed by hand; probes whose code part 4 leaves
  alone move under 2 %):

  | probe | part 4 off | part 4 | wider shapes everywhere |
  |---|---|---|---|
  | argument site, `s += weight(pick(a, b, i % 3))` | 1074 ms | 832 | 834 |
  | stored back, `ft = join(ft, b, i)` in `match` arms | 1255 ms | 910 | 891 |
  | struct-enum answered, `x = pick(a, b, i % 3)` (join on two bases) | 775 ms | 652 | 657 |
  | discharge, `t = schema(b, k) ?? continue` (join on one base) | 1030 ms | 1031 | 1396 |
  | `held`: a struct-enum self call discharged (`?? return null`) | 912 ms | 903 | 884 |

  The interpreter agrees (2 M iterations): argument site −32 %, stored back −53 %.  The two
  copy-work cases: taking the wider shapes at a join on one base (the discharge row: a store
  minted, claims removed and a record copied per call, +36 %); and a variant for `held`,
  whose inner calls would copy a whole `TT` record (a vector of enums) at every level where
  the shared body passed a view up (+16 % at `24ef7a2699`, which predates the
  `return_source` decline that now keeps `held` shared).  Guards:
  `tests/answer_guards.rs` `a_bracketed_bind_takes_the_copy_variant` (`handed`, `shapes`,
  `widen`, and `rows` staying shared, which fails under the wider rule).
- **S6b′ — the interpreter's copy bind frees by a compare, as C's does.**  What part 4 leaves
  (224 protect lines, corpus + suite) is the copy binds B and C, and they are the
  interpreter's alone: over the 43 programs that still bracket, the bytecode holds 231 M8
  lines, the C writer's output 29 and the IR 19, all in 4 programs, which are sites A, D and E
  (`runtime_lifetime.py --emitted --c`).  The C writer never brackets a copy bind: its
  call-copy path (`c::body`, first bind and rebind alike) copies the answer, then frees it
  only where `keep` holds — `r.store_nr != a.store_nr` for each of `bracketed_ref_args`, plus
  the destination's prior store where the value reads it.  The interpreter's bracket is the
  same decision through a count: protect each argument's store, copy with the source-free
  bit, unprotect.  They are one decision because the bracket opens after the call, so its
  window holds the copy and no user code, and no outer frame's protection is open during
  it.  Measured with a sentinel on the
  count's two interpreter readers over those 43 programs: only the copy's source-free
  (`release_copy_source`) ever declines a free, in 16 programs; the displaced free
  (`free_displaced`) never does.  So the bytecode writer emits C's compare: the answer is
  kept on the eval stack past `OpCopyRefOrNull` (copied without the bit), and freed after it
  unless its store is one of those arguments' — `OpDistinctStore` per argument, the compare
  a C compiler folds — with no protect call and no new op.  The rebind's stash
  (`protects_old`, `@FR-O-Witness`) is the destination's prior store in `keep`, as C has it.
  The decline reasons the variant pass gives these sites, for the record: an exit answering a
  value the copy cannot place 59, the return naming no one parameter 39, a call the variant
  pass sees no `Set` site for 66, a callee with no return buffer (generic instances) 24, a
  callee writing the parameter's slot 20, no join 15, the rest 20.  Red: a leak where an
  argument's store differs and a path still answered it; a re-free where the compare
  misses a store the bracket held.  Gate: the slot matrix, the 43 programs under strict
  stores + poison + leak on both backends, `runtime_lifetime.py` reading bytecode M8 at
  the C writer's count.
  *Built.*  `copy_answer_freeing_unless_held` (`state::codegen`) emits it for the first
  bind and the rebind; the rebind's stashed old store is one more compared reference,
  dropped after the copy.  The kept copy carries `COPY_EXCHANGE_KEEPS_SOURCE`, not the bare
  type: the source-free bit also marks an exchange site, whose destination has no store yet,
  and the bare type copied into the sentinel.  `LOFT_NO_PROTECT_AFTER_CALL` goes with the
  bracket — the compare reads the arguments after the call by construction — and with it
  the store records' pre-call bracket and `LOFT_RECORDS_BRACKET_EVERY_BIND`.  Over the 43
  programs: bytecode protect lines 231 → 19 (the IR's own, sites A, D and E, which S6e
  takes); 172 runs, part 4 on and off, strict stores + poison and leak check, interpreter
  and C, all pass and matched the bracket before it went; the slot matrix holds; the
  interpreter's time on the part-4 probes moves within noise, and the C output is
  unchanged.
- **S6e′ — site A, the keyed replace, answers by a compare too (design).**  What S6b′ leaves
  is the parser's keyed bracket (`parser/expressions.rs`, loft#1140): 19 IR lines in 4 programs
  (O-Complete/1142, N-Coal's spatial and trie subjects, L-Null's keyed return, L-CapHeap's
  spatial capture), where `OpReplaceKeyed` binds a keyed call's answer with the source-free bit
  and the callee may answer its argument or a collection it built (`jn_mint(x, c) { if c { x }
  else { [ … ] } }`).  The bracket is the IR's, so both backends carry it: the interpreter's
  `n_protect_store_frees`, and C's `loft_protect` read by `loft_free_protected` in
  `loft_keyed.h`'s eight source-frees.  Unlike B and C it opens BEFORE the value runs, so it
  names the stores the arguments held then, the order `@FR-O-Move` refuses for B and C.
  Two ways to answer it statically:
  1. *The copy variant* (S6b's route): the callee copies an answered parameter into its buffer,
     and the bind frees with no test.  A keyed answer has no return buffer today (`retbuf_var`
     is a record's), so this is a keyed `__retbuf` first — the larger step.
  2. *The compare after the call*, as B and C now do: the answer's store against each guarded
     argument's, choosing the replace that frees or the one that keeps.  The IR cannot name the
     answer twice without a temporary the scope pass would free, so the compare lives in the
     writers: the IR carries the guarded variables on the replace node, the bytecode writer
     emits `OpDistinctStore` and the two `OpReplaceKeyed`s, the C writer a `store_nr` test
     around `loft_replace_keyed`'s `free_source`.
  Default: 2, for the same reason as B and C (a register compare the C compiler folds, one
  rule for every copy's source-free), with the guarded list's derivation unchanged.  Red: the
  minting arm leaks (the compare missing a store); the caller's collection freed (a guarded
  argument the list drops, `addi([], 4)`'s buffer).  Then S6e has nothing left to remove but
  the mechanism.
  *Built.*  The guarded variables are `OpReplaceKeyed`'s trailing operands
  (`state::codegen::replace_keyed_unless_held`, `c::body::keyed`); the store records keep
  what they hold.  `@FR-L-CapRebind`'s unprotect through each capture record's slot became a
  compare against that slot: the rebind's mint has moved the local off the store the call may
  have answered, and the record still names it.  No cell reached that compare; L-CapRebind's
  `a-captured-local-rebound-through-a-call-that-may-answer-it-…` does, with a patch receipt.
  IR protect calls over the suite 19 → 0.  Dropping the compare fails all four programs on
  both backends.  `LOFT_KEYED_BRACKET_NAMES_INNER` no longer catches anything (its defect was
  the rustc writer's scope); S6e retires it with the filter it switches.
- **S6c — the three swaps write into the place.**  A whole write through `&keyed` replaces the
  place's contents as the vector write does; `&S?` written null ends the record the place held,
  and a sibling argument naming that record is refused (`(B-Ref-Reshape)`); a function value
  is read as writing into the place (`swaps_ref_param`'s `CallRef` arm goes).  With no swap
  left, D and E emit nothing and go.  Meaning change: e1's `k_opt`, `k_hash` (`freeze:broken`,
  a CHANGELOG line).
  *Part 1 built — the keyed write.*  `Parser::keyed_place` routes a `&` keyed parameter's
  whole write through the in-place branch a `&` collection link takes (`OpReplaceKeyed` into
  the place, `= []` included), and `assign_refvar_keyed`'s fresh store installed in the place
  is gone.  Two defects came up on the way.  The install freed a FIELD place's holding
  record (loft#2857, fixed by this part).  And @C188's forwarder copy covered records only,
  so the in-place write would have reached the caller through a plain keyed forwarder; @C188
  now takes a keyed whole write too (`OpReplaceKeyed` into the parameter), copying with the
  callee's type id, and refuses the some-paths hand-off as it does a record's (a program that
  compiled before: `freeze:broken`, CHANGELOG).  The vector twin of that forwarder defect is
  on main (loft#2858): a `&vector` whole write has no op of its own (`h = []` and `h.clear()`
  lower alike).  The parser now holds a `&vector` parameter's `=` in a block named
  `Parser::VECTOR_REPLACE` (minting its `main_vector<E>` backing type there), and @C188 reads
  that block as the whole write and copies the vector as `c = h` does; a bare clear stays a
  mutation the caller sees.  e1: `k_hash` reads `1`; its protect is gone.
  *Part 2 built — the static answers.*  A census (every call site where `call_may_displace`
  armed one of the scope pass's three protect emitters, over 8716 suite, test, plan and
  library programs) found none reached but e1's: loft#1287's plain-parameter mark, loft#2145's
  view mark and loft#2195's sibling bracket were each the fallback for a shape that now has a
  static answer.  The swaps left are a `&R?` written null or repointed (`r = r.left`), and a
  call through a function value at a `&R?` (`value_whole`: at a `&R`, whatever function it
  holds writes into the place, so `swaps_ref_param`'s `CallRef` arm keeps only that).  Each
  is answered where it is made: the callee's `FreeRefIfDistinct` releases the record in place;
  a plain argument naming that record is refused while it is live at the swap
  (`released_sibling_refusal`, keyed on `dead_at_swap`: the swap a statement of the callee's
  own, the plain parameter not read after it — `lift(slot, child) { slot = child; }` runs);
  @C188 takes a swap `Set` as a whole write, so a plain `R?` forwarder copies (keeping a null
  argument null) or is refused on some paths.  A generic monomorph's keyed `&T` whole write
  became an `OpReplaceKeyed` into the place, as its concrete twin's.  The three emitters are
  gone; the runtime half (the count, `free_displaced`'s test) is S6e's.  Meaning change: e1's
  `k_opt` is refused (`freeze:broken`, CHANGELOG); `k_fn` compiles and answers as before.
  *The port of the refusals — stages 1–3 and producer 1 built.*  `opt_vr_disturb::params_map`
  carries each place's cause, deepest depth and opaque bit, merged as `ParamDisturbance::merge`
  does, with the four routes Rust's map has beyond the direct call:
  - a callee that calls a function value: the definitions a function parameter can hold
    (`opt_vr_fnvalue::targets_of`, `fn_param_targets`) forward their places;
  - a callee that hands a place to a function value it cannot see into: an opaque removal;
  - a closure capture: the closure's body read on its capture view (`capture_view`);
  - a null written into a tagged slot whose payload is a record of its own: Released.  The
    bundle's schema says which payload that is (its `payload` field is a `PtChildRec`).

  `scope_reshape_refusals` holds both producers of `def_reshape_hazards`.  Producer 2, the call
  handed a container and a reference into it, covers direct calls and calls through a function
  value (`CallRef`).  Producer 1, the in-frame `&` link, reads `scope_view_walk::view_ends`: the
  port's walk now records each disturbance as Rust's `Disturbance` (act, line, callee, flags) in
  `record_cause`'s order.  That walk spares less than Rust's, so the full gate is the check that
  it refuses nothing Rust compiles; the one program it did (a link to a whole variable,
  B-Ref-Read) brought Rust's `variable_links` sparing into the walk.  On the gate, 15 refusal
  cells pass that did not, and no passing program broke.

  Three more walk pieces came over with three more cells, on a gate that broke nothing:
  - a growth below an element read keeps the root's field it went through (`grown_containers`
    adds the grown field's offset only at depth 0);
  - a whole write through a link to an out-of-line field is a use of the link
    (`link_relink`, with the `slots_set` it reads);
  - `t = null` on a nullable record local that owns its record ends the links into it
    (`null_released`).

  The copy rule's second walk came over with the H-View-Drop cell that needs it: a droppable
  plain bind written through, or read after its place is written, is refused with Rust's
  wording, and the type keeps its `?`.  The walk names a bind by the name its author wrote
  (`e#900028` is `e`), and leaves a pattern's capture out by the fact Rust leaves it out by:
  `pattern_capture`, a flag of the IR variable record, which the `#` in the capture's name
  had stood in for.  The gate broke nothing.

  Still held, with what each needs:
  - B-Ref-Reshape link across a vector's growth or removal: `hh`'s cause.  Rust follows the
    link across the append (the walk-cursor follow), so its event is the later new value; the
    port names the growth;
  - H-View-Drop view of a droppable member, B-Ref-Write 2433, and the two `& argument that is
    not a local` cells: front-end gaps, before the refusals run.
- **S6d — text (q14, q16): settled by `(F-ParamText)`, built.**  A `text` parameter is the
  argument's value at the call, so q14 answers `old+fresh` and q16 `[old]` — the (V) column.
  The q5 analysis's sentence "a `const text` that may share a `&text` place reads through the
  place" contradicts that rule and is dropped: (L) is a sentence about heap parameters
  (`(F-ParamHeap)`), and a field or element handed both ways already answered the value (the
  parser's argument copy).  The stack-variable case was loft#2841 (the value read by reference
  while the callee rewrote it): `copy_written_text_operands` takes the value first when another
  operand hands the variable to a `&` (`6e98f86444`).  No meaning change, no `freeze:broken`.
- **S6e — the mechanism goes.**  `n_protect_store_frees`/`n_unprotect_store_frees`,
  `loft_protect`/`loft_unprotect`/`loft_free_protected` and their readers in `loft_rt.h` and
  `loft_keyed.h` (S10's M8 lines), `free_displaced`'s test, the store records' `protected` set,
  `protectable_ref_args`' bracket half.  `runtime_lifetime.py --against` reads M8 at 0.
  *Built, after the port's mirror.*  No compiler, stdlib or library emitted either native
  after S6c, and the self-host port dropped its own brackets and its shim's `loft_crt_protect`
  (c55d6e4ec0, which mirrors S6a–S6d), so nothing set the count, and each reader went without
  changing an answer: `Store::free_protect_depth` and C's `loft_store_t.protect` (with the
  layout check's row), `free_displaced`'s test, the copy's, the keyed writes' and the scratch
  release's tests on both backends, the content swap's, the leak-site report's column, the
  store records' `protected` set and its two filters, `frame_calls::is_store_bracket`, and the
  `LOFT_KEYED_BRACKET_NAMES_INNER` switch (its filter now always on).  `protectable_ref_args`
  had no bracket half left: its witnesses feed only the copy's store compare.  The two natives
  stay DECLARED, as no-ops that pop their argument, because the port numbers natives by
  position (`lib/loft_vm/src/native_names.loft`); nothing calls them.  `(H-Free)`'s prose states
  the discipline the compiler enforces; the marker's text is in `formal/heap-history.md`.
- **S6f — the rule.**  `(F-ParamHeap)` gains (L)'s sentence; the q5 cells become suite cells.
  Built with S6e (#2865): the sentence stands in `formal/calls.md`, and the cells are
  `F-ParamHeap/a-whole-write-through-a-ref-parameter-is-seen-by-a-sibling-given-the-same-place`
  (the record and vector cells), `B-Ref-Reshape/an-element-of-a-ref-record-handed-beside-it-…`
  (q3c) and the `F-ParamText` cells (q14, q16).

Found on the way: loft#2839 — a plain parameter handed to `&` and on to a function value that
writes it whole changed the caller's record (@C188 read the hand-on as no write); refused now,
with @C188's two cures (`c88699f7cb`).

*The variants against the portal (2026-12-10, `tuxedo-performance` @ 783ccd1ffc against the
laptop row of 2026-12-05, c914b28fbc).*  Two routines doubled, each from one variant decision
that does not weigh what it displaces; every answer hash is unchanged.
- `zttext/delete_range` 2.1x (cship 551k -> 1204k ns): `d = delete_range(d, a, b)` took the copy
  variant (`decide_copy`'s `relax`, a stored-back rebind).  The call used to hand `d` as its own
  return buffer, so `Doc { buf: d.buf, … }` replaced the 100 000-character vector with itself;
  the variant's caller hands a buffer of its own and the vector is copied each call.
  `LOFT_NO_COPY_VARIANT=1`: +118 % -> +35 %, the rest gcc code shape (clang +2 %).  `relax`'s
  ground — the variant removes a protect bracket — went with S6e: no bracket is left to remove.
- `hex_recover/forms_upto` 1.9x (262k -> 456k): `cf = form_canon(ef)` took the moved variant, so
  `loop_records` declines `ef` ("handed to a moved parameter") and the record and its two
  vectors are minted and freed per pass of a six-deep nest instead of refilled.
  `LOFT_NO_MOVED_VARIANT=1`: +74 % -> -0 %.
- *Not the compiler:* `stage/*` and `graphics/blend_pixel` (the library's u32 colours, #135:
  the 12-05 source on today's compiler matches the row); `record_append` +46 %,
  `insert_text`, `enum_match` (identical C for the routine; gcc emits other code for unchanged
  runtime lines — under clang the new unit is as fast or faster); `text2d/*` +18 % on the ship
  lane only, the checked lane unchanged (gcc shape, unconfirmed).

**S5c — a variant takes a site only where it costs less than what it displaces (S) — BUILT.**
Both rewrites a variant displaced are decided after it, on the settled IR, so the variant pass
asks each one's own admission in the form the parser's bodies already answer:
- *`@FR-R-Rebind`:* `decide` answers a stored-back rebind into a callee that fills a plain
  `__retbuf` as R-Rebind's site BEFORE its ownership questions.  On the parser's body a local
  first bound from a call that may answer its argument (`do_d = delete_range(d, 0, 0)`) still
  names that argument, so `owns_store` declined the site and handed it to `decide_copy`.
- *`@FR-R-LoopRecord`:* `decide_bound` leaves a record the loop keeps (`variants::loop_kept`):
  an author's dense struct local (`loop_records::record_candidate`, the clause loop_records
  asks too) mentioned only inside one outermost loop, minted there by a literal or bound once
  from a constructor `@FR-R-CtorLiteral` turns into its literal.  `ctor_literal::is_constructor`
  answers on the parser's body: a scalar leaf's call in a field value is the `Inline` block
  `@FR-R-InlineLeaf` makes of it (`leaf_inline::is_scalar_leaf`), and the rewrite's own gate
  (`runs`: not under the test runner, not an open world) holds.  A record bound from any other
  call is the callee's to build every pass, and the move stays.
*Cells:* `tests/scripts/239-a-variant-leaves-a-rebind-and-a-loop-record.loft`, its decisions
pinned by `answer_guards::a_variant_leaves_a_rebind_and_a_loop_record` (falsified at
5eaddd59b3, each half); S5's own pin moved for m2/m4/m5, whose `fm_new` loop records are kept
when the program compiles whole and moved under `--tests` (no `@FR-R-CtorLiteral` there) —
unobservable, `answer_guards::a_loop_record_left_shared_answers_as_the_move_does` runs them
whole on both backends under `LOFT_STRICT_STORES=1` and `LOFT_POISON=1`, the corpus under
`--tests`.  *Measured* (2026-12-10): `forms_upto` 250k ns on the portal's `--ship` lane, 6 %
under the 12-05 row.  `delete_range` 714k there, under the no-copy-variant build (778k) and
26 % over the row; the zttext bench unit (`-O3`, median of 7, µs per run) splits that by
compiler:

| `delete_range` | 12-05 unit | before S5c | S5c |
|---|---|---|---|
| gcc | 14 365 | 25 016 (+74 %) | 16 506 (+15 %) |
| clang | 19 092 | 26 688 (+40 %) | 18 284 (−4 %) |

So the red line holds under clang, and gcc's +15 % is the code shape gcc gives the unchanged
runtime lines (the same split `insert_text` shows: gcc 20 592 → 21 834, clang 20 404 → 19 954),
not a variant decision.  No answer moved.
*The self-host port (S4–S5c).*  `selfhost/src/scope_variants.loft` ports `variants.rs` and runs
first in `scope_check::check`, as Rust's runs before the scope pass.  The readers of a moved
variant come with it:
- `binds::moves_in`, which makes the bind free nothing (`re_bind_of`);
- the moved exit in `scope_free_vars`;
- `rhs_moves` in both fn-ref rebinds;
- the `LET_GO` arm in `scope_scan`;
- the moved-parameter decline in `ir_loop_records`.

The port deviates from Rust in three ways:
- it marks a candidate by an offset;
- a mask holds 63 bits;
- it keeps no twin table.

Over the 12 `239-*` programs and the five variant cells, its `LOFT_MOVED_VARIANT=report` lines
take the same sites as Rust's: 50 copied and 33 moved.  The remaining differences are all
declines:
- Rust also reports 7 declines in standard-library functions the port does not visit.
- `n_shape_tails` and the rebound-parameter sites (`t = mk(k)`) give a different reason.  In
  both, the port's front end shapes the bind differently, and the elab gate already reports
  those programs as differing.

**S7 — function values answer their buffer by type (S).** A function value's code pointer names
a body whose every exit answers an owned value in the caller's buffer (the copy body, made for
any definition taken as a value).  A call through a value then adopts its buffer plainly:
`OpFreeRefOrHandUp` (`free_vars.rs:765`), `OpFreeRefUnlessEntry`'s fn-ref use, `fnref_bufs`,
`hand_up_returned`, `release_fnref_bufs` and `loft_fnref_*` go.  Cost: a copy at an exit of a
closure that returns its own captured state (`return_borrows_closure`, `free_vars.rs:71`).
Compare: the gate; the loft#1186 and @PLN150 cells.  Red: a store a call through a value
returned owned by nobody, or freed by two frames.
The design, measured: [p4-s7-fn-values.md](p4-s7-fn-values.md).

**S8 — the reuse caches, one per sub-step (S each), under D4's gate
([d4-reuse-caches.md](d4-reuse-caches.md)).** (a) fn-ref buffer park (`c/body.rs:5757`/`:5774`)
→ a caller-owned buffer handed down (S7's convention), hoisted out of the caller's loop;
(b) work-text park (`c/body.rs:1546`/`:1552`/`:1586`) → the `&text` work buffer handed down;
(c) slice carrier pool (`c/body.rs:11470`, the scan in `loft_free_ref`) → a carrier per call
site in the caller's frame, hoisted; (d) text pool (`loft_tp_give`) last, only if (b) covers it.
A cache goes only when its static form is at or below its time on the tester laptop (`--ship`;
pluginabi `check_request` −19.5 %, zttext `flow_layout_full` −16 %).  Compare: the gate, and a
cell per reuse shape (loop pass, handed-down buffer, recursion, `par` worker), each FAILING on a
build whose reuse point is one statement early.

**S9 — P2's S7, moved here (XS).**  Once the census reads zero for M2-C and M3-G4, delete
`hooks_follow_returned_frees` (and `LOFT_NO_RETURNED_HOOK_GUARD`) and the join leg's guarded hook
and free (`free_vars.rs`, the `null_arm_record_sources` loop).  Byte-identical over the corpus.
Red: any DIFFERENT file — a shape still needs the guard.
*Measured (2026-12-24, at 061283d36e):* `LOFT_NO_RETURNED_HOOK_GUARD=1` changes 38 programs' IR, 11
programs' C, and breaks one (`H-Drop/2552-…`'s `handed`, both backends): every record local's free
at a record return was guarded.  *Built:* `StoreFlow` (`scopes/store_flow.rs`; none where a function
calls itself) keeps plain the free of a local no store reaches from the value returned, at all three
legs: census IR M3 −49, M2 −3, none rising; a sentinel held all 823 pairs (its control fired).
Guard off then changes 33 of 4382 programs' IR, 14 C, and `handed` still breaks: what is left are
join sources (`j7`'s three-way return, `handed`'s join-bound `r`) the per-arm leg declines.
*Built:* order — a return sees only the binds before it or in a loop around it (`at_return`; the
k-th return scanned is the walk's k-th when the values are equal: 215 501 matched, 0 not).  IR M3
−35, M2 −3 more, none rising; a sentinel at each return of the final IR found no free a
flow-insensitive run did not, and its control (no binds seen) 754.  Ignoring loops changes 3
programs, none failing: the frees it flips are over-approximations (a call's copy, not its operand).
*Residue (at 3723556f24):* guard off changes 33 programs, 66 guarded hooks.  Why the per-arm leg
(`join_released_per_arm`) declines each: 28 a materialised arm, left to `return_field` whether or
not it can take the exit; 17 the sweep after the arms names a source (`j*_m`); 8 an arm that is a
call; 2 a source viewing another (`handed`); 11 reach no join leg (6 closure records, 4 bind-site
guards in 2552's loops, 1 other).  *Built:* the leg defers to `return_field` only where its source
test admits the exit (`return_field::may_take`, the half of `admit` the scope pass can ask); the
materialised arm then releases per arm.  72 programs change; `return_field` admits the same 18
exits; census IR M3 −172, M2 −4 (18 functions +1: the buffer's entry-witness test now sits in each
null arm, one runs per path), bc M2 −171, M3 −172; guarded hooks 66 → 44, the buffer group 31 → 9.
Left: 23 user locals (`j*_m`, the sweep names a source), the closure records, 2552's bind sites.

**S10 — the write-back deciders accepted for one PR (M).**  Done: the section and its result are in
[p4-design-history.md](p4-design-history.md#s10).
