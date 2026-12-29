<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P5–P8 — the phases cut into steps

The README's phases P5–P8, each cut into steps that can be compared exactly and can go red on
their own ([loft-plan-workflow § Cutting a phase](../../../../.claude/skills/loft-plan-workflow/SKILL.md)).
Every `file:line fn` below was read from the plan's branch; line numbers drift, the function
names do not.  A static replacement here is a hypothesis: the step that builds it is
also the step that can show it false, and a false one stops the phase and goes back to the
owner (README § Phases) — it never adds a mechanism to get through.

## The comparison kit (every step)

No switch inside the compiler checks its own facts; every step is judged from outside.

| Tool | What it answers | Read as |
|---|---|---|
| `scripts/introspect_diff.sh OLD NEW` (and `--c`) | is the emission byte-identical, IR+bytecode or C, per corpus file | `IDENTICAL n/m` from the script's exit, never from a pipe |
| the per-function filter (P5 S1) | the same, restricted to the functions a class list names | P5's gate |
| `make suite ARGS="<cells> --mode both-c"` | the guard cells' values on both backends | hand-computed values |
| `LOFT_STRICT_STORES=1 LOFT_POISON=1`, the leak gate | use after free, re-free, leak | clean |
| `scripts/own_sweep.py --cell <c>` | the store-records checker sees the defect | CLEAN with the cure, CAUGHT with it off |
| `make falsify GUARD=<cell>` | a new cell fails on the build it guards against | a receipt line in the cell |
| `scripts/runtime_lifetime.py --against <prev step>` | the floor falls for the step's rows and rises for none | read `--sites` for moves |

"Plain functions" below means a function whose closure builds are all confined or single-holder
(README § The plain path).  P5's owner condition is that their emission never changes.

## P5 — closure values are values

**Goal.** No count, identity test, liveness test or take-over decides a closure's release: each
closure value has one owner per program point, chosen by the compiler (D1, V1–V3).

**Prerequisites.** P1c (one class per closure build, the plain lowering for confined and
single-holder builds) and P3 (one ownership per local).  P4's function-value convention
(a callee answers its fn-ref parameter, or not, by summary) is used in S6.

**The reading of D1 (owner, settled): uniform values.**  A copy of a closure owns the state its
record owns, whatever the order of its holders' ends.  Sharing between holders is an
OPTIMISATION, made only where no program can tell: a copy whose source is dead after it is a
move, and a closure that is only called is never copied.  Two copies that are both called
after the copy own a state each: 2273 n1, n2, n4 and n7 change answer (`4 4 5`, `4,4,4, 4`,
`4 4 6`, `4 4`) in S9, with c8 and e6.

### Current code (verified)

| Group | Site | What it decides |
|---|---|---|
| M1 raise | `src/parser/fields.rs:3364 fn_ref_field_copy` emits `OpCopyClosure`; callers `expressions.rs:6942`, `control.rs:2950/14434` (`copy_returned_fn_field`) | a kept field read is a sharing copy |
| M1 count | `src/database/closure_share.rs:58 Stores::copy_closure_record`, `:122 share_with_closure_copy`; `allocation.rs:1748` in `free_named` (`release_closure_share`); field `database/mod.rs:566` | the last holder frees |
| M1 C twin | `src/c/loft_keyed.h:1145 loft_copy_closure` (raise); `loft_store.h:304` field; `loft_rt.h:1893` reset, `:2372` in `loft_free_ref` (take back); `store/layout.rs:63` | same, C |
| M5 | `src/scopes/closure_keep.rs:390 closure_keep_stand_down` (`:407` detach, `:423` identity); `:780 fnref_call_rebind` (`:831`, the callee half — P4) | which fn-ref name lets go last |
| M6 | `src/capture_takeover.rs:85 rewrite`, called from `src/scopes.rs:926` | a kept closure takes its argument's store over at each owner release |
| M2-A1 | `closure_keep.rs:55 closure_keep_unless_shared` (63), `:92 closure_keep_detach` (172, 189), `:230 closure_keep_pass_end` (331), `:441 closure_keep_backing` (465), `:565 closure_keep_handover` (593); `get_free_vars.rs:1631 fnref_stand_down` (1698), `:1742 captured_record_stand_down` (1756), `:1930 fnref_holder_stand_down_stmt` (1937), `:1945 record_stand_down_stmt` (1951); `rebound_captures.rs:301 detach_if_held` (303), `:519 release_unless_named` (520), `:693 keep_leaving_captures` (694); `drops.rs:271 adopted_backing_detach` (334); `parser/vectors.rs:2672 emit_lambda_code_in` (2900) | the last name of a loop-built record |
| M2-A2 | `capture_builds.rs:1364 free_unless_leaver_holds` (1398); `owner_handover.rs:117 handover` (120); `capture_adoption.rs:378 detach_shared_names` (391/427/431); `scan.rs:138 owner_slot_give_back` (159), `:309 scan_inner` (799, 863); `scan_set.rs:393 scan_set` (2515) | which coexisting record owns (L-CapOne per run) |
| M2-F | `parser/expressions.rs:5420 keyed_rebind_mint` (5430) | a rebind of a captured keyed local mints while a record shares it |
| M3-G6 | `vectors.rs:2672 emit_lambda_code_in` (2877); `get_free_vars.rs:223 get_free_vars` (817, 1088, 1111); `capture_builds.rs:1317 free_unless_record_built` (1342) | free a displaced capture unless the rebuild refilled it |
| M4 A–D | `capture_adoption.rs:170 cascade_before_record_frees` (173), `:227 patch` (281), `:440 guarded`; `get_free_vars.rs` 1941, 1955; `owner_handover.rs:100 live` (104); `rebound_captures.rs:248 record_live` (252), 522 | is the record's store still allocated |
| M12 | `src/state/mod.rs:1589 State::drop_fn_ref` (the `is_none_or(Store::is_free)` return); `src/c/fnval.rs:330 drop_code`, the emitted `loft_drop_closure`'s `if (!loft_store_live(cx, f.clos)) return;` | a cascade skipped because another path freed the store |

