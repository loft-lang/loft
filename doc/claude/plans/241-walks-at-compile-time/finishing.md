<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN241 — the path to finishing

**This plan is finished and closed, not parked (owner, 2026-12-07).**  The walk table stays:
it is the answer wherever the compiler cannot prove that another form holds, and its base
implementation is sound.  No other structure is built in its place: no twins of functions, no
chains of places, no second registry, no new refusals.  So finishing means two things.  Every
class that the compiler *can* prove gets its proof or its written form.  Every class it cannot
prove is named as what the table is for, and has a case that shows the table's answer.

Each class below has a case, a verdict on real use measured over real code, and a route.

## What real code does

Measured 2026-12-07 with the decline census (`LOFT_DECLINE_CENSUS_FN`, rule `R-WalkPlain`),
each program compiled from its own checkout:

| body | programs | registered walks |
|---|---|---|
| the sample: the self-hosted compiler's entry programs and `lib/` | 65 | 19 — 18 `move_param`, 1 `move_param_type_unknown`, all in `selfhost/` |
| the benches (`bench/NN_*`), the rewrite census's body | 23 | 0 |
| the published libraries' tests, benches and examples (`loft-libs-core`, `-game`, `-graphics`, `-net`, `-world`), dryopea, the tile-world game's tools | 245 | 1 — `apply_shape` in `tile-world-game/stamp.loft`, `move_param` |

**The loud sweep** (`LOFT_WALK_LOUD`, `doc/claude/PROFILING.md`) names every walk left on the
table, at the moment the compiler decides so, stdlib walks included (the census above skips
them).  It ran 2026-12-07 over 4,296 programs (every corpus file of `scripts/corpus_files.sh
--examples` with the suite at this branch, the benches with the portal libraries' benches,
`selfhost/`, `lib/`, and the real-code programs above), 3,803 of which compile, and over the
full test suite (6,429 tests, the `code!` programs included):

| reason | distinct walks | where |
|---|---|---|
| `call_ref` | 115 | stdlib `min_by`, `max_by`, `sum_by`, `reduce` (one per instance: the walk calls `key` / `f`); suite cells; slot-matrix cells.  No real program calls these four |
| `move_param` | 104 | selfhost (77 sites over all its files), the tile-world game (1), suite cells (26) |
| `move_body` | 71 | **suite cells only**: 68 under `rules/` (`I-Index`, `I-Position`, `I-Item`, `I-Remove`, `R-WalkPlain`, one each in `I-Write`, `H-Materialise`, `Col-Group`, `B-View`) and 3 in the attic (`903-loop-remove`, a synthetic program).  The one issue-born cell, #2733, is `hit-by:loft` |
| `yield` | 58 | stdlib cursor casts (`__cursor_vector`, `__cursor_slice` in `05_coroutine.loft`), suite cells, tests' generators, and one published library: `script` 0.4.0, `walk_from` |
| `move_callee` | 28 | suite cells (27), selfhost (1) |
| `holder` | 13 | selfhost (13) |
| `move_param_type_unknown` | 13 | suite cells (12), selfhost `State::push_hidden` |
| `move_body_callee` | 3 | the suite cell of the walk-frame fix |

