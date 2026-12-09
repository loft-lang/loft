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

**Real code has four classes:** two parameters that may name one store (F2: 19 selfhost walks
and `apply_shape`), a vector held in another (13 selfhost walks, which the decline census does
not list), one move in a callee (selfhost `finish_enum`) and the generator walks of the stdlib
and `script`.  No real program removes from a vector inside its own walk, through a cursor or
a function value, or under recursion.  What these programs write instead: a new vector that
replaces the old one (`kept += [old]; l.bars = kept` in `apply_shape`), `e#remove` for the
element the loop is on, and "collect, then remove after the loop".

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
| **A vector held in another that grows** | `holder` | [`h7`](probes/h7_a_holder_grows_under_the_walk.loft), [`h12`](probes/h12_a_match_capture_while_the_holder_grows.loft) | 13 walks in selfhost (the loud sweep) | **form**: the walk reads its vector through its place (the holder and the index) at each step.  Growth changes no index, so no fix-up is needed.  An insert or a removal in the holder before the walked vector, or of the vector itself, registers as `move_body` ([`h8`](probes/h8_the_holder_inserts_before_the_walked_vector.loft), [`h9`](probes/h9_the_holder_removes_before_the_walked_vector.loft), [`h10`](probes/h10_the_walked_vector_leaves_its_holder.loft)).  The table follows the vector, not the index that named it, so the holder's index takes item 1's fix-up |
| **Two parameters that may name one store** (F2) | `move_param`, `move_param_type_unknown` | [`f2b`](probes/f2b_one_vector_through_two_parameters.loft)–`f2f`, `probes/p1a/`, `g1`–`g3` | **real**: 19 walks in selfhost, 1 in the tile-world game | **a finer proof, then the table**: see § F2 |
| **A move in a callee** (P2), two calls deep (F6) | `move_callee` | `follow/w5` `u3` `k4`; [`f6`](probes/f6_a_move_two_calls_deep.loft) | none | **the table**, unless @PLN239's variant *by index, followed* exists for its own reasons: then the callee's fix-up is that variant's (README § The lowering).  This plan builds no variant machinery |
| **A move through a function value** | `call_ref` | `follow/w6` | none | **the table**: an unresolved function value hides what it moves |
| **Recursion under a walk** (F1) | `move_body_callee` in a cycle | [`f1`](probes/f1_recursion_under_a_walk.loft) | none | **the table**: a place per depth is a chain of places, the table in another shape |
| **A generator that walks** (F4) | `yield` | [`f4`](probes/f4_a_generator_walks_what_its_caller_moves.loft) | the stdlib's cursor casts; the published library `script` 0.4.0 (`walk_from`) | **the table**: the mover runs while the walk's frame is suspended |
| **A cursor that leaves its frame** (F3) | `move_cursor`, the item walks | @PLN236 `full/r01`–`r08`, `follow/u6` | none | **the table**: a mover elsewhere cannot know the cursor exists |
| **A reorder under a walk** | the `sort` / `reverse` guard | `follow/w8` (refused where seen), `w9` (halted through a function value) | none | **as today**: refused where the compiler sees the walk, halted by the table where it does not |
| **A keyed walk's resume** (F7) | not the walk table | @PLN236 `full/f13`, `f14` | — | **as today**: it hides nothing, since resuming by key is what a keyed walk means (§ F7, measured) |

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

## F7, measured

A keyed walk whose body cannot write the collection steps by position (`step_by_position`,
`src/parser/collections.rs`).  One whose body can steps by key: a per-thread hint, kept outside
the store, names the tree position of the record it gave last, and one key compare checks it
before each use; where the record or its key changed, the step seeks the next key.

| form | answers | interpreter | native |
|---|---|---|---|
| by position (a body that only reads) | — | 330–375 ms | 18–21 ms |
| by key, the hint (a body that calls a function) | — | 280–300 ms | 28–30 ms |
| by key, a seek at every step (the hint switched off) | as the hint's: the `I-Resume` cells and `full/f13`, `f14`, both backends | 480–490 ms | 159–165 ms |

An `index<P[k]>` of 300 000 records walked 10 times, release build, three runs each.  The hint
stays: it is a cache checked before every use, and dropping it changes no answer and costs
1.6× and 5.5×.  A change stamp on the collection would cost every write into every keyed
collection a counter bump to save what the hint saves with one compare.

Two findings, neither blocking the close:

- **The proof that a body cannot write could be widened** to calls that cannot reach the
  collection, as P1 proves a vector move apart by type.  It saves at most a third of a native
  step (30 → 19 ms here), only in walks whose body calls a function.  Not built.
