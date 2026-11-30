<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 231 — Restrictions that bite: what causes each, and can we lift it

[loft-lang/plans#231](https://github.com/loft-lang/plans/issues/231) · closure record

> **Status — DONE 2026-11-30**
> Reference content lives in [VS_RUST.md](../../VS_RUST.md), [`00-vs-rust.html`](../../../00-vs-rust.html),
> [INTERFACES.md](../../INTERFACES.md), [CONSUMER_REVIEW.md](../../CONSUMER_REVIEW.md),
> [STABILITY_METHOD.md § The feature crossing pass](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft),
> and [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md) (`@C174`, `@C175`).  Per-restriction
> measurements stay in [`restrictions.md`](restrictions.md) and [`probes/`](probes/).

| Stage | Status |
|---|---|
| A — Which restrictions bite | ✅ loft tracker and four consumers' loft notes audited (dryopea, crawler, moros, routing); `R10` and `R11` bit in real code |
| B — Cause and lift per restriction | ✅ all 11 restrictions measured on both backends and classified by layer (`probes/01`–`96`, [`restrictions.md`](restrictions.md)) |
| C — Spinoffs, crossing passes, and ecosystem follow-through | ✅ `W0`–`W9` shipped, crossed across five passes (`0` open defects or deviations), graduated into CI, and synced across docs and `loft-lang/features` |

## The restrictions — final outcomes

| ID | Restriction | Bites? | Final outcome | Probes |
|---|---|---|---|---|
| R11 | Consumers work around restrictions loft has lifted | **yes** (13 closed issues in dryopea) | **lifted** — [CONSUMER_REVIEW.md](../../CONSUMER_REVIEW.md), `scripts/consumer_review.py`, 33 re-signed library releases, 8 owned consumer PRs merged + `consumer-main-health.yml` (`Moros-Economy-Development#16` open with external maintainer) | 42–60 |
| R10 | A function cannot return a place (`-> &T`) | **yes** (dryopea lost writes, loft#894) | **shipped** via [`@PLN232`](../232-place-returns.md) (`@FR-B-RefType-Return`, closing `D-call-32`); Pass 1 crossing defects [`@GH2707`](https://github.com/loft-lang/loft/issues/2707)–[`@GH2711`](https://github.com/loft-lang/loft/issues/2711) fixed | 18–30, 61–71 |
| R1 | No proof against aliasing or data races | one loft-found case (loft#1605) | **kept by rule** — same-place heap aliasing stated in `@FR-F-ParamHeap`; `par` sharing stated in `@FR-C-Shared` | 03, 04, 13, 14, 16 |
| R2 | No moves, no consuming `self` | through `R10` only | **by design** (`@C86`; last-use elision handles copy cost) | 03 |
| R3 | No dynamic dispatch on interfaces | no consumer evidence | **by design at runtime (`@C175`)**; default `fn` bodies ([`@PLN235`](../235-interface-default-methods.md)), structural/`:j` `Printable`, `B.Item` parameters, and `interface Sub: Base₁ + Base₂` superbounds **shipped** | 05, 06, 09, 72–77, 91–96 |
| R4 | No syntax/AST macros (`macro_rules!`, `derive`) | no consumer evidence | **by design (`@C174`)**; monomorphised `type_of`, `field_value`, `type_name`, and `for f in x#fields` **shipped** (`@FR-G-Mono`) | 17, 91–96 |
| R5 | `map`/`filter`/`reduce` take only a vector | habit users | **lifted** (`loft#2658`, [`@GH2712`](https://github.com/loft-lang/loft/issues/2712), closing `D-iter-18` & `D-iter-19`); eager `vector<U>` retained after `W3e` coroutine benchmark (`2.5–3.4×` slower) | 31–41, 84–90 |
| R6 | Closures: not in a collection; `par` takes no reference | loft-found only | **partial** — `par` read-only context args **shipped** ([`@PLN234`](../234-par-worker-calls.md)); collection limit kept (`@C116`, `#318` untyped literal refusal fixed); closure lifetime bugs fixed (`W3e`, `W5b`, `W5c`, `W8a`) | 07–09, 14, 15, 78–83, 91–96 |
| R7 | Slower than `rustc -O` | yes (`@C136` owns `>3×`) | owned by `PERF_PORTAL.md` and [`@PLN210`](../210-c-worst-to-2x/README.md) | 53–60 |
| R8 | No Rust crate ecosystem | by design | **by design** (`@C170`, `@C78`, `#c` shims) | — |
| R9 | Compatibility freeze not yet in force | process | contract 0 until 1.0 (`@PLN102`) | — |

## Outcomes (`W0`–`W9`)

- **`W0` (`W0a`–`W0d`) — Staged feature crossing passes:** Ran four outside-in crossing passes over `-> &T` (`probes/61`–`71`, fixing `#2707`–`#2711`), `@PLN235` default interface bodies (`probes/72`–`77`, `#2701`–`#2704` closed), `@PLN234` `par` context arguments (`probes/78`–`83`), and `#2658` general combinators (`probes/84`–`89`, `#2712` closed); codified the method in [STABILITY_METHOD.md](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft) (backfill of pre-`W8` `RULE_CROSSINGS` / `fits-rows` tracked in active [@PLN236](../236-feature-crossings/README.md) `P1`).
- **`W1`–`W5` — Comparison guards, formal rules, decisions, consumer wave, and closure fixes:** Wired self-expiring `@EXPECT_ERROR` guards for every refusal in `VS_RUST.md` and `00-vs-rust.html` (`9b4bfd893`), added `(F-ParamHeap)` + `#318` `(L-Escape)` + `@C174`/`@C175` (`bdb6f0421`), measured lazy coroutine combinators + fixed chained-closure stand-down (`5699613a3`), shipped `CONSUMER_REVIEW.md` + 18 `2026-12` upgrades, and fixed explicit-`return` / rebound-`fn` closure lifetimes (`cf768cf93`).
- **`W6`–`W7` — Generics, reflection, and ergonomic/safety lifts:** Shipped monomorphised `type_of`/`field_value`/`type_name`/`#fields`, structural + `:j` `Printable`, and `B.Item` generic parameters (`d98920697`), plus struct/variant/`..base` field-init shorthand, `warning[empty-body-return]`, `interface Sub: Base₁ + Base₂` superbounds, and `is` / `is not` `|` alternations + diverging-guard narrowing (`cf768cf93`).
- **`W8`–`W9` — Library & multi-probe Pass 5 crossings, slot matrix, catalogue, and docs:** Added `probes/91`–`96` (including hosted C library verification under `LOFT_REQUIRE_NATIVE=1 LOFT_HOSTED_VERIFY=1`), fixing hosted C export filtering for libraries with `pub interface` / `pub` generics, `Library::Variant` / `Enum::Variant` in `is` / `is not`, and forward-declared associated-type bounds (`4f87decd8`, `loft-suite` `4ec1a8ad5`); updated `RULE_CROSSINGS-history.md`, `syntax_slots.tsv`, `slot_reach.tsv`, `loft-lang/features`, `CHANGELOG.md`, `tests/docs/`, `LOFT_*.md`, `OCAML_BAR.md`, and `loft-write` (`edb8c8374`).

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

- [x] [VS_RUST.md](../../VS_RUST.md) & [VS_RUST-history.md](../../VS_RUST-history.md) (`9b4bfd893`, `5699613a3`, `d98920697`, `cf768cf93`).
- [x] [`00-vs-rust.html`](../../../00-vs-rust.html) via `tests/comparisons/` (`9b4bfd893`, `cf768cf93`).
- [x] [SUBJECTS.md](../../SUBJECTS.md), [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md), & [DESIGN_DECISIONS_SYNTAX.md](../../DESIGN_DECISIONS_SYNTAX.md) — `@C174`, `@C175` (`9b4bfd893`, `bdb6f0421`).
- [x] [INTERFACES.md](../../INTERFACES.md), [INTERFACES-history.md](../../INTERFACES-history.md), [formal/interfaces.md](../../formal/interfaces.md), [formal/operational.md](../../formal/operational.md), & [formal/types.md](../../formal/types.md) (`9b4bfd893`, `d98920697`, `cf768cf93`, `4f87decd8`).
- [x] [STDLIB.md](../../STDLIB.md), [DIAGNOSTICS.md](../../DIAGNOSTICS.md), `tests/e1_code_set.rs`, & `.claude/skills/loft-write/SKILL.md` (`9b4bfd893`, `5699613a3`, `cf768cf93`, `4f87decd8`, `edb8c8374`).
- [x] `loft-lang/features` (`@F12`, `@F14`, `@F16`, `@F24`, `@F26`, `@F30`, `@F33`, `@F107`, `@F111`, `@F113`) + `index/features.json` / `doc/features/` / `tests/docs/33-features.loft` (`4f87decd8`).
- [x] [CHANGELOG.md](../../../../CHANGELOG.md), `tests/docs/{06-function,07-vector,08-struct,25-generics,09-enum}.loft`, [LOFT_DESIGN.md](../../LOFT_DESIGN.md), [LOFT_DATA.md](../../LOFT_DATA.md), [LOFT_LITERALS.md](../../LOFT_LITERALS.md), [LOFT_CONTROL.md](../../LOFT_CONTROL.md), [LOFT_DECLARATIONS.md](../../LOFT_DECLARATIONS.md), & [OCAML_BAR.md](../../bars/OCAML_BAR.md) (`cf768cf93`, `4f87decd8`).
- [x] [RULE_CROSSINGS-history.md](../../RULE_CROSSINGS-history.md), `scripts/syntax_slots.tsv`, `scripts/slot_reach.tsv`, & [`restrictions.md`](restrictions.md) (`4f87decd8`).

## See also

[VS_RUST.md](../../VS_RUST.md) · [`restrictions.md`](restrictions.md) ·
[STABILITY_METHOD.md](../../STABILITY_METHOD.md) · [@PLN236](../236-feature-crossings/README.md) ·
[INTERFACES.md](../../INTERFACES.md) · [OWNERSHIP_MODEL.md](../../OWNERSHIP_MODEL.md) ·
[CONSUMER_REVIEW.md](../../CONSUMER_REVIEW.md)
