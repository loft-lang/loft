<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P3 — a local that owns on one assignment and views on another

**Decided: A2, an implementation choice.**  No candidate but A4 changes what a program answers —
the choice is internal, so it is made by the plan's principles (no run-time decider, no copy the
meaning does not ask for, no burden on the simple case), not put to the owner (owner, 2026-12-04:
"I see only internals here").

Cause R1 ([inventory.md](inventory.md)).  A local can own its value after one assignment and
only view another value after the next.  Today such a local gets a hidden owner slot,
`__own_x` (`(O-Witness)`), and after EVERY assignment a run-time test asks whether the local
still lies in that slot's store: `if OpDistinctStore(__own_x, x) { OpFreeRef(__own_x); reset }`
(probe m5, `loft introspect`).  The test exists because a local has one dep list for all its
assignments, so the compiler reads its ownership flow-insensitively.

## The programs

Measured today on both backends ([probes/p3/](probes/p3/)); deciders counted in `n_main`'s IR.
The candidates are hand-computed.

| Program | Shape | Today | Deciders today | A1 always owns | **A2 owner slot, decided per site** | A3 always a view, one owner per mint site | A4 refuse mixed locals |
|---|---|---|---|---|---|---|---|
| m1 | descent: `x = chain(5)!`, then `x = x.child!` to the end | 15 | 0 for `x` (a compiler temp owns the call's result; `x` only views) | 15, but **copies the rest of the chain at every step: quadratic** | 15, no copy | 15 (today's shape) | 15 |
| m2 | in a loop, `x` views `items[0]` on even passes and owns a fresh record on odd ones | 26 1 | 0 (P2-R1 makes the view a copy) | 26 1 | 26 1 | 26 1 | 26 1 |
| m3 | owns on one arm, views a field on the other | 5 7 | 0 | 5 7 | 5 7 | 5 7 | 5 7 |
| m4 | a view written through after the bind | 99 1 | 0 | 99 1 | 99 1 | 99 1 | 99 1 |
| m5 | owns, descends (`x = x.child!`), then owns a new chain | 2 2 | **4** — a store test after each assignment | 2 2, copies the child subtree | 2 2: the descent leaves the slot alone, the new chain releases it | 2 2; the first chain is held to the end of the scope | **refused** |

## The candidates

- **A0, today** — the owner slot, and a store-identity test after every assignment.
- **A1, the local always owns** (the plan's first wording) — every view assignment copies.
  Sound and static, but a descent loop copies the remaining structure at each step: the
  quadratic shape D2's tree measurement ruled out.
- **A2, the owner slot decided per site** (proposed) — keep `__own_x`; drop the test.  Each
  assignment site is classified at compile time: a FRESH owned value releases what the slot
  holds and the slot takes the new store; a PROJECTION of the local's own value (`x = x.child`)
  leaves the slot as it is, since the view stays inside the slot's store; a view of ANOTHER
  store leaves the slot as it is too, and the slot's store goes at the next owning assignment or
  the scope's end.  A join's arms are classified one by one (P2); a call whose answer may be the
  argument or a fresh value is a store-back under D2, so its argument moves and the answer is
  owned.  No copy, no test beyond a null test of the slot's own value.
- **A3, always a view, one owner per mint site** — the local never owns; each minting site's
  result is held by a compiler temp, released when that site runs again or at the scope's end
  (m1's shape today).  Static and simple, but a store from an earlier site lives to the scope's
  end where A2 frees it at the next owning assignment (m5's first chain).
- **A4, refuse a local that both owns and views** — static, but refuses m5, a sound program:
  against Goal F.

**A2** keeps every answer, copies nothing, and replaces the run-time test with the per-site
fact the compiler already has.  It keeps memory as today.  The design's P3 steps
([p2-p4-design.md](p2-p4-design.md)) start from the site classification; A3 is the fallback for
a site the classification cannot place, and is today's lowering of the descent already.

What is not measured: how many locals in the corpus are mixed after P2-R1 — P0's census counts
the `__own_` slots and their tests.