- **On the interpreter the positional step is slower than the step by key**, though it does
  less: 330–375 ms against 280–300 ms with a call in the body.  The native backend has the
  expected order.  Not yet explained.

## The cases

Every shape the lowering table and the classes name has a case, hand-computed in its header
and answering so on both backends with the table.  The suite cell
`rules/iteration/I-Position/a-vector-walk-follows-its-elements.loft` holds most of them; the
probes here hold the rest, and graduate to suite cells with the form each one tests.

**A move in the walk's own body** (`move_body`):

| shape | case |
|---|---|
| removal at, before and after the place; insert before, at and ahead of it; clear, then append | the suite cell, `test_remove_at_before_after_and_combo`, `test_insert_before_at_after_and_append`, `test_clear_and_post_clear_append` |
| a reverse walk, a removal and an insert either side of its place | the suite cell, `test_rev_vector_walk` |
| a slice whose bounds move | the suite cell, `test_slice_walk_follows_bounds_and_elements` |
| `#last` read after a removal at the tail | the suite cell, `test_cursors_consumers_last_and_reorder_before_exit` |
| a removal through a `&` link to the walked vector | `rules/iteration/I-Write/2733-…` |
| two moves in one step | [`b3`](probes/b3_two_moves_in_one_step.loft) |
| the moves made by an inner `while`, so their count is known only at run time | [`b4`](probes/b4_removals_in_an_inner_while.loft) |
| two walks of one vector, the removal before both | [`f5`](probes/f5_nested_walks_of_one_vector.loft) |
| two walks of one vector, the removal between their places | [`b6`](probes/b6_nested_walks_removal_between.loft) |
| a walk over texts, the loop variable read after its element is removed | [`b7`](probes/b7_a_vector_of_text.loft) |

An append in the walk's own body is refused (`@FR-I-For`: the walk would never end), so it
needs no form.  An append through a helper is followed, and the suite cell has it.

**A vector held in another** (`holder`): the holder grows ([`h7`](probes/h7_a_holder_grows_under_the_walk.loft));
a record's field in a vector whose holder grows, then a removal in the walked vector (the
suite cell, `test_outer_growth_rekey_early_return_and_forward_callee`); the elaborator's shape,
a `match` capture of a node's vector field while a callee appends nodes
([`h12`](probes/h12_a_match_capture_while_the_holder_grows.loft)); an insert or a removal in the
holder before the walked vector, and the walked vector leaving it (`h8`–`h10`).

**F2's finer proof**, one call that the proof clears and one that it keeps:

| step | clears | keeps | census today |
|---|---|---|---|
| two fields of one variable | `f(t.a.items, t.b)` | `f(t.a.items, t.a)` | `move_param`, both ([`g1`](probes/g1_two_fields_of_one_variable.loft)) |
| a choice | every arm a field apart from the walked one | one arm holds it | `move_param`, both ([`g2`](probes/g2_a_choice_as_the_argument.loft)) |
| an operator's result | a concatenation `t.a.items + [5]` | an unwrap `t.o!` of the record that holds the walked vector | no line and `move_param` ([`g3`](probes/g3_an_operators_result.loft)): the measure already reads a concatenation as a new store |

Two findings from these cases.  The selfhost leaf "an operator's result" is not a
concatenation, which is already shown apart: it is an unwrap `x!`, whose null check ends in its
operand's place (`built_value_root`).  And a move made by a callee that takes the record
(`drop_first(c)` removing from `c.items`) reads `move_param_type_unknown`, not `move_param`
(`p1a/d3`), because the mover's place is not typed through the call.  That changes the census
label only: the rule clears a walk whose every call shows the pair apart before it asks a type
(`move_param_apart_at_calls`), so the finer proof needs no typing of its own.

## What each class is for in loft

The use each class has in a loft program, with the code where it occurs.  "Real" counts the
walks the loud sweep found outside the suite and the probes.

