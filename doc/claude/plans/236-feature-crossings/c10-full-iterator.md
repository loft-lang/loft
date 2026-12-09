<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 C10 — the fully functional iterator: the design

The known issues, each with its design and its steps: [c10-iterator-issues.md](c10-iterator-issues.md).

The design for finishing C10 ([c10-shared-cursor.md](c10-shared-cursor.md)): every source a `for`
walks is a cursor, and a loop and its cursor answer alike on every question, whether the
source is a vector, a slice of one, a text, a slice of one, a range like `0..20` or a keyed
collection.  It also says what a write between two steps does.  Measured on both backends at
`b2518b0254` plus the append lift (`tuxedo-loft2`), with probes in
[probes/c10-shared-cursor/full/](probes/c10-shared-cursor/full/) (`fNN-…`).  Each answer was
worked out by hand before the run, and the table says where the run differed.

## The invariant

**A cursor IS the walk.**  For every source `src` a `for` walks:

1. `src as iterator<T>` is the generator `fn(src) -> iterator<T> { for e in src { yield e; } }`.
   It steps the same items in the same order as the loop, and treats a write between steps
   the same way, because it is that loop.
2. A loop over `src` and a cursor over it answer the same attributes with the same meaning:
   `#count`, `#first`, `#last`, `#index` (a position `src` can be indexed with), `#remove`
   (where `src` is a collection) and `#break`.
3. The loop variable is a VIEW of the item (`(B-View)`).  If its place is disturbed while the
   variable is still used, it keeps the value it had at the bind, the way any view does
   (`(H-Materialise)`).

Clause 1 has ONE home per source kind: the stdlib generators in `default/05_coroutine.loft:37-47`
(`__cursor_vector`, `__cursor_text`, `__cursor_steps`) and the keyed lambda
(`Parser::keyed_cursor_cast`, `src/parser/convert.rs:473`).  A source joins by getting a
generator, never by a second copy of the walk.  Clause 2 is re-stated per attribute
(`#index` `collections.rs:2743`, `#remove` `:2913`, `#last` `loop_last_expr` `:9186`), so
each step below names the attribute sites it touches.  Clause 3 has one chokepoint, the view
walk (`collect_views_to_materialise`, `src/scopes/view_walk.rs:247`), which does not yet know a
loop variable is a view.

## Where it stands

| Source | `for` | `#index` | `#last` | `as iterator<T>` | written between steps | loop variable after a disturbance |
|---|---|---|---|---|---|---|
| `vector<T>` | ✓ | position in `v` | ✓ | ✓ | positional (`(I-For)`): `w.remove(0)` between `next`s skips one (`f11`) | **wrong record**: `ps.remove(0); p.v = "W"` writes the record after `p` (`f12`, on main) |
| slice `v[2..5]` | ✓ | position in `v` (`f01`: `12:2 13:3 14:4`) | ✓ | **only as a `for` source.**  As an argument or a declared binding: compiler panic, `scopes/scan.rs:474` (`f02`, `f03`); bound plainly (`it = v[2..6] as iterator<integer>`): silently a `vector` (`f04`) | positional, bounds fixed at the start (`f11`: `12 14 15`) | as the vector |
| `rev(v[a..b])` | ✓ | ✓ | ✓ | as the slice | as the slice | as the vector |
| `x#remove` in a slice | refused, and the message says `x` is not a loop variable (`f10`) | | | | | |
| `text` | ✓ | byte offset in `t` | ✓ | ✓ | the text is walked as it was (`f11`: `ab`) | — (a `character` is a value) |
| text slice `t[1..6]` | ✓ | **byte offset in the SLICE** (`f01`: `é:0 €:2`), so `t[c#index..]` reads another character (`f06`: `a é`) | ✓ | ✓ (`f06`) | as text | — |
| range `0..20` | ✓ (`#count`, `#last`, `rev`) | — | ✓ | **not an expression**: `(0..20) as iterator<integer>` is `Expect token )` (`f07`); `r = 0..20` the same (`f08`) | — | — |
| `sorted`, `index` | ✓, resumes by key | refused (a record number) | ✓ | ✓ | defined (`(I-Resume)`) | **wrong record** (sorted: position) or **null** (index) (`f13`, `f14`, on main) |
| `hash`, `spatial`, `trie` | ✓, snapshot | refused | refused | ✓ | snapshot | **null** after its record is removed (`f13`) |
| a cursor `it` | ✓ | `x#index` refused, saying a generator has no positions; `it#index` reads `Incorrect #index variable on it` (`f09`) | via `peek` | — | — | as its source |

What the rule asks for is already the answer one spelling gives: `for p0 in s { p = p0; … }`
copies at `p = p0` every round, and answers `(H-Materialise)`'s values on both backends
(`f15`).  The view walk does not reach the plain `for p in s` because the variable is bound
from the walk's step block, which `view_place_in` (`src/scopes/places.rs`) does not read as a
projection.

