# P2-R1 — a bind copies; `&` links

The owner's ruling (2026-12-03, [p2-recursive-types.md § The owner's ruling on finding
4](p2-recursive-types.md#the-owners-ruling-on-finding-4-and-what-it-reaches-2026-12-03)): **a
bind semantically COPIES; the compiler optimises the copy away where it cannot be observed.
`&` is the link.**  It lands together with P2-L1, the lint that reports a copy written and
dropped (owner, 2026-12-03): neither goes to the merger without the other.

## The invariant

**A binding made by `=` holds the source's value AT THE BIND.**  Nothing written after it —
through the binding, or into the source place by any route — is seen by the other side.  The
view stays as the implementation exactly where no such write exists while the binding is live.

The forms it covers: a plain bind of a projection (`c = o.inner`, `e = v[i]`, `a = vv[0]`,
`c = o.inner.deep`, `c = b.xs` off a loop variable) and of a place return (`e = first(s)`).
Not covered, because they are not binds: a loop variable, a match capture, a parameter, a
closure's capture.

## The one site

`ViewWalk` (`src/scopes/view_walk.rs`) already decides when a view becomes a copy:
`collect_views_to_materialise` answers the views a disturbance (`(B-Disturb)`) reaches while
they are live, and `scan_set` strips the deps (a record) or refills a buffer (a collection) for
each.  The rule adds two events to that one answer, and nothing beside it:

| Cause | When | Today |
|---|---|---|
| `WrittenThrough` | a write reaches the binding — a field or element write rooted at it, a callee that writes that parameter, a `&` argument, a call through a function value, a native (`use_analysis::written_through_locals`, which counts what it cannot see into as a write) | the write lands in the source |
| `Written` | the place the binding names, or a place inside it, is written by another route while the binding is live, and the binding is used after — a field set, a record copied in, a growth or removal, in this frame (`track_write_backs`' `written`) or by a callee writing a parameter rooted at the container | the binding re-reads the new value |

The advice `view-copied` is told of nothing: a copy is now what the bind means.

## Failure paths

1. **A write into the place the walk does not see** — through another parameter that shares the
   store (`param_aliases`), a link, a closure, a callee.  The binding then reads the new value:
   silent.  The walk errs toward WRITTEN for every call it cannot read; the matrix cells r07 and
   r09 hold the callee and the link.
2. **A write through the binding the walk does not see** — the binding handed to a callee, a
   lambda, a `&`.  `written_through_locals` errs toward written (r08).
3. **A member that cannot be copied** (a droppable without `OpCopy`, a generator handle):
   `(H-View-Drop)` refuses a disturbance of its container while such a view is used; the two
   new events are refused the same way, and `&` is the spelling.
4. **The cost** — a copy in a hot loop.  A view only READ, whose source nothing writes while it
   is live, stays a view (r17); the copy of a collection reuses one buffer per site.
5. **A loop variable or capture caught by the new events** — `(I-Item)` and `(P-Cap-View)` are
   restated to stand without `(B-View)`, and the walk leaves them out: a loop variable by
   `was_loop_var`, a pattern capture by `Function::pattern_captures`, which every capture
   binder marks (r18, r40, r41).

## The write-back elision

The migration's own spelling where `&` cannot be written (`x[i]!`, `x[i]?`, a downcast) is copy,
change, write back: `e = ents[i]?; e.energy += 1; …; ents[i] = e`.  The `WrittenThrough` event
copies `e` at its bind, and the write-back copies it home: two record copies per turn, measured
at 2.1x on bench/16's `entity_tick` (`--ship`, best of six: 5.27 ms against 2.49 ms).  The copy
is spared — the binding stays the view it was before the rule — where the view and the copy
give every read the same value.  The binding is then PENDING from its bind until its
write-back, and these keep the copy:

1. **No write-back on some path.**  The write-back `P = x` must be a statement of the bind's own
   block, into the bind's own source place.  An exit between them (a `return`, a `break` or
   `continue` that leaves the block, the block's end, a rebind of `x`) loses the writes under
   the copy and keeps them under the view.
2. **Another place.**  `ents[j] = e`, or `ents[i] = e` after `i` changed: the write-back must
   name the bind's place by the same expression, none of whose variables is assigned while
   pending.
3. **Another route reads a field `x` wrote.**  Under the view it reads the new value, under the
   copy the old one.  Read field by field: a field read off an element of the container
   (`o.q` of `for o in ents`) compares its offset with the offsets written through `x` so far;
   the container's length and a projection bound to a view read no field; anything else that
   reads the container (handed to a callee, copied whole) reads every field.
4. **Another route writes the place.**  The write-back would undo it under the copy and keep it
   under the view.  The walk's `Written` event already takes the copy: the write-back is a use
   of `x` after the write.
5. **A write through `x` after its write-back** reaches the container only under the view.

A write through `x` that is not a scalar field set (a nested field, a callee given `x`, a
growth) counts as every field written.  `LOFT_NO_WRITE_BACK_VIEW=1` keeps every copy.

## The matrix

`probes/p2-r1-bind-copies/` — one program per shape, the EXPECT the copy rule's answer, run with
`probes/p2-recursive/run_probes.sh` on interp, native and ship.

| Cell | Shape | Before the rule |
|---|---|---|
| r01 / r05 / r10b / r11 | a field, element, nested or vector-of-vectors view written through | the write reached the source (`9 9`) |
| r02 / r06 / r10 / r12 / r26 | the source written (field, element, nested, inner vector, whole slot) | the binding re-read it |
| r03 / r04 | the three-line swap of fields / elements | `2 2` — no swap |
| r07 / r08 / r09 | a callee writes the source / the binding; a link writes the source | the write crossed |
| r13 / r14 | a nested vector appended to; a vector field off a loop variable written | the write crossed |
| r15 | a place return bound plainly | a view (`9 9`) |
| r21 / r22 / r24 | a bind in a loop with the source written; a conditional write; a nullable child | crossed |
| r17 / r18 / r20 / r23 / r25 | controls: read-only, loop variable, `&` projection, written back, put in a literal | pass |

## What it reaches

Every corpus site whose meaning changes is a `WrittenThrough` or `Written` materialisation, so
`LOFT_TRACE_DISTURB=1` over the corpora lists them (`[copy-bind]` names each written-through bind
and its line); each is read, and one that meant the alias is spelled `&`.  Measured on 44281d71f0
(`loft check` of every `selfhost/` entry program, a fresh `XDG_CACHE_HOME` each):

| Corpus | Binds the rule copies | Of which written through | Answers that changed |
|---|---:|---:|---|
| `selfhost/` | 224 | 154 | not measured — the try-gate's bundle is too large from this branch |
| `tests/scripts` | 143 | — | 25 of the 47 programs that hold one |

Of the written-through binds in `selfhost/`, 40 are bound from a `match` arm and 36 from a
`!`-discharged element, and neither can be spelled `&` today (`&` is refused inside an arm and
on `x[i]!`).  The two read so far meant the copy, or were not written at all: `bl = block[0]!;
bl.name = …; items += [NdBlock { block: [bl] }]` builds a new block from the value, and
`bl = match c { NdBlock { block } => block[0], … }` is counted written only because `bl.operators`
is handed to a callee the walk cannot read.  So no site gets `&` by rule.

## Found while migrating

The corpus sites are read one by one; each that meant the alias is spelled `&`, and each that
cannot be is rewritten to copy, change and write back.

| Finding | State | Cell |
|---|---|---|
| A name bound in two scopes is two variables after the scan's split (`Scopes::split_variable`); a disturbance reaches only the split that reads its container, and the walk kept ONE cause per name, so a later split over another container stayed a view its own write went through | fixed: a copy-rule event reaches every split and outranks a disturbance in `record_cause` | r27, r28 |
| One name bound plain in one scope and `&` in another kept ONE parser variable (no split across loops, loft#1145) and the `&` mark on it: a plain bind after a `&` one wrote through the ended link (`50 101` for `50 51`, both backends, silent); a `&` after a plain one made the plain bind a copy into an unbound variable (the store checker's `store-out-of-scope`, an interpreter panic) | fixed: a bind after its name's binding ended whose link-ness differs is a new binding (`rebind_after_block`), across loops too | r29–r32, r60–r64; suite `B-Scope/a-link-and-a-plain-bind-of-one-name-in-ended-scopes-are-two-bindings` |
| `&` cannot name a downcast (`x = &v[i] as Block`), beside `x[i]!` and a `match` capture | `lib/code.loft`'s four emitter sites copy, change and write back | `1340-the-emitter-records-where-each-block-opens` |
| A captured local of mixed ownership (an owner witness: minted, then rebound to a projection) and written: the interpreter's rebind keeps the projection an alias (`ReArm::ElementCopy` is barred for a witnessed local) and answers the view rule's `909 9`, native copies and releases nothing (2 stores), and over a frame-owned record the interpreter frees the store twice; the store checker reports RED on each | fixed: a capture the walk materialised is witnessed (`scopes::witness`), and its projection binds copy on both backends (`Function::copies_captured_projection`, kept through the IR cache); the checker reports each fault with the witness switched off | r33–r38, r47–r53 (r34, r39 the controls); suite `L-CapHeap/a-projection-bound-into-a-captured-local-is-a-copy-the-frame-releases-once` |
| A write INSIDE a closure (`fn() { x.v = 9; … }`) does not count as a write through the captured bind, so `x = base.inner` stays a view and the closure's write reaches `base` on both backends; the checker has nothing to see | fixed: `use_analysis::closure_written_captures` adds what a closure built in the body writes through — directly, through a callee, through a nested lambda — matched by the record offset the build fills | r37, r54–r59 (r55 the control); suite `L-CapWrite/a-closure-that-writes-its-capture-writes-the-copy-its-bind-made`; `O-Complete/a-closure-over-a-joined-local-reads-the-store-its-run-chose` asserts the view rule and is migrated with the suite |
| A `??` chain whose arm is a member with a drop hook (`x: H = s.h ?? b; x.id = 7`) is refused (`copy-of-droppable`): the bind must copy, the member cannot be copied, and `&` cannot spell `??` | as designed (failure path 3); the `(H-Move)` cells move their write before the bind | suite `H-Move/1617`, `1623`, `1628`, `2004` |
| A match capture written through was copied: a slice capture keeps the author's name, so the walk's naming test let it in | fixed: every capture binder marks `Function::pattern_captures`, which the walk leaves out | r40, r41; suite `P-Cap`, `P-Cap-View` |
| A removal recorded after a copy-rule event replaced it, so a bind that copies by the rule drew `view-copied` advice | fixed in `record_cause`: a confirmed copy-rule cause is never replaced | `164-callee-disturb` c16 |
| A callee's write shook before the reads its arguments complete (loft#2349's order), copying a view read only into a literal argument | fixed: `shake_written_by_calls` runs with the other callee shakes | `callee_disturb.rs` g_plain |
| A callee writing the bound element through a `&vector` parameter reached the plain bind (`99 99` for `1 99`, both backends): `arg_root` did not read the link's spelling at a call, `Insert([Set(t, sc.els), OpCreateStack(t)])` | fixed | r43 (r44–r46 controls) |
| With a callee's write a copy-rule event, no plain-bind cell of `164-callee-disturb` moved under `LOFT_NO_CALLEE_DISTURB` | the guard's k cells repeat its disturbances under a capture; six move, as the receipt says | `164-callee-disturb` k2–k16 |
| The answer-changed sweep misses a site whose change does not reach stdout (a store image's size) or that the copy makes vacuous (a twin's write that reaches nothing) | `LOFT_NO_COPY_RULE` and `LOFT_TRACE_COPY_VERDICT` (BOTH_BACKEND_SWITCHES.md): every `observed` site is read | `store_persist_size_710`, `a-transient-twin-…` |
| A plain projection bind handed to a `&` parameter that is given a whole value leaked one store on both backends: the bind is materialised, but loft#2145's snapshot (`view_rebind_locals`) still took it for a view, so the copy the write-back displaced was released by nothing | fixed: a materialised local is left out of the snapshot (`scopes::phase`) | suite `B-Ref-Write/2145-a-write-back-releases-only-what-the-binding-owned` |
| A plain bind of a member with a drop hook, written through or read after its place is written, was COPIED and the hook ran twice on both backends (`D1 D1`): the refusal's walk did not run the copy rule's events | fixed: `(H-View-Drop)`'s refusal runs the walk a second time with the copy rule's set (`view_walk::copy_rule_locals`, the one set the materialise asks too) for the views no disturbance ended | suite `H-View-Drop/a-plain-bind-of-a-droppable-whose-copy-is-observed-is-refused` |
| A local bound from a value branch (`x = if c { o.a } else { … }`, and a nullable field read, which lowers to a branch on its tag), materialised and then rebound, freed a store twice on both backends: the copy is taken into the arm's temp, which releases it, while the local was treated as owning it — its rebind released the displaced store, or the exit released the rebind's | fixed: such a local is witnessed (`scopes::witness`), and the materialise strip keeps a witnessed value-branch local's never-free mark (`Scopes::scan_set`); the checker reads CAUGHT with `LOFT_NO_BRANCH_COPY_WITNESS=1` | suite `B-Copy/a-value-branch-bind-rebound-releases-each-store-once`, `L-Null-Which/1367` |
| A local the copy rule copies and then rebinds to a stored reference read (`s: Node? = a; s.value = 11; s = a.next`) freed the record it borrowed on both backends (interpreter: a use after free; native: a double free): a materialised local was left out of the owner witness as if every bind copied, but a call answering a borrow reaches the local uncopied | fixed: such a local is witnessed, and a witnessed local keeps its never-free mark unless captured outside a value branch; the checker reads CAUGHT with `LOFT_NO_UNCOPIED_BIND_WITNESS=1` | suite `O-Witness/1336` |
| A callee writing the local a `??` argument chose (`w = b.inner; set(find(false) ?? w)`) did not count as a write through `w`, so it stayed a view and the write reached `b` (`9 9` for `9 40`, both backends, silent): the argument's root reader stopped at the `??`'s block | fixed: `use_analysis::arg_roots` names every arm of a value branch and a block's tail, a temporary the block binds read as its value; the callee summaries read it too | suite `F-ParamHeap/…releases-it` `local copy`, `local link` |
| A record `&` link handed to a `&` parameter that the callee gives a whole value (`q = &b2.t; put(q)`, `put(c: &S) { c = mk(7) }`) re-pointed the link and left its source unwritten (`7 2` for `7 7`, both backends, silent; on `main` too): the callee writes the new record into the link's slot, which for an owner is the write-back and for a link is a re-point `(B-Ref-Write)` forbids | fixed: the call site copies the record into the place the link's snapshot names and points the link back (`scopes::args`, `LOFT_NO_LINK_ARG_WRITE_BACK`) | suite `B-Ref-Write/a-whole-value-written-through-a-link-parameter-lands-in-the-source` |
| A `&` bind of a live binding bound plain (`x = y; if !c { x = &o.inner }`, `x = In{…}; x = &base.inner`, a keyed and a nullable form) read null, the wrong record, or panicked in the store allocator, on both backends (on `main` too): one binding cannot be both a copy and a link | refused (`link-of-a-copy`, `(B-Ref-Alias)`); a bind after the binding's block ended stays a new binding | suite `B-Ref-Alias/a-link-bind-of-a-binding-that-holds-a-copy-refused` |
| The lost-write lint still reads a plain bind as a view: it blames the base (`th_es`) where the copy (`e`) is dropped, and misses a written `!` projection | fixed: the lints ask `Function::holds_a_copy` — the parser's `copy_bound` or the scope pass's materialise — at all five sites, and a materialised projection bind leaves its source's group | `1864-…`, `a-field-written-into-a-copy-…`, `dead_code_lint.rs` s4a |
| The lost-write lint missed a copy written by a CALL (`q = out.do_quads; box_add(q, …)`: hex_draw's stair and ladder lost every face, silent): a call argument counted as a read only, a `for` header's `break` counted as a read of every copy, the next pass of a loop that only writes the copy counted as an observer, and a call's fresh answer (`g = balustrade_quads(q, …)`) joined the copy's group | fixed in the path walk: `call_writes`, `writes_only_the_copy` (over `pure_reuse::effect_confined`), `jump_live`, `answers_apart`.  A call in a loop that writes the copy and answers a value kept elsewhere (the stair's guards) reads the copy only to write it when its answer keeps nothing of the copy (`answer_apart_from`, over `spread_taint`); a closure called for an argument passes when nothing that built it reached the copy, and `effect_confined` follows a callee's own confined closures and its frees of its own stores.  Still missed: a write before a statement that holds a loop of its own (the stair's steps before its slab's `[for v in …]`) — the walk counts that statement a read | `a-copy-written-by-a-call-and-dropped-is-a-lost-write`, `dead_code_lint.rs` |
| `view-copied` cannot fire under the copy rule: every copy it reported is a copy-rule event, which outranks a disturbance and is never replaced by one, so the advice is unreachable and `tests/e1_code_set.rs`'s pin of it (render, fix, door) is red | kept, not retired: the code stays reserved and is said under `LOFT_NO_COPY_RULE=1`, the switch that keeps the view model; `view-written-back` is the same (its save-and-restore restores under the copy rule).  DIAGNOSTICS.md says so for both | `e1_code_set`, `view_written_back_lint`, `arc_e_program_cache` (each pins the code under the switch) |
| The `@catches` sweep: a cure the copy rule doubles moves nothing alone (six `LOFT_NO_CALLEE_DISTURB` cells, `LOFT_NO_UNRESOLVED_PASS1_VIEW`, `LOFT_NO_TRANSITIVE_VIEW_READ`, `LOFT_NO_OWNER_WITNESS` in 2319), and a written mixed local owns all its stores, so the keyed `O-Witness` cells' cases no longer needed the witness | the doubled cures read `A+LOFT_NO_COPY_RULE`; the keyed cells gained two read-only mixes the witness alone releases (2 and 6 stores leak without it, both backends) | suite `O-Witness/a-mixed-local-viewing-*` |
| Three `@catches` lines move nothing on `main` either, so not by R1 | `LOFT_NO_RET_SRC_OWNS` is doubled by the per-arm return copy and reads `+LOFT_NO_RET_ARM_COPY` (2 `NdIf` leak, both backends); `LOFT_NO_NCR_TEMP_VIEW` and `LOFT_NO_SCALAR_VECTOR_EXEMPT` guard nothing (the census reads a `!` block through the ownership oracle; the bracket frees the answer's source after it either way), so their lines are retired; probing the first found the block-argument leak below | `H-Free/an-early-exit-…`, `H-Free/a-call-frees-…`, `O-Witness/a-discharged-projection-…` |
| A plain block read inline as an argument, its tail a call (`vif({ mk(k) }, mk(1))`, a `return` before the tail, a statement first, a nested block), leaked the record the call made, one store per evaluation, on both backends (on `main` too): the argument lift reads a call, a coalesce and a discharge block, never a plain block | fixed: the lift reads a plain block's tail by the same question (`scopes::inline_returns`, `LOFT_NO_BLOCK_TAIL_LIFT`); the checker reads CAUGHT with the switch; the slot matrix reaches it with the filler `sm-block-call` (the `ca-sm-*` slots leak with the switch) | suite `H-Free/a-block-read-inline-as-an-argument-frees-the-record-its-tail-made` |
| A value read before a call changed with the place it came from, where the called function wrote that place under a name of its own: a link, a loop variable, a capture, a closure that holds a link, a `&` parameter (176 of 429 programs, both backends, silent) | fixed: the summary of what a function writes names the parameter behind each name (`use_analysis::NamedParams`), `lent_answer::reads_parameter` counts a `&` parameter as written, and `frame_writes` follows the reader's own links and closures | suite `B-Copy/3636-…`; [probes/writes-through-a-name/](probes/writes-through-a-name/) writes and runs the 796 crossings |

## Owed with it

- `freeze:broken` on the PR that carries it (the rule text, @C181 and the CHANGELOG entry are
  written).
- P2-L1, in the same delivery.
