<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# formal/closures-history.md — the deviation register for [closures.md](closures.md)

> **The rules are next door.**  [closures.md](closures.md) states what must always be true of the
> language; this file is its TIMELINE — every place the code was measured not to do it, when,
> what it cost, and what closed it.  The two are apart because a contract a reader has to skim
> past its own history stops being a contract they can skim.  The rules doc carries the CURRENT
> state (how many are open, and which); everything below is the record behind it.

OPEN: **0**.  This header read **2** until 2026-09-07, naming `D-clo-7` and `D-clo-14`; both
CLOSED on 2026-09-03 and the count was not carried here (the entries themselves say so, and
[ROADMAP.md](ROADMAP.md) has read 0 since).  `D-clo-23` below was opened and closed the same
day it was found.

### D-clo-23 — OPENED AND CLOSED (2026-09-07, loft#1409): `(L-CapWrite)` held at two integer widths, not at every one

`(L-CapWrite)` shares a captured scalar in the WRITE direction, and it is stated over "a
scalar" — no width in it, exactly as it carries no nullability (which is what loft#1408
restored one axis over).  A mutated scalar capture is boxed into a `__cell_<T>` record to give
the write somewhere both sides can reach, and the namer had templates for the two canonical
8-byte integers only.  Every other width returned `None`, the synthesis pass skipped it, and
the capture kept an un-boxed stack slot — which carries a DIRECT call's write and nothing
else.  So `f(0)` wrote through and `call_it(f, 0)` dropped the write, silently, on both
backends.

**The filed scope was the `forced_size` aliases and it was too narrow.**  The namer keyed on
storage WIDTH, so a bounds-only narrow type — `integer limit(0, 100)`, no `size()` anywhere —
fell in the same hole.  `boolean`, `character`, `single`, `float`, `text` and a plain enum were
never affected: each owns its storage on its own def, and it is the `integer` def, shared by
every width, that could not carry one.

The cure is width templates, and the rules chose it rather than the alternative the issue
offered.  A blanket REFUSAL was inadmissible — `(L-CapWrite)` says the write lands, so refusing
it is a second deviation, and it would have broken the direct-call spelling that was already
correct.  What the fix must not do is widen the capture on the way into its box, which is now
written down as `(L-CapBox)`: a cell is deduped by NAME, so two captures share storage exactly
when they share a name, and naming a narrow cell after its alias would have given
`integer limit(0, 100) size(1)` and `u8` one cell and silently widened the first one's declared
range to the second's.  The stem therefore carries the whole storage identity — width, bounds
and the null-flag — and the NAME is derived from the value type rather than restated beside it,
because those two had to agree and were two independent matches.