**So open item 1 (a move in the walk's own body) has no case in any real program, bench or
test program outside the suite cells written for the rules.**  `holder` does occur, in
selfhost, and a generator walk in one published library.

**Only one class occurs in the real programs measured above: two parameters that may name one store (F2).**  No real
program removes from a vector inside its own walk, through a callee, in a generator, through a
cursor or a function value, or under recursion.  What these programs write instead: a new
vector that replaces the old one (`kept += [old]; l.bars = kept` in `apply_shape`),
`e#remove` for the element the loop is on, and "collect, then remove after the loop".

**Not measured:**
- `crawler`: its dependencies declare the removed native-library protocol, and one function
  binds more than 300 variables.
- The tile-world game's `main.loft`: `render3d.loft` copies a value that owns a resource.
- 43 library tests on older library branches.
- The five sample programs that abort in the compiler.

Each of these fails to compile against this loft for reasons outside this plan, and each
consumer's tree is read-only here.

## The classes

| class | census reason | cases | real use | route |
|---|---|---|---|---|
| **A move in the walk's own body** (P1b step b), with nested walks of one vector and a slice whose end moves (F5) and the loop variable after the move (P3) | `move_body` | @PLN236 `follow/w1` `w2` `w3` `w4` `w7` `u1` `u8` `v1` `v2`; `full/f10`; [`f5`](probes/f5_nested_walks_of_one_vector.loft) | none measured; it is the idiom readers bring from other languages | **form**: the fix-up of the README's lowering table beside each move, for every place the frame holds.  Every mover and every place is in one frame, so the proof is local |
| **A vector held in another that grows** | `holder` | [`h7`](probes/h7_a_holder_grows_under_the_walk.loft) | 13 walks in selfhost (the loud sweep) | **form**: the walk reads its vector through its place (the holder and the index) at each step.  Growth changes no index, so no fix-up is needed.  An insert or a removal in the holder before the walked vector, or of the vector itself, registers as `move_body` ([`h8`](probes/h8_the_holder_inserts_before_the_walked_vector.loft), [`h9`](probes/h9_the_holder_removes_before_the_walked_vector.loft), [`h10`](probes/h10_the_walked_vector_leaves_its_holder.loft)).  The table follows the vector, not the index that named it, so the holder's index takes item 1's fix-up |
| **Two parameters that may name one store** (F2) | `move_param`, `move_param_type_unknown` | [`f2b`](probes/f2b_one_vector_through_two_parameters.loft)–`f2f`, `probes/p1a/` | **real**: 19 walks in selfhost, 1 in the tile-world game | **a finer proof, then the table**: see § F2 |
| **A move in a callee** (P2), two calls deep (F6) | `move_callee` | `follow/w5` `u3` `k4`; [`f6`](probes/f6_a_move_two_calls_deep.loft) | none | **the table**, unless @PLN239's variant *by index, followed* exists for its own reasons: then the callee's fix-up is that variant's (README § The lowering).  This plan builds no variant machinery |
| **A move through a function value** | `call_ref` | `follow/w6` | none | **the table**: an unresolved function value hides what it moves |
| **Recursion under a walk** (F1) | `move_body_callee` in a cycle | [`f1`](probes/f1_recursion_under_a_walk.loft) | none | **the table**: a place per depth is a chain of places, the table in another shape |
| **A generator that walks** (F4) | `yield` | [`f4`](probes/f4_a_generator_walks_what_its_caller_moves.loft) | the stdlib's cursor casts; the published library `script` 0.4.0 (`walk_from`) | **the table**: the mover runs while the walk's frame is suspended |
| **A cursor that leaves its frame** (F3) | `move_cursor`, the item walks | @PLN236 `full/r01`–`r08`, `follow/u6` | none | **the table**: a mover elsewhere cannot know the cursor exists |
| **A reorder under a walk** | the `sort` / `reverse` guard | `follow/w8` (refused where seen), `w9` (halted through a function value) | none | **as today**: refused where the compiler sees the walk, halted by the table where it does not |
| **A keyed cursor's change stamp** (F7) | not the walk table | @PLN236 `full/f13`, `f14` | — | **as today**: it hides nothing, since resuming by key is what a keyed walk means (open question 3 closes with this answer) |

## F2 — two parameters that may name one store

This is the only class real code has.  A call that shows its two arguments apart takes the
walk off the table (P1a).  What still holds the 18 selfhost walks are the calls whose
arguments the measure cannot place.  Those calls rest on chains of parameters handed on, which
end at the selfhost package's `pub` functions or at one of these leaves
(`p1a-apart-at-the-calls.md` § What holds the last 18):

| leaf the measure cannot show apart | calls on the chains |
|---|---|
| a block or a record built in place (`no place: a built value`) | 23 |
| both arguments rooted at one variable | 16 |
| a choice (`no place: a choice`) | 7 |
| an operator's result | 5 |
| the function taken as a value | 24 pairs |
| a `pub` function, callable from outside its unit | 119 pairs |

**The route is a finer proof inside the measure, and no new structure:**

- Two arguments rooted at one variable are apart when their places part at a field or an
  element and neither place's type can hold the other's.  `x.a` and `x.b` are different
  vectors, though they share a store.  It is P1's type test applied to the parted suffixes.
- A choice is apart when each of its arms is.
- A built value or an operator's result is apart when its root can be read, as the P1a trials
  did for a call's result and a block.

A `pub` function and a function taken as a value stay on the table where these proofs do not
reach: their callers are not in view.  That is the table's purpose.

Rejected: twins along each chain (139–167 functions copied per program, and the count would not
drop); apartness as a contract checked across units; `const` read as "shares no store".  Each
of these is a new structure or a new rule, built to avoid the table.

## Cases still to write

Each case is written first, hand-computed in its header and run on both backends with the
table, before its form is built (README § Phases: each cell becomes a suite cell with a
falsified receipt).

**A move in the walk's own body** — the lowering table's rows with no case yet:
- an insert ahead of the place (`j > i`);
- an append in the body (growth: no index changes);
- two moves in one step (two removals, or a removal and an insert);
- a move inside an inner loop that is not a walk (`while` removing several);
- a reverse walk with a removal before and after its place;
- nested walks with the removal between the two places (ahead of the outer, before the inner);
- a removal through another name of the walked vector in the same frame (a `&` link);
- a walk over a vector of text (the element the keep place holds);
- `#last` read after a move in the same step.

**A vector held in another**: a holder that is a record's field in a vector
(`rs[i].items` while `rs` grows or moves).

**F2's finer proof**, one cell that clears and one that keeps for each step:
- two different fields of one variable of the same vector type (`f(x.a, x.b)`: clears), and a
  field with its whole (`f(x.a, x)`: keeps; `c1d` keeps two links into one record);
- a choice whose every arm is apart (clears), and one with an arm that shares (keeps);
- an operator's result: a concatenation, a new store (clears); a `??` default rooted at either
  side (keeps when either shares).

The classes the table keeps (§ The classes) have their cases.

## The order to close

1. **P1b step b — the form for a move in the walk's own body**, with F5 (every place in the
   frame) and P3 (the loop variable).  Compared side by side with the table on both backends,
   with the switch `LOFT_NO_WALK_FIXUP` on and off (README § Phases).  The cases above must
   answer the same.