## Are the formal rules adequate for writes on a running walk?

The question: for every combination of removes and adds made while a walk or a cursor is
running, does a rule in `formal/` give ONE answer, and does the build give that answer?
Crossed:
- the kind: vector, slice, `sorted`/`index`, `hash`/`spatial`/`trie`;
- the write: remove or add before the place, at it or after it; a same-key replace; remove
  then re-add; replacing the whole collection;
- the route: the body, a call, a cursor's other holder, a linked sibling (`(Col-Group)`), a
  nested walk.

Probes `full/r01`–`r08`, `f11`–`f14`, both backends, each answer worked out by hand first.

| Cell | The rule's answer | Measured | Verdict |
|---|---|---|---|
| `sorted`/`index`: remove or insert before, at or after the place; many inserts; a range's end record removed (L6d cells) | `(I-Resume)` | as the rule | **adequate** |
| `sorted`: remove then re-add a key ahead (`r08`) | given, with its new value | `2a 4READD 6e` | adequate |
| `sorted`: remove then re-add the CURRENT key (`r08`) | not given twice | `2 4 6` | adequate |
| `index` walked, its linked vector sibling grows (`r02`) | the key is given (`(I-Resume)`: whoever writes) | `2 3 4 6` | adequate, but `(Col-Group)` × walk is stated nowhere |
| `hash`: add ahead through a call (`r06`) | not seen (snapshot) | `2 4 6` | adequate |
| `hash`: **same-key replace** of a key ahead (`r06`; remove then re-add it is the control) | **none**: "removed → not visited, added → not seen" makes the key vanish, although the hash holds it before and after; `(Col-Insert)` does not say whether a replace keeps the record's identity | key 4 never given (`2a 6e`) | **gap**: a present key skipped |
| vector: a call appends (`r01`); a cursor's holder appends each step (`r05`); a linked sibling grows the walked vector member (`r02`) | `(I-For)` re-reads the length, so they are walked; but its text says "a body cannot append to that collection", and only the body's own spelling is refused | walked (`1 2 9 9`; 1000 steps; `2 4 11 12 13 14`) | **misstated**: the refusal is a diagnostic about one spelling, not a guarantee, and a sibling's append is not even refused |
| vector: removal at or before the place by a route other than `#remove` (`v.remove(x#index)`, an inner walk's `#remove`, a call between `next`s) (`r04`, `f11`) | derived only: `(I-For)`'s position plus `(Col-RemoveDense)`'s renumbering, so the element after the removal is skipped; `#remove`'s own adjustment is stated in LOFT_CONTROL only | `1 2 4 5` (3 skipped) | **unstated**: the answer follows, but no rule says it, and for a cursor handed to functions it is exactly the skip `(I-Resume)` removed for keyed kinds |
| the collection REPLACED (`=`) while walked (`r03`, `r07`, `r08`) | `(I-For)`: the source is evaluated once, so the walk keeps the value it started with, whoever replaces it.  But `(I-Resume)`'s "the least key above k that c holds AT THAT STEP" reads as the new collection | vector, body: `1 2 3` (the rule's, loft#1695); vector, call: `1 7 7 7 7`; `sorted`, body or call: `2 100`; `hash`, call, after a walk that grew it: **reads freed memory**, an interpreter panic, `SIGSEGV` natively under poison (on main) | **two rules disagree, and the build is not memory-safe** |
| the loop variable after its record left or moved (`f12`–`f14`) | `(B-View)` + `(H-Materialise)`: the value at the bind | wrong record, or null (on main) | the rules are adequate, the build deviates (S2) |
| `#remove` on a slice walk, `it#remove` on a cursor | none | refused / absent | **gap** (S4 for the slice; `it#remove` below) |
| a cursor over a snapshot kind | the generator that is the `for`: its snapshot is taken at the FIRST step, not at `as` | — | unstated |

**Verdict: not adequate.**  The keyed ordered kinds are fully specified by `(I-Resume)`, and the
loop variable's answer is already written.  Five points are missing or wrong:

1. **Element writes and replacing the collection are not told apart.**  `(I-For)` (the source
   once) and `(I-Resume)` (what c holds at the step) give different answers for `c = …`.
   **Amend:** `(I-Resume)`, the snapshot sentence and `(I-For)`'s position each govern writes
   INTO the walked collection.  Replacing the collection, by any route, leaves the walk on the
   value it started with, which is what a cursor already does when its holder is rebound.
   (The other reading, "the place": a replaced vector walked by position in the new one, a
   keyed one resumed by key in it.  It is the owner's call; the recommendation is the value
   reading, because it is the written rule and the cursor's behaviour, and it is the only one
   that cannot read a freed store.)
2. **A snapshot kind's same-key replace.**  **Amend `(Col-Insert)` and the snapshot sentence:**
   a replace keeps the record's place in a running snapshot, so the key is given once, with
   the value it holds at that step.  A removal followed by an add of the same key stays a
   removal and an add, so that key is not given: the same terms work for a `spatial`, where
   two records may share a key and "the same key" names no single record.  Recommended over
   stating the skip for a replace: a walk that misses a key the collection never lost is the
   surprise these rules exist to remove.  Written as `(I-Snapshot)`.
3. **A vector walk follows its elements** (owner: link the walks to the vector's
   `(store#, record#)` without storing them in the store; the table stays small).  Written as
   `(I-Position)`:
   - the place is the element given last, followed through every remove, insert and `clear`,
     by any route, a stored cursor included;
   - nothing is skipped or given twice, exactly what `(I-Resume)` gives a sorted or an index;
   - only a reorder (`sort`, `sort_by`, `reverse`) is refused, at compile time where the
     compiler sees the walk, and with a halt naming the walk where it does not.

   Measured on main without it: a removal skips an element, an insert before the place repeats
   the current one (forever, unbounded), and a `sort` gives `5 4 3 4 5`.
4. **`(Col-Group)` × walk.**  **Amend `(Col-Group)`:** a write through any member is a write to
   every member for the walk over it, so `(I-Resume)`, the snapshot and `(I-For)`'s position
   apply whichever member is written.
5. **`#remove` on every walk that has a collection under it**, and `it#remove` on a cursor:
   the item last taken is removed, and the walk goes on as `x#remove`'s would.  **New clause
   in `(I-Cursor)`**, built in S4 (slice) and S8 (cursor).

Each amendment is written into `formal/` BEFORE its step builds it.  Each opens a deviation
entry in `iteration.md` § Deviations while the build disagrees, closed by the step that fixes
it.  The memory-safety half of point 1 is the most severe finding here, so it is a step of its
own, S2r.

## Decisions taken

Each decision is a default the owner can redirect in one line.

- **D1 — a slice is a cursor source like its vector.**  `v[a..b] as iterator<T>` is the
  generator that is `for e in v[a..b]`: a positional walk over `v` itself, not a copy, with
  its bounds read once when the cursor is made (`(I-For)`, *the source is evaluated ONCE*).
  `rev(v[a..b]) as iterator<T>` walks it downward.
- **D2 — a text slice's `c#index` is the byte offset in the TEXT**, as a vector slice's
  `x#index` is the position in `v` (`(I-Index)`), so `t[c#index..]` reads `c`.  The slice is
  walked as `t` from byte `a` to byte `b`, not as a new text.  This is a contract change
  (`Contract: strained`): today the offset is in the slice.  S0 measures whether any program
  relies on that before S3 builds it.
- **D3 — a range is a cursor source through `as` and nowhere else.**  A parenthesised range
  `(a..b)`, `(a..=b)`, `(a..)` or `rev(a..b)` is admitted as the operand of `as
  iterator<integer>` (and of an enum's `as iterator<E>`).  There is no range VALUE type: `r =
  0..20` stays refused, and its message names `(0..20) as iterator<integer>`.  The smallest
  surface that makes every `for` source a cursor.  The alternative, ranges as first-class
  values (`range` type, `len(r)`, `r.contains(x)`), is a separate decision.
- **D4 — `x#remove` in a slice walk removes the element and shortens the slice by one**, so
  the walk still gives each element of the slice once (`(Col-RemoveDense)`, `(I-For)`).
  Walking `rev`, nothing above the place is walked again, so only the cursor moves.
- **D5 — a cursor's position is a kept attribute, `iterator<T[#index]>`.**  `it#index` is the
  position of the item last TAKEN (staged on `yield` and promoted only on `next`, so `peek` and
  `#last` never overwrite it), with the meaning `x#index` has in the loop that walks it: a
  vector's (or slice's) position in `v`, a text's (or text slice's) byte offset in `t`.  On a
  text cursor (`iterator<character[#index]>`), `it#next` is the byte offset past that codepoint
  (`it#index + width`, matching `c#next`), which is what a `peek`-terminated scanner slices with:
  `t[start..it#next]`.  Only a cursor made by `as` from a positioned source can keep `#index`.