| class | the use in loft | where it occurs | real |
|---|---|---|---|
| **a vector held in another** | A tree or an IR kept as one node list, where a node's children are walked while the work appends nodes to the list: an elaborator lowering a pattern, a scene graph that spawns nodes, an arena-backed parser | selfhost: `elab_file` walks a file's items (a `match` capture of `e.p.nodes[file]`) while `top_item` appends nodes; `sub_pattern_cond`, `variant_arm`, `tuple_match` and nine more in `el_ex_*.loft` | 13 |
| **two parameters that may name one store** | A context record handed down with a part of the data it holds, where the callee walks the part and writes the context: a code generator, a game rule applied to a world | selfhost: `stmts_upto(x: Cx, w: W, ops, …)` walks `ops` while `stmt(x, w, o, ind)` writes `w`; `twin_call`, `call`, `char_walk_loop`.  The tile-world game: `apply_shape` walks a template level's bars while it rewrites the target level's | 20 |
| **a move in the walk's own body** | Remove-while-scanning: filter a list in place, drop duplicates, expire timers.  The loft idioms are `e#remove` for the element the loop stands on and a new vector that replaces the old one; the index form is what readers bring from other languages | the suite cells for the rules only | 0 |
| **a move in a callee** | A game update loop that calls `despawn(world, id)` while walking `world.entities`; a type finisher that finishes the types a type refers to | selfhost: `finish_enum` walks an enum's variants while `finish_type` finishes each one | 1 |
| **a function value** | A higher-order helper whose function argument could move the walked vector: `max_by(units, fn(u) { u.hp })` | the stdlib's `min_by`, `max_by`, `sum_by`, `reduce`, one walk per instance; no real program in the sweep calls them | 0 callers |
| **a generator** | A vector or slice handed on as `iterator<T>`, stepped by a consumer that may change the vector between steps; a script interpreter that walks statements from a point | the stdlib's cursor casts (`__cursor_vector`, `__cursor_slice`); the library `script` 0.4.0, `walk_from` | every `as iterator` |
| **recursion under a walk** | A worklist or a tree pass that recurses over one shared vector and removes from it | the probe and the suite cell only | 0 |
| **a cursor that leaves its frame** | A tokenizer or a reader that keeps an `iterator<T>` over its input in a struct and steps it from several functions | the suite cells only | 0 |
| **a reorder under a walk** | Sorting the list being scanned | refused where the walk is seen; halted where it is not | 0 |
| **a keyed cursor** | Resuming a walk over a `sorted` or an `index` after records were added or removed | by design: resuming by key is what a keyed walk means | — |

So real code needs, in order: the holder form (13), F2's finer proof (20), a callee's move (1),
and the generator, which only the table can follow.  A move in the walk's own body is the
class the README started from, and no program measured has it.

## The order to close

1. **The holder form — BUILT**, for growth: the walk reads its vector through its place (the
   holder and the index) at each step, so no fix-up is needed.  It clears the 13 selfhost
   walks; `h7`, `h12`–`h14` and the suite cells answer the same with the switch on and off.
2. **F2's finer proof — BUILT**: two fields of one record and a choice, behind
   `LOFT_NO_WALK_APART_PARTS` and `LOFT_NO_WALK_APART_CHOICE`, with a suite cell under
   `R-WalkPlain`.  It clears the `g` cases and none of the selfhost's walks.
