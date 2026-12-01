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
| J | a cursor or generator escaping its source's scope UAFs, and `&iterator<T>` ICEs | silent freed-store read + compiler panic in L4/CO1 |
| C | the loop variable is not materialised — D-iter-22, loft#2723 | silent wrong on main, and needed before B's in-round reads |
| B | a replaced collection is walked as the new one, or freed under the walk — D-iter-20, loft#2721 | reads a FREED store on main |
| F | a slice cursor outside a `for` — the branch's own L4 defect | a compiler panic; uses J's escape check |
| D | a snapshot walk skips a replaced key — D-iter-21, loft#2722 | silent wrong on main; extends existing `live_scratches` |
| A | a vector walk does not follow its elements — D-iter-24, loft#2725 | silent wrong on main; the prototype exists |
| E | `#remove` on a slice walk and on a cursor — D-iter-23, loft#2724 | a refusal; uses A's walk table and slice end |
| G | a text slice's `c#index` is the slice's offset | a contract change (`G0` measured: 0 blockers) |
| H | a range is not a cursor source | a missing surface |
| I | a cursor has no position (`it#index`, `it#next`) | needs F and G |

J, C, D, A, G and H do not depend on each other.  B pairs with C because a comprehension or
loop body reading `p.k` after `hreset(h)` on the *same* round needs `p` materialised (`C`) as
well as the walk's source copied (`B`).  F uses J's escape check.  E reuses A's walk table.
I builds on F and G.

---

## J — a cursor or generator borrows its heap inputs (`(I-Cursor)` × `(L-Escape)`)

**Measured** on `ef807d22da`, both backends:
- `fn make_wrap(b: integer) -> Wrap { v = [b + 1, b + 2]; Wrap { iv: v as iterator<integer> } }`
  (and the hand-written generator twin `Wrap { iv: my_gen(v) }`, or a tuple return
  `(v as iterator<integer>, 0)`) compiles with zero diagnostics, frees `v`'s store on return,
  and silently reads a later call's `[901, 902]` on both backends;
- `fn f(out: &iterator<integer>)` panics the compiler at `src/state/codegen.rs:6523`
  (`Unknown reference variable type`).

**Cause.**
- Earlier prose assumed "the generator-tail rule" (`fn bad() -> iterator<T>` is parsed as a
  `yield`-only generator) already prevented returning a cursor over a local.  Returning one
  inside a struct, tuple, collection or generic `id(v as iterator<integer>)` bypasses that
  syntax rule completely.
- `Type::Iterator(item, state, keeps)` already carries `state: Box<Type>` and participates in
  `renumber_frame_deps` (`src/data.rs:1897`), yet `Type::depend()` (`src/data.rs:2841`),
  `depending` and `without_deps` ignore `Type::Iterator`, so `cursor_cast`, `keyed_cursor_cast`
  and generator calls attach no source dependencies and no escape check runs.
- `codegen.rs:6523` omits `Type::Iterator` from `&T` stack-reference sizing (an `iterator<T>`
  handle is a `DbRef`, like `Reference` and `Vector`).

**Design.**
- Populate `Type::Iterator`'s `state` dependency slot from the heap arguments of a generator
  call, `cursor_cast` and `keyed_cursor_cast`, and expose it through `Type::depend()`,
  `depending` and `without_deps`.
- Refuse returning or storing into an outliving `&` parameter any `Type::Iterator` (directly or
  inside a struct, tuple or collection) whose dependencies name a local owned by the returning
  frame — the exact `(L-Escape)` / `(B-RefType-Return)` rule (a cursor rooted in a caller
  parameter stays legal to return in a wrapper).
- Handle `Type::Iterator` in `&T` parameter codegen (`codegen.rs:6523` and C twin).

**Steps.**
- **J1 — cells.** `iteration/I-Cursor/a-cursor-cannot-outlive-its-source-refused.loft` (struct,
  tuple, vector and generic-helper escape refused; caller-parameter wrapper allowed) and a
  `&iterator<T>` parameter cell advancing/rebinding a caller cursor.
