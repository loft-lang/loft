<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P4 S7 — a call through a function value owns its answer

**Status: step 1 built, step 2 in progress (lambdas copied; six kept, and minting exits left); step 3 built for vectors (the owned parameter call, loft#2922); step 4: 4a and 4b built, 4c built over the rules — the attic's two programs left (B = 12) — then the removal; step 5 left.**  The step that removes M11 (RUNTIME_LIFETIME.md § What M11
answers): `fnref_bufs`, `fnref_calls`, `release_fnref_bufs`, `fnref_borrowed_return`,
`disown_fnref_buf`, `hand_up_returned` and the hand-up leg of `OpFreeRefOrHandUp` in the
interpreter; `loft_fnref_minted`, `_hold`, `_buf`, `_mint`, `_adopt` and `_release` in the C
runtime, their emitters in `src/c/fnval.rs`, `src/c/body.rs` and the `par` workers
(`src/c/body/par.rs`); the port's twins of each.

## The invariant

**The body a function value names answers, on every exit, the store of the caller's return
buffer.**  A call through a value then has one static answer: the caller owns its buffer, and
the buffer is the result.  Nothing is compared, stamped or handed up at run time.

## What the probes show

[`a1-returned-values-never-alias.loft`](probes/p4s7/a1-returned-values-never-alias.loft) and
[`a2-exits-outside-the-buffer.loft`](probes/p4s7/a2-exits-outside-the-buffer.loft), both
hand-computed and measured on both backends (`1 2 0 0 0 | 11 22 33 44 55`, `2 3 7 0 7`):

- **A returned value never aliases its source**, through a direct call or a value: a write
  through the result leaves the argument and the capture as they were.  So a copy at an exit
  is not observable, and the copy the convention adds changes no answer (C122: the contract is
  the semantics).
- **A lambda answering its capture already copies into its buffer**
  (`materialized_view_return` in `n___lambda_main_0`).  Captures need nothing new.
- **A named function taken as a value borrows**: `proj` is `-> In["p"]`, `whole` is
  `-> H["p"]`.  Today the call's bind copies (`CopyRefOrNull`), and whether it may then free the
  source is the per-run marker `fnref_borrowed_return`.