⚠ **Two things the cure exposed, both older than it.**  A cell's `value` attribute was flagged
nullable while its TYPE was dense — `add_attribute` marks every attribute nullable — and the
disagreement is invisible at 8 bytes and decisive at every narrow one: the width is read from
the type in one place and from the sentinel-reserving flag in another.  And the native
generator resolved a field's width from the attribute's ALIAS only, where the interpreter had
carried a second rung — the width the TYPE itself holds — since @PLN114 added it for
`__tuple<…>`'s synthesized fields.  A field built from a Type alone has no alias, so the two
backends registered one field two ways (`byte<0,true>` against `short<0,true>`, one byte
against two) and every type id past it was renamed (loft#739).  The generator's own comment
claimed it mirrored the interpreter exactly; it had been left behind by one rung.  Both are
fixed here, and the guard runs under `LOFT_STRICT_SCHEMA_IDS`.

**D-clo-18 left the register on 2026-09-03 without being fixed**, which is why the count fell to
2 with no code change: a `&` scalar parameter written from inside a closure is permanently
REFUSED, so per [ROADMAP.md](ROADMAP.md) it is a decided edge
([DESIGN_DECISIONS @C115](../DESIGN_DECISIONS.md)) rather than distance from the spec. Its record,
and `D-clo-20`'s, are below.

⚠ **A rebind is not a mutation, and a capture is the one place the code could not tell them
apart (D-clo-20, loft#1281, closed 2026-09-02).** `(L-CapHeap)` shares a captured heap value
so a mutation-through is visible both ways; `(F-ParamRebind)` makes a whole-value REPLACE of
a heap parameter local to the callee. Written inside a closure, the replace took the
mutation's route: the closure record holds a COPY of the parameter's DbRef, the rebind
lowered to a clear plus a refill of the store that copy names, and `(F-ParamHeap)` makes that
store the CALLER's. So `fn f(p: vector<integer>) { g = fn() { p = [7,7]; }; g(); }` replaced
the caller's collection, on both backends, silently — every heap kind and every right-hand
side.

The cure is a refusal, and the measurement is why. Repointing the capture slot — the obvious
fix, and the one the keyed kinds appear to model — does not work HERE, because the callee
reads its own slot directly (`t_6vector_len(p(0))`, not a read through the closure record).
Two readers, one binding: a repoint moves the wrong answer from the caller to the callee
rather than removing it. Making it mean what it says needs the binding reachable from inside
the closure plus a write-back, which is precisely what `D-clo-18` (now a decided edge,
[DESIGN_DECISIONS @C115](../DESIGN_DECISIONS.md)) records as unavailable for the `&`-scalar shape — the cell machinery that gives a mutated captured SCALAR that channel
cannot serve a heap value, because reads in the enclosing body would then see the cell while
the caller still sees its own slot. Same wall, one rule over, so the same answer.

Worth keeping for the next reader: the emitter was already building the fresh backing the
correct lowering would need (`__vdb_1`, `var__vec_1`), writing its length, pre-allocating it —
and then appending into the shared store instead and abandoning it. It does not leak (the
wrapper is freed at lambda exit), so it was wasted work rather than a second defect, but it
means the missing piece was never the allocation.

⚠ **Three entries had ONE cure between them, and it was not another ownership predicate.**
Each was a call site that allocated a return buffer and could not say whether what came back
IS that buffer: D-clo-13 across the two arms of a `??`, D-clo-12 across the frame a
forwarding function puts in the way, and loft#1183 across two assignments to one local. Every
static reading is right for one case and wrong for the other, which is what says the question
is not statically answerable at all — so the answer is not to answer it. **The store is owned
by the frame that HOLDS it, and ownership travels with the return value:** `fn_return` hands
the delivered buffer up one frame instead of forgetting it, and the caller's own return
releases it. BOTH backends do that now — the interpreter through `release_fnref_bufs`, and
`--native` through `codegen_runtime::FnRefBufGuard`, which reads the frame's declared return
type where the interpreter reads the store that came back (loft#1183, closed).

⚠ **That closed ONE of the three, and the difference named what the other two were about.**
The hand-up answers for a store the CALL SITE allocated; D-clo-12 and D-clo-13 hand back a
store the call site never made — the closure's capture, or the callee's own mint — and give it
to a caller whose type reads it as owned. D-clo-13 is now closed too, by the same
owner-by-possession rule reaching one step further: the callee already computes, at run time
and in one place, that the store it is handing back is the store it minted, and
`OpFreeRefOrHandUp` attaches an owner there (loft#1186). D-clo-12 remains, and its distance is
exactly the frame in the way: a forwarding function's return type is computed once for every
caller, so no per-argument fact reaches it. @PLN150. Measured repairs that do NOT work are
recorded on each issue.
D-clo-11 — a captured STRUCT taken by the caller's bind — D-clo-10 — a captured collection
taken the same way — D-clo-9 — a captured record FREED by a caller that lifted a fn-ref tail
— and D-clo-8 — a captured `vector<(…)>` unpacked rather than shared — were opened and closed
on 2026-08-29, 2026-08-29, 2026-08-29 and 2026-08-28. Closed: both
lambda forms capture identically (D-clo-1), the
stored-short-lambda combinator crash is now a clean diagnostic (D-clo-2) — both closed
2026-07-04 —
`L-Escape`'s *storage* half is complete (D-clo-3, opened and closed 2026-08-22), a lambda
now carries one text work buffer however many promotions ask for one (D-clo-4), a
combinator's inline callback is handed the buffer its ABI expects (D-clo-5), and a fn-ref
call carries every text buffer its target declares (D-clo-6) — all three opened and closed
2026-08-27.

⚠ This zero is only as strong as the axes the corpus below varies, and it has now been
re-measured TWICE and broken both times. D-clo-3 found the *first-Set vs re-Set* axis;
D-clo-4 found the axis inside the BODY — every `L-Apply` cell returned through a single
delivery, so nothing varied *how many* promotions the body asks for. The axes now varied
are destination (local, struct field, vector element, tuple member, return) ×
first-Set/re-Set × source (bare name, non-capturing lambda, capturing lambda, local, call,
`if`/`match` arm) × host (named local, `&` parameter, vector element, field chain) ×
**buffer count asked for by the body (one, two)**. Two that remain HELD FIXED, and are
therefore where a next re-measurement should look: the number of DISTINCT capturing
lambdas per attribute (one, by a shipped rule), and the nesting of the holder itself (a
struct that holds a capturing closure cannot go in a collection at all, by #318).

A THIRD axis was held fixed and is now varied: WHERE the lambda is applied. Every
`L-Apply` cell called the closure directly, and a combinator lowers its own call — so a
capturing lambda passed INLINE to `map` and returning text faulted on `--interpret` while
`--native` ran it. That is D-clo-5, closed the same day.

> **The re-measurement, and what the corpus was holding fixed (2026-08-22).** The
> Conformance section below verifies `L-Escape` at three destinations — a local, a struct
> field, and a return — and every one of them writes into a place being **initialised**.
> The axis it never varied is therefore not the container at all but *first-Set vs re-Set*,
> and on that axis a live crash was sitting under the zero: a fn-ref written by a
> NON-CAPTURING source (a bare name, or a lambda capturing nothing) lowers to the 8-byte
> d_nr while the slot is the 20-byte pair, and only the initialising paths topped it up.
> `g = inc` on a live `g` panicked `fn_call_ref: fn_var=16 < 20` on `--interpret` while
> `--native` ran the same program — a backend SPLIT, so neither backend alone could see it
> — and `t.0 = inc` panicked on one backend and handed the user a raw rustc E0308 on the
> other. Fixed at the three destination-aware sites (`set_var`, the `TuplePut` arms of both
> backends, and the native reachability walk), guarded by
> `tests/scripts/fn-ref-reassignment-tops-up-the-pair.loft`, which was confirmed to fail on
> a pristine tree on both backends.
>
> The rest of the destination sweep came back clean and is recorded here so it is not
> re-run: vector element (literal and `+= [f]`), keyed-collection value, struct-enum
> variant payload read per-variant, nested struct-in-vector, and an un-inferrable stored
> short lambda through `map`/`any`/`all`/`sort_by`/`filter` (D-clo-2's fix named
> `parse_map` alone, but the diagnostic fires at the LAMBDA, so it was never the
> single-site risk it looked like).

> **D-clo-22 — OPENED AND CLOSED (2026-09-04, loft#1353): a nullable record answered by a
> FN-REF and reassigned, or chosen by an `if`, kept the raw pointer on the interpreter.**  The
> reassign copy the interpreter emits for a borrowed-view call result asks
> `use_analysis::callee_of` which function a fn-ref call reaches, and that resolver declined
> every fn-ref whose return is `τ?`, because admitting the nullable spelling had been measured
> as a use-after-free — on `1114-a-nullable-heap-capture-…`'s `fn(p2_n) -> P2s? { p2_st }`, a
> lambda returning a CAPTURED store, which no caller variable names and the argument bracket
> (`protectable_ref_args`) cannot protect.  So `j = if c { hr(b2) } else { d }` with `hr =
> fn(q: Bag) -> P? { … q.rec … }` aliased `b2.rec` on the interpreter while `--native`, whose
> arm has no such exception, copied — against `(B-Copy)` and `(O-NoDiverge)`.  Closed by
> telling the two returns apart: a return that borrows a visible ARGUMENT is admitted (the
> bracket protects it, and the copy is what the rules ask); one whose return dep names no
> visible parameter — the closure record — is still declined (`fnref_return_borrows_closure`).
> Guard `tests/scripts/1353-…loft` (the join, a reassigned nullable local, the plain and the
> captured-store controls, which the 1114 guard pins as well), falsified at `1bb5e1b8` on
> `--interpret`, native inert by construction.  The named twin is loft#1346
> (ownership-history D-own-29).
>
> **D-clo-21 — OPENED AND CLOSED (2026-09-04, loft#1349): a lambda returning a lifetime tuple
> handed its vector element up as a view of the argument's field.**  `(F-Ret)` says a returned
> whole heap value is owned, never a view.  A NAMED function declared `-> (vector<integer>,
> text)` takes the lifetime-tuple boxing at its declaration — the return becomes the synthetic
> `__tuple<…>` record and every element is copied out through the return buffer.  A LAMBDA
> declared the same way stored its annotation verbatim, so its tail `(q.items, q.nm)` was
> handed up as the bare tuple the arms yield: the vector element a view of `q.items`, and
> `t = hp(b); b.items[0] = 99` read 99 through `t` on both backends while the named twin
> read the original.  Closed by one helper both lambda forms take at the same point on both
> passes (`Parser::boxed_tuple_return`, the rule the named declaration already applied:
> `has_lifetime_concern` → `tuple_def`).  The boxed lambda then joins with a tuple literal
> exactly as a named function does, which is loft#1350's territory and closed beside it.
> Measured on both backends; the cells are in loft#1350's guard.
>
> **D-clo-18 — RECLASSIFIED as a decided edge (2026-09-03, loft#1276): a `&` SCALAR parameter
> written from inside a closure is REFUSED, and no code change closes it.**
>
> `(L-CapRef)` + `(F-ParamRef)` read together say the write should reach the caller. It does not,
> and the reason is one rule further in: the value lives in the caller's slot and `(L-CapScalar)`
> gives the closure a COPY of it, so there is no shared record for the write to land in. Before
> the refusal existed the program COMPILED and answered quietly wrong —
> `fn bump(p: &integer) { g = fn() { p += 1; }; g(); p = p + 10; }` on `n = 5` answered **15**
> where 16 is correct, the closure's increment dropping through a parameter whose whole purpose
> is the write-back.
>
> Making it mean what it says needs the REF itself in the closure record plus a write-back, and
> the cell machinery — the mechanism that gives a mutated captured LOCAL scalar exactly that
> channel — cannot supply it: reads in the enclosing body would then see the cell while the
> caller still sees its own slot.
>
> **Why it left the register rather than closing.** It was carried as an OPEN deviation for two
> days while the refusal it describes was already permanent, so the count read one higher than
> the distance actually was. [ROADMAP.md](ROADMAP.md) already says what to do with that: a row
> that turns out **spec-may-adjust** leaves `formal/` and becomes a decided edge. It is
> [DESIGN_DECISIONS @C115](../DESIGN_DECISIONS.md), which carries both halves — this one and
> `D-clo-20`, the heap twin below, whose refusal is the same answer one rule over. The rule keeps
> the carve-out in its own text: `(L-CapRef)` now states the refusal and cites @C115 instead of a
> deviation number.
>
> Guard `tests/scripts/1276-reject-a-ref-parameter-a-closure-cannot-write.loft`
> (*"Cannot write to the `&` parameter 'p' from a closure"*), whose read-only cells are the
> control saying that widening the write-walk to credit a lambda's WRITES did not also credit
> its READS.

> **D-clo-20 — OPENED AND CLOSED (2026-09-02, loft#1281), as a REFUSAL: a whole-value rebind of
> a captured heap PARAMETER reached the caller.**
>
> `(F-ParamHeap)` makes a whole-value rebind of a heap parameter local to the callee, and a
> rebind written inside a CLOSURE that captures that parameter reached the CALLER instead:
> `fn repl(p: vector<integer>) { g = fn() { p = [7,7]; }; g(); }` left the caller's `[1,2]` as
> `[7,7]`, on both backends, with nothing reported, while the identical rebind written without
> the closure correctly left it alone. Every heap kind did it — vector, keyed and struct alike —
> and every right-hand side: a literal, a call, another local.
>
> The two rules meet here and the code followed only one. `(L-CapHeap)` is right that the closure
> and the callee body see one collection; what does not follow is that the CALLER does. The
> closure record holds a COPY of the parameter's DbRef, so the rebind lowered to a clear plus a
> refill of the store that copy names — and `(F-ParamHeap)` makes that store the caller's. A
> capture has no route back to the parameter SLOT, which is the binding `(F-ParamRebind)`
> rebinds.
>
> It is REFUSED, which is the call `D-clo-18` makes for the `&`-scalar shape and for the same
> reason: making it mean what it says needs the binding reachable from inside the closure PLUS a
> write-back, and the cell machinery that gives a mutated captured SCALAR exactly that cannot
> serve a heap value. Measured rather than assumed: repointing the capture slot alone does not
> fix it, because the callee reads its own slot directly (`t_6vector_len(p(0))`, not a read
> through the record), so a repoint moves the wrong answer from the caller to the callee instead
> of removing it.
>
> The refusal is narrow, and each exclusion still works: a captured LOCAL (no caller to reach
> past), a `&` parameter (`(L-CapRef)`, where the write-back is the point), a scalar or text
> parameter (the cell machinery), and every mutation-THROUGH — `p += [x]`, `p[i] = v`,
> `p.clear()`, a field write — which `(L-CapHeap)` and `(F-ParamGrow)` require to reach the
> caller.
>
> Reject twin `tests/parse_errors.rs::a_closure_cannot_replace_a_captured_heap_parameter` (all
> three right-hand sides × vector, hash, struct); the shapes it must NOT reach are
> `tests/scripts/1281-a-closure-cannot-replace-a-captured-parameter.loft`, which cannot hold the
> refused spelling because the fixed compiler will not parse it. Both halves are recorded as one
> decided edge, [DESIGN_DECISIONS @C115](../DESIGN_DECISIONS.md).

> **D-clo-19 — OPENED AND CLOSED (2026-09-01, loft#1279): `=` on a captured collection was two
> other operations, decided by the SOURCE of the right-hand side.**
>
> A literal APPENDED (`b = [7,7]` over `[1,2]` read back `[1,2,7,7]`); a variable, a call and
> an empty literal were DROPPED entirely, the statement collapsing to a bare read of its own
> right-hand side — the emitted lambda for `c = src` is one `OpGetDbRef` and no store at all.
> Both backends, no diagnostic.
>
> One cause under both. A captured collection is reached through the closure record's shared
> DbRef, which resolves to `OpGetDbRef` and not to the `OpGetField` a struct field gives.
> @PLN93 taught the APPEND path that difference — `is_captured_dbref` exists for exactly it —
> and the whole-value REPLACE path was never told. So a LITERAL right-hand side still had
> @PLN93's build-into-the-target lowering to run and appended, because nothing had cleared
> first; every other right-hand side had nothing to run at all.
>
> That selector has now been too narrow three times, and the lowering was right each time:
> P261 (a literal into a struct field appended), loft#917 (a `vector<τ>?` field, whose
> `Optional` wrapper it did not match), and this. The cure is the same clear-then-fill in all
> three; only the shape of the destination kept changing.
>
> ⚠ The literal needs the clear BEFORE it and no append after it, because it builds INTO the
> destination — the first version of this fix appended and answered `[]`, having cleared away
> what it had just built. `value_mentions` is what asks that question: an RHS that names its
> own destination is one that constructs in place.
>
> Guard `tests/scripts/1279-a-captured-collection-rebind-replaces.loft`. Its sharp cell is
> `bx.items = [7,7]`: the same rebind reaching the same kind of collection through a captured
> STRUCT was correct throughout, which is what said this was a missing lowering rather than a
> limit of capture. The remaining question — which BINDING a captured rebind names, where a
> captured PARAMETER's rebind still reaches the caller — is D-clo-20 (loft#1281).

> **D-clo-17 — OPENED AND CLOSED (2026-08-30, loft#1202): a captured record ENUM was TAKEN by
> the caller's bind, because no delivery was ever classified for it.** `@FR-L-CapHeap` says a
> captured heap value is SHARED — the caller may read it, never take it — and D-clo-11 made
> that hold for a `Reference`. A record enum is the SECOND spelling of a struct-like heap
> store, and it kept the old behaviour: `r = g(1)` on `g = fn(v: integer) -> Shape { cap }`
> adopted the captured record, the next iteration's rebind released it, and the arena guard
> reported the use-after-free directly while `cap` still named the store.
>
> The cause is one arm above everything the issue had ruled out. `block_result` picks a
> return's DELIVERY from a chain of `else if`s keyed on the type former, and the record arm
> spelled `let Type::Reference(td, ls) = t.base()` by hand. `Type::Enum(td, true, _)` matched
> that arm, the vector arm and the keyed arm alike: **none of them**. With no delivery there
> is no `ref_return`, with no `ref_return` no return dep, and an empty dep list is what
> `Def::returns_borrowed_view` reads as OWNED. That is loft#1140's story one former over —
> *"the five KEYED kinds reached no arm above, so no delivery was classified for them"* — and
> the pass BELOW the arm had been built for both spellings all along (`ref_return` rebuilds
> `Type::Enum(td, true, dep)` on the line after its `Reference` twin), which is why every
> function-shaped repair the issue proposed was looking downstream of a gate that never
> opened. The arm now asks `Type::heap_def_nr`, the one home for *"which record definition
> does this type name"*, so a hand-written pattern cannot drift from it again.
>
> ⚠ **Opening that gate exposed two more sites where the same two spellings had drifted,
> and closing the UAF without them would have traded it for a leak.** Both were found by
> the acceptance corpus rather than by reading, and both are the same shape as the first:
>
> - the **ownership-transition free** (`scopes.rs`, @FR-O-Latest): a local that OWNED a
>   store and is then assigned a VIEW must release what it displaced. Two of the four
>   blocks in that chain paired `Reference` with `Enum(_, true, _)` and two did not — and
>   one of the two was the `owned_refs` TRACKING that licenses the others, so the paired
>   blocks were dead for a record enum as well.
> - the **inline-call lift** (`scopes.rs`): the `Reference` arm lifts when the callee
>   delivers through a `__retbuf`, because the temp is then the caller's own buffer; the
>   record-enum arm beside it asked only `!returns_borrowed_view()`, which a `__retbuf`
>   delivery fails. The two arms are now ONE arm over `heap_def_nr`, with the lifted temp
>   keeping the spelling it arrived with.
>
> The lesson is the entry's own: a promotion pass that had been built for both spellings
> all along was gated by a hand-written pattern that admitted one, and the sites DOWNSTREAM
> of that gate had quietly specialised to the traffic it let through. Widening the gate is
> what makes them visible, so the widening and the three repairs are one change.
>
> ⚠ **The filed cell was one of four, and the four broke together.** Varying the tail shape
> over the forms that READ the closure — a bare capture, a field projected out of a captured
> holder, a capture on one arm of an `if` join, and a capture handed back from a lambda passed
> INLINE to `map` (D-clo-5's axis) — every one was a use-after-free, and every shape that does
> NOT read the closure (a mint, a forwarded parameter, the struct twin) was clean. So the
> boundary is the type former, not the tail: the issue's single repro was the cell that
> happened to be in a test file.
>
> ⚠ **`--native` answered correctly on all four throughout**, which is what kept this out of
> sight: the release is silent until something reuses the slot. The channel is a
> debug-assertions build or `LOFT_STORE_GUARD=1`, and the guard's header says so, because
> `make falsify` builds a plain dev binary where those assertions are compiled out.
>
> Guard: `tests/scripts/1202-a-captured-record-enum-is-not-the-callers-to-take.loft`, whose
> controls are the two minting shapes (reading either as a borrow leaks one store per call —
> the leak that narrowed the earlier `Reference` repair to collections), a named function
> forwarding an enum parameter, and both arms of a `-> Shape?` return, which reaches the arm
> through the same `.base()` peel.

> **D-clo-16 — OPENED AND CLOSED (2026-08-29, loft#1188): a declared-RECORD lambda aborted the
> compiler when the holder struct was declared before its field's type.** `(L-Escape)` promises
> `g = fn(v: integer) -> P { q.p }` works, and it did — written one way. Moving `struct P` below
> `struct Q { xs: vector<integer>, p: P }`, a change with no meaning in a language whose
> declaration order is free, aborted on the two-pass contract: *"grew a pass-2-only attribute
> `__ref_1`"*.
>
> D-clo-15's sentence, one rung out. What pass 1 can classify is a property of what was RESOLVED
> when it read the body, never of the SPELLING: a field typed by a forward reference is `Unknown`
> while pass 1 reads the tail, so the #306 view materialisation that gives this lambda its return
> buffer never fires there, and pass 2 — which has the resolved field — mints the buffer and grows
> the arity. No predicate over the pass-1 tail can separate the two orderings, because the two
> passes are not reading the same type. So the reservation goes where every type IS resolved,
> which is what `reserve_late_return_buffers` exists for (#675), and every declared-record lambda
> is reserved for.
>
> A CAPTURE tail is included here where D-clo-14 excludes it from the collection leg, and the
> asymmetry is a fact about the two deliveries rather than an oversight: a `-> P` return hands
> back an owned COPY (#306 materialises the view into the buffer), while `-> vector<…> { q.xs }`
> hands back the capture's own store and has nothing to place.
>
> The reserved buffer is BOUND, not renamed onto, and that half is load-bearing. The placeholder
> is minted between the passes, before pass 2 appends the `__closure` argument, so renaming the
> attribute onto the work-ref the tail mints puts the callee's argument slots out of the attribute
> order the CALL SITE lowers against — measured, `CallRef` wrote the closure into the buffer's slot
> and every call answered a zeroed record. Guard
> `tests/scripts/1188-a-declared-record-lambda-gets-its-buffer.loft`, whose cells assert the VALUE
> for that reason: a fix that only stops the abort still passes an exit-code channel.

> **D-clo-15 — OPENED AND CLOSED (2026-08-29, loft#1178): a declared-collection lambda whose
> tail pass 2 REPLACES aborted the compiler.** `(L-Escape)` says a closure is an ordinary
> value that may be stored, passed and returned, and `(L-Apply)` that calling one is a call;
> `g = fn(v: integer) -> vector<integer> { xs = [1, 2]; xs.map(…) }` is both, and it did not
> compile at all — `H5 two-pass contract: grew a pass-2-only attribute __vdb_2`.
>
> The reservation was read off the PASS-1 tail, and this body defeats that read outright: its
> pass-1 tail is `Var(xs)`, a named local that already owns a store — the exact spelling of
> the bodies that must NOT get a buffer — while pass 2 lowers the `map` into a fresh one. The
> two passes are not looking at the same tail, so no predicate over the pass-1 one can
> separate the rows. Reserving for EVERY declared-collection lambda is what compiles them
> all, and the two things that blocked it are now closed: `State::fn_return` releases the
> buffer a callee did not hand back (D-clo-7's fix) and the native dispatch now asks the same
> question of the VALUE that came back rather than of the deps that declared an intent. The
> one exception is a fact rather than a prediction — a CAPTURE tail has nothing to deliver
> (D-clo-14).
>
> Two defects had to come out of the way, and each is its own sentence:
>
> - a lambda nested in another lambda's body left `last_closure_work_var` set, so the OUTER
>   fn-ref was mapped to a closure variable living in the INNER lambda's table and `--native`
>   emitted `var_??` for it. The named-function reset states the same rule one scope out
>   (*"a lambda inside make_adder leaks last_closure_work_var into the next function
>   parsed"*); a lambda inside a lambda is that leak within one body.
> - `--native` could not compile the map row: the desugar's `_map_result_1` is built INSIDE
>   the comprehension block and handed back from outside it, and a Rust `let` lives where the
>   emission first reaches it. The interpreter cannot have that — a local is a frame slot
>   wherever it is written — so it is a property of the EMISSION. Every VIEW a `return` names
>   is now bound up front, the cure loft#731 gave the iteration scratch for the identical
>   error. A view only: #354 measured the other half, and hoisting a heap local that OWNS its
>   store re-inits a fresh one per call that the matched free no longer covers.
>
> Guard: `tests/scripts/1178-a-declared-collection-lambda-gets-its-buffer.loft`, which carries
> all seven rows of the issue's table because the reservation is now unconditional and the
> rows that must NOT fill a buffer are what says the runtime free carries them.

> **D-clo-14 — OPENED AND CLOSED (2026-08-29, loft#1182): a lambda handing back a place read
> out of a CAPTURE reserved a return buffer it then ignored.** `(L-CapHeap)` says the captured
> store belongs to the frame that made it, so there is nothing for the callee to place — and
> `ref_return`'s ladder had no verdict for that and fell through to `Grow`, so
> `fn(v: integer) -> vector<integer> { q.xs }` grew a hidden `q` buffer the body never fills.
>
> The two backends then disagreed, and that disagreement is the entry. `--interpret` was clean
> because `State::fn_return` releases any buffer the callee did not hand back (D-clo-7's fix),
> a RUNTIME check that does not care what the deps claim. `--native` reads the deps:
> `arm_frees_buf` frees an unfilled `__vc_hbuf` only when the candidate's return deps do NOT
> name a hidden heap attr, and they do, because the buffer exists. One store leaked per call.
>
> `classify_text_dep` has answered this exact question since @PLN85 — `TextDep::SkipCaptured`,
> *"captured closure var — read from the closure record; never promoted"*. One notion, two
> ladders, and only the text one could see it. The ref ladder now carries the same verdict.
>
> Guard: `tests/scripts/1182-a-captured-place-tail-reserves-no-buffer.loft`, whose native row
> moves on the leak channel and whose interpret row is INERT — a backend divergence can only
> move one, which is why `make falsify`'s conservative AND reports NOT falsified for it.

> **D-clo-11 — OPENED AND CLOSED (2026-08-29, loft#1181): a captured STRUCT was TAKEN by the
> caller's bind, and the same dep was dropped TWICE on its way to the call site.**
> `(L-CapHeap)` names struct and vector in one breath, so D-clo-10's *"only for a COLLECTION
> return"* was never a rule — it was where the measurement stopped. `r = s(1)` on
> `s = fn(v: integer) -> P { cap }` adopted the captured record and the rebind released it;
> `LOFT_STRICT_STORES=1` reported the use-after-free, and a SECOND capturing lambda in the
> same function turned it into a wrong answer by landing its closure record on the freed slot.
>
> That entry's stated reason — *"a struct return is MATERIALISED into a fresh copy before it
> leaves the callee"* — is false, and the IR says so in one line: the lambda's body is
> `return OpGetDbRef(__closure, 0)`. Nothing copies.
>
> Two independent drops, and the issue's two recorded repair attempts each failed on the
> other one:
>
> - **the fn-ref VARIABLE kept pass 1's type.** Pass 1 has not parsed the body, so the type
>   it publishes says the result is owned; pass 2 knows better. `is_equal` collapses deps, so
>   `change_var_type`'s equality early-return kept the uninformed answer and the call site
>   never saw the dep at all. A fn-ref slot now ADOPTS a refined return dep, for the reason
>   the `#663` element width beside it is adopted — same base type, so the frame the two
>   passes lay out is unchanged.
> - **`fnref_result_type` read *"an index naming no visible argument"* as the closure.** True
>   of `__closure` and false of `ref_return`'s `__ref_N`, and BOTH are out of range: `{ cap }`
>   borrows and `{ sr_make(k) }` owns, spelled identically. D-clo-10 recorded that as
>   *"no dep-index test can separate them"*, and that is true of a RANGE test and false of a
>   NAME test — `Argument::hidden` already carries the distinction and its own doc already
>   states the conclusion (*"should be excluded from dep propagation"*). A lambda now
>   publishes a return type whose leftover out-of-range index can only be the closure, which
>   is what lets the borrow be read without over-approximating the mint into a leak.
>
> ⚠ **The closure is read only where the lambda's tail is a PLACE** — a slot, or a field /
> element / capture read out of one. A tail that JOINS hands back the capture on one arm and
> a fresh store on the other while carrying ONE dep list, and neither reading is right twice:
> as a borrow the minting arm leaks four stores, as owned the capture arm is released while
> its variable is live. That is D-clo-13, and the restriction is what keeps this entry from
> trading one defect for the other.
>
> Guard: `tests/scripts/1181-a-captured-struct-is-not-the-callers-to-take.loft`, whose
> falsification row moves on ONE cell — the over-free is silent until something reuses the
> slot, so the direct-rebind cells pass on the control build and are scored by
> `LOFT_STRICT_STORES=1` instead.

> **D-clo-12 — OPENED AND CLOSED (2026-08-29 / 2026-08-30, loft#1185): a FORWARDING function
> froze the capture its fn-ref argument handed back.** `fn call_it(f: fn(integer) -> P, v: integer) -> P { f(v) }`
> called with a capture-returning lambda releases the captured record on the caller's rebind.
> Inside `call_it` the slot is a PARAMETER with a DECLARED fn-type, which carries no deps
> whatever closure is passed, so the closure read D-clo-11 installed is inert one frame down
> — the same predicate seen from the other side that D-clo-9 measured for monomorphs.
> D-clo-9 resolved it at the CALL SITE, where the caller named the closure it passed; here
> the forwarding function's return type is computed ONCE for every caller, so no per-argument
> fact can reach it. Both routes that entry proposed were measured and neither works: reading
> a fn-typed PARAMETER as capturing moves nothing, because the dep still never reaches the
> published `-> P`.
>
> **So the value is COPIED before it escapes** — `classify_reference_delivery` answers
> `MaterializeView` for a tail that calls through a fn-ref parameter, the same rewrite it
> already applies to a tail pointing into something the callee frees. The caller then owns an
> ordinary fresh record and the capture is untouched, at the cost of one record copy on the
> forwarding path, which is the cost this entry named.
>
> The copy alone would orphan the other arm: a forwarded lambda that MINTS its return leaves a
> store nobody owns once the copy is taken. `Store::alloc_serial` — a monotonic stamp compared
> against a snapshot taken when the fn-ref call began — separates a store minted DURING the
> call from a capture that predates it, and the minted one joins the hand-up list loft#1183
> established. That comparison is the whole of what no static dep list could answer, and slot
> numbers being reused is why nothing cheaper can stand in for it.
>
> Guard: `tests/scripts/1185-a-forwarded-fnref-result-is-not-the-callers.loft`, with the mint
> row as its control.
>
> ⚠ **The BOUND spelling was not closed here**: `{ r = f(v); r }` binds before returning, so the
> tail is a `Var` and no tail-shaped rule reaches it. Reaching it looked like unpicking NRVO,
> since `r` is itself the return buffer there and a copy would target its own source. @PLN150.
>
> **CLOSED 2026-09-09 (@PLN150), and NRVO never had to be unpicked** — the fix is not at the
> return at all, it is at the caller's BIND. `COPY_FREE_SOURCE` (`0x8000` on `OpCopyRecord`)
> claims *"the source is a callee's fresh temporary nobody else frees"*, and for a forwarded
> fn-ref result that is a per-run fact. `release_fnref_bufs` was ALREADY computing the answer —
> the `alloc_serial` stamp against the snapshot taken when the call began — and discarding it;
> `State::fnref_borrowed_return` carries it the one hop to `copy_ref_or_null`, which clears the
> bit for a store that predates the call. That store is a capture, and the copy leaves it alone.
>
> **What makes it the CHANNEL this question needed rather than another trade**: the MINT arm
> still frees. The table below shows every static reading buying one defect with the other; this
> one closes the capture arm with the mint arm untouched, measured across 18 cells (spelling ×
> tail shape × forwarding depth 0/1/2) on both backends.
>
> ⚠ **And the entry's own "4 use-after-free reads EITHER SIDE" had gone stale.** Re-measured, the
> defect was INTERPRETER-ONLY: native reaches the same rule through an adopt-vs-copy runtime test
> its emitter wraps around the same op, which `State::copy_ref_or_null` had no equivalent of. The
> free-source guard itself is byte-identical between `codegen_runtime.rs` and `state/io.rs` —
> one notion, two spellings, and only one of them carried the test.
>
> **And the same defect stood on `--native` in a different SHAPE, which finishing the destination
> axis is what found.** The interpreter was correct for a FIELD destination and wrong for a local;
> native was correct for a local and wrong for a field (`b.p = fwd(s, 1)` froze the caller's
> capture). `cr_fnref_minted` had made the identical omission — it computes MINTED-or-BORROWED
> where both halves of the answer are in scope, registers the mint, and returned on the borrow —
> so the cure is the same one hop, `FNREF_BORROWED` to `OpCopyRecord`. **Neither backend's suite
> could see its own gap, because the shape that exposes it was only ever exercised on the other.**
>
> Guard: `tests/scripts/1185b-a-forwarded-fnref-result-bound-before-return-is-not-the-callers.loft`
> (5 cells + 4 controls: the mint arm, the tail spelling, depth 0, and a field destination on the
> mint arm), falsified TWICE — `31c4e04da` moves the interpreter (exit 1 → 0, 2 assertion failures
> → 0) and `ace157ea4` moves native (exit 1 → 0, 1 assertion failure → 0), each INERT on the side
> the other fixed, which is what a backend-divergence guard must read.

> **D-clo-12 / D-clo-13 — the two are ONE question, and every static reading of it has now
> been measured in both directions (2026-08-30).** The question is: *does a fn-ref call hand
> back a store the caller may free?* The callee answers it per RUN — a capture on one arm, its
> own mint on the other — and each static answer trades one defect for the other:
>
> | reading | capture arm | mint arm |
> |---|---|---|
> | OWNED (today) | use-after-free (loft#1186 present, loft#1185) | clean |
> | BORROW (`place_tail` true) | clean | leaks one store per call |
>
> Both rows are measured on both backends. The mint row is not an artefact of the `??`: the
> forwarding case's `call_it(fresh, 1)` — the row loft#1185 records as clean — is the same mint
> under the same reading, and a borrow there has nothing to free it either.
>
> A third reading was tried and is ruled out for a different reason: letting
> `capturing_fnref_var` answer for a fn-typed PARAMETER, so a forwarding frame's tail borrows
> the closure its argument carries. Measured, it moves nothing — loft#1185 keeps its seven
> use-after-free reads on both backends — because the dep never reaches the forwarding
> function's PUBLISHED return: `fn call_it(f: fn(integer) -> P, v) -> P` still declares a bare
> `-> P`. The tail's dep is a FRAME dep on `f`, and nothing converts it to the attribute index
> a caller could map. So the forwarding case is not one predicate short; the fact has no route
> through a return type computed once for every caller.
>
> **So the answer is not a dep list, and it is not a return BUFFER either** (see the D-clo-13
> entry below: the store handed back was never the call site's buffer). The fact exists at
> RUN time and in ONE place — the callee's own `OpFreeRefIfDistinct(w, ret)`, which compares
> the store it minted against the store it is returning. What is missing is a channel from
> there to the caller's free, and the tree already has the shape of one: `@PLN90` #495's
> `witness_vars` / `_own_store_<name>`, a per-run witness for a local whose ownership differs
> per PATH. Here it would differ per CALL, so the witness has to be set from the callee's
> answer rather than from the caller's own assignments. That is a plan, not a predicate —
> **@PLN150**, which carries the measured table above, the three ruled-out repairs, and both
> candidate channels.

> **D-clo-12 / D-clo-13 — the static reading was RE-MEASURED against this tree (2026-08-29),
> and the cure is now decided.**  Setting `published_ret_type`'s `place_tail` unconditionally
> true — that is, answering the closure question for a JOIN tail as well — makes loft#1186's
> PRESENT arm clean on both backends and leaks four stores on the ABSENT arm, one per call, on
> both.  So D-clo-13's claim is not a historical note about the tree it was written on: it
> holds after loft#1179's runtime free and after loft#1183's hand-up, and no reading of one dep
> list serves both arms.  loft#1185 is unmoved by that switch (still seven use-after-free reads
> on both backends), because a forwarding frame's return type is computed once for every
> caller and carries nothing about the closure its ARGUMENT held.
>
> **The cure is the one loft#1186 names, and it is an ABI change rather than a classification
> fix: the fn-ref call site mints its heap return buffer as a CALLER LOCAL** — the symmetric
> twin of `push_fnref_text_buffers` / `fnref_text_buffer_vars`, with
> `Data::fnref_text_buffers`' widest-candidate-then-trim shape as the precedent.  Today the
> buffer is allocated inside `State::fn_call_ref` at run time, which is why `fnref_bufs` has to
> track it by frame depth at all.  With a caller local:
>
> - the call's RESULT is published as a borrow of that buffer, so a destination local never
>   adopts whatever store came back — which is what closes both of D-clo-13's arms at once:
>   the absent arm's fresh store is the buffer (freed at the caller's scope exit) and the
>   present arm's capture is simply not the caller's to free;
> - a FORWARDING frame gets the same buffer in its own scope, so `return f(v)` is a return of a
>   borrow of a local and the existing #306 materialise copies it into the forwarder's own
>   return buffer — D-clo-12 closes as a consequence, at the cost of one record copy;
> - `--native`'s dispatch arm stops needing `__vc_hbuf` at all, which is loft#1183's remaining
>   half.
>
> The cost is one heap buffer per fn-ref call site that may receive a heap delivery, and one
> extra record copy on the forwarding path.  The `&text` half has paid exactly that since
> loft#1116.
>
> **D-clo-13 — OPENED AND CLOSED (2026-08-29 / 2026-08-30, loft#1186): a lambda whose tail
> JOINS a capture with a mint had one dep list for two ownerships.** `fn(n: integer) -> P { cap ?? P { v: -1 } }` hands
> back the captured record when the subject is present and a store of its OWN when it is
> absent.
>
> ⚠ **The absent arm was written here as handing back the call site's return buffer, and it
> does not** (re-measured 2026-08-30, `7dfafc22`). The emitted body takes `__retbuf`, never
> writes it, mints `__ref_p2_1` with `OpDatabase`, and keeps that store precisely when it is
> the one being returned — its own `if __ref_p2_1 != __ret_1 { free }`. So the store the
> borrow reading leaks is a CALLEE MINT, and no rule about who owns a call site's return
> buffer can reach it: a caller-owned buffer the callee ignores changes nothing about the
> store that actually comes back. The re-measurement is on the issue, together with what it
> leaves standing — the callee computes *"the store I minted is the one I am returning"* in
> one place, which is where an owner could be attached without a new ABI. Read as owned, the present arm is a use-after-free; read as
> a borrow, the absent arm leaks one store per call. The NAMED twin is clean on BOTH arms and
> says what the cure is: a direct call site mints the return buffer as a caller LOCAL that
> scope exit frees, so whichever arm runs the buffer has an owner. The fn-ref path has no
> such local. The cure is the symmetric twin of `push_fnref_text_buffers` — a fn-ref call site
> that may receive a heap delivery owns that buffer the way it already owns its `&text` ones,
> with `Data::fnref_text_buffers`' widest-candidate-then-trim shape as the precedent for the
> adaptive ABI.

> **The cure was not a third reading of the dep list.** The callee already computes the
> answer, at run time and in one place: the two operands of the free that guards its own mint
> name ONE store exactly when it is handing that store back. `OpFreeRefOrHandUp` is that free
> with an owner on the adoption leg — the store joins the list a delivered return buffer uses
> and `release_fnref_bufs` carries it up, by the rule loft#1183 already established. The
> distinct leg is untouched, so a function whose return does not borrow keeps the op it had.
>
> With the mint owned, the BORROW reading is right for both arms, and `published_ret_type` now
> keeps the `__closure` index for a JOIN tail with a place arm as well as for a tail that
> cannot join. `--native` needed one more thing to agree: a REFERENCE-returning fn-ref call
> was handed the null sentinel where the interpreter has always allocated a buffer, so the
> store the callee materialised had no owner on that backend alone. It gets a real buffer now,
> which is also what makes the comparison askable there.
>
> Guard: `tests/scripts/1186-a-join-tail-hands-its-mint-an-owner.loft`, whose both-arms cell —
> one closure, one call site, the arm decided by the argument — moves on BOTH channels at
> `c3545888`: use-after-free reads interpreted, a leak natively.
>
> ⚠ **loft#1185 is NOT closed by this**, and the difference is the point: a forwarding frame's
> return type is computed once for every caller, so the fact never reaches it. That is D-clo-12
> and @PLN150's second channel.

> **D-clo-10 — OPENED AND CLOSED (2026-08-29, loft#1180): a captured COLLECTION was TAKEN by
> the caller's bind.** `(L-CapHeap)` says a captured heap value is SHARED — the caller may read
> it, never take it. `r = g(7)` on `g = fn(v: integer) -> vector<integer> { cap }` adopted the
> store and released it at scope exit, so `cap` answered EMPTY from the second call onward, on
> both backends, with nothing saying so.
>
> `fnref_result_type` maps a fn-ref call's return deps through the caller's actual arguments
> and DROPPED any index naming no visible one, on the stated grounds that *"the adaptive fn-ref
> ABI allocates those buffers at runtime, so the value arrives OWNED"*. That is true of a
> hidden work buffer and false of `__closure`, which is the CALLER's own record — D-clo-7's
> sentence one more time, *a dep dropped as uninteresting is not a dep that was never there*,
> in a third position after the `??`-lift (loft#1114) and the fn-ref tail (loft#1176). The
> dropped index now becomes a dep on the fn-ref VARIABLE, which is where the caller reaches
> its closure.
>
> Two restrictions, both measurements rather than caution:
>
> - only for a CAPTURING slot, read off the fn-ref TYPE's own deps. That predicate means what
>   it says HERE, where the slot is a caller local whose type was INFERRED at the bind; it is
>   inert one frame down, where the same slot is a parameter with a DECLARED fn-type
>   (loft#1176 measured that, and the two entries are the same predicate seen from both sides).
> - only for a COLLECTION return. ⚠ **Both halves of this restriction were wrong, and D-clo-11
>   closed it a few hours later.** A struct return is NOT materialised into a fresh copy —
>   the lambda's body is `return OpGetDbRef(__closure, 0)` and nothing copies — so
>   `fn(i: integer) -> P { cap }` was a use-after-free, not a value that "was always right".
>   And *"no dep-index test can separate them"* is true of a RANGE test only: the
>   out-of-range index is `__closure` for `{ cap }` and `__ref_N` for `{ sr_make(k) }`, and
>   `Argument::hidden` tells them apart by NAME. The leak this restriction was avoiding —
>   eleven stores in `717-closure-struct-return.loft` — is real and is what the name test
>   removes.
>
> ⚠ The captured-FIELD spelling (`{ q.xs }`) answers correctly now and still LEAKS one store
> per call on `--native` — loft#1182, a different mechanism: `ref_return` promotes the borrowed
> local into the return attribute, so the callee declares it delivers through a buffer it then
> ignores. The INLINE spelling was correct throughout, which is why this was first filed as a
> leak — nothing binds the result, so nothing adopts it.
>
> Guard: `tests/scripts/1180-a-captured-collection-is-not-the-callers-to-take.loft`.

> **D-clo-9 — OPENED AND CLOSED (2026-08-29, loft#1176): a captured record was FREED by a
> caller that lifted a fn-ref tail.** `(L-CapHeap)` says a captured heap value is SHARED, and
> a value the outer scope still names cannot be released by somebody else's scope exit.
>
> `fn once(x: P, f: fn(P) -> P) -> P { f(x) }` hands back a fresh store, the caller's own
> argument, or a record the closure CAPTURED, and its `-> P` reads the same in all three.
> The caller decided from `returns_borrowed_view`, the DEPS proxy: a capture-returning
> lambda's return dep names the hidden `__closure` attribute, and a hidden attr reads as
> *"not a borrow"*. So the caller lifted the result and freed it — the captured record
> answered another value on the next iteration and garbage once the scope ended, on BOTH
> backends. This is D-clo-7's licence exactly (*"a dep dropped as uninteresting is not a dep
> that was never there"*), in the direct-`Call` position rather than the `??` one that entry
> closed, and the `__retbuf` exemption made it worse: `{ f(x) }` never delivers INTO that
> buffer, so the premise that the lifted temp is the caller's own allocation is false there.
>
> The mirror image was live at the same time and is what the issue was filed for: the
> GENERIC spelling of the same source under-lifted, because the freshness proof it uses is
> read off the monomorph's body and a fn-ref's callee is a runtime value there — one leaked
> record per inline call. **One resolution answers both.** The callee's fact is unreachable
> from inside the callee and reachable at the CALL SITE, where the caller named the closure
> it passed: `fnref_target` resolves the definition and its own body-shaped freshness proof
> decides. Both ownership reads are needed and neither is redundant — the deps proxy catches
> a lambda handing back its own PARAMETER, the body proof catches one handing back a CAPTURE.
> An unresolved or ambiguous slot declines, which costs the leak that was already there.
>
> ⚠ **The fn-ref must be a caller LOCAL.** `fnref_target` maps variable slots, so one held in
> a struct field (`once(P { n: 41 }, h.f)`) resolves to nothing and declines — one leaked
> record per call, unchanged by this fix and recorded here rather than left implicit.
>
> Guard: `tests/scripts/1176-a-monomorph-whose-tail-is-a-fn-ref-call.loft`, whose two halves
> fail on DIFFERENT channels (the over-lift on an assertion, the under-lift on the exit leak)
> and whose header says which of them the falsification row can and cannot score.

> **D-clo-8 — OPENED AND CLOSED (2026-08-28, loft#1131): a captured `vector<(…)>` was
> UNPACKED instead of shared.** `(L-CapHeap)` says a captured heap value is SHARED, and the
> mechanism is a 12-byte `DbRef` in the closure record. `closure_attr_type` types every
> collection capture as `Reference(<element def>)` carrying the #328 share marker — the def
> is a stand-in for *"some DbRef"*, not a claim about what the slot holds.
>
> For a `vector<(…)>` that stand-in def is `__tuple<…>`, which is exactly what loft#821's
> per-element tuple write in `set_field_check` matches on. It read the DESTINATION slot's
> spelling while its own comment says the arm must be chosen by *"the SOURCE's
> representation rather than by which spelling the slot happened to carry"* — so the capture
> emitted the vector's own bytes as two integers:
>
> ```loft
> xs: vector<(integer, integer)> = [];  xs += [(1, 11)];  xs += [(2, 22)];
> s = c0(fn() -> integer { a = 0; for t in xs { a += t.0 * 1000 + t.1; } a });
> //  --interpret: 0, silently.  vector<(integer, P)>: len 0 then SIGSEGV.  --native: E0308.
> //  the same loop OUTSIDE the closure: 3033.
> ```
>
> A tuple of SCALARS fails too, and it carries no store — which is what rules an ownership
> explanation out and names the capture's SHAPE as the axis. The arm now also asks whether
> the slot holds a `DbRef` (`deps.contains(&u16::MAX)`, the spelling three neighbouring sites
> already read for the same question), which routes a capture to the auto-Reference store
> directly below it.
>
> Guard: `tests/scripts/1131-a-captured-collection-is-stored-as-a-handle-not-unpacked.loft`,
> which keeps the struct / nested-vector / keyed element types as controls — those are the
> @PLN93 shapes the tuple row fell outside of, and a fix that took one of them down would be
> worse than the defect.

> **D-clo-7 — CLOSED (2026-09-03): the witness was a SLOT, and the slot was in the body.**  The
> open half read *"the return's dep names `__closure` and never which slot"*, and that was the
> whole of it: `closure_capture_base` answered only for a closure with ONE capture
> (`Some([only])`), because the callee's base is the `__closure` variable and the mapping the
> build writes — `OpSetDbRef(___clos_N, off, var)` — was collected with its offsets thrown away.
> The callee's `??` subject reads `OpGetDbRef(__closure, off)` at exactly one of those offsets.
> `capture_return_offsets` collects the offsets a return can hand back, skipping a read whose
> result is consumed on the spot by an op that answers no store (`OpGetInt(OpGetDbRef(__closure,
> 12), 0)` is a field of another capture, not the capture); `fnref_captures` keeps `(off, var)`;
> one offset resolves to one caller variable, and the routes already shipped take it from there
> — `OpBindOrCopy` for a record (loft#1248), store identity for a collection (loft#1257).
>
> Measured, both backends, every value unchanged, `LOFT_POISON` and `LOFT_STRICT_STORES` clean:
> two store-bearing captures with a record return 499 stores at N=500 → 3 and 70 000 calls
> under the ceiling; a captured collection 65535 (abort) → 3; two captured collections 499 →
> 3; a store-bearing capture beside a pure mint 500 → 3; the borrow arms leave both captures
> intact and the bound spelling is a copy.
>
> ⚠ **Three things the matrix caught, each a wrong cut before it shipped.**  (1) Answering
> `Borrowed { u16::MAX }` from `classify` for an unnameable base — instead of the `Owned`
> fallback the readers were gating around — broke the direct nullable-capture return
> (`fn(n) -> P? { return c; }`, guard 1114); the fallback stays, and the free-deciding sites ask
> the predicate below instead.  (2) A collection `??` over a capture never hands the capture
> back — its chosen arm is COPIED into the caller's `__retbuf` — but a first cut read that as
> *every* collection return, and `fn(k) -> vector { c }` plus 1180's captured field were then
> freed under the closure.  The callee's own ownership verdict cannot separate them either: it
> answers a callee LOCAL (`__vdb_1`, the mint's backing).  What does is the return's DEP LIST:
> it names `__closure` only where the capture can come back.  (3) A capture variable assigned
> again after the build keeps naming the NEW store while the closure holds the build-time one
> (`L-CapHeap`), so `Defs::multi_assigned` refuses it as a witness — and reassigning such a
> variable leaks a store at exit today regardless (loft#1324, pre-existing).
>
> Declined on purpose: `c ?? d`, where either capture may come back and one witness cannot
> answer for two.  Guard: `tests/scripts/1248b-a-capture-witness-is-the-slot-the-return-reads.loft`,
> six cells, falsified at c6239cbf.

> **D-clo-14 — the traded leak CLOSED, one spelling residual (2026-09-03, loft#1257).** The
> decline above cost the mint arm one store per call — 389 live at N=400, a store-table abort
> at scale. It no longer does, on both backends, with every borrow-arm value unchanged.
>
> **The cure needed no witness, and the entry below is where that was got wrong.** It reads
> *"a cure has to carry the Join base as a witness to BOTH sites"*, and both halves of that
> sentence were measured — but `(O-Oracle)` already says what a `Join` means at run time
> (*"adopt iff the value's store ≠ `base`'s store"*), and the dep NAMES that base. So the
> owner is decidable by store IDENTITY, which is `ownership.md` D-own-16's route one shape
> over, at no witness slot and no IR temp.
>
> **What answers for BOTH frees is one thing, not two: the base rides on the temp's TYPE.**
> `callref_owned_return` types `__lift_N` with `Deps::frame1(base)` instead of `Deps::none()`,
> and a non-empty dep stops `state/codegen.rs` emitting the unconditional pre-Set free at all —
> the RE-SET that left the interpreter wrong when only the scope-exit free was guarded.
> `get_free_vars` then emits `OpFreeRefIfDistinct(__lift_N, base)` for the one that remains.
> One guarded free per evaluation.
>
> ⚠ **The container KIND broke it once, and only on one backend.** The keyed arms were written
> blind and kept `Deps::none()`, so the pre-Set free survived for them alone: the hash cell
> emptied its caller's collection on the INTERPRETER while `--native` stayed green. Found by
> moving the axis, not by reading the code — `matrix_axes.py` reported `A1 container kind 2/6`
> for the probe set that had already passed.
>
> **RESIDUAL, and it is a statement CONTEXT rather than a shape:** `r = if c { g(some) } else
> { g(none) }` still leaks the mint arm — 246 stores at N=500, attributed to the closure's own
> mint line — because the lift is not consulted for a call in an `if`/`match` arm at all. Not
> a regression: it leaks identically under `LOFT_NO_LIFT_JOIN_WITNESS`.
>
> **Not reached, and measured so:** the CAPTURE witness (`c ?? [7,8]` over a captured `c`)
> aborts at the ceiling with the route on exactly as with it off — the return's dep names
> `__closure` and not which slot, so there is no base. That is D-clo-7's open half, and this
> is the measurement the ROADMAP asked for when it said whether the identity route reaches the
> two closure rows was untested.
>
> Guard: `tests/scripts/1257b-a-lifted-collection-return-is-freed-by-identity.loft`, eight
> cells, falsified at d9a2ec21 (interpret exit 101 -> 0, native exit 1 -> 0, both panicked ->
> clean). Opt-out `LOFT_NO_LIFT_JOIN_WITNESS` keeps the pre-lift form as the A/B leg.

> **D-clo-14 — the OVER-FREE closed, the leak it traded for OPEN (2026-09-01, loft#1257).**
> `g = fn(q: vector<integer>?) -> vector<integer> { q ?? [7, 8] }` used INLINE inside a LOOP
> answered `null` and left the caller's own vector EMPTY — `len(some)` reached 0 with nothing
> saying so, on both backends. Both axes were required: the named twin was right, the bound
> spelling was right, and one inline call outside a loop was right, so every single-axis probe
> passed.
>
> **The same sentence as D-clo-7, at the collection arm, with the sign reversed.** There the
> deps proxy called a JOIN a borrow and the mint arm went unowned; here it calls the same JOIN
> *owned* and the borrow arm gets freed. A collection return is delivered through a HIDDEN
> buffer, so its dep names only hidden attributes and `returns_borrowed_view()` reads
> *"minted into its own buffer, the caller adopts"* — right when the closure mints, wrong when
> the `??` hands back the argument, and those are the same call. `callref_owned_return` then
> lifts it into a `__lift_N` typed with `Deps::none()`, and an empty dep list is what makes
> `get_free_vars` emit the free that empties the source.
>
> `(O-Oracle)` answers what the proxy cannot: a `Join` whose base the @P290 bracket can NAME is
> *"this may be that caller variable"*, so the collection arms decline it. The `Reference` /
> record `Enum` arms still lift, because `OpBindOrCopy` settles it per execution (loft#1248).
>
> **OPEN: the mint arm of that same closure now leaks**, one store per call — measured peak 4
> → 403 at N=400, a store-table abort at scale. Taken deliberately, and the reason is the
> label doctrine rather than a preference: a leak announces itself and a silently emptied
> container does not, so `silent-wrong` outranks `sev:`. It costs only the JOIN shape; a pure
> mint classifies `Owned`, or `Borrowed` of a hidden buffer with no nameable base, and
> loft#1177's cells all keep their lift.
>
> **A WITNESSED lift is the end state, and it was built and measured rather than proposed.**
> `OpFreeRefIfDistinct` — the machinery `paired_witness` already drives for a work-ref — fixes
> `--native` and leaves the INTERPRETER wrong. The interpreter's damage is not the scope-exit
> free but the RE-SET: one iteration is correct and two are not, so the transition-free on
> `__lift_N`'s reassignment releases the borrowed store before any scope-exit free runs. Both
> halves are needed, and the next attempt should start from that measurement.
>
> Guard: `tests/scripts/1257-a-lifted-collection-return-does-not-empty-its-source.loft`, whose
> last cell is the TRADE rather than a pass, and whose one- and two-iteration cells are what
> located the interpreter's half. Falsified at `ca1a829e`. ⚠ Scored by VALUE: the leak channel
> read `NO leak` on the broken build throughout, because a container emptied by a free of a
> store that IS freed is not a leak.

> **D-clo-7 — value half CLOSED, leak half OPEN (2026-08-27, loft#1114).** `(L-CapHeap)`
> says a captured heap value is SHARED. A NULLABLE one was not: `closure_attr_type`
> recognised `Reference`, the keyed collections and `Vector`, and let `S?` fall through — so
> the capture kept its `__nullable<S>` enum type, was COPIED into the closure record INLINE
> while its dense twin was SHARED as a `DbRef`, and the body's read then applied the enum's
> payload offset on top of a record the write had placed without one. The lambda answered
> `4294967199`, with nothing saying so.
>
> `S?` IS a `DbRef` whose `rec == 0` means absent, which is why the cure is a peel and not a
> new storage class. `Data::nullable_struct_payload` answers the one-sided question in BOTH
> spellings — the `Optional(Reference(S))` the author writes and the `Enum(__nullable<S>,
> true)` the field rewrite produces — and that is the whole of it: **recognising only the
> spelling a site happens to see is what gives one value two layouts.** The same gap wore an
> ICE (the tail's type changes KIND between the passes, so the delivery arms differ and pass
> 2 grows an attribute pass 1 never minted) and a REFUSAL of a legal program (`Type::is_equal`
> had a peel for eight wrappers and none for `Optional`, so derived `==` compared the inner's
> deps and printed one type as two).
>
> ⚠ **The refusal was MASKING the wrong answer.** With the `Optional` peel applied and the
> capture still copied, a refused cell stops being refused and starts answering
> `4294967199` — a loud refusal traded for a silent wrong one. The peel is restricted to
> inners that CARRY DEPS, because a scalar has none and derived `==` then compares the SPEC,
> whose integer half is the layout-bearing WIDTH (loft#663): without that restriction `u8?`
> and a wider `integer?` become one type and `overflow(300)` answers `300`.
>
> ⚠ **And fixing the capture exposed a use-after-free behind it.** With the store shared, a
> caller's `??` over the fn-ref return LIFTED that join into a temp and freed it, releasing
> the captured record while the outer variable was still live — so a second lambda over the
> same variable read a released store. The licence was an empty return dep, and it is empty
> because `fnref_result_type` DROPS an index naming a hidden attribute on the stated grounds
> that *"the value arrives OWNED"*. `__closure` is a hidden attribute, and a captured value
> does not arrive owned: **a dep dropped as uninteresting is not a dep that was never there.**
> The lift now declines for a CAPTURING fn-ref and still fires for one that captures nothing.
>
> **The leak — first half CLOSED (2026-08-29, loft#1179), second half OPEN.** Both halves
> are the same sentence: *a direct call site mints the return buffer as a caller LOCAL it
> frees at scope exit, and the fn-ref path had no equivalent.*
>
> CLOSED — a lambda that BINDS its return to a local (`d = q ?? P{}; d`) leaked one store per
> call. `fn_call_ref` allocates one store per hidden return attribute because it cannot know
> which function the slot holds, and a callee that delivers its return some other way — it
> minted its own store, or the delivery slot was rebound to a borrow — left that store owned
> by nobody. `--native` never had it: its dispatch passes the null sentinel for a Reference
> return and frees an unfilled `__vc_hbuf` for a vector one, which is the same fact this side
> was missing. `State::fn_return` now releases every buffer the returning frame's call site
> allocated, keeping the one the callee handed back — identified by STORE, because a callee
> that delivered through the buffer may answer a record or a position inside it.
>
> That one free also closed loft#1180 (a lambda returning a captured struct's vector FIELD,
> both spellings) and made loft#1178's reservation safe to widen: reserving a return buffer
> for EVERY declared-collection lambda was already correct on `--native`, and the only thing
> wrong with it here was the unowned buffer.
>
> **The `??`-default store — the ARGUMENT witness CLOSED (2026-09-01, loft#1248), the
> CAPTURE witness OPEN.** `g = fn(q: P?) -> P { q ?? P{} }` leaked the default arm's store,
> one per call, on both backends, released only when the CALLER's frame exited — so a loop
> reached `store table exhausted: 65535 stores live at once`.
>
> ⚠ **Two claims in the previous wording were wrong, and both were measured that way.** *"the
> BOUND spelling is clean"* holds only for a LITERAL `null` argument: from a variable,
> `r = g(none)` leaked at exactly the same rate as the inline spelling, because the dep then
> has a caller variable to name. And *"discarded INLINE"* named a symptom rather than the
> axis — the two spellings reach two different sites (the lift, and `scan_set`'s deps strip
> with the first-bind dispatch), so a fix at either alone moves one of them.
>
> **The cure was the one this entry already named, and the reason it had not been taken is
> that the oracle could not answer.** `(O-Oracle)` says the own-vs-borrow verdict is computed
> by ONE oracle and that a call resolves through the callee's return summary — but a CALL HAS
> TWO SPELLINGS. `Value::Call` names its definition; `Value::CallRef` names a runtime value,
> so `Ownership::classify` had no arm for it and it fell to `_ => Own::Owned`, the one answer
> that licenses a free. Nothing crashed on that, because every reader gates on the `Call`
> spelling first — so the effect was not a wrong free but a whole family that never got the
> oracle's answer at all, and was left to `(O-Proxy)`, which `ownership.md` says in as many
> words is UNSOUND ALONE.
>
> `classify` learns the second spelling (resolving the target through
> `scopes::collect_fnref_targets`, shared rather than re-derived), and three readers learn it
> together through one predicate, `use_analysis::callref_join_first_bind`: `scan_set`'s deps
> strip, so a free is emitted at all, and both backends' `OpBindOrCopy`, so that free is right
> on the borrow arm too. `callref_owned_return` reads the oracle beside the proxy, exactly as
> the direct-call branch does.
>
> ⚠ **The leak and the over-free are ONE axis, and stripping the deps without the guard turns
> this defect into the other one.** Measured mid-fix: with the strip in and native's guard
> still keyed on the `Call` spelling, `--native` freed the caller's own record and answered
> `s=null src=-2401053088876216593` — while the LEAK channel read clean throughout, because a
> freed store still holds plausible bytes. `LOFT_STRICT_STORES=1` plus a read of the SOURCE
> after the loop is what separates them, and both are cells now.
>
> **The CAPTURE witness closed the same day, and the mapping was already in the IR.** A
> capture arrives through the hidden `__closure` attribute, so `caller_arg_base` answered
> `u16::MAX` and the conservative no-lift stood — `c: P? = null; fn(k) -> P { c ?? P{} }` held
> one store per call to frame exit. But the closure BUILD emits `OpSetDbRef(___clos_N, <slot>,
> <caller var>)` for every capture, so *"which caller variable is capture slot k"* is written
> down where the closure is made; `collect_fnref_captures` reads it, beside the target
> resolution and shared with it. 404 → 5, both backends.
>
> ⚠ **Ask the callee's VARIABLE space, not its attribute space.** `callee_base` is a variable
> number, and the two are not the same numbering: in the closure this fix is about `__closure`
> is variable 3 and attribute 2, so an attr-indexed test reads OUT OF RANGE and answers "not
> the closure" for the single case it exists to catch. `caller_arg_base` beside it indexes
> attributes and is right to; they answer different questions about the same value.
>
> **STILL OPEN, and both are the same missing fact.** A LITERAL `null` argument has no slot to
> compare against, and a closure with TWO store-bearing captures is ambiguous — the return's
> dep names `__closure` and never which SLOT, so the borrow arm may be either and comparing
> against the wrong one would adopt a store the caller still holds. One capture is decidable
> and is taken; two decline and keep the leak, which is this gate's standing direction when it
> cannot name what it would be freeing. Closing it needs the dep to name the CAPTURE rather
> than the record.
>
> Guarded by `tests/scripts/1248-a-closure-join-return-owns-its-minted-arm.loft` (falsified at
> `212bf82c`: both backends abort in the first cell) and
> `tests/scripts/1114-a-nullable-heap-capture-is-shared-like-its-dense-twin.loft`.
>
> **PARTLY CLOSED (2026-08-31, loft#1245) — a fn-ref call is a call in BOTH spellings.**
> The (B-Copy) value half is closed: the bind now copies like its named twin.  The LEAK
> half this entry was filed for is CLOSED TOO once the two checkouts joined (2026-09-01):
> the lift is admissible on either route — a witness the oracle can NAME (loft#1248) or a
> witness set that is COMPLETE with no capture (loft#1245) — and neither branch had both.
> Measured flat at 70 000 inline calls, and clean under `LOFT_POISON=1` +
> `LOFT_STRICT_STORES=1` including the loft#1114 capture guard.  Re-measured
> 2026-08-31, and the scope recorded here was wrong in BOTH directions, so the entry is
> restated rather than edited.
>
> What was written: *"a lambda's `??`-default store discarded INLINE leaks one store per call
> on BOTH backends; the BOUND spelling is clean, and so is the named twin."* Measured against
> `LOFT_ALLOC_REPORT=1` at N calls, "bound" named the wrong bind — binding inside the lambda
> BODY (`d = q ?? P{}; d`) leaks exactly as the inline tail does, and what is clean is binding
> the RESULT at the call site.
>
> **It is not a leak, it is a crash.** The entry was scored on the exit-leak channel, which
> reads ZERO for it: `cr_fnref_minted` / `State::release_fnref_bufs` do release the buffers,
> but the unit is the FRAME, so a loop holds one store per call until the frame exits. Nothing
> leaks at exit, the peak grows linearly, and both backends abort at `store table exhausted:
> 65535 stores live at once`. An exit-leak gate cannot see a frame-lifetime accumulation.
>
> **And the leak was the smaller half.** The same missing dispatch dropped the (B-Copy) copy:
> `r = g(a)` on a fn-ref ALIASED the argument, so `r.n = 99` wrote through to the caller's `a`
> where the named twin copies. It needed no nullable, no `??` and no capture — a lambda
> returning its parameter was enough — and both backends agreed on the wrong answer, so no
> differential oracle could see it. The compiler even emitted `lost-write` on that line,
> telling the reader the mutation *"lands in the copy, not the source"* while it corrupted the
> source. **That half is closed.**
>
> **The cure is one question asked once.** `use_analysis::callee_of` answers *which definition
> does this call reach?* for `Call` and `CallRef` alike, and the sites that decide what a
> returned store means now read it instead of matching one spelling: both backends' heap
> first-bind dispatch, `scopes`' deps strip (which its own comment already required to name the
> SAME callees as the dispatch, loft#810), and the @P290 bracket's two halves
> (`protectable_ref_args` / `call_return_frees_source`). The `CallRef` route did not need a new
> answer — it needed to be asked.
>
> **What is still open, and why it is not a matter of finishing the job.** The INLINE spelling
> holds its store to frame exit. Closing it means the bind must COPY, which is
> `gen_set_first_ref_call_copy` — reached when the callee does not adopt-fresh, or through a
> witnessed JOIN — and the lift that would arrange it is measured unsound three separate ways,
> each invisible without `LOFT_POISON=1`:
>
> 1. **The SUBJECT arm.** `h(have).n` in a loop hands back the caller's own argument; the
>    lifted temp adopts it and its scope-exit free releases it. The loop then answers `null`.
> 2. **A CAPTURE.** Neither reading can see it: `returns_borrowed_view` treats the hidden
>    `__closure` dep as *"the callee minted this"*, and `protectable_ref_args` reports its
>    witness set COMPLETE for a call whose arguments are all scalars — vacuously, having
>    witnessed nothing. Together they say *"owned and fully bracketed"* about a store the
>    enclosing scope owns. `use_analysis::callref_captures` is the one home for that exception.
> 3. **`τ?`.** `Optional(Reference)` reaches the copy-or-adopt split only through
>    `nullable_join_first_bind`, which is itself `Call`-only and wants a JOIN with a nameable
>    witness. Admitting the nullable spelling without that twin turned
>    `1114-a-nullable-heap-capture-…`'s `fn(q: P2s?) -> P2s? { q }` into a use-after-free.
>
> ⚠ **A fourth thing, and it is the one worth carrying forward.** Classifying a `CallRef` in
> `Ownership::classify` — so the join arm could see it — looked necessary and is not: with it
> removed every value cell is still correct and every peak still flat, while WITH it a direct
> `p2_named(p2_st)` read another cell's recycled store on `--native`. A change that is not
> load-bearing can still be load-bearing for a regression.
>
> ⚠ **The capture hazard was found by `scripts/matrix_axes.py`, not by the suite.** Every cell
> written by hand held closure capture at `none` (A10 1/5), and the fix was green on all of
> them, on both backends, under poison, while silently breaking every capturing lambda.
>
> Guard: `tests/scripts/1245-a-fn-ref-bind-copies-like-its-named-twin.loft`, falsified at
> `ee199301` on both backends, carrying the named twin as its control plus the capture and
> argument-spelling axes.  The leak half has no cell there because one would have to abort.
>
> Guarded by `tests/scripts/1114-a-nullable-heap-capture-is-shared-like-its-dense-twin.loft`.


> **D-clo-6 — CLOSED (2026-08-27).** `(L-FnRef)` says a bare function name is a first-class
> value. It was not, for a function that carries TWO hidden `RefVar(Text)` work buffers:
> `g = nb; g()` crashed the interpreter. loft#1116, both halves closed the same day.
>
> A function acquires two the ordinary way — a text local AND a discharge accumulator, each
> promoted to a hidden `&text` out-param. That is legal for a NAMED function, whose own call
> sites lower against its known signature, and D-clo-4 records why forbidding it is not the
> cure (it moved five suite results). But the fn-ref ABI passes exactly ONE buffer, because
> a call site cannot know which function a fn-typed slot holds — so through a fn-ref the
> callee is entered short.
>
> **The `--native` half is closed.** Its dispatch arms are chosen by SIGNATURE, so a function
> nobody takes a reference to was reddening the build whenever some lambda shared its shape
> — the arm spent one buffer argument on both parameters (`E0499`). Extra buffers now get
> their own temporaries, which is sound on that backend and only there: native returns text
> OWNED and never threads the value back through the buffer, so the buffers type-check
> rather than deliver. Guarded by
> `tests/scripts/1116-a-fn-ref-arm-does-not-spend-one-buffer-twice.loft`.
>
> **The interpreter half is CLOSED too (2026-08-27, loft#1116).** There the buffer IS the
> delivery, so an extra temporary would have swallowed the result — and a `&text` is a
> pointer into the CALLER's frame, so the dispatcher cannot supply one that outlives its own
> return either. The count had to travel outward: the call site pushes what the WIDEST
> candidate of that signature could want (`Data::fnref_text_buffers`) and `fn_call_ref` pops
> what the actual target does not take, which is the same trim it already did for a target
> wanting none. One count, two readers.
>
> ⚠ **The other admissible cure on the issue — declining the fn-ref (`B-Ref-Reshape`'s
> precedent) — rested on a premise that had expired.** It was recorded as costing nothing
> *"since every such call faults today"*, and that was true when written; by the time it was
> taken up the `--native` half had landed and `g = nb_two; g()` ANSWERED there. Declining
> would have removed a working capability from one backend to make it match the other, and
> `(L-FnRef)` says the value is first-class in the first place. Re-measure a filed
> "nothing is lost" before building on it — a sibling fix can have made it false.
>
> Guarded by `tests/scripts/1116b-a-fn-ref-call-carries-every-text-buffer-its-target-wants.loft`,
> whose wide target holds DIFFERENT text in its two buffers on purpose: the obvious
> two-buffer function (`loc: text = "x"; return loc ?? "fb"`) has both buffers holding the
> same value, so reading the wrong one is invisible and that shape can only score a crash.

> **D-clo-5 — CLOSED (2026-08-27).** The third route to the same fault line, found by
> varying where `(L-Apply)` happens. `xs.map(fn(n: integer) -> text { return s; })` on a
> CAPTURING lambda panicked the interpreter with a corrupt `DbRef` while `--native`
> answered — a backend split, so neither backend alone could see it. loft#1115.
>
> Cause: the caller allocates the one hidden `RefVar(Text)` work buffer a text-returning
> fn-ref call hands its target, and `parse_operators` appends it for the ordinary `f(args)`
> spelling. `map` lowers its own `CallRef` and never appended it, so the callee was entered
> one DbRef span short and read its `__closure` from the wrong offset. The closure argument
> itself is NOT part of that injection — `fn_call_ref` reads it back from the 20-byte fn-ref
> slot — which is exactly why the same shape returning an integer, a struct or a boolean was
> always correct, and why the fault looked like a capture problem when it was a buffer one.
>
> Fixed in `parse_map` through one `callback_call_ref` helper. The buffer is drawn from
> `caller_text_buf`'s `__work_c<N>` sequence, not `work_text`'s `__work_<N>`: the map family
> early-returns on pass 1, so this mint is pass-2-only, and a pass-2-only mint on the shared
> counter shifts every later `__work_N` — loft#662's class. Guarded by
> `tests/scripts/1115-an-inline-callback-gets-the-text-buffer-its-abi-expects.loft`, whose
> native half is INERT by construction and says so.

> **D-clo-4 — CLOSED (2026-08-27).** `(L-Apply)` makes applying a closure a call, and
> [calls.md](calls.md) `(F-Return)` says `return e` exits the call with `e` — the same
> program as the tail spelling. A lambda whose body both `return`ed and discharged a null
> (`fn(n: integer) -> text { return s ?? "fallback"; }`) instead SIGSEGV'd the interpreter
> and failed to compile on `--native` (`E0499`), so the two spellings of one program
> disagreed and the rules settled which one was wrong. loft#1113.
>
> Cause: a text-returning lambda is handed **exactly one** hidden `RefVar(Text)` work
> buffer by the fn-ref call ABI — a call site holding a fn-typed slot cannot know which
> lambda is in it, so it injects one and the callee either uses it or has it popped
> (`State::fn_call_ref`). Two promotions can meet inside one body and neither consulted the
> other: `parse_return` promotes at the `return`, and the block tail promotes the `??` / `?`
> / `if` accumulator afterwards. The callee then carried TWO, the frame came up one DbRef
> span short, and it read its `__closure` slot from the wrong offset — loft#717's fault
> line, reached by a second route. Fixed where the buffers are minted (`text_return`, one
> `holds_text_work_buf` predicate now shared with the P227 placeholder it always had):
> the first promotion to ask takes the buffer, and a later text local stays a local,
> delivered by copy exactly as `SkipOwnedLocal` already prescribes.
>
> **The filed scope was a third of the defect.** It named three conditions — a closure, the
> `return` keyword, and a `??` yielding `text`. Only the closure is real: `?` reaches it
> (the other discharge rule), the null branch reaches it, and two plain text locals with no
> discharge anywhere reach it. What the shapes share is a SECOND buffer, not the spelling
> that asked for one. Guarded by
> `tests/scripts/1113-a-lambda-carries-one-text-work-buffer.loft` (falsified at `20e25e9a`:
> interpret exit 139 → 0, native exit 1 → 0).
>
> **Measured and rejected:** applying the one-buffer rule to NAMED functions too. It is the
> same ABI on paper — a named function whose signature matches a fn-ref's does reach the
> generated dispatch arm, which forwards one buffer twice and does not compile — but it
> moved five suite results, and `float=0.25` came back `0` through the sqlite bridges. A
> named function's ordinary call sites lower against a known signature and carry as many
> buffers as it declares. The named-function half is therefore still open, filed separately,
> and older than this fix.

> **D-clo-3 — CLOSED (2026-08-22).** `L-Escape` says a closure "may be stored in a
> variable or struct field", and said nothing about the slot being fresh — so **assigning**
> into a fn-typed struct field or vector element that already held one (`h.f = inc`,
> `v[0] = inc`) had to work, not merely fail better. It was refused on both backends, and
> refused by the wrong rule: the fn-ref read lowers to a `fn_ref_field_read` Block rather
> than the `Call`/`Var` place shapes the assignment dispatcher knows, so it was not
> recognised as writing ANYWHERE and fell through to *"Not implemented operation = for type
> function(…)"* — a message about the `=` operator, contradicted by the same field
> accepting the same value one line earlier.
>
> Fixed by peeling the read back to its place and handing each destination to the writer
> the LITERAL already uses — a struct field to `set_field`, a vector element to
> `fn_ref_slot_dnr` — so the two positions cannot come to different conclusions about what
> a fn-ref source may be. The P215/@P213 refusal for a non-inline source and the #247
> refusal for a capturing source in a collection are unchanged shipped decisions; what
> changed is that the assignment now REACHES them, which was loft#1072's "small half".
>
> Three things a slot that already holds a value needs that a fresh one does not, each
> measured failing on the way:
>
> * the closure half must be RELEASED. A non-capturing source left the previous closure
>   record in place, so the field read back as the new function paired with the old
>   closure, and `fn_call_ref` entered a callee that declares no closure with one pushed as
>   its hidden argument — a corrupt frame, not a stale value: the call returned misaligned
>   and the next read of an unrelated field faulted in `get_int`. A capturing source
>   orphaned the old record in the host's store instead — a leak that grows with the loop.
>   One `OpClearKeyed` against the `child_rec<…>` field closes both, through the same
>   `remove_claims` cascade that frees it when the host dies;
> * pass 1 must RECORD a capturing source, because the attribute's split layout comes from
>   `assigned_lambda_d_nr` being set in that pass and the read's byte offset is `u16::MAX`
>   there (the struct has no layout yet). The read site's own record of the attribute is
>   the only answer available on pass 1;
> * the host may be a `&` parameter — `RefVar(Reference)`, not `Reference`.
>
> Guarded by `tests/scripts/fn-ref-assigned-into-a-field.loft` (15 cells, both backends,
> value + a plain field read beside it + a 200-iteration loop for the leak), confirmed to
> fail on a pristine tree at 655ff4dd with 19 errors per backend. Fixes loft#1072.

> **D-clo-1 — CLOSED (2026-07-04).** The `|…|` short form now captures outer variables exactly
> like the `fn(){}` form — the two are pure syntactic sugar (L-Fn), the maker's intent.
> `parse_lambda_short` gained the closure-param setup block its sibling `parse_lambda` already
> had (add the `__closure` attribute + set `closure_param` so the body reads captures from the
> closure record), and builds its public `Function` type from the DECLARED params only (excluding
> the hidden `__closure`, so a `.map(f)` arity check still sees one param). Inert for a
> non-capturing lambda (no captures ⇒ no closure record ⇒ the block is a no-op). Guard
> `tests/scripts/85-short-lambda-capture.loft` (scalar + heap capture, both backends); 625 lib +
> native_scripts + interp suite green. (Residual, minor: a zero-arg `|| { … }` closure *assigned
> then called* has a separate parse edge — the `.map`/inline capturing forms all work.)

> **D-clo-2 — CLOSED (2026-07-04).** A stored short `|x|` lambda whose types could not be inferred
> (assigned without a type context, `g = |y| { y*2 }`) got a GARBAGE signature (a `text`/`void`
> default), and passing it to `.map` built a `vector<void>` result → a panic at `data.rs:4569`
> (`def(u32::MAX)`). The root cause was a crash where a **clean diagnostic** was already the intended
> outcome (the same lambda used standalone / called directly already errors "Cannot infer type for
> lambda parameter"). Fix: `parse_map` now guards a `void`/`Unknown` return (or `Unknown` param)
> from an un-inferrable fn-ref and emits the guiding "pass it inline / use `fn(x: T) -> R`"
> diagnostic instead of building the invalid result vector. The inline `.map(|y| …)` form (which
> has the element-type hint) and the long `fn(y: T) -> R` form are unaffected. Regression guard:
> `tests/leak.rs::dclo2_stored_short_lambda_map_no_crash` (parses without panicking, the guard
> diagnostic fires); 625 lib + interp + native_scripts green. (Making it *work* — inferring the
> stored lambda's types from the later `.map` source — is cross-statement inference, a separate
> enhancement; the crash → clean error is the fix.)

## Carried by closures.md until 2026-09-04

The rules doc used to carry these beside its `OPEN` line — closure summaries, and notes on
the times the count read 0 over a live entry.  They are timeline, so they moved here
unchanged; [closures.md](closures.md) now states only what is open.

### D-clo-7 / D-clo-14 closure summaries, the cluster premise, D-clo-18/20's exit

**D-clo-7 CLOSED 2026-09-03.**  The last open half — a `??` whose borrow arm hands back a
capture the caller could not NAME — resolved by reading the SLOT off the callee's body: the
subject's `OpGetDbRef(__closure, off)` and the build's `OpSetDbRef(___clos_N, off, var)` share
an offset, so one offset over a variable assigned once is a witness as good as an argument's
(`use_analysis::capture_return_offsets`, `closure_capture_base`).  A collection `??` over a
capture turned out never to hand the capture back at all — its chosen arm is COPIED into the
caller's `__retbuf` — and is separated from a capture returned DIRECTLY by whether the return's
dep names `__closure` (`callref_capture_blocks`).

**D-clo-14 CLOSED 2026-09-03** (loft#1257, and its bound-spelling mint arm with loft#1320): a
closure's collection `??` return is freed by store IDENTITY against the `Join` base the temp's
own dep names — inline, bound, as an argument, in a branch arm, at every collection kind. The
record is in [closures-history.md](closures-history.md).

**The cluster's premise is now measured false, and D-clo-14 is what measured it.** Both rows were
recorded as *"the same missing mechanism — a per-execution ownership witness"* together with
[ownership.md](ownership.md)'s `D-own-16` ([QUALITY.md](../QUALITY.md)'s cluster register). All
three closed or narrowed WITHOUT one: a `Join`'s owner is decidable at run time by store
IDENTITY against the variable the dep already NAMES, which costs no witness slot, no IR temp and
no deps strip. The sharper question the cluster should have asked is whether a row has a NAMEABLE
base — and D-clo-7's remaining half is exactly the case where it does not.

**D-clo-18 is no longer here.** A `&` SCALAR parameter written from inside a closure is REFUSED,
and refusing is deliberate: `(L-CapScalar)` gives the closure a COPY of the caller's value, so
there is no shared record for the write to land in and no code change closes it. Per
[ROADMAP.md](ROADMAP.md), a row that turns out **spec-may-adjust** leaves `formal/` and becomes a
decided edge — it is [DESIGN_DECISIONS @C115](../DESIGN_DECISIONS.md), together with `D-clo-20`,
its heap twin, which took the same refusal for the same reason one rule over. Counting a
permanent refusal as distance from the spec overstates the register by one.

### the status line formal/README.md's area table carried until 2026-09-04

**2 open** (D-clo-7, D-clo-14 — one `??`-default leak in two positions: the borrow arm's witness cannot be NAMED, so the mint arm's store leaks; they are the SAME missing per-execution ownership witness as ownership.md's D-own-16, and QUALITY.md carries them as one cluster. D-clo-18 and D-clo-20 left as REFUSALS, DESIGN_DECISIONS @C115) — the `fn(){}` and `\|…\|` forms capture IDENTICALLY (pure sugar, D-clo-1); first-class (store/pass/return/escape); scalar-by-value / heap-shared capture; a stored un-inferrable short lambda in `map` is now a clean diagnostic, not a crash (D-clo-2). `L-Escape`'s STORAGE half is complete (D-clo-3, opened and closed 2026-08-22 by re-measuring the previous zero): a place that already holds a fn-ref — a local, a tuple member, a struct field, a vector element, a `&`-parameter's field — now takes a new one, releasing the closure record the old one owned, and a source the LITERAL refuses is refused identically

## Deviations carried by closures.md until 2026-10-06

Opened and closed in the same change, by the `(T-Chk-Lam)` walk; the chapter's `OPEN:` line
never carried it.

* **D-clo-59** *(opened and CLOSED 2026-12-26; loft#3067)* — `(L-CapOne)` in a loop: two closures over one
  value, built in opposite arms of an `if` or `match` inside a loop, were taken as exclusive, so each
  record owned the value and freed it (in 2026.12.0 too).  Two passes run two arms: a loop that builds
  both says nothing unless it makes the captured value itself (`capture_adoption::loop_makes`).  Two
  that both write one scalar are refused, as `@C74` refuses them outside a branch.  Guards
  `L-CapOne/3067-…`, `L-CapWrite/3067-…`.
* **D-clo-56** *(CLOSED 2026-12-26; loft#3055)* — `(L-CapOne)` over a loop variable: a closure that captured
  only `x` of `for x in v` owned the element, so the hooks of the others never ran.  `x` is a place in
  `v` as `x = &v[i]` is, and `Function::viewed_values` now reaches `v` through the loop's hidden
  variable.  A walked vector with no name and with hooks is bound first (`Parser::name_loop_source`),
  so the loop is the one a programmer would write over a local; a value a rebuilt closure replaces
  runs its hooks there (`rebound_captures::release_unless_named`).  Tried and dropped: naming the
  loop's own temporary, which met the rules for a loop over a call and broke nested and `par` loops.
  Beside it, a closure over a `hash`, `sorted` or `index` ran the element's hook once on the
  collection's header (`(H-Drop-Not)`).  Guards `L-CapOne/3055-…`,
  `L-CapOwn/a-closure-over-a-keyed-collection-runs-no-hook`.
* **D-clo-56, narrowed** *(CLOSED in part 2026-12-26; loft#3010)* — `(L-CapOwn)` in a loop: a closure kept past its pass that
  captured `v` from outside the loop beside a value of the pass left `v` to the frame and to its record,
  freed twice.  Every pass now gives its closure a copy of `v` (`src/scopes/loop_captures.rs`), and a
  program that could tell the copy is refused.  Two causes beside it: a captured local bound again from
  a loop's element named the vector's store (`bind_lowering::captured_whole_copy`, `(B-Copy)`), and the
  frame's exit released the record of the closure it was returning (`free_vars::built_records`,
  `(L-CapKeep)`).  Tried and dropped: a slot the frame fills at its exit, and the frame's record taking
  over at run time.  Guards `L-CapOwn/3010-…`, `L-CapOwn/3010b-…`, `B-Copy/3010c-…`, `L-CapKeep/3010d-…`.
* **D-clo-60** *(opened and CLOSED 2026-12-26; loft#3125)* — `(L-CapOwn)` in a loop over records without
  hooks: `return fn() { x.n }` inside `for x in v` left `v` to the frame, which freed it under the closure.
  A loop variable over records is a place in `v` whatever it holds, so the closure captures `v` as well
  (`Function::viewed_values`), and a source with no name is named where a closure captures it.  Beside it,
  a copy (`x = v[0]!`) and a choice of two vectors, captured inside a loop, were freed by the frame and by
  the record: the copy now reaches the record's owner slot, and each arm of the choice is released by
  asking the slot.  A loop variable whose vector the body reshapes is a copy: its closure leaves the
  vector out, or is refused where it reads the vector too.  An exit that builds no closure over
  `x = made(n).items`, a literal or a field of a call's answer, releases it: in a loop or not, the frame
  had left that store to a record no path had made.  Guards `L-CapOwn/3125-*`, `L-CapOwn/3125b-*`.
* **D-clo-54, narrowed** *(2026-12-29; loft#3364, loft#3365, loft#3371)* — `(L-CapOwn)`: two closures of a
  loop pass over one value, one of them kept past the pass, had one owner between them, so the kept one
  read a released value or the value of a later pass.  The kept one owns a copy now
  (`src/scopes/loop_captures.rs`), and is refused where the value is written and a later pass does not
  take its place.  A closure in a struct that a loop builds again, over a value from before the loop
  beside one of the pass, released both at each pass: which captures a staying struct borrows is asked
  capture by capture (`capture_adoption::borrowed_beside_its_own`).  Guards `L-CapOwn/3365-*`,
  `L-CapOwn/3371-*`, `L-CapOwn/3371b-*`.
* **D-clo-54, narrowed** *(2026-12-25; loft#2961)* — `(L-CapOwn)`: the frame's name for a store a
  loop pass makes lived on after a closure took the store, so the next pass filled or freed what a
  kept closure read.  Closed: a struct holding a closure given a second name, its closure written
  through a view or written twice under a condition, a lambda or a call's answer returned from the
  pass (`probes/p5/2961-*.loft` of @PLN239), and a call's vector captured in a pass.  The store has
  one owning name at a time (`src/scopes/pass_handover.rs`, `returned_build.rs`).  Guards
  `2961i-*` to `2961k-*` (`L-CapOwn`), `2961l-*` (`L-CapKeep`).
* **D-clo-55** *(opened and CLOSED 2026-12-25; loft#3007)* — `(L-CapOne)` within one record: a record that captured
  only places in a value had no slot of the value's type, so the hooks outside the place never ran,
  two places freed the store twice, and so did a place chosen on the run beside one of its values.
  A link, or a place that owns a droppable, now captures the value as well
  (`Function::viewed_values`), as a lambda does the closures a branch chose from; any other plain
  bind takes the copy `(B-Copy)` says it is where the closure may outlive it
  (`view_walk::kept_plain_captures`).  Guards: `L-CapOne/3007-…`, `L-CapFields/3007-…`,
  `H-Copy-Refuse/3007-…`, `B-Copy/3007-…`.  A loop variable is D-clo-56, a parameter's place
  D-clo-58.
* **D-clo-53** *(opened 2026-12, CLOSED 2026-12-24; loft#2929)* — `(L-CapOne)` named no owner where a
  function answers EITHER of two lambdas and the closure they may share has no name that holds it on
  every run: an arm that is a call's answer, or a local bound again under a condition.  The parser
  gives each such closure a name (`name_arm_closures`, `rename_arm_locals`, `name_displaced_closure`),
  so the capture analysis reads it as it reads a local the program wrote.  A closure handed straight to
  a call that answers it had two names, the argument and the answer, and each released it; the call
  now goes to the callee's moved variant (`variants::hand_over_closures`), which owns it.  Guards:
  `L-CapOne/2929m-…`, `L-CapOwn/2929l-…`, `L-CapOwn/2929n-…`.  What one name for two closures still
  gets wrong is D-clo-54.
* **D-clo-52** *(opened 2026-11-01, CLOSED 2026-11-02; loft#2284)* — `(L-CapOwn)`: overwriting a fn field releases a capture its frame still owns
  when the displaced record was left behind in that frame (loft#2284).  Ownership is marked per
  closure-record TYPE, and one fn field's record type serves every function that assigns the
  field, so a record that leaves its frame in one function and stays behind in another cannot
  both own and borrow.  **Fix** (39635f0c7).  The per-type mark could not answer it, so the answer moved to the build
  SITE: an overwrite of a fn field whose displaced record the frame built in place keeps that
  record's captures to the frame (`own_build_keeps_its_captures`), and a release through the
  displaced record stands down where the frame still names the store
  (`captures_of_displaced_records`, `ReleaseOps::unless_own_build`).  Guard: loft-suite
  `rules/closures/L-CapOwn/2284-overwriting-a-fn-field-leaves-the-frames-captures-to-the-frame.loft`.

* **D-clo-51** *(opened 2026-10-06, CLOSED 2026-10-06)* — `(L-Apply)` / `(L-FnAbsent)` on
  `--native`: calling a function VALUE whose result is itself a function did not compile.
  `output_call_ref` set `fn_ref_context` for an argument whose parameter is a function and left
  every other argument with the CALLER's context — and a call whose result is a function is
  emitted inside that context, so `f(3)` spelled its `3` as `(3_i32 as u32, DbRef::NULL)`; and
  the absent arm answered `()`, because `write_typed_null_in` had no function arm.  The
  interpreter answered every cell.  **Fix.**  Each argument takes exactly its own parameter's
  context; the typed null of a function is `(0_u32, DbRef::NULL)`, as `default_native_value`
  spells it.  Guard
  `tests/scripts/a-function-value-that-returns-a-function-compiles-natively.loft`.

The walk's negative result: `(T-Chk-Lam)` held at every position an expected type reaches — the
body converts into τ (an integer into `float`, a variant into its enum, `null` into `τ?`, a narrow
tuple member, an early `return`) and refuses what a named return refuses.  Guards
`tests/scripts/a-lambda-body-converts-into-its-expected-return.loft`,
`tests/scripts/a-lambda-body-refuses-what-a-return-refuses.loft`.

## Deviations carried by closures.md until 2026-09-29

Closed entries moved here from the rules chapter's register (RELEASE.md § 5b), as written.

- **D-clo-48** *(opened 2026-10-05, CLOSED 2026-10-06; loft#1869)* — `(L-Fn)`: a closure could
  not capture a fn-ref local holding a CAPTURING closure — refused with the fn-ref struct-field
  message, since the closure record is the struct the capture lands in — and a captured fn-ref
  PARAMETER holding one lost its closure half and crashed.  Closed by storing a captured fn-ref
  as its d_nr plus a `<name>__clos` capture of its record: a shared heap capture, adopted or
  borrowed by `(L-CapOwn)` like a struct.  An adopted record runs its own cascade first (typed
  where the lambda is known, dispatched on the d_nr where it is a run-time fact); a record held
  through a captured fn-ref leaves with the record holding it, including each arm's record of a
  branch; pass confinement follows the capture.  The same arc routed a zero-argument call of a
  captured fn-ref through the call path every other arity takes (it was `Unknown function`).
- **D-clo-50** *(opened and CLOSED 2026-10-06; loft#1874)* — `(L-Escape)`: a fn-typed struct
  field held only ONE capturing lambda in the whole program — a second was refused (*"heterogeneous
  capture shapes per fn-ref struct field"*), even with the same captured shape — because the
  field's child record is laid out with one closure record's schema.  Closed by a UNION closure
  record per field: every lambda written into it shares it (its attributes are all their
  captures, a name captured as two types gets a slot per lambda), each build fills only its own
  lambda's slots and starts the rest empty, and a rebuild with another lambda releases what the
  old one held.  The same arc made native emit a fn-field read whose halves carry statements
  between them, which a field called straight off a call (`mk(5).f(1)`) produces once the
  struct owns a release.
- **D-clo-49** *(opened 2026-10-05, CLOSED 2026-10-06; loft#1877)* — `(L-Escape)` for a
  struct that holds a capturing closure, placed into another struct's field as a VALUE.  It was
  refused (*"field `h` would store a value of a type that holds a capturing closure"*).  Placing
  one was already sound once the closure record lived in its host's store (D-clo-47): a fresh
  or owned value moves its records into the field's store, and a copy of one the function does
  not own is refused by `(H-Copy-Refuse)`.  The OVERWRITE lost the displaced closure's adopted
  captures; it now binds the field's old records (`___oldrec_N`) after the right-hand side is
  computed and runs their cascades before the copy replaces them — closure releases only, the
  hooks staying `(H-Drop-Not)`'s.
- **D-clo-47** *(opened 2026-10-05, CLOSED 2026-10-05; loft#1867)* — `(L-Escape)` through a
  struct field.  A function could not return a struct whose field holds a CAPTURING closure: it
  was refused at compile time, while the same closure returned BARE kept its captures through the
  record's adoption (`(L-CapOwn)`).  Closed by building the closure record IN PLACE in the host's
  child-record slot (`OpChildRec`): the record lives in the struct's store, adopts its captures
  when the struct leaves the frame, and the struct's synthesized cascade runs the record's, so the
  struct owns what the closure adopted.  The same build serves a closure written into a struct
  received as an ARGUMENT: the record lands in the caller's store and leaves with it, so that
  refusal (#318's sink R2 for a fn field) went too.  A copy of such a struct is then judged by
  `(H-Copy-Refuse)` and a move by `(H-Spent)`, as for any type that owns a release.  Every
  release is emitted code: the runtime's own closure cascade was removed in the same arc
  (CODEGEN_METHOD.md § Ownership and copy semantics are emitted code).
- **D-clo-46** *(opened 2026-10-05, CLOSED 2026-10-05; loft#1862)* — `(L-CapRebind)` for the
  keyed kinds.  Every keyed whole-value rebind but a non-empty literal (loft#1447's mint) cleared
  and refilled the local's store IN PLACE, which the record read too: a closure built over
  `c = mk(5)` answered 9 after `c = mk(9)` on all five keyed kinds, both backends, for a call, a
  variable, a branch, a field, `[]` and a right-hand side reading `c`; and once `(O-Latest)` let
  the frame free the store the local named last, a record that left the frame read a released
  store.  The literal mint itself leaked: one store per extra rebind (it minted again over its
  own fresh store) and one per loop pass (a pass-confined record adopts nothing and is rebuilt
  without releasing a collection it displaces).  Closed by `Parser::keyed_rebind_mint` at every
  rebind spelling — asked by store identity against the records built so far, so only a store a
  record shares is left — and `rebound_capture_slots`, which releases a pass-confined record's
  build-time store at the local's scope end.  84 cells (6 shapes × 7 spellings × 2 backends),
  under strict stores and poison; loft2's 392-cell control for the five kinds and the pre-build
  half.  Guard `a-captured-keyed-local-keeps-its-store-through-every-rebind.loft`.
- **D-clo-45** *(opened 2026-09-28, CLOSED 2026-09-28; loft#1725)* — `(L-CapHeap)` with
  `(O-Latest)` for a capture bound from a JOIN (`c = f() ?? []`, a value branch) and ASSIGNED
  again after the build, in a closure that leaves the frame.  loft#1721 releases each arm by
  identity against the capture LOCAL, which after the reassignment names another store, so the
  shape was excluded — and the frame then freed every arm plainly: the escaped closure read a
  released store (`[2]` / `[2,2]` for `[3,1,2]`) and the reassignment's own store was never
  freed.  The local's deps cannot say which stores the build saw: a dep list is the whole
  body's, and the reassignment's store is on it.  **Fix.**  The build scan records the arms of
  the assignment that REACHED the build (`CaptureBuilds::join_arms_at_build`,
  `join_arm_stores`); each arm is released unless the RECORD's capture slot holds it
  (`reassigned_join_capture_slot`, guarded on the record having been built), and the later
  store is the frame's (`backs_an_adopted_capture`).  Only for ONE record that adopts the
  capture and leaves the frame: a record that stays is released by the frame, possibly before
  the slot is read.  Guard
  `tests/scripts/1725-a-reassigned-join-capture-keeps-the-store-its-record-holds.loft`.

- **D-clo-44** *(opened 2026-09-28, CLOSED 2026-09-28; loft#1715)* — `(L-CapHeap)` for a
  `vector<τ>?` local that holds null because of a VALUE — a call that answered null, a reset to
  null.  loft#1218 gives a null capture an ABSENT slot to share, but decided "does the local
  hold a store?" by whether it had a backing, and such a local has one: the closure copied the
  null handle and its appends were lost (`[1,3]` for `[1,2,3]`), and one built while the local
  was null that then escaped read a released store (`null`).  **Fix.**  While the local holds
  null at run time, the capture points it at an ABSENT slot in the backing it ALREADY names
  (`Parser::null_backing_home`), spelled as a projection of that backing so `@FR-O-Latest`'s
  walk records it — the record adopts the store the local holds on every run.  An append while
  the local holds null keeps its own fresh mint: after a rebind detaches a captured local, the
  backing IS the closure's store.  A mint in
  a second variable (the first attempt, measured by loft2) fixed the local cells and broke the
  escaping ones by exactly that: the dependency named the mint that parsed last.  Guard
  `tests/scripts/1715-a-null-that-arrived-as-a-value-shares-its-backing-with-a-closure.loft`.

- **D-clo-43** *(opened 2026-09-27, CLOSED 2026-09-27; found with loft#1700)* — `(L-CapScalar)` /
  `(L-CapHeap)` capture "the variable", which is the binding the name spells where the closure
  is formed.  A name several bindings spell — a second `for e` loop (`e#1`, loft#915), a bind
  after the first one's block ended (D-bind-67), a pattern's name — was offered to the lambda
  under each variable's OWN name, and the first one won: `for e in [1, 2] { … } for e in ["a"]
  { f = fn(s: text) -> text { "{e}{s}" }; … }` captured the integer binding's type while the
  value came from the text one, and the record read an integer slot as text — an interpreter
  panic in the store, a native type error, on every tree.  **Fix.**  The capture context offers
  each spelling at the binding it currently names (`Function::all_names_and_types`).  Guard
  `tests/scripts/1700b-a-closure-captures-the-binding-its-name-spells-now.loft`.

- **D-clo-42** *(opened 2026-09-24, CLOSED 2026-09-24; loft#1659)* — `(F-Ret)` for a capture a
  closure hands back from any exit but a bare tail.  loft#1485 made `fn(i) -> S { cap }` return a
  fresh copy, through the tail selector's capture leg; `{ return cap; }`, an early `return cap;`
  and an `if` whose arm is `cap` handed back the capture itself.  A caller that COPIES its result
  never noticed, but one that binds it as a borrow did: `f: fn(integer) -> S = g; s = f(1);
  s.v = 42.0` wrote `42` into `cap`, on both backends.  **Where (measured).**  Two readers of one
  question: `parse_return`'s record arm had legs for a view of a local and a projection into one
  but no capture leg, and `return_views_a_capture` asked whether a dep LOCAL views a capture, so
  an `if` whose value names `__closure` itself, with no local between, answered no.  **Closed** in
  both: `parse_return` asks `return_views_a_capture` beside `return_projects_into_local`, and a dep
  on the closure record is a capture.  Guard: the two write-through cells of
  `tests/scripts/1659-an-opaque-fn-ref-record-result-is-owned-once.loft`.

- **D-clo-41** *(opened 2026-09-24, CLOSED 2026-09-24; loft#1658)* — `(L-FnRef)` for a function with
  NO loft body: `g = env_variable; g("HOME")` answered an empty text on the interpreter, and
  `--native` answered the variable.  The same held for `store_memory` and `directory`, and for any
  native declared `pub fn name(…) -> T;`.  A silent wrong value on one backend.  **Where
  (measured).**  `State::def_code`'s `body_is_null` arm gives such a definition a frame and a bare
  `OpReturn`.  A direct call never enters it, because `generate_call` emits `OpStaticCall` itself,
  but a function value jumps to the definition's code position.  So the native never ran, and the
  call answered whatever the frame held.  **Closed** at the one place a function value reaches a
  definition, `State::fn_call_ref`: a bodiless target runs in place (`fn_ref_native`) on the
  arguments the call pushed, exactly as `OpStaticCall` runs it (`invoke_native`, `static_call`'s
  own tail).  The `&text` work buffers the call site pushed for the widest candidate of the value's
  type are dropped: a native takes none, except a text producer that exists only as a `_dest`
  variant, which takes one as its destination and answers a `Str` into it, as a loft text callee
  does.  Measured: 40 000 calls through function values in a loop, plain and `_dest` natives with
  text and integer arguments and results, 0 mismatches on both backends.  Guard
  `tests/scripts/1658-a-native-called-through-a-function-value-runs.loft`.

- **D-clo-40** *(opened 2026-09-23, CLOSED 2026-09-23; loft#1642)* — `(L-FnAbsent)`, and @C66: a
  production program never aborts on a user-attributable edge.  Calling a `vector<fn(…)>`
  element read out of range panicked the interpreter (`fn_call_ref: d_nr=… is negative`) and hit
  `unreachable!` on `--native`, with or without `??`.  And the two ways to ask about the absence
  disagreed: `g != null` was refused while `fs[9] ?? double` was accepted, then panicked on the
  interpreter and did not compile on `--native` (the null test emitted as `if <fn-ref tuple>`,
  the fallback as a bare `i64`).  Owner ruling 2026-09-23: a function type stays NON-nullable
  (`(N-Opt)` unchanged) — `??` on a fn-ref is refused like `!= null`, and a call through the
  absent function answers its return type's null.  The interpreter tests the fn-ref's `d_nr`
  after the arguments and, when absent, drops them and pushes the typed null
  (`generate_call_ref`); `--native`'s dispatch `match` answers the same null in its catch-all
  arm.  `LOFT_NO_ABSENT_FNREF=1` removes the interpreter's test.  Guard:
  `tests/scripts/1642-calling-an-absent-function-answers-null.loft`.

- **D-clo-39** *(opened 2026-09-23, CLOSED 2026-09-23; loft#1636)* — `(L-CapScalar)` for a closure KEPT from one
  loop pass.  The closure record local (`___clos_N`) is minted once per frame, and each pass
  rebuilds it IN PLACE.  So a fn-ref kept from an earlier pass in a local declared outside the
  loop holds the same store, and reads the LATEST pass's captures:
  `for i in 0..2 { f = fn() { i * 10 + 1 }; if i == 0 { g = f; } }` answers `g() == 11` for
  `1`, on both backends, with no diagnostic.  Building the closure straight into the outer
  local is right, and collections of capturing closures are refused (#318), so the reach is a
  pass's fn-ref kept in an outer local.  The contract is settled; the open part is the
  mechanism: a record that escapes on SOME passes needs a store of its own per build, released
  by whoever kept it, or at the pass end on a pass where nobody did.
  **CLOSED 2026-09-23 — `(L-CapKeep)`.**  Which pass was kept is a per-run fact, so the frame
  asks it at run time, by store identity, at the three moments it would let a record go
  (`scopes::closure_keep_set`; `OpFnRefClosure` reads a fn-ref's closure half for the test):
  the build rebuilds in place only where no other fn-ref of the frame names the record, and
  otherwise hands it to that name and mints a new one; the end of the block holding every
  mention of a fn-ref releases what it holds unless another name kept it
  (`Scopes::closure_keep_pass_end`), so an unkept pass releases at its own `}` — decided
  2026-09-23 over "at the next rebuild", which kept every pass's captures one pass too long
  and put the last one's release after the loop; a captured literal's backing is handed
  over with it at the literal's re-mint, which runs ahead of the build; and a rebind or a
  scope's end releases a closure only where no other live name — a fn-ref, a record local, a
  `&fn(…)` parameter's caller — holds the same store, so of several names exactly the last
  releases.  The matrix found the class wider than filed, all of it the same cause:
  - two names for ONE record released it twice at the end, the second through a freed store
    (`g = f`, kept on the last pass: `D71` twice, a use after free under `LOFT_STRICT_STORES`);
  - a closure a CALL returned (`f = mkf(i)`, the workaround this entry named) answered right
    and leaked every pass nobody kept, since `(L-CapOwn)`'s rebind release declined wherever
    a second name might share the record;
  - a record written through a `&fn(…)` link on one pass was taken as delivered on every one,
    so the pass that was not delivered leaked.
  Every fn-ref local of such a frame is set to null at the function's head, so each name the
  tests compare has a dominating bind (SLOTS.md § the reserve does not initialise).  Guard:
  `tests/scripts/1636-a-closure-kept-from-a-loop-pass-keeps-that-pass.loft`.

- **D-clo-38** *(opened 2026-09-23, CLOSED 2026-09-23; loft#1624)* — `(O-Buffer)` for a
  collection `??` whose chosen arm is a CAPTURE.  A `vector<T>` return is delivered into the
  store the CALLER owns, on every arm; the capture arm was delivered on none.  A capture read
  is `OpGetDbRef(__closure, off)`, and `materialize_vector_arms_collect` had no leg for it —
  not the `Var` leg, not `is_projection_op`, and the generic `Call` leg finds no hidden `__ref`
  to substitute — so the function handed back the closure's own store.
  **D-clo-7's own closing text is what this falsifies.**  It recorded *"a collection `??` over a
  capture turned out never to hand the capture back at all — its chosen arm is COPIED into the
  caller's `__retbuf`"*, and closed on that premise.  Measured 2026-09-23 on `origin/main`:
  `g = fn(q: vector<integer>?) -> vector<integer> { q ?? cap }`, then `a = g(absent)` and
  `cap[1] = 77`, reads `a[1] == 77` — the caller holds the capture, not a copy.  The premise was
  never measured, and no cell could disturb it: the oracle beside D-clo-7 asks whether the
  capture is RELEASED twice, and an alias releases nothing.  An `OPEN: 0` is only as strong as
  the questions its oracle asks (README § the register).
  Its second face needed loft#1618's `.base()` widening to appear and is a release rather than an
  alias: with the sibling arm delivered and this one not, one return carries two provenances, and
  the caller — which cannot tell them apart — releases the capture.  `len(cap) == 0` after a loop
  of calls, every later read null, both backends, no diagnostic.
  **Closed** by giving the capture read the leg the rule already described: it is a projection
  out of the closure record exactly as `OpGetField` is one out of a struct, delivered on the same
  terms, and the closure keeps its own store — so nothing is freed at the arm.  The copy is what
  every sibling arm already pays.  Guard
  `tests/scripts/1624-a-captured-default-arm-is-delivered-into-the-buffer.loft`, whose `c4` is
  the alias cell and fails on `origin/main`.

- **D-clo-37** *(opened 2026-09-22, CLOSED 2026-09-23; loft#1610)* — `(L-CapOwn)` for a closure over a LOOP-BODY
  vector.  The vector's backing is minted at the function's head and reused on every pass, and
  the capture is a `DbRef` to that backing's slot.  So the previous pass's record, when its
  rebuild releases it, walks the NEW pass's vector, and the backing's own rebuild releases the
  old contents too.  `for i in 0..2 { w = [mk(70 + i)]; f = fn() { len(w) }; … }` releases `71`
  three times, identical on both backends.  The cure needs a decision: either the record dies
  with its loop-body fn-ref, or a captured loop-body vector gets a backing of its own per pass.
  ⚠ **NARROWED 2026-09-23 — the CONFINED record is closed.**  `(L-CapOwn)` frees a captured
  store "by whichever of the two outlives the other", and the unit is the captured local's
  SCOPE, not the function.  A record built in a loop body into a fn-ref local that appears
  nowhere outside that loop, and there only as a callee, dies with the pass.  So it outlives
  nothing it captured: it BORROWS every capture (`strip_borrowed_capture_walk`), and the frame
  keeps its own release at the local's scope end, exactly as the no-closure spelling does.
  `pass_confined_records` computes the fact once into `CaptureBuilds::pass_confined`, and both
  deciders read it: `record_adopts_capture` for the record and `capture_adoption_owns_free` for
  the frame.  So suppressing and adopting stay one decision.  The class was wider than filed: a
  loop-body RECORD capture (`M70 F70 M71 D71 F71 X D71`), a FUNCTION-scope capture rebuilt each
  pass (`D70` three times) and a `break` (`D70` twice) had the same cause, and all four read
  exactly once, at the scope end, on both backends
  (`tests/scripts/1610-a-closure-confined-to-a-loop-pass-borrows-what-it-captured.loft`).
  **Still open:** a record that is NOT confined still adopts through a backing the next pass
  reuses.  Three shapes: a closure passed as an argument inside the loop (`run(f)`, or inline
  `run(fn() { len(w) })`: `D70 D71 … D71 D71`), whose callee may keep it, and a record held by a
  local declared OUTSIDE the loop (`g = fn() { len(w) }` in the body), which really outlives the
  pass.  The first two need the callee's retention (a `&` parameter, a returned fn-ref) read,
  and the third needs the per-pass backing the original entry names.
  **CLOSED 2026-09-23 — the ADOPTING record takes the store with it.**  The per-pass backing
  covers all three shapes, so the callee's retention never has to be read.  An adopting record
  may outlive the pass, and from its build on the store is the record's.  So the frame's holder
  lets go at the build (`Scopes::adopted_backing_detach`): a collection's literal backing
  (`__vdb_N`) becomes the sentinel, and so does a struct capture's pooled call buffer
  (`__ref_N`, guarded by store identity).  The next pass's literal or call then mints a fresh
  store, and every frame release of the holder finds nothing.  Each record releases what it
  adopted when its rebuild displaces it, or at the end: `M70 F1 M71 D70 F1 X D71` for `run(f)`,
  inline and `keep(f)`, and `… F1 F1 X D71` for a local declared outside the loop.  (Since
  `(L-CapKeep)`, a pass no other name kept releases at its own `}` instead: `M70 F1 D70 M71 F1
  D71 X` for `run(f)` and inline; a local declared outside the loop is unchanged.)  The record
  capture exposed one more hook-order defect.  Loft#1483's hookless free of a displaced capture
  ran BEFORE the rebuild's snapshot cascade, which then read the store it had freed.  That free
  now stands down wherever the capture's type owns a droppable, because the snapshot releases
  it, hook first.  The guard gained seven cells (`c7`–`c13`).

- **D-clo-36** *(opened 2026-09-22, CLOSED 2026-09-23; loft#1609)* — `(L-CapOwn)`'s hand-over
  for a record that LEAVES its frame covered the store and not the HOOKS.  The caller's fn-ref
  was released by `OpFreeRef`, whose store cascade frees the captured vector, and no hook ran.
  The hook cascade is per lambda, and which lambda a fn-ref value holds is a run-time fact.
  Closed with a dispatch on that fact: `OpDropFnRef(f)` runs the cascade of the record
  `f`'s `d_nr` names (`Data::closure_drops`), just before the free, wherever the fn-ref is
  released without a local record that releases itself.  On native the arms are the fn type's
  `fnref::dispatch_arms`, the set a call through it dispatches over.  The matrix found two
  more releases of the same kind:
  - a REBIND of such a fn-ref released the displaced closure nowhere, store included.  It is
    released after the new value is built (`Scopes::fnref_call_rebind`), and a rebind that
    hands the same closure back releases nothing (`OpFnRefDetachShared`);
  - the frame's release that stands in for a closure built in ONE ARM
    (`free_unless_record_built`) freed the store without the hook.  It now runs the owner's
    hook, once per store.
  Guard: `tests/scripts/1609-a-closure-that-leaves-its-frame-runs-its-captures-hooks.loft`.

- **D-clo-35** *(opened and CLOSED 2026-09-22, loft#1606)* — a closure over a value whose type
  owns a droppable ran the hook on the wrong record, twice, or not at all, on both backends:
  `w = [mk(61)]; f = fn() { len(w) }` ran `D3` for `D61`.  Four mechanisms:
  - the fn-ref's free released the closure store BEFORE the record's own drop cascade, which then
    read a freed record — the record now takes the fn-ref's turn in the sweep just ahead of it
    (`Scopes::register_binding`);
  - a captured VECTOR wears its element's `Reference` spelling (`closure_attr_type`), so the
    cascade released one element-typed record at the vector's slot — the parser now notes the
    shared-vector attributes (`Parser::closure_shared_vectors`) and the cascade walks them
    through `OpGetDbRef` (`cascade_shared_vectors`);
  - in a block the frame released the captured vector at its own end as well —
    D-heap-22's release now stands down for a capture the record adopted
    (`capture_adoption_owns_free`);
  - two records over one store each walked it, because `mark_borrowed_captures` decides the
    borrower after the cascade exists — the borrower's walks are now scrubbed from its cascade
    (`strip_borrowed_capture_walk`), the hook-side half of `(L-CapOne)`.
  Found with them: the rebuild snapshot `__disp_N` was swept after a `fn_ref_with_closure`
  block's `FnRef` tail (E0425 / E0308 on native, a garbage fn-ref on the interpreter) — it is
  homed at the function's scope now — and a snapshot counted as a store ADOPTER, which made the
  frame free the capture under the live record.  Guard
  `tests/scripts/1606-a-closure-releases-what-it-captured-once-hooks-first.loft`.

- **D-clo-34** *(opened 2026-09-09, CLOSED 2026-09-09, loft#1489)* — `(F-Ret)` did not hold for
  a COLLECTION a lambda hands back out of its CAPTURE.  `fn() -> vector<S> { q }` and
  `fn() -> vector<S> { e = q; e }` gave the caller a view of the enclosing frame's own vector, so
  appending to one call's result grew `q`.  The RECORD former of the same question was closed by
  loft#1485; the collection former had no capture leg in its delivery selector at all, and the
  bind form was `(B-Copy)`'s [binding.md](binding.md) D-bind-31 rather than a return question.
  **The filed blocker was real and was not the cure.**  A capturing lambda's return buffer IS the
  tail's own local by pass 2 — the promotion renames it there — so a per-arm copy into the buffer
  copies a value into itself, and both collection deliveries were built and measured INERT
  against exactly that.  What the reading missed is that `e = q` is a BIND: fix it and the tail
  owns a store of its own, so the return needs no delivery.  Only the BARE tail `{ q }` binds
  nothing, and that one takes the same capture leg `classify_reference_delivery` has carried
  since loft#1485 — reached ABOVE the empty-`ls` branch, because a bare capture tail publishes no
  dep at all on pass 1.
  The caller's side is where it reads: `r: vector<integer>["g"]` becomes `r: vector<integer>`
  with an `OpFreeRef(r)` beside it — the caller owns its copy, which is what `(F-Ret)` asks for.
  Guard `1489-a-capture-is-bound-and-returned-as-a-whole-value.loft`; the two cells
  `1485-…` had frozen at the wrong answer now assert the right one, and five other capture
  guards changed EMISSION with no cell moving.

- **D-clo-33** *(CLOSED 2026-09-09, loft#1476)* — `record_leaves_frame` is one static answer to
  a per-run question, so a closure record the return delivers on SOME path was exempt from the
  frame's free on ALL of them, and the runs that dropped it leaked the record and the capture its
  cascade would have taken (the function emitted no frees at all).  Closed by putting the release
  INSIDE the arms that do not hand it out: the arm IS the path, so no runtime witness is needed
  and nothing escaped holding the record there.
  Where several records SHARE a store the release takes a second half.  Each of them OWNS — none
  is freed by this frame, so no cascade runs in it — and a plain free on the one left behind
  would follow its capture slots into the store the DELIVERED record still holds.  Those slots
  are NULLED first, so the cascade finds nothing: the record's own store is reclaimed and the
  capture stays for whoever escaped with it.  **That is what retires the static owner pick for
  such a group** — `(L-CapOne)`'s "exactly one record cascades, and it is the one that escapes"
  becomes true by construction instead of by a marker chosen at compile time, which is the answer
  the multi-adopter case could not get any other way.  Guard
  `1476-a-record-delivered-on-some-paths-is-freed-on-the-others.loft` (one, two and three records
  over one store, both delivery directions).

- **D-clo-32** *(closed 2026-09-09, found while taking loft#1474's matrix over)* — the walk that
  decides which captures are built CONDITIONALLY recognised `if`/`match` arms and loop bodies,
  and read a build standing after them as straight-line.  An early `return` takes everything
  after it off that line: `if p { return |…| e.a; } return |…| d.a;` builds the second closure at
  the block's top level, so the frame gave its release away to a record the early-return run
  never made and the capture leaked, one store per call.  Closed by walking a statement SEQUENCE
  in order and treating everything after an operator containing a `return` as conditional — the
  same bound `(L-CapOne)`'s terminating-arm clause draws from the other side.  Over-approximating
  on purpose, which is what this walk's own contract asks: it costs a run-time test, while
  under-approximating strands the store.  Cell `explicit_returns` in
  `1474-a-branch-of-lambdas-delivers-the-arm-that-ran.loft`.

- **D-clo-31** *(closed 2026-09-08, loft#1477)* — `returned_closure_records` decides which
  closure records a return DELIVERS, and it had two decoders: the tail walks a stack that reads
  a `Value::FnRef`, while every `Value::Return` routed through `collect_return_sources`, whose
  arms answer in VARIABLES and have no `FnRef` case at all.  A capturing lambda is not a
  variable, so `return fn() { … }` written straight out contributed nothing, the record was
  absent from the delivered set, and the frame freed what it had just handed over — the caller
  read a released capture (`null`, both backends, exit 0).  The tail path would have caught it
  but only reaches a block's LAST operator, so an explicit `return` standing in an `if` arm took
  the blind route.  Closed by giving that route the missing spelling.  `(L-CapOne)` also gained
  its terminating-arm clause here: the same shape over ONE local left the two records sharing an
  owner, because they are never in opposite arms.  Guard
  `1477-an-explicit-return-of-a-lambda-keeps-its-capture.loft`.

- **D-clo-30** *(closed 2026-09-08, loft#1473)* — `(L-CapOwn)`'s single owner was picked for
  every group, including records that CANNOT COEXIST.  Arms of one branch each build a record
  over the same store; the marking demoted all but one to a borrow, and on the run that built a
  demoted one the frame had already given its free away to a record that run never made — a
  use-after-free the plain run cannot see, because the released store still holds its bytes and
  the answer comes out right.  Closed by giving the rule its coexistence condition,
  `(L-CapOne)`: an exclusive group owns entirely and the frame's conditional release stands down
  for ANY member being present.  The marking and the release read one predicate, since a record
  left owning by one and unnamed by the other frees the store out from under that run's cascade.
  Guard `1473-mutually-exclusive-closure-builds-each-own-their-store.loft`, whose control is the
  two-sequential-`if`s shape that must stay single-owner.

- **D-clo-24** *(closed 2026-09-07, loft#1440)* — two closures over ONE store both adopted it,
  and their deaths are independent: the record left behind released what the escaped one still
  held.  Closed the way `(L-CapOwn)` says — among the records that adopted a store exactly one
  keeps it, the one that LEAVES the frame, and the rest borrow; where none leaves, the first
  keeps it, which is the single-record case unchanged.  The grouping is by the STORE a record
  adopted, not by the capture's name: a local assigned between two builds gives its two records
  different stores, and a name-keyed group made one borrow what the other never held.  Guard
  `1440-one-store-has-one-owner-among-two-closures.loft`.

- **D-clo-26** *(closed 2026-09-07, loft#1446)* — the same rule applied correctly still left a
  use-after-free where the shared local is REASSIGNED after the build: the frame kept its own
  free there (`capture_adoption_owns_free` declines to suppress it, loft#1324/#1388), and that
  free reached the store the escaped record holds rather than the one the local now names.
  Closed on the currency `@FR-O-Witness` names, store IDENTITY: a literal BUFFER holds one store
  for its whole life where a capture's NAME covers two, so the adoption is recorded against the
  buffer (`CaptureBuilds::buffer_adopted`) and the frame's release is decided on it
  (`escaping_record_holds_buffer`).  The runtime test the arm used to emit cannot express the
  question — `OpFreeRefIfDistinct(buffer, local)` compares against the LOCAL, which after a
  rebind names the other store, so the guard read "distinct" and freed exactly what the escaped
  closure was reading.  **The filed shape was wider than the defect:** it was reported as needing
  two closures with one escaping, and ONE closure reproduces it, so loft#1440's grouping is not
  involved.  Guard
  `1446-a-capture-reassigned-after-the-build-is-freed-by-store-identity.loft`.

- **D-clo-28** *(closed 2026-09-08, loft#1443)* — `(L-CapOwn)` says the record that LEAVES its
  defining frame takes the release over, and the code recognised exactly one way of leaving: a
  RETURN.  A `&fn(…)` link is a second, and loft#1443 opened it — before that the parameter did
  not compile — so the callee freed the record it had just written out and the cascade took the
  capture with it; the caller then called a closure over `0xDEADBEEF`.
  `scopes::record_leaves_frame` had reserved the place for it in as many words (*"when it is
  implemented this predicate gains a second source and must be told"*) and the implementing
  change did not tell it.  Closed by reading the link writes the way `returned_closure_records`
  reads the returns — the records the assigned value YIELDS, on every arm — at the three sites
  that each ask "does this leave the frame": the heap sweep, the fn-ref sweep whose free
  TRIGGERS the cascade, and `record_leaves_frame` itself.  Two refinements the return route does
  not need, because a return ends the frame and a link does not: a write DISPLACED by a later
  write to the same link in the same operator list delivers nothing and is the frame's to free
  after all, while an `if`'s two arms are separate lists and both deliver.  The source
  resolution is one home (`closure_records_of_source`) for both routes.  **The guard was green
  over the live defect**: all 13 cells of
  `1443-a-closure-written-through-a-fn-parameter-link.loft` pass on the broken build, because a
  freed arena slot still reads back the bytes it held; `LOFT_POISON=1` fails 8 of them, which is
  the nightly gate that caught it.

- **D-clo-29** *(closed 2026-09-08, loft#1464)* — `(L-CapOwn)` says a captured heap store is
  freed ONCE, and where the closure BUILD sits inside a conditional block it was freed ZERO times
  on the path that skips the build.  The frame gives up its own release in favour of the record's
  cascade (`capture_adoption_owns_free`), but the suppression is decided from the CAPTURE
  relation — a static fact about the function — while the cascade that replaces it happens only
  if the build EXECUTES.  Struct and vector captures leaked, text did not (its own free path is
  separate); a zero-iteration loop body is the same shape.  Not a link question: it reproduced
  with no `&fn` anywhere.
  **The filed scope was the narrow half.** Measured, the same sentence also covered a `match`
  arm, a conditional nested two deep, a record that ESCAPES the frame, a capture REASSIGNED after
  a conditional build (whose suppression runs through the owner witness instead), two captures in
  one build, and — the cell that says the fix cannot be keyed on "some record was built" — one
  record PER ARM, where `(L-CapOwn)`'s single owner is picked statically and the arm that builds
  only the BORROWING record still owes the store.
  Closed by keeping the frame's release there and making it conditional on the OWNING record
  existing.  The record local is the witness: `emit_lambda_code` inits it to the empty slot and
  the build is the only thing that mints into it, so *"a record is there"* and *"the cascade that
  replaces this free will run"* are the same fact — `@FR-O-Witness`'s currency, a fact only the
  run knows, read off a slot at the moment the answer is needed.  Which record that is comes from
  the same grouping the borrow-marking reads (`capture_store_adopters` + `adoption_owner_index`,
  one home), because naming an adopter the marking made BORROW would decline the frame's free in
  favour of a cascade that stops at that attribute.  The guard runs BEFORE the record's own free:
  the two backends do not agree on what a freed slot reads back as — the interpreter leaves it
  standing, `--native` nulls `store_nr` — so a test placed after it declines on one and
  double-frees on the other.  Guard
  `1464-a-capture-built-in-a-branch-is-released-on-the-path-that-skips-it.loft`.

- **D-clo-27** *(opened 2026-09-08, CLOSED 2026-09-12, loft#1447)* — `(L-CapHeap)` says a rebind
  is not a mutation-through for a captured **struct** as much as for a vector, and the DENSE
  spelling breaks it: `d: C = C{a:5};
  out = fn() { d.a }; d = C{a:9}` answers 9 on both backends where its nullable twin answers 5.
  A dense local has no literal buffer — the literal is built straight into it and the rebind
  re-mints through `OpDatabase(d, …)`, which reuses the slot's store IN PLACE — so one store
  exists and the record's `DbRef` still names it.  Upstream of every free, so nothing is freed
  twice and no instrument fires; the in-place re-mint is deliberate (it is what keeps a loop from
  allocating per pass), and what is missing is that a local a record has ADOPTED cannot take it.

  **CLOSED 2026-09-12.**  Re-measured on both backends: the dense `d: C = C{a:5}` now answers 5,
  matching the nullable twin this entry named as the right answer.  The control that says the cure
  did not simply freeze every capture is the OTHER half of `(L-CapHeap)` — a mutation-through
  (`d.a = 9`) still reads 9 inside the closure — so the rebind stopped being read without the
  read direction being lost.  ⚠ **The cell was unguarded when it closed.**  The keyed guard
  `1447b-…` carries a `struct_control` in the INFERRED spelling (`s = S{…}`), which this entry
  measured at 5 while the dense one answered 9 — the same notion in two lowerings, one of them
  covered.  The dense cell and its mutation-through control are now cells of that file, each
  mutation-tested to fail on both backends.

- **D-clo-25** *(closed 2026-09-07, loft#1444)* — "which record leaves the frame" was answered
  from the declared return type's `DepEntry::CalleeFrame`, which is published once per LAMBDA
  and overwritten, so wherever a function builds more than one it named the last one BUILT
  rather than the one the return delivers.  Two consumers read it for two questions — *is this
  fn-ref handed out, so its closure store must not be freed* and *which record outlives the
  frame* — and both were answered about the wrong record whenever the escaping closure was not
  written last.  Closed by asking the VALUES instead: the free-suppression also treats a fn-ref
  that is a RETURN SOURCE as handed out, and the ownership question reads
  `returned_closure_records` — the records named in RETURN POSITION, off the tail and off every
  `return`.  Guard `1444-the-returned-closure-is-the-one-that-keeps-its-capture.loft`.

## The closure record closures.md's OPEN line carried until 2026-10-05

`D-clo-50` (opened and CLOSED 2026-10-06, loft#1874); `D-clo-48` (opened 2026-10-05, CLOSED 2026-10-06, loft#1869); `D-clo-49` (opened 2026-10-05, CLOSED 2026-10-06, loft#1877); `D-clo-47` (opened and CLOSED 2026-10-05, loft#1867); `D-clo-46` (opened and CLOSED 2026-10-05, loft#1862); `D-clo-45` (opened and CLOSED 2026-09-28, loft#1725); `D-clo-44` (opened and CLOSED 2026-09-28, loft#1715); `D-clo-43` (opened and CLOSED 2026-09-27, found with loft#1700); `D-clo-42` (opened and CLOSED 2026-09-24, loft#1659); `D-clo-41` (opened and CLOSED 2026-09-24, loft#1658); `D-clo-40` (opened and CLOSED 2026-09-23, loft#1642); `D-clo-39` (opened and CLOSED 2026-09-23; `D-clo-38`, loft#1624, opened and CLOSED the same day; `D-clo-36` and `D-clo-37` opened 2026-09-22 with `D-clo-35` and CLOSED 2026-09-23; `D-clo-27` closed 2026-09-12).

## `D-Cap-WholeNull` (loft#2949), closed 2026-12-22

A closure's whole write to a captured `S?` or `E?` was lost where either side was null: the write
copied into the shared record, and neither a null nor a first record can be said that way.  Closed
by P17-R1 (one cell per name a closure writes), which ruling A of stage 2 extends to every closure
over the name: the variable lives in a cell record `__cell_opt_rec_<type>` holding the tagged slot
a nullable field has, so the field's write and read paths serve it.

Building it met five defects beside it, each on released `main`:

- a place inside a captured record was no place to the view walk, so `x = h[0]!; h[0] = h[1]!`
  inside a closure swapped nothing (`use_analysis::captured_place`);
- a closure's CALL was no write to a bind held across it (`view_walk`, `closure_written`);
- a literal written to a captured slot read the slot it had already begun to fill
  (`capture_slot_place`);
- a `??`, `if` or `match` arm that is a captured record was released by the slot write that copied
  it (`nullable_slots::captured_arms`);
- a `??` temp handed out of an arm was released in it where the callee takes several buffers, no
  closure involved (`insert_free::scope_free_op_var`).

## `D-Cap-ArmAlias` (loft#2954), closed 2026-12-22

`(B-Copy)` did not hold for a captured record an ARM hands over.  `x = if c { d } else { … }`, a
`match` arm and a `??` in a closure bound `x` to the captured record itself, so a write through
`x` changed the variable and a write of the variable changed `x`; a droppable one was bound
without `(H-Copy-Refuse)`'s refusal.  Both backends, nothing said.

`D-clo-34`'s companion D-bind-31 gave the plain bind its copy and asked only whether the capture
was the WHOLE right side.  The scope pass copies an arm that is a variable and does not count a
captured read as one.  The parser now walks the value's tails, the subject a `??` binds
included, and the read of a cell a closure writes.

The copy is named as the construction it is.  Under a name of its own no reader took it for one,
and a local that had built a record and was then bound from a capture leaked what it held: true
of the plain bind as well, on the released build.

## `D-clo-54`, the part a call decides (loft#3031, loft#3032, loft#3234, loft#3235), closed 2026-12-28

`(L-CapOwn)` picked no owner for the answer of a call that hands back the closure it was given on one
run and makes one on another: `either(c, n)()` leaked where `n` was a parameter, was captured or wrote
what it captured, and `h = either(c, f)` with `f` a parameter was released twice.  A lambda that
answers a closure it captured was released twice.  Three cures by code were measured first: a flag
beside the closure (a run-time mechanism), a copy of the given closure (told from the original where it
writes), and a second body per caller (the same question again at a call through a function value).  The
owner chose the refusal (@C219): each function answers one kind, and a call through a function value
always answers the caller's own.

With that said, the rest had an owner the text names: `back(h)` is `h` (`given_closure.rs`), each arm of
`f = if c { f } else { made(2) }` is an assignment or nothing, and `same(h())` hands on a closure of no
name.  That last one was released twice while the cure was built, and 1,014 cell runs did not show
it: the argument was a local or a call by name in every cell.

## A captured keyed local rebound outside the closure, before loft#1447

`e =
[Row { k: 1, v: 51 }]` over a captured `hash` / `sorted` / `index` REFILLS the existing store
rather than minting one, so the closure reads the reassigned value where the vector and struct
spellings read the build-time one. Both are "the closure kept its `DbRef`"; what differs is
whether a rebind mints. Measured on all three keyed kinds, both backends, and unchanged by
loft#1324's fix — the store-lifetime half is correct either way, so this is a contract question
rather than a leak, and it is open.

## `D-clo-57`, `D-clo-58` and most of `D-clo-54`, closed 2027-01-01

Measured on main @ 3effb36abe, interpreted and with `--native`, under `LOFT_POISON=1` and the leak check.

- **D-clo-57** (loft#3011, loft#3012), `(L-CapWrite)`: a write through a captured link to a scalar or a text field is
  refused, and the message names the way out.  Guards: `L-CapLink/3012-a-write-through-a-captured-link-to-a-scalar-is-refused`,
  `L-CapScalar/3011-a-link-to-a-text-field-is-captured-as-the-text-it-reads`.
- **D-clo-58** (loft#3016), `(L-CapHeap)` with `(B-Copy)`: a returned closure over a plain bind of a place in a
  parameter's value keeps what it read.  Guard: `L-CapOwn/3016-a-captured-bind-of-a-parameters-place-is-a-copy`.
- **D-clo-54** (loft#2929, loft#3002): each form its text named answers right and leaves nothing behind — the closure
  returned while the frame reads the captured value, the captured name given another value after the build, two
  closures of one pass in opposite arms, a struct moved on after the loop, and a local that a branch gives a call's
  closure or a lambda.  Guards: the `2929…` and `3002…` cells of `L-CapOwn`.  What stays open is the order of two hooks.
