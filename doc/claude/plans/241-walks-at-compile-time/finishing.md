<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN241 — the path to finishing: an empty walk table

**The owner's ruling (2026-12-07): this plan is finished and closed, not parked.**  Finished
means that no construction uses the walk table at run time.  Every walk is one of three
things: plain, followed by a fix-up the compiler wrote beside the move, or refused at compile
time with the better construction named.  Then the table is deleted: `src/walks.rs`, the
`loft_walk_*` functions of `src/c/loft_rt.h`, the reports of every operation that moves a
vector's elements, and the reorder halt in `sort` and `reverse`.  This replaces two lines of
README § Goal: "the table stays as the fallback" and "no program is refused".

Each class below has a case, a verdict on real use measured over real code, and a route, which
is either a form or a refusal.  A refusal is a diagnostic that names the construction to write
instead (`DIAGNOSTICS.md`), and it gets a suite cell under its rule.

## What real code does

Measured 2026-12-07 with the decline census (`LOFT_DECLINE_CENSUS_FN`, rule `R-WalkPlain`),
each program compiled from its own checkout:

| body | programs | registered walks |
|---|---|---|
| the sample: the self-hosted compiler's entry programs and `lib/` | 65 | 19 — 18 `move_param`, 1 `move_param_type_unknown`, all in `selfhost/` |
| the benches (`bench/NN_*`), the rewrite census's body | 23 | 0 |
| the published libraries' tests, benches and examples (`loft-libs-core`, `-game`, `-graphics`, `-net`, `-world`), dryopea, the tile-world game's tools | 245 | 1 — `apply_shape` in `tile-world-game/stamp.loft`, `move_param` |

**Only one class occurs in real code: two parameters that may name one store (F2).**  No real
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
| **A move in the walk's own body** (P1b step b), with nested walks of one vector and a slice whose end moves (F5) and the loop variable after the move (P3) | `move_body` | @PLN236 `follow/w1` `w2` `w3` `w4` `w7` `u1` `u8` `v1` `v2`; `full/f10`; [`f5`](probes/f5_nested_walks_of_one_vector.loft) | none measured; it is the idiom readers bring from other languages | **form**: the lowering table of the README, beside each move, for every place the frame holds |
| **A vector held in another that grows** | `holder` | [`h7`](probes/h7_a_holder_grows_under_the_walk.loft) | none | **form**: the walk keeps its vector as a place (the holder and the index) and reads it through that place at each step, so the vector can move without any index fix-up |
| **A move in a callee** (P2), two calls deep (F6), through a function value | `move_callee`, `call_ref` | `follow/w5` `w6` `u3` `k4`; [`f6`](probes/f6_a_move_two_calls_deep.loft) | none | **decision A** |
| **Two parameters that may name one store** (F2) | `move_param`, `move_param_type_unknown` | [`f2b`](probes/f2b_one_vector_through_two_parameters.loft)–`f2f`, `probes/p1a/` | **real**: 19 walks in selfhost, 1 in the tile-world game | **decision B** |
| **Recursion under a walk** (F1) | `move_body_callee` in a cycle | [`f1`](probes/f1_recursion_under_a_walk.loft) | none | **refusal**: a frame per depth needs a place per depth, and a chain of places is the table |
| **A generator that walks** (F4) | `yield` | [`f4`](probes/f4_a_generator_walks_what_its_caller_moves.loft) | none (every walk inside a generator registers today) | **refusal by borrow**: a vector that a live generator walks cannot be moved while the generator lives (deps, `OWNERSHIP_MODEL.md`), so the generator's walk is plain |
| **A cursor that leaves its frame** (F3) | `move_cursor`, the item walks | @PLN236 `full/r01`–`r08`, `follow/u6` | none (no `as iterator<…>` cursor or iterator-typed field) | **refusal by borrow**, as F4; or the cursor owns a copy, as `(I-Snapshot)` gives a hash (decision D) |
| **A reorder under a walk** | the `sort`/`reverse` guard | `follow/w8` (refused), `w9` (halted at run time) | none | **refusal**: the halt through a function value becomes a compile-time refusal, which needs decision A's answer for function values |
| **A keyed cursor's change stamp** (F7) | not the walk table | @PLN236 `full/f13`, `f14` | — | **decision D**: measure the seek against the stamp |

### Decision A — a move in a callee: form or refusal

- **Form:** the callee is compiled in the variant *by index, followed*, which takes each
  reachable place by `&` and carries the fix-up at its own moves (@PLN239 P4 S4, the variant
  registry).  This plan would wait on @PLN239.  Hand forms: @PLN236 `h4`, `h5`.