- **D6 — the loop variable is a view on every source**, and it materialises by the rule
  already written.  The walk's step result goes into a hidden `x#cur@line:pos` typed as a
  `RefVar` view link (so `var_copy_owns` and `FirstArm::RecordVarCopy` do *not* copy on
  undisturbed rounds, preserving `(B-View)` in-place writes), which the null test and kept-key
  reads use.  `x = x#cur` then aliases at zero cost when undisturbed and deep-copies into `x`'s
  own store after the null test when `collect_views_to_materialise` strips `x`'s deps.  The split
  is made only where `Parser::may_write_collections` (`collections.rs:9599`) holds, so read-only
  loops stay byte-identical.

**Not in this design:**
- Lazy `filter` / `map` over a cursor answering a cursor: today they build a vector
  (`(I-Map)`), and changing that is a contract question of its own.
- Streaming `File.lines()`.
- A `spatial` box range or a `trie` prefix as a cursor.
- A first-class range value (D3).

## Failure paths each step's cells hold

1. **A cursor outliving its source (`J` in [c10-iterator-issues.md](c10-iterator-issues.md)).**
   A cursor or generator over a heap source is a view (`(B-View)`), carrying its source's `Deps`
   in `Type::Iterator`.  Returning one from the function that owns `v` — directly, in a struct
   (`Wrap { iv: v as iterator<integer> }`), in a tuple, or in a collection — is refused via
   `(L-Escape)` (relying on the generator-tail syntax rule alone missed wrapper returns and
   caused a silent UAF on `ef807d22da`).  Rebinding a local `v` leaves the cursor on the store it
   started with; overwriting a field `b.nums = …` while a cursor over `b.nums` is live copies at
   `as` (`B4`).
