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
| C — Spinoffs, crossing passes, and ecosystem follow-through | 🟢 `W0`–`W9` completed and verified (`-> &T`, `@PLN235` default bodies, `@PLN234` `par` context args, `#2658`/`#2712` combinators, `@C174`, `@C175`, `W3e`/`W5b`/`W5c` closure fixes, all 18 `2026-12` consumer/library upgrades, `W6a`–`W6c` generic reflection/`#fields`/structural `Printable`/`B.Item` params, `W7a`–`W7d` field-init shorthand, `empty-body-return`, interface superbounds, and `is` / `is not` alternations, `W8a`–`W8d` Pass 5 library & multi-probe crossings + suite/slot-matrix/`RULE_CROSSINGS`, and `W9a`–`W9d` feature catalogue, `CHANGELOG.md`, user docs, and probe/plan hygiene); kept open (`status:active`) as a standing verification instrument until owner sign-off |

## Goal

Find the restrictions that BITE us — the ones a real program written in loft runs into — and,
for each, investigate whether we can lift it.  A restriction that only reads badly on a
comparison page is not this plan's work.

This plan stays open as a standing verification and hygiene instrument rather than rushing to
closure:

1. **Zero cruft accumulation across feature lifts.**  Every feature shipped from this comparison
   (`@PLN232` `-> &T`, `@PLN234` `par` context arguments, `@PLN235` default interface bodies,
   `#2658` non-vector `map`/`filter`/`reduce`, `W6a`–`W6c`, `W7a`–`W7d`) gets a dedicated
   crossing pass against `00-vs-rust` idioms, `OCAML_BAR.md` / `LUA_BAR.md`, `doc/claude/formal/`
   rules, and all runtime/library configurations, and **all uncovered defects are fixed on both
   backends before starting the next crossing pass or feature**.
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
| R11 | Consumers work around restrictions loft has lifted | **yes** — dryopea's notes cite 13 loft issues, all closed | lifted; `CONSUMER_REVIEW.md` + 18 `2026-12` upgrades shipped (`W4`) | nothing tells a consumer an issue closed | 42–52 |
| R10 | A function cannot return a place (`-> &T`) | **yes** — dryopea's lost writes through an accessor (loft#894, LOFT_GOTCHAS.md § Values, copies and tail calls) | shipped (`@PLN232`), Pass 1 crossing defects fixed (`@GH2707`–`@GH2711`) | the refusal at the `&` return type; `(F-Ret)` names a `&T` return as its exception | 18–30, 61–71 |
| R1 | No proof against aliasing or data races | one loft-found case (loft#1605); no consumer | partial; the data-race half is not one (`@FR-F-ParamHeap`, `@FR-C-Shared`) | @C79, @C86; `par` isolation | 03, 04, 13, 14, 16 |
| R2 | No moves, no consuming `self` | through R10: copies are what accessors lose writes to | by design | @C86 | 03 |
| R3 | No dynamic dispatch on interfaces | no consumer evidence | by design at runtime (`@C175`); default `fn` bodies (`@PLN235`), structural `Printable` (`W6b`), `B.Item` params (`W6c`), and superbounds (`W7c`) shipped | `@C175`, `@FR-G-Scope`, `@FR-G-Iface` | 05, 06, 09, 72–77, 91+ |
| R4 | No syntax/AST macros (`macro_rules!`, `derive`) | no consumer evidence | by design (`@C174`); generic reflection (`type_of`/`field_value`) & `#fields` shipped (`W6a`) | `@C174`, `@FR-G-Mono` | 17, 91+ |
| R5 | `map`/`filter`/`reduce` take only a vector | no consumer evidence; kept for habit users (owner) | lifted (`#2658` + `#2712`, Pass 4 crossing `W0d` clean; eager `vector<U>` retained after `W3e`) | `formal/iteration.md` `(I-Map)`/`(I-Filter)`/`(I-Reduce)` | 31–41, 84–90 |
| R6 | Closures: not in a collection; `par` takes no reference | loft-found only (loft#1358, #2492) | partial (`par` read-only context arguments shipped in `@PLN234`; closure lifetime bugs fixed in `W3e`, `W5b`, `W5c`) | @C116, @C74, @C115; `par` isolation | 07, 08, 09, 14, 15, 78–83, 91+ |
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
| R1 `both(a, a)` | semantic — stated in `(F-ParamHeap)` (`W2a`) | same-place heap aliasing is well-defined (`@FR-F-ParamHeap`); C `restrict` stays an unexercised cost hypothesis because aliasing is permitted unless proven disjoint |
| R2 moves | semantic copy (@C86); the copy's COST is the optimisation layer's (last-use elision) | a cost complaint widens the elision, never the semantics |
| R3 interface values, default bodies | semantic surface | default `fn` bodies (`@PLN235`), structural `Printable` (`W6b`), `B.Item` parameters (`W6c`), and `interface Sub: Base₁ + Base₂` superbounds (`W7c`) **shipped**; `@C175` keeps runtime interface vtables/fat pointers out |
| R4 syntax/AST macros | semantic surface | `@C174` declines macros/`derive`; monomorphised `type_of`/`field_value`/`type_name`/`#fields` **shipped** (`W6a`, `@FR-G-Mono`) |
| R7 speed | cost | the perf portal's work (@C136) |
| R8 Rust crates | representation (@C170: one backend set that agrees) | not liftable without a backend |
| R9 the freeze | neither — process (@PLN102) | — |
| LOFT.md § Limits (300, 254 variants, 64 KiB) | representation | each a constant of the implementation; no consumer evidence |

### The natural form owes its speed (GOALS.md § F)

The reason the layers are kept apart: *"the most natural spelling of a program is the CANONICAL
spelling, and the compiler owes it the efficient code"* (GOALS.md § F, the owner's ruling), and
a loft rewrite for speed is the last resort (`(Perf-Teach)`, PERFORMANCE.md).  Measured on main,
both backends, timed inside the program with `ticks()` (probes 55–60; the answers checked by hand):

| Natural form | Hand rewrite | C | interpreter | Verdict |
|---|---|---|---|---|
| bind a field to a local (`fl = w.f; fl.d[i]`) — dryopea: *"NEVER bind a FlowField to a local … 2250×"* | index inline | 18–34 ms against 26–30 ms | 261–300 ms against 236–313 ms | no gap: the note is stale |
| `for r in v` over records with three text fields — routing: walk by index | `while i < len(v) { v[i] … }` | 5.8–5.9 ms against 7.9–8.0 ms | 244–249 ms against 229–234 ms | no gap; the natural form is faster on C |
| `map(filter(v, p), f)` | `[for x in v if p(x) { f(x) }]` | 5.1–8.0 ms (`--ship`) / 30–35 ms against 2.4–5.3 ms (`--ship`) / 4.0 ms | 154 ms against 106 ms | ~2× on `--ship` (comprehension is the corpus's natural spelling; `iterator<T>` generator chain is 17.3–20.1 ms on `--ship` / 375 ms on `--interpret`, [`probes/90`](probes/90-gen-chain-bench.loft)) |

## Per restriction

The cause, the measurements and the lift of each restriction are in
[restrictions.md](restrictions.md), one section per ID.

## Open work

Work through each crossing pass to zero open defects before advancing to the next topic, bring
comparison docs, feature catalogue, `CHANGELOG.md`, user docs, slot matrix, `RULE_CROSSINGS`,
and consumer/library follow-through into closed-loop enforcement, and keep `@PLN231` open as an
active verification instrument until every hygiene and crossing obligation holds cleanly.

### W0 — Staged feature crossing passes (zero-cruft rule: fix all found issues before next pass)

- [x] **W0a (`M`) — Pass 1 (`@FR-B-RefType-Return` × `00-vs-rust` idioms, `probes 61–71`):**
  [`@GH2707`](https://github.com/loft-lang/loft/issues/2707)–[`@GH2711`](https://github.com/loft-lang/loft/issues/2711)
  fixed and guarded across `loft-suite/rules/binding/B-RefType-Return/`.
- [x] **W0b (`S`–`M`) — Pass 2 (`@PLN235` `@FR-G-Default` interface default bodies × `-> &T`, generics, closures, associated types, `probes 72–77`):**
  Fixed all 6 uncovered defects and graduated
  `loft-suite/rules/interfaces/G-Default/default-methods-cross-place-returns-enums-closures-and-late-types.loft`.
- [x] **W0c — Pass 3 (`@PLN234` `par` typed context arguments × `-> const &T` views, nested stores, tuples, `fn` refs, `probes 78–83`):**
  Fixed all 8 uncovered defects across `--interpret`, `--native`, `#width 32`, and `--html` Web Workers, and graduated
  `par-workers-cross-const-views-keyed-stores-tuples-fns-and-narrow-rows.loft` +
  `par-workers-refuse-writes-through-place-returns-links-and-tuple-closures.loft` in `loft-suite/rules/concurrency/C-Det/`.
- [x] **W0d (`XS`–`S`) — Pass 4 (`#2658` non-vector `map`/`filter`/`reduce` × closures, views, `D-iter-19`, `probes 84–89`):**
  Fixed all 11 uncovered compiler / store-lifetime defects and graduated
  `loft-suite/rules/iteration/I-Map/combinators-cross-closures-views-links-tuples-and-generators.loft`.

### W1–W4 — Comparison accuracy, formal deviations, design decisions, and consumer upgrades

- [x] **W1 (`W1a`–`W1d`):** `VS_RUST.md`, `VS_RUST-history.md`, `00-vs-rust.html`, `SUBJECTS.md`, `INTERFACES.md`, and `@EXPECT_ERROR` refusal guards (`9b4bfd893`).
- [x] **W2 (`W2a`–`W2c`):** `(F-ParamHeap)` rule + guard, `#318` inferred-collection closure refusal (`(L-Escape)`), and `D-iter-19` general `reduce` accumulators (`#2712`, `bdb6f0421`).
- [x] **W3 (`W3a`–`W3e`):** `@C174` (no syntax macros), `@PLN234`, `@FR-C-Impure`, `@C175` (no runtime vtables), and `W3e` lazy-combinator coroutine measurement (`probes/90`) + chained-closure stand-down fix (`5699613a3`).
- [x] **W4 (`W4a`–`W4c`):** `CONSUMER_REVIEW.md`, `scripts/consumer_review.py` `--done` / scanner gates, 33 library releases re-signed in `loft-lang/registry`, 8 owned consumer PRs merged + `consumer-main-health.yml` promoted (`Moros-Economy-Development#16` open awaiting external maintainer merge).

### W5 — Re-scan findings: closure-lifetime defects and CI citation hygiene

- [x] **W5a (`XS`):** Re-scanned `R1`–`R11`, `probes/01`–`90`, `00-vs-rust.html`, `OCAML_BAR.md`, and all 18 `2026-12` consumer/library audits (`a10eb2f93`).
- [x] **W5b (`XS`):** Routed explicit `Value::Return(inner)` through result-position `delivered` in `src/scopes/capture_adoption.rs` (`@catches: LOFT_NO_EXPLICIT_RETURN_DELIVERED`, `cf768cf93`).
- [x] **W5c (`XS`–`S`):** Fixed captured `fn`-local rebind double-free / loop leak across `src/scopes/{get_free_vars,closure_keep,capture_builds}.rs`, `src/parser/vectors.rs`, and `src/store_records/{call,ends}.rs` (`@catches: LOFT_NO_REBOUND_CAPTURED_FN_STAND_DOWN`, `cf768cf93`), guarded in `loft-suite/rules/closures/L-CapOwn/explicit-return-call-args-and-rebound-captured-fns-release-once.loft`.
- [x] **W5d (`XS`):** Replaced remaining un-run probe citations in [VS_RUST.md](../../VS_RUST.md) ("What sets loft apart" rows 3, 4, 8) with concrete PR-gated suite/test paths (`cf768cf93`).

### W6 — Compile-time generics and metaprogramming lifts (`@C174` & `@C175`)

- [x] **W6a (`XS`–`S`):** Specialised `type_of`, `field_value`, `type_name`, and `for f in x#fields` per concrete monomorph (`@FR-G-Mono`, `d98920697`).
- [x] **W6b (`S`):** Added `(G-Sat-Print)` (`@FR-G-Sat-Print`) structural and `"{x:j}"` JSON `Printable` satisfaction in `<T>` generics (`d98920697`).
- [x] **W6c (`XS`):** Admitted companion types (`B.Item`, `&B.Item`, `vector<B.Item>`, `B.Item?`) in generic parameter position (`@FR-G-Companion`, `d98920697`).

### W7 — Rust-inspired ergonomic and safety lifts

- [x] **W7a (`XS`):** Struct, generic-struct, open-generic-struct, struct-enum variant, and `..base` field-init shorthand (`Pt { x, y }`, `Circle { r }`, `Pt { x, ..base }`, `@FR-E-Record`, `cf768cf93` + `loft-suite` `1e7a2fd`).
- [x] **W7b (`XS`):** `warning[empty-body-return]` + `--explain` cure options on braced empty `{ }` non-`void`, non-`iterator<T>`, non-`&T` functions/methods (`@FR-F-Return`, `@F16`, `cf768cf93` + `loft-suite` `1e7a2fd`).
- [x] **W7c (`XS`–`S`):** Interface superbounds `interface Sub: Base₁ + Base₂` across required methods, operators, companion types, default methods (sub-over-super override), forward declarations, and overload specificity (`@FR-G-Iface`, `@FR-G-Scope`, `cf768cf93` + `loft-suite` `1e7a2fd`).
- [x] **W7d (`S`–`M`):** `is` and contextual `is not` over single variants and `|` alternations (`s is Dot | Pin`, `if s is not Circle { r } | Sphere { r } { return 0.0; }`), diverging-guard fall-through captures (including closure capture of narrowed pattern bindings), and variant-set flow narrowing (`@FR-E-Is`, `@FR-N-Guard`, `cf768cf93` + `loft-suite` `1e7a2fd`).

### W8 — Full Pass 5 crossings, suite graduation, `RULE_CROSSINGS`, and slot-matrix integration (`S`–`M`)

- [x] **W8a (`S`) — Initial single-file Pass 5 crossing (`probes/91-w6-w7-crossing.loft`):**
  Exposed and fixed open-generic `Parser::open_literal` shorthand desugaring (`src/parser/objects.rs`) and `Function::all_names_and_types` alias export for closures capturing `match` / `is` / `is not` pattern bindings (`src/variables/mod.rs`) across `--interpret` (strict/poison/leak/store-records), `--native`, `--native --ship`, and `--width 32` (`cf768cf93`).
- [x] **W8b (`S`–`M`) — Multi-probe & library-boundary Pass 5 crossings (`probes/92`–`96`, `STABILITY_METHOD.md § The feature crossing pass`):**
  Crossed `W6a`–`W6c` and `W7a`–`W7d` across `use`d compiled/interpreted library packages (`probes/lib92/w67lib` + `92-lib-crossing.loft` under `LOFT_REQUIRE_NATIVE=1 LOFT_HOSTED_VERIFY=1`), recursive `Expr` trees & loops (`93`), `&integer`/`&text` shorthand + `..base` variant updates + closures (`94`), forward-declared diamond superinterfaces + forward-declared associated-type bounds + `par` workers + `hash` combinators (`95`), and `#width 32` (`96`). Uncovered and fixed three compiler/hosted-library defects on both backends:
  1. Hosted C library export filtering (`src/data.rs`, `src/opt/native_key.rs`, `src/native_gate.rs`, `src/c/mod.rs`, pinned in `tests/hosted_unit.rs`) so packages declaring `pub interface` or `pub` generics build and verify C units (`3 of 3 function(s)`, `5 call(s) compiled and interpreted alike`);
  2. `Library::Variant` and `EnumName::Variant` (`::`) qualification in `is` and `is not` (plus `.` / wrong-enum cure errors and multi-field `Parent.Variant { f1, f2 }` detection in `src/parser/{match_captures,fields}.rs`);
  3. Pass-1 `assoc_bound_names` resolution (`src/parser/{mod,definitions,passes}.rs`) when an associated type's bound is forward-declared below the interface and its generic caller.
- [x] **W8c (`XS`–`S`) — Graduate Pass 5 crossing cells, record probe → CI test mapping, and write `RULE_CROSSINGS` + formal neighbour links:**
  Graduated Pass 5 cells into `loft-suite/rules/interfaces/{G-Iface,G-Mono}/` and `loft-suite/rules/operational/{E-Is,E-Record}/`, cited verified neighbour rules in `doc/claude/formal/{interfaces,operational}.md`, and recorded 8 verified crossing rows in [RULE_CROSSINGS-history.md](../../RULE_CROSSINGS-history.md) (`python3 scripts/crossings.py check`).
- [x] **W8d (`XS`–`S`) — Slot-matrix syntax rows & defect reach ledger (`SLOT_MATRIX.md`, `ISSUE_TRACKING.md`):**
  Added `op-is-alt`, `op-is-not`, `cn-field-shorthand`, and `cn-update-base` to `scripts/syntax_slots.tsv` + `scripts/syntax_expect.tsv` (removing `not` from `scripts/syntax_outside.tsv`), and recorded `PLN231-W3e`, `PLN231-W5b`, `PLN231-W5c`, `PLN231-W8a`, and `PLN231-W8b` in `scripts/slot_reach.tsv`.

### W9 — Feature catalogue, `CHANGELOG.md`, runnable user docs, and plan/probe hygiene (`S`–`M`)

- [x] **W9a (`S`) — Sync `loft-lang/features` catalogue + regenerate shadow (`catalogue-check.md`):**
  Updated `@F12`, `@F14`, `@F16`, `@F24`, `@F26`, `@F30`, `@F33`, `@F107`, `@F111`, and `@F113` in `loft-lang/features`, ran `make features-fetch && make features-gen`, and verified all generated `tests/docs/features/*.loft` + `tests/docs/33-features.loft` scripts on both backends.
- [x] **W9b (`XS`) — Update [CHANGELOG.md](../../../../CHANGELOG.md) (`## 2026-12`):**
  Added `May need a change in your code` (`warning[empty-body-return]`), `New` (general `map`/`filter`/`reduce`, `W6a`–`W6c` generic reflection/`#fields`/structural `Printable`/`B.Item` parameters, `W7a` field-init shorthand, `W7c` interface superbounds, `W7d` `is` alternations & `is not` guard narrowing), and `Bug fixes` (`#318` inferred closure collection refusal, `W3e`/`W5b`/`W5c` closure-lifetime fixes, `W8a`/`W8b` library/generic fixes).
- [x] **W9c (`S`) — Bring runnable user docs (`tests/docs/`), `LOFT_*.md`, and `OCAML_BAR.md` into step:**
  Updated `tests/docs/{06-function,07-vector,08-struct,25-generics}.loft` (+ regenerated HTML/Typst/`doc/examples.js`/`examples-index.tsv`), `tests/reference/{interfaces,skill-hofs}.loft`, [LOFT_DESIGN.md](../../LOFT_DESIGN.md), [LOFT_DATA.md](../../LOFT_DATA.md), [LOFT_LITERALS.md](../../LOFT_LITERALS.md), [LOFT_CONTROL.md](../../LOFT_CONTROL.md), [LOFT_DECLARATIONS.md](../../LOFT_DECLARATIONS.md), and [OCAML_BAR.md](../../bars/OCAML_BAR.md) `H1`.
- [x] **W9d (`XS`) — Clean up [`restrictions.md`](restrictions.md), stale probe headers, and skill review watermarks:**
  Updated `restrictions.md` (`R10`, `R11`, `R1`, `R3`) and `probes/06`–`71` headers, updated `.claude/skills/loft-write/SKILL.md` and stamped `scripts/skills-review.py --done loft-write`, and kept `@PLN231` open (`status:active`) as a standing verification instrument.

## Probe → CI guard mapping

| Probes | Topic | Permanent PR-gated test / guard |
|---|---|---|
| `01`–`17` | Stage-A ownership, interfaces, closures, `par`, reflection | `tests/comparisons/vs_rust_*.loft`, `loft-suite/rules/calls/F-ParamHeap/`, `loft-suite/rules/closures/L-Escape/` |
| `18`–`30`, `61`–`71` | `-> &T` / `-> const &T` place returns & Pass 1 crossings (`#2707`–`#2711`) | `loft-suite/rules/binding/B-RefType-Return/` |
| `31`–`41`, `84`–`90` | Non-vector `map`/`filter`/`reduce`, general `reduce`, Pass 4 crossings, lazy coroutine bench | `loft-suite/rules/iteration/{I-Map,I-Filter,I-Reduce}/`, `loft-suite/rules/closures/L-CapOwn/` |
| `42`–`60` | Retired consumer gotchas (`R11`) & natural-form speed (`GOALS.md § F`) | `tests/scripts/{876,935,962}-*.loft`, `tests/loop_binding_view.rs`, `scripts/consumer_review.py` |
| `72`–`77` | Default interface `fn` bodies (`@PLN235`) & Pass 2 crossings | `loft-suite/rules/interfaces/G-Default/` |
| `78`–`83` | `par` read-only context arguments (`@PLN234`) & Pass 3 crossings | `loft-suite/rules/concurrency/C-Det/` |
| `91`–`96` | `W6a`–`W6c` + `W7a`–`W7d` + hosted library Pass 5 crossings | `loft-suite/rules/interfaces/{G-Iface,G-Mono,G-Sat-Print,G-Companion}/`, `loft-suite/rules/operational/{E-Record,E-Is}/`, `tests/hosted_unit.rs`, `tests/slot_matrix.rs` |

## Documentation

- [x] [VS_RUST.md](../../VS_RUST.md) & [VS_RUST-history.md](../../VS_RUST-history.md) — rows 1–8 ("What sets loft apart") and rows 1–9 ("What loft lacks") backed by PR-gated suite/test checks (`9b4bfd893`, `5699613a3`, `d98920697`, `cf768cf93`).
- [x] [`00-vs-rust.html`](../../../00-vs-rust.html) via `tests/comparisons/` — § 3 (`-> &T`), § 6 (`x#remove`), § 10 (`warning[empty-body-return]` & `is not` guard narrowing), § 12 (superbounds, `B.Item` parameters, default `fn` bodies, structural `Printable`), § 14 (`@FR-C-Shared` + `@FR-C-Impure`) (`9b4bfd893`, `cf768cf93`).
- [x] [SUBJECTS.md](../../SUBJECTS.md) — `ecosystem`, `parameters`, `generics` (`@C175`), `parallel`, and `metaprogramming` (`@C174`) (`9b4bfd893`, `bdb6f0421`).
- [x] [INTERFACES.md](../../INTERFACES.md), [INTERFACES-history.md](../../INTERFACES-history.md), [formal/interfaces.md](../../formal/interfaces.md), [formal/operational.md](../../formal/operational.md), and [formal/types.md](../../formal/types.md) — default method bodies, `@C175`, `B.Item` parameters, structural `Printable`, interface superbounds (`G-Iface`), field-init shorthand (`E-Record`), and `is` / `is not` alternation + guard narrowing (`E-Is`, `N-Guard`) (`9b4bfd893`, `d98920697`, `cf768cf93`).
- [x] [STDLIB.md](../../STDLIB.md) — combinator source kinds, eager `vector` returns, and general `reduce` accumulators (`9b4bfd893`, `5699613a3`).
- [x] [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md) & [DESIGN_DECISIONS_SYNTAX.md](../../DESIGN_DECISIONS_SYNTAX.md) — `C174` (no syntax/AST macros) and `C175` (no runtime vtable interface structures) (`bdb6f0421`).
- [x] [DIAGNOSTICS.md](../../DIAGNOSTICS.md), `tests/e1_code_set.rs`, `tests/docs/09-enum.loft`, and `.claude/skills/loft-write/SKILL.md` — `warning[empty-body-return]` (`@F16`), field-init shorthand, generic reflection/`#fields`, interface superbounds, and `is` / `is not` alternations (`cf768cf93`, `W9d`).
- [x] `loft-lang/features` (`@F12`, `@F14`, `@F16`, `@F24`, `@F26`, `@F30`, `@F33`, `@F107`, `@F111`, `@F113`) + `index/features.json` / `doc/features/` / `tests/docs/33-features.loft` (`4f87decd8`).
- [x] [CHANGELOG.md](../../../../CHANGELOG.md) (`## 2026-12` `May need a change in your code`, `New`, `Bug fixes`) (`4f87decd8`).
- [x] `tests/docs/{06-function,07-vector,08-struct,25-generics}.loft` + generated `doc/*.html` / `doc/examples.js`, [LOFT_DESIGN.md](../../LOFT_DESIGN.md), [LOFT_DATA.md](../../LOFT_DATA.md), [LOFT_LITERALS.md](../../LOFT_LITERALS.md), [LOFT_CONTROL.md](../../LOFT_CONTROL.md), [LOFT_DECLARATIONS.md](../../LOFT_DECLARATIONS.md), and [OCAML_BAR.md](../../bars/OCAML_BAR.md) `H1` (`4f87decd8`).
- [x] [RULE_CROSSINGS-history.md](../../RULE_CROSSINGS-history.md), `scripts/syntax_slots.tsv`, `scripts/slot_reach.tsv`, and [`restrictions.md`](restrictions.md) (`4f87decd8`).

## See also

[VS_RUST.md](../../VS_RUST.md) · [VS_RUST-history.md](../../VS_RUST-history.md) ·
[`restrictions.md`](restrictions.md) · [STABILITY_METHOD.md](../../STABILITY_METHOD.md) ·
[@PLN236](../236-feature-crossings/README.md) · [INTERFACES.md](../../INTERFACES.md) ·
[OWNERSHIP_MODEL.md](../../OWNERSHIP_MODEL.md) · [CONSUMER_REVIEW.md](../../CONSUMER_REVIEW.md)
