<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 231 — Restrictions that bite: what causes each, and can we lift it

[loft-lang/plans#231](https://github.com/loft-lang/plans/issues/231) · an investigation plan

## Status

| Stage | Status |
|---|---|
| A — Which restrictions bite | ✅ the loft tracker and four consumers' loft notes read (dryopea, crawler, moros, routing); R10 and R11 bite, the rest show no consumer evidence yet |
| B — Cause and lift per restriction | ✅ all 11 restrictions measured on both backends and classified by layer (probes 01–77) |
| C — Spinoffs, crossing passes, and ecosystem follow-through | 🟡 `W0`–`W4` and `W6a`–`W6c` complete (`-> &T`, `@PLN235` default bodies, `@PLN234` `par` context args, `#2658`/`#2712` combinators, `@C174`, `@C175`, `W3e` generator probe + closure stand-down fix, all 18 `2026-12` consumer/library upgrades, and generic reflection / `#fields` / structural `Printable` / `B.Item` parameters); `W5b`–`W5d` and `W7a`–`W7d` queued ahead of final closure (`W8`) |

## Goal

Find the restrictions that BITE us — the ones a real program written in loft runs into — and,
for each, investigate whether we can lift it.  A restriction that only reads badly on a
comparison page is not this plan's work.

This plan stays open as a standing verification and hygiene instrument rather than rushing to
closure:

1. **Zero cruft accumulation across feature lifts.**  Every feature shipped from this comparison
   (`@PLN232` `-> &T`, `@PLN234` `par` context arguments, `@PLN235` default interface bodies,
   `#2658` non-vector `map`/`filter`/`reduce`) gets a dedicated crossing pass against
   `00-vs-rust` idioms and `doc/claude/formal/` rules, and **all uncovered defects are fixed on
   both backends before starting the next crossing pass or feature**.
   The pass is now the general method, [STABILITY_METHOD.md § The feature crossing
   pass](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft),
   and the surface that shipped before it is walked by [@PLN236](../236-feature-crossings/README.md).
2. **Self-expiring negative claims.**  Positive claims have executable CI fences
   (`tests/comparisons/*.loft`), while prose *"What loft lacks"* rows silently rot once a
   restriction is lifted and teach both users and LLM agents stale workarounds.  Every refusal
   claim in `VS_RUST.md` and `00-vs-rust.html` must cite an `@EXPECT_ERROR` guard cell that turns
   red automatically the day the restriction is lifted.
3. **Closed-loop retirement of downstream workarounds (`R11`).**  Discovering stale consumer
   gotchas and library workarounds in `doc/claude/releases/<cycle>/consumers/*.md` only pays off
   when owned `loft-libs-*` findings are fixed (or tracked as live issues) before stamping
   watermarks, consumer handoffs actually reach consumer sessions, and active consumers are wired
   into `consumer-main-health.yml`.

Per restriction:

1. **Does it bite?**  Evidence from a consumer: a workaround in its code, an entry in its loft
   notes, an issue it filed.  No evidence, no work.
2. **What causes it** — the decision (`@C…`), rule (`@FR-…`) or mechanism, by name.
3. **Can we lift it** — what the lift costs, and what it would break.  A lift that reopens a
   decision is the owner's call.

**Evidence comes from the implementation corpus, not the specs** — the same footing as the
speed tests, which are built from the routines real libraries and programs contain
(PERF_PORTAL.md, PERFORMANCE.md: a rule is *"never built for the bench alone, only for a shape
real programs use"*).  Whether a restriction bites, and whether a cost is owed, is read from
what the consumers and the libraries actually write.

**But the corpus is written against the language as it is, so its absences are biased** (the
owner): a form the language refuses or punishes never appears, and the workaround around it
reads as the natural form.  An absence counts as *nobody wants this* only when all three hold:

1. **The form compiles and runs** — a refused form is absent by construction (R10's `-> &T`,
   R6's closure in a collection and struct `par` argument).  For those, look for the
   WORKAROUND's signature instead: the inline index where an accessor would be, a consumer's
   gotcha note, an issue.
2. **Nothing steered writers away** — the `loft-write` skill, the docs, a diagnostic.
3. **It was never tried and removed** — `git log -G '<form>'` over the consumers and the
   libraries; a form added and rewritten later was wanted, and then pushed off.

Measured for `map`/`filter`/`reduce`: they compile on vectors, the `loft-write` skill TEACHES
them (`map(nums, double)`, `filter(nums, |x| …)`, `reduce(…)` and the method forms), and no
consumer or library history ever added a real call and removed it (19 commits matched the
pattern; every hit is a comment or `graphics`' own `Texture.filter`).  So for them the absence
is evidence, and the deferral of their speed stands.  For the refused forms it is none, and
their verdicts rest on the workaround evidence instead.

The probes in [`probes/`](probes/) are the evidence for the verdicts, not tests; tests are
written where a lift needs them.  A lift that removes a restriction also removes its refusal and
the doc lines that describe it.

## The restrictions

Verdicts: **real** (a program cannot do it) · **partial** (it can, with a named workaround) ·
**not one** (the probe does it; the doc is wrong) · **by design** (a decision chose it, with a
revisit trigger).

| ID | Restriction | Bites? | Verdict | Cause | Probes |
|---|---|---|---|---|---|
| R11 | Consumers work around restrictions loft has lifted | **yes** — dryopea's notes cite 13 loft issues, all closed | lifted; the notes are stale | nothing tells a consumer an issue closed | 42–52 |
| R10 | A function cannot return a place (`-> &T`) | **yes** — dryopea's lost writes through an accessor (loft#894, LOFT_GOTCHAS.md § Values, copies and tail calls) | shipped (`@PLN232`), Pass 1 crossing defects fixed (`@GH2707`–`@GH2711`) | the refusal at the `&` return type; `(F-Ret)` names a `&T` return as its exception | 18–30, 61–71 |
| R1 | No proof against aliasing or data races | one loft-found case (loft#1605); no consumer | partial; the data-race half is not one | @C79, @C86; `par` isolation | 03, 04, 13, 14, 16 |
| R2 | No moves, no consuming `self` | through R10: copies are what accessors lose writes to | by design | @C86 | 03 |
| R3 | No dynamic dispatch on interfaces | no consumer evidence | by design at runtime (`@C175`), default `fn` bodies shipped (`@PLN235`, `W0b` clean), compile-time generics open to grow | `@C175`, `@FR-G-Scope` | 05, 06, 09, 72–77 |
| R4 | No syntax/AST macros (`macro_rules!`, `derive`) | no consumer evidence | by design (`@C174`); metaprogramming uses `07_reflect.loft`, `#fields`, `lit`/`hole_*` and generics | `@C174` | 17 |
| R5 | `map`/`filter`/`reduce` take only a vector | no consumer evidence; kept for habit users (owner) | lifted (`#2658` + `#2712`, Pass 4 crossing `W0d` clean) | their own parsing in `src/parser/` | 31–41, 84–89 |
| R6 | Closures: not in a collection; `par` takes no reference | loft-found only (loft#1358, #2492) | partial (`par` read-only context arguments shipped in `@PLN234`, Pass 3 crossing `W0c` clean) | @C116, @C74, @C115; `par` isolation | 07, 08, 09, 14, 15, 78–83 |
| R7 | Slower than `rustc -O` | yes — every consumer's speed; @C136 owns it | real, and a defect past 3× | @C136; the keyed and alloc-temp classes | perf portal |
| R8 | No Rust ecosystem, a small own one | not measured | by design | @C170, @C78 (@PLN225) | — |
| R9 | The compatibility promise is not in force | not a code restriction | real until 1.0 | contract 0 (@PLN102) | — |

### Which layer each restriction lives in

loft has a SEMANTIC layer — what a program means, stated by the formal rules — and an
OPTIMISATION layer — what the C does, decided by the rewrites (`formal/rewrites.md`) and the
runtime's representation.  A restriction is lifted differently depending on where it lives:

- **Semantic:** lifting it changes what a program can say or what it answers.  A surface
  change; the owner's call, and a rule edit.
- **Representation:** the semantics would allow the program; the refusal or the cost exists
  because of how the implementation stores or runs it.  Liftable without touching the
  contract, and where a rule already allows the program, the refusal is a deviation.
- **Cost:** nothing is refused; the C does more work than the semantics require.  An `R-`
  rule's job, with its admission condition and census row.

| ID | Where it lives | What that means for the lift |
|---|---|---|
| R10 `-> &T` | semantic surface, already allowed by `(F-Ret)` | **shipped** (`@PLN232` / loft#2659, `@FR-B-RefType-Return`, `D-call-32` closed); crossing probes `61`–`71` surfaced [`@GH2707`](https://github.com/loft-lang/loft/issues/2707)–[`@GH2711`](https://github.com/loft-lang/loft/issues/2711) |
| R5 `map`/`filter` sources | semantic deviation from `(I-Map)`; the chaining speed half is representation / cost | **sources & accumulators shipped** (loft#2658 / #2666 + [`@GH2712`](https://github.com/loft-lang/loft/issues/2712), `D-iter-18` and `D-iter-19` both closed); **generator lowering inspected & declined (`W3e`, [`probes/90`](probes/90-gen-chain-bench.loft))**: `iterator<T>` coroutines are 2.5–3.4× slower than eager vectors on `--ship` (`17.3 ms` vs `5.1 ms`; comprehension is `2.4 ms`), so `map`/`filter` keep eager `vector<U>` (owner) |
| R6 closures in a collection | decided at the semantic layer (@C116; `(L-Escape)` refuses both a capturing closure and a struct carrying one, `#318`) for a REPRESENTATION reason — one element layout per collection | open-set dispatch uses data fields beside a non-capturing `fn` field (`probes/09-vtable.loft`); lifting capturing closures in collections would reopen @C116/@C75, so the owner's call |
| R6 `par` and a struct argument | **representation, and an unrecorded deviation from `(C-Det)` / `(C-Shared)`**: the refusal says *"a par worker runs on an isolated store clone"*, while `(C-Shared)` gives a worker its starter's stores shared and read-only (@PLN226) | **shipped** (`@PLN234`, `@FR-C-Det` / `@FR-C-Shared`), and Pass 3 crossing probes `78`–`83` (`W0c`) verified `-> const &T` views, nested keyed stores, `Parts::Array` vectors, tuples, `fn` refs, `#width 32`, and `wasm32` `--html` COI Web Workers |
| R6 one closure per mutated scalar | representation (@C74: a shared scalar cell has no owner) | liftable once the cell gets an owner; no consumer evidence |
| R6 no write through a captured `&` scalar | semantic (@C115, @C38 copy-at-definition) | a capture that carries the BINDING would change the meaning |
| R1 `both(a, a)` | semantic — no rule says what it answers | the rule comes first; the `restrict` idea is cost and needs that rule |
| R2 moves | semantic copy (@C86); the copy's COST is the optimisation layer's (last-use elision) | a cost complaint widens the elision, never the semantics |
| R3 interface values, default bodies | semantic surface | default `fn` bodies **shipped** (`@PLN235`, `@FR-G-Default`); `@C175` keeps runtime interface vtables/fat pointers out while leaving compile-time generic/interface generalisations open |
| R4 syntax/AST macros | semantic surface | `@C174` declines macros/`derive`; compile-time metaprogramming (`07_reflect.loft`, `#fields`, `lit`/`hole_*`, generics) stays open to grow |
| R7 speed | cost | the perf portal's work (@C136) |
| R8 Rust crates | representation (@C170: one backend set that agrees) | not liftable without a backend |
| R9 the freeze | neither — process (@PLN102) | — |
| LOFT.md § Limits (300, 254 variants, 64 KiB) | representation | each a constant of the implementation; no consumer evidence |

The consequence for this plan: a representation-layer restriction that a rule already allows is
the cheapest kind to lift — it is a deviation (R5, possibly R6's `par`); a semantic one needs a
ruling first (R3, R4, @C116); a cost one is not a restriction at all.

### The natural form owes its speed (GOALS.md § F)

The reason the layers are kept apart: *"the most natural spelling of a program is the CANONICAL
spelling, and the compiler owes it the efficient code"* (GOALS.md § F, the owner's ruling), and
a loft rewrite for speed is the last resort (`(Perf-Teach)`, PERFORMANCE.md).  So a developer
should never rewrite a program for speed, and every hand rewrite a consumer makes is either a
gap the optimisation layer owes or a stale note.  Measured on main, both backends, timed inside
the program with `ticks()` (probes 55–60; the answers checked by hand):

| Natural form | Hand rewrite | C | interpreter | Verdict |
|---|---|---|---|---|
| bind a field to a local (`fl = w.f; fl.d[i]`) — dryopea: *"NEVER bind a FlowField to a local … 2250×"* | index inline | 18–34 ms against 26–30 ms | 261–300 ms against 236–313 ms | no gap: the note is stale |
| `for r in v` over records with three text fields — routing: walk by index | `while i < len(v) { v[i] … }` | 5.8–5.9 ms against 7.9–8.0 ms | 244–249 ms against 229–234 ms | no gap; the natural form is faster on C |
| `map(filter(v, p), f)` | `[for x in v if p(x) { f(x) }]` | 5.1–8.0 ms (`--ship`) / 30–35 ms against 2.4–5.3 ms (`--ship`) / 4.0 ms | 154 ms against 106 ms | ~2× on `--ship` (comprehension is the corpus's natural spelling; `iterator<T>` generator chain is 17.3–20.1 ms on `--ship` / 375 ms on `--interpret`, [`probes/90`](probes/90-gen-chain-bench.loft)) |

Goal F owes speed only to a NATURAL spelling — *"is this natural to write, the form a programmer
reaches for?"* — and a spelling that is not *"keeps today's correct, slower code and is DEFERRED
with its case written down … never a defect"*.  Across the published libraries and the consumers
(crawler, routing, dryopea, moros, hexbody) the comprehension is written about 56 times and the
filtered `for` 7 times, and `map`/`filter`/`reduce` not once — nor by this project's own agents in
a year of writing loft.  That ruled out building a dedicated `R-` loop-fusion pass over eager
intermediate vectors just to imitate the comprehension.

However, **if `map`, `filter`, and friends are themselves lazy** (`W3e`), single-pass execution
(`filter` → `map` → `reduce` / `for` / collect, plus early-exit adapters like `take`) falls out of
the representation automatically without a special-case fusion rewrite.  loft#2658 and `#2712`
first made all three accept every iterable source correctly; `W3e` inspects whether lazy
combinators can replace eager intermediate allocation cleanly on both backends.

**A correction to every earlier measurement in this plan:** a bare `loft prog.loft` runs the C
backend — native is the default (`loft --help`) — so the runs first recorded as "interpreter
and `--native`" were C twice.  All 54 probes were re-run with `--interpret` and every one gives
the same output on both backends, so no verdict moved; the timings above name their backend.

## Per restriction

The cause, the measurements and the lift of each restriction are in
[restrictions.md](restrictions.md), one section per ID.

## Open work

Work through each crossing pass to zero open defects before advancing to the next topic, bring
comparison docs and consumer/library follow-through into closed-loop enforcement, and only then
close `@PLN231` under [`_LIFECYCLE.md`](../_LIFECYCLE.md) and
[`_INVESTIGATION_TEMPLATE.md`](../_INVESTIGATION_TEMPLATE.md#closing-an-investigation-plan-required).

### W0 — Staged feature crossing passes (zero-cruft rule: fix all found issues before next pass)

- [x] **W0a (`M`) — Pass 1 (`@FR-B-RefType-Return` × `00-vs-rust` idioms, `probes 61–71`):**
  [`@GH2708`](https://github.com/loft-lang/loft/issues/2708)–[`@GH2711`](https://github.com/loft-lang/loft/issues/2711)
  fixed on `main` / `tuxedo-loft4` and [`@GH2707`](https://github.com/loft-lang/loft/issues/2707)
  (`-> &vector<T>` / `-> &keyed` whole-value `=` and `+=`) landed on `agents-work` (`00e1dcac3`),
  clearing Pass 1 to zero open defects.
- [x] **W0b (`S`–`M`) — Pass 2 (`@PLN235` `@FR-G-Default` interface default bodies × `-> &T`, generics, closures, associated types, `probes 72–77`):**
  Probed `self: &Self` default methods returning `-> &Self.Val` (multi-branch `if`/`else` exits,
  `&integer` / `&text` links, store-text writes), capturing lambdas + comprehensions + non-vector
  `reduce`, multi-bound `<T: Short + Long>` diamond overrides + two-hop companion default chains,
  per-variant `&Variant` polymorphic struct-enum dispatchers, `par(...)` read-only struct context
  workers, and below-interface heap return types (`BelowBox`, `vector<BelowBox>`). Fixed all six
  uncovered defects (`OpConvBoolFromRef` type-var over-rewrite in `monomorph.rs`, unused `__retbuf`
  retirement in `reconcile_monomorph_call_abis`, `self: &Self` concrete dot-call ranking & pass-1
  `wrap_predicted_place_call`, inner-block carrier/dep/`store_text` fixes for `-> &T`, per-variant
  `&Variant` enum dispatchers, and late-declared return types + `pass2_bodies` monomorph tracking)
  and guarded them in `loft-suite/rules/interfaces/G-Default/default-methods-cross-place-returns-enums-closures-and-late-types.loft`.
- [x] **W0c — Pass 3 (`@PLN234` `par` typed context arguments × `-> const &T` views, nested stores, tuples, `fn` refs):**
  Built crossing probes [`probes/78`](probes/78-par-const-views.loft)–[`probes/83`](probes/83-par-html-wasm.loft)
  across `--interpret` (store-reuse and `LOFT_STRICT_STORES=1`), `--native-c`, `#width 32` /
  `LOFT_WIDTH=32`, and `loft --html` (`wasm32` COI Web Workers), uncovered and fixed 8 compiler/runtime
  defects (`-> const &T` false `@FR-Const-Foreign` marking, `make_holder().view_pool()` lifted-temp
  double-free + `h.mut_pool()` `@FR-B-Copy`, `par_writes` `&T` / `returned_ref` / `op_writes_*`
  soundness, `materialise_iter_for_par` + `Parts::Array` `OpGetRef` / `OpVectorRefNullable` element
  dispatch, destructured `par` context args + hidden buffers + repeated loop binders, bare `fn`
  widening and `@C93` closure checks inside tuple arguments + `_par_ex` tuple frame rooting,
  `expand_deferred_par` parametric extras + `def_used` + `wrap_value_text_dest`, and narrow-stored /
  `#width 32` integer `par` rows + `CType::Int32` C worker dispatch), and graduated
  `par-workers-cross-const-views-keyed-stores-tuples-fns-and-narrow-rows.loft` and
  `par-workers-refuse-writes-through-place-returns-links-and-tuple-closures.loft` in
  `loft-suite/rules/concurrency/C-Det/`.
- [x] **W0d (`XS`–`S`) — Pass 4 (`#2658` non-vector `map`/`filter`/`reduce` × closures, views, `D-iter-19`):**
  Built crossing probes [`probes/84`](probes/84-comb-closures-captures.loft)–[`probes/89`](probes/89-comb-width32.loft)
  across `--interpret` (store-reuse and `LOFT_STRICT_STORES=1 LOFT_POISON=1 LOFT_LEAK_CHECK=1
  LOFT_LIFETIME_CHECK=-`), `--native` (`LOFT_NATIVE_LEAK_CHECK=1`), and `#width 32`, uncovered and fixed
  11 compiler / store-lifetime defects (`reduce` coroutine/item-absence loop termination for
  `iterator<boolean>` / `iterator<text>` / `iterator<(…)>` yields, free-call `map`/`filter`/`reduce` on
  `&` link parameters, keyed view `mark_inline_ref` leak on untaken branches, pass-1 `parse_map` /
  zero-arg `last_forward_call` / `resolve_late_lambda_returns` for late-declared callbacks and `reduce`
  inits, boxed `__tuple` accumulators + `unbox_tuple_from_dbref_p2` for heap-carrying tuple folds,
  fresh-store struct / struct-enum literal `init` seeding without `COPY_FREE_SOURCE` re-free, NRVO
  `var_bound_from_fresh_call` + pass-1 `"Vector comprehension"` / `"reduce"` / `"predicted_vec_call"`
  blocks, `rewrite_generic_vector_binds` + `__vdb_` dep preservation + `owned_vec_into_buffered` for
  generic and loop-rebound vector accumulators, `block_self_snapshot` + literal-receiver `lhs_before` +
  `redirected_to_snapshot` capture-adoption exclusion for self-reading `map`/`filter` destinations,
  comment/literal-aware `count_declared_fn_names` for `"fn filter"` strings, and `parse_lambda*`
  `assign_target` save/reset for nested combinators), and graduated
  `loft-suite/rules/iteration/I-Map/combinators-cross-closures-views-links-tuples-and-generators.loft`.

### W1 — Documentation, comparison-page accuracy, and self-expiring negative guards (`XS`–`S`)

- [x] **W1a (`XS`) — Update [VS_RUST.md](../../VS_RUST.md) and [VS_RUST-history.md](../../VS_RUST-history.md) against shipped work:**
  - Row 6 ("What sets loft apart"): added `-> &T` / `-> const &T` place-returning functions (`@FR-B-RefType-Return`, `@PLN232`) beside `&` parameters, checked by `B-RefType-Return/` and `tests/comparisons/parameters.loft`.
  - Row 1 ("What loft lacks"): repointed from un-run `probe 16` to `loft-suite/rules/calls/F-ParamHeap/same-place-heap-parameters-alias.loft` (`W2a`) plus `Const-Value` and `C-Det` refusal guards.
  - Row 2 ("What loft lacks"): repointed to `loft-suite/rules/binding/B-Copy/a-re-bind-of-a-whole-local-copies-in-every-spelling.loft` and `@C86`.
  - Row 3 ("What loft lacks"): dropped the stale *"an interface method cannot have a default body"* claim (`@PLN235`, `@FR-G-Default`) and wired `G-Scope` refusal guards.
  - Row 5 ("What loft lacks"): removed the stale vector-only source and scalar/text-only `reduce` accumulator claims (`#2658` + `#2712`, `D-iter-18` & `D-iter-19` closed), recording `vector`/`hash`/`sorted`/`index`/`trie`/`spatial`/`iterator<T>` sources, heap accumulators, `text`-source refusal (`2658b`), and eager stage materialisation (re-touch only if `W3e` changes eagerness).
- [x] **W1b — Bring [`00-vs-rust.html`](../../../00-vs-rust.html) and `tests/comparisons/` into step:**
  Added the `first_slot` `-> &integer` example and prose (§ 3), C-runtime + store-record lifetime safety prose (§ 3), `x#remove` (§ 6), default `fn` interface bodies + `Self.Item` companion types (§ 12), and `@FR-C-Shared` / `@FR-C-Impure` `par` worker rules (§ 14), verified verbatim against `tests/comparisons/*.loft` (`rule_tags.py fences`).
- [x] **W1c (`XS`) — Clean up adjacent doc drift surfaced by the audit:**
  - [SUBJECTS.md](../../SUBJECTS.md): aligned `ecosystem` with `@C170`/`@C78` + `PACKAGES_C_BINDING.md` + `tests/lib_rustc_free.rs`, `parameters` with `-> &T` / `-> const &T`, `generics` with `G-Default` / `G-Companion` / `G-Scope`, and `parallel` with `@FR-C-Shared` + `@C3` browser Web Workers.
  - [INTERFACES.md](../../INTERFACES.md) & [INTERFACES-history.md](../../INTERFACES-history.md): verified `loft-suite/attic/scripts/86-interfaces.loft` (`test_bounded_for_loop_struct` live and passing 11/11 on both backends), removed the stale commented-out warning, and moved the dated `P136` incident note to `INTERFACES-history.md` (`DOC_CONTRACT.md`).
- [x] **W1d — Wire `@EXPECT_ERROR` CI guards to refusal rows in [VS_RUST.md](../../VS_RUST.md):**
  Every refusal claim in `VS_RUST.md` ("What loft lacks" rows 1, 3, 5, 6, 8) now cites a PR-gated `@EXPECT_ERROR` suite cell or Rust refusal test (`Const-Value/...-refused.loft`, `C-Det/a-par-worker-refuses-...`, `C-Det/par-workers-refuse-...`, `C-Det/a-closure-or-fn-value-is-not-a-par-worker-refused.loft`, `G-Scope/an-interface-is-a-bound-not-a-type-refused.loft`, `G-Scope/an-interface-cannot-extend-another-refused.loft`, `I-Map/2658b-a-text-is-not-a-combinator-source.loft`, `L-Escape/a-capturing-closure-is-not-an-element-of-a-collection.loft`, `L-Escape/inferred-collection-of-closure-carrying-struct-refused.loft`, `tests/lib_rustc_free.rs`).

### W2 — Formal rules, deviations and probe graduation (`XS`–`S`)

- [x] **W2a — R1 (`both(a, a)`) rule + guard:** Stated same-place heap parameter aliasing (including `const` sibling parameters and the C-backend `restrict` soundness boundary) in [formal/calls.md](../../formal/calls.md) `(F-ParamHeap)`, and graduated [`probes/16-twice.loft`](probes/16-twice.loft) into `loft-suite/rules/calls/F-ParamHeap/same-place-heap-parameters-alias.loft`.
- [x] **W2b — Open-set dispatch idiom & `#318` inferred-collection fix:** Analysis showed the original `probes/09-vtable.loft` (`[Shape { area: |s| s * k }]`) bypassed `#318` sink R3 (`@C75`/`@C116`) via an unannotated literal, causing a use-after-free and double-free on heap captures.  Extended `(L-Escape)` in [formal/closures.md](../../formal/closures.md), closed the inferred-collection loophole across literals, comprehensions, `map`, `filter`, and generic monomorphs (`Parser::refuse_closure_carrying_collection`), added falsified guard `inferred-collection-of-closure-carrying-struct-refused.loft`, and guarded the sound open-set idiom (data fields + non-capturing `fn` fields) in `open-set-dispatch-via-fn-field-structs.loft` and [`probes/09-vtable.loft`](probes/09-vtable.loft).
- [x] **W2c — Lift `D-iter-19` in [formal/iteration.md](../../formal/iteration.md) ([`@GH2712`](https://github.com/loft-lang/loft/issues/2712)):** `Parser::parse_reduce` (`src/parser/control.rs`) now seeds `reduce_acc` in its own store and calls the fold through `reduce_fn` (`CallRef`) across non-vector sources, closing `D-iter-19` (`iteration.md` `OPEN: 0`, guarded by `loft-suite/rules/iteration/I-Reduce/2712-non-vector-reduce-folds-into-heap-accumulators.loft`).

### W3 — Design decisions and owner calls (`XS`–`M`)

- [x] **W3a (`XS`–`S`) — R4 (`@C174`, no syntax/AST macros; metaprogramming via types, reflection and generics):** Recorded `C174` in [DESIGN_DECISIONS_SYNTAX.md](../../DESIGN_DECISIONS_SYNTAX.md), [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md), [DESIGN_DECISIONS-history.md](../../DESIGN_DECISIONS-history.md), and [DESIGN_DECISIONS_WORKLIST.tsv](../../DESIGN_DECISIONS_WORKLIST.tsv), guarded by `c174_macro_and_derive_syntax_are_not_part_of_loft` in `tests/parse_errors.rs`, added `metaprogramming` to [SUBJECTS.md](../../SUBJECTS.md), and updated [VS_RUST.md](../../VS_RUST.md) rows 7 ("What sets loft apart") and 4 ("What loft lacks").
- [x] **W3b — R6b (`par` read-only struct/collection context arguments, extra-arg typing, and `&T`/`tuple`/`fn` soundness):** Shipped in [`@PLN234`](../234-par-worker-calls.md) ([loft-lang/plans#234](https://github.com/loft-lang/plans/issues/234), steps P1–P5; `VS_RUST.md` rows 1 & 6 and `00-vs-rust.html` § 14 updated).
- [x] **W3c — R1 / R6 (`@FR-C-Impure` and `src/scopes/par_safety.rs`):** Shipped in [`@PLN234`](../234-par-worker-calls.md) step P2 (taint-aware `par_writes.rs` + removal of dead `par_safety.rs`; `@FR-C-Impure` keeps I/O purity as an unchecked user contract).
- [x] **W3d (`XS`) — R3 (`@C175`, no runtime vtable/type-erased interface values; compile-time generics open to grow):** Default `fn` method bodies shipped in [`@PLN235`](../235-interface-default-methods.md) ([loft-lang/plans#235](https://github.com/loft-lang/plans/issues/235), `@FR-G-Default`, fixing [`@GH2704`](https://github.com/loft-lang/loft/issues/2704); companion `&T`/`&Self` bugs [`@GH2701`](https://github.com/loft-lang/loft/issues/2701)–[`@GH2703`](https://github.com/loft-lang/loft/issues/2703) fixed). Recorded `C175` in [DESIGN_DECISIONS_SYNTAX.md](../../DESIGN_DECISIONS_SYNTAX.md) keeping runtime vtable/FFI-like interface structures out (`@FR-G-Scope`) while leaving compile-time generic/interface generalisations (e.g. specialising `type_of`/`field_value`/`#fields`/`:j` in `monomorph.rs`) open onto existing store and value layouts.
- [x] **W3e (`S`–`M`) — R5 (Inspected making `map`, `filter`, and friends lazy via generators — declined in favour of eager `vector<U>` + bug fix, [`probes/90`](probes/90-gen-chain-bench.loft)):**
  Probed lowering `map`/`filter` into `iterator<T>` coroutine generators across `--interpret`,
  `--native`, and `--native --ship` (2,000 elements × 2,000 iterations = 4M input / 2M output):
  1. **Carrier & speed:** On `--native --ship` (`-O3`), the generator chain ran in `17.3–20.1 ms`
     (collect) / `17.0 ms` (sum) — **2.5–3.4× slower** than today's eager `map(filter(v, p), f)`
     (`5.1–8.0 ms` / `5.0 ms`) and **7–9× slower** than `[for x in v if p { f }]` (`2.4 ms`) /
     `for x in v if p` (`1.8 ms`); on `--interpret` it ran in `375 ms` vs `154 ms` eager and
     `106 ms` comprehension (`OpCoroutineNext` suspends/resumes a stackful heap coroutine frame on
     every yielded element, blocking `-O3` inlining and vectorisation).  Generators only win on
     early-exit loops (`break` at 5 of 20,000 elements: `0.10 ms` vs `24.3 ms` eager).
  2. **Contract & ergonomics:** Changing `map`/`filter` to return `iterator<U>` would break
     `w = v.map(f); w[0]` / `len(w)` / `"{w}"`, `(I-Comp)` self-referential destination snapshots,
     and non-generator `-> iterator<T>` return helpers (`@FR-G-Return`).  Owner decision: keep
     `map`/`filter` returning eager `vector<U>` (0 consumer/library calls vs 56 comprehensions).
  3. **Compiler bug exposed & fixed:** Probing generator lambdas capturing closures exposed a
     both-backend double-free whenever an unbound closure literal (IIFE, generator-lambda IIFE, or
     HOF argument) captured another closure or 3+-level closure chains stood down outer-before-inner.
     Fixed in `captured_record_stand_down` (`src/scopes/get_free_vars.rs`) and `src/store_records/`
     (`@catches: LOFT_NO_CAPTURED_STAND_DOWN_ORDER`), guarded in
     `loft-suite/rules/closures/L-CapOwn/unbound-and-chained-closures-release-captured-closures-once.loft`.

### W4 — R11 closed-loop consumer & library follow-through (`XS`–`S`)

`origin/tuxedo-pr2700-next` (`6982f6c6f`..`aeee2ee8a`) landed `doc/claude/CONSUMER_REVIEW.md`,
`scripts/consumer_review.py`, `A-consumer-review` on the release checklist, `in-tree lib/` fixes,
`2026-12` audit reports across all 18 targets, and active PR waves across `loft-libs-*`
(`loft-libs-core#66` `crypto 0.5.2`, `loft-libs-docs#9`, `loft-libs-plugins#12`,
`loft-libs-game#44`, `loft-libs-assets#23`, `loft-libs-graphics#129`, `loft-libs-world`) and the
consumer repos.  Still required so future release cycles enforce the same closed loop mechanically:

- [x] **W4a — Gate `--done` on actioned `## Outcome` sections + registry publish check:**
  Landed on `tuxedo-pr2700-next` (`9ed7ab1f00`): `consumer_review.py` now requires a non-empty, actioned `## Outcome` section without `TODO`/`TBD`/`pending`, outcomes are recorded across all 10 `in-tree` + `loft-libs-*` reports, and all 33 merged library releases (`crypto 0.5.2`, `cbor 0.1.15`, `zttext 0.1.7`, `stage 0.21.3`, `drawing 0.5.4`, `graphics 0.14.5`, etc.) are published and re-signed in `loft-lang/registry` (`6f672bc`).
- [x] **W4b — Fix `scripts/consumer_review.py` issue scanners:**
  Landed on `tuxedo-pr2700-next` (`9ed7ab1f00`): `closed_issues_in_git()` restricted to `(?:Fixes|Closes|Resolves) #(N)` trailers + `PROBLEMS.md`, and `scan_lifted` widened to bare `#NNN` / `issues/NNN` citations.
- [x] **W4c — Promote migrated `gate = no` consumers into `consumer-main-health.yml`:**
  Landed on `tuxedo-pr2700-next` (`097a8a6ada`): all 8 owned project PRs (`routing#74`,
  `zero-trust-shared-files#122`, `tile-world-game#1`, `crawler#23`, `dryopea#6`, `moros#30`,
  `hexbody#2`, `crew_punk#1`) merged to `main`, `Moros-Economy-Development#16` opened for external
  maintainer approval, and `tile-world-game`, `hexbody`, `routing`, and `zero-trust-shared-files`
  promoted to `gate = yes` in `.github/workflows/consumer-main-health.yml` and `CONSUMER_REVIEW.md`.

### W5 — Re-scan findings: closure-lifetime defects and CI citation hygiene (`XS`–`S`)

- [x] **W5a (`XS`) — Re-scan `R1`–`R11`, `probes/01`–`90`, `00-vs-rust.html`, `OCAML_BAR.md`, and all 18 `2026-12` consumer/library audits:**
  Confirmed the four shipped lifts (`-> &T`, `par` context args, default interface bodies, general
  `map`/`filter`/`reduce`) resolved every active consumer pain point; confirmed enum-variant
  functional update (`Circle { r: 5.0, ..c }`), untyped lambdas in generic HOFs (`apply(5, |n| { n + 1 })`),
  exhaustive nullable `match`, and generic struct methods already work on both backends; and surfaced
  the closure-lifetime bugs (`W5b`–`W5c`), probe-citation gaps (`W5d`), compile-time generic lifts
  (`W6a`–`W6c`), and Rust-inspired ergonomic/safety lifts (`W7a`–`W7d`) below.
- [ ] **W5b (`XS`) — Fix `returned_closure_records` explicit-`return` call-argument leak (`src/scopes/capture_adoption.rs`):**
  `Value::Return(inner)` walks the entire `inner` subtree (`inner.walk`), treating a closure passed
  as a synchronous call argument inside an explicit `return f(fn(...) { ... });` as escaping the
  frame and leaking its captures on both backends.  Route explicit `Value::Return(inner)` through
  result-position `delivered` (matching tail expressions), update `store_records` if needed, and
  graduate a falsified `@catches:` guard in `loft-suite/rules/closures/L-CapOwn/`.
- [ ] **W5c (`XS`–`S`) — Fix `closure_keep` double-free when rebinding a `fn` local after another closure captured it:**
  `s1 = fn(x) { x + a }; outer = fn(x) { s1(x) }; s1 = fn(x) { x + b };` overwrites `s1`'s
  `depend()` from `[___clos_1]` to `[___clos_3]`, releasing `___clos_1` twice (`outer`'s cascade +
  frame/`__fkeep` release) on both backends while `store_records` misses the re-free.  Fix in the
  three places (`compiler` + `store_records` + falsified `@catches:` guard in
  `loft-suite/rules/closures/L-CapOwn/`).
- [ ] **W5d (`XS`) — Replace remaining un-run probe citations in [VS_RUST.md](../../VS_RUST.md) ("What sets loft apart" rows 3, 4, 8):**
  Point rows 3, 4, and 8 away from *"a probe of the quoted shape"* to concrete PR-gated suite/test
  files (`E-Uncomp`, `E-Assert` / `--production`, `C-Par`, `G-Yield`), fulfilling
  [`_INVESTIGATION_TEMPLATE.md`](../_INVESTIGATION_TEMPLATE.md#closing-an-investigation-plan-required)
  obligation #2.

### W6 — Compile-time generics and metaprogramming lifts (`@C174` & `@C175`, `XS`–`M`)

All three lower onto loft's existing monomorphiser and concrete store/value structures with zero
runtime vtable or FFI representations:

- [x] **W6a (`XS`–`S`) — Specialise `type_of`, `field_value`, and `for f in x#fields` inside `<T>` generics:**
  Specialised `type_of`, `field_value` (single-position and path, including narrow integer vectors under `--width 32`), `type_name`, and `for f in x#fields` (on `T`, `&T`, and open generic structs `Grid<T>`) per concrete monomorph (`@FR-G-Mono`), made `FieldValue` payloads `pub v`, fixed a duplicate `stack.grow(16)` in `gen_set_first_ref_var_copy`'s `O-B1` move arm, guarded in `loft-suite/rules/interfaces/G-Mono/`, and updated [VS_RUST.md](../../VS_RUST.md) rows 7 & 4.
- [x] **W6b (`S`) — Built-in structural and JSON formatting (`"{x}"` and `"{x:j}"`) inside `<T>` generics:**
  Added `(G-Sat-Print)` (`@FR-G-Sat-Print`) in `bounds.rs`, `monomorph.rs`, `generics.rs`, and `operators.rs` so structs (without a plain `fn to_text`), enums, variants, `vector<T>`, and 2-parameter `operator to_text(self, spec: text)` satisfy `Printable` and format via `"{x}"`, `"{x:j}"`, `.to_text()`, and `x as text` in monomorphs unless overridden by `operator to_text`; guarded in `loft-suite/rules/interfaces/G-Sat-Print/`.
- [x] **W6c (`XS`) — Companion types (`B.Item`) in generic parameter position + stale doc cleanup:**
  Populated header bounds ahead of `parse_arguments`, extended `self_assoc_type`, `callee_param_hint`, and `template_ranks` (`@FR-G-Companion`, `@FR-G-Select`) so `B.Item`, `&B.Item`, `vector<B.Item>`, `B.Item?`, forward-declared bounds, multi-bounds, overload ranking, and short-lambda hints work in generic signatures; updated [formal/interfaces.md](../../formal/interfaces.md), [INTERFACES.md](../../INTERFACES.md), and [OCAML_BAR.md](../../bars/OCAML_BAR.md) `A8` (`PASS`), and guarded in `loft-suite/rules/interfaces/G-Companion/`.

### W7 — Rust-inspired ergonomic and safety lifts (`XS`–`M`)

- [ ] **W7a (`XS`) — Struct and enum-variant field-init shorthand (`Pt { x, y }`):**
  Desugar `Ident { x, y, z: expr }` to `Ident { x: x, y: y, z: expr }` in record and enum-variant
  literals (matching existing `match` / `is` pattern shorthand and eliminating the current
  `Expect token ;` + `Unknown type null` cascade).  Update `formal/operational.md`,
  [LOFT_LITERALS.md](../../LOFT_LITERALS.md), [OCAML_BAR.md](../../bars/OCAML_BAR.md), and the
  `loft-write` skill, with a both-backend suite guard.
- [ ] **W7b (`XS`) — Warn on empty-body non-`void` stubs (`fn area(self: Rect) -> float { }`):**
  Audit existing corpus/tests first, then emit a compile-time warning (denied under
  `LOFT_DENY_WARNINGS=1`, naming an explicit default return as the cure) when a value-returning
  function has an empty `{ }` body — closing the silent-`0.0` stub trap noted in
  [`00-vs-rust.html`](../../../00-vs-rust.html#enum-dispatch) § 10 and
  [OCAML_BAR.md](../../bars/OCAML_BAR.md) `D2` while keeping `@C80` default semantics.
- [ ] **W7c (`XS`–`S`) — Interface superbounds (`interface ReadWrite: Read + Write`):**
  Expand superinterface bounds onto the sub-interface's required method, operator, and companion
  set at compile time, lifting the `@FR-G-Scope` superinterface refusal and updating
  `formal/interfaces.md`, [INTERFACES.md](../../INTERFACES.md), [VS_RUST.md](../../VS_RUST.md) row 3,
  and `loft-suite/rules/interfaces/G-Scope/`.
- [ ] **W7d (`S`–`M`) — Early-exit guard narrowing (`if !(s is Variant { field }) { return …; }`, Rust's `let … else`):**
  Design (`design-protocol` + `store_records`) and implement scope and store-lifetime rules so a
  negated `is` test whose `then` block diverges (`never`-typed: `return` / `break` / `continue` /
  `panic`) binds its captured variant fields in the remainder of the enclosing block, complementing
  `if s is Variant { field } { … }` (`@FR-E-Is`).

### W8 — Crossing pass over `W6`–`W7` and clean plan closure (`XS`–`S`)

- [ ] **W8a (`S`) — Pass 5 crossing (`probes 91+`):**
  Cross `W6a`–`W6c` and `W7a`–`W7d` with `-> &T`, default interface methods, closures, and `par`
  across `--interpret` (`LOFT_STRICT_STORES=1 LOFT_POISON=1 LOFT_LEAK_CHECK=1
  LOFT_LIFETIME_CHECK=-`), `--native` (`--ship`), and `#width 32`, fixing every uncovered defect
  before closure.
- [ ] **W8b (`XS`) — Clean plan closure:**
  Mark every [§ Documentation](#documentation) line `[x]` with its commit(s), verify zero incoming
  design/check links point to un-run probes in `plans/231-against-rust/`, trim `README.md` and
  `restrictions.md` to closure-record shape, remove `@PLN231` from [ROADMAP.md](../../ROADMAP.md),
  run `check_doc_drift.sh` + `doc_lint.py --gate`, and swap `loft-lang/plans#231` from
  `status:active` to `status:finished` + close.

## Documentation

- [x] [VS_RUST.md](../../VS_RUST.md) & [VS_RUST-history.md](../../VS_RUST-history.md) — rows 1, 2, 3, 5, 6 and 8 updated with PR-gated positive and `@EXPECT_ERROR` checks (W1a, W1d, W3e).
- [x] [`00-vs-rust.html`](../../../00-vs-rust.html) via `tests/comparisons/` — § 3 (`-> &T`, C-runtime + store-record checks), § 6 (`x#remove`), § 12 (default `fn` bodies + `Self.Item` associated types), § 14 (`@FR-C-Shared` + `@FR-C-Impure`) (W1b).
- [x] [SUBJECTS.md](../../SUBJECTS.md) — `ecosystem`, `parameters`, `generics` (`@C175`) and `parallel` updated (W1c, W3d), and `metaprogramming` (`@C174`) added (W3a).
- [x] [INTERFACES.md](../../INTERFACES.md) & [INTERFACES-history.md](../../INTERFACES-history.md) — default method bodies shipped and documented (`@PLN235`), `@C175` cited, `86-interfaces.loft` note resolved, and dated `P136` history moved to companion (W1c, W3d).
- [x] [STDLIB.md](../../STDLIB.md) — updated combinator source kinds (`vector`, keyed collections, `iterator<T>`), eager `vector` returns, and general `reduce` accumulators (`#2658`, `#2712`, `W3e`).
- [x] [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md) & [DESIGN_DECISIONS_SYNTAX.md](../../DESIGN_DECISIONS_SYNTAX.md) — `C174` (R4, no syntax/AST macros; metaprogramming via types, reflection and generics) and `C175` (R3, no runtime vtable interface structures; compile-time generics open to grow) recorded and guarded (W3a, W3d).
- [ ] [VS_RUST.md](../../VS_RUST.md) & [`00-vs-rust.html`](../../../00-vs-rust.html) — refresh rows 3, 4, 8 ("What sets loft apart") for `W5d`, rows 3–4 ("What loft lacks") for `W6a`–`W6c` & `W7c`, and § 10 / § 12 prose & `tests/comparisons/` for `W6b`, `W7a`–`W7d`.
- [ ] [INTERFACES.md](../../INTERFACES.md), [formal/interfaces.md](../../formal/interfaces.md), and [formal/operational.md](../../formal/operational.md) — update `B.Item` parameter support (`W6c`), `Printable` structural satisfaction (`W6b`), interface superbounds (`W7c`), field-init shorthand (`W7a`), and `let … else` negated `is` narrowing (`W7d`).
- [ ] [LOFT_LITERALS.md](../../LOFT_LITERALS.md), [LOFT_CONTROL.md](../../LOFT_CONTROL.md), [DIAGNOSTICS.md](../../DIAGNOSTICS.md), [OCAML_BAR.md](../../bars/OCAML_BAR.md), and `.claude/skills/loft-write/` — document field-init shorthand (`W7a`), empty-stub warning (`W7b`), generic reflection/`#fields` (`W6a`), and `let … else` (`W7d`).

## See also

[STRONG_POINTS.md](../../STRONG_POINTS.md) · [OWNERSHIP_MODEL.md](../../OWNERSHIP_MODEL.md) ·
[THREADING.md](../../THREADING.md) · [PERF_PORTAL.md](../../PERF_PORTAL.md) ·
[COMPATIBILITY.md](../../COMPATIBILITY.md) · [bars/](../../bars/README.md)
