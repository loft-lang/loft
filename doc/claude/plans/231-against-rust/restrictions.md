<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 231 — the restrictions, one by one

The companion of [README.md](README.md): for each restriction, whether it bites, its cause,
what was measured and whether it can be lifted.  Probe numbers refer to [probes/](probes/).

### R10 — a function cannot return a place

- **Does it bite?**  Yes.  dryopea's notes: *"A struct RETURNED from a function is a COPY, so
  mutating it is a silent no-op"* — `hurt(first(state), 10)` lands no damage, while indexing
  inline or writing through a `for` loop variable lands it (loft#894).  A one-line "get me the
  element" accessor is the most ordinary helper there is, and it can be read through but never
  written through.  crawler met the bind form of the same family (`vv = s.vis` mutating a copy).
- **Measured on main** (probe 18): the write through the accessor is still lost on both
  backends, but `warning[lost-write]` now names it, which is what loft#894 asked for.  The
  cure the warning offers is to index inline, which is the workaround and not a lift.
- **Cause.** `-> &Enemy` is refused: *"a return type, a field, an element or a tuple member
  holds a value and cannot be a link"* (probe 19); LOFT_DECLARATIONS.md states it as an edge of
  the `&` ladder (a reference can't escape its source).  But `formal/calls.md` `(F-Ret)` names
  *"a `&T` return … an explicit borrow of an addressable input"* as its one exception.  So the
  rules allow what the compiler refuses — by the doctrine, the code is the deviation, unless the
  owner rules the exception out of the rule.
- **Can we lift it?  Feasible — every part but the return already exists.**  The probes use the
  shape the lift would hand a caller: a local link to the same place (`e = &s.enemies[0]`), which
  is what `first(s)` would return.  All ten answer as computed by hand, on both backends:

  | Probe | Use of the link | Answer |
  |---|---|---|
  | 20 | write a field through it | lands (90) |
  | 21 | pass it to a writing callee | lands (90) |
  | 22 | a link rooted in a PARAMETER, made in a callee | lands, the sibling untouched (90 / 50) |
  | 23 | grow the container while the link is used after | refused at compile time |
  | 24 | grow it after the link's last use | runs (90 / 3) |
  | 25 | remove an element while a link to another is used after | refused at compile time |
  | 26 | link to an element that does not exist | no write, the program runs on (100 / 2) |
  | 27 | link into a `hash` element | lands (40) |
  | 28 | replace the whole value through the link | lands, the sibling untouched (7 / 50) |
  | 29 | append to a text field through a link | lands (`s!`) |

  The return itself needs only the two facts that already meet nowhere (probe 30,
  `LOFT_VAR_TABLE`): `first` is typed `Reference(…, Deps { items: [0] })` — the return records
  that it borrows parameter 0, `(O-Move)`'s `{Attr(param)}` — and a link binds with
  `deps=[st]`, the dependency `src/scopes/reshape_refusals.rs` reads for probes 23 and 25.
  Today the caller binds `first(st)` as `OWNS`, a copy.  The lift is the call site of a `-> &T`
  function binding its result with the return's dependency mapped onto the argument, exactly
  as `l = &st.enemies[0]` binds; and the callee refusing a `-> &T` whose returned place depends
  on no parameter (a local, a fresh value).
- **Still open — the design questions the lift has to answer before it is built:**
  1. An argument that is a temporary (`first(mk())`): the place dies at the end of the
     statement.  Refuse the call, or materialise the value as a copy (what happens today)?
  2. A `const` argument: a link into it would allow a write the `const` forbids.  Refuse, or
     hand back a read-only view?
  3. A callee that returns a link it received (`fn pick(a: &T, b: &T) -> &T`): the dependency
     is on BOTH parameters, so the caller's reshape check must hold both arguments.
  4. The rule text: `(F-Ret)` says "an addressable input" — the lift above is that rule, so the
     rule needs no change; LOFT_DECLARATIONS.md's "no `&T` return type" does.
- **Verdict.** Liftable, narrowly, and the formal rule already describes it.  **Shipped** via
  `@PLN232` / [loft#2659](https://github.com/loft-lang/loft/issues/2659) (`@FR-B-RefType-Return`
  in `formal/binding.md`, closing **D-call-32** in `formal/calls.md`); `VS_RUST.md` and
  `00-vs-rust.html` § 3 updates are tracked under W1a/W1b.
- **Post-ship crossing pass (probes 61–71).** Crossing `-> &T` with `00-vs-rust` idioms
  verified 2-hop/3-hop struct/scalar/text chains (probe 61), multi-hop generic `-> &T` /
  `-> const &T` (probe 67), and `match`-arm struct-enum place returns (probe 69), and surfaced
  five grouped compiler defects (`#2708`–`#2711` fixed; `#2707` in progress):
  - [`@GH2707`](https://github.com/loft-lang/loft/issues/2707) (probe 62): `-> &vector<T>` and
    `-> &keyed` whole-value `=` / `+=` double, append without clearing, or drop the write (in progress).
  - [`@GH2708`](https://github.com/loft-lang/loft/issues/2708) (probes 63, 71): `@FR-B-Ref-Reshape`
    drops `_plink` in `ViewWalk` and miscomputes 2-hop field offsets in `compose_param_at` (fixed).
  - [`@GH2709`](https://github.com/loft-lang/loft/issues/2709) (probes 64, 65): `&Tree? -> &Tree?`
    slot walkers lose `SLOT_FIELD_BIT` on absent-child insert / `= null` unlink and overflow
    `use_analysis::projection_walk` on recursion (fixed in `1940edeb2`).
  - [`@GH2710`](https://github.com/loft-lang/loft/issues/2710) (probe 66): synthesized `enum`
    and dynamic dispatchers omit `returned_ref` lowering and panic at `variables[65535]` (fixed in `99751b854`).
  - [`@GH2711`](https://github.com/loft-lang/loft/issues/2711) (probes 68, 70): `infer_associated_for`
    drops non-struct `Self.Assoc` companions and monomorphs miss `RefVar` place-return lowering (fixed in `723ce7967`).

### R11 — restrictions consumers still work around, which loft has lifted

- **Does it bite?**  Yes, and it is the cheapest bite to remove: a consumer that still believes a
  restriction pays for it in every file it writes.  dryopea's `CLAUDE.md` § Loft language
  gotchas and `docs/LOFT_GOTCHAS.md` steer its code by thirteen loft issues — loft#873, #876,
  #877, #880, #894, #914, #915, #918, #935, #955, #962, #969, #974 — and **all thirteen are
  closed**.  hexbody's `CLAUDE.md` carries the loop-variable rule too.  crawler's `CLAUDE.md`
  § "the traps that will bite you today" cites loft#338, #392 and #854, all three closed, and
  calls its `ortler` tools unusable because of #854.
- **Measured on main** (probes 42–52, both backends):

  | Workaround the consumer still writes | Issue | On main |
  |---|---|---|
  | loop variables prefixed per function (`tslr_w`), because a name keeps one type per function | #915 | two loops reuse `e` at two types: `t=6`; a name rebinds after its loop |
  | a negative number kept out of a file-scope `const vector` | #955 | `len 3`, `B[1] == -5` |
  | a struct always built from `*_empty()`, never a partial literal; fields named so that zero is the safe value (`top_removed` for `has_top`) | #914, #876 | a declared default is honoured (`200`); an undeclared one gets `advice[omitted-field-zero]` |
  | a call bound to a local before it is indexed in tail position | #877 | `steps(a)[0] ?? -1` answers `5` |
  | an accessor never written through | #894 | still lost, and now warned — that one is R10 |
  | a struct with a `hash` field never interpolated | #873 | prints `{h:[{k:"a",v:1}],n:3}` |
  | an inner tail call bound to a local before returning | #880 | two nested tail calls keep the loop's 4 cells |
  | a helper declared above its caller before a local binds its call | #918 | a call to a lower function binds: `later 6` |
  | a keyed record read inline, never through an accessor | #974 | three accessor reads with a struct made between: `2 2 2` |
  | crawler: never swap struct elements through a held link | #338 | the swap answers `2 1` (probe 52) |
  | dryopea: never bind a `FlowField` to a local in a per-enemy path (*"2250×"*) | — | no gap against indexing inline, both backends (probes 55, 56) |
  | routing: walk a collection by index, because `for x in t.routes` copies the records | — | the `for` is the faster one on C (probes 57, 58) |
  | crawler: the `ortler` tools are unusable, an 86 400-element literal takes 18 min to parse | #854 | parses and runs in 1.8 s on the interpreter, `last 657` as computed (the file is generated, not kept: `const BIG: vector<integer> = [ … ]` holding `i % 997` for `i` in `0..86400`, written out by a script) |

- **Cause.**  Nothing in loft: the notes were written when the defects were live, and nothing
  tells a consumer that a cited issue closed.
- **Can we lift it?**  The restrictions are already lifted; what is left is the consumers'
  notes.  Their trees are read-only to this stream, so the report lands here, for their agents:
  each row above is a line in their notes to retire, and the probe beside it is the evidence.
  Nine of the thirteen issues are re-measured here, and every one holds.  The other four multi-file
  issues already carry active CI guards in the tree (`876-declared-field-default-in-cast.loft`,
  `935-stack-store-growth.loft`, `962-const-initialised-from-a-later-name.loft`, and
  `tests/loop_binding_view.rs` for #969).  `origin/tuxedo-pr2700-next` (`6982f6c6f`..`aeee2ee8a`)
  wired `doc/claude/CONSUMER_REVIEW.md`, `scripts/consumer_review.py`, and `A-consumer-review`
  across all 18 targets (`bench`, `lib`, 8 `loft-libs-*`, 8 consumers) and launched the `2026-12`
  library/consumer upgrade PR waves; mechanical `--done` enforcement, scanner fixes, and
  `consumer-main-health.yml` promotion for the newly migrated consumers are tracked in W4a–W4c.

### R1 — aliasing and data races

- **Cause.** Ownership is internal and there is no user-facing borrow checker (@C79).  A
  whole-value bind copies; sharing happens only through a parameter or an explicit `&` (@C86).
  `const` marks a name, not a value.
- **Is it one?**  The data-race half is narrow: a `par` worker runs on a clone whose parent stores
  it may only read (THREADING.md, `Stores::clone_for_light_worker`), and a captured reference is
  refused (probe 14), so no two workers write one store.  What is left is impurity: a worker
  that prints or touches a file has an UNDEFINED result (`@FR-C-Impure`), and loft does not
  check for it (probe 15 prints, on both backends).  The aliasing half is
  narrower than Rust's problem.  Two names write one place only when a parameter shares it, and
  the call site shows that.  Reshaping a container under a live `&` is a compile error (@C86).
- **Measured.** Two parameters of one call can name the same struct: `both(a, a)` writes
  `p.x = 10` and reads `q.x` as 10, on both backends (probe 16).  That is the one place where
  loft has aliasing that Rust would refuse, and no formal rule in `formal/binding.md` states
  what it answers.
- **What we could do.** (a) Refuse a call that passes one place to two heap parameters, at
  least one of them written; or (b) keep it and state the answer as a rule.  Either way the rule gets written.  There is also an upside to measure: where the
  compiler knows a parameter is unaliased, the C backend could mark it `restrict`, a speed
  lever for R7.  That is a hypothesis, not a promise.

### R2 — moves

- **Cause.** "Every variable is its own value" (@C86): a bind copies, and the copy is skipped
  when the source is provably dead afterwards (the last-use elision).  So a move already happens
  wherever it is safe.  The programmer just cannot ask for one.
- **Is it one?**  For speed, no: a dead source costs nothing to copy.  What it takes away is
  typestate: a consuming method that leaves the old value unusable, such as a builder that
  cannot be finished twice.
- **What we could do.** Nothing, unless a consumer shows a typestate need.  The revisit trigger
  in @C86 names bind copies dominating a profile, and says that argues for widening the
  elision, never for moves.

### R3 — dynamic dispatch

- **Cause.** An interface constrains a type; it is not a type (probe 05's refusal).  Generics
  are monomorphised, so every call site knows the concrete type.  Default bodies and interface
  inheritance are listed as out of scope "for now" in INTERFACES.md, not refused by a decision.
- **Is it one?**  Partly.  A closed set of types dispatches through an enum's per-variant
  functions.  An open set — a library user adding a type — can be built by hand as a struct of
  non-capturing `fn` fields alongside data fields holding per-instance state (probe 09; a
  collection of structs carrying *capturing* closures violates `#318` / `@C116` and is refused).
  What is missing is the convenience: the compiler building that dispatch table from an interface.
- **Still to probe.** The enum route when a library's enum is extended by its user: can it be,
  or is the open-set case only the `fn`-field form?
- **What we could do.** Default `fn` method bodies **shipped** in
  [`@PLN235`](../235-interface-default-methods.md) ([loft-lang/plans#235](https://github.com/loft-lang/plans/issues/235),
  `@FR-G-Default`, fixing [`@GH2704`](https://github.com/loft-lang/loft/issues/2704); companion
  `&T`/`&Self` defects filed as
  [`@GH2701`](https://github.com/loft-lang/loft/issues/2701)–[`@GH2703`](https://github.com/loft-lang/loft/issues/2703)).
  An interface value (`x: Named`) would require a runtime vtable or fat-pointer object holding an
  unknown record layout.  `@C175` declines runtime vtable / FFI-like interface structures while
  keeping compile-time generic and interface generalisations open wherever they lower onto loft's
  existing concrete store and value layouts: `W6b` (`(G-Sat-Print)` built-in structural/`"{x:j}"`
  formatting under `<T: Printable>`), `W6c` (`B.Item` companion types in generic parameter
  position, `@FR-G-Companion`), and `W7c` (`interface Sub: Base₁ + Base₂` superbounds,
  `@FR-G-Iface`) **all shipped**.

### R4 — syntax and AST macros (metaprogramming)

- **Cause.** Recorded as `@C174`: loft declines `macro_rules!`, procedural macros and `#[derive]`.
- **Is it one?**  For macros specifically, yes; for metaprogramming broadly, loft already provides
  schema and value reflection (`type_of`, `type_named`, `field_value` in `07_reflect.loft`, `@F107`),
  compile-time field unrolling (`for f in x#fields`, `@F111`), typed `"{…}"` builders (`lit` +
  `hole_<kind>`, `@PLN124`), `"{x}"`/`:j` formatting, structural `==` (`@C134`), JSON schema parsing,
  and store layout upgrades.
- **What we could do.** Syntax/AST macros stay out (`@C174`).  `W6a`–`W6b` **shipped**: `type_of`,
  `field_value`, `type_name`, and `for f in x#fields` now specialise per concrete monomorph
  (`@FR-G-Mono`), and `<T: Printable>` (`@FR-G-Sat-Print`) formats structs, enums, variants, and
  vectors structurally or via `:j` JSON inside generics.

### R5 — `map`, `filter` and `reduce` take only a vector

- **Does it bite?**  No consumer has hit it: nothing outside loft's own tests and docs calls
  them (the `graphics` hits are an unrelated `Texture.filter`).  The owner's reason to keep and
  fix them rather than remove them: a newcomer reaches for them out of habit, and that first
  use should work.
- **Cause.**  The formal rules define all three as a rewrite over ANY source a `for` takes —
  `(I-Map)` `src.map(f) ≡ [ for x in src { f(x) } ]`, `(I-Filter)`, `(I-Reduce)` in
  `formal/iteration.md`.  The compiler parses them on their own (`parse_map`, `parse_filter`,
  `parse_reduce`, `reduce_is_special` in `src/parser/`, about 730 lines) and refuses every
  source but a vector.  That refusal is a deviation the rules do not record.
- **Measured** (probes 31–41, both backends):

  | Source | The comprehension | `map` / `filter` / `reduce` |
  |---|---|---|
  | vector | works | works, method form and fn-refs included |
  | hash, sorted | works (probes 38, 40) | refused: *"first argument must be a vector"* (33, 35) |
  | text | works (39) | refused (34) |
  | generator | works (37) | refused (32) |
  | range | works inside `for` | a range is not a value at all (41) — a separate limit |

  With a lambda the real refusal is hidden behind *"Cannot infer type for lambda parameter"*
  (31, 36): the user is first told to type the lambda, then refused once they have.
- **Two layers, kept apart.**  The rules say what a call MEANS: a fresh vector (`(I-Comp)`),
  `filter` finished before `map` starts.  The rewrites decide what the C DOES (`formal/rewrites.md`).
  Read from `--native-emit` (probes 53, 54):
  - `map` and `filter` are already lowered to the comprehension's loop, and each loop gets the
    same rewrites: a push window (`(R-Push)`) and a hoisted vector header (`(R-Header)`).  What
    is separate is the parsing and the vector-only source check — not the code they produce.
  - `map(filter(v, p), f)` is two loops with an intermediate buffer claimed, filled and freed;
    `[for x in v if p(x) { f(x) }]` is one loop with none.  No rewrite fuses the stages.
  - The lambdas stay calls (`static inline` C functions); inlining them is the C compiler's.
- **Can we lift it?  Feasible.**  The target is the right-hand side of each rule, and that
  already works for every source on both backends.  The lift is to parse the three calls (and
  their method forms) as exactly that rewrite; the element type then types the lambda as it does
  in a comprehension, and the code produced stays what it is today, rewrites included.
  Laziness is not part of it: the rules give a vector result, which is also what a Rust user's
  `.collect()` gives.
- **Lazy `map`/`filter` via generators inspected and declined (`W3e`, [`probes/90`](probes/90-gen-chain-bench.loft)):**
  lowering `map`/`filter` into `iterator<T>` coroutine generators was measured on `--native --ship`
  (`-O3`), `--native`, and `--interpret` (2,000 elements × 2,000 iterations): the generator chain
  took `17.3–20.1 ms` on `--ship` and `375 ms` on `--interpret`, **2.5–3.4× slower** than eager
  `map(filter(v, p), f)` (`5.1–8.0 ms` / `154 ms`) and **7× slower** than `[for x in v if p { f }]`
  (`2.4 ms` / `106 ms`), because `OpCoroutineNext` crosses a stackful coroutine resume boundary per
  element and blocks `-O3` inlining and vectorisation.  Changing `map`/`filter` to return
  `iterator<U>` would also break `vector<U>` callers and `(I-Comp)` destination snapshots; the probe
  pass also exposed and fixed a both-backend double-free on unbound and 3+-level chained closures
  capturing closures (`captured_record_stand_down` + `store_records`,
  `LOFT_NO_CAPTURED_STAND_DOWN_ORDER`).
- **Verdict.**  Source and accumulator restrictions lifted (**shipped** via
  [loft#2658](https://github.com/loft-lang/loft/issues/2658) / #2666 closing **D-iter-18**, and
  [`@GH2712`](https://github.com/loft-lang/loft/issues/2712) closing **D-iter-19**;
  `formal/iteration.md` is `OPEN: 0`); `map` and `filter` stay eager `vector<U>` (`W3e` closed,
  owner).

### R6 — closure limits

- **Cause.** A collection has one element layout, and each capture set is its own record shape
  (@C116).  A shared mutable scalar cell has no owner in the store model (@C74).  A closure holds
  a copy of the value, not of the binding (@C115).  A `par` worker reads an isolated clone, so a
  captured reference would point into a store it does not have.
- **Is it one?**  Partly.  A standalone struct's `fn` field holds any capturing closure (`@C75`,
  `1874-a-fn-field-holds-any-closure.loft`), while inside a collection (`@C116`, `#318`) open-set
  dispatch puts per-element state in data fields beside a non-capturing `fn` field (probe 09,
  `open-set-dispatch-via-fn-field-structs.loft`).  An earlier unannotated `[Shape { area: |s| s * k }]`
  bypassed `sub_type` and caused a use-after-free on heap captures; W2b closed that loophole across
  literals, comprehensions, `map`, `filter`, and generic instances.
- **Settled by the rules.** Probe 15 has a `par` worker `println`.  `@FR-C-Impure` makes an impure
  worker's result undefined and says loft does not check it, which is what `00-vs-rust.html` § 14
  says.  So the page is right, and the open choice is whether to CHECK purity: refuse a worker
  that reaches I/O, or keep it a documented programmer obligation.
- **What we could do.** For collections: let the compiler box a capturing closure into the
  wrapper struct by itself (the shape probe 09 builds by hand).  That is cheap if @C116's
  layout argument is the whole cause, and it needs the owner's call.  For `par`: shipped in
  [`@PLN234`](../234-par-worker-calls.md) ([loft-lang/plans#234](https://github.com/loft-lang/plans/issues/234))
  — `par` worker calls now type-check and convert extra arguments, refuse `&T` and
  parent-mutating closures, allow mutating helpers on worker-owned locals, and forward read-only
  structs, collections, `text`, tuples and non-capturing `fn` values across both backends and
  selfhost.

### R7 — speed

- **Cause.** Measured by class (PERF_PORTAL.md): keyed collections and short-lived temporaries
  are the slowest.  The C backend's median is 1.43× the Rust reference, the `--ship` build's
  1.30× (`bench/portal/results/laptop.tsv`).
- **Is it one?**  Yes, and @C136 already makes a routine past 3× a defect.  No new decision is
  needed.
- **What we could do.** Nothing new in this plan: the work is the perf portal's worklist.  This
  plan's one addition is R1's `restrict` hypothesis, as a measured experiment.

### R8 — ecosystem

- **Cause.** A backend stays only while it answers every program as the others do (@C170), so
  the rustc writer and the Rust-crate path went (@PLN225).  A library's native part is a C shim
  bound by `#c`.  Above the engine there are no black boxes (@C78).
- **Is it one?**  It is a choice with a cost: C libraries are reachable, Rust crates are not.
- **What we could do.** Measure what consumers ask for that only exists as a crate, then
  decide case by case: a C library to bind, or a loft library to write.  No reopening of @C170.

### R9 — the compatibility freeze

- **Cause.** loft is at contract 0, the era with no promise (COMPATIBILITY.md); the soft
  freeze records every break.  The 1.0 freeze is @PLN102's.
- **Is it one?**  Yes, and it is a timing question, owned by @PLN102.  This plan only keeps the
  row true.