- **J2 — `Type::Iterator` dependencies + `&iterator<T>` codegen.**
- **J3 — the escape refusal** at `return` and `&` out-params, naming the local source.

---

## C — the loop variable is a view, and materialises (`(I-Item)`)

**Measured on main** (`f12`–`f14`):
- a `vector<struct>` or `sorted` loop variable re-aims at another record after a removal or
  an insert before it, and a write through it lands in that record;
- an `index` or `hash` loop variable reads null (or a freed store when replaced, `p3c`) once its
  record is removed or replaced.

**Cause.**
- The view walk (`collect_views_to_materialise`, `src/scopes/view_walk.rs:247`) never names
  a loop variable: it is bound from the walk's step block, which `view_place_in`
  (`src/scopes/places.rs`) does not read as a projection.
- A copy at that bind would land before the walk's null test and turn the end into a record.
- **Trap verified in code (`scan_set.rs:1736`, `bind_lowering.rs:235`, `variables/mod.rs:4552`):**
  emitting a plain `Set(x, Var(x#cur))` where both `x` and `x#cur` are `Type::Reference` is
  **not** a behaviour-preserving split: `var_copy_owns` and `FirstArm::RecordVarCopy` /
  `whole_value_bind` treat `Set(Reference, Var(Reference))` as `@C86`'s unconditional whole-value
  copy on *every* round, stripping `x`'s deps and losing in-place field writes (`x.f = 99`) even
  when the collection is never disturbed!

**Design.**
- Bind the step's result to a hidden `x#cur@line:pos`, test `x#cur` for the end, read kept keys
  off `x#cur`, and type `x#cur` as `Type::RefVar(Box::new(var_tp))` (or mark `x` as a view-link
  exempt from `var_copy_owns` while its deps are non-empty).  Look at `record_copy_source`
  (`src/variables/mod.rs:4557`): when the source is `RefVar`, a destination `x` that keeps its
  container deps (`!tp(x).depend().is_empty()`) stays a zero-copy **view**, and when
  `collect_views_to_materialise` strips `x`'s deps (`scan_set.rs:1653`), both `FirstArm::RecordVarCopy`
  and C's `whole_value_bind` deep-copy into `x`'s own store after the null test!
- Apply the split in `parse_for`, comprehensions, `map`, `filter`, `reduce` and format-string
  `for` only where `may_write_collections` holds for the body or filter, so read-only loops stay
  byte-identical.  (`DisturbedParams` in `ViewWalk` already covers both by-value and `&` callee
  mutations — verified by probe.)

**Steps.**
- **C1 — cells.**
  - `binding/B-View/a-loop-variable-is-a-view-of-the-item.loft` (including an undisturbed loop
    calling an unrelated helper while mutating `x.f = 99` in place, proving `(B-View)` holds!)
    and `heap/H-Materialise/a-disturbed-loop-variable-keeps-its-value.loft`;
  - crossed: vector of structs, slice, `sorted`, `index`, `hash`; remove before, insert
    before, remove current, same-key replace, whole-collection replace; inline and through
    by-value / `&` calls; a read, a write after disturbance (collection unchanged), and a write
    before disturbance (lands); in `for`, comprehensions and `filter`.
- **C2 — the split + `RefVar` view link** (`parse_for` and consumer twins), keeping undisturbed
  in-place writes working and read-only loops byte-identical (`introspect_diff.sh --c`).
- **C3 — the view walk names `x`.**  `view_place_in` and `base_container_var` (`scan_set.rs:51`)
  read `Set(x, Var(x#cur))` (where `x#cur` was bound by `OpStep`, `OpStepKey` or vector element
  read) as a depth-1 view of the walked collection; `report_materialised_view` names `x`.
- **C4 — the receipts.**  Poison and stack-verify sweeps, `STORE_RECORDS.md`,
  `own_sweep.py` CAUGHT, and `(B-View)` naming the loop variable.  D-iter-22 closed with
  loft#2723.

---

## B — a replaced collection: the walk keeps the one it started with (`(I-Replace)`)

