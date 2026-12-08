<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 241 — A walk follows its elements at compile time: the walk table only where the compiler cannot follow

## Status — DONE 2026-12-08

Closed ([loft-lang/plans#241](https://github.com/loft-lang/plans/issues/241), `status:finished`).
Opened 2026-12-06 on the owner's direction: run-time logic that covers for what the compiler did
not settle is not wanted, and the walk table is a mechanism a reader cannot hold in their head.
The owner's terms (2026-12-06, 2026-12-07): the table stays as the fallback and its use only
falls; no other run-time structure is built in its place; no program is refused to get a walk
off it.

**Reference for the post-plan content:**

- `doc/claude/INTERNALS.md` § Vector walks — the three forms (the plain step, the fix-ups, the
  table) and what the table still serves.
- `doc/claude/formal/rewrites.md` `(R-WalkPlain)` — the rule, each form and its switch and guard;
  `doc/claude/formal/iteration.md` `(I-Position)`, `(I-Index)`, `(I-Remove)` — the answers.
- `doc/claude/DESIGN_DECISIONS_COLLECTIONS.md` `@C195` — the table serves only what the compiler
  cannot prove.
- `doc/claude/BOTH_BACKEND_WALK_SWITCHES.md` — every `LOFT_NO_WALK_*` switch.
- The walk census (`scripts/walk_census.py`, `make walk-census`, baseline
  `bench/portal/walk_census.tsv`) holds the count of table walks on every PR.

This file is a closure record only.

## Outcome

| phase | outcome |
|---|---|
| P0 — the count, by class | DONE: `(R-WalkPlain)`'s reason `move` split by where the movers sit (`move_body`, `move_callee`, `move_param`, `move_cursor` and mixes); held in CI by the walk census |
| P1 — a move that cannot reach the walk, by type | BUILT: 119 → 41 table walks in the sample (`LOFT_NO_WALK_APART`) |
| P1a — two parameters proved apart at the calls | BUILT: 41 → 19, with a call's result and a block as arguments ([p1a-apart-at-the-calls.md](p1a-apart-at-the-calls.md)) |
| P1b — a move in the walk's own body | BUILT: step a (a move every path leaves the walk after), step b (the fix-up beside each move), then slices, `clear`, `x#last`, `&` links, siblings at another constant index, `vv[k]!`, a keyed lookup at a key the body keeps, a linked group's removal through any member |
| P1c — the holder | BUILT: growth re-reads the vector through its defining chain; the holder's element moves follow a holder index |
| P1d — F2's finer proof | BUILT: two fields of one record, a choice whose every arm is apart |
| P2 — a move in a callee | STAYS ON THE TABLE (P4) |
| P3 — the loop variable | DONE by @PLN236 C13 step 4 (`loop_views`) |
| P4 — what the table is for | DONE: `@C195`; recursion under a walk, a cursor leaving its frame, a generator, a function value and a callee's move stay on the table, each with its suite cell under `I-Position` |
| P5 — the crossing pass | DONE: walks against links, `par`, closures, keyed collections, libraries ([`probes/p5/`](probes/p5/)) |

**What the table keeps in one function:** a linked group's removal under a slice walk (the
slice's end needs the record's true place) and a keyed lookup whose key the body assigns.
Across functions: the classes P4 names.

## The headline

The table was not serving walks whose vector changes under them: 116 of the sample's 119 table
walks were there because the compiler could not rule out that two parameters name one store.
What took them off was a proof that the two are apart (by type, then at every call), after which
nothing reaches the walk and no fix-up is needed.  The fix-ups serve the rarer walk that moves
its own vector.  The path and its measurements: [finishing.md](finishing.md).

## Defects found and fixed

| issue | what |
|---|---|
| loft#2833, loft#2834 | a walk over `vv[k]!`, `??` or a choice lost elements; a sibling's move was followed as the walked vector's |
| loft#2835 | a closure over a view the loop binds again freed its store |
| loft#2840 | a closure over the walked vector that moves it was not seen as a mover |
| loft#2842, loft#2843 | a library text function got half a function value; walks and moves across a hosted unit |
| loft#2844 | `x#index` after `x#remove` |
| loft#2846 | a second `x#remove` in one pass removed a neighbour |
| loft#2851 | `x#index` stale after a linked group's hash removal, on a table walk |
| loft#2852 | `x#index` stale after a move through a keyed lookup |
| loft#2854 | a walk inside a `sorted` record ended at an insert before it |
| (C backend) | a work or transient twin did not raise the walk depth (`walk_frame`) |

## Left open, outside the plan

- **loft#2853** — a same-key re-insert (`c += [r]`) into the keyed collection holding a walked
  vector: `hash` ends the walk, `sorted` mixes vectors, `index` crashes.  `(I-Replace)` gives the
  answer; where the same-key fact is decided is a design call.
- Five selfhost programs (`selfhost/front/loft.loft`, `front/elab.loft`, `front/create.loft`,
  `bench/run_front.loft`, `compare/passed.loft`), `crawler` and the game's `main.loft` do not
  compile, so no census reads their walks; the walk census records the five as skipped.

## Lessons

- A count by class before any design: the class that held 116 of 119 walks needed no fix-up.
- A move is followed only where its expression is the walk's own (`names_exactly`): a place
  match erases indices and reads a copy as its source, so it says which vector a move MAY be.
- Every form's matrix crossed against the table on installed main found main's own defects
  (loft#2846, #2851, #2852, #2854): a table walk's `x#index` and its holder were never followed
  for the moves the compiler could not name.

## Record

The arc's commits: `git log --grep=PLN241`; the earlier phases reached main in #2838.  Kept here
as record: [finishing.md](finishing.md) (the path to closing, the classes, F7 measured),
[p1a-apart-at-the-calls.md](p1a-apart-at-the-calls.md), [handoff-2026-12-07.md](handoff-2026-12-07.md),
[`probes/`](probes/).

## See also

[236 § C13](../236-feature-crossings/README.md#c13--a-link-follows-its-element-the-owners-direction) ·
[c10-full-iterator.md](../236-feature-crossings/c10-full-iterator.md) ·
[239 p4-variant-registry.md](../239-runtime-lifetime-removal/p4-variant-registry.md)