3. **P1b step b — the form for a move in the walk's own body — BUILT**, F5 included (every
   walk of the vector in the frame follows the move).  A forward walk keeps a cursor beside its
   index, one past the place, so the step reads the cursor and needs no flag; the removal of
   the walk's own element leaves the cursor on the place.  The cases of § The cases answer the
   same with `LOFT_NO_WALK_FIXUP` on and off.  The holder's element moves (`h8`–`h10`) are
   BUILT: the walk reads its vector at a holder index that takes the same fix-up, and ends when
   its vector is removed.  P3, the loop variable that follows (`u3`, `u8`), is @PLN236 C13
   step 4 (`loop_views`), which places the variable at compile time; a removal kept apart from
   its element lands in a keep record per pass.  This plan's own form (a walk-owned home and a
   run-time `at_home` flag) was removed for it.  The matrix's `m03`, `m06` and `m07` answer
   right on main.  The same form takes a walk over a slice (F5's slice whose end moves: the
   bound its step reads moves too), a `clear`, a body that reads `x#last`, a move through a `&`
   bind at the walked vector, a sibling at another constant index and a walk over `vv[k]!`.  A
   second own removal in one pass removes nothing (loft#2846).  A move through a keyed lookup
   at a key the body keeps (`db.bags["a"]!.items`) and a linked group's removal through a
   keyed member (`g.by_id[k] = null`) are followed too; both left `x#index` stale on the table
   on main (loft#2852, loft#2851, fixed).  In one function the table keeps only what needs a
   place the compiler cannot know: a group's removal under a slice walk (the bound needs the
   record's true place) and a lookup whose key the body assigns.
4. **What the table is for — DONE**: `c10-full-iterator.md` § S2v names each class that stays
   with its case, `(R-WalkPlain)` and `INTERNALS.md` § Vector walks say the same, and the
   decision is `@C195`.  The cases are suite cells under `I-Position`: F1
   `a-callee-that-walks-the-same-vector-leaves-the-callers-walk-running`, F4
   `a-generator-that-walks-a-vector-follows-the-moves-its-caller-makes`, F6
   `a-record-walk-follows-its-elements-when-a-call-moves-them` (`test_a_call_two_deep_…`) and
   `a-walk-follows-a-removal-through-a-function-value-that-may-hold-any-function`.
5. **P5, the crossing pass — DONE** over walks against links, `par`, closures and keyed
   collections: [`probes/p5/`](probes/p5/), ten cells (`c00` the control, which fails as it
   must), every one right on both backends, under `LOFT_STRICT_STORES` with `LOFT_POISON`, on
   `--ship` and on `--width 32`.  It found loft#2840, and across a library loft#2842 and
   loft#2843 (§ Found on the way).  Fixing it moved 15
   selfhost walks onto the table: each sits in a visitor function that calls a function value
   it was handed through a callee, which is the function-value class.
6. **The Documentation lines — DONE** (README § Documentation): `(R-WalkPlain)`,
   `INTERNALS.md` § Vector walks, `BOTH_BACKEND_WALK_SWITCHES.md`, `@C195`,
   `CHANGELOG_TECHNICAL.md`.

**The owner's calls, answered.**  The count of walks left on the table is held on the PR by
the walk census over every selfhost entry program (README open question 4).  The insert at the place of the walk's own removed element is decided (owner, 2026-12-08):
it is behind the walk, `(I-Position)`.  The walk stands in the gap the element left until
its next step, so `a.remove(1); a.insert(1, 9)` at 2 visits `1 2 3 4`, and a replacement by
removal and insert gives the replacement no turn in either order.  The table and the C
runtime carry it as each walk's `gone`; the compiled forward walk reads it off `n == i`, and a
compiled reverse walk keeps a `walk_gone` local.  The cell is
`rules/iteration/I-Position/an-insert-where-the-walks-own-element-was-removed-is-behind-the-walk`.

P2 joins step 3 only if @PLN239's variant *by index, followed* is built before this plan
closes.  Otherwise a move in a callee is a class the table keeps.

## Found on the way

The holder matrix found two defects of main, fixed on this branch (loft#2833, loft#2834).  A
walk whose source is `vv[k]!`, `vv[k]?`, `a ?? b` or a choice took its view for a vector no
move reaches, and lost elements or read storage a grown holder left.  And a move was followed
as the walked vector's wherever their places matched, though a place erases an element's index
and reads a bind (a copy) as its source: a sibling's removal moved `x#index`, and under step b
it moved the walk.  The place answers which vector a move MAY be, which decides registration;
following a move needs the vector it IS (`names_exactly`).

The F1 case found a defect of the C backend, on main as well: a callee written as a work twin
or a transient twin did not raise the walk depth.  Its walk freed the caller's walk, which
shared the caller's owner and site number, so the caller's loop stopped when the callee
returned.  Recursion under a walk gave `0:1 0:2 1:2 2:3 2:4`.  Fixed by `walk_frame`
(`src/c/mod.rs`), and guarded by the suite cell
`rules/iteration/I-Position/a-callee-that-walks-the-same-vector-leaves-the-callers-walk-running.loft`.

P3's matrix found a defect of main and of release 2026.12.0, fixed on this branch (loft#2835).  A
closure built in one pass of a loop over the loop variable, or over a field projection bound in
the pass, freed the store the view points into: the walked vector was empty after the loop, a
compiled program crashed, and a projection read garbage.  Two halves of `@FR-L-CapOwn` disagreed
about who releases a view the loop binds again.  Guard:
`rules/closures/L-CapOwn/2835-a-closure-over-a-view-the-loop-binds-again-borrows-it.loft`.

P5's closure cell found a defect of main (loft#2840): a closure over the walked vector that
moves it, called in the walk's body, was not seen as a mover.  Its capture field holds the
vector, and the walk took its plain step, so the walk skipped or repeated an element.  The
effect maps now read the closure's build (`collect_closure_builds`), and a function value
handed to a callee is mapped where it is handed, through the places the callee hands on to it
(`handed_param_effects`).  A walk that calls a function reaching a call of a value no bind
resolves stays on the table.  Guard:
`rules/iteration/I-Position/2840-a-walk-follows-a-move-a-closure-over-the-walked-vector-makes.loft`.

P5 across a library found two defects of main.  loft#2842, fixed: from the interpreter a
library's text function is called through its compiled artifact, and a function literal that
captures nothing or a function name was pushed short, so the call crashed or answered wrong
(guard `tests/library_text_fn_takes_a_function_value.rs`).  loft#2843, fixed: a walk and a
vector move on opposite sides of the artifact did not see each other, because the interpreter
and a hosted C unit each kept their own walk table.  Each still does, and steps its walks
inline, but tells the other every move a walk there may meet: the walks of a context are
one set wherever they run `(C-Own)`.  A unit move that nobody else walks costs one in-place
read (guard
`tests/library_walks_and_moves_meet.rs`).