**Measured on main & `ef807d22da`**, probes `r03`, `r07`, `r08`, `p1c`, `p2d`, `p3c`:
- a vector replaced by a call is walked as the new one (`1 7 7 7 7`);
- a `sorted` replaced in the body, by a call or through its holder walks the new one (`2 100`);
- a `hash` replaced by a direct call, a forward-declared callee (`@FR-F-Order`), a `fn(&hash)`
  function value (`CallRef`), or inside a comprehension (`[for p in h { … hreset(h); p.k }]`)
  reads a **freed store** (`rec=3735928559` panic on `--interpret`, `SIGSEGV` natively under
  `LOFT_POISON=1`);
- a cursor over a struct field (`iv = b.nums as iterator<integer>; next(iv); b.nums = [99, 100]`)
  switches to the new field contents (`100, 101`) because `b.nums = …` overwrites the field slot
  in place (whereas rebinding a local `v = …` keeps the old store alive).

**Cause.**
- `parse_for` checks `loop_sources_replaced` *before* parsing the loop body (`collections.rs:4865`
  vs `:5218`), relying on pass 1's syntactic `check_loop_source_write`.  On pass 1, forward
  callees declared below the caller still have `def.code == Value::Null`, `CallRef` is unseen,
  keyed sources skip `materialize_collection_value`, and comprehensions/combinators never run
  the check at all.
- A cursor over a field (`b.nums as iterator<T>`) aliases `(b.store_nr, b.rec, nums_pos)`.

**Design.**
- Keep loft#1695's start-of-walk copy (`materialize_collection_value` / `materialize_keyed_value`),
  and move its decision to **after** parsing the loop/comprehension/combinator body and filter on
  pass 2 (patching the `fill` setup slot):
  - direct `=` to the source or any enclosing holder in the body/filter;
  - a call (`Value::Call`) handing the source or its holder to a `&` parameter where
    `Parser::replaces_param(def, param)` holds — memoised over pass-2 bodies, and answering
    `true` conservatively when `def` is declared below the caller (pass-2 body not yet built) or
    recursive;
  - a `Value::CallRef` handing the source or its holder to a `&` parameter;
  - every collection kind (`vector`, slice's backing vector, `sorted`, `index`, `hash`,
    `spatial`, `trie`, including keyed range/prefix slices) and every walk consumer (`for`,
    comprehension, `map`, `filter`, `reduce`, format-string `for`).
