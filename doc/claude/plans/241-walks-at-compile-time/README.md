<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 241 — A walk follows its elements at compile time: no walk table, no reorder halt

## Status

Next ([loft-lang/plans#241](https://github.com/loft-lang/plans/issues/241)).  Opened
2026-12-06 on the owner's direction: run-time logic that covers for what the compiler did not
settle is not wanted, and the walk table is a mechanism a reader cannot hold in their head.
The owner's condition is care: the table is built and its answers are right, so nothing of it is
removed before P0's cells have each been tried and the old and the new lowering have run side
by side.  Nothing is built.  Three hand-written probes and one census are measured (§ What is
measured); P0 holds the cells that could still prove the design false.

## Goal

A `for` over a vector, or a cursor over one, that meets a change of that vector while it runs
gives every element once and skips none (`@FR-I-Position`), **and the reason fits in one
sentence a reader can check against the source: the compiler wrote the adjustment beside the
change.**

Today the reason is a table: every running walk that may meet a move registers in it
(`src/walks.rs`, its twin in the C runtime), every operation that moves a vector's elements
reports to it, entries leave on every exit including an unwinding panic, and `sort` and
`reverse` consult it to halt the program.  This plan removes the table and the halt.

## The invariant

**A walk's place is a container and an index held by the frame that walks.  Every operation
that can move that container's elements while the walk runs is a statement the compiler has
seen, and it carries the fix-up of every place it can reach.  An operation the compiler cannot
see is refused where it is written.**

Re-assertion count: one site writes a fix-up (the lowering of a move under a known place), one
site decides which places a move reaches (the analysis `(R-WalkPlain)` already runs,
`walk_decline_reason` in `src/parser/walk_position.rs`), and the callee form is the variant
registry's (below).  The fifteen or so move functions of the two runtimes stop reporting.

## The lowering

| the move, at `j`; the place at `i` | the fix-up | the walk's next step |
|---|---|---|
| a removal, `j > i` | nothing | `i + 1` |
| a removal, `j < i` | `i -= 1` | `i + 1` |
| a removal, `j == i` (`e#remove` too) | the element's value goes to the keep place; the loop variable names it (@PLN236 C14, G2) | `i` |
| an insert, `j <= i` | `i += 1` | `i + 1` |
| an insert, `j > i` | nothing | `i + 1` |
| growth, an append | nothing: no position changes | `i + 1` |
| `clear` | the value kept, `i = -1` | the end |
| a reorder | — | refused (as today where the walk is seen) |

- **A callee that moves** is compiled in a form that takes each reachable place by `&`, with
  its keep place, and carries the fix-ups at its own moves.  It is the mode *by index,
  followed* of the variant registry
  ([239 § the variant registry](../239-runtime-lifetime-removal/p4-variant-registry.md)), so
  this plan builds no variant machinery of its own.
- **The keep place** is one place per walk, of the element's own shape, owned by the walking
  frame and released where the frame ends
  ([236 § A removal followed at compile time](../236-feature-crossings/p3-element-links.md#a-removal-followed-at-compile-time-2026-12-06)).
- **A mover the compiler cannot see** — a function value that may hold more than one function
  and can reach the walked vector — is refused in the walk's body.  That one refusal replaces
  the table's use and the reorder halt together.

## What is measured

Hand-written forms, each hand-computed in its header, both backends, `LOFT_STRICT_STORES=1`,
branch tip e931d13f41:

| probe | covers | result |
|---|---|---|
| [`probes/h5_walk_without_table.loft`](probes/h5_walk_without_table.loft) | `follow/w1` `w2` `w3` `w4` `w5` `w7`: a removal before, an insert before, `e#remove`, a removal ahead, a removal in a callee, a removal of the element itself | every line as `(I-Position)` answers with the table |
| `236 …/follow/h3_removal_fixup_in_frame.loft` | `u8`, and the loop variable written after its own element is removed | as C14's table gives G2 |
| `236 …/follow/h4_removal_fixup_in_callee.loft` | `u3`: a callee that may remove any element | as C14's table gives G2 |

Why each walk is registered today, read from the compiler's own report
(`LOFT_DECLINE_CENSUS_FN`, rule `R-WalkPlain`), over 65 programs — the self-hosted compiler's
entry programs in this tree and the libraries under `lib/`, functions counted once:

| reason | walks | functions |
|---|---|---|
| `move` — a move the compiler found, in the body or in a callee | 116 | 75 |
| `call_ref` — a function value it could not resolve | 0 | 0 |
| `yield` — a walk in a generator | 0 | 0 |

No `as iterator<…>` cursor and no iterator-typed field occurs in those sources.  So in this
sample every registered walk has a mover the compiler already sees, and the refusal above
would refuse nothing.  **Not counted:** five programs the build could not compile at all
(`selfhost/front/loft.loft`, `front/elab.loft`, `front/create.loft`, `bench/run_front.loft`,
`compare/passed.loft` abort in the compiler, with and without the census) — the largest
program of the sample among them; and the consumer games.

## Where the design can fail — P0's cells

Each is a claim above that no probe has tried.  P0 writes the cell, hand-computes it, runs it
on both backends, and the plan stops and comes back to the owner at the first one that cannot
be met at compile time.

| # | the case | why it is hard | the cell |
|---|---|---|---|
| F1 | **recursion under a walk**: `fn f(v) { for e in v { … v.remove(0); f(v); } }` | the number of running walks is the recursion depth, a run-time number; a callee form takes a fixed number of places.  The candidates: the places of outer frames are handed down as a chain of links (the table again, held by frames), or the cycle is refused | `probes/f1-*`: the shape by hand in both candidates; the census of how many of the 116 walks sit in a recursive cycle that moves |
| F2 | **two parameters that may name one vector**: `g(a, b)` walks `a` and removes from `b` (`shares_a_param_store`) | whether the removal reaches the walk is known at the call, not in `g` | `probes/f2-*`: `g` in two forms chosen by the caller; a caller that cannot tell (`g(vs[i], vs[j])`) |
| F3 | **a cursor that leaves its frame**: stored in a field, returned, captured, handed to a function that steps it | a mover elsewhere cannot know the cursor exists | `probes/f3-*`: the eight routes of `c10-shared-cursor/full/` `r01`–`r08` by hand; the alternatives tabled per route — refused, or a cursor that owns a copy as `(I-Snapshot)` gives a hash |
| F4 | **a generator that walks** a vector its caller moves between two steps | the walk's frame is suspended while the mover runs | `probes/f4-*`: the caller holding the place for the generator, by hand |
| F5 | **nested walks** of one vector, and a slice walk whose END moves | one move, several places; a place with two numbers | `probes/f5-*`: two and three levels; `c10-shared-cursor/full/f10` by hand |
| F6 | **a move two calls deep** and through a function value holding one function (`w6`, @C187) | the form must reach through every call between | `probes/f6-*` |
| F7 | **a keyed cursor's change stamp** (`c10-shared-cursor.md`): it resumes by key and uses a stamp on the collection to skip the seek | a run-time check, but one that hides nothing: resuming by key is the meaning | measure the seek at every step against the stamp; the owner decides whether the stamp stays |

## Phases

| phase | size | what | red when |
|---|---|---|---|
| **P0 — the cells that could falsify it** | S | F1–F7 written by hand and run; the census redone with the five programs compiling, split by where the mover sits (body, callee, recursive cycle, shared parameter); the owner's ruling on F1 and F3 if they need one | a cell has no compile-time form and no acceptable refusal |
| **P1 — a move in the walk's own frame** | S | the fix-up beside a move the body makes; those walks leave the table.  The old lowering stays behind `LOFT_NO_WALK_FIXUP` for the comparison | `follow/w1` `w2` `w3` `w4` `w7`, `u8`, `v1`, `v2`, `k1`–`k7` differ from the table's answers on either backend |
| **P2 — a move in a callee** | M | the followed form, on the variant registry (after @PLN239 P4 S4's first step) | `follow/w5`, `w6`, `u3`, `k4`; a callee two deep (F6) |
| **P3 — cursors and generators** | M | as P0 ruled for F3 and F4 | `follow/c1`, `u6`, `c10-shared-cursor/full/r01`–`r08` |
| **P4 — the refusal, and the table removed** | S | the unseen mover and the reorder refused; `src/walks.rs`, the C twin, `OpWalkBegin` and its siblings, the report in every move function and the guard that lists them deleted | `follow/w8`, `w9`; a program of the corpus refused that ran before (each one read, not counted) |
| **P5 — the crossing pass** | S | the feature crossing pass over walks against links, `par`, closures and keyed collections (STABILITY_METHOD.md) | — |

Each phase compares old and new side by side: the same programs with and without the switch,
identical output on both backends, `introspect_diff.sh` confined to the walks the phase moved.

## Tests

The guards that hold today's answers and must stay green, and the cells this plan adds:

| set | where | role |
|---|---|---|
| `follow/w1`–`w9`, `c1` | `plans/236-feature-crossings/probes/p3-field-links/follow/` | `(I-Position)`'s answers; `w8` `w9` the reorder refusal |
| `follow/u1`–`u8`, `k1`–`k7`, `v1`, `v2` | same | the loop variable after a move, and after its own element is removed (C14) |
| `full/f01`–`f15`, `r01`–`r08` | `plans/236-feature-crossings/probes/c10-shared-cursor/full/` | a loop and its cursor answer alike; a write between two steps, by every route |
| the suite's `I-Position`, `I-Item`, `I-Snapshot`, `I-Resume` and `R-WalkPlain` cells | the suite branch that carries @PLN236 C10 | the rules' own cells |
| `h3`, `h4`, `h5` | `follow/` and [`probes/`](probes/) | the hand forms: what the compiler is to write |
| `f1`–`f7` | [`probes/`](probes/), written in P0 | the falsifiers above |
| the walk timings `follow/t1`, `t2` | `follow/` | a followed walk's step against the plain one: the fix-up costs nothing where no move runs |

Each cell that graduates becomes a suite cell under its rule with a `@falsified-at` receipt
(`make falsify`): it must fail on a build whose fix-up is off by one.

## Open questions

1. F1 and F3: a refusal, or a run-time structure the frames own?  Tabled per use case in P0;
   a meaning question only if a program that runs today would be refused.
2. Does the `call_ref` refusal hold outside this sample (the games, the five programs)?
3. F7: is a change stamp that only skips a seek run-time logic to remove?

## Cross-arc dependencies

- **@PLN236 C10 and C13** — the rules this plan re-implements; C13's steps 4 and 5 are its
  P1 and P2 seen from the link's side.
- **@PLN239 P4 S4** — the variant registry P2 needs.

## Documentation

- `doc/claude/formal/` — `(I-Position)`, `(R-WalkPlain)` and the reorder clause of
  `(B-Ref-Reshape)` restated without the table and the halt.
- `doc/claude/plans/236-feature-crossings/c10-full-iterator.md` — the table's design marked
  superseded.
- `doc/claude/LOFT.md` and the user docs — what a walk does when its vector changes, and the
  refusal.
- `doc/claude/DIAGNOSTICS.md` — the refusal's code.
- `doc/claude/BOTH_BACKEND_SWITCHES.md` — `LOFT_NO_WALK_PLAIN` retired, the comparison switch
  while it lives.
- `doc/claude/DESIGN_DECISIONS.md` — the decision, with its `@C` tag and guard.
- `CHANGELOG.md` — the refusal, a `freeze:broken` change where a program that ran is refused.

## See also

[236 § C13](../236-feature-crossings/README.md#c13--a-link-follows-its-element-the-owners-direction) ·
[c10-full-iterator.md](../236-feature-crossings/c10-full-iterator.md) ·
[p3-element-links.md](../236-feature-crossings/p3-element-links.md) ·
[239 p4-variant-registry.md](../239-runtime-lifetime-removal/p4-variant-registry.md)
