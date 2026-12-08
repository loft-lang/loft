<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 241 — A walk follows its elements at compile time: the walk table only where the compiler cannot follow

## Status

Next ([loft-lang/plans#241](https://github.com/loft-lang/plans/issues/241)).  Opened
2026-12-06 on the owner's direction: run-time logic that covers for what the compiler did not
settle is not wanted, and the walk table is a mechanism a reader cannot hold in their head.
The owner's condition is care: the table is built and its answers are right, so nothing of it is
removed before P0's cells have each been tried and the old and the new lowering have run side
by side.  P0 is done, the count by class, and P1 is built: a walk that a move through another parameter
cannot reach, by type, is off the table (119 → 41 registered walks in the sample).  P1a's rule
is built and verified: a walk whose two parameters every call shows apart is off it too (41 → 28),
P1b's first step takes off the two walks whose move is followed by a `return` (28 → 26), and
P1a's two trials, a call's result and a block as arguments, take off seven more (26 → 19).  Three hand-written probes and the census are measured (§ What is
measured); P0 holds the cells that could still prove the design false.

**The plan is finished and closed, not parked (owner, 2026-12-07).**  The table stays where
the compiler cannot prove another form, and no other structure is built in its place.  The
path, each class with its case, what each class is for in loft, what real code does (four
classes occur in it: F2, the holder, a callee's move, the generator) and each route:
[finishing.md](finishing.md).  Every class has its cases, written and answering on both
backends.  The holder form (P1c), F2's finer proof (P1d) and P1b step b are built, what the
table is for is written (`@C195`), P5's crossing pass is done and its defect (loft#2840) fixed,
and the docs are written.  Both owner calls are answered: an insert at the place of the walk's own removed element is
behind the walk (`(I-Position)`), and the walk count is held on the PR by the walk census
(open question 4).

## Goal

A `for` over a vector, or a cursor over one, that meets a change of that vector while it runs
gives every element once and skips none (`@FR-I-Position`), **and the reason fits in one
sentence a reader can check against the source: the compiler wrote the adjustment beside the
change.**

Today the reason is a table: every running walk that may meet a move registers in it
(`src/walks.rs`, its twin in the C runtime), every operation that moves a vector's elements
reports to it, entries leave on every exit including an unwinding panic, and `sort` and
`reverse` consult it to halt the program.

**The table stays as the fallback, and its use only falls (owner, 2026-12-06).**  A walk the
compiler can follow by itself leaves the table; a walk that is hard to prove right stays on it,
with today's answers, until its case is worked out.  No program is refused to get a walk off
the table, and the table is deleted only if its count reaches zero.

**One table, and nothing beside it (owner, 2026-12-06).**  The table is the general answer on
purpose: a mover cannot know who walks its vector, and the only other way to tell the walkers
is a set of callbacks per special case, which is as much run time and harder to read.  So a
class leaves the table only for a form the compiler writes out in full.  A form that needs its
own run-time structure — a chain of places handed down the frames, a callback, a second list —
is the table in another shape, and that class stays on the table.

## The invariant

**A followed walk's place is a container and an index held by the frame that walks, and every
operation that can move that container's elements while the walk runs is a statement the
compiler has seen, carrying the fix-up of every place it can reach.  A walk for which the
compiler cannot show that stays on the table.**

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
| a reorder | — | as today: refused where the walk is seen, halted where it is not |

- **A callee that moves** is compiled in a form that takes each reachable place by `&`, with
  its keep place, and carries the fix-ups at its own moves.  It is the mode *by index,
  followed* of the variant registry
  ([239 § the variant registry](../239-runtime-lifetime-removal/p4-variant-registry.md)), so
  this plan builds no variant machinery of its own.
- **The keep place** is one place per walk, of the element's own shape, owned by the walking
  frame and released where the frame ends
  ([236 § A removal followed at compile time](../236-feature-crossings/p3-element-links.md#a-removal-followed-at-compile-time-2026-12-06)).
- **A mover the compiler cannot see**, and every case of § Where the design can fail that has
  no compile-time form yet, keeps the walk on the table as today.  A walk is followed by
  fix-ups only when EVERY move that can reach it has one: there is no half-followed walk.

## What is measured

Hand-written forms, each hand-computed in its header, both backends, `LOFT_STRICT_STORES=1`,
branch tip e931d13f41:

| probe | covers | result |
|---|---|---|
| [`probes/h5_walk_without_table.loft`](probes/h5_walk_without_table.loft) | `follow/w1` `w2` `w3` `w4` `w5` `w7`: a removal before, an insert before, `e#remove`, a removal ahead, a removal in a callee, a removal of the element itself | every line as `(I-Position)` answers with the table |
| `236 …/follow/h3_removal_fixup_in_frame.loft` | `u8`, and the loop variable written after its own element is removed | as C14's table gives G2 |
| `236 …/follow/h4_removal_fixup_in_callee.loft` | `u3`: a callee that may remove any element | as C14's table gives G2 |

Why each walk is registered today, read from the compiler's own report
(`LOFT_DECLINE_CENSUS_FN`, rule `R-WalkPlain`, its reason split by P0), over 65 programs — the
self-hosted compiler's entry programs in this tree and the libraries under `lib/`, functions
counted once:

| reason | what registers the walk | walks |
|---|---|---|
| `move_param_apart_by_type` | a move rooted at ANOTHER parameter that may share the walked one's store (`data::store_sharing_params`), where the moved place's declared type is not the walked vector's and cannot hold it | 78 — plain since P1 |
| `move_param_apart_at_calls` | the same, where the moved place is of the walked vector's type or may hold it, and every call shows the two parameters apart | 20 — plain since P1a: 13 handed variables, 7 more a call's result or a block |
| `move_param` | the same, where some call does not show them apart | 18 |
| `move_param_type_unknown` | the same, where a place's type cannot be read off its steps (`Parser::place_types`: a keyed lookup, an unknown layout — here the record that holds a vector inside a vector) | 1 |
| `move_body` | a move the body makes on the walked vector | 2 — plain since P1b step a |
| `move_callee`, and every mix | a move a callee makes | 0 |
| `move_cursor`, `call_ref`, `yield`, `holder` | a cursor's removal, an unresolved function value, a generator, a holder that grows | 0 |

119 walks, a function's walks counted once at its largest count over the programs, each walk its
own census site (`R-WalkPlain` keyed a site by function name and loop variable until 1135b816d6,
which folded the selfhost's sixteen `fn call` into one name and gave 117, then 40 after P1).  All are in the self-hosted compiler; the libraries register none, and no `as
iterator<…>` cursor or iterator-typed field occurs in the sample.  **So the table is not, in
this code, serving walks whose vector changes under them: 116 of its 119 walks are there because
the compiler cannot rule out that two parameters name one store.**  What takes them off is a
proof that the two are apart, and then nothing reaches the walk — no fix-up is needed at all.

### What P1 leaves, and why

Every walk still registered for a move through another parameter is one shape: the function
walks a vector it was HANDED — a parameter, or the capture of a parameter's field — and calls
on with a context record (`e`, `vars`, `x`, `w`, `s`) whose own fields the callee changes.
The declared types cannot tell the two apart; only the call can.  Counted with the five
programs that abort after the pass (99 walks in 77 functions, counted with the folding key; the 38 above are the part in
programs that compile):

| why the types do not separate them | walks |
|---|---|
| the context holds a vector of the walked vector's own type that a callee changes (`vector<integer>` under `e` or `vars`: 34; `vector<Node>` under `w` and `x`: 20, under `e` and `vars`: 11; `vector<TypeT>`: 13; one `vector<Sum>`) | 80 |
| no vector of that type is changed, but one whose elements hold it is (`vector<TypeT>`, `vector<DbParts>`, `vector<Capture>` hold a `vector<integer>`; `vector<Arm>`, `vector<Fact>`, `vector<Inputs>` hold a `vector<Node>`) | 18 |
| the mover's place cannot be typed (the record that holds a vector inside a vector) | 1 |

All but three of the movers are a callee's.  What clears a walk here is P1a's proof at the
call that the handed vector is not inside the context, or a narrower summary of WHICH field of
the context a callee changes and whether the handed vector can be that field.

**Not counted:** five programs the build could not compile (`selfhost/front/loft.loft`,
`front/elab.loft`, `front/create.loft`, `bench/run_front.loft`, `compare/passed.loft` abort in
the compiler, with and without the census) — the largest of the sample among them; and the
consumer games.  **Not measured:** at how many CALLS of those 73 functions the two arguments
are visibly apart.

**What the 114 look like**, read from the sources: a function takes the compiler's context and
a vector of IR nodes, walks the nodes, and appends to a buffer that hangs off another
parameter — `assign_seq(x: Cx, w: W, ops: vector<ir::Node>, …)` in `selfhost/src/cgen_fn.loft`
walks `ops` and writes through `w`.  `(R-WalkPlain)` asks the question at the level of the two
PARAMETERS: may one's type hold the other's (`data::store_sharing_params`)?  It may, so the
walk is registered.  The question that decides it is narrower, and the compiler holds its
answer: **a move on a vector reaches a walk only if it is the walked vector or a vector whose
elements hold it**, and a vector of text lines is neither for a vector of IR nodes — by their
types, wherever the two sit and whatever store they share.

## Where the design can fail — P0's cells

Each is a claim above that no probe has tried.  P0 writes the cell, hand-computes it and runs it
on both backends.  A case with a compile-time form joins a phase; one without stays on the
table and is listed here as what the table is still for.

| # | the case | why it is hard | the cell |
|---|---|---|---|
| F1 | **recursion under a walk**: `fn f(v) { for e in v { … v.remove(0); f(v); } }` | the number of running walks is the recursion depth, a run-time number; a callee form takes a fixed number of places.  A chain of places handed down the frames is the table in another shape, so unless a bounded form exists the class stays on the table | `probes/f1-*`: the shape by hand; the census of how many of the 116 walks sit in a recursive cycle that moves |
| F2 | **two parameters that may name one vector**: `g(a, b)` walks `a` and removes from `b` (`shares_a_param_store`) | whether the removal reaches the walk is known at the call, not in `g` | `probes/f2-*`: `g` in two forms chosen by the caller; a caller that cannot tell (`g(vs[i], vs[j])`) |
| F3 | **a cursor that leaves its frame**: stored in a field, returned, captured, handed to a function that steps it | a mover elsewhere cannot know the cursor exists | `probes/f3-*`: the eight routes of `c10-shared-cursor/full/` `r01`–`r08` by hand; the alternatives tabled per route — it stays on the table, or the cursor owns a copy as `(I-Snapshot)` gives a hash |
| F4 | **a generator that walks** a vector its caller moves between two steps | the walk's frame is suspended while the mover runs | `probes/f4-*`: the caller holding the place for the generator, by hand |
| F5 | **nested walks** of one vector, and a slice walk whose END moves | one move, several places; a place with two numbers | `probes/f5-*`: two and three levels; `c10-shared-cursor/full/f10` by hand |
| F6 | **a move two calls deep** and through a function value holding one function (`w6`, @C187) | the form must reach through every call between | `probes/f6-*` |
| F7 | **a keyed walk's resume** (`c10-shared-cursor.md` planned a change stamp on the collection; none was built): a body that cannot write the collection steps by position; one that can steps by key, from a per-thread hint of its last tree position that one key compare checks before each use, and seeks the key otherwise (`btree::step_by_key`, `loft_bt_step_by_key`) | a run-time check, but one that hides nothing: resuming by key is the meaning, and the hint holds no fact a program depends on | measured in open question 3 |

## Phases

| phase | size | what | red when |
|---|---|---|---|
| **P0 — the count, by class — DONE** | XS | `(R-WalkPlain)`'s reason `move` split by where the movers sit (`walk_decline_reason`, `src/parser/walk_position.rs`): `move_body`, `move_callee`, `move_param` and their mixes, `move_cursor`.  The classes add up to the 116 of the unsplit count, and the IR of 13 programs is byte-identical before and after.  The count is held in CI by the walk census (open question 4).  Owed: the five programs, a recursive cycle told from a plain callee | — |
| **P1 — a move that cannot reach the walk, by type — BUILT** | S | the class that held 116 of 119.  The shared-parameter test compares the MOVED place's own type with the walked vector's — the same vector type, or one that may hold it (`data::type_may_hold`) — and a walk every such mover is apart from stays plain; `LOFT_NO_WALK_APART=1` registers it as before.  A field read from a struct-enum value whose variant the place does not name counts every variant with a field there, less the candidates the place's later steps or its use rule out: a field that has no element or no field where the place reads one, a walked place that is no vector, a mover that is a scalar.  A walk's source places are names of one vector (`walk_source_places`), so its type is one every name gives: the local a capture binds names it exactly where the resolved place counts every variant.  Registered walks over the sample: 119 → 41.  The cells answer alike with the rule on and off on both backends, as do 64 walk and cursor probes of @PLN236 and the 65 programs that compile; a build that clears the same-type class too answers `1 2 4` in `f2b` and `1 2` in `f2c`.  Its cell: `rules/rewrites/R-WalkPlain/a-move-through-another-parameter-is-apart-by-type-only-when-it-cannot-hold-the-walked-vector.loft` in the suite, falsified by a patch that takes every such move as apart by type | `probes/f2a` (cleared, answers unchanged), `f2b` (one vector through two parameters), `f2c` (the moved vector holds the walked one), `f2d` (a variant's fields: one cleared, one kept), `f2e` (another variant holds a scalar at the field's position: one cleared, one kept), `f2f` (a capture names the walked type where another variant holds the mover's: one cleared, one kept; a build that takes every name's candidates registers both) |
| **P1a — two parameters proved apart at the calls — BUILT** | M | what P1 leaves: by type the two may be one.  The fact is each call's: a pass over every call of the function shows the two arguments share no store, and one call that cannot show it leaves the function on the table.  A twin per call (`src/twins.rs`) only if that holds back functions whose other calls can show it.  Steps a (the measure, report only) and b (15 cells where the two do share) are done; a `pub` function of a library package and the standard library are refused, each being built without its callers (the two-program cell `probes/p1a/c4_library/`).  Step c, the rule, is built behind `LOFT_NO_WALK_APART_CALLS=1`: registered walks 41 → 28 (13 walks in 11 functions), and the walks it leaves are those its measure leaves, rule on and off.  Its cells are three suite cells under `rules/rewrites/R-WalkPlain/` (claims C1–C3, the `c1`–`c3` and `d` probes), each failing with `1 2 4` on a build whose measure answers "apart" for every pair; the library case is `tests/walk_apart_at_calls.rs`, which `loft --tests` cannot reach.  The full suite is green with the rule on.  The two trials are built: a call's result is rooted at the buffer its caller hands (`LOFT_NO_WALK_APART_RESULT=1`), a block where the place it ends in is (`LOFT_NO_WALK_APART_BUILT=1`); 26 → 19, with the cell `a-fresh-value-handed-to-a-walking-function-is-apart`.  Design, the claims and what the cells found: [p1a-apart-at-the-calls.md](p1a-apart-at-the-calls.md) | one cell per claim C1–C3: the two parameters do share, the vector changes under the walk |
| **P1b — a move in the walk's own body** | S | **Step a, BUILT:** a move after which every path reaches a `return` before any `break` or `continue` meets no next step (`body_without_exits`, `LOFT_NO_WALK_EXIT=1` reads the whole body).  The sample's two `move_body` walks are this shape — `own::remove_value` removes and returns, `store_records_state::normal_alts` writes `return []` into the return buffer it walks — and both keep their plain step.  Its cell: `rules/rewrites/R-WalkPlain/a-move-after-which-every-path-leaves-the-walk-reaches-no-step.loft`, falsified by a build that counts a jump, a loop or a one-branch `if` as leaving.  **Step b, BUILT:** the fix-up beside each move the body makes, for the walk's POSITION only (the loop variable keeps today's behaviour); a whole-vector walk whose every move is an insert or a removal its body makes by a name of the walked vector leaves the table (`follow_moves_in_a_plain_walk`, `src/parser/walk_follow.rs`).  A forward walk keeps a cursor one past its place, which the step reads, so the removal of the current element leaves it on the place with no flag; a reverse walk needs none.  A walk whose holder grows as well also re-reads its vector (P1c's form), and the removal proof `@C190` reads a plain walk's index off its step.  `LOFT_NO_WALK_FIXUP=1` registers it as before.  No walk of the sample needs it; 20 probe walks leave the table, and every probe answers alike with the step on and off on both backends.  Its cell: `rules/rewrites/R-WalkPlain/a-walk-that-moves-its-own-vector-follows-each-move-without-the-table.loft`, falsified by a build that takes the walk off the table without writing the fix-ups.  Registered walks over the sample: 28 → 26; the 266 walk and cursor probes of @PLN236 and this plan answer alike with the step on and off on both backends, but for the timing probes' milliseconds.  **Slices, `clear`, `x#last`, links and siblings, BUILT:** a slice walk follows on its own cursor and moves the bound its step reads; a `clear` leaves a forward walk before the first place; `x#last` reads the cursor; a `&` bind at the walked vector is its name; a sibling at another constant index is apart; a walk over `vv[k]!` re-reads the chain the unwrap checked.  `LOFT_NO_WALK_FIXUP_SLICE=1` registers a slice walk as before.  Its cell: `rules/rewrites/R-WalkPlain/a-walk-over-a-slice-or-one-that-clears-follows-its-moves-without-the-table.loft` | `follow/w1` `w2` `w3` `w4` `w7`, `u8`, `v1`, `v2`, `k1`–`k7`, `b3`, `b4`, `b6`, `b7`, `f5` and the suite's `I-Position` cell differ from the table's answers on either backend |
| **P1c — the holder, growth — BUILT** | S | the walk re-reads its vector at each use through the expression that defined its view, down to a root the growth does not move (`reread_holder_views`, `src/parser/walk_holder.rs`): a chain of field and element reads with constant, once-assigned or unwrapped (`x!`) indices; any other shape keeps the table.  `LOFT_NO_WALK_HOLDER=1` registers it as before.  An element move of the holder itself (an insert or a removal before the walked vector, or of it) is followed by step 3's holder index: the walk reads its vector at `vv[at]` and `at` takes the fix-up; the removal of the walked vector ends the walk (`follow_holder_moves`, `LOFT_NO_WALK_HOLDER_MOVES=1`; `h8`–`h10`, and a matrix of ten more shapes).  Its cell: `rules/rewrites/R-WalkPlain/a-walk-only-a-holders-growth-reaches-re-reads-its-vector.loft`, falsified by a build that takes the walk off the table without the re-read (it walks 103 elements and grows the holder five times) | `h7`, `h12`, `h13`, `h14`, the suite cell's `test_outer_growth_rekey_early_return_and_forward_callee` |
| **P1d — F2's finer proof — BUILT** | S–M | inside P1a's measure: two places read under one variable are apart where they read different fields of one struct record (`places_part`), a choice where every arm is (`choice_arms`); an operator's result is an unwrap, which P1a's block rule already places, and a mover typed through a call needed nothing more.  `LOFT_NO_WALK_APART_PARTS=1` and `LOFT_NO_WALK_APART_CHOICE=1` take each back.  It clears the `g` cases and none of the selfhost's walks (69 `move_param` before and after): those chains end where no call can show the two apart, a `pub` function or a function value, which is what the table is for.  Its cell: `rules/rewrites/R-WalkPlain/two-fields-of-one-record-are-apart-and-a-choice-is-apart-when-each-arm-is.loft`, falsified by a build whose measure answers "apart" for every two places under one variable.  No twins, no contract | `g1`–`g3`, each one call cleared and one kept |
| **P2 — a move in a callee — STAYS ON THE TABLE** (P4) | M | **the table**, unless @PLN239's variant *by index, followed* exists for its own reasons; then the followed form on its registry | `follow/w5`, `w6`, `u3`, `k4`; a callee two deep (F6) |
| **P3 — the loop variable — DONE by @PLN236 C13 step 4** | S | @PLN236 C13 step 4 for the walks P1 and P2 took off the table: the variable follows too, the copy only at the removal of its own element | `follow/u1`, `u3`, `u8`, `v1`, `v2` |
| **P4 — what the table is for — DONE** (`@C195`) | S | F1 (recursion), F3 (a cursor leaving its frame), F4 (a generator), a function value and a callee's move stay on the table (owner, 2026-12-07: no other structure replaces it).  Their cases graduate to suite cells under `I-Position`, and `(I-Position)` and `c10-full-iterator.md` name each class with its case | `f1`, `f4`, `f6`, `follow/w6`, `full/r01`–`r08` differ from the table's answers |
| **P5 — the crossing pass — DONE** | S | the feature crossing pass over walks against links, `par`, closures and keyed collections (STABILITY_METHOD.md): [`probes/p5/`](probes/p5/); it found loft#2840, a closure over the walked vector that moves it, fixed with the cell `rules/iteration/I-Position/2840-…`; across a library it found loft#2842 and loft#2843 (walks and moves across a compiled library), both fixed | `probes/p5/c01`–`c09` differ from their hand-computed lines |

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

1. Which hard class is worth a compile-time form at all?  Answered: those the compiler can
   prove (own body, holder, F2); the rest stay on the table (finishing.md § The classes).
2. Does the sample's picture (no `call_ref`, no `yield`, no cursor) hold in the games and in
   the five programs that do not compile?  In the 245 real-code programs that compile, yes
   (finishing.md § What real code does); `crawler`, the game's `main.loft` and the five
   programs still do not compile.
3. F7: is a change stamp that only skips a seek run-time logic to remove?  Answered: no stamp
   exists, and the hint that took its place stays.  Seeking at every step instead gives the same
   answers (the `I-Resume` cells and @PLN236 `full/f13`, `f14`, both backends) and costs 1.6× on
   the interpreter, 5.5× native (finishing.md § F7, measured).  A change stamp would cost every
   write into every keyed collection a counter bump to save what the hint saves with one compare.
4. Where is the count of registered walks held?  Answered (owner, 2026-12-08): on the PR, over
   every selfhost entry program — the walk census (`scripts/walk_census.py`, `make
   walk-census`, baseline `bench/portal/walk_census.tsv`), in the Linux corpus leg beside the
   rewrite census.  The rewrite census cannot: its benches leave no walk on the table with or
   without `LOFT_NO_WALK_APART_CALLS=1`, and the suite cannot either, since such a change only
   costs speed.  Measured on the debug build CI runs: 53 programs counted in 1 min 55 s four
   at a time, 35 walks (`scoped` 34, `cgen` 29, the rest shared), the same on a second run;
   with `LOFT_NO_WALK_APART_CALLS=1` it fails, naming the walks that came back.  The five
   programs of open question 2 do not finish compiling in 300 s and are recorded as skipped.
   A regression of the holder form (P1c) reaches no selfhost walk: its suite cell guards it.

## Cross-arc dependencies

- **@PLN236 C10 and C13** — the rules this plan re-implements; C13's steps 4 and 5 are its
  P1 and P2 seen from the link's side.
- **`@FR-Fact-Twin`** (`src/twins.rs`, @PLN211) — the registry of twins P1 and P2 add an
  assumption to; @PLN239 P4 S4 uses the same one.

## Documentation

- `doc/claude/formal/` — `(I-Position)`, `(R-WalkPlain)` and the reorder clause of
  `(B-Ref-Reshape)` restated as each class leaves the table: the rule's answer is the same, its
  mechanism is the compiler's.
- `doc/claude/plans/236-feature-crossings/c10-full-iterator.md` — which walks the table
  still serves.
- `doc/claude/INTERNALS.md` — the fix-up lowering, and the table as the fallback.
- `doc/claude/BOTH_BACKEND_WALK_SWITCHES.md` — `LOFT_NO_WALK_FIXUP`, the comparison switch, and every other switch of the rule.
- `doc/claude/DESIGN_DECISIONS.md` — the decision, with its `@C` tag and guard.
- `CHANGELOG_TECHNICAL.md` — each class that left the table; no answer changes.

## See also

[236 § C13](../236-feature-crossings/README.md#c13--a-link-follows-its-element-the-owners-direction) ·
[c10-full-iterator.md](../236-feature-crossings/c10-full-iterator.md) ·
[p3-element-links.md](../236-feature-crossings/p3-element-links.md) ·
[239 p4-variant-registry.md](../239-runtime-lifetime-removal/p4-variant-registry.md)