- **Three exits answer a store outside the buffer:**
  - a parameter answered whole or by projection (`proj`, `whole`, `pick`'s first arm);
  - a returned local whose bind is a call handed another buffer (`local`: `r = mk(n, __ref_1)`
    where `r` is the hidden buffer itself);
  - an arm of a choice that mints into its own temp (`pick`'s second arm, `__ref_1`, released
    after by `OpFreeRefIfDistinct(__ref_1, __ret_1)`).

## How many

Over the corpus (`scripts/corpus_files.sh`, `introspect`), the functions named as a value
without a closure, one per program and definition: 535 answer a scalar, 56 a text, 16 a text
that borrows a parameter, 222 a heap value that borrows nothing, and **66 a heap value that
borrows a parameter (32 programs)** — the value bodies step 1 adds.  The function type of the
value carries the borrow (`reference(909, deps { items: [0] })`), so the count reads it there.

## The build

1. **The value body.**  A definition taken as a value is compiled, for that use, as the
   twin that answers in its buffer: `variants::copy_variant` over every parameter its return
   names (P4 S5's `Assumption::Copied`, registry key `(def, mask)`), so a parameter exit copies
   into `__retbuf`.  `FnRef` names that twin; a direct call keeps the shared body.  A function
   whose return names no parameter is its own value body.
   The site is `Parser::fn_value_def` (`src/parser/place_values.rs`), which already names a
   twin for a value of a place-returning function (`__pv_<name>`); the copy body is a second
   twin kind there.  `copy_variant` runs on the IR after parsing, so the parser names the
   twin and the variant pass gives it its body.
   *Record (2026-12-16) — built.*  The parser names `__vb_<name>` (a body calling the origin)
   for a function that is not a lambda, has no `&` parameter, was not compiled by another
   load, and answers a record whose deps name a visible parameter;
   `variants::fill_value_bodies` refills it with the origin's body and `copy_body` before the
   scope pass (`LOFT_NO_VALUE_BODY=1` names none; `LOFT_VALUE_BODY=report` prints each).  The
   port mirrors it in `scope_variants::fill_value_bodies`, finding the origin by the name.
   The runtime half (M11) still stands: the caller copies the answer from its own buffer.
   Measured: the language suite on both backends (4684 runs), the scope gate on the 25
   programs with a borrowing value (no new difference against the switch off), lil_check on
   those programs and on the cell `F-Return/a-function-value-that-answers-its-parameter-…`.
   Lambdas are left to step 2: their body is only called through a value, so it is rewritten
   in place rather than twinned.
   *Record (2026-12-16) — a leak in this step.*  The value's function type still named the
   parameter, so the caller read the copy as a borrow and released nothing: 1000 calls through
   `g = proj` held 1000 stores, which only a lowered ceiling shows (the cell now carries
   `@STORE_LIMIT: 200`).  The type of a value whose body answers a copy names no written
   parameter (`Parser::answers_its_buffer`, read by `published_ret_type` and
   `fn_value_return`; the port's `el_ex_closure::lambda_value_type`).
2. **Minting exits build into the buffer.**  In a value body, a call whose answer reaches an
   exit is handed `__retbuf` as its buffer (the rebind-as-buffer pass, `@FR-O-Buffer`), and a
   choice arm's temp is the buffer.  An exit that still answers another store after this
   copies, as a parameter exit does.  Measure first: the exits of every value body, by kind,
   over the corpus (`LOFT_LOG=static` lists lambda bodies, which `introspect` leaves out).
   *Record (2026-12-16) — the census, and lambdas.*  A probe in `release_fnref_bufs` classed
   each answer of a call through a value over the language suite on the interpreter: 55657
   the caller's buffer, 30903 minted by the callee, 24 null, **2433 borrowed** — 2364 of them
   from lambdas.  `fill_value_bodies` now copies a lambda's own body as it copies a value body
   (the lambda's type publishes no parameter either), and the borrowed answers fell to 551.
   What still borrows: lambdas whose answer is no record (a keyed or vector element, a
   collection — the `fn(v) -> vector<…>` and keyed-accumulator shapes), and named functions
   a value body does not take: a `&` parameter (`n_rkid`, `n_lkid`, `n_child`), a generic
   instance answering its keyed accumulator (`n_addi`, `n_adds`, `n_addh`), and an element
   read (`n_first`, `n_second`, `n_elem`).  `LOFT_VALUE_BODY=report` names the kept lambdas
   (six over the corpus: five answer a parameter that is no record, one writes the
   parameter's slot).  Each of these is closed before step 3, whose caller no longer asks the
   run time.
   *Record (2026-12-16) — what the run time still answers.*  M11 answers two questions.
   (A) *A borrowed answer the caller would free* — `bind_fn_ref_result` and
   `copy_ref_or_null` read `fnref_borrowed_return` and copy or keep the source.  A usage
   sentinel on both fired 0 times over the 4083 suite programs (rules and attic) with value
   bodies on, and 600 times on its positive control (a `proj` and a lambda through a
   `fn(H) -> In` parameter, 300 calls each) with `LOFT_NO_VALUE_BODY=1`: every caller left
   reads the borrow off the static type.  A call through a `fn(…)` PARAMETER publishes its
   answer as borrowing the arguments (`fn apply(f, b) -> hash ["b"]`), so a keyed answer is
   copied by its caller whatever the callee did.  (B) *A fresh answer the static type reads
   as a borrow* — the `minted` class (30903 answers): the run time gives it an owner.  Step 3
   replaces (B): with every value body answering fresh, a call through a value is typed owned.
   The 868 answers the run time still classes as borrowed come from keyed lambdas (`q.m`,
   `q ?? [..]` on a `hash` / `index` / `sorted`), named functions a value body does not take
   (a `&` parameter, a generic keyed accumulator, an element read) and nothing else.

   **Keyed answers.**  A keyed collection has no return buffer and the caller copies it at
   the bind (`OpReplaceKeyed(answer, t, tp)`), freeing the answer only when its type says the
   caller owns it.  The working form, proven on both backends as source (a lambda
   `{ r = q.m; r }` through a value, 300 calls under a 200-store ceiling, values and source
   right, no leak): an exit answering a parameter, or a projection rooted in one, becomes
   `{ __vk = null; OpReplaceKeyed(leaf, __vk, tp); __vk }` with one local `__vk` per body, and
   the value's type names no parameter.  `copy_body`'s walk carries over; the leaf form is
   the only new part.  The publish must be EXACT: `OpReplaceKeyed` is no consumer of (A), so
   a keyed lambda published owned but left uncopied frees its parameter's store.  So the
   parser asks `value_mask` itself on the lambda's final body (pass 2 has it when the value
   type is built) rather than a shape predicate.  Matrix (`probes/p4s7/`, both backends, today
   all right with M11): a field view `q.m`, a nullable keyed parameter with its present and
   absent arm (`q ?? mk()`), a choice with a fresh arm on either side — each through a local
   value and through a `fn(…)` parameter (`a3-keyed-exits.loft`).
   *The leak on main, closed* (`a4-keyed-mint-through-a-parameter.loft`, main @ c8527ba0e5):
   a lambda that MINTS a keyed answer, called through a `fn(…)` parameter, was never freed on
   the interpreter: `use_analysis::protectable_ref_args` could not name an unresolved callee,
   answered "incomplete", and the caller never freed.  Built: a keyed lambda copies a CAPTURE
   it answers (`Parser::capture_read_root` in the keyed exit copy, `LOFT_NO_KEYED_CAPTURE_COPY`),
   so a function value's keyed answer can share only its arguments' stores; the caller then
   takes the witnesses from the call's own arguments, by the value's declared parameter types
   (`use_analysis::value_call_witnesses`, `LOFT_NO_VALUE_CALL_WITNESS`), and lifts the answer
   — bound, inline, or as a `??` subject — with a free that spares an argument's store.  The
   capture copy reaches every exit form of the matrix (`probes/p4s7/capture-exits/`: a capture,
   its field, a `??` whose subject or default is a capture, `if` and `match` arms, a local, an
   early `return`); a copy made in an inner block is named by that block and homed at the body,
   so the block hands it up (#2921 was that placement, on main for a local record's field).  The
   store records read a keyed answer of an unresolved value call as fresh or an argument's, and a
   lambda answering its capture as a wrong end: each cure switched off reads CAUGHT.  Cell
   `rules/heap/H-Free/a-keyed-collection-a-function-value-mints-is-freed-by-its-caller.loft`.
   Left, in order: (a) a value body for a named function answering a keyed parameter view;
   (b) the keyed copy of an exit rooted in a PARAMETER; (c) the exact publish; (d) a call
   through a value answers a store its caller owns, and the keyed bind frees it outright,
   with no witness.  (d) is sound only when no keyed body is left uncopied, so a body the walk
   cannot copy is a refusal of (d)'s premise and is counted before (d) lands.
   *Record (2026-12-16) — what M11 still does, and the order that follows.*  A usage sentinel
   on M11's three EFFECTS (`probes/p4s7/m11-effect-sentinel.patch`, `LOFT_M11_SENTINEL=<file>`):
   A1 a caller's free refused on a copy bind, A2 a copy where `bind_fn_ref_result` would adopt,
   B the hand-up loop freeing a live store.  Positive control: a `fn(H) -> In` projection
   through a parameter fires A2 300 times with `LOFT_NO_VALUE_BODY=1`, and nothing with value
   bodies on.  Over the language suite (2346 programs, interpreter) A1 and A2 fire **0** times:
   the borrowed-answer half of M11 is dead.  B fires 10945 times, in 16 programs, and nearly
   all are a VECTOR answered through a `fn(…)` parameter (`O-Move/1327`, `O-Latest/1323`,
   `O-NoDiverge/1328`, `R-WorkBuffer/2001`): the lambda already answers `__retbuf` on every arm,
   but the caller types the answer as borrowing its arguments (`u: vector<integer>["a"] =
   fn_ref(a)`), never frees the buffer its call site allocated, and the hand-up releases it at
   the frame's exit.  Keyed answers never reach M11 (no return buffer; the witness lift frees
   them, `a5-named-keyed-through-a-value.loft`: right and clean on both backends, where main
   leaks 1200 stores on the interpreter).  So (a)–(d) above remove the keyed WITNESS, a
   separate run-time decider, and are not on M11's path; M11's path is the vector answer typed
   owned at the call through a value, measured by B falling to 0.

3. **A call through a fn-typed PARAMETER is typed owned** (design, before code).  The site
   is `@FR-O-Opaque` (`Parser` CallRef typing, `src/parser/control.rs`): today a heap answer of
   a call through a fn-typed parameter borrows every heap argument, because the fn type cannot
   say whether the target hands one back.  That reading is what leaves the call site's buffer
   to M11's hand-up (the B effect above).  Typed owned, the bind owns the buffer and frees it,
   and B has nothing left to free.
   *The premise, and why a census cannot carry it.*  Owned is right only if EVERY body that
   can arrive through the parameter answers its buffer or a store it minted.  The borrowed
   answers over the suite (`probes/p4s7/m11-borrowed-sentinel.patch`, positive control
   `n_proj` with `LOFT_NO_VALUE_BODY=1`) are keyed lambdas and generic keyed accumulators, the
   `-> &…` place returns (`n_rkid`, `n_child`, `n_first`, `n_pin`, `n_pe`…), and one lambda
   answering a record ELEMENT of its vector parameter (`N-Road/1934`, `match p { [a, ..] => a }`,
   which `value_mask` keeps: *the answered parameter is not a record*).  That lambda is called
   through a local there; through a parameter, typed owned, its caller would free the vector's
   store.  So the premise is made total at the value's creation, not counted:
   - **keyed answers stay on the witness** (excluded from the flip by type; (a)–(d) above);
   - **place returns stay borrowed** (`ConstParams::ret_ref`: the answer IS a place);
   - **every other function made a value answers in its buffer.**  `value_mask`'s copy body
     where its walk applies; where it does not (a kept lambda, an element read, a function
     with a `&` parameter, a generic instance), a COPYING FORWARDER: a twin that calls the
     origin and copies its answer into `__retbuf` (`OpCopyRecord` for a record, clear + append
     for a vector), which is right whatever the origin answered, at the price of one copy per
     call on exactly those bodies.
   *The defect this closes* (loft#2922, `probes/p4s7/e2-vector-answer-in-a-loop.loft`): a
   vector answered through a `fn(…)` parameter in a loop is held to the frame's return, one
   store per call, and a 70000-call loop exhausts the store table on both backends (main @
   c8527ba0e5).  A record does not, because its bind adopts.  A witness free on the bind
   (`OpFreeRefIfDistinct(r, v)`, as the keyed answer has) would close it too, but it is a
   run-time decider of its own; owned typing is the static form.
   Measured by: the B sentinel at 0 over the suite, the matrix `1327`/`1323`/`1328`/`2001`
   and `a1`–`a5` on both backends under `LOFT_POISON=1` and a 200-store ceiling, and a cell
   where the element-read lambda goes through a `fn(…)` parameter (red today if typed owned
   without the forwarder).
   *Built, for a VECTOR answer* (`LOFT_NO_VECTOR_VALUE_BODY=1` turns it all off): a value body
   or a lambda whose vector answer may be a parameter's store forwards
   (`variants::vector_forwarder`); the call through the parameter is owned, bound or lifted
   (`callref_owned_return`); a function answering such a call as its tail copies it into its
   own buffer (`tail_calls_through_a_parameter`, `Delivery::ForwardCopy`); the store records
   read the answer as the call's own store, so the checker reports the leak with the cure off.
   Guard: `O-Opaque/2922-…`.  B over the suite: 10945 → 8633.  What is left is step 4's:
   - calls through a LOCAL (`1323` 3804, `2001` 3092, `1328` 1401): still read through the
     target's published type, their buffer handed up;
   - a lambda forwarding a CAPTURED value (`fwd = fn(q) { inner(q) }`, 300 in the 2922 cell):
     the capture's type in the closure record still names `q` (the first pass's), so `fwd`
     gets a forwarder and `inner`'s buffer is handed up through it.  The records read such a
     call unknown, for that reason.
   The record half (a record answer typed owned) was not needed for loft#2922: its bind adopts.
   Cost: one clear + append per call on the forwarding bodies and the forwarded tails; not yet
   priced on the tester laptop (`--ship`).
4. **The caller adopts.**  With every value body answering its buffer, the call site's buffer
   is the result: its bind takes it (no `CopyRefOrNull` from a borrowed source), and an unbound
   result is freed plainly.  Then M11's interpreter half goes, then the C half, the `par`
   workers with it, one commit each, each against the cells below.
   *What the hand-up still frees* (the B sentinel naming the frame that held each store,
   `probes/p4s7/m11-b-frame-sentinel.patch`, over the four cells that carry B):
   - **(4a) a lambda forwarding a captured value** (`fwd = fn(q) { inner(q) }`; 1323 3804, 1328
     1400, 2922 300).  The captured `inner` is typed from the FIRST pass inside `fwd` (the
     variable made then is kept, `try_fn_ref_call`), when `inner`'s answer still named `q`;
     its published type names nothing.  So `fwd` reads as returning a parameter, gets a
     forwarder, and `inner`'s buffer is handed up into it.  The cure: the call through a
     captured value is typed from the capture's type as the second pass sees it, and a
     body whose tail is ANY call through a value answering a vector copies that answer into
     its own buffer (`Delivery::ForwardCopy`, widening `tail_calls_through_a_parameter`);
     the store records read every such answer as the call's own store.
   - **(4b) work buffers** (2001: `n_tally`, `n_summed`, `n_mk1`).  A function called through
     a value with hidden WORK buffers (`R-WorkBuffer`) gets them from `fn_call_ref`; nothing
     returns them, so the hand-up frees them at the callee's return.  The cure is the call's
     own: the op that allocated them frees them when the call returns — they are never the
     answer, so this decides nothing at run time.
   - **(4c) a known target's answer bound into a local that also borrows** (`r = fresh(7)` then
     `r = get_field(q)`: 1332, 1333, attic 1183; and the null answer of a `-> vector?` lambda,
     1328): a direct call hands the frame's work buffer `__ref_N`, which `r` reads; a value
     call hands nothing, so its answer has no holder but the hand-up.  The records read such a
     call unknown until it does — read fresh, they report exactly these 13 sites.
   Then B is 0 and the hand-up is removed.
   *4a built*: the capture is typed from the outer scope on the second pass
   (`try_fn_ref_call`), and `tail_calls_through_a_value` copies a tail through any function
   value, a capture's included; the records read every vector value call with no known target
   as the call's own store.  Guard: `O-Opaque/a-lambda-forwarding-…`.  B over the suite: 8633 →
   3126, of which 3070 are 4b's (2001) and the rest 4c's and a few small frames.
   *Found on the way, fixed before 4b*: a closure chosen by a branch released twice (#2923), a
   captured fn local chosen by a branch refused by the C backend (#2925), and one closure adopted
   by two lambda records through two aliases or views of one root (#2927, a static grouping key).
   Through an alias rebound after the capture (#2928) and through a branch's choice beside
   another capture (#2929) the only cures found decide per run, so both are P5's cases
   ([closures-as-values.md](closures-as-values.md) § What it answers), not S7's.
   *4b built*: `fn_call_ref_to` keeps the work buffers it allocates apart from the answer
   buffers (`fnref_work`), and the callee's return frees them outright — `(R-WorkBuffer)`'s
   function-value clause, *the call mints one per hidden parameter and releases it after the
   call*, with no comparison against the answer.  The loft-in-loft VM does the same
   (`fn_work`), told which hidden buffers are work buffers by `RunFnRef.work`, a bit per
   `hidden` entry.  B over the five cells that carried it: 3093 → 1 (2001: 3092 → 0); the one
   left is 1328's null answer of a `-> vector?` lambda, 4c's.  Guard: `R-WorkBuffer/2001`, whose
   flat-records assertion goes red with the free switched off, as do one `O-Buffer` and one
   `R-Header` cell that call a work-buffer function through a value.  The C backend hands a work buffer the null sentinel and was not on
   this path.  Next: 4c.
   *4c, the borrowing-local bind, built* (loft#2944, on main on both backends): the bind of a
   value call's vector answer into a local that views a backing elsewhere is given an owner
   once the body is complete (`own_fresh_binds`, whose freshness test `fresh_vector_result` now
   reads any vector a value call answers by value as fresh, by the same rule step 3 types the
   call by).  The in-order route (`owned_vec_into_buffered`) saw only a borrowing bind parsed
   BEFORE the value call, so a value call in a loop ahead of `r = field(q)`, in one arm of an
   `if`, bound before the loop or through a fn-typed parameter held one store per pass until
   the function returned.  The store records read a known-target vector value call as fresh too,
   and with the cure off (`LOFT_NO_VALUE_CALL_OWNER`) report the leak; the loft-in-loft front
   end does the same (`el_expressions::fresh_vector_result`).  Guard:
   `O-Owner/2944-a-vector-a-value-call-answers-…`, the live-store count inside each of eight
   shapes at 3 and 30 passes (CAUGHT with the switch; falsified against main).  B over the
   suite: 1332, 1333 and the guard go to 0; 17 are left, in five programs: `G-Default/default-
   methods-…` (8), `N-Shape/an-append-after-a-fn-ref-call-…` (6), `F-Return/a-function-answers-…`,
   `R-FnRefValue/a-fn-ref-dispatch-answers-the-tuple-…` and `O-NoDiverge/1328`'s `-> vector?`
   lambda answering null (1 each: the dispatch minted the answer buffer and the lambda answered
   none, so only the hand-up releases it).
   *4c, the null exit, built*: a `-> vector<T>?` function's null exit answers its buffer marked
   absent, as a null local returned already did (`null_exit::rewrite`, after `rebind_place`;
   `@FR-N-Road`'s null-arm sentence).  Every exit then answers the buffer, so the owner of the
   answer is the caller's on every arm.  The sentinel over a matrix of null forms (`return
   null`, a null arm of the tail `if` or `match`, a nullable local tail, a forwarded call, a
   null in a loop) reads 0 B where each read 3 per 3 calls; keyed and record answers never
   reached M11.  The absent buffer showed a second spelling of null to the coalesce:
   `reassociate_coalesce_chains` recognised a vector chain by `OpNot(OpVectorIsNull(v))` but
   rebuilt it with the record test `OpConvBoolFromRef`, which reads an absent slot as present,
   so `f() ?? d` kept a null answer (loft#2946, on main for a null local returned; fixed with
   the test its type reads; guard `N-Coal/2946-…`).  A body ending in `return null;` did not
   name the buffer in its signature (a `null` tail did), so its callers freed the answer and then
   the buffer it is; the null-tail delivery's gate now reads a `return` of `null` as the tail, and
   the null exit answers the buffer only where the signature names it — either alone prevents
   the double free (guard `N-Road/a-nullable-vectors-null-exit-reads-null-at-every-call-site`,
   falsified against the head before them).  B over the suite: 17 → 9, the null class
   gone; left are `G-Default`'s interface-default `fold_entries` lambda (8) and `R-FnRefValue`'s
   tuple (1).  No cell catches `LOFT_NO_NULL_EXIT_BUFFER` while M11 stands: the hand-up still
   frees the buffer the null exit leaves, so the records and checker legs land with M11's
   removal, where that buffer is the leak.
   *4c, the template lambda, built*: a lambda written in a generic function is a template, and
   the exit delivery stands down for it; its instance now delivers as its concrete twin does
   (`lambda_instance_delivers`, `@FR-G-Mono`).  An instance whose vector answer the template
   could type has the return buffer, and each exit's leaves are copied into it (a call that
   answers through a buffer is handed this one); a keyed answer is copied into a local of the
   instance's own.  The matrix (a captured `vector<text>`, `vector<T>`, `hash`, `if` arms, an
   early `return`, a nullable answer, a forwarded call, a bound local, the parameter, an
   interface default's `reduce` lambda) found three defects beside the B: the instance handed
   the caller the captured store, which it freed (a double free, loft#2947, on main); the
   instance's closure record typed a captured `vector<T>` as its element (the template's stored
   field reads as `T`; the C backend refused, the interpreter wrote to a constant store); and a
   bind around a capture read lost its copy when the read was re-lowered.  Guard
   `G-Mono/2947-…` (`@catches: LOFT_NO_LAMBDA_INSTANCE_COPY`, falsified against main).  B over
   the suite: 9 → 1, `R-FnRefValue`'s tuple left.
   *4c, an early exit through a value*: a function whose signature names its buffer answers it
   on every exit, but an early `return g(x)` through a function value was returned as it stood
   and only the hand-up released it (2 B in a probe the suite did not hold).  The exit walk now
   binds such a call — and a bodiless native answering a vector of its own, `parse`, `list_dir`,
   whose early return leaked outright (on main) — to a local and copies it in
   (`LOFT_NO_MID_FORWARD_DELIVERY`).  The null exit answers its buffer only where the signature
   names it; elsewhere it stays the null handle (an `if` arm beside a `parse` arm freed the
   buffer twice).  Guard `O-Buffer/an-early-exit-answering-a-calls-own-store-is-copied-into-the-buffer`
   (the leak; the sentinel reads the value call).  B over the suite stays 1.
   *4c, an explicit record return through a fn-ref parameter, built*: `R-FnRefValue`'s last B
   is `first_of(f) -> Pt { return f(4); }`.  The tail `{ f(4) }` copies a call through a fn-ref
   parameter into the buffer (loft#1185's leg); the explicit `return` asked four reasons to copy
   and lacked that fifth, so it handed the callee's own store up and the caller freed its empty
   buffer (`LOFT_NO_RETURN_FNREF_COPY`).  Its matrix found that the copy of a `-> S?` answer
   through a function value was untested on the tail already, so a miss was a record of
   defaults (loft#2951, silent, on main): the return-source bind knew a direct call answering
   `S?` and not the same call through a value (`LOFT_NO_RET_CALL_TEST`).  Guards
   `O-Buffer/an-explicit-return-through-a-fn-ref-parameter-…` (the sentinel; the live-store
   counts once M11 is gone) and `N-Road/2951-…` (falsified against the head).  **B over the
   suite: 1 → 0**, 2473 cells.
   *4c, the attic.*  Over the rules and the attic together (3673 cells) the effect sentinel
   reads A1 = A2 = 0 — the borrowed-return marker changes no copy and no bind — and B = 12, in
   two attic programs:
   - `1176`'s generic forwarder `once<T>(x, f) { f(x) }` read inline (`once(p, f).n`) over a
     lambda answering its capture (8).  The lift asks the resolved target's body whether it
     answers a fresh store, and read a lambda answering its buffer (`-> P["__retbuf"]`) as a
     borrow of the caller's buffer — the promoted-buffer reading of a DIRECT call.  Through a
     value the call allocates that buffer, so the answer is the call's own
     (`value_call_return_is_fresh`, `LOFT_NO_VALUE_CALL_BUFFER_FRESH`).  Guard
     `G-Mono/a-generic-forwarding-a-value-call-answers-a-store-its-caller-owns` (falsified
     against 2aa833d4bf on both backends, which held one store per pass until the frame
     returned; the checker reads it clean with the switch while M11 stands, as it does the
     null exit's).  Left: the same forwarder over a slot two lambdas were assigned to, or over a
     function value that is itself a parameter (4).  No target resolves there, and the lift
     cannot assume one: a `fn(…) -> P` value can still answer a borrow — one of step 2's six
     kept lambdas (`N-Road/1934`'s element of its parameter vector) and a named function
     answering an element its value body does not copy.  So those close with step 2.
   - `1178`'s lambda binding a collection result to a local and returning it
     (`{ xs = [1, 2]; r = xs.map(…); r }`, 4).  Pass 1 renames the buffer onto `r`, and pass 2
     rebinds `r` to the `map`'s fresh store: the buffer the call handed over is dropped, and
     the hand-up frees it.  The named function with the same body copies `r` into its buffer.
     An `=` into the function's own buffer now refills it, as a write through a `&vector`
     does (`LOFT_NO_BUFFER_ARG_REFILL`).  Guard `O-Buffer/a-lambdas-tail-local-bound-from-a-
     collection-result-refills-its-buffer`: the sentinel reads 0 B where the switch reads one
     per call; its live-store counts are the channel once M11 is gone, as the null exit's.
   B over the rules and the attic: 12 → 4, the unresolved forwarder's.  So the removal waits
   on step 2, the attic being tested nightly as the rules are.
   *4d, the record half: every record value body copies.*  A call through a value no site
   resolves (a slot two lambdas share, a fn-typed parameter) answers a store its caller owns
   when its type answers a record or a vector, is no place return and is not keyed
   (`variants::value_call_answers_owned`, `LOFT_NO_UNRESOLVED_VALUE_CALL_FRESH`): the lift and
   the bind adopt it.  That holds only while no record value body is KEPT, so the copy body
   takes the three shapes that kept one:
   - an element of a collection parameter (`v[0]`): the parameter need not be a record when
     the answer is (`LOFT_NO_ELEMENT_VALUE_BODY`);
   - a return buffer the body binds to such an element (`e = p[0]; e`, `[a, ..] => a`: the
     parser names the buffer after the returned local): each bind becomes the copy into the
     buffer, and the slot is never rebound (`copy_locals`, `unbind_buffer`;
     `LOFT_NO_BOUND_BUFFER_COPY`);
   - an exit that is itself a call through a value (`fwdr = fn(q) { mkr(q) }`): it answers a
     store the body owns, by the same predicate, and a call through a value writes no slot of
     a parameter no closure captured (`@FR-L-CapWrite`).
   A COPYING FORWARDER for records was built and withdrawn: it binds the callee's answer, and
   that bind is the general record bind, which compares stores at run time
   (`OpFreeRefIfDistinct`, the copy that keeps its source) — a decider of its own.  Guard
   `O-Opaque/a-call-through-a-function-value-nothing-names-answers-a-store-its-caller-owns`
   (each switch fails it on both backends: one store held per call, or a use after free of the
   caller's vector).  The store records see the kept body: a lambda or `__vb_…` answering a
   record a parameter holds is a `wrong-end` (`Run::value_answer`, its port beside it;
   `own_sweep.py` reads CAUGHT with either copy switch).  Over the rules and the attic the value-body report reads 47 copy bodies,
   one vector forwarder and nothing kept; the sentinel reads A1 = A2 = B = 0 (2559 `borrowed`,
   the keyed answers and place returns step 3 leaves on the witness).
   *An exit that is a call answering the parameter* was the next kept shape: a recursion ending
   in its parameter (`down(a, k - 1)`), or a call to a function answering its argument
   (`same(a)`).  A recursion calls the value body itself with its buffer, so it stays a tail
   call.  Another call's dense answer is copied into the buffer where it is answered; an
   optional one cannot be (its null test would read the call twice, and a bound local is the
   general record bind), so the call goes to `__vb_<callee>` with this buffer, made where no
   value asked for one (`copies_call_leaf`, `chain_targets`; `LOFT_NO_CALL_LEAF_COPY`).  Only
   value bodies take it: a copy variant that copied a self call's answer lost the tail call
   (`R-TailSelf`'s held result overflowed the stack).  Nothing is bound, so nothing is decided
   at run time.  Guard `O-Opaque/a-function-value-whose-exit-is-a-call-
   answering-its-parameter-answers-a-store-its-caller-owns`: with the switch the records read
   `wrong-end` in each kept body, and the run answers alike while M11 copies the borrow.
   *A branch arm calling through a value.*  The sentinel's zero over the suite held no cell
   with this shape: a vector-answering body whose tail is a branch (`if`, `match`, nested) with
   an arm `f(k)` through a function value.  The arm walk copied every other arm into the buffer
   and left this one as it stood, so the caller read the call's own store as its buffer and only
   the hand-up freed it (one B per such arm, in a named function and in a lambda alike).  The arm
   now runs into a `__fwd` local that fills the buffer, as the tail's forward copy does
   (`materialize_vector_arms_collect`, `LOFT_NO_VALUE_CALL_ARM_COPY`).  Guard `O-Buffer/a-branch-
   arm-calling-through-a-function-value-is-copied-into-the-buffer` (the sentinel reads 110 B
   with the switch, 0 without; own_sweep STATIC).  Record arms never reached the hand-up.
   Found on the way: the forward copy into a `vector<T>?` buffer cleared it and adopted the
   answer, which reads an absent answer as no elements, so `apply(f, k) == null` was false
   where `f` answered null (4a's own, on this branch).  The buffer is now replaced from the
   answer (`fill_buffer_from`, as `vector_replace` keeps absence); guard `N-Road/a-forwarded-
   value-calls-null-vector-reads-null` (falsified against 4dcec1bdef on both backends).  The
   port refuses one older shape beside it: a `vector<T>?` tail that is a direct call to another
   `vector<T>?` function (`fwd(k) { give(k) }`).
   *Owed before the removal:* a record value body the copy cannot take is a wrong free once
   M11 is gone, whatever the program — so nothing may be kept.  `LOFT_VALUE_BODY=report` over
   the suite is the check today (a `kept` line is the defect), and the store records read such
   a body as `wrong-end`; the removal makes it a compiler error at the site, or gives such a
   body a form that binds nothing.  One origin still gets no
   value body: a function an earlier load compiled (the REPL's earlier lines), whose body is
   final; its value answers what it answers, and M11 frees it today.
   *The interpreter half, removed.*  `fnref_bufs`, `fnref_calls`, `fnref_borrowed_return` and
   their methods are gone from the interpreter and from loft in loft's runner; a call pushes
   only its work buffers onto a list, and a bind of its answer is a plain bind.  The removal
   showed four gaps M11 had been paying for, each fixed with it:
   - *An enum answer got no value body.*  `value_body`, `answers_its_buffer` and the records'
     `value_answer` each listed the answers a value body copies as records and vectors, while
     the caller read an enum whose variants hold fields as owned too
     (`value_call_answers_owned`): a function value answering an enum it was handed freed the
     argument's store twice.  One list now, `variants::answers_a_store` (`own::answers_a_store`
     in the port), read by all four.  Guard `O-Opaque/a-function-value-answering-an-enum-it-
     was-handed-answers-a-store-its-caller-owns` (own_sweep CAUGHT with `LOFT_NO_VALUE_BODY`).
   - *A null-guarded element read was no view.*  `h.v[k]!` binds a temporary from an `if` with a
     null arm, which the copy's view list skipped as a join, so the value body was kept and
     freed the element's store; an `if` with a null arm is a view now (`view_locals`).
   - *Loft in loft's lambda tail through a captured function had no forward copy*
     (`lambda_vector_copy`): its runner's hand-up freed the call's store, and without it one
     store leaked per call.  The lambda path now takes `forward_copy_tail`, as a function's
     tail does.
   - *Loft in loft's runner pushed a fresh store as a record's answer buffer*, where the
     interpreter pushes the null reference the body's `OpDatabase` makes a store of only
     where it builds one; the store a body answering an argument never used leaked.
   The call-leaf and branch-arm cells falsify now (a use after free with their cure off,
   where M11 had copied the borrow).
   *The C half, removed.*  The C backend keeps no list either: `cx->fnrefs` and the
   `loft_fnref_*` calls are gone from the runtime, the dispatch arms answer what the target
   answers, a frame takes no mark, and the bind of a call through a value adopts its answer and
   releases the store it displaced (`opaque_callref_stmt`, `cgen_bind` in the port); the hosted
   up-call answers the interpreter's store as its own.  With the mark gone `(R-GuardFree)`, which
   only skipped it, had nothing to skip and was retired with its switch, its header key (a reader
   still skips an old `@guard_free` line) and its emission pins
   (formal/rewrites-history.md).  Nothing new was needed: the suite on the C backend with the
   hand-up off failed nothing it had not failed before, and the call-leaf and branch-arm cells
   now falsify on `c` too.
   *The `par` workers.*  A queue calls its worker by name, so no value body stood between a
   worker answering its element and the queue's free of each answer: the C backend asked
   `loft_fnref_minted` per row.  The queue now calls the worker's value body wherever its answer
   borrows an argument (`Parser::par_worker_value`, `el_par::par_worker_value`, on the plain and
   the generic path), so every answer is the queue's, and the C backend reads that at compile
   time (`worker_answers_its_own`): adopted where the worker answers a copy or names no
   argument, kept where no value body exists (a generic instance, `LOFT_NO_VALUE_BODY=1`), where
   a worker mixing a borrowed and a fresh answer leaks the fresh one, the recoverable direction.
   `loft_fnref_minted` is gone.  The interpreter and loft in loft's runner read the same fact
   (M16): the interpreter from the worker's definition (`par_facts::worker_answers_its_own`),
   the runner from its run image (`RunWorker.owns`, both image writers filling it from that
   rule), where they had decided per run by store number and by serial.  A tuple answer needs
   no rule of its own: a worker's tuple holding a store is boxed into one record
   (`Parser::par_worker_defs`), so the record's store is the one decision.  Guard
   `O-Opaque/a-par-worker-answering-what-it-was-handed-answers-a-store-the-queue-owns`.
   *The op.*  `OpFreeRefOrHandUp` had become `OpFreeRefIfDistinct` under another name; it is
   gone from the operator table, both backends and the port, and a closure-borrowing return
   keeps the guarded release on every arm as it had.  `OpFreeRefUnlessEntry`, which the M11
   count carried, is a sibling of M3 and is counted there; M11 reads zero.
   The C backend's threaded row move (`loft_par_move_rows`) keeps the flag the compiler wrote
   into each row rather than deciding by store number.  M16 reads zero.
5. **The rule.**  `(L-FnValue)` or the rule a function value's call cites gains the sentence:
   a call through a function value answers a value the caller owns, and a `par` worker's answer
   is its queue's.  *Done:* `(O-Opaque)` in `formal/ownership.md` states both, with the two
   answers outside the first (a place return, a keyed collection) and the one outside the
   second (a worker whose type still names an argument it was handed).

## Cells

The loft#1185 and @PLN150 cells (a forwarder over a capture-returning lambda, the 70000-call
loop that exhausted the store table), the two probes above as suite cells, and one cell per
exit kind of step 2.  Red: a store a call through a value returned owned by nobody (a leak or a
watermark that grows per call) or freed by two frames.

## Cost

A copy at each borrowing exit of a function taken as a value, and only on calls through the
value.  P4's gate prices it on the tester laptop (`--ship`) before step 3 lands.