Rules that state the run-time decision: `(L-CapKeep)` (`formal/closures.md:125`, "decided by
store identity", "the closure-copy share"), `(L-CapRebind)` (:172), `(L-CapHeap)` (:72, sharing
past an escape), `(L-CapOwn)` (:99, the take-over clause), `(L-CapOne)` (:147), and @C180
(`DESIGN_DECISIONS_OWNERSHIP.md:387`).  Guard cells: `loft-suite/rules/closures/L-CapKeep/*`
(2273, 2512, 2719 ×7, two unnumbered), `L-CapOwn/*` (1473–2504, 2747 ×5, seven unnumbered),
`L-CapRebind/*`, `L-CapOne/*`; `tests/closure_share_use.rs` (three tests pinning M1's sites).

**Owed here: a store left behind per pass.**  A closure written as an argument, over a local the
loop gives a new value afterwards, keeps no store where the call is the last to use it
(`closure_keep::records_ended_by_call`, loft#3079).  Three forms outlive that call, and each pass
but the first two still leaves the local's old store unreleased; the answers are right.  A build in
a local is released before its next build by an identity test (`release_on_rebuild`), which these
are not given: one owner per closure value settles them.

- the callee is a generator, and the `for` over it gives the local its new value:
  `for x in walk(fn() -> integer { v[0]! }) { v = [i]; }`;
- the callee hands the closure back: `g = same(fn() -> integer { v[0]! }); v = [i]; g()`;
- another argument of the same call gives the local its new value.

The last two are wrong where the elements run a drop hook: the closure owns the value it captured
and releases it when it is built again, while the frame lets go of the loop's own backing only
(`adopted_backing_detach`).  The backing from before the loop still names the released store, and its
elements run their hooks out of it (`LOFT_STRICT_STORES=1` reports the read).  Expected, for
`v = [D 1]; for i in 0..3 { both(fn() { v[0]!.n }, { v = [D i + 2]; v[0]!.n }) } fn() { v[0]!.n }`:
`12 d1 23 d2 34 d3`, then `4 d4` through the returned closure, with no store read after its free.
No cell pins it while it is wrong.

A refusal would take both, at compile time and without a run-time test: a closure over a local whose
elements run a drop hook, handed to a call it can outlive (the callee hands it back) or that binds
the local in another argument, where the loop binds the local again.  For the other argument the
cure to name is a statement of its own behind the call: `both(fn() { v[0]!.n }, n); v = [D n];` is
right on both backends.  A copy taken ahead of the call (`w = v`) is no cure, since a droppable is
not copied.  A closure handed back has no such rewrite yet.  The refusal's reach is not measured, and
it is the owner's call.

### Steps

**S1 — the per-function gate (S).**  `introspect_diff.sh --functions LIST` compares only the
named functions' sections of the IR, bytecode and C; LIST comes from the class line P1c prints
per closure build in `loft introspect` (a report, not a check; if P1c prints none, S1 adds it).
Nothing in the compiler's emission changes.  *Comparison:* the tool against itself (IDENTICAL),
then against a scratch build that changes one op in one confined function (must read DIFFERENT
and name that function), then one that changes a per-run function only (must read IDENTICAL over
the plain list).  *Red if wrong:* either scratch build reads the other way — the gate is vacuous.

**S2 — the census and its prediction (XS).**  Over the corpus and the suite, each P5-group
decider site is tagged with the class of the function that emits it, and each per-run build with
static-order or per-run holders; D1's copy cost is the count of escapes whose source is used
after, and S9's reach is that count plus the copies whose source dies on some paths only (a
field overwritten in one arm, `probes/p5/q2-…` d4): each such program changes answer on the
paths where the source lives.  *Prediction, written first:* no P5 decider in a plain function (P1c removed them); every
2273 n-cell function in the static-order class; c8/e6 of the 2747 cells per-run.  *Red if
wrong:* a decider in a plain function (P1c is incomplete: back to P1c), or a cell in the other
class than predicted (the classification is wrong: stop).

**S3 — an unobservable copy is a move (M).**  `fn_ref_field_copy` keeps emitting `OpCopyClosure`
except where the copy cannot be observed: the source closure is dead after the copy (the host's
field is overwritten, or the host released, before any call through it) — decided PER PATH, and
the move placed on the paths where it holds (question 2): a source overwritten in one arm moves
in that arm only, and on the other paths the copy keeps today's lowering.  There the copy MOVES
the record's owned captures to the copy — a static move at that site — and raises no share.
Every other copy keeps today's lowering until S9 makes it a copy that owns its state.  No answer
changes in this step.  Plain functions byte-identical.  *Cells:* 2273's d3, n3, f1–f5, c5, c6
and k1–k4 with their values unchanged (d3 `4 5 7`); n1, n2, n4 and n7 untouched here (they move
in S9); 2512.  *Red if wrong:* a re-free or leak under strict stores, a value that changes,
`own_sweep` not CLEAN.  `runtime_lifetime.py`: M1 sites unchanged (the code stays), the emitted
`OpCopyClosure` count falls by the moves.

**S4 — V3, the move at the escape (S).**  A factory's closure over a parameter that escapes
(`f = g`, an outer local, a return) at the argument owner's last use takes the store by MOVE at
that statement: the owner slot is filled there and the owner nulled, so its later release frees
null (the value's presence, V1).  `capture_takeover::rewrite` stops asking for those owners; it
still runs for an owner used after the escape (S9).  *Cells:* the 2747 cells' c1/e1 and B10 e1
(`r102`, each hook once), B15 `7702`.  *Red if wrong:* a hook twice or never, a use after free
under poison.  Plain functions byte-identical.

*Record (2026-12-05) — S4 pulled forward for loft#2747 (owner: "fix 2747"), increment 1 built.*
`capture_takeover::escape_moves`: where a factory's argument IS its owner (a record named
directly, depth 0 — not a vector's backing, not a field or element) and that owner is a compiler
temp (a literal's work reference) with an `Owner` or `Captured` hook plan, the escape `f = g` of
a closure `g = factory(O)` known on that path is followed by the move — `OpSetDbRef(closure(f),
own, OpGetDbRef(closure(f), slot))`, then `O = null` (a null into a compiler temp releases
nothing) — and `O` leaves the run-time take-over.  An owner with any other use of a holder (a
return, a field, an argument) stays with the take-over.  `LOFT_NO_ESCAPE_MOVE=1` keeps it all.
- The issue's program answers `101` on both backends with no take-over block (strict stores,
  poison, leak check clean); the 94 closure cells answer as before on both backends.
- Take-over blocks per 2747 cell: parameter 36 → 10, field/element 42 → 30, element 76 → 60,
  except 30 → 18, vector 46 → 46.
- Falsified: a build that drops the owner from the take-over without placing the move answers
  `303` again (the parameter cell's c2).
- Next, in order: (2) a named local as the owner (c3, c8) — needs a null written into a USER's
  local as a move, which `bind_lowering` frees today (`null_reset_of_temp` exempts compiler
  temps only) and which the C writer decides apart (`loft_free_displaced`), so a primitive on
  both backends first; (3) a return as the escape (c4); (4) vector parameters (a buffer emptied
  at each pass's end); (5) field and element owners with their hook plans.  c6 and the other
  writes after the keep stay S9's.  Found on the way, on the tree before this work too: the
  `L-Escape/2749-…` cell panics (`store.rs:4678`) on the interpreter.

*Record (2026-12-05) — S4 increments 2–5 built* (tuxedo-work 2a1768b3fe … df23d7a194).
- **A user's local as the owner** (2): moved with a bare `Value::Null`, which both backends
  treat as a let-go (no displaced free), only where `o` is dead after the escape on every path
  (`dead_after_every`: re-minted, released or unread to the end, a loop's next pass included).
  A bind's target counts as its re-mint (`o = O { … }` names `o` only as the target).
- **A return or an outliving holder as the escape** (3): a bind `g = factory(O)` whose holder
  its statement list never drops — returned, or declared outside `O`'s block — is itself the
  escape, and the move follows the bind.  A holder may hold different owners on different
  paths; each escape takes the owner its path's fact names.
- **A field of the owner** (5a): `mk(o.inner)` at any depth, under the one candidate gate —
  the closure's release runs every hook the owner's would (`Captured`), or the owner's type
  owns nothing droppable.  A moved owner's end skips its drop (the null fails its presence
  test), so an `Owner` plan over a hooked sibling stays with the take-over: the new cell
  `L-CapOwn/2747-a-closure-over-an-unhooked-member-…` loses `d71` when that gate is dropped.
- **A vector or an element as the argument** (4, 5b): a vector names the record local its store
  hangs from (`store_owner`: `w` of `__vdb_1`), and that local is the owner; every user's local
  viewing that store must be dead after the escape too — the new cell
  `L-CapOwn/2747-a-vector-local-still-reads-its-store-…` reads freed memory without that test.
  An element (`mk(vs[0])`) moves under the same hooks gate: a vector whose elements own nothing
  droppable.
- Take-over blocks, mint guards included (their run-time tests), per 2747 cell, from the tree
  before S4: parameter 18 (128) → 1 (8); field/element 21 (148) → 2 (26); vector 22 (126) → 2
  (12); element 24 (148) → 15 (98); except 15 (100) → 8 (58).  Every closure cell answers as
  before on both backends (strict stores, poison, leak check); the issue's program answers
  `101` with none.
- Falsified: no move placed → a use after free (field cell) and `303` (parameter cell).
- **The records' half** (after PR #2770's first run, where the records ratchet read 68 findings
  in the 2747 cells and the move went opt-in): an owner leaves the take-over only where a move
  is placed for it (a holder that never escapes keeps it); the records read a "capture escape
  move" block that does the hand-over as the owner's store handed on, and from then on the
  owner's re-mint ends no alias and its free, plain or guarded, reads as the store handed on
  (STORE_RECORDS.md § The record, *Call, factory*).  All seven 2747 cells read CLEAN under
  `own_sweep --cell` with the move on; a build whose block drops the hand-over reads CAUGHT
  (field, parameter and vector cells).  The move runs by default again.
- **What stays is S9's**, by kind: an owner used after the escape (the parameter cell's c6,
  the field cell's c8, the vector cell's c1, the new vector cell), and an owner whose end still
  owes hooks the closure does not run (the `Except` and `Element` plans: the element and except
  cells, the unhooked-member cell).  Each needs the copy at the escape that S9 makes (V3): a
  move there would skip a hook or free a store that is still read.

**S5 — the loop keep is a move (M).**  A record built in a loop pass and kept in an outer local
(`if i == 1 { f = g; }`) moves into that local at the keep; the displaced value of `f` is
released at the rebind, and a pass nobody kept releases its record at the pass end, as
`(L-CapKeep)`'s block rule already says.  Captures borrowed from the living frame stay borrowed
(k1).  Removes the M2-A1 and M4 sites of `closure_keep_unless_shared`, `closure_keep_detach`,
`closure_keep_pass_end`, `closure_keep_backing`, `closure_keep_handover`,
`closure_keep_stand_down` (M5's `:407`), `fnref_stand_down`, `fnref_holder_stand_down_stmt`
(1937, 1941).  *Hypothesis to falsify first:* a keep inside an arm needs no run-time fact,
because the move nulls `g` in that arm and `g`'s pass-end release frees what `g` still holds —
the record on the passes that did not keep it, null on the one that did.  *Cells:*
`L-CapKeep/2719-*` (7), `each-run-of-a-build-in-a-loop…`, `a-kept-closure-shares…`; confine
probes c1–c3, e1–e3.  *Red if wrong:* any of them under strict stores; a change in a plain
function.  `(L-CapKeep)`'s "decided by store identity" sentence is restated here.

*Record (2026-12-24) — S5 increment 1 built: a bind nothing reads after is a move.*  In a frame
that builds no closure record itself and has no `&fn(…)` parameter, whose fn locals are only bound,
called and returned, each `f = g` with `g` dead after it leaves no two names for one closure
(`closure_keep::binds_all_move`; `scope_closure_keep.loft`).  The frame then needs no store test:
the rebind releases what `f` held, and `g` is nulled by the bind.  One bind that fails the test
leaves the whole frame as it was.  `LOFT_NO_KEEP_MOVE=1` moves none.  Guards:
`tests/closure_bind_move.rs` (the emission) and the cell `L-CapKeep/239-a-closure-kept-by-a-bind-…`.

*Increment 2 built: a build is a move into the local it is bound to.*  In such a frame a build
`g = fn() {…}` hands its record to `g`: the statement after it empties the record local, and the
backing of each vector literal the record captured (`builds_all_move`, `closure_keep_moved_build`).
The hypothesis holds: the keep in an arm needs no run-time fact, and a pass that does not reach the
build leaves the literal with the frame.  Declined, each because the store then has a second name:
a capture, or a view of it (`y = x[0]`), read after the build; a capture that is no literal of the
frame's own; a closure that answers a generator, whose frame reads the captures after `g` moves on;
and a frame that yields, because a generator stopped early does not release what its fn locals
hold.  Gate: 23 functions change, their store tests go from 405 to 5, none of the 557 protected
ones.  Guards: `tests/closure_bind_move.rs` and `L-CapKeep/239b-a-closure-built-in-a-pass-…`.
A capture that outlives the loop, kept on one pass (`probes/p5/kept-capture-of-the-frame.loft`),
runs right and stays as it was, but the static checker reports three faults in it that no run has:
the copy replaces that lowering, and the probe is to read clean then.
*Increment 3 built: a frame that yields, a struct, a name bound again.*  A stopped generator
releases what its fn locals hold (P6 S0), so a frame that yields takes the static move too.  A
struct built in its local (`d = D { n: k }`) moves as a literal does, and a source bound again
without being read counts as dead, on each path: `dead_after_each` walks the statements, arms and
passes from the move (`closure_keep::Moved`).  A closure that answers a generator moves with its
captures, because P6 S0 keeps it until the handle ends, and a call that only calls the closure is
lent it.  Over the 251 coroutine and closure cells the emitted deciders fall: M2 by 198, M4 by 16,
M3 by 9, M5 by 2.  Two functions ask more than before, both a wrong answer until S0: a closure with
a second name, and one bound again in a loop that may run no pass.  Both want the copy.
Next: (4) a keep whose source or capture is read again, which needs the copy (S8).

**S6 — rebinds and rebuilds (M).**  A whole rebind of a captured local (`(L-CapRebind)`) and a
rebuild of a closure that displaces its captures decide from P3's per-local ownership fact:
a rebind after a build in the same path mints fresh and leaves the record its store; a second
rebind finds the local owning its own store and replaces in place.  Where P2/P3 leave the two
states joined, the lowering mints in both (an extra store, unobservable) and the displaced store
is released in the arm that owns it (P2's per-arm placement).  Removes M2-F
(`keyed_rebind_mint`), M3-G6 (`emit_lambda_code_in` 2877/2900, `get_free_vars` 817/1088/1111,
`free_unless_record_built` 1342), `rebound_captures.rs` (303, 520, 522, 694, `record_live` 252),
`record_stand_down_stmt` (1951/1955), and M5's callee half if P4 did not already.  *Cells:*
`L-CapRebind/*`, `L-CapOwn/a-rebind-releases…`, `a-rebuild-in-a-loop…`, 2354, 2284.  *Red if
wrong:* a capture reads the rebind's value (should read the build's), a leak of the first fresh
store.  `(L-CapRebind)` restated without "decided by identity".

**S7 — one owner among coexisting records, per path (M).**  `(L-CapOne)` is already static
per program text; its run-time half picks the owner when the leaver is known only per run.
With S4–S6 every leave is a move at a statement, so the leaver is known on each path, and the
owner is the record built on that path.  Removes M2-A2 (`free_unless_leaver_holds`,
`handover`, `detach_shared_names`, `owner_slot_give_back`, the two `scan_inner` tests,
`scan_set` 2515, `adopted_backing_detach`, `captured_record_stand_down`) and M4 A–C
(`cascade_before_record_frees`, `patch`, `guarded`, `owner_handover::live`).  *Cells:*
`L-CapOwn/1473, 1474, 1476, 1606, 1609, 1610, 2352, 2487, 2504`, the unnumbered `L-CapOwn`
cells, `L-CapOne/*`.  *Red if wrong:* a hook twice or never, a leak.

**S8 — V2 for per-run holders; M1 deleted (M).**  `OpCopyClosure` copies the stores the record
owns and borrows what it borrows; no share is raised anywhere, so the count goes:
`closure_share.rs`, `ClosureShares` (`database/mod.rs:566/964/1833`, `allocation.rs:3255`), the
`release_closure_share` branch of `free_named`, the C field, its reset, its take-back in
`loft_free_ref` and its raise in `loft_copy_closure`, `store/layout.rs:63`.
`tests/closure_share_use.rs` asserts the names are absent (P8 widens it).  *New cells, each
`make falsify`'d against the S7 build:* s2 (a copy kept in a `vector<fn>`), s3 (a returned tuple
member), x1 (a callee replaces the field the caller copied), s7 (a copy kept by a generator) —
each is a shipped defect today (corruption, use after free, leak) and sound after.  *Red if
wrong:* those cells, or any 2273 value moving (S3 kept them shared).  `(L-CapKeep)`'s
share-count paragraph restated as V2.

*S8, what is known before it is built.*  Its failing programs are `probes/p5/copy-*.loft`, each
with the answer it is to print, or the rule that refuses it.  Refused, each with its way out: a call's
answer that is the argument on one arm, and a lambda that answers a closure it captured (`@C219`); a
local displaced while its pass still calls a lambda over it (`@C218`).  What is left: `copy-d1`,
`link = param` (loft#3403), and `copy-f3`, an answer over a closure of the pass, kept from the loop.  D-cor-6's two shapes are in `formal/coroutines.md`.  The copy is one compiled
function per closure record, the mirror of the record's `OpDropAll`: a new record, the bytes
copied, then a copy of the store behind each slot the drop cascade frees, the other slots shared.
It is derived AFTER `capture_adoption` has settled which captures a record owns, since that pass
edits and retires cascades.  A value whose lambda the text does not name reaches it through an
operator that dispatches by the lambda's number, as `OpDropFnRef` does.  `_OpCopyAll` is another
thing: it runs `operator copy` hooks on members a copy already made.

*The copy's shape: generated functions, no operator.*  `scopes/capture_copy.rs` already copies a
closure of plain captures inline, with operations every backend has: `OpDatabase`, `OpCopyRecord`,
and a test of the lambda's number (`FnRefDnr`) that picks the record type.  Both bytecode writers
and both C writers also build a fn value from a number and a reference known only at run time (the
`fn_ref_field_read` block).  So an operator beside `OpDropFnRef` is not needed:
1. **`<record>_OpCopyClosure(self) -> reference`**, one per closure record that is copied: a new
   record, the bytes copied, and per captured store, under the guard the drop cascade has
   (`OpConvBoolFromRef(OpGetDbRef(self, off))`), a copy of that store written into the slot.
   `mark_borrowed_captures` strips a borrowed slot's walk from the cascade by that guard
   (`scrub_slot`, `guard_on_owner`); it strips the copy by the same call, so the copy and the
   release cannot disagree about what a record owns.
2. **A chooser per fn type**, `if FnRefDnr(f) == L1 { … } else …` over the program's lambdas of that
   type, for a value whose lambda the text does not name; a value without a closure is answered as
   it is.  In a per-file build it belongs to the unit that sees the whole program, as the dispatch
   of `loft_drop_closure` does.  Not probed yet.
   Both are made only for a program that places a copy: made for every closure, they would change
   what a program without one compiles to, which P5's identity gate forbids.
3. **Placement**, in the scope pass, always in a function that sees what the closure captured: the
   CALLER of a function that may hand its argument back; a lambda that answers a closure it
   captured; a local whose closure another name holds (`h = f`, a capture) before a `&fn` link to
   it is written through.
Every copy is placed where the compiler knows two owners are needed: nothing is counted or compared
at run time.

*Where a copy may not go (measured on both backends, prototypes on the Rust side).*  A copy has its
own stores, so a later write to the original does not reach it, and (L-CapHeap) says a closure sees
the writes of a frame that is alive.  Two placements answer wrong where the program is right today:
- **where the outer closure is built** (`copy-t1`, `copy-t3`): nothing has escaped yet;
- **in the callee's arm** (`copy-e6`, `copy-f2`, `copy-f3`): `either` cannot know whether the frame
  behind the closure it was lent is alive.  A lambda's record type says who releases a store, not
  whose variable it is, so "copy what the record owns" is not enough there.

*The placement that holds: the caller hands over a copy, the callee owns it.*  A moved variant
(`src/variants.rs`) already owns a closure parameter and releases it on the exits that do not answer
it, and `takes_closure` already makes its answer the caller's.  With the copy written by hand at the
call every answer is right and nothing is freed twice; `copy-g1`, `copy-g3` and `copy-g4` leak only
the closure `either` made, because the shared body is called.  The caller copies only a closure that
captured no variable of a living frame; any other keeps today's route until its case is designed.

*A loop's kept closure is not a first use.*  `copy-a-kept-closure-*.loft` are refused today.  Their
copy belongs at the keep and must own what the original borrows, and release follows the lambda's
number, so the copy needs a lambda of its own.  Written by hand as a factory it is right.

*What a slot holds.*  A captured `P` and a captured `vector<P>` have the same slot type, but the
build names the captured local, whose type tells them apart: no new stored fact.  An owner slot
`p__own` beside `p` is the same store, copied once and written to both.

*Build order.*  (a) built: an argument that is a closure nobody else names goes to the moved variant
(no copy: `copy-g*`), where a call or every arm of a branch makes it; a lambda written in the
argument still takes the shared body; (b) built: the caller's copy of a named closure from a factory
(`copy-a1`, `copy-a2`; `src/closure_copy.rs`), where the call's answer has no name.  The copy is a
function made from the factory (`<key>@cc`).  It declines a lambda that writes a capture, answers a
store or builds a closure, and a capture that is a view, holds a hook, a key order, a reference or a
closure: a copy of those would be told from the original, so they wait for S9;
(c) the chooser, for a lambda known by number; (d) the link.  The lambda's answer is refused
(`@C219`), and with it the callee that may hand its argument back or make its own answer.

*Owed across files.*  A per-file build has no moved variant of another file's function
(`variants::in_reach`), so `lib::lend(true, lib::made(4))()`, where `lend` may hand its argument back,
leaks its answer under `--native` and nowhere else.  A callee that only calls its argument is right:
its header says so (`ONLY_CALLED`).  The unit of the callee has to emit the variant, or its header
say that the caller's unit must.

*The loft checker reports fewer findings than Rust's.*  With the cures on both report nothing for the
`L-CapOwn/2961*` cells.  With each cell's own cure off, the loft port misses the findings Rust gives in
`n_s_cond_build` (2961k) and `n_struct_written_twice` (2961i), and it reports two more in each of the
2886 and 2889 cells.  One cause is known: the port
does not follow a factory's captures (`factory_shared`) at all.  Open: port parity with a cure off.

*The copy at the end of a pass (loft#3002).*  Two closures of a loop pass capture one value and both
may outlive the pass, in two structs or in one that moves on.  During the pass both borrow, so a
write after the build is seen; when the pass ends each struct whose closure owns nothing gets a
copy, and the pass's own store stays the frame's to release (`src/scopes/pass_handover.rs`,
`LOFT_NO_PASS_SETTLE`; `L-CapOwn/3002-*`, `L-CapOwn/3002b-*`).  Where both closures go to one struct
name that never moves, no copy is needed: the frame keeps the store (`L-CapOwn/2961m`).
**Left for S9 (owner):** the same shape where a closure writes the value.  A copy is seen there
(`probes/p5/3002-two-struct-names-and-one-closure-writes.loft`, and `h.f(90)` then
`j.f(0)`: 90 shared, 2 with copies), so the structs keep sharing and the leak stays reported until S9
changes all such programs together (`L-CapHeap/3002c-*` holds the shared answers).  A captured struct
is taken from the pass there: released with the pass, it was read after its end (5175 for 32090).
A closure that answers the value whole (`fn() -> P { x }`) leaks in the same way; its answer is a copy
already, so nothing but the gate (`only_reads_captures`) keeps it from the copy at the pass's end.
The checker reports the leaks and the released store with the cure off.  It says nothing where the
pass refills its store in place under an older closure (303 for 103): no store ends wrongly there, a
value is overwritten.

*A write through a link waits for the third placement.*  The callee can release what `f = v`
displaces only if every caller's local is that closure's one owner; after `h = f` it is not.
A lent parameter cannot be the local: linking one is refused.  Failing until then: `f = made(j)`
through a `&fn` parameter, once, in a loop, twice, under a condition, and through a local link.

*The copy alone does not cure loft#2929.*  With the copy written out by hand in each program, no
store is freed twice and every answer is right, and five still leak.  Three releases are missing
beside it.  (1) The answer of a call that was lent a closure: built, `answer_is_the_callers`,
the callee's body saying the parameter is only called.  (2) `f = v` through a `&fn` parameter
releases nothing it displaces.  (A call through the link used to release the closure it called;
it borrows it now, `L-CapOwn/2929t-…`.)  (3) The answer of a call through a function value (`h()()`): it may
be a closure `h` captured, so it is the caller's only once a lambda answers a copy of what it
captured.  A callee that hands back a parameter in one arm and a closure of its own in another
(`if c { made(9) } else { f }`) copies the parameter in that arm; its answer is then the caller's
on every path.

**S9 — the meaning change: a write after the keep is not seen (S).**  An escape whose source is
used after it COPIES at the escape (V3); the rest of `capture_takeover.rs` goes with its call at
`scopes.rs:926` and `LOFT_NO_CAPTURE_TAKEOVER`.  It takes over loft#2747's remainder (closed
into this plan): every 2747 shape S4's move leaves on the take-over (§ S4 records, *What stays
is S9's*) answers with no take-over block after S9.  *Cells re-asserted:* the 2747 cells' c8 and e6
(`r105` → `r102`; with `&` the old answer stays, a new cell shows it), plus the 2273 cells n1, n2, n4 and n7
(uniform values: each copy owns its state), plus a copy whose source dies on one path only:
`probes/p5/q2-a-copy-whose-source-dies-on-one-path.loft`'s `d4(false)` (`4 5` → `4 4`; `d3` and
`d4(true)` keep `4 5 7` and `4 7`), graduated as a cell beside 2273's.  `(L-CapOwn)`'s take-over clause and `(L-CapHeap)`'s
sharing past an escape restated; @C180 marked superseded by the D1 entry; the PR carries
`freeze:broken`; a CHANGELOG line: *a closure kept past the owner of a value it captured no
longer sees writes made to that owner after the keep; capture with `&` to share it.*  *Red if
wrong:* any other cell moves.

**S10 — the closure skips become the re-free check (XS).**  `drop_fn_ref`'s `is_free` return
and `loft_drop_closure`'s `loft_store_live` return go: a closure store freed before its own
cascade is a re-free, reported by the existing `@FR-H-FreeTwice` detector (`free_named`'s
already-free branch, `loft_refree_fail`) — no new run-time error.  *Comparison:* the full suite
`--mode both-c` and the corpus under strict stores.  *Red if wrong:* a re-free fault names the
path S3–S9 left releasing early.

P5's gate holds at every step: S1's tool over the plain list reads IDENTICAL, IR and `--c`.

## P6 — generators: the static owner (D3, A1)

**Goal.** No hold count decides when a generator frame, or an argument it was handed, is
released: among its holders the one the compiler proves lives longest owns, the others borrow.

### Current code (verified)

| Group | Site | What it decides |
|---|---|---|
| M9 count | `src/database/allocation.rs:1045 Stores::hold_for_frame`, `:1061 release_frame_hold`, `:1086 orphan_if_frame_held` (called in `free_named` at 1742), `:1099 detach_if_frame_held` (called by `state/io.rs:984 alloc_record_prefill`, 1020); fields `store.rs:751 frame_holds`, `:753 orphaned` | a caller's free only orphans a store a frame holds |
| M9 take | interpreter `state/mod.rs:2416 hold_arg_stores`, from `:2492 coroutine_create`; C `src/c/body/generator.rs:592 write_creator` emits `loft_hold_for_frame` (618) | every generator call holds every heap argument |
| M9 C | `loft_rt.h:3105 loft_hold_for_frame`, `:3113 loft_release_frame_hold`, `:2349 loft_free_ref` (orphan at 2366), `:2046 loft_database` (2051) | same, C |
| M9 readers | `allocation.rs:1195` (content swap), `:4672 reset_pool_root` (4678); C `loft_swap_in` (4743), `loft_database_room` (5796), `loft_reset_pool_root` (8762) | an optimisation skipped on a held store |
| M10 | `OpCoroutineRetain` (`default/02_files.loft:1175`), emitted by `src/scopes/handles.rs:180 retain_shared_handles`; `state/mod.rs:2890 coroutine_retain` (also counts vector-cursor holders, `cursor_counts`), `coroutine_host.rs:196`; `CoroutineFrame.holds` (`state/mod.rs:509`); `free_coroutine` (2193, the `holds > 1` return at 2197); `loft_gen_free` (`loft_rt.h:3123`, `holds > 1`) | the last holder frees the frame |
| M12 | `free_coroutine`'s owned-store loop (`state/mod.rs:2236`): skips a store no longer live | a local the generator's own scope already freed |

Rules: `(G-Arg-Rebind)` (`formal/coroutines.md:80`, "released when both the frame and the
caller's scope are done with it"), `(G-Hold)` (:229, "the frame is released with the last").
Cells: `rules/coroutines/G-Hold/*` (6), `G-Arg-Rebind/*` (3), `G-Arg-Share/*`; probes `d3/g1–g6`.

### Steps

**S0 — the closure a generator reads has an owner that lasts (built 2026-12-24).**  `(G-Call)`
says a capture lives as long as the handle, and nothing kept it: `f = mk(1); h = f(5); f = mk(9);
h#next` read a released store.  D3's rule applied to the closure a frame reads, before the scan
places any release (`src/scopes/called_closures.rs`): the name, where it lasts as long as the
handle; a waiting local of the handle's block (`__fwait_N`), where the name is bound again; the
frame (`OpCoroutineAdopt`), where the handle leaves and nothing reads the name after the call.
Declined, D-cor-6: the name or a capture is read again while the handle leaves — P5 S8's copy.
With it, a generator stopped early releases the closures its fn locals hold
(`gen_facts::stopped_fn_locals`), but for one asked about by store identity.  Cells:
`G-Call/a-closure-a-generator-reads-…`, `G-Hold/a-generator-stopped-before-its-end-releases-the-closure-…`.

**S1 — the probes become cells (XS).**  g1–g6 move into `G-Hold`, `G-Arg-Rebind` and
`G-Arg-Share` with today's values (`6`; `6 1`; `33`; `1 20 3 40`; `a1 b2`; `8`), both backends,
strict stores; each `make falsify`'d against a scratch build without the hold (g4/g5 also
against `LOFT_NO_HANDLE_RETAIN=1`).  *Red if wrong:* a cell that passes with the hold gone is
vacuous and is rewritten before S2.

**S2 — confined generator calls borrow (S).**  P1c's classification applied to `iterator<T>`
values and generator calls: a call whose iterator is confined to the caller's scope and whose
heap arguments are not rebound while it lives (g1, g4, g6) uses a creator that takes no hold;
the scope order already releases the iterator before the argument.  A generator called both
ways gets one creator per use (D2's rule): no flag reaches the frame.  Programs without a
generator: whole-corpus IDENTICAL.  *Cells:* g1, g4, g6, `G-Arg-Share/*`.  *Red if wrong:* a
use after free under poison (an argument released before the frame's last advance).

**S3 — a rebind while borrowed waits in the caller (S).**  `v = …` while a confined iterator
over `v` lives moves the displaced value into a hidden local of the iterator's scope, released
after the iterator's end — a placed release.  `detach_if_frame_held`'s use in
`alloc_record_prefill` and the orphan branches in `free_named`/`loft_free_ref` stop being
reached.  *Cells:* g2 (`6 1`), `2067-a-caller-rebind…`, `a-re-minted-buffer…`.  *Red if
wrong:* the frame reads the new value, or the old one leaks.

**S4 — an escaping iterator takes its arguments by move (S).**  An iterator that is returned
or stored in a longer-lived holder (g3) takes its heap arguments by move at the call (the
by-move creator); the frame's end releases what it owns.  `(G-Arg-Rebind)` restated: the
frame borrows from a caller that outlives it, or owns what was moved in.  *Cells:* g3 (`33`),
`a-vector-cursor-or-generator-outliving-its-caller…`.  *Red if wrong:* a leak, or the
caller's later use of a moved argument (a refusal the cell expects).

**S5 — the hold readers, then M9 deleted (M).**  The four optimisation gates that read
`frame_holds` read a static fact instead: the compiler does not apply the content swap or the
pool reset to a store a live iterator's deps name (unverified: which ops reach `swap` and
`reset_pool_root`; S5 starts by listing them).  Then the count goes: the two fields,
`hold_for_frame`, `release_frame_hold`, `orphan_if_frame_held`, `detach_if_frame_held`,
`is_frame_held`, `hold_arg_stores`, the C twins and `write_creator`'s hold line.  *Comparison:*
IR IDENTICAL between S4 and S5 builds outside the gated ops; suite.  *Red if wrong:*
`G-Arg-Share` (a mutation seen at the next advance) or a swap that moved a borrowed store.

**S6 — several handle holders (M).**  `retain_shared_handles`' cases become static: a second
holder in the same scope borrows (g4: `w` ends before `h`); a holder that outlives the source
takes by move and the source becomes a view (g5, from a callee summary "stores its handle
parameter in another holder", the sibling of `(L-Escape)`'s "callee keeps its parameter"); a
handle handed to a generator is borrowed by its frame when confined, moved otherwise.
`OpCoroutineRetain`, `CoroutineFrame.holds`, the `holds > 1` returns, `coroutine_retain` (and
its cursor-holder counting) go.  `(G-Hold)` restated: each frame has one owning holder.
*Cells:* g4 (`1 20 3 40`), g5 (`a1 b2`), `G-Hold/*`.  *Red if wrong:* a frame released while a
holder advances it, a moved handle read again.

**S7 — the frame skip becomes the re-free check (XS).**  The generator's scope exit nulls the
slot of each local it frees (a release nulls its source, V1), so `free_coroutine`'s walk finds
null and its `live` skip goes; a freed store there is a re-free for the existing detector.
*Cells:* the early-`break` generator cells (loft#835; unverified cell names), `G-Own/*`.
*Red if wrong:* a re-free fault.

## P7 — references inside one store (D5)

**Goal.** A `reference<T>` write is admitted only where the compiler proves the target a place
in the holder's own store; every other write, copy or hand-off is refused where it is written,
and nothing decides a link's lifetime at run time.

### Current code (verified)

| Piece | Site |
|---|---|
| the analysis | `src/scopes/stored_refs.rs:126 stored_reference_homes`; the walk's `:950 write`, `:1157 copy`, `:767 root`, `:818 home`, `:832 chain`; the callee summary `ParamPair` (:37) |
| its verdicts | `Hoist` (:49) → `:350 insert_hoists`; `Place` (:61) → `:386 apply_places`, `:475 keep_placed_results`; `Evacuation` → `:202 insert_evacuations`, with the M2-E guard `:295 not_evacuated` |
| where it runs | `src/parser/match_fields.rs:1863 check_reshape_under_reference` (the refusal is a `diagnostic_at!` `Level::Error` at the write's line); `scopes.rs:920/923` |
| the copy-out | `OpEvacuate` (`default/01_code.loft:2101`), `src/database/structures.rs:4878 Stores::evacuate`, C `loft_rt.h:8685`, `c/body.rs:11722/11911`; `LOFT_NO_REF_HOME` (`keys.rs:2849`) |
| the cascade test (M2-E) | `src/parser/definitions.rs:11082 push_field_releases`: `if OpDistinctStore(field, self) skip else <hook>` for a pointer field (≈11116) |
| the views | `hash_sorted`, `hash_unsorted`, `radix_sorted`, `trie_prefix`, `spatial_range` (`default/01_code.loft` 1869–1913), each a fresh `vector<reference<T>>` in a store of its own, emitted by `parser/collections.rs` (~4740) for `for e in h` and the slices |

Rules: `(H-RefHome)` (`formal/heap.md:368`), `(H-RefSet)` (:384), `(H-Removed)` (:358).

### The proof the compiler makes

`store_root(x)` follows `Function::tp(x).depend()` from a place's root variable (`Walk::root`)
to the variable that owns the store — the end of `Walk::chain`, a parameter included.  A write
`h.f = t` (`OpSetDbRef` into a user's `reference<T>` field) is **admitted** iff
`store_root(root(h)) == store_root(root(t))`: the same local, or the same parameter.  So
`b.items[i].next = b.items[j]` and `g.root = g.nodes[0]` are admitted; a link between two
locals (`a.next = tail`), between two parameters, to a literal or a call result (each mints
its own store) is refused.  A value read through another link (`h.r = g.r`) names a place in
`g`'s store, so it is judged as `g`.  Each write is judged in its own function: the callee
summary goes, because a callee linking two of its parameters is refused in the callee.  A
copy of a record whose reference fields are not statically null into another store
(`out.hs += [h]`) is refused at the copy; a literal with a null link is admitted.

**The refusal** stays where it is raised today — `Walk::write`/`Walk::copy`, reported by
`check_reshape_under_reference` at the write's line — with this text (no plan tags):

> `a.next` would link to a record in another store: a `reference<L>` can only link records
> that live in the same store as the holder. Keep the records in one collection and link
> them there (`list.nodes[0].next = list.nodes[1]`), or give the field the type `L?` so the
> holder owns its own copy.

### Steps

**S1 — the admission rule measured (XS).**  A temporary probe at `Walk::write` (uncommitted, as
D5's own count was) prints the verdict per write over the 92 programs that declare a reference
field.  *Prediction:* the 4 in-store programs all admitted, the 54 cross-store all refused, and
no admitted write reaches `Hoist`, `Place` or `Evacuation`.  *Red if wrong:* an in-store write
the deps cannot prove (the proof needs widening: back to the owner before S3).

**S2 — in-store cells (XS).**  New cells under `H-RefHome`, hand-computed, both backends: an
element linked to an element of one vector field; a holder's field linking an element of its
own collection; a parameter's collection linked internally; a target removed reads null
(`H-Removed`); a `for e in h` element linked to another record of `h`.  They pass today and
must pass after every later step.  Every probe r1–r7 is a cross-store shape, so none of them is
among these.  *Red if wrong:* a cell fails today (the admitted shape does not work yet).

**S3 — the meaning change: the refusal (M).**  `Walk::write`/`copy` apply the proof above and
refuse the rest with the message; the `ParamPair` summary goes.  The 54 programs are rewritten
in an in-store spelling or become refusal cells (`@EXPECT_ERROR`; r1–r7 among them).
`(H-RefHome)` restated as the in-store rule; `freeze:broken`; CHANGELOG: *a `reference<T>`
field now links only records in its holder's own store; a link to another variable's record is
refused — keep linked records in one collection, or use a `T?` field to own one.*  *Red if
wrong:* an S2 cell refused, or a program outside the 54 refused (S1 under-counted).

**S4 — the home machinery deleted (S).**  `Hoist`/`Place`/`Evacuation`, `insert_hoists`,
`apply_places`, `keep_placed_results`, `insert_evacuations`, `not_evacuated`, `OpEvacuate` and
`Stores::evacuate` with its C twin, `mark_ref_home`, `LOFT_NO_REF_HOME`.  *Comparison:*
whole-corpus `introspect_diff.sh` S3 → S4, IR and `--c`: IDENTICAL, since after S3 no program
reaches them.  *Red if wrong:* any DIFFERENT file names a reach S1 missed.

**S5 — the cascade never releases through a link (S).**  `push_field_releases` emits nothing
for a pointer field (the `__closure_` capture release stays unconditional, unchanged).  The
target's hooks run once, by the collection or `T?` field that owns it.  *Comparison:* the
diff touches only cascades of types with a reference field.  *Cells:* S2's, with hook counts;
the remaining `H-RefHome` cells.  *Red if wrong:* a hook twice or never, a leak.

**S6 — the views are views (S).**  The scratch of `for e in h` and of the slices is typed with
deps on the collection, so an element read from it is a place in the collection's store
(admitted as a link target inside that store) and the scratch cannot outlive the collection;
its own store is released by its loop, a placed release.  *Cells:* S2's `for e in h` cell, a
refused write of such an element into another store's holder.  *Red if wrong:* a refusal of
the in-store case, or an admitted cross-store one.

## P8 — the end state

**Goal.** Nothing in the register remains outside § Allowed, and a guard keeps it that way.

**S1 — the remaining skips become checks (S).**  Read the diff of P4–P7 for every liveness skip
left (M12 has no pattern): the closure and frame skips went in P5 S10 and P6 S7; the stale
`fnref_bufs` skip goes with M11 in P4.  Each one left is removed so that a freed store reaches
the existing `@FR-H-FreeTwice` detector.  *Red if wrong:* the suite and the corpus under strict
stores, both backends.

*Record (2026-12-05), the case the skips guard.*  `drop_fn_ref`'s skip
(`src/state/mod.rs`, the `is_none_or(Store::is_free)` return) sits at the ENTRY of a closure
record's drop cascade — the release a closure value takes at its holder's end, `OpDropFnRef(f)`
— and fires only when that record's store is already free, that is, when the compiler emitted
two releases for one record.  Measured with a logged skip over all 3,784 programs (suite,
attic, corpus) on the interpreter: no program reaches it.  Its positive control does: probe
`confine/c1` under `LOFT_NO_FNREF_STAND_DOWN=1` (a known double release) skips the cascade on
the lambda's record and the re-free fault then reports the free.  What `@FR-H-FreeTwice`
refuses is the release CALL of a store already marked free (the allocation table untouched);
the cascade's reads before it, and a stale free whose slot was handed out again, are not
refused, and a strict-store run (no slot reused) is what reports those.  The owner's ruling:
the case is hypothetical — a compiler defect, caught by the strict-store runs of S1's red line —
so the plan stands, with no production detector kept for it.  Found on the way and fixed
(loft#2767, owner: a production run never exits, an internal error included): the C runtime's
`loft_refree_fail` exited in a production run; it now logs `[store_freed_twice]` and refuses, as
the interpreter does (`panic_halts_both_backends.rs`).

**S2 — the guard (S).**  `tests/closure_share_use.rs` becomes the guard that forbids every
pattern in `scripts/runtime_lifetime.py`'s `MECHANISMS` in `src/` and `default/`, except the
rows § Allowed names (read from `RUNTIME_LIFETIME.md`'s Allowed table, so an acceptance is a
doc row, not a test edit).  `make falsify` with a scratch build that adds one `OpDistinctStore`
emitter, and one that adds a `frame_holds` field.  *Red if wrong:* either scratch build passes.

**S3 — the register closes (XS).**  `runtime_lifetime.py --against origin/main` reads zero for
M1–M6 and M8–M13; the emptied rows move to `RUNTIME_LIFETIME-history.md` (created; the
companion does not exist yet); M7 keeps its zero row; the fault-path unwind tables stay as the
§ Allowed row with their @C decision; M14/M15 as P0 classified them.

## Open questions

1. *(Settled by the owner: uniform values — n1, n2, n4 and n7 change answer in S9.)*
2. **Is a borrowing copy plus a static move at the overwrite (S3) "a copy owns its state"?**
   It is unobservable only while every holder's end is static; the owner confirms that the
   semantics of a static-order copy is sharing.
   ANSWERED (owner, 2026-12-05): yes — S3's move implements D1's uniform values (a copy owns its
   state), it is no second meaning; sharing is never the meaning, only an unobservable
   optimisation (the question's last clause predates D1's settled reading).  The condition holds
   PER PATH: a source that dies on some paths only moves on those, and on the others the copy
   changes answer in S9 like n1 (`probes/p5/q2-…`: `4 5 7 | 4 7 | 4 5` today on both backends,
   `d4(false)` → `4 4` after S9).
3. **The re-free detector as P8's "check that fails the run"**: it is the existing
   `@FR-H-FreeTwice` fault (`LOFT_ALLOW_REFREE=1` turns it off), not a new run-time error —
   confirm this squares with the no-run-time-errors ruling (C80).
   ANSWERED (owner, 2026-12-05): stick to the plan — S1 as written.  The skips guard a
   hypothetical case: only a compiler defect reaches one (S1's record), and no detector or
   production branch is added for it.
4. **An identity test that decides no lifetime** (`(R-Alias)`'s versioned clause compares a
   parameter's store with a buffer's): S2 of P8 forbids `OpDistinctStore` outright, so those
   need either a different op or an Allowed row — P0's classification decides.
5. **P7's copy refusal** (a record with a non-null link copied into another store) may refuse
   ordinary binds of such records; P2-R1 elides most bind copies, but S1 measures how many
   remain before S3 commits to it.
6. **The views' scratch store**: S6 keeps a separate store typed as a view; the alternative
   builds it inside the collection's store (no crossing at all, but a write into a `const`
   collection's store).
7. **One creator per use (P6 S2–S4)** doubles the creator of a generator called both confined
   and escaping; P0's census counts such generators before S2.
8. **P6 S5's swap and pool-reset gates**: which ops reach them is unverified; if a gate is a
   run-time choice the compiler cannot make, it is a P6 stop, not a new test.