- **Refusal:** a call inside a walk whose callee may move the walked vector is refused, and
  the diagnostic names collecting the removals and applying them after the loop, or a loop by
  index.

**Recommendation: the refusal.**  No real program has the shape, and it does not tie this
plan to @PLN239.  The form can come later as a new feature if a consumer asks for it.  A
function value of unknown target is refused the same way, unless its type says it moves
nothing (@C187).

### Decision B — two parameters that may name one store

This class needs a real route, because real code has it.  The 18 selfhost walks sit in
functions of the `selfhost` package, held back through chains of parameters handed on
(`p1a-apart-at-the-calls.md` § What holds the last 18).  Routes:

1. **Twins along each chain:** 139–167 functions copied per program, and the `pub`
   originals stay registered.  Rejected.
2. **Apartness as a contract of the function, checked at every call** (recommended).  The
   requirement "parameters i and j share no store" is inferred inside a unit (P1a's
   measure).  A call that hands on its own parameters passes the requirement to its caller,
   and the requirement of a `pub` function goes out with the unit.  A program's compilation
   checks it at its own calls, since it parses the library's source anyway.  A call that
   cannot show apart is refused.  Measured on the selfhost chains, the calls that cannot show
   apart today:

   | reason the call cannot show apart | calls |
   |---|---|
   | `pub`: callable from outside (the contract then goes to the programs) | 119 pairs |
   | the function taken as a value | 24 pairs |
   | an argument that is a block or a record built in place (`no place: a built value`) | 23 |
   | both arguments rooted at one variable | 16 |
   | an argument that is a choice (`no place: a choice`) | 7 |
   | an argument that is an operator's result | 5 |

   Most of the last four can be shown apart by a finer measure: two different fields of one
   record are different vectors, and a choice is apart when each of its arms is.  The
   remaining calls are the real refusals, and the selfhost code changes there.  A function
   taken as a value carries the requirement in its type, or is refused as a value.
3. **The callee form with an identity check:** decision A's form plus one comparison at the
   move, applied only when the moved vector is the walked one.  This needs @PLN239.
4. **`const` means unshared** (decision C): a `const` parameter's store is shared with no
   other parameter at any call, which is checked where the call is compiled.  It clears
   `apply_shape`, whose walked `t` is `const`.  It is a language rule, and it composes with
   route 2.

### Decision C — does `const` exclude sharing?

It is a rule about the meaning of `const`.  If yes, `B-Ref` gains a clause, and a call that
hands one store to a `const` parameter and to a written one is refused.  If no, `apply_shape`
goes through route 2.

### Decision D — what a cursor or a keyed walk holds

- F3: a cursor that leaves its frame is refused, or it walks its own copy.
- F7: does the change stamp stay?  It is a run-time check, but it hides nothing: resuming by
  key is what a keyed walk means.  Measure the seek at every step against the stamp first.

## The order

1. **The owner's decisions** A–D, each read with the cases above.
2. **The deny switch:** `LOFT_WALK_TABLE_DENY=1` turns every walk the compiler would register
   into a compile error that names its reason.  Run it over the bodies above.  It is the
   measure of what is left at every step, and the final state once flipped on.
3. **The forms:** a move in the walk's own body (with F5 and P3), and a vector held in
   another that grows.  Each is compared side by side with the table, on both backends,
   switch on and off (README § Phases).
4. **F2 by decision B:** the finer measure first, then the contract, then the refusals with
   the selfhost code changed where it does share.
5. **The refusals:** a move in a callee (if A is the refusal), recursion under a walk, a
   generator or cursor walk under the borrow rule, and a reorder under a walk.  Each gets its
   diagnostic code, its suite cell and a falsified receipt.
6. **The deletion:** the table, the reports, the reorder halt, the `OpWalk*` operators.  The
   rules `(I-Position)`, `(R-WalkPlain)` and the reorder clause of `(B-Ref-Reshape)` are
   restated with the compiler as their only mechanism.
7. **P5, the crossing pass:** the plan ships surface (refusals), so the pass runs before the
   plan closes (`_LIFECYCLE.md`).
8. **The Documentation lines** (README § Documentation), then the close.

## Found on the way

The F1 case found a defect of the C backend, on main as well: a callee written as a work twin
or a transient twin did not raise the walk depth.  Its walk freed the caller's walk, which
shared the caller's owner and site number, so the caller's loop stopped when the callee
returned.  Recursion under a walk gave `0:1 0:2 1:2 2:3 2:4`.  Fixed by `walk_frame`
(`src/c/mod.rs`), and guarded by the suite cell
`rules/iteration/I-Position/a-callee-that-walks-the-same-vector-leaves-the-callers-walk-running.loft`.
