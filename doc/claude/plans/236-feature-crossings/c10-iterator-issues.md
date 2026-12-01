<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 C10 — the known iterator issues: a design and its steps for each

Every issue the iterator work has measured, each with its cause, the design that lifts it and
the steps that land it.  The rules are `iteration.md` § *Writes while a walk runs* and
`rewrites.md` `(R-WalkPlain)`; the background is [c10-full-iterator.md](c10-full-iterator.md);
the probes are [probes/c10-shared-cursor/full/](probes/c10-shared-cursor/full/).

**Every step is one commit, landed the same way:**
1. Write the suite cells first, with their answers worked out by hand, and show they fail on
   the current build (`make falsify`, or the `@falsified-at` receipt).
2. Make the change.
3. Run the cells on `--interpret` and `--native` with the leak check, then
   `find_problems.sh --changed`.
4. Push, saying whether the tip is gated.

A step that changes the IR also shows that every loop it should not touch is byte-identical
(`scripts/introspect_diff.sh`, with `--c` for the C writer).  A step that changes when stores
are released also runs the poison sweep (`LOFT_POISON=1`) and `scripts/own_sweep.py`.

## The order

| # | Issue | Why at this place |
|---|---|---|
| B | a replaced collection is walked as the new one, or freed under the walk — D-iter-20, loft#2721 | reads a FREED store on main |
| F | a slice cursor outside a `for` — the branch's own L4 defect | a compiler panic; unmerged work |
| A | a vector walk does not follow its elements — D-iter-24, loft#2725 | silent wrong on main; the prototype exists |
| C | the loop variable is not materialised — D-iter-22, loft#2723 | silent wrong on main, a write into another record |
| D | a snapshot walk skips a replaced key — D-iter-21, loft#2722 | silent wrong on main; reuses A's table |
| E | `#remove` on a slice walk and on a cursor — D-iter-23, loft#2724 | a refusal; uses A's slice end |
| G | a text slice's `c#index` is the slice's offset | a contract change; measured first |
| H | a range is not a cursor source | a missing surface |
| I | a cursor has no position (`it#index`) | needs F and G |

B, F and A do not depend on each other.  C needs A only for the vector half.  D and E reuse
A's table.

---

## B — a replaced collection: the walk keeps the one it started with (`(I-Replace)`)

**Measured on main** @ 0526fcd0e2, probes `r03`, `r07`, `r08`:
- a vector replaced by a call is walked as the new one (`1 7 7 7 7`);
- a `sorted` replaced in the body, by a call or through its holder ends early (`2`; on this
  branch it walks the new one, `2 100`);
- a `hash` replaced by a call after a growing walk reads a freed store: an interpreter panic,
  `SIGSEGV` natively under poison.

**Cause.**  Loft#1695 copies the source at loop start when pass 1 sees the body replace it:
- `check_loop_source_write` notes the replacement in `loop_sources_replaced`
  (`src/parser/expressions.rs`);
- `parse_for` checks that note and calls `materialize_collection_value`
  (`collections.rs` ~4890);
- that function has a keyed leg too (`materialize_keyed_value`).

Two gaps:
- the note sees only a direct `=` in the body, never a callee's replacement;
- a keyed source does not reach that branch of `parse_for` (`r03`: the in-body `t = […]`
  still walks the new one).

**Design.**  Keep loft#1695's mechanism, a copy taken at loop start, and widen what triggers
it.  This is chosen over keeping the old store alive, which would need a new release rule.
Triggers:
- a direct `=` to the source or its holder (today);
- a call in the body or the filter handing the source, or a place holding it, to a `&`
  parameter the callee reassigns wholesale.  The facts already exist
  (`reassigned_ref_params`, `src/scopes/view_walk.rs:110`), and B2 builds a parser-side twin
  answering the same question at parse time, transitively and memoised like
  `Parser::vector_move`;
- every collection kind, keyed included.

**Steps.**
- **B1 — cells.** `iteration/I-Replace/a-walk-keeps-the-collection-it-started-with.loft`:
  - each kind (vector, slice, `sorted`, `index`, `hash`, `spatial`, `trie`);
  - each route (body `=`, a call through `&c`, a call replacing the holder's field, the holder
    rebound in the body);
  - every cell answers the original items, with leak and poison on.

  Fails on b2518b0254, including the `r07` crash.
