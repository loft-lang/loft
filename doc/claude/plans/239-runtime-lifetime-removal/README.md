<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 — remove the run-time lifetime mechanisms

## Status

Design.  D1 approved by the owner (2026-12-04), on the condition that the simple cases carry none of it (§ The plain path, P5's gate); D2 approved as (a), the tree case measured first (§ D2's tree measurement); D3–D5 await the owner (`status:need-approval`).  Nothing built.  The
inventory is measured ([inventory.md](inventory.md)); every static replacement in it is a
hypothesis that its phase must falsify before building on it.  The #2747 capture take-over
(@C180, register row M6) stays on `tuxedo-work` and out of every PR: P5 replaces it.

## Goal

Every store's owner and release point is decided by the compiler: no count, table of holders,
thread local or per-run identity or liveness test picks a release anywhere in the compiler or
either runtime ([RUNTIME_LIFETIME.md](../../RUNTIME_LIFETIME.md) § The rule).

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
| **P0 — the complete register** | S | — | register M8–M13 and the M3 siblings in `RUNTIME_LIFETIME.md` and `runtime_lifetime.py`; build the emitted-decider census; record each group's reach (which corpus programs emit it) | nothing — the baseline every phase is measured against |
| **P1 — the facts we already have** | S | R1/R3 | at IR level, for both backends: `StoreFacts::distinct` and the dead/storeless-witness demotion the C emitter already does; `callee_buffer_exits` for callees that always (or never) answer their buffer; M3-G8 respelled as a plain free | guards whose answer is already known statically |
| **P1c — confined closures take the plain path** | M | R4 | one classification per closure build (confined / one known holder / per-run holders, § The plain path); the first two lowered with no decider; P0's census measures how many builds each class holds | every decider on confined and single-holder closures — no meaning change, no decision needed |
| **P2 — joins distributed into their arms** | M | R2 | every `return` site and join arm releases, copies and hooks for the source it delivers (the #1515 per-arm placement, generalised) | M2-C, M3-G4 |
| **P3 — one ownership per local** | M | R1 | the P2-R1 copy elision decided per LOCAL: a local whose assignments mix owning and viewing always owns; `(O-Witness)` rewritten; the `__own_` witness slots go | M2-B, M3-G5's own half, the witness's M2/M3/M4 |
| **P4 — callee summaries and conventions** | L | R3 | a must-summary per callee and parameter (always answers / always mints / always fills the buffer); a callee with mixed exits copies into the buffer at the exit that mints (D2); a rebind fact per path for parameters; function values answer their buffer by type; a `&` argument's place always owns its store | M3-G1/G2/G3, M2-D, M5's callee half, M8, M11 |
| **P5 — closure values are values** | L | R4 | D1 approved: V1–V3 of [closures-as-values.md](closures-as-values.md), for the per-run class only.  **Gate (owner's condition): the emission of every function whose closures are all confined or single-holder is byte-identical before and after P5, IR and C** (`introspect_diff.sh`, `--c`); `(L-CapKeep)`, `(L-CapRebind)`, `(L-CapHeap)`, `(L-CapOwn)` and @C180 rewritten; the 2273 and 2747 cells re-asserted where D1 changes them (`freeze:broken`, CHANGELOG) | M1, M5, M6, M2-A1/A2/F, M3-G6, M4 A–D, M12's closure skips |
| **P6 — generators borrow for a static scope** | M | R5 | after D3: a generator borrows its arguments until the iterator's statically known end; the iterator value has one owner and moves | M9, M10, M12's frame skips |
| **P7 — the stored-reference home** | S–M | R6 | after D5: the `(H-RefHome)` verdict gathered per FIELD at compile time | M2-E |
| **P8 — the end state** | S | — | M12 skips become checks that fail the run; M13 per D4; `tests/closure_share_use.rs` becomes the guard that forbids every registered mechanism outside § Allowed; the register's emptied rows move to `RUNTIME_LIFETIME-history.md` | the last of the floor |

Order: P0 → P1 → P1c → P2 → P3 → P4, each on its own; P5–P7 wait on their decision and can run after
P3 in any order (P5 needs P3's per-local ownership; P4's fn-value convention helps P5).  A phase
that finds a static replacement false stops and comes back to the owner — it never adds a
mechanism to get through (RUNTIME_LIFETIME.md § The rule).

## Decisions for the owner

| | Decision | Recommendation | Why |
|---|---|---|---|
| **D1 — approved** | For closures escaping to holders known per run only: closure values are values — a copy owns the state its record owns; sharing past such an escape is spelled `&` | yes | the only static placement for R4; two rare program kinds change answer ([closures-as-values.md](closures-as-values.md) § What it answers) |
| **D2 — approved (a), tree case measured first** | A callee whose exits mix "answers the buffer" and "mints its own" copies into the buffer at the minting exit | yes, measured first | removes the largest group (M3-G1) and M8/M11; costs one copy at those exits only — measured on `--ship` on the tester laptop before P4 builds |
| **D3** | A generator borrows its arguments and its frame's heap until the iterator's static end; no last-holder count | yes, after a probe | `(G-Hold)` and `(G-Arg-Rebind)` state the count as the rule; the probe checks that every iterator's end is static (a stored or returned iterator moves) |
| **D4** | Allocator parking (M13): reuse of freed carriers, decided by a table | allowed as allocator internals if it never decides whether a LIVE store is freed; otherwise removed | it chooses where freed memory goes, not who owns a value — but P8 verifies that claim before it is allowed |
| **D5** | A record placed in its holder's store is released with that store, never through the field | yes | makes `(H-RefHome)` a per-type fact, so the cascade needs no run-time test of where the field points |

The fault-path unwind tables (`database/lazy.rs`, `loft_release_stores_since`) run only after
a fault: proposed for § Allowed as the outward circumstance, with a @C decision.

## D2's tree measurement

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

The prediction holds.  Option (a) is quadratic on this shape — 1,400× today's lowering at 250
keys, 8,700× at 2,000 — so (a) applies only to a callee whose odd exit answers a record that is
NOT its argument.  A callee that answers its argument on some exits (`insert_rec`) takes the
move form; its target is `tree_insert`, which today's `build_rec` misses by 2.1–2.3× at every
size.

## Cross-arc dependencies

- **@PLN236 P2-R1** (a bind copies, @C181) — P3 builds on its `ViewWalk`; the per-local
  elision is P3's change to it.
- **loft#2747** — its take-over (M6) is superseded by P5; its guard cells stay as P5's target
  answers, re-asserted where D1 changes them (c8, e6).
- **Shipped defects this plan makes sound by construction** (fix or file per the bug policy
  meanwhile, measured on a fresh `origin/main`): a closure copy kept in a `vector<fn>`
  (corruption) or a returned tuple (use after free); a callee replacing a field while the
  caller holds a copy (leak).

## Documentation

What the plan updates outside itself when it finishes:

- `doc/claude/RUNTIME_LIFETIME.md` — the register emptied; history to its companion.
- `doc/claude/formal/closures.md`, `ownership.md`, `calls.md`, `coroutines.md`, `heap.md` — the
  rules that state a run-time decision (`L-CapKeep`, `L-CapRebind`, `L-CapHeap`, `L-CapOwn`,
  `O-Witness`, `O-Buffer`, `F-Ret`, `G-Hold`, `G-Arg-Rebind`, `H-RefHome`) restated statically.
- `doc/claude/DESIGN_DECISIONS_OWNERSHIP.md` — D1–D5 as @C entries; @C180 superseded.
- `doc/claude/STORE_RECORDS.md` and the checker — the records follow the moves and copies.
- `doc/claude/LOFT.md`, `INTERFACES.md`, the user docs — closure copies and `&` sharing (D1).
- `CHANGELOG.md` — the `freeze:broken` change of D1.
- The `loft-codegen` and `engineering-rigor` skills — a cure never adds a run-time decider.

## See also

[RUNTIME_LIFETIME.md](../../RUNTIME_LIFETIME.md) · [inventory.md](inventory.md) ·
[closures-as-values.md](closures-as-values.md) · [formal/closures.md](../../formal/closures.md) ·
[@PLN236 P2-R1](../236-feature-crossings/p2-r1-bind-copies.md)
