<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 — remove the run-time lifetime mechanisms

## Status

**The rest of this plan comes after [@PLN254](../254-rust-out/README.md) (owner).**  Its design stands; what is
left is the planning of its phases.  They are then built once, in loft alone.  Until then a defect of this kind is
cured by itself, and no new run-time decider is added for it.

**Two names for one record is another problem, and has its own design:**
[two-names-one-record.md](two-names-one-record.md).  It is about where a write lands, not about who releases,
and its answer is a comparison of what is there, which is no decider.

Active (2026-12-10): P0, P1, P1c and P2 done (P2's last step moved to P4 S9).  P3 in progress:
S1–S3 built, S4 folded into S5, A2 decided for the mixed local; S5 and S6 left.  P4 in progress:
S1–S6f and S5c built; S7–S10 left, and the loft-in-loft port holds five of its
refusal cells (p4-design.md, the "Still held" list under S6c).  P5 S4 built (the static escape move, its store
records included) and S5 begun (a bind nothing reads after is a move, and so is a build whose captures nothing reads after); the rest of P5 waits on P3.  P6 S0 built (the closure a generator reads); P7 and P8 not started.  Ranked by what is left to remove ([inventory.md § Attribution by witness](inventory.md#attribution-by-witness)): over `tests/scripts`, `tests/docs` and `examples` after P4 S6c (678 IR deciders), P4's call buffers, return buffers and rebind witnesses hold 65 %, the lift witnesses 19 % — P4's too, read per guard (p4-design.md § Probe: do (L)'s answers decide the lift witnesses?) — P3's owner witnesses, view and `_ncr_` temps 9 %, closures 3 %; P4 S2c then took the 102 rebind guards of parameters never rebound, S1b 5 null answers, S1c 12 guards behind a mint into a live buffer and S3b 11 answer slots read on any path (p4-design.md § S1c, § S3b).  Each phase's row below links its step records; what is open is listed
on the plan issue ([loft-lang/plans#239](https://github.com/loft-lang/plans/issues/239)).
D1 approved by the owner (2026-12-04): closure values are values, uniformly, and the simple cases carry none of the cost (§ The plain path, P5's gate); D2 approved as "the use decides" after the tree measurement (§ D2 — the use decides); D3 approved as A1, the static owner ([d3-generators.md](d3-generators.md)); D4 approved as A1, reuse placed by the compiler ([d4-reuse-caches.md](d4-reuse-caches.md)); D5 approved and widened by P7 A′: a `reference<T>` names a place in its own store or in one the compiler proves outlives it ([d5-stored-references.md](d5-stored-references.md), [p7-copies-of-linked-records.md](p7-copies-of-linked-records.md)); all five decisions taken.  Every question for the owner is answered: P2–P4 Q3 and Q5, P5–P8
Q2 and Q3, and the fault-path store sweeps, which are teardown (@C196).  The
inventory is measured ([inventory.md](inventory.md)); every static replacement in it is a
hypothesis that its phase must falsify before building on it.  The #2747 capture take-over
(@C180, register row M6) is in PR #2770 as one of five deciders the owner accepted for that PR
only (RUNTIME_LIFETIME.md § Accepted until their phase removes them); P5 S9 removes it.

## Goal

Every store's owner and release point is decided by the compiler: no count, table of holders,
thread local or per-run identity or liveness test picks a release anywhere in the compiler or
either runtime ([RUNTIME_LIFETIME.md](../../RUNTIME_LIFETIME.md) § The rule).

A decider is removed wherever it stands, whether or not a published program reaches it
(owner): a run-time test of ownership hides the defects of the lowering it stands in for, and
blocks every optimisation that has to know the owner.  Reach decides the order of the work, never
whether it is done.

## The invariant

**One owner per store at every program point, known at compile time; a transfer is a move that
nulls its source; a release frees what its owning name holds.**  A run-time decider exists
only where that invariant is not true of the program as the compiler sees it, and the
inventory finds six reasons why not (R1–R6).  Each phase makes one reason false, so the
deciders that answered it become plain releases or nothing.

Re-assertion count: every site that releases a store must agree with the owner the compiler
chose — today ~250 emitter sites in ~60 files.  The phases collapse that toward the few
analyses that DECIDE ownership (`use_analysis::ownership_of`, the P2-R1 `ViewWalk`, the
scope pass's free placement), so a release site reads one fact instead of testing at run time.

## Semantics fixed, implementation free (owner)

D1–D5 define what a program MEANS — what a programmer can observe: a closure copy owns its
state, a call's result is a value, a link stays inside its store.  Beneath that, the compiler may
implement anything in any way — share where the meaning copies, place a record in another store,
keep a view, reuse a buffer — as long as no program can tell the difference.  An optimisation
the programmer could observe is a change of meaning, and is not made.  The one limit on the
implementation is this plan's own: it is decided by the compiler, never by a run-time mechanism.

## The plain path carries nothing of the hard one (owner)

The common case is not burdened with the details of the rare one.  Each value is classified
at compile time, and each class has its own lowering; the plain class never emits a test that
exists for another class.  For closures:

| Class | Static fact | Lowering | Today (probes `probes/confine/`, interpreter IR) |
|---|---|---|---|
| **Confined** — every holder is a local of the defining scope; it is only called, or handed to a callee that only calls it | the scope's end is the record's end | the record and its captures released unconditionally where their owners end | a closure called in its own scope still emits 3 deciders (a re-mint guard, an identity test, a liveness test); one handed to a calling callee, 1; one built and called in one loop pass, 0 |
| **Escapes to one known holder** — on every path, to one place the compiler names (a return, one outer local, one link) | that holder's end | a move at the escape | 0 (a factory's returned closure) |
| **Escapes to holders known per run** — on some paths, or copied to several holders | none in the frame | D1 ([closures-as-values.md](closures-as-values.md)) | 40 deciders for a closure kept from one pass of a loop; the share count for a copy out of a field |

The classification exists in parts (`pass_confined_records`, `(L-Escape)`'s refusals); P1c
makes it one fact per closure build and gives the confined class its plain lowering first.  The
same rule holds for every value the phases touch: a local the compiler proves owns, a callee
the summary proves fills its buffer, a join whose arms deliver one source — the plain lowering,
nothing tested.

## How a phase is compared

No self-checking switch in the compiler (owner's rule): a phase is validated from outside.

1. **The emitted-decider census** (P0): `loft introspect` over the corpus, counting each
   decider op the IR emits, per program.  A phase's groups go to zero; the others must not rise.
2. **Old and new binary, side by side**, over the corpus and the suite, interpreter and C:
   identical output, `LOFT_STRICT_STORES` and the leak gate clean, the store-records checker
   CLEAN (`own_sweep.py`), and `introspect_diff.sh` confined to the sites the phase rewrote.
3. **The source census floor**, `scripts/runtime_lifetime.py --against origin/main`, falls for
   the phase's rows and rises for none.
4. **Each removed decider's guard cells still pass**, and a cell that kept the decider's case
   is checked to FAIL on a build with the new placement broken (`make falsify`).

## Phases

Each phase can go red on its own: a wrong static fact shows as a use after free, a leak or a
changed output in step 2, before the next phase starts.

| Phase | Size | Cause | What | Removes |
|---|---|---|---|---|
| **P0 — the complete register — DONE** ([p0-p1-design.md](p0-p1-design.md), baseline in [inventory.md](inventory.md#what-the-corpus-emits--the-p0-baseline)) | S | — | register M8–M13 and the M3 siblings in `RUNTIME_LIFETIME.md` and `runtime_lifetime.py`; build the emitted-decider census; record each group's reach (which corpus programs emit it) | nothing — the baseline every phase is measured against |
| **P1 — the facts we already have — DONE** ([p0-p1-design.md](p0-p1-design.md): S1 and S5 built, IR M3 −44 %; S2–S3 withdrawn into P4, S4 already true) | S | R1/R3 | at IR level, for both backends: `StoreFacts::distinct` and the dead/storeless-witness demotion the C emitter already does; `callee_buffer_exits` for callees that always (or never) answer their buffer; M3-G8 respelled as a plain free | guards whose answer is already known statically |
| **P1c — confined closures take the plain path — DONE** ([p0-p1-design.md](p0-p1-design.md): S1–S4 built, S5 found no further lowering, S6 green on emission; IR M2 −663, M3 −529, M4 −737 over P1c; the 392 tests left on classed builds test captured locals, P3's and P5's; P5's gate covers the 556 classed functions left decider-free) | M | R4 | one classification per closure build (confined / one known holder / per-run holders, § The plain path); the first two lowered with no decider; P0's census measures how many builds each class holds | every decider on confined and single-holder closures — no meaning change, no decision needed |
| **P2 — joins distributed into their arms — DONE** ([p2-p4-design.md](p2-p4-design.md) § Progress: S2–S5 built and widened to literal arms and witness-only sweeps, IR M3 1682 → 1028 over P2 (the joined tree from S5 on); S6's residue to P3; S7 moved to P4's end) | M | R2 | every `return` site and join arm releases, copies and hooks for the source it delivers (the #1515 per-arm placement, generalised) | M2-C, M3-G4 |
| **P3 — one ownership per local** | M | R1 | the P2-R1 copy elision decided per LOCAL: a local whose assignments mix owning and viewing keeps its owner slot, classified per assignment site with no run-time test (A2, [p3-mixed-locals.md](p3-mixed-locals.md)); `(O-Witness)` rewritten | M2-B, M3-G5's own half, the witness's M2/M3/M4 |
| **P4 — callee summaries and conventions** | L | R3 | a must-summary per callee and parameter (always answers / always mints / always fills the buffer); D2, the use decides: a result stored back into its argument's place passes that argument by move, a result only read is borrowed and the caller frees its own buffer unconditionally, a bind moves when the argument is dead after it and copies (at the exit that answered the argument) only when it is live; a callee used in several of these ways gets one compiled body per use that occurs; a rebind fact per path for parameters; function values answer their buffer by type; a `&` argument's place always owns its store ; D4 (A1): the reuse caches' static form — a hoisted frame buffer within a call, a caller-owned buffer handed down across calls — each cache removed once its form matches the cache's measured gain on the tester laptop | M3-G1/G2/G3, M2-D, `OpBindOrCopy`'s 373 joins (its 1401 self-witnessed binds are a null test, not a decider), M5's callee half, M8, M11, M13 |
| **P5 — closure values are values** | L | R4 | D1 approved, uniform values: V1–V3 of [closures-as-values.md](closures-as-values.md) for every closure, the copy skipped wherever it is unobservable.  **Gate (owner's condition, read by its intent): the emission of every function whose closures are all confined or single-holder AND that P1c left with no run-time decider is byte-identical before and after P5, IR and C** (`introspect_diff.sh`, `--c`; the set is [p5-gate-baseline.tsv](p5-gate-baseline.tsv), regenerated by `probes/p5_gate_baseline.py`).  Such a function that still carries a decider (165 at P1c's end, each testing a captured local) is P3's and P5's to clear, not pinned; `(L-CapKeep)`, `(L-CapRebind)`, `(L-CapHeap)`, `(L-CapOwn)` and @C180 rewritten; the 2273 and 2747 cells re-asserted where D1 changes them (`freeze:broken`, CHANGELOG) | M1, M5, M6, M2-A1/A2/F, M3-G6, M4 A–D, M12's closure skips |
| **P6 — generators: the static owner** | M | R5 | D3 approved (A1): among the holders of a generator frame or of what it holds, the one the compiler proves lives longest owns, the others borrow; a holder that escapes takes by move; a rebind while borrowed waits in the caller; a callee summary for "stores its handle parameter elsewhere"; `(G-Arg-Rebind)` and `(G-Hold)` restated without a count | M9, M10, M12's frame skips |
| **P7 — references proven safe at compile time** | M | R6 | D5 and A′ approved: a reference write is admitted where the compiler proves the target a place in the holder's own store or in a store that outlives the holder (deps); a copy of a linked value rebases the links whose targets it contains and keeps the others; only a link that would outlive its target is refused (k3, as today); `(H-RefHome)` restated, its run-time parts (placement through the cascade's test, copy-out, `OpEvacuate`) removed; the stdlib's `vector<reference<T>>` views kept where the collection provably outlives them; k4's answer changes (`freeze:broken`, CHANGELOG) | M2-E |
| **P8 — the end state** | S | — | M12 skips become checks that fail the run; the text hold table (`LOFT_HALT_RELEASE`) replaced by a release at the window's end (@C196); M13 removed (D4, A1: the reuse caches replaced in P4); `tests/closure_share_use.rs` becomes the guard that forbids every registered mechanism outside § Allowed; the register's emptied rows move to `RUNTIME_LIFETIME-history.md` | the last of the floor |

Order: P0 → P1 → P1c → P2 → P3 → P4, each on its own; P5–P7 wait on their decision and can run after
P3 in any order (P5 needs P3's per-local ownership; P4's fn-value convention helps P5).  A phase
that finds a static replacement false stops and comes back to the owner — it never adds a
mechanism to get through (RUNTIME_LIFETIME.md § The rule).

## Tests the cure of loft#3582 and loft#3586 added

Each has to go: M2 asks whether two names hold one store, M3 frees unless a witness names the store
(`RUNTIME_LIFETIME.md`).  Counted with `runtime_lifetime.py --emitted --c` over the cell, with the
cures against without them.  The first two answered right without the cures and come first.

| Function | Cell | Test | What the compiler would have to know |
|---|---|---|---|
| `passdown` | `F-Rec/a-recursive-call-gets-its-own-frame` | M2, on the answer of `passdown_again` | that `p = p_in` is a copy, already in pass 1; pass 2 knows it |
| `main` | `O-Witness/1466-a-call-result-takes-the-callees-pass-two-borrow-list` | M2, on the answer of `head_local` | the reason is not known yet; `head_local` answers `x` after `x = a`, and with the cure its return names its parameter |
| `pick`, `wrap` | `O-Borrow-Final/3582-a-parameter-answered-by-way-of-a-later-function-is-a-borrow` | M2, on the answer of the other one | on which of the callee's exits the answer is the argument (P4) |
| `c8_f2` | `F-Ret/3586b-circles-of-list-functions-answer-each-element-once` | M2 and M3, on the work buffer handed to `c8_f0` | that the callee answers in the list buffer and never in the work buffer (P4) |
| `pick_n@cp1` | `H-Free/a-coalesce-copied-into-the-answers-buffer-frees-what-its-call-answered` | M2 and M3, on the subject of `??` | that the answer is always the copy here, so the subject can be freed plainly |
| `write` | `H-FreeTwice/a-call-whose-answer-is-copied-keeps-out-of-the-callers-buffer` | M2 and M3, on the buffer at the early `return null` | that nothing was built in the buffer on that path |
| `write_dense` | the same | M2 and M3, on `g` at the end | that `g` never stands in the caller's buffer |

`passdown` is one of a class: `scripts/return_drift.py --list` names 75 functions' returns that
borrow in pass 1 and not in pass 2, many of them of the form `q = p; q`.  Those emit no test today.
One cure is written for both: pass 1 reads a bind that copies as a copy.

## Decisions for the owner

Only a question that changes what a program means goes to the owner; a choice between
implementations that answer alike is made here, by the principles above (P3's mixed local:
[p3-mixed-locals.md](p3-mixed-locals.md)).  An established rule (the formal rules, C80, the plan's own
steps) is kept unless there is a very good reason to break it: a recommendation to keep one is
followed, so the analysis can be recorded and the work continued (owner, 2026-12-05).

| | Decision | Recommendation | Why |
|---|---|---|---|
| **D1 — approved: uniform values** | Closure values are values, for every closure: a copy owns the state its record owns; sharing is spelled `&`.  The compiler skips a copy wherever it is safe and unobservable (a closure only called is never copied) | yes | the only static placement for R4 that gives one answer whatever the surrounding code; the rare programs that change answer are in [closures-as-values.md](closures-as-values.md) § What it answers |
| **D2 — approved: the use decides** | A call's result is a value, and what the caller does with it sets the lowering: stored back → move, read → borrow, bound → move or the bind's copy (P2-R1) | yes | closest to what the programmer means; static at every use; the copy at the callee, option (a), measured quadratic on the tree shape (§ D2 — the use decides) |
| **D3 — approved: A1** | Generators: the holder the compiler proves lives longest owns, the others borrow; no last-holder count ([d3-generators.md](d3-generators.md)) | yes (A1) | `(G-Hold)` and `(G-Arg-Rebind)` state the count as the rule; the probe checks that every iterator's end is static (a stored or returned iterator moves) |
| **D4 — approved: A1** | The C runtime's reuse caches (slice carriers, fn-ref and work-text parks, the text pool) are replaced by reuse the compiler places — a frame buffer hoisted out of the loop, or one the caller owns and hands down; each cache goes once its static form matches its measured gain ([d4-reuse-caches.md](d4-reuse-caches.md)) | A1 | the caches decide reuse at run time; the slice pool costs every free and hides a stray one |
| **D5 — approved, widened by P7 A′** | A `reference<T>` names a place in its own store, or in a store the compiler proves outlives it; a write it cannot prove is refused where it is written.  A copy of a linked value rebases the links inside it and keeps the links outside it ([d5-stored-references.md](d5-stored-references.md), [p7-copies-of-linked-records.md](p7-copies-of-linked-records.md)) | in-store or proven-outliving links | `(H-RefHome)`'s run-time machinery and the cascade's test go; no valid program is refused |
| **P4 Q5 — approved: (L)** | One place passed to a `&` parameter the callee replaces and to a sibling parameter: the sibling sees the replacement, as it sees a field write; a sibling naming a part the replacement removes is refused ([p4-q5-shared-arguments.md](p4-q5-shared-arguments.md)) | (L) | today records keep the old value, vectors show the new one, text reads freed memory; (L) is one rule, needs nothing held or counted, and loses no write |

The fault-path store sweeps (`database/lazy.rs`, `loft_lazy.h`, `loft_release_stores_since`)
are teardown, not deciders (@C196, approved 2026-12-10): no § Allowed row.  The per-call text
hold table (`LOFT_HALT_RELEASE`), the same teardown paid on every call of a unit that binds a
lazy collection or runs tests (+11 % on a call-heavy routine), is P8's: release a window's texts
at its end as its stores are.

## D2 — the use decides

Before P4 builds, the owner asked for the tree case: a recursion whose exits answer either its
argument or a fresh node and whose caller stores the result back (`t.left = insert_rec(t.left,
k)`, bench 21's `build_rec`).  Option (a) makes the exit that answers `t` answer a copy — of the
whole subtree, at every level.  The program, [probes/d2-tree/bench.loft](probes/d2-tree/bench.loft),
runs three lowerings of the same tree at 250, 500, 1,000 and 2,000 keys (one hash per size,
checked equal on the interpreter under `LOFT_STRICT_STORES`): `tree_insert` (the in-place `&`
form, the floor), `build_rec` (today), `build_rec_copy` (option (a) by hand).  Run with `--ship`
on the tester laptop.

**Prediction, written before the run:** `tree_insert` and `build_rec` grow as n log n
(`ns_px` up by a constant step per doubling); `build_rec_copy` grows as n² (`ns_px` about
doubling per doubling), several times slower than `build_rec` already at 250 keys.  If it
holds, (a) stays for buffer-answering callees, and this shape takes a static form with no
copy instead: the caller's place is passed by MOVE when the result is stored back into it
(`x.f = g(x.f)`), so every exit answers an owned value — the moved argument or a fresh one —
and the caller stores it, testing nothing.  That form is checked against `tree_insert`, the
floor, before P4 adopts it.

**Measured (tester laptop, `--ship`, `tuxedo-work` c08c4e1537, best of 3 at `--n 5`, spread
under 10 %, hashes equal per size):**

| keys | `tree_insert` ns/key | `build_rec` ns/key | `build_rec_copy` ns/key |
|---|---|---|---|
| 250 | 64 | 134 | 91,009 |
| 500 | 48 | 104 | 219,616 |
| 1,000 | 60 | 131 | 546,437 |
| 2,000 | 63 | 147 | 1,281,432 |

The prediction holds: option (a), the copy at the callee, is quadratic on this shape —
1,400× today's lowering at 250 keys, 8,700× at 2,000.

**Ruling (owner, 2026-12-04): the use decides.**  A programmer reads a call's result as a
value, and the callee's exits do not change that: a result stored back replaces the old value,
a result read is read, a result bound is the bind's copy (P2-R1).  So the lowering is chosen at
the USE, all of it at compile time:

| Use | Example | Lowering |
|---|---|---|
| stored back into the argument's place | `t.left = insert_rec(t.left, k)`, `t = rebalance(t)` | the argument passes by move; every exit answers an owned value; no copy |
| read | `find(t, k).v`, `g(a) == null` | borrow; the caller frees its own buffer unconditionally |
| bound, the argument dead after | `r = g(a)` with `a` unused after | move; no copy |
| bound, the argument live after | `r = insert_rec(a, k); … a …` | the bind's copy, made only at the exit that answered the argument |

A callee used in more than one of these ways gets one compiled body per use that occurs — no
flag is passed or tested at run time; the cost is code size, for mixed callees only, and P0's
census counts them.  The store-back form's target is the in-place floor: Rust's twin of this
recursion moves its subtree in and out and costs 145 µs against 142 µs for its in-place insert
(perf portal, arm64), where loft's recursion costs 298 µs and its in-place insert 120 µs.

## Cross-arc dependencies

- **@PLN236 P2-R1** (a bind copies, @C181) — P3 builds on its `ViewWalk`; the per-local
  elision is P3's change to it.
- **@PLN236 C13** (a link follows its element) — its second form of a callee is a mode of
  the variant registry P4 S4 builds; the modes of one call are chosen together
  ([p4-variant-registry.md](p4-variant-registry.md)).
- **loft#2747** — closed by the owner (2026-12-05) and carried here: main still answers the
  issue's program wrong until P5 lands.  Its take-over (M6) is superseded by P5: S4's static
  move covers every shape a move can (p5-p8-design.md § S4 records), S9's copy the rest — an
  owner used after the escape, and an owner whose end still owes hooks.  Its guard cells stay as
  P5's target answers, re-asserted where D1 changes them (c8, e6).
- **Shipped defects this plan makes sound by construction**, measured on `origin/main` @
  5ea498bc26 and fixed meanwhile on both backends and in loft-in-loft:
  - a closure read from a field into a `vector<fn>` — a capturing one is refused (`@FR-L-Escape`),
    a plain one is stored through a temporary (cells under `L-Escape`);
  - a closure as a tuple member — a returned tuple hands out its closure members
    (`@FR-L-CapOwn`), and a member owns its own copy of a field's or a call's closure
    (`@FR-L-CapKeep`; cells under `L-CapOwn`, `L-CapKeep`);
  - a callee replacing a field while the caller holds a copy — no defect on main: the copy
    shares the captures and both are released once.

  A tuple local's fn member is one of the frame's names (`@FR-L-CapKeep`, `tuple_fn_mirror`).
  Open, in the port: gate E differs on the L-CapOwn and L-CapKeep cells — the elaborator
  declares no except cascade (`synth_drop_excepts`, `t_<T>_OpDropAllExcept`) for a struct whose
  fn field holds a closure.

## Documentation

What the plan updates outside itself when it finishes:

- `doc/claude/RUNTIME_LIFETIME.md` — the register emptied; history to its companion.
- `doc/claude/formal/closures.md`, `ownership.md`, `calls.md`, `coroutines.md`, `heap.md` — the
  rules that state a run-time decision (`L-CapKeep`, `L-CapRebind`, `L-CapHeap`, `L-CapOwn`,
  `O-Witness`, `O-Buffer`, `F-Ret`, `G-Hold`, `G-Arg-Rebind`, `H-RefHome`) restated statically.
- `doc/claude/DESIGN_DECISIONS_OWNERSHIP.md` — D1–D5 as @C entries; @C180 superseded.
- `doc/claude/STORE_RECORDS.md` and the checker — the records follow the moves and copies.
- `doc/claude/LOFT.md`, `INTERFACES.md`, the user docs — closure copies and `&` sharing (D1); `reference<T>` as a link inside one store, and the in-store spellings of a linked structure (D5).
- `CHANGELOG.md` — the `freeze:broken` changes of D1 and D5.
- The `loft-codegen` and `engineering-rigor` skills — a cure never adds a run-time decider.

## See also

[RUNTIME_LIFETIME.md](../../RUNTIME_LIFETIME.md) · [inventory.md](inventory.md) ·
[closures-as-values.md](closures-as-values.md) · [formal/closures.md](../../formal/closures.md) ·
[@PLN236 P2-R1](../236-feature-crossings/p2-r1-bind-copies.md)