- **B2 — the callee fact.**  `Parser::replaces_param(def, param) -> bool`: the callee's code
  assigns the `&` parameter wholesale, directly or by handing it to one that does.  It is
  memoised, and a recursion answers yes.  This step adds the fact and its unit test only,
  with no caller yet.
- **B3 — the trigger.**  `parse_for` adds the source's root to `loop_sources_replaced` when a
  call in the body or filter hands it, or a place holding it, to a parameter that
  `replaces_param` answers yes for.  The copy follows from the existing branch.
- **B4 — keyed sources reach the copy.**  Route the keyed walk's source through the same
  `is_source_place` / `materialize_collection_value` branch.  `introspect_diff.sh` shows no
  other keyed loop changed.
- **B5 — the three places** (a store-lifetime defect):
  - the store records entry ([STORE_RECORDS.md](../../STORE_RECORDS.md));
  - `own_sweep.py --cell` reads CAUGHT with the copy switched off;
  - D-iter-20 closed with loft#2721.

**Done when:** every B1 cell passes on both backends under poison, and `r07` no longer reads
a freed store.

## F — a slice cursor wherever a cursor goes (`(I-Cursor)`)

**Measured** on this branch (`f02`–`f04`):
- `v[2..6] as iterator<T>` as an argument or a declared binding panics the compiler
  (`scopes/scan.rs:474`, a `break` with no loop);
- bound plainly, it silently becomes a `vector`.

**Cause.**  `cursor_cast` (`src/parser/convert.rs:421`) returns `None` for a source already
typed `Iterator`, which a slice is.  Outside a `for` head, the slice's loop fragment lands
where no loop is.

**Design.**  The slice builder records what a cursor needs, and the cast builds the generator
from that record, never by reading the `Value::Iter`'s shape back:
- the builder (`fields.rs` ~2695, the "Vector Index" block) records the subject, the two
  bounds, inclusive and `rev`, keyed by the walk's iterator variable (the twin of
  `range_walks`);
- the cast emits `__cursor_slice(subject, from, till, rev)`, a new generator in
  `default/05_coroutine.loft` whose body is `for e in v[from..till] { yield e; }`;
- any other `Iterator`-typed source of a cast is refused with a message naming what can be a
  cursor.

**Steps.**
- **F1 — cells.** `iteration/I-Cursor/a-slice-is-a-cursor-wherever-a-cursor-goes.loft`:
  - an argument, a declared binding, a plain binding, a `for` source;
  - `rev`;
  - integer, struct and text elements, and a linked struct;
  - `next`, `peek`, a declared `#count`, `#last`;
  - returned from the function that owns `v` (refused).
- **F2 — the generator and the record.**  `__cursor_slice` and the builder's record.  The cast
  is not yet changed, so nothing calls them.
- **F3 — the cast.**  `cursor_cast` reads the record, and the refusal goes in for any other
  iterator source.  Check whether `scripts/slot_matrix.py` reaches a cast in an argument
  slot, and add the row if it does not.

## A — a vector walk follows its elements (`(I-Position)`, `(R-WalkPlain)`)

**Measured on main:**
- a removal at or before the place skips the next element;
- an insert before it gives the current one again, forever when unbounded;
- a `sort` under the walk gives `5 4 3 4 5`.

**Prototype** (interpreter, behind `LOFT_VECTOR_WALKS=1`; the patch is in the session's
scratch).  Every cell passes, the 11-cell matrix included, with `LOFT_NO_WALK_PLAIN` as well:
- the table `src/walks.rs`: a per-thread array of fixed-size entries with a free list, each
  holding a lookup key plus a link to the iterator's state;
- the walk links its own locals (`OpWalkLink` with `OpCreateStack` of `x#index` and the
  handle word), and a move corrects the linked position in place;
- a generator's walk keeps its position in the table (`OpWalkStep`);
- the hooks are in `insert_vector`, `remove_vector`, `clear_vector`, `sort_vector`,
  `sort_text_vector` and `reverse_vector`;
- a returning frame drops its walks (`State::fn_return`);
- `(R-WalkPlain)` leaves 248 of 312 suite walks unregistered, the census reports the rest by
  reason, and a registered walk costs about 5%.