- For a **cursor** (`b.nums as iterator<T>`, `h as iterator<P>`) whose source place is replaced
  while the cursor is live (`ViewWalk` sees `iv` via `J`'s `Type::Iterator` deps!): copy the
  source at `as` when disturbed in the same function, and refuse passing both a cursor viewing
  `c` and `&c` to a callee that replaces `&c` (`(B-Ref-Reshape)`'s twin).

**Steps.**
- **B1 — cells.** `iteration/I-Replace/a-walk-keeps-the-collection-it-started-with.loft`:
  - each kind (vector, slice, `sorted`, `index`, `hash`, `spatial`, `trie`);
  - each route: body `=`, direct `&c` call (declared above and **below** the caller), `CallRef`
    (`fn(&hash<…>)`), call replacing the holder, comprehension / `map` / `filter`, and a cursor
    over a local and over a struct field (`b.nums = …` while `iv` steps);
  - leak and poison on both backends.
- **B2 — `Parser::replaces_param` + `CallRef` / forward-callee conservative check** (unit-tested).
- **B3 — post-body source materialisation across `for` and all combinator/comprehension twins**,
  for all collection kinds (`introspect_diff.sh --c` empty on loops that cannot replace).
- **B4 — field/disturbed cursor materialisation + cross-arg `&c` refusal.**
- **B5 — store-lifetime receipts:** `STORE_RECORDS.md`, `own_sweep.py --cell` CAUGHT, D-iter-20
  closed with loft#2721.

---

## F — a slice cursor wherever a cursor goes (`(I-Cursor)`)

**Measured** on this branch (`f02`–`f04`):
- `v[2..6] as iterator<T>` as an argument or declared binding panics (`scopes/scan.rs:474`);
- bound plainly (`it = v[2..6] as iterator<integer>`), it silently becomes a `vector`.

**Cause.**  `cursor_cast` (`src/parser/convert.rs:421`) returns `None` when `from` is already
`Type::Iterator` (which `fields.rs:2701` returns for `v[a..b]`), and plain assignment materialises
any bare slice `Value::Iter` into a `vector`.

**Design.**
- The slice builder (`fields.rs` ~2695) records `(subject, from, till, inclusive, open_end, rev)`
  keyed by `(self.context, var)` — preserving `inclusive` (`v[0..=-1]`), `open_end` (`v[2..]`),
  and nullable bounds (`from: integer?, till: integer?`) before negative-index normalisation so
  `(I-RangeNull)` (`v[null..3]` empty, no warning) and `v[0..=-1]` (includes last element, not
  `v[0..0]`) match `for e in v[…]`.
- `cursor_cast` looks up that record and emits `__cursor_slice(subject, from, till, inclusive,
  open_end, rev)` in `default/05_coroutine.loft`, propagating `subject`'s `Deps` onto the
  resulting `Type::Iterator` (`J`), and clearing the slice-to-vector materialisation trigger so
  untyped `it = v[2..6] as iterator<integer>` binds an `iterator<integer>`.
- Any other `Iterator`-typed operand of `as iterator<…>` (e.g. a keyed range that is not yet a
  cursor or a raw iterator expression) gets a clear diagnostic naming what can be a cursor
  (unless it is `gen() as iterator<T[#count]>` handled by `convert_cursor_keeps`).

**Steps.**
- **F1 — cells.** `iteration/I-Cursor/a-slice-is-a-cursor-wherever-a-cursor-goes.loft`:
  argument, declared binding, plain untyped binding, `for` source; `..`, `..=`, `v[2..]`,
  `v[..-1]`, `v[0..=-1]`, runtime `null` bound, `rev`; integer, `u8`, struct, text and linked-group
  struct elements; `next`, `peek`, `#count`, `#last`; escaping in `Wrap` refused via `J`.
- **F2 — `__cursor_slice` and the slice-builder record** (unused, `introspect_diff.sh` empty).
- **F3 — `cursor_cast` + plain-bind fix + `slot_matrix.py` cast-in-argument-slot check.**

---

## D — a snapshot walk gives a replaced key (`(I-Snapshot)`)

**Measured on main** (`r06`): `h += [P{k:4,…}]` through a call while a `hash` walk is at key 2
answers ` 2a 6e`; key 4, held throughout, is never given.

**Cause & existing mechanism (`src/database/allocation.rs:2799`, `src/c/loft_hash.h:2145`).**
- Every active `hash`, `spatial` and `trie` snapshot is **already** registered in
  `Stores::live_scratches` (interpreter) and `cx->scratches` (C runtime)!
- Today `Stores::record_finish`'s same-key replace arm (`src/database/structures.rs:1598`, plus
  `displace_keyed` at `:1621` and C's `loft_hash.h` / `loft_radix_db.h`) calls
  `forget_in_scratches(data, &existing)`, zeroing the entry so `step_ordered` skips it.
  (Adding a second `Link::Snapshot` registry in `walks.rs` would duplicate `live_scratches` and
  conflict with `forget_in_scratches` zeroing the slot.)

**Design.**
- Add `Stores::replace_in_scratches(coll, old_elem, new_elem)` (`allocation.rs`) and
  `loft_replace_in_scratches(cx, coll, old_elem, new_elem)` (`loft_hash.h`), which overwrite any
  matching `old_elem` (`rec`, plus `pos` on 8-byte hash arena scratches) in `live_scratches` /
  `cx->scratches` with `new_elem` in place.
- Call `replace_in_scratches` (instead of `forget_in_scratches`) from same-key replacement in
  `hash` and `trie` (`structures.rs`, `loft_hash.h`, `loft_radix_db.h`), keeping
  `forget_in_scratches` for true removals (`h[k] = null`, `clear`).  Zero new opcodes, zero
  parser registration, and covers `for`, comprehensions, combinators and cursors alike.

**Steps.**
- **D1 — cells.** `iteration/I-Snapshot/a-snapshot-walk-gives-a-key-the-collection-kept.loft`:
  `hash` and `trie` replace ahead (call and linked sibling), replace current, replace behind;
  remove-then-readd ahead control (not given); `spatial` two-records-at-one-point control;
  cursor `h as iterator<P>` stepped across a replace.
- **D2 — `replace_in_scratches` on both backends.**  D-iter-21 closed with loft#2722.

---

## A — a vector walk follows its elements (`(I-Position)`, `(R-WalkPlain)`)

**Measured on main:**
- a removal at or before the place skips the next element (`1 2 4 5`);
- an insert before it gives the current one again (forever when unbounded);
- a `sort` under the walk gives `5 4 3 4 5`.

**Prototype audit (`src/walks.rs`) — five fixes incorporated before landing `A1`–`A4`:**
1. **Key by `(store_nr, vec_rec)` directly, not a holder `DbRef`:** storing `key: DbRef`
   (`holders[0].items`) and re-reading `collection_rec(key.rec, key.pos)` reads a freed record if
   `holders` reallocates.  Store `(store_nr, vec_rec)` on the walk entry and re-key
   `(store_nr, old_vec_rec) → new_vec_rec` in the vector growth/resize paths (`vector_append` /
   `loft_vec_append_slow`).
2. **No raw C stack pointers across early `return` (`A2`):** C has no `State::fn_return` hook, so
   an early `return` out of a loop would leave `&c_local` dangling in `loft_cx` (stack-use-after-return
   UB).  Keep registered C walks' `place` inside `loft_cx`'s walk slot, and save/restore the
   walk-stack watermark `size_t walk_mark = cx->nwalks` at function entry/return (exact twin of
   `loft_fnref_release(cx, mark)` in `src/c/loft_rt.h:3705`).
3. **Generator/cursor walks tied to coroutine lifetime (`A4`):** `State::fn_return` pruning
   `frame >= call_stack.len()` kills a cursor walk stepped inside a helper `step_once(it)` and
   leaks an unexhausted dropped cursor.  Tag cursor walks with their coroutine identity and end
   them in `free_coroutine` / exhaustion, never in `fn_return`.
4. **All element-shifting runtime paths hooked (`A1`/`A2`):** in addition to `insert_vector`,
   `remove_vector`, `clear_vector`, `sort_*` and `reverse_vector` (plus `remove_vector_at`,
   `insert_vector_element` and linked `Parts::Array` `unlink`), hook `Stores::keep_vector_range`
   / `loft_vec_keep_range` / `loft_keep_vector_range` (`@FR-R-Compact`) and `@FR-R-Rotate`
   (`rotate_left_one` in `src/c/loft_keyed.h:820,998`).  Enforce completeness with a `doc_hygiene`
   guard scanning vector-shift sites.
5. **Pass-2-complete memoisation in `Parser::vector_move` (`@FR-F-Order`):** only memoise a
   callee as `None` (cannot move) when its pass-2 body has already been compiled; treat a callee
   declared below the caller with incomplete pass-1 IR conservatively.

**Steps.**
- **A1 — the table, `(store_nr, vec_rec)` re-keying, all Rust move hooks (including
  `keep_vector_range`), coroutine/frame cleanup, and unit tests** (unused, `introspect_diff.sh`
  empty).
- **A2 — the ops on both backends + selfhost:** `OpWalkBegin`, `OpWalkStep`, `OpWalkEnd` (and
  `OpWalkLink` on interpreter if kept for frame walks, while C uses `loft_cx` slots + `walk_mark`
  cleanup on return), all C move/resize/compact/rotate hooks, selfhost ops, `make fill`, wasm
  rlib, `make surface-gen`, and the shift-site hygiene guard (`introspect_diff.sh` still empty).
- **A3 — `parse_for` emission + `R-WalkPlain` census:** `LOFT_NO_WALK_PLAIN`, suite cells
  `I-Position/a-vector-walk-follows-its-elements` (including early `return` out of a loop then
  mutating the vector, `holders[0].items` outer growth, `v = v[1..]` compact, and forward/below
  callees), `I-Position/a-reorder-under-a-running-walk-halts`, and `R-WalkPlain`.
- **A4 — cursor/generator walks** (stepped inside helpers, stored in structs, dropped early).
- **A5 — comprehensions, `map`, `filter`, `reduce`, and format-string `for`.**
- **A6 — slice end tracked in the walk entry** (insert/remove ahead of slice end, `rev`).
- **A7 — compile-time position correction for inline/nested `#remove` moves** (census = 0).
- **A8 — compile-time reorder refusal** where visible (inline, callee, linked sibling), keeping
  `sort(); break;` / `sort(); return;` legal and the runtime halt for opaque cursors.

**Done when:** D-iter-24 is closed with loft#2725, and the census + shift-site guard hold.

---

## E — `#remove` on a slice walk and on a cursor (`(I-Remove)`)

**Measured on main** (`f10`): `for x in v[1..4] { x#remove; }` is refused; `it#remove` does not
exist.

**Trap falsified in original cursor design:** deferring `it#remove` to *"at its next resume the
generator runs `e#remove`"* fails whenever `it` is not resumed again (`x = next(it); it#remove;
assert(len(v) == n - 1)` or `it#remove; break;`), AND fails whenever `peek(it)` or `it#last` /
`x#last` ran after `next(it)` (because the generator has already resumed one step ahead — either
`Exhausted`, or pointing `e` at the *peeked next item* rather than the taken one!).

**Design.**
- **The slice (`E2`):** lift the refusal at `collections.rs:2913` for a slice walk and lower
  `x#remove` to `OpRemove`; `A6`'s linked slice-end (and `A1`'s `walks::removed`) moves both the
  cursor position and the slice's end back by one automatically.
- **The cursor (`E4` — eager removal at `it#remove`):**
  - Each `as`-built collection cursor records its backing `(coll_ref, db_tp)` and stages the
    yielded item's locator into a `pending_remove` slot on `yield`, promoted to `taken_remove`
    only when `next(it)` consumes the item (never clobbered by `peek(it)` / `it#last`!) and
    cleared when `it#remove` runs (so before the first item, and a second `it#remove` on the same
    item, it is a no-op).
  - `OpCursorRemove(it)` executes **immediately** at `it#remove`:
    - for `vector` / `slice` cursors: `taken_remove` holds a walk-tracked index in `walks.rs`
      (so intermediate inserts/removes since `next(it)` keep it pointing at that element) and
      calls `Stores::remove_vector_at` immediately (which also shifts the generator's own walk
      entry back by 1, even if `peek(it)` already ran!);
    - for `index`, `hash`, `spatial`, `trie` and linked `sorted`: `taken_remove` holds the
      yielded record `DbRef` and calls `Stores::remove_owned(&coll, &rec, db_tp)` immediately;
    - for inline `sorted`: `taken_remove` holds the yielded key (or seeks by key) and removes it
      immediately.
  - Refused at compile time on a cursor not known to originate from a collection (or annotate
    via `iterator<T[#remove]>` if passed across a function boundary — decide in `E3`: same-scope
    origin vs `CursorKeeps::REMOVE` capability bit so helper functions `fn prune(it:
    iterator<T[#remove]>)` work too!).  Recommend **`CursorKeeps::REMOVE` (`iterator<T[#remove]>`)**
    for cross-function cursors, inferred automatically on local `c as iterator<T>` bindings so
    local `it#remove` needs no annotation while parameter cursors state it in their type just
    like `#break` and `#count`!

**Steps.**
- **E1 — slice cells** (`first`, `last`, every element, alternating, `rev`, filtered, structs).
- **E2 — slice `#remove` lowering.**
- **E3 — cursor cells:** `it#remove` immediately checked via `len(v)` *before* next step,
  `it#remove; break;`, `peek(it)` / `it#last` followed by `it#remove`, `#count` unchanged,
  before first / twice on one item (no-op), across a helper taking `iterator<T[#remove]>`, and
  refusal on non-collection generators.
- **E4 — `CursorKeeps::REMOVE` + eager `OpCursorRemove` on both backends and selfhost.**
  D-iter-23 closed with loft#2724.

---

## G — a text slice is walked in its text (`(I-Index)`, `(I-Text)`)

**`G0` corpus measurement (completed on `ef807d22da`):**
Scanned all `.loft` files across `default/`, `lib/`, `selfhost/`, `scripts/`, `tools/`, `tests/`,
and `loft-suite`: only **2** text-slice loops read `#index` or `#next`:
1. `tests/fixtures/libs/arguments/src/arguments.loft:121-124`:
   `for pc in pa[1..] { … pa[pc#index + 1..] }` — **adds `+ 1` (`a`) back by hand**, confirming
   `D2` is the natural meaning (update fixture + add migration note for `arguments` library);
2. `tests/scripts/14-formatting.loft:58-62`: `for c in txt[2.. - 1]` asserts `"0:😊,4:🙃,8:4"`
   (update to `"2:😊,6:🙃,10:4"` in `G2`).

**Boundary trap verified by probe (`p4b`):** `OpGetTextSub(t, a, b)` normalises negative offsets
(`t[1..-1]` → `1..size(t)-1`), clamps past-end bounds, **snaps a mid-codepoint start `a` back to
the codepoint's leading byte** (`"aé€b"[2..6]` → `"é€"`, byte `1..6`), and **extends a
mid-codepoint end `b` to the end of that codepoint** (`"aé€b"[1..5]` → `"é€"`, byte `1..6`),
while `t[null..5]` types `text?` (refused by `for` unless discharged with `?` or `?? ""`).
Starting the byte cursor at raw `a` and comparing with raw `b` would fail on `t[1..-1]` (`1 >= -1`
→ empty!) and disagree with `t[a..b]` on mid-codepoint bounds.

**Design.**
- Extract a single byte-range helper `text_sub_range(bytes, a, b) -> (usize, usize)` shared by
  `OpGetTextSub` and a new `OpTextSliceBounds(t, a, b)` (or C inline helper), returning the exact
  `(start_byte, end_byte)` in `t` that `OpGetTextSub` slices.
- When `for c in t[a..b]` (non-nullable `a`, `b`; a nullable bound keeps `t[a..b]: text?` and its
  existing `(I-NullSrc)` compile-time discharge requirement) is walked, bind `t` once, compute
  `(start_byte, end_byte)` once via that shared helper, start `c#index` at `start_byte`, maintain
  `c#next = c#index + width` in `t`, and compare end / `#last` against `end_byte`.
- `__cursor_text_slice(t, a, b)` uses the same `(start_byte, end_byte)` walk.

**Steps.**
- **G1 — cells.** `iteration/I-Text/a-text-slice-is-walked-in-its-text.loft`: ASCII and
  multi-byte, `c#index` and `c#next` (`t[c#index..c#next] == "{c}"`), `#last`, negative bounds
  (`t[2..-1]`), open end (`t[1..]`), bounds past end, mid-codepoint start and end matching
  `t[a..b]`, `rev`, cursor `t[1..6] as iterator<character>`, and `t` rebound in body.
- **G2 — shared boundary helper + walk + cursor + update `14-formatting.loft` & `arguments.loft`
  fixture + `(I-Index)`/`(I-Text)` & CHANGELOG (`Contract: strained`).**

---

## H — a range is a cursor (`(I-Cursor)`, `(I-Range)`)

**Measured** (`f07`, `f08`): `(0..20) as iterator<integer>` and `r = 0..20` fail with
`Expect token )`.

**Design.**
- **Grammar:**
  1. In `Parser::parse_single`'s parenthesised branch (`src/parser/vectors.rs:944`), an
     expression followed by `..`, `..=` or `..)` parses a range and requires `) as iterator<…>`
     next (admitting any `CursorKeeps` bracket `iterator<T[...]>`), else diagnoses that a range
     is not a value and suggests `(a..b) as iterator<…>`.
  2. In `rev(...)` parsing (`parse_in_range` / call path), admit `rev(a..b) as iterator<…>` and
     `rev(a..=b) as iterator<…>` the same way, refusing open `rev(a..)` (which has no start).
  3. In `cursor_cast`, also admit a plain enum type name `Color as iterator<Color>` (`(I-Enum)`)
     alongside variant ranges `(Red..Blue) as iterator<Color>`.
- **The cursor:** `__cursor_range(from: integer?, till: integer?, inclusive: boolean, open:
  boolean, rev: boolean)` — parameters typed **`integer?`** so runtime-null bounds pass cleanly
  without null-narrowing warnings and return empty per `(I-RangeNull)`, stopping on the yielded
  value for `inclusive` / `open` at `i64::MAX` (`i32::MAX` under `#width 32`) per `(I-RangeIncl)`.

**Steps.**
- **H1 — cells.** `iteration/I-Cursor/a-range-is-a-cursor-by-as.loft`: `(0..20)` with `next`,
  `peek`, `#count`, `#last`; partial consumption in helper + `for` over rest; `rev(0..20)`,
  `(0..=20)`, `(0..)` broken out of, runtime `null` bound (warning-clean), `(m - 2)..=m` at max,
  `#width 32`, `rev(0..)` refused, and `r = 0..20` refused naming the cast.
- **H2 — `__cursor_range` generator.**
- **H3 — parenthesised & `rev(...)` grammar + `cursor_cast`.**
- **H4 — plain enum & enum-range cursors** (`Color as iterator<Color>`, `(Red..Blue) as iterator<Color>`).

---

## I — a cursor's position (`iterator<T[#index]>`, `it#index`, `it#next`, `(I-Keep)`)

**Measured** (`f09`): `it#index` reads `Incorrect #index variable on it`.

**Two traps caught before build:**
1. **`peek(it)` / `it#last` clobber:** if a positioned generator writes `it#index` directly
   before `yield`, calling `peek(it)` (or `it#last` / `x#last`!) overwrites `it#index` with the
   *peeked* next item's offset before that item is taken!
2. **Scanner end-of-token arithmetic:** after a `peek`-terminated digit/word loop on `"123abc"`
   or `"12é"` (at EOF), `it#index` holds the **start** byte of the last taken character (`2` on
   `"123abc"` and `"12é"`), so `t[start..it#index]` yields `"12"` (dropping the last character,
   and `+ 1` fails on multi-byte `'é'`)!  A text scanner needs `it#next` (`it#index + width`, the
   cursor twin of loop `c#next`), so `t[start..it#next]` slices `"123"` and `"12é"` cleanly.

**Design.**
- `CursorKeeps` (`src/data.rs:1674`) gains `INDEX` (`#index`), subsuming like `#count`.
- `OpCursorSetPos(index, next_pos)` is called by the four positioned generators (`__cursor_vector`,
  `__cursor_slice`, `__cursor_text`, `__cursor_text_slice`) right before `yield`:
  - runtime stores `(pending_index, pending_next)` on yield, and promotes them to
    `(taken_index, taken_next)` **only when `next(it)` consumes the item** (the exact transition
    `#count` uses on take vs `peek`!), so `peek(it)` and `it#last` / `x#last` never disturb
    `it#index` or `it#next`;
  - `OpCursorIndex(gen)` reads `taken_index` (`it#index`, and `x#index` in `for x in it`);
  - on `iterator<character[#index]>`, `OpCursorNextPos(gen)` reads `taken_next` (`it#next`, and
    `c#next` in `for c in it`).

**Steps.**
- **I1 — cells.**  A `peek`-terminated scanner on `t as iterator<character[#index, #last]>`
  slicing `t[start..it#next]` across ASCII, multi-byte (`"12é!"`, `"12é"` at EOF), and reading
  `it#index` after `peek(it)` / `it#last` (unchanged!); a slice cursor's `it#index` against `v`;
  `for x in it` reading `x#index` (and `c#next`) alongside `!x#last`; subsumption both ways; and
  refusals on unpositioned generators and `it#next` on non-text cursors.
- **I2 — `CursorKeeps::INDEX` + staged `(pending, taken)` ops on both backends and selfhost.**
- **I3 — positioned generators report `(index, next_pos)` + clear diagnostics at `collections.rs:2758`.**