2. **The holder form**, the same way.
3. **F2's finer proof**: the three steps of § F2, each behind its own `LOFT_NO_*` switch, each
   with a suite cell under `R-WalkPlain` and a falsified receipt.  The census of the sample is
   re-measured after each.
4. **What the table is for**, written in `doc/claude/plans/236-feature-crossings/c10-full-iterator.md`
   and in `(I-Position)`: one line per class that stays, with its case.  The F1, F4 and F6
   cases graduate to suite cells under `I-Position`.
5. **P5, the crossing pass** over walks against links, `par`, closures and keyed collections.
6. **The Documentation lines** (README § Documentation): the formal rules, `INTERNALS.md` (the
   fix-up lowering, and the table as the fallback), `BOTH_BACKEND_SWITCHES.md`
   (`LOFT_NO_WALK_FIXUP`), the `@C` entry for the owner's ruling, `CHANGELOG_TECHNICAL.md`.
   Then the close.

P2 joins step 1 only if @PLN239's variant *by index, followed* is built before this plan
closes.  Otherwise a move in a callee is a class the table keeps.

## Found on the way

The F1 case found a defect of the C backend, on main as well: a callee written as a work twin
or a transient twin did not raise the walk depth.  Its walk freed the caller's walk, which
shared the caller's owner and site number, so the caller's loop stopped when the callee
returned.  Recursion under a walk gave `0:1 0:2 1:2 2:3 2:4`.  Fixed by `walk_frame`
(`src/c/mod.rs`), and guarded by the suite cell
`rules/iteration/I-Position/a-callee-that-walks-the-same-vector-leaves-the-callers-walk-running.loft`.