**Steps.**
- **A1 — the table and the moves, unused.**  `src/walks.rs`, the six move hooks, the
  frame-return prune and a unit test of the table.  No op is emitted yet, so every program is
  byte-identical (`introspect_diff.sh`).
- **A2 — the ops on both backends.**
  - `OpWalkLink`, `OpWalkBegin`, `OpWalkStep` and `OpWalkEnd`, with their `#rust` and `#loft`
    templates;
  - the C runtime's twin of the table in `loft_cx`, and its hooks in `loft_vec_insert`,
    `loft_vec_insert_linked`, `loft_vec_remove`, `loft_vec_remove_linked`,
    `loft_vec_remove_at`, `loft_vec_clear`, `loft_vec_clear_release_body`, `loft_vec_sort`,
    `loft_vec_reverse`, and the growth path (`loft_vec_append_slow`);
  - the C link is a pointer to the C local, which is stable while its frame lives; a generator
    keeps the table form;
  - the self-hosted runner's ops (`selfhost/src/state.loft`, `bgen.loft`, `lower.loft`,
    `run.loft`, `crt`), then `make fill`, the wasm rlib and `make surface-gen`.

  Still no op is emitted, so `introspect_diff.sh` stays empty.
- **A3 — the parser emits, for `for`.**  `R-WalkPlain` decides, the switch is
  `LOFT_NO_WALK_PLAIN`, and the census is wired; the `LOFT_VECTOR_WALKS` gate goes.  The
  cells `I-Position/a-vector-walk-follows-its-elements`,
  `I-Position/a-reorder-under-a-running-walk-halts` and
  `rewrites/R-WalkPlain/a-walk-no-move-can-reach-keeps-its-plain-step` (all written) land
  here, with the `R-WalkPlain` row in `rewrites.md`'s phase table (`make rewrite-census`).
  The full gate, the language suite in `both-c` mode and the published-library gate run here.
- **A4 — the generator's walk in a record of its own.**  The cursor's iterator state becomes
  a two-word record the frame names, and the link points at it.  Cells: a cursor over a
  vector whose holder removes and inserts between `next`s, with the cursor stored in a struct
  field.
- **A5 — the consumers.**  A comprehension, `map`, `filter`, `reduce` and a format string's
  `for` register through `iterator_by_key` (`collections.rs:9763`), which today puts the
  plain step back.  Cells: each consumer with a calling body that removes.
- **A6 — a slice's end in the iterator state.**  The slice's end local is linked too, and a
  move before it moves it (`(I-Position)`: the end follows its element).  Cells: an insert
  and a removal ahead of a slice's end, and `rev`.
- **A7 — moves the compiler sees.**  A move written in the body on the walked vector, and a
  nested walk's `#remove` on it, get a compiled correction of the outer position
  ("removed at `i` ≤ position: position − 1") instead of a registration.  The table is left
  for moves it cannot see.  Cells: the nested `#remove` with registration counted as 0 by the
  census.
- **A8 — the reorder refused at compile time** where the walk is visible (the body, a callee
  whose body reorders it, a linked member).  The run-time halt stays for the rest.  Cells:
  each refusal, plus a reorder followed by `return` or `break` (allowed).

**Done when:** D-iter-24 is closed with loft#2725, and the census shows each registered walk
with a reason that holds.

## C — the loop variable is a view, and materialises (`(I-Item)`)

**Measured on main** (`f12`–`f14`):
- a `vector<struct>` or `sorted` loop variable re-aims at another record after a removal or
  an insert before it, and a write through it lands in that record;
- an `index` or `hash` loop variable reads null once its record is removed or replaced.

**Cause.**
- The view walk (`collect_views_to_materialise`, `src/scopes/view_walk.rs:247`) never names
  a loop variable: it is bound from the walk's step block, which `view_place_in`
  (`src/scopes/places.rs`) does not read as a projection.
- A copy at that bind would land before the walk's null test and turn the end into a record.

**Design.**  Bind the step's result to a hidden `x#cur`, test that for the end, read the kept
keys off it, then bind `x = x#cur` as a view of the walked collection.  The existing
materialise (the deps strip in `scan_set.rs` ~1610) copies at that bind, after the null test.
The split is made only where `Parser::vector_move` (vectors) or `may_write_collections`
(keyed kinds) says the body can disturb the collection, so every other loop is byte-identical.

