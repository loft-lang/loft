<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend walk switches

Which switch puts a vector walk back on the walk table (`OpWalkBegin` / `OpWalkStep` /
`OpWalkEnd`, `src/walks.rs`) where the compiler shows it can do without, and what checks it.
Each rule here leaves a walk plain only where it proves no move reaches the walk, or writes the
form that follows the moves that do; every other walk stays on the table, which follows any
move.  The other lowering rewrites are in [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md),
which also lists the falsifiers every entry here uses.  Both backends share these rewrites, so
agreement between them proves nothing: hand-computed cell values and the switch A/B are the
evidence (`loft-suite/rules/rewrites/R-WalkPlain/`, `rules/iteration/I-Position/`).

## Walks the table registers

**`LOFT_NO_WALK_REPLACE_COPY=1`** (`@FR-I-Replace`, default-ON, post-pass-2, BOTH backends)
skips copying a walked or cursor-cast collection whose source place is replaced with `=` during
the walk (`Parser::isolate_replaced_walk_sources`), reproducing the freed-store read and
switched-collection faults caught by `rules/iteration/I-Replace/`.

**`LOFT_NO_WALK_LATE_COPY=1`** (`@FR-I-Replace`, `@FR-I-Position`, default-ON, post-pass-2, BOTH
backends) copies a replaced walk's collection at the walk's start instead of at the replace
(`isolate_at_the_replace`), so the walk loses the moves made before the replace and a
same-key re-insert into a keyed holder reads a replaced element.  The bisect step when a walk
whose source a marked statement replaces answers wrong; `LOFT_WALK_LOUD=1` names each walk
copied at its start, with its reason.

