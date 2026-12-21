<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# formal/iteration-history.md — the deviation register for [iteration.md](iteration.md)

> **The rules are next door.**  [iteration.md](iteration.md) states what must always be true of the
> language; this file is its TIMELINE — every place the code was measured not to do it, when,
> what it cost, and what closed it.  The two are apart because a contract a reader has to skim
> past its own history stops being a contract they can skim.  The rules doc carries the CURRENT
> state (how many are open, and which); everything below is the record behind it.

OPEN: **0** — D-iter-26 opened and closed 2026-12-16 (below).  D-iter-25 opened and closed
2026-12-04 (loft#2752, below).  D-iter-20, D-iter-21,
D-iter-22, D-iter-23 and D-iter-24 opened 2026-12-01 with the
rules under *Writes while a walk runs* and closed 2026-12-01 / 2026-12-02 (below, with their issues).  Before
them the count was 0, and that zero was new, not the one this line used to carry. That one was
re-measured on 2026-08-30 and did not hold: it rested on a corpus that varies the element
TYPE (`tests/scripts/1074-combinators-over-tuple-elements.loft`) but never varies what the
comprehension READS. Every cell drew from a source the destination does not name, so
`I-Comp`'s "fresh result, source untouched" clause was pinned only where it is trivially
true. Varying that one axis broke all THREE destination kinds at once — a local, a struct
field and a `+=` — and all three are now closed with their own guards. D-iter-1 remains
CLOSED.  D-iter-4 opened and closed 2026-09-06: the LITERAL was the fourth kind, found by walking
`@FR-O-Detach` rather than this doc's own corpus — which varied what the comprehension reads and
never asked whether a literal reads at all.  D-iter-5 opened and closed the same day: the two
destinations D-iter-4's snapshot could not NAME.  D-iter-6 opened and closed 2026-09-23 (loft#1619, below): a
place source and a range bound were re-read per round.  D-iter-7 opened and closed 2026-09-25
(below): two native rewrites stepped an inclusive range past its end in plain Rust.  D-iter-8
opened and closed 2026-09-26 (loft#1695, below): a collection field source followed a body that
replaced it.  D-iter-9 and D-iter-10 opened and closed 2026-09-28 (loft#1710, below): the
snapshot walk of a keyed kind yielded a record removed ahead of it, and accepted an append.
D-iter-11 opened and closed 2026-09-29 (below): a comprehension yielding a TUPLE element whole.


> **D-iter-26 — OPENED AND CLOSED (2026-12-16). A walk over a parameter lost its collection when
> the callee replaced it through another parameter.**  `(I-Replace)`: the route never matters.
> **Effect.**  Measured on main @ eb6c43efab, both backends: `f(h.r.items, h)`, where `f` walks
> its first parameter and writes `h.r = …` in the walk, answered `null` for 60; `f(v[1], v)`
> walking `e.items` and writing `v[1] = …` answered 10; links to `hs[i]` and `hs[j]` with
> `i == j` answered `null`.  Nothing said so.  **Where.**  The isolation pass compares a write with
> a walk's source by place, and inside the callee the two are different parameters; only the
> caller sees that one argument lies inside the other.  **Fix.**  A call handing the walked
> collection beside a place holding it, where the callee replaces that place while the walk runs,
> is refused at the call (`Parser::report_walk_replace_cross_args`, `src/parser/walk_replace_args.rs`),
> as a cursor handed beside its holder already was (D-iter-20); the rule text says so.  A
> callee's hazard is carried to a caller handing both its own parameters on, and the caller's
> locals resolve through links only — a plain bind is a copy (`@FR-B-Copy`).  A survey of the
> consumers, the libraries and the self-hosted compiler found no call of the refused shape
> (@PLN236 P3, D21).  Guards: the section
> `a-collection-a-callee-walks-beside-the-place-it-replaces-is-refused` of
> `loft-suite/rules/binding/B-Ref-Reshape/a-link-across-a-vectors-growth-or-removal-is-refused.loft`,
> and the calls handed apart in
> `loft-suite/rules/iteration/I-Replace/a-call-handing-a-collection-apart-from-the-place-its-callee-replaces-runs.loft`.

> **D-iter-25 — OPENED AND CLOSED (2026-12-04, loft#2752). A snapshot walk refused `x#remove` and
> an append the rules define.**  `(I-Remove)` gives `x#remove` a meaning in a walk over each keyed
> kind, and `(I-Snapshot)` says a record added after the snapshot is not given; the rules were
> rewritten that way on 2026-12-01 (cfae97c0a1), and the parser kept the two refusals written
> for the older text: `#remove` on a `hash`, `trie` or `spatial` walk ("the removal would not
> reach the collection") and `+=` to the collection such a walk reads (D-iter-10's fix).  Found
> by the dense inline hash's crossing pass (@PLN238 P3).  **Fix.**  `x#remove` in a snapshot walk
> removes the walk's record — its STEP view, since the loop variable is a copy when the removal
> disturbs the collection (`@FR-B-Disturb`) — from the collection the program wrote or sliced,
> by the removal `c[key] = null` makes (`keyed_remove_record`, a linked group included); a walk
> over a call's answer, which no variable holds, is refused with that cure.  The append refusal
> is the vector's alone (`check_iter_safety`).  Guards
> `loft-suite/rules/iteration/I-Remove/remove-in-a-snapshot-walk-reaches-the-collection.loft`,
> `loft-suite/rules/iteration/I-Snapshot/an-append-in-a-snapshot-walk-is-not-given.loft`.

> **D-iter-20 — OPENED AND CLOSED (2026-12-01, loft#2721). A replaced collection was walked as
> the new one, or freed under the walk.**  `(I-Replace)`, `(I-For)`: the source is evaluated once.
> **Effect.**  Measured on main @ 0526fcd0e2, both backends: a vector replaced by a call was
> walked as the new one (`1 7 7 7 7` for `1 2 3`); a `sorted` replaced by a call, in the body, or
> through its holder ended the walk early (`2` for `2 4 6`); a `hash` replaced by a call, a
> forward-declared callee (`@FR-F-Order`), a `fn(&hash)` `CallRef`, or inside a comprehension read
> a FREED store (`Store access out of bounds … the reference is corrupt` on `--interpret`,
> `SIGSEGV` natively under `LOFT_POISON=1`); a cursor over a struct field (`b.nums as iterator<T>`)
> switched to the new field contents when `b.nums = …` overwrote the field in place.  **Where.**
> `Parser::loop_sources_replaced` checked pass-1 writes before parsing the body, missed forward
> callees, `CallRef` and closure captures, skipped keyed sources, and did not cover comprehensions,
> combinators or cursors.  **Fix.**  `src/parser/walk_replace.rs` runs a post-pass-2 whole-program
> `ReplacedMap` fixpoint across `&` parameters, closure capture slots and local `&` links, copies
> any walk or cursor source that may be replaced while live (`LOFT_NO_WALK_REPLACE_COPY` bisect
> switch), refuses passing both a cursor viewing `c` and `&c` to a replacing callee, and records
> co-located keyed snapshots in `src/store_records/` (`own_sweep.py` CAUGHT).  Guards
> `loft-suite/rules/iteration/I-Replace/a-walk-keeps-the-collection-it-started-with.loft`,
> `loft-suite/rules/iteration/I-Replace/a-cursor-and-replacing-ref-argument-is-refused.loft`.

> **D-iter-21 — OPENED AND CLOSED (2026-12-01, loft#2722). A snapshot walk never gave a key
> replaced ahead of it.**  `(I-Snapshot)`: a same-key replace in a `hash` or `trie` takes the
> replaced record's place in any live snapshot walk, while removing a key first and re-adding it
> drops the key from the snapshot.  **Effect.**  `h += [P{k:4,…}]` or `h[4] = P{k:4,…}` while a
> `hash` or `trie` walk stood at an earlier key answered `2a 6c` for `2a 4NEW 6c`, and repeated
> replaces in an inline small hash triggered `inline_rebuild` freeing the inline record under live
> `(rec, pos)` snapshot slots (`LOFT_POISON=1`).  **Fix.**  Added `Stores::replace_in_scratches`
> (`src/database/allocation.rs`) and `loft_replace_in_scratches` (`src/c/loft_hash.h`), wired all
> `hash` and `trie` same-key displacement and inline-table rebuild/demotion paths (`structures.rs`,
> `search.rs`, `hash.rs`, `loft_hash.h`, `loft_radix_db.h`, `loft_keyed.h`), while keeping
> `forget_in_scratches` for removals and key-changing group unfiles.  Guard
> `loft-suite/rules/iteration/I-Snapshot/a-snapshot-walk-gives-a-key-the-collection-kept.loft`.

> **D-iter-22 — OPENED AND CLOSED (2026-12-01, loft#2723). The loop variable was not materialised
> when its collection was disturbed.**  `(I-Item)`, binding.md `(B-View)`, heap.md
> `(H-Materialise)`: a vector or `sorted` loop variable re-aimed at another record after a removal
> or insert before it, and a write through it landed in that record; an `index` or `hash` loop
> variable read null (or a freed store when replaced) once its record was removed or replaced.
> **Fix.**  Loops whose body or filter may write a collection bind the step into `__cur_{id}#@…`
> (`Type::RefVar`), test it for the end, read kept keys off it, and bind `x = __cur_{id}#@…` as a
> view of the walked collection (`loop_step_views`), so `ViewWalk` leaves undisturbed loops as
> zero-copy views (`(B-View)`) and strips `x`'s deps to copy into `x`'s own store when disturbed
> while `x` is still used (`LOFT_NO_LOOP_ITEM_MATERIALISE` bisect switch; `own_sweep.py` CAUGHT).
> Guards `loft-suite/rules/binding/B-View/a-loop-variable-is-a-view-of-the-item.loft`,
> `loft-suite/rules/heap/H-Materialise/a-disturbed-loop-variable-keeps-its-value.loft`.

> **D-iter-24 — OPENED AND CLOSED (2026-12-01, loft#2725). A vector walk did not follow its
> elements across moves or refuse reorders.**  `(I-Position)`, rewrites.md `(R-WalkPlain)`: the
> walk's place is the element given last, followed through every element-moving mutation, and
> reordering a walked vector is refused where visible (unless followed immediately by `break` or
> `return` of that walk) and halts at runtime where opaque.  **Effect.**  Measured on main @
> 0526fcd0e2, both backends: removing at or before the place skipped the next element (`1 2 4 5`);
> inserting before it yielded the current element again (`1 2 2 2 …`, unbounded hang); `sort` /
> `reverse` under a walk silently scrambled visited elements (`5 4 3 4 5`).  **Fix.**  Added the
> active-walk table (`src/walks.rs`, `loft_walk_*` in `src/c/loft_rt.h`) keyed by
> `(store_nr, vec_rec)` plus tracked holder `DbRef` and split between `Owner::Frame` and
> `Owner::Coroutine`, hooked all 19 Rust and 18 C vector shift/clear/resize/compact/rotate/reorder
> paths (enforced by `doc_hygiene::vector_shift_sites_notify_active_walks`), and added
> `src/parser/walk_position.rs` (`LOFT_NO_WALK_PLAIN=1` switch, `(R-WalkPlain)` census) for
> compile-time reorder refusal and selective walk registration across `for`, slice walks,
> comprehensions, combinators, format `for`, and cursors.  Guards
> `loft-suite/rules/iteration/I-Position/a-vector-walk-follows-its-elements.loft`,
> `loft-suite/rules/iteration/I-Position/a-reorder-under-a-running-walk-halts.loft`,
> `loft-suite/rules/iteration/I-Position/a-reorder-under-a-visible-walk-is-refused.loft`,
> `loft-suite/rules/rewrites/R-WalkPlain/a-walk-no-move-can-reach-keeps-its-plain-step.loft`.

> **D-iter-23 — OPENED AND CLOSED (2026-12-01 / 2026-12-02, loft#2724). `x#remove` was refused in
> a slice walk, and cursors had no `#remove`.**  `(I-Remove)`, `(I-Keep)`: `x#remove` in a walk over
> `v[a..b]` or `rev(v[a..b])` removes `x` and moves the slice's end back by one; `it#remove` on a
> cursor made by `as` over a mutable collection (`vector`, `rev(v)`, `v[a..b]`, `rev(v[a..b])`,
> `sorted`, `index`, `hash`, `spatial`, `trie`), and `x#remove` in `for x in it`, removes the item
> last taken immediately at the statement that asks, while non-collection and `const` cursors are
> refused.  **Fix.**  Wired slice walks into `set_loop` / `set_loop_state_var` (`collections.rs`)
> where `walk_position.rs` shifts the active walk's `end` on `OpRemove`; added `CursorKeeps::REMOVE`
> (`#remove`, granted on mutable collection `as` casts and subsumed across parameters/fields) plus
> `OpCursorStageVecRemove`, `OpCursorStageKeyedRemove`, and `OpCursorRemove` (`walks.rs`
> `Owner::CursorItem` / `LOFT_WALK_ITEM`, `state/mod.rs` `cursor_removes`, `loft_rt.h`
> `loft_gen_rem`, `loft_keyed.h`) promoting staged removal identity on `next(it)` (kept across
> `peek(it)` / `it#last` lookahead).  Guards
> `loft-suite/rules/iteration/I-Remove/remove-in-a-slice-walk-and-on-a-cursor.loft`,
> `loft-suite/rules/iteration/I-Remove/remove-on-a-non-collection-cursor-is-refused.loft`.

> **D-iter-11 — OPENED AND CLOSED (2026-09-29). A comprehension that yields a tuple element
> itself read the element's reference as its members.**  `(I-Comp)`: `[for x in v { x }]` is a
> fresh vector of the elements.  Over a `vector<(integer, integer)>` it answered garbage on the
> interpreter, silently (`c[1]` read `(1030792151072, …)`), and did not compile natively; a text
> member segfaulted, a vector member panicked in the store — every tuple shape, filtered
> (`[for x in v if p { x }]`) or not, and in an `if` arm, on released 2026.9.0 too.  loft#1074
> closed the COMBINATORS over tuple elements, and its corpus (`1074-combinators-over-tuple-
> elements.loft`) yields members (`x.0`) or rebuilds the tuple — never `x` whole.  **Where.**  A
> tuple element is stored as a `__tuple<…>` record, so the loop variable is a REFERENCE to it;
> the element write (`emit_tuple_set_ops`) recognised a stored-tuple source only when it was a
> CALL, and a variable — the comprehension's value temp — took the per-member path, splitting
> the 12-byte reference into two integers.  **Fix.**  The recogniser reads the source's TYPE (a
> call's return, a variable's, a block's result), so the element is copied as a record: a deep,
> independent copy (setting `c[0].1` leaves `v[0].1` alone).  An append, a field store, a local
> bind and an indexed read of the same element were already right.  Found walking
> `(I-Map)`/`(I-Filter)`/`(I-Reduce)` over nine element types × seven sources.  Guards
> `tests/scripts/a-comprehension-yields-a-tuple-element-whole.loft` and, apart so the control's
> crash cannot hide it, the silent half `a-comprehension-yields-a-scalar-tuple-element-whole.loft`.
> The same walk found ownership.md D-own-53.

> **D-iter-9 — OPENED AND CLOSED (2026-09-28, loft#1710). A snapshot walk yielded a record removed
> ahead of it.**  A `for` over a `hash`, `spatial` (any form) or `trie` walks a scratch of record
> numbers built before the first round, and the loop's own `#remove` refusal on these kinds tells
> the author to remove by key instead.  A record removed by key before the cursor reached it was
> still yielded — a freed record read as data (its `text` a NUL character), on both backends,
> with `LOFT_STRICT_STORES` and `LOFT_POISON` silent.  `vector` and `sorted` walks already skipped
> it.  **Fix.**  `Stores::live_scratches` registers each snapshot beside its collection;
> `unlink`, the keyed removal chokepoint, zeroes the record's entry in every live snapshot of
> that collection (`forget_in_scratches`); `vector::step_ordered`, shared by both backends, steps
> over a zeroed entry.  Guard `tests/scripts/1710-a-snapshot-walk-skips-a-record-removed-ahead-of-it.loft`,
> eleven cells, falsified at `198ac01e7`.

> **D-iter-10 — OPENED AND CLOSED (2026-09-28). An append to a snapshot-walked collection was
> accepted.**  `(I-For)` says the parser refuses a body's append to the collection it walks.
> `check_iter_safety` asked it of `vector`/`sorted`/`index`; `hash` was not in its list, and a
> `spatial`/`trie` walk recorded its SNAPSHOT variable as the iterated one, so `xs += […]` in the
> body never matched.  The append was merely not visited — no corruption — but the promise did not
> hold.  **Fix.**  `Hash` joins the list, and a keyed loop records the collection its snapshot was
> taken of (a slice's first argument), as a vector loop records its source.  Guard
> `tests/parse_errors.rs` `add_to_iterated_{hash,spatial,spatial_slice,trie}`, beside the two
> controls a removal by key and an append to ANOTHER hash, which stay accepted.

> **D-iter-4 — OPENED AND CLOSED (2026-09-06). A vector LITERAL that reads its destination.**
> `I-Comp` was walked three times for the comprehension (D-iter-1..3) and the literal — the same
> build without the loop — never once: `v = [v[1]?, v[0]?]` answered `[0, 0]`, `len(v)` inside
> the literal read `0` then `1`, a struct element read its `?? default`, and a parameter, a
> typed local, a struct field and a `+=` all read the result being built — sixteen spellings,
> both backends, silently (QUALITY-history.md B8a).  The build's detach (`create_vector`'s `=` repoint,
> `clear_vector_field`) sat at the head of the build's ops, ahead of the element reads.
> Closed by giving the comprehension's snapshot one home, `Parser::snapshot_read_destination`,
> which the literal asks too: the destination is copied before the first write, every read in
> the parts is renamed to the copy, and the two detach sites insert after it.  Guard
> `tests/scripts/a-vector-literal-reads-what-its-destination-held.loft`, falsified at 6f9c0886.
> Two destinations the snapshot cannot NAME remain — a field reached through an element, a
> captured collection — filed as loft#1391 and closed the same day as D-iter-5.

> **D-iter-6 — OPENED AND CLOSED (2026-09-23, loft#1619). A PLACE source, and a range bound,
> were RE-READ per round.**  (Filed in `iteration.md` as "D-iter-5", a number this register
> had already given to loft#1391; renumbered when it closed.)  `it := ⟨0, src⟩` and
> `(I-Range)`'s "the integers a, …, b-1" read `src` and `b` as VALUES taken once; the code
> re-read a place every round.  Measured, both backends alike: `s = "hello"; for c in s { s =
> "zz" }` walked two characters, `for c in st.s { st.s = "zz" }` the same; `w = [1,2,3]; for i
> in 0..len(w) { w += [9] }` ran five rounds, `m = 3; for i in 0..m { m = 10 }` ten, and `for i
> in 0..=f()` called `f` nine times for three rounds — `0..f()` four.  The value half (a text
> source that is a call) had closed that morning; the place half was filed as a language
> choice, since `(I-For)`'s own prose kept a collection's length re-read on purpose and the
> queue idiom `for i in 0..len(q) { …; q += [next] }` was written against it.
>
> **Closed by owner ruling (2026-09-23): the letter holds, and the body's write is told.**
> A non-literal range bound is bound to a hidden local in the loop prelude
> (`parse_in_range_body`), a text place is bound like any other text source
> (`Parser::iterator`), and the places a source read are recorded on the loop so a body that
> writes one warns `loop-source-written` — the variable-end and text-source shapes being the
> two the ruling named.  Pins that recorded the re-read moved to the ruled values:
> `iter-text-source-once` s15 (2 → 5), `158-char-walk` w6 (6006 → 2004) and w7 (3 → 6),
> `158-walk-accumulator` a8 (6 → 2 trips), and `string_scope`'s slot layout (the inner loop's
> end is a slot of its own, and `n`'s span now ends at the bind).  Guard:
> `tests/scripts/1619-a-loop-reads-its-bounds-and-its-text-once.loft`, thirteen cells on both
> backends.

> **D-iter-8 — OPENED AND CLOSED (2026-09-26, loft#1695). A collection field source followed a
> body that replaced it.**  `(I-For)` evaluates the source once, a field path included, and a
> body that writes a place the source read changes the place and not the loop, and is told
> (`loop-source-written`).  A text source and a range's bounds were bound to a hidden local; a
> COLLECTION source was bound as the place itself — `_vector_N = d.rs` names the field's slot —
> so replacing `d` or `d.rs` in the body rewrote the slot under the loop: it walked the NEW
> vector from the next round (`50` for `4`) or one the replacement had released (strict stores:
> reads after free), on both backends, with no notice.  **Fix.**  The collection loop records
> its place source, so a replacing write is reported; pass 1 notes it
> (`Parser::loop_sources_replaced`, by function and root name) and pass 2 walks a copy taken at
> loop start (`materialize_collection_value`).  A write INTO the collection, a sibling field, a
> removal and a write through the loop variable replace nothing, keep walking in place and are
> not reported.  Guard
> `tests/scripts/1695-a-loop-over-a-collection-field-walks-the-value-it-started-with.loft`.

> **D-iter-7 — OPENED AND CLOSED (2026-09-25). A fast path formed `hi + 1` for an inclusive
> range.**  `(I-RangeIncl)` promises `for x in lo..=hi` never has to represent `hi + 1`, and
> loft#1525 made the LOOP keep that promise.  Two `--native` rewrites replace such a loop with one
> operation — the slice fill (`@FR-R-Fill`) and the push fill (`@FR-R-PushFill`) — and then leave
> the loop's counters as the loop would have, in `range_tail`.  That tail wrote the counter past
> `last` as a plain Rust `+ 1_i64`, so at `hi = i64::MAX` the overflow-checking `--native` build
> panicked after the fill had written the right elements.  Fill and push fill, computed and literal
> start: four panics; the interpreter right; `--native-release` right by accident (the add wrapped
> into a value nothing reads).  Found by walking the rule rather than the loop: the #1525 guard
> held the loop FORM fixed, and every rewrite with its own inclusive handling was an axis it could
> not reach.  Closed by giving the counter step one home, `counter_step` (`op_add_int`, the null
> sentinel at the maximum), which the tail and the two start computations now share.  Guard
> `tests/scripts/an-inclusive-fast-path-never-forms-the-end-plus-one.loft`, falsified at
> 838779752.  The push window, the comprehension and the exclusive tail were measured at the same
> maximum and were already right.

> **D-iter-5 — OPENED AND CLOSED (2026-09-06, loft#1391). The two destinations the snapshot
> could not name.**  `(I-Comp)` is *whichever destination*, and D-iter-4's cure reached the
> ones `Parser::field_place` could name — a variable and a chain of `OpGetField`.  Two were
> left, both answering the EMPTIED result on both backends, silently: a field reached through
> an ELEMENT (`xs[0].items = [xs[0].items[1]?, xs[0].items[0]?]` -> `0,0`) and a collection a
> CLOSURE captured (`f = fn() { v = [v[1]?, v[0]?]; }` -> `0,0`).
>
> Closed in the place, not at the two sites.  `field_place` gained an ELEMENT step — the index
> must be one a single statement cannot change, a constant or a variable, and both element
> spellings normalise to one step because a nullable read of an element is that element — and a
> CAPTURE step, `OpGetDbRef(__closure, <offset>)`, which is what a closure reaches its capture
> through.  Beside it, two gates that had hidden the second destination: the place was computed
> only when the caller SAID the destination was a field, so a capture (neither variable nor
> field) had no read test at all, and a build-into-target literal ran its `OpClearVector` ahead
> of the whole block, so the snapshot copied an already-emptied destination — the clear now
> sits inside the block after the snapshot, where the field spelling has always put it.
>
> The controls are what keep the place from being over-wide, and each is a redirection that must
> NOT happen: a SIBLING field of the same element, ANOTHER element's field, and a nested plain
> field that was already right.  Guard
> `tests/scripts/a-build-reads-its-destination-through-an-element-or-a-capture.loft` (14 cells,
> including the loop that makes the snapshot survive a reused buffer store, the comprehension
> spelling at both destinations, and `+=`), falsified at 00ff5bb5.  A KEYED destination stays
> outside: its literal is built THROUGH it by construction (loft#703).

> **D-iter-2 — CLOSED (2026-08-30). A comprehension assigned to a struct FIELD it reads.**
> `s.v = [for i in 0..s.v.len() { s.v[i] * 2 }]` answered `[]` on both backends, silently.
> The whole-vector field replace emits `OpClearVector(s.v)` ahead of the comprehension's
> own ops, so the field was empty before the loop read it. Sweeps like its local sibling —
> body-only gives `[0,0,0]`, a foreign source gives `[1,3,4]` — with one control that
> shaped the cure: reading a SIBLING field (`s.v = [for … s.w …]`) is correct, so the test
> is on the FIELD EXPRESSION, not the struct's base variable.
> Fixed (loft#1195) by the fresh-buffer route below.
>
> **D-iter-3 — CLOSED (2026-08-30). A comprehension appended with `+=` to a vector it
> reads.** `a += [for i in 0..a.len() { a[i] * 2 }]` never terminated: it built into `a`'s
> own store while the bound re-read that store's growing length (`--native` overflowed in
> `store.rs` instead). Unbounded allocation, not merely a hang.
>
> Its boundary is NARROWER than the other two, and the difference is instructive: the BODY
> reading the destination is fine, because `+=` leaves the existing elements at their own
> indices, so only the loop's TERMINATION condition — the bound, or the source being the
> destination — was ever affected. The two body-only cells answer the same values under the
> fresh-buffer model as they did built in place, which is what made the cure additive.
> Fixed (loft#1196) by the same route.
>
> **The cure both took, and why it was already there.** `map` and `filter` build into a
> buffer of their own and let the destination's assignment deliver it, so
> `s.v = s.v.map(…)` and `a += a.map(…)` were correct on every cell throughout. The
> comprehension now takes that same route whenever it reads a destination it cannot serve
> by deferring a repoint — the reference route was the oracle, and the two spellings of one
> operation now agree.

> **D-iter-4 — CLOSED (2026-08-30). A comprehension assigned to a LOCAL it reads.**
> `a = [for i in 0..a.len() { a[i] * 2 }]` answered `[]`, and the shape needed neither a
> loop, a call, a struct nor a tuple. `#501`'s watermark reuse builds a comprehension
> straight into its destination, and the fresh store `create_vector` splices in for a `=`
> repoints the destination BEFORE the loop — so the source, the range bound, the `if`
> guard and the body all resolved through the empty result being built.
>
> **The filed scope was one of six cells.** Sweeping which PART does the reading says the
> source need not be the destination at all:
>
> | cell | answered |
> |---|---|
> | `a = [for i in 0..a.len() { a[i]*2 }]` — bound + body | `[]` |
> | `a = [for x in a { x*2 }]` — the source IS `a` | `[]` |
> | `a = [for i in 0..3 { a[i]*2 }]` — body only | `[0,0,0]`, length right |
> | `a = [for i in 0..a.len() { i*2 }]` — bound only | `[]` |
> | `a = [for x in b { x + a[0] }]` — a FOREIGN source, body reads `a` | `[1,3,4]` |
> | `a = [for i in 0..3 if a[i] > 7 { i }]` — the `if` guard | `[]` |
>
> The foreign-source cell is the sharpest: `b` drives the loop, the length is right, and
> every value is read out of the half-built result. The const-fill and const-unroll
> shortcuts (loft#884) build through the destination too and carried the same defect.
>
> Fixed (loft#1194) by holding back the ONE op that repoints the destination until after
> the loop, and snapshotting what the destination holds so the loop's reads resolve
> through that. The snapshot is what makes a SURROUNDING loop work: `OpDatabase` reuses
> the slot's store (`clear` + `claim`), so on a second execution of the same site the
> buffer store IS the one the destination was left pointing at — reordering alone left the
> reported "pop the last element" worklist idiom still empty. `.map` / `.filter` on the
> same vector were correct throughout (they already mint their own result), as was a
> `&`-alias read; both are controls in
> `tests/scripts/1194-a-comprehension-reads-its-destination.loft`.

> **D-iter-1 — CLOSED (2026-08-22). Every combinator was broken over a TUPLE element.**
> `xs.map(|t| { t.0 * 10 })` on a `vector<(integer, integer)>` answers
> `343597383710 1030792151070` on `--interpret` — a packed DbRef read as an integer, with
> no diagnostic — and does not compile on `--native`. `filter` SIGSEGVs, `reduce` mistypes
> its accumulator. So `I-Map`'s element values and `I-Reduce`'s fold both fail at one
> element type, in the `silent-wrong` direction.
>
> `for_type`'s P189b block deliberately gives a tuple loop var
> `Reference(__tuple<…>)`, because iteration yields a DbRef at the tuple's inline bytes —
> right for a `for` BODY. `parse_map` reuses that as the callback's ARGUMENT type while the
> lambda is generated taking the tuple BY VALUE, so a `DbRef` is passed where a tuple is
> declared. A struct element is unaffected because a struct IS a DbRef, so the two
> representations coincide; the tuple is the one element type where they do not.
>
> Fixed (loft#1074) by giving all four combinators ONE helper, `callback_element_arg`,
> which answers the element's VALUE and its TYPE together so they cannot drift apart —
> three copies of a tuple element list disagreeing is what loft#1006 was, in this same
> area. `filter` needed it twice, at the predicate's argument AND at the element it
> COLLECTS, which a length-only assertion would have missed. `reduce` needed a second,
> independent fix: its hint typed BOTH lambda parameters as the element, so an `integer`
> accumulator over a tuple vector was refused before it could run; the declared signature
> is `fn(U, T) -> U`, so the accumulator now takes the INIT's type.
>
> **What the corpus was holding fixed:** every combinator cell in § Conformance below runs
> on `vector<integer>`. Text iteration is a different SOURCE kind, not a vector of text, so
> the ELEMENT TYPE is never varied at all — the same axis that left
> [interfaces.md](interfaces.md) blind to scalar instantiation and [tuples.md](tuples.md)
> blind to `text`. Measured alongside: `vector<text>`, `vector<Struct>`, `vector<fn(…)>`
> and `vector<integer?>` elements are all CLEAN through `map`, so the tuple is the whole
> deviation and not the tip of a wider one.

- **Conformance is differential** — the iteration steps are enforced across the two backends by
  the @PLN89 differential oracle (D-op-1). Its corpus explicitly covers the combinators
  (`13-collections-map-filter`), comprehensions, and text iteration, precisely because the
  interpreter (a store-index walk) and native (an emitted Rust loop) implement them by the most
  different mechanisms. A divergence in order, length, or element value is caught there.
- **Order is a hard part of the contract, not incidental** — `map`/`filter` preserving order
  and `reduce` folding left are pinned here so a "faster" reordering in either backend is a
  definitional error, not an optimisation. The one place order is deliberately given up is
  `par(…)` ([concurrency.md](concurrency.md)).

## Carried by iteration.md until 2026-09-04

The rules doc used to carry these beside its `OPEN` line — closure summaries, and notes on
the times the count read 0 over a live entry.  They are timeline, so they moved here
unchanged; [iteration.md](iteration.md) now states only what is open.

### the status line formal/README.md's area table carried until 2026-09-04

**rules written (2026-07-04), 0 own** — index-cursor `for`, deterministic combinator order, fresh result vector; conformance via the oracle



## Deviations carried by iteration.md until 2026-10-06

Opened and closed in the same change; the chapter's `OPEN:` line never carried it.

* **D-iter-12** *(opened 2026-10-06, CLOSED 2026-10-06)* — a `for (a, b) in …` header bound its
  names with `create_var`, keyed by NAME, where the loop variable is keyed by the LOOP (loft#915):
  a later sibling loop over the same names at other types reused the first one's variables at
  the first one's types.  `for (a, b) in [(1, "x")] …; for (a, b) in [("p", 3)] …` printed
  `1|p` for `p|3` on the interpreter, silently, and `--native` did not compile it; a plain
  `for a` after a destructure was refused as shadowing a local.  **Fix.**  Each binder takes
  `loop_binding` + `create_loop_var` and is marked `served_as_loop_var`, as the loop variable is.
  Guard `tests/scripts/a-sibling-loop-destructure-is-its-own-binding.loft`.

* **D-iter-13** *(opened 2026-10-06, CLOSED 2026-10-06; loft#1894)* — `(I-Comp)`: a comprehension
  defines its header as a `for` loop's, but `[for (a, b) in v { … }]` was refused (*"Expect
  variable after for"*).  **Fix.**  The comprehension parses the name list and binds it through
  the loop statement's own code (`parse_destructure_names`, `destructure_binders`), one home for
  both.  Guard `tests/scripts/a-comprehension-destructures-its-element.loft`.
* **D-iter-14** *(opened 2026-10-06, CLOSED 2026-10-06)* — `(I-For)` with a filter:
  `for (a, b) in v if a > 1 { … }` unpacked the element at the head of the BODY, after the filter
  had been tested, so the filter read binders that held nothing yet — the interpreter skipped
  every element in silence (`""` for `y2zz3`) and `--native` did not compile.  The binders were
  also created after the filter was parsed.  **Fix.**  They are created before the filter, and
  the unpack is a step of the loop ahead of the filter test (`destructure_into_filter`,
  `push_filter_step`) — where the loop variable is assigned, so the body owns the binders as it
  owns the loop variable.  A first version ran the unpack inside a block in the filter, and the
  scope pass freed the text binder at that block's end.  Guard
  `tests/scripts/a-filtered-destructure-reads-the-current-element.loft`.

* **D-iter-15** *(opened 2026-11-01, CLOSED 2026-11-01; loft#2335)* — `(I-Comp)` /
  `(E-Asgn-Compound)` for a LITERAL: a part that read its destination through a CALL lost what the
  destination held.  Handed a place prefix (`tp(v, 0)` for the destination `v.vars[0].td`), the
  callee read the destination after the build had cleared it — no read test saw a prefix, and no
  snapshot rename can redirect a read made inside the callee; with the read inside an argument
  (`wd(o.td[0] ?? TU, …)`), the snapshot was taken but released before the call read the view its
  argument was lifted into.  Silent on both backends, on released builds.  **Fix.**  A
  user-function argument whose place is a strict prefix of the destination's counts as a read,
  and `snapshot_read_destination` STAGES — evaluates the part into a temp before the build, in
  source order — a record element's part that is a call naming the destination, and any part read
  through a prefix, whether or not the callee may write the destination.  A struct-enum element is
  a record here as a struct is.  Guard
  `loft-suite rules/iteration/I-Comp/2335-a-literal-whose-item-reads-its-destination-through-a-call-reads-what-it-held.loft`.

* **D-iter-16** *(opened 2026-11-03, CLOSED 2026-11-03; loft#2397)* — `(I-Comp)` /
  `(E-Asgn-Compound)` over the PLACE, not the spelling: a literal or comprehension assigned to a
  FIELD read the field under another name AFTER the field's clear.  Two names were missed: a local
  that views the destination — a `for` element over its container
  (`for v in f.vars { f.vars[v#index].tp = [v.tp[0] + 1] }`), a projection (`w = f.vars[0]`,
  `t = f.vars[0].tp`), a `&` link — and the destination's root through an index that may be the
  same element (`f.vars[j].tp`, `f.vars[i * 1].tp` for `f.vars[i].tp`).  The read test compared
  places for equality, and a rename onto a snapshot cannot redirect either name, since neither
  says at compile time which record it reads.  `[null]`, `TB`, `[]` and a grown `+=` length on
  both backends, silently, on released builds.  **Fix.**
  `Parser::reads_destination_by_another_name` asks both questions (a local whose deps reach the
  destination's root or what the root views; an element step not provably different); a scalar
  or text element's parts are evaluated into temps before the clear, a record element's literal
  is built into a buffer of its own that the field's assignment delivers, and a comprehension
  takes its own buffer.  Guard
  the loft-suite cell `rules/ownership/O-Detach/2397-a-literal-reads-its-field-under-another-name.loft`.

* **D-iter-17** *(opened 2026-11-19, CLOSED 2026-11-19; loft#2579)* — `(I-Comp)` / `(E-Once)`:
  a comprehension over a `sorted` or an `index` source reduced the source once per step, and a
  loop inside a format string held no source at all; the `for` statement over the same source
  reduced it once (loft#2573).  **Fix.**  One home, `hold_loop_source`, used by the `for`
  statement, the comprehension and the format loop.  Guard
  `loft-suite rules/iteration/I-For/2579-a-comprehension-and-a-format-loop-evaluate-their-source-once.loft`.
* **D-iter-18** *(opened 2026-11-27, CLOSED 2026-11-27; loft#2658)* — `(I-Map)` / `(I-Filter)` /
  `(I-Reduce)`: the three were parsed on their own and refused every source but a vector — a
  `hash`, `sorted`, `index` or generator with *"first argument must be a vector"*, its method
  spelling with *"Unknown field"*, a short lambda first with *"Cannot infer type for lambda
  parameter"* — where each rule's loop takes them all.  **Fix.**  One predicate names the sources
  (`combinator_source_elem`: every `for` source but a text, which the note above keeps a
  comprehension source); the lambda hint, the three source checks and the method spelling read
  it; a keyed source is walked through `keyed_snapshot`, as the `for` and the comprehension walk
  it; `reduce` calls a function value itself where no declaration takes the source.  Guards
  `loft-suite rules/iteration/I-Map/2658-map-filter-reduce-take-every-source-a-for-walks.loft` and
  `2658b-a-text-is-not-a-combinator-source.loft`.
* **D-iter-19** *(opened 2026-11-27, CLOSED 2026-11-29; loft#2658, loft#2712)* — `(I-Reduce)`:
  over a non-vector source (`hash`, `sorted`, `index`, `iterator<T>`), `Parser::parse_reduce`
  refused a non-`text` heap accumulator (`vector`, `struct`, struct-`enum`, keyed collection)
  because `reduce<T, U>` in `default/01_code.loft` is declared over `vector<T>`.  **Fix.**
  `Parser::parse_reduce` seeds `reduce_acc` in its own store (`vector_db` + `OpAppendVector` /
  `OpReplaceVector` for vectors, `Set(acc, Null)` + `OpReplaceKeyed` for keyed collections, and
  `bind_lowering` for records) and calls the fold through `reduce_fn` (`CallRef`), so the scope
  pass lifts and frees per-step heap results across every source.  Guard
  `loft-suite rules/iteration/I-Reduce/2712-non-vector-reduce-folds-into-heap-accumulators.loft`.