**Steps.**
- **C1 — cells.**
  - `binding/B-View/a-loop-variable-is-a-view-of-the-item.loft` and
    `heap/H-Materialise/a-disturbed-loop-variable-keeps-its-value.loft`;
  - crossed: vector of structs, slice, `sorted`, `index`, `hash`; remove before, insert
    before, remove current, same-key replace; inline and through a call; a read, a write (the
    collection unchanged), and a write before the disturbance (lands);
  - fail on b2518b0254.
- **C2 — the split, IR only** (`parse_for`, the comprehension twins).  The split loops answer
  as before; `introspect_diff.sh` is empty for every other loop.
- **C3 — the view walk names it.**  `view_place_in` and `base_container_var`
  (`scan_set.rs:51`) read `Set(x, Var(x#cur))`, with `x#cur` bound from a walk step
  (recognised by the op that builds it: `OpStep`, `OpStepKey`, the vector element read), as a
  view of the walked collection at element depth 1.  `report_materialised_view`
  (`src/scopes/disturbance.rs:39`) names the loop variable.
- **C4 — the receipts.**  Poison and stack-verify sweeps, the store records,
  `own_sweep.py` CAUGHT, and `(B-View)` naming the loop variable.  D-iter-22 closed with
  loft#2723.

## D — a snapshot walk gives a replaced key (`(I-Snapshot)`)

**Measured on main** (`r06`): `h += [P{k:4,…}]` through a call while a `hash` walk is at
key 2 answers ` 2a 6c`; key 4, held throughout, is never given.