**`LOFT_NO_WALK_LOOP_REACH=1`** (`@FR-I-Replace`, `@FR-I-For`, default-ON, pass 2, BOTH
backends) copies the source of a cursor made in a loop (a loop's header included: `for x in v
as iterator<T>`, a chain over one, a comprehension's source) on every write to that source in
the function, and the source of any cursor on every write that stands in some loop.  With the
switch off a write reaches a cursor only where it can run while the cursor lives: it follows
the cursor in the text, or stands with it in one loop.  The bisect step when a walk through a
cursor reads a replaced or freed vector.

**`LOFT_NO_WALK_PLAIN=1`** (`@FR-R-WalkPlain`, `@FR-I-Position`, default-ON, post-pass-2, BOTH
backends) registers every vector and slice walk in the runtime active-walk table (`OpWalkBegin` /
`OpWalkStep` / `OpWalkEnd`), even when no element move, `CallRef`, or `yield` can reach the
walked vector (`Parser::register_moved_vector_walks` in `src/parser/walk_position.rs`); it is the
first bisect step when a walk skips or repeats an element after a move that `(R-WalkPlain)` missed.

**`LOFT_NO_WALK_GROW_DECLINE=1`** (`@FR-R-WalkPlain`, `@FR-I-Position`, default-ON, post-pass-2,
BOTH backends) leaves a walk in the plain form when the only thing reaching its vector is an
append — through a link bound before the loop, a link to its holder, or a callee — so the length
is read once and the appended elements are never given: the first bisect step for a walk that
gives a different number of rounds than its vector ends with (guard:
`loft-suite/rules/iteration/I-Position/an-element-appended-through-a-link-is-given-in-its-turn.loft`).

**`LOFT_NO_WALK_APART=1`** (`@FR-R-WalkPlain`, default-ON, post-pass-2, BOTH backends) registers
a walk whose only possible mover is rooted at ANOTHER parameter and is apart from it by type —
the moved place's declared type is not the walked vector's and cannot hold it
(`Parser::place_types`, `walk_decline_reason`).  With the switch such a walk is registered as it
was when the two parameters' types alone were compared; the decline census names the class
`move_param_apart_by_type`.  The bisect step when a walk skips or repeats an element while a
callee or the body moves a vector through another parameter.

**`LOFT_NO_WALK_APART_CALLS=1`** (`@FR-R-WalkPlain`, default-ON, post-pass-2, BOTH backends)
registers a walk whose only possible mover is rooted at ANOTHER parameter that every call of
the function shows apart from the walked one: each call hands the two parameters variables of
the caller that own their stores, or the caller's own parameters shown apart the same way
(`Parser::param_pairs_shared_at_calls`).  A function taken as a value, one no call names, a
`pub` function of a library package and the standard library are never shown apart.  The
decline census names the class `move_param_apart_at_calls`, and under
`R-WalkPlain/apart-at-calls` why a pair of parameters is not shown apart.  The bisect step
beside `LOFT_NO_WALK_APART` for the same symptom.

**`LOFT_NO_WALK_APART_RESULT=1`**, **`LOFT_NO_WALK_APART_BUILT=1`** (`@FR-R-WalkPlain`,
default-ON, post-pass-2, BOTH backends) leave unplaced, for that measure, a call's result
delivered through a hidden return buffer (`result_buffer_root`, otherwise rooted at the buffer)
and a block (`built_value_root`, otherwise rooted where the place it ends in is: a store it
opens, or the operand of `x!`).  The bisect step after `LOFT_NO_WALK_APART_CALLS` when the call hands such a value.

**`LOFT_NO_WALK_EXIT=1`** (`@FR-R-WalkPlain`, default-ON, post-pass-2, BOTH backends) reads a
walk's whole body for moves, where the rule leaves out each statement after which every path
reaches a `return` before any `break` or `continue` (`body_without_exits`): a move made just
before the function leaves meets no next step.  The bisect step when a walk skips an element
after a move followed by an exit the rule read wrong.

**`LOFT_NO_WALK_HOLDER=1`** (`@FR-R-WalkPlain`, default-ON, post-pass-2, BOTH backends)
registers a walk that only a holder's growth reaches, where the rule re-reads its vector at
each use from a root the growth does not move (`reread_holder_views`, `walk_holder.rs`).  The
bisect step when a walk over `vv[0]`, or a `match` capture of a field, skips, repeats or
invents an element after the holder grew.

**`LOFT_NO_WALK_APART_PARTS=1`**, **`LOFT_NO_WALK_APART_CHOICE=1`** (`@FR-R-WalkPlain`,
default-ON, post-pass-2, BOTH backends) take back two finer proofs of that measure.  Two
arguments read under one variable are apart when they read different fields of one struct
record (`t.a.items` and `t.b`), as each field is its own storage (`places_part`); a choice
(`if … { t.b } else { t.c }`) is apart when every arm is (`choice_arms`).  With a switch such a
pair counts as shared again.  The bisect step after `LOFT_NO_WALK_APART_CALLS` when a call
hands two fields of one value or a choice.

**`LOFT_NO_OWN_REMOVAL_BY_INDEX=1`** (`@FR-I-Item`, `@FR-I-Remove`, default-ON, post-pass-2, BOTH
backends) leaves a vector walk's own `e#remove` as the walk's removal where a loop variable is
read after it, instead of the removal by index `v.remove(e#index)` the plain walk follows
(`Parser::own_removal_by_index`, `walk_follow.rs`).  The bisect step when a write through the
loop variable before its own removal is lost, or the variable reads something other than the
removed element after it.

**`LOFT_NO_OWN_KEYED_REMOVAL_KEEP=1`** (`@FR-I-Item`, `@FR-I-Remove`, default-ON, post-pass-2,
BOTH backends) writes no keep around a keyed walk's own `e#remove` (a `hash`, an `index`, a
`sorted`) where a loop variable is read after it (`Parser::own_keyed_removal_keep`,
`walk_follow.rs`; the view walk's half is `kept_by_own_removal`, `view_walk.rs`).  The bisect
step when a write through the loop variable before its own removal is lost on a keyed walk.

**`LOFT_NO_WALK_FIXUP=1`** (`@FR-R-WalkPlain`, `@FR-I-Position`, default-ON, post-pass-2, BOTH
backends) registers a walk whose every move is an insert or a removal its own body makes by a
name of the walked vector, where the rule keeps its plain step and writes the index's fix-up
beside each move: a move before the element shifts the index, and a forward walk steps to a
cursor kept beside the index that each move shifts too (`follow_moves_in_a_plain_walk`,
`walk_follow.rs`).
The bisect step when such a walk skips or repeats an element after a removal or an insert.
The same form follows a `clear` (a forward walk then stands before the first place) and has
`x#last` read the cursor.

**`LOFT_NO_WALK_CALL_FOLLOW=1`** (`@FR-R-WalkPlain`, `@FR-I-Index`, `@FR-I-Item`, default-ON,
post-pass-2, BOTH backends) registers a forward walk whose only other moves are calls to a callee
that removes once, outside a loop, from the walked vector it is handed and does nothing else to it.
With the switch on, such a call goes to the callee's walk-followed form (`<callee>@wf<p>`, or
`@wfk<p>` where the loop variable keeps its element), which takes the index, the cursor, the keep
and the own flag by `&` and moves them beside its removal; the loop variable is read again after
the call (`followed_call`, `walk_followed_form`, `walk_follow.rs`;
`callee_moves_masked`, `walk_position.rs`).  Every other call that moves the walked list, through
whatever it was handed, goes to the callee's place-followed form (`<callee>@pf…`, `place_follow.rs`):
inserts only, however many, or one removal outside a loop, in a forward or a `rev` walk of the whole
list.  The form moves a copy of the index, and the walk moves its index, cursor and loop variables by
what that copy says (`walk_call_follow.rs`).  `LOFT_PLACE_FOLLOW=report` names a walk whose calls are
not followed, with the reason.  The bisect step when `x#index` after such a call
names the element after `x`, or a write through `x` after it is lost.

**`LOFT_NO_WALK_FIXUP_SLICE=1`** (`@FR-R-WalkPlain`, `@FR-I-Position`, default-ON, post-pass-2,
BOTH backends) registers a walk over a slice whose every move its own body makes, where the
rule follows them as above and moves the bound the step reads, the end forward and the start
walking `rev`, beside each move before it (`follow_moves_in_a_plain_walk`, `walk_follow.rs`).
The bisect step when a slice walk gives an element past its end, or stops short of it, after
a move.