2. **Hidden locals named on one pass only.**  A local made by a counter on pass 2 alone gives
   one name two types (`an integer expected, a View found` on the C backend, met twice in
   C10).  Name every new local by its source position (`x#cur@line:pos`), as the kept-key
   locals are.
3. **Bounds:**
   - a `null` bound makes the walk empty (`(I-RangeNull)`, `(N-Prop)` for a text slice);
   - a bound past the end is clamped as the loop clamps it;
   - a text bound inside a codepoint walks what `OpGetTextSub` would have given.
4. **The end marker copied.**  A copy taken before the null test turns the end into a record,
   and the loop never ends (D6's reason for `x#cur`).
5. **Leaks:**
   - the per-round copy's store is freed once, not once per round, and not twice;
   - a generator released with an item looked at releases that item (`(I-Peek)`);
   - every cell runs the interpreter's leak check and the native leak check.
6. **Element kinds:** an integer, a narrow integer (`u8`, `i16`), a float, a text, a struct, a
   tuple, a nullable element, a linked struct (a `vector<T>` with a keyed collection over `T`
   stores 4-byte ids).  Each one instantiates `__cursor_slice<T>` differently on the C backend.
7. **Direction and filters:** `rev`, a filtered loop (`for x in v[a..b] if c`), `#remove` of
   the first, the last and every element.
8. **Two backends and the self-hosted runner:**
   - a generator in `default/` reaches every runtime for free;
   - a new op needs its `#loft` template, `make fill`, the C arm, `make surface-gen` and the
     wasm rlib.

## Concrete execution plan

See [c10-iterator-issues.md](c10-iterator-issues.md) for the verified execution order (`J` → `C` →
`B` → `F` → `D` → `A` → `E` → `G` → `H` → `I`), incorporating the `ef807d22da` premise probes
(`Type::Iterator` escape check, `RefVar` view-link split in `C`, post-body / `CallRef` /
forward-callee / combinator coverage in `B`, existing `live_scratches` `replace_in_scratches` in
`D`, `(store_nr, vec_rec)` keying + C `walk_mark` + `keep_vector_range`/`rotate` hooks +
coroutine-tied cursor walks in `A`, eager `OpCursorRemove` + `CursorKeeps::REMOVE` in `E`, `G0`
corpus results + shared `OpGetTextSub` boundary clamping in `G`, nullable `__cursor_range` bounds
in `H`, and peek-safe `it#index` + `it#next` in `I`).  The `S0`–`S8` subsections below retain the
initial background breakdown.

Each step is one commit, or two when its cells land first.  The order inside a step is:
- write the cells with the answers worked out by hand;
- check that they fail on the current build (`make falsify`, or the receipt line naming the
  build);
- make the change;
- run the cells on `--interpret` and `--native` with the leak check;
- run `find_problems.sh --changed` and the suite rule;
- push, saying whether the tip is gated.

A step that changes IR also runs `scripts/introspect_diff.sh` to show every loop it should not
touch is byte-identical.

### S0 — measure the two premises (no code)

- **D2's premise.**  Does any program use `c#index` in a loop over a text slice (`for c in
  t[a..b]`), expecting an offset in the slice?  Adapt
  [l1_forcopy_scan.py](probes/c10-shared-cursor/l1_forcopy_scan.py) to list every
  `for <x> in <expr>[<a>..<b>]` whose source is text and whose body reads `<x>#index`, across
  loft's tests, `default/`, the self-hosted compiler, the suite with its attic, every
  `loft-libs-*` repository and the consumer projects (read-only).  None → D2 stands.  Some →
  read each.  A program that adds `a` back by hand (`t[a + c#index]`) is the evidence D2 is the
  right meaning, and it gets a migration note in the CHANGELOG.
- **D6's cost.**  Count the loops `may_write_collections` marks, over the same corpus, to know
  how many loops the split reaches.  Time the bench rows that walk a `vector<struct>` with a
  calling body, before and after S2.

### S1 — a slice cursor wherever a cursor goes (the branch's own defect, L4)

**Why first:** a compiler panic and a silent wrong type, both in unmerged branch work.

- **Cause** (`src/parser/convert.rs:421`): `cursor_cast` returns `None` for a source already
  typed `Iterator`, which is what a slice is (`fields.rs:2695`, the "Vector Index" block).
  In a `for` head the cast is a no-op the loop absorbs.  Anywhere else, the slice's loop
  fragment reaches a place with no loop: a `Value::Break` with no loop, the panic at
  `scopes/scan.rs:474`.  A plain bind materialises the slice into a vector instead.
- **Construction:**
  - The slice builder records what the cursor needs, keyed by the walk's iterator variable:
    the subject, the two bounds, inclusive and `rev`.  It is the twin of `range_walks`
    (`Parser::range_walks`, filled at `fields.rs:4294`).  The cast never reads it back off the
    `Value::Iter`'s shape (recognise a lowering by its builder, never by node shape).
  - `cursor_cast` reads that record and emits `__cursor_slice(subject, from, till, rev)`, a new
    generator in `default/05_coroutine.loft` whose body is `for e in v[from..till] { yield e; }`
    (and `rev(…)`).  The subject and bounds are the call's arguments, so each is read once.
  - Any other `Iterator`-typed source of a cast is refused with a message naming what can be a
    cursor, never passed through.
- **Cells:** `iteration/I-Cursor/a-slice-is-a-cursor-wherever-a-cursor-goes.loft`.  A slice
  cursor:
  - as an argument, a declared binding, a plain binding and a `for` source;
  - `rev`;
  - over structs, texts and a linked struct;
  - with `next`, `peek`, `#count` (declared) and `#last`;
  - after `w.remove(0)` between steps (positional, hand-computed);
  - returned from the function owning `v` (refused).

  Each fails on `b2518b0254`: the panic, or a vector.
- **Slot matrix:** say whether `scripts/slot_matrix.py` reaches a cast operand in an argument
  slot.  If not, add the row (CLAUDE.md § every compiler defect).

### S2 — the loop variable materialises (the silent wrong on main, D6)

**Why second:** it answers wrong with no diagnostic, it is on main, and the append lift made
it easier to reach.  The matrix is in
[c10-shared-cursor.md § L6d Built](c10-shared-cursor.md) (the open item).  It is a
store-lifetime defect, so it is fixed in three places: the compiler, the store records
([STORE_RECORDS.md](../../STORE_RECORDS.md)) and the static checker
(`scripts/own_sweep.py --cell <cell>` reads CAUGHT with the cure switched off).

- **S2a — cells first.**  `binding/B-View/a-loop-variable-is-a-view-of-the-item.loft` and
  `heap/H-Materialise/a-disturbed-loop-variable-keeps-its-value.loft`, crossing:
  - the source: vector of structs, slice, sorted, index, hash;
  - the disturbance: remove before, insert before, remove current, same-key replace, a call
    doing each;
  - the use after it: read; write (the collection unchanged, hand-computed); none (the
    control: a write before the disturbance lands);
  - the consumer: `for`, a comprehension, a `filter` lambda body.

  Each answers the value at the bind.  Each fails on `b2518b0254` (`f12`–`f14`).
- **S2b — the split, IR only.**  In `Parser::parse_for` (`collections.rs:4698`) and the
  comprehension and consumer twins that call `iterator_by_key` (`:9763`): when
  `may_write_collections` holds for the body or filter, bind the step to `x#cur@line:pos`,
  test it for null, read the kept keys off it, then bind `x = x#cur` with the collection's
  deps.  This is a refactor (loft-codegen's Mode B):
  - every loop `may_write_collections` rejects is byte-identical (`introspect_diff.sh`, `--c`);
  - the split loops answer as before (still wrong);
  - one commit.
- **S2c — the view walk sees it.**  `view_place_in` (`src/scopes/places.rs`) and
  `base_container_var` (`src/scopes/scan_set.rs:51`) read `Set(x, Var(x#cur))`, with `x#cur`
  bound from a walk step, as a view of the walked collection at element depth 1.  The existing
  strip (`scan_set.rs:1610-1700`) then copies at the bind: a record through codegen's
  materialise arm, a keyed payload through `OpReplaceKeyed`.  `report_materialised_view`
  (`src/scopes/disturbance.rs:39`) tells the author, naming the loop variable.  `LOFT_DEBUG_F8=1`
  shows the walk naming it.  A walk step is recognised by the op that builds it (`OpStep`,
  `OpStepKey`, the vector "Vector Index" read), never by the block's shape.
- **S2d — the receipts.**  Poison and stack-verify sweeps (`LOFT_POISON=1`,
  `LOFT_VERIFY_STACK=1`), the store records entry, `own_sweep.py` CAUGHT, `make falsify` on
  each cell.  `(B-View)` names the loop variable, as `(B-View-Base)` already calls it a
  borrowed base.  CHANGELOG bug-fix entry.  Full gate, language suite `--mode both-c`, and
  the published-library gate (a language change).

### S2r — a replaced collection: the walk keeps the value it started with

Point 1's amendment, built.  Silent-wrong on main, and a read of a freed store for a `hash`.

- **Cells first:** `iteration/I-For/a-walk-keeps-the-collection-it-started-with.loft`.  Each
  kind (vector, slice, `sorted`, `index`, `hash`) crossed with each route that replaces it:
  - the body `=`, a call taking `&c`, a call replacing the holder's field, a cursor's holder
    rebound;
  - every cell answers the original items;
  - leak and poison checks on both backends;
  - the `hash` cell after a growing walk is `r07`.
- **Cause, to confirm with the artefact before the fix:** loft#1695's copy is taken only when
  pass 1 sees a direct `=` (`Parser::loop_sources_replaced`, `expressions.rs`
  `check_loop_source_write`).  A callee's replacement is invisible to it, and for a keyed
  source the in-body copy is not taken either (`r03`).
- **Construction, to choose between:**
  - (a) the copy at loop start, also where a call in the body may replace the source.  The
    view walk already knows which callees reassign a `&` parameter wholesale
    (`reassigned_ref_params`, `src/scopes/view_walk.rs`, `DisturbedParams`).  It costs an
    O(n) copy for those loops only.
  - (b) the walk holds the source's store: a replacement through any route frees the old
    store only after the walk ends.  No copy, but a new release discipline.

  Recommended: (a), the mechanism loft#1695 already proved.  Its decider moves from pass 1's
  syntax to the callee facts.
- **Three places** (a store-lifetime defect): the compiler, STORE_RECORDS, and `own_sweep.py`
  CAUGHT with the cure off.

### S2s — a snapshot walk gives a replaced key (point 2)

- **Cells:** `iteration/I-For/a-snapshot-walk-gives-a-key-the-collection-kept.loft`.  Each
  snapshot kind, crossed with:
  - a replace ahead (body route refused, so a call or a linked sibling);
  - remove then re-add ahead (the control: not given);
  - a replace of the current key, and of a key behind.

  The answers are the amended rule's.  Fails on `b2518b0254` (`r06`: `2a 6e`).
- **Construction:** the snapshot (`keyed_snapshot`) holds records.  A replace either keeps the
  record's identity (write the new fields into the old record, `OpReplaceKeyed`'s twin for one
  record, as `(Col-Group)` already says a vector member's write does), or the step re-finds a
  snapshot entry whose record is gone by its key before skipping it.  Recommended: keep the
  identity, one home (`Col-Insert`), and every walk kind benefits.

### S2v — a vector walk follows its elements (points 3 and 4; owner: a table of the active walks per `(store#, record#)`)

`(I-Position)` as written.  Deviation D-iter-24, loft#2725.

- **Cells first:** `iteration/I-Position/a-vector-walk-follows-its-elements.loft`.
  - Crossed: remove at, before and after the place; insert at, before and after it; `clear`
    then append; many inserts; a slice's end moved by an insert or a removal ahead of it;
    `rev`.
  - Each route: inline, a call one and two deep, a keyed linked member, a nested walk's
    `#remove`, a cursor's other holder, a cursor stored in a struct field.
  - The reorder refusals, and the allowed reorder followed by `return` or `break`.
  - Values worked out by hand, on both backends, with the leak check.
- **The table:** in `Stores` (interpreter) and `loft_cx` (C runtime), entries `(store#, vector
  record#) → [walk: place, slice end, live]`.  A short list scanned linearly: it holds the
  walks under way at once, which is about their nesting depth.  A move first checks whether
  the table is empty, so a program with no registered walk pays one branch per move.
- **The walk:**
  - registers when it can meet a move: a body or filter that `may_write_collections`
    (`collections.rs:9599`) marks, and every cursor (a generator body yields);
  - steps from its entry, one read per step;
  - unregisters on every exit: the end, `break`, `return`, `#break`, a panic unwinding, and a
    generator released.

  A loop that can only read keeps today's bare position: same IR, checked with
  `introspect_diff.sh`.
- **The moves:**
  - each move function adjusts the entries on its vector: `insert_vector`, `remove_vector`,
    `clear_vector` and its two variants, `remove_vector_at`, `insert_vector_element`, the C
    twins listed in D-iter-24, and the self-hosted runner's;
  - growth re-keys the entries where a new record number is written into the slot
    (`set_u32_raw(db.rec, db.pos, new_vec)` in the growth paths, `loft_vec_append_slow`);
  - `x#remove` becomes an ordinary remove through the table;
  - a guard lists every function that shifts elements inside a vector record and fails on one
    that does not tell the table, because a missed one answers wrong silently.
- **The reorder:** refused at compile time beside `check_iter_safety`, using callee facts and
  the linked group.  The C and Rust `sort` and `reverse` functions halt when the table holds a
  walk on their vector.
- **Cost, measured before choosing:** the bench rows that walk a vector with a calling body,
  before and after.  The keyed resume cost +41% on the interpreter until read-only loops were
  exempted.
- **Which walks the table still serves** (@PLN241): the compiler follows a move it can prove
  in place (`(R-WalkPlain)`: a move in the walk's own body, a holder that grows or moves, two
  parameters every call shows apart), and the table serves every walk it cannot.  Each class
  that stays, with its case under `rules/iteration/I-Position/`:

  | class | why only the table follows it | case |
  |---|---|---|
  | two parameters some call may hand one store | the fact is the call's, and a `pub` function or a function value has calls the compiler does not see | `R-WalkPlain/two-arguments-that-share-a-store-keep-the-walk-followed.loft` |
  | a move in a callee, one or two calls deep | the callee moves a vector it cannot know a caller walks | `a-record-walk-follows-its-elements-when-a-call-moves-them.loft` |
  | a function value that may hold any function | what it moves is unknown | `a-walk-follows-a-removal-through-a-function-value-that-may-hold-any-function.loft` |
  | recursion under a walk | as many walks run as the recursion is deep, a run-time number | `a-callee-that-walks-the-same-vector-leaves-the-callers-walk-running.loft` |
  | a generator that walks what its caller moves | the walk's frame is suspended while the mover runs | `a-generator-that-walks-a-vector-follows-the-moves-its-caller-makes.loft` |
  | a cursor that leaves its frame | a mover elsewhere cannot know the cursor exists | `a-vector-walk-follows-its-elements.loft`, `test_cursors_consumers_last_and_reorder_before_exit` (a cursor in a struct field), @PLN236 `full/r01`–`r08` |
  | a reorder the compiler cannot see | it halts, naming the walk | `a-reorder-under-a-running-walk-halts.loft` |

### S3 — a text slice is walked in its text (D2)

- **Site:** the text arm of `Parser::iterator` (`collections.rs:569`, cited `@FR-I-Text`)
  binds the source once to a hidden local.  When the source is `OpGetTextSub(t, a, b)`, the
  builder at `fields.rs:3629` records `t`, `a` and `b` (as S1 records a vector slice).  The walk
  then binds `t` once and starts its byte cursor at `a`.  Its end test, and `#last`'s
  (`loop_last_expr`), compare with `b` instead of `len`.
- **The cursor:** `__cursor_text_slice(t, a, b)` with the same body, reached from
  `cursor_cast`.
- **Cells:** `iteration/I-Text/a-text-slice-is-walked-in-its-text.loft`, covering:
  - ASCII and multi-byte;
  - `c#index` read against `t`;
  - `#last`;
  - a `null` bound (empty), bounds past the end, a bound inside a codepoint (the same
    characters `OpGetTextSub` gives);
  - `rev`, the cursor, and `t` rebound inside the body (walks the text it held).

  Fails on `b2518b0254` (`f06`: `a é`).
- **Formal:** `(I-Index)`'s text parenthetical and `(I-Text)` say the offset is in `t`.
  CHANGELOG under a contract change, `Contract: strained`.

### S4 — `x#remove` in a slice walk (D4)

- **Site:** the refusal at `collections.rs:2913` is lifted for a slice.  The slice's end bound
  is the local its builder made (`parse_in_range_body`, `objects.rs:4790`).  The remove lowers
  to `OpRemove` (`default/01_code.loft:2067`), then decrements the end bound by one walking
  forward, or does nothing more walking `rev`.
- **Cells:** `collections/Col-Remove/a-slice-walk-removes-and-keeps-its-length.loft`, covering:
  - removing the first, the last, every element, and every other one;
  - `rev`, a filtered walk, and a slice of structs;
  - the vector's length and contents after each, worked out by hand.

  Fails on `b2518b0254` (`f10`: refused).  The message for a variable that really is not a
  loop variable is unchanged (its refusal cell holds).

### S5 — a range is a cursor (D3)

- **Grammar:** in `Parser::parse_single`'s parenthesised branch (`src/parser/vectors.rs:944`),
  an expression followed by `..`, `..=` or `..)` is a range.  It is admitted only when the next
  tokens are `) as iterator<…>`; anywhere else it is refused with a message naming the cast.
  `rev(a..b)` before `as` the same.  The bounds are parsed by the code `parse_in_range`
  (`objects.rs:5478`) uses, so `(I-RangeNull)` and the inclusive stop at the type's maximum
  (`(I-RangeIncl)`) come with them.
- **The cursor:** `__cursor_range(from: integer, till: integer, inclusive: boolean, open:
  boolean, rev: boolean)`, a generator whose body is the matching `for`.  An enum range
  (`(Red..Blue) as iterator<Color>`, `Color as iterator<Color>`) goes through the same cast to
  a generator over the enum's numbers (`(I-Enum)`).
- **Cells:** `iteration/I-Cursor/a-range-is-a-cursor-by-as.loft`, covering:
  - `(0..20)` with `next`, `peek`, `#count` and `#last`;
  - handed to a function that takes two items, then a `for` over the rest (sum hand-computed);
  - `rev(0..20)`, `(0..=20)`, `(0..)` broken out of, a `null` bound (empty), and
    `(m - 2)..=m` at the maximum (three items, then the end);
  - an enum range;
  - and the refusal cell: `r = 0..20` names the cast.

  Fails on `b2518b0254` (`f07`).
- **Formal:** `(I-Cursor)` lists the range and the parenthesised operand.  `(I-Range)`'s *not a
  value* wording stays, with the one exception.

### S6 — the cursor's position, `iterator<T[#index]>` (D5)

- **Type:** `CursorKeeps` (`src/data.rs:1674`) gains `#index`.  Its subsumption order is the
  count's: a position cannot be made up, so a cursor keeping `#index` passes where none is
  asked, and never the reverse.  `(I-Keep)`'s refusal text names `#index` with the others.
- **Ops:**
  - `OpCursorSetIndex(pos)`, called by the four positioned generators right before each
    `yield`;
  - `OpCursorIndex(gen) -> integer`, read by `it#index`;
  - both declared beside `OpCursorKeepCount` / `OpCursorCount` (`default/02_files.loft:1300`).

  The interpreter keeps the position in the per-handle table the count and the peek stash
  use.  The C runtime keeps it in the generator slot.  The hosted path counts on the
  interpreter's side, as the count does.
- **Attributes:**
  - `it#index` without the attribute: refused, naming `iterator<T[#index]>`.  This replaces
    `Incorrect #index variable on it` (`collections.rs:2758`).
  - `x#index` in a loop over such a cursor is the cursor's `it#index`.
  - Over any other cursor, `x#index` keeps the refusal at `:2743`.
- **Self-hosted runner:** the two ops in `selfhost/src/state.loft`, `bgen.loft`, `lower.loft`,
  `run.loft` and `crt`, then `make fill`.  Also `make surface-gen` after the wasm rlib
  (`index/target_surface.json` renumbers).
- **Cells:** `iteration/I-Keep/a-cursor-keeps-the-position-its-source-is-indexed-with.loft`,
  covering:
  - a scanner taking a run of digits from `t as iterator<character[#index]>` and slicing
    `t[start..it#index]`, multi-byte included;
  - a slice cursor's `it#index` read against `v`;
  - the subsumption both ways;
  - a hand-written generator refused for `#index`.

  Fails on `b2518b0254` (`f09`).

### S8 — `it#remove` on a cursor (point 5)

`it#remove` removes the item `it` gave last from the collection under it, and the cursor goes
on as `x#remove`'s walk would.  The cursor must be one `as` made over a vector, a slice, or a
keyed collection; on any other cursor it is refused.  The generator gets a "remove the last"
request the way `#break` reaches a loop (`(I-Break)`'s flag): the generator's own loop runs
`e#remove` at its next resume.  Cells `iteration/I-Cursor/a-cursor-removes-what-it-gave.loft`,
covering every kind, `#count` unchanged, and the end.

### S7 — the walk's close

- **Docs:**
  - LOFT_CONTROL § cursors: one table, source × attribute, as the invariant's clause 2 states
    it;
  - LOFT.md's cursor paragraph;
  - CHANGELOG (user-facing: slices and ranges as cursors, a text slice's offset, `#remove` in
    a slice, `it#index`; the loop-variable bug fix).
- **The feature crossing pass** (STABILITY_METHOD § The feature crossing pass) over the new
  sources.  Cross each with:
  - `par` over a cursor;
  - a generator holding a slice cursor (`yield from`);
  - a cursor in a struct field;
  - `#break` through a slice cursor;
  - match patterns over a cursor (`(P-Anchor)`).

  Record each crossing in `RULE_CROSSINGS.md`.
- **Plan:** `c10-shared-cursor.md` gets one Built paragraph per step.  This file keeps the
  design only.

## The order, and why

1. **The rule amendments** (points 1–5) written into `formal/`, with their deviation entries:
   the owner reads them before anything builds on them.  **Written:** `iteration.md` § *Writes
   while a walk runs* — `(I-Write)`, `(I-Replace)`, `(I-Position)`, `(I-Snapshot)`,
   `(I-Remove)`, `(I-Item)` — with `(Col-Insert)`, `(Col-Group)`, `(Col-Remove)` and `(B-View)`
   pointing at them.  Deviations D-iter-20 to 23, loft#2721–2724.
2. **S0** — the measurements that could overturn D2 and size D6.
3. **S2r** — a read of a freed store on main.
4. **S1** — a compiler panic in unmerged branch work.
5. **S2** — a silent wrong answer on main (the loop variable).
6. **S2s, S2v** — the snapshot's replace, and the vector's stated position.
7. **S3, S4, S5** — the user-visible gaps, each alone.
8. **S6** — needs S1's and S3's positioned sources.
9. **S8** — needs S4's slice `#remove`.
10. **S7** — closes the walk.

S3, S4 and S5 do not depend on each other, so a failing one never holds up the others.