**Cause.**
- The snapshot is a list of record numbers in key order (`vector::step_ordered`, the
  `on = 3 | 4` arm of the interpreter's step in `src/state/io.rs`).
- A replace unlinks the old record and adds a new one (`(Col-Group-Dup)`), so at its turn the
  entry names a removed record, which the step skips.

**Design.**  Reuse A's table:
- a snapshot walk that a body can reach registers its snapshot with a new link kind,
  `Link::Snapshot { scratch }`;
- a keyed replace calls `walks::replaced(collection, old_rec, new_rec)` before it frees the
  old record;
- each snapshot registered on that collection swaps the entry `old_rec → new_rec` in place.
  The key is the same, so the order holds.

**Steps.**
- **D1 — cells.** `iteration/I-Snapshot/a-snapshot-walk-gives-a-key-the-collection-kept.loft`:
  - `hash` and `trie`: a replace ahead (through a call and through a linked member), a replace
    of the current key and of a key behind;
  - remove then re-add ahead (the control: not given);
  - `spatial` (no replace: two records at a point both stay).
- **D2 — the link kind and the hook.**  `Link::Snapshot`, and `walks::replaced` called from
  the keyed replace paths (`Stores::record_finish`'s replace arm, the C twin), behind the
  table's empty test.
- **D3 — the registration.**  The snapshot walk registers when its body can reach the
  collection: `R-WalkPlain`'s test, with the keyed replace counted as a move.  D-iter-21
  closed with loft#2722.

## E — `#remove` on a slice walk and on a cursor (`(I-Remove)`)

**Measured on main** (`f10`): `for x in v[1..4] { x#remove; }` is refused, with a message
saying `x` is not a loop variable.  `it#remove` does not exist.

**Design.**
- **The slice:** `x#remove` lowers to `OpRemove`.  Once A6 links the slice's end, the table
  moves the end back by one, so the slice needs nothing of its own.  Before A6, the parser
  emits `end -= 1` after the remove (walking forward only).
- **The cursor:** `it#remove` sets a remove request on the cursor, as `#break` does
  (`(I-Break)`'s flag).  At its next resume the generator's own loop runs `e#remove` before
  stepping.  Refused on a cursor that was not made by `as` over a collection.

**Steps.**
- **E1 — cells.** `iteration/I-Remove/a-slice-walk-removes-and-keeps-its-end.loft`: the first,
  the last, every element, every other one, `rev`, a filtered walk, struct elements; the
  vector's contents after each, worked out by hand.
- **E2 — the slice.**  Lift the refusal at `collections.rs:2913` for a slice, and lower it as
  above.
- **E3 — cells for the cursor.**  `it#remove` over a vector, a slice and each keyed kind;
  `#count` unchanged; before the first item and twice for one item (removes nothing); the
  refusal.
- **E4 — the cursor's request.**  The flag in the generator slot, and the stdlib generators'
  loops run it.  D-iter-23 closed with loft#2724.

## G — a text slice is walked in its text (`(I-Index)`, `(I-Text)`)

**Measured** (`f01`, `f06`): in `for c in t[1..6]`, `c#index` is the offset in the SLICE, so
`t[c#index..]` reads another character.  A vector slice's `x#index` is the position in `v`.

**Design.**  The text-slice builder (`fields.rs:3629`, `OpGetTextSub`) records `t`, `a` and
`b`, as F records a vector slice.  The text walk (`Parser::iterator`'s text arm,
`@FR-I-Text`) then binds `t` once, starts its byte cursor at `a`, and compares its end test
and `#last` with `b`.  The cursor is `__cursor_text_slice(t, a, b)`.

**Steps.**
- **G0 — measure.**  Scan every corpus (loft, the suite and attic, every `loft-libs-*`, the
  consumer projects, read-only) for `c#index` inside a loop over a text slice.  None → the
  change is free.  Some → read each; a program that adds `a` back by hand is the evidence,
  and gets a migration note.
- **G1 — cells.** `iteration/I-Text/a-text-slice-is-walked-in-its-text.loft`:
  - ASCII and multi-byte text, `c#index` read against `t`, `#last`;
  - a null bound, bounds past the end, a bound inside a codepoint;
  - `rev`, the cursor, and `t` rebound in the body.
- **G2 — the walk.**  Then `(I-Index)` and `(I-Text)` are amended, and the CHANGELOG records
  the contract change (`Contract: strained`).

## H — a range is a cursor (`(I-Cursor)`, `(I-Range)`)

**Measured** (`f07`, `f08`): `(0..20) as iterator<integer>` is `Expect token )`, and
`r = 0..20` the same.

**Design.**
- **The grammar:** in `Parser::parse_single`'s parenthesised branch
  (`src/parser/vectors.rs:944`), an expression followed by `..`, `..=` or `..)` is a range,
  admitted only before `) as iterator<…>`.  Anywhere else it is refused, naming the cast.
  `rev(a..b)` before `as` works the same.  The bounds are parsed by `parse_in_range`'s code
  (`objects.rs:5478`), so `(I-RangeNull)` and the inclusive stop at the maximum come with it.
- **The cursor:** `__cursor_range(from, till, inclusive, open, rev)`.

**Steps.**
- **H1 — cells.** `iteration/I-Cursor/a-range-is-a-cursor-by-as.loft`:
  - `(0..20)` with `next`, `peek`, `#count`, `#last`;
  - handed to a function that takes two items, then a `for` over the rest;
  - `rev`, `..=`, an open range broken out of, a null bound, `(m - 2)..=m` at the maximum;
  - the refusal of `r = 0..20`.
- **H2 — the generator.**
- **H3 — the grammar and the cast.**
- **H4 — an enum range** (`(Red..Blue) as iterator<Color>`).

## I — a cursor's position (`iterator<T[#index]>`, `(I-Keep)`)

**Measured** (`f09`): `it#index` reads `Incorrect #index variable on it`.

**Design.**
- `CursorKeeps` (`src/data.rs:1674`) gains `#index`, which subsumes the way the count does.
- `OpCursorSetIndex(pos)` is called by the positioned generators (vector, slice, text, text
  slice) before each `yield`, and `OpCursorIndex(gen)` reads it; both are declared beside
  `OpCursorCount` (`default/02_files.loft:1300`).
- The position is kept where the count is: the interpreter's per-handle table and the C
  generator slot.

**Steps.**
- **I1 — cells.**  A scanner slicing `t[start..it#index]` (multi-byte included), a slice
  cursor's `it#index` against `v`, the subsumption both ways, a hand-written generator
  refused for `#index`.
- **I2 — the type and the ops.**
- **I3 — the generators report.**  The refusal text at `collections.rs:2758` names the
  attribute.