**`LOFT_NO_WALK_HOLDER_MOVES=1`** (`@FR-R-WalkPlain`, `@FR-I-Position`, default-ON, post-pass-2,
BOTH backends) registers a walk over `vv[k]` whose every move is an insert or a removal its body
makes on the holder `vv`, where the rule reads the walked vector at `vv[at]` at each use and
moves `at` beside each such move; the removal of the walked vector itself ends the walk
(`follow_holder_moves`, `walk_holder.rs`; `follow_holder_index`, `walk_follow.rs`).  The bisect
step when a walk over an element of a vector skips, repeats or outlives that element after the
holder inserted or removed before it.

**`LOFT_NO_WALK_CLOSURE_BUILDS=1`** (`@FR-R-WalkPlain`, `@FR-I-Position`, default-ON, post-pass-2,
BOTH backends) reads the closure records a walk's function builds off its emptied definition,
as none: a closure over the walked vector, called in the body, then moves or reorders nothing
the walk can see (`FnWalkEnv::clos_builds`, `walk_position.rs`).  The bisect step when a walk
skips an element, or never ends, after a closure it calls moved the walked vector, or a
closure's reorder is not refused.

**`LOFT_NO_WALK_OPAQUE_CALLEE=1`** (`@FR-R-WalkPlain`, `@FR-I-Position`, default-ON,
post-pass-2, BOTH backends) reads no function as calling a function value: a closure handed to
a function that calls it (`run(f: fn()) { f() }`) moves nothing at the call, and a walk whose
body reaches a call of a value nothing resolves keeps its plain step (`Parser::fn_value_calls`,
`Parser::opaque_callers`, `walk_position.rs`).  The bisect step when a walk skips an element, or
a reorder is not refused or does not halt, after a call that runs a function value.

## What a generator hands over, and who takes it

Each of these brings back one owner too many, or one too few, for a value that a generator or a list of tuples holds.

- **`LOFT_NO_UNBOX_MEMBER_COPY=1`** (`@FR-G-Own`, `@FR-H-FreeTwice`) — `yield p(1)`, where a call answers a tuple, hands
  every member over inside the one record the call filled, so that record is released once for each member and once by
  the generator.  Without the switch one member takes the record along and every other one is moved into a store of its
  own: the consumer releases each member by itself, and the members of one record cannot be released apart
  (`Parser::yield_members_apart`, `coroutine_layout::emptied_by_yield`).  Guard: `rules/coroutines/G-Own/3701-…`.
- **`LOFT_NO_NEXT_TUPLE_MINT=1`** (`@FR-H-Drop`) — `t = c#next`, a tuple, runs no drop hook of its members
  (`scopes::tuple_members::tuple_call_mints`).  Guard: `rules/heap/H-Drop/3702-…`.
- **`LOFT_NO_TUPLE_ELEMENT_CASCADE=1`** (`@FR-H-Drop`, `@FR-H-Move`) — a list of tuples runs no drop hook of its items,
  and the function that builds it runs them (`Parser::cascade_element_for`, `type_placeholder_element`).  Guard:
  `rules/heap/H-Drop/3703-…`.
- **`LOFT_NO_TUPLE_COLLECT_MOVE=1`** (`@FR-H-Move`) — `[for t in g() { t }]` over tuples copies each member out of a tuple
  that keeps it, which is refused where a member owns a resource (`Parser::collected_local`).  So do `l += [t]`,
  `H { p: t }` and `h.p = t` (`parser::members::tuple_write_name`).  Guard: `rules/heap/H-Move/3705-…`.
- **`LOFT_NO_YIELD_LIST_BUFFER=1`** (`@FR-G-Own`, `@FR-H-FreeTwice`) — the generator keeps the buffer that a call filled for a
  yielded list, and releases what the consumer holds (`coroutine_layout::handed_temps`, `scopes::lazy_buffer_mints`).
  Guard: `rules/coroutines/G-Own/3705-…`.
- **`LOFT_NO_STEP_LIST_HOOK=1`** (`@FR-G-Own`, `@FR-H-Drop`) — the items of a list that a step answers, by itself or in a
  tuple, run no drop hook (`scopes::arm_binds::makes_own_list`, `tuple_members::tuple_owned_elem_frees`).  Guard: the same.
- **`LOFT_NO_BLOCK_LOCAL_BIND=1`** (`@FR-H-Drop`) — `[for x in g() { x }]` runs the hook of each item when its turn ends
  and again with the list (`scopes::scan_set::block_hands_local`).
- **`LOFT_NO_BLOCK_BIND_DECLARED=1`** (`@FR-B-Scope`) — the record a comprehension's body builds belongs to the body's
  block, and is released before the list takes it: the list holds zeroed records.  Guard of the last three:
  `rules/iteration/I-Comp/3700-…`.
