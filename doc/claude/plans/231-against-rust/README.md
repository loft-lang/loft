<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 231 — Restrictions that bite: what causes each, and can we lift it

[loft-lang/plans#231](https://github.com/loft-lang/plans/issues/231) · an investigation plan

> **Status — DONE 2026-11-30 (`status:finished`).**
> Reference for the post-plan comparison and contracts lives in [`doc/claude/VS_RUST.md`](../../VS_RUST.md),
> [`doc/00-vs-rust.html`](../../../00-vs-rust.html), [`doc/claude/INTERFACES.md`](../../INTERFACES.md),
> [`doc/claude/formal/interfaces.md`](../../formal/interfaces.md),
> [`doc/claude/formal/operational.md`](../../formal/operational.md),
> [`doc/claude/CONSUMER_REVIEW.md`](../../CONSUMER_REVIEW.md),
> [STABILITY_METHOD.md § The feature crossing pass](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft)
> (with retroactive sweeps tracked in [@PLN236](../236-feature-crossings/README.md)), and per-restriction
> record [`restrictions.md`](restrictions.md).  This file is a closure record only.

## Restriction outcomes

| ID | Restriction | Outcome | Key sites / guards |
|---|---|---|---|
| **R11** | Consumers work around restrictions loft has lifted | **Shipped (`W4`)** — `CONSUMER_REVIEW.md`, `scripts/consumer_review.py`, and all 18 `2026-12` consumer/library upgrade PRs landed | [`CONSUMER_REVIEW.md`](../../CONSUMER_REVIEW.md), `.github/workflows/consumer-main-health.yml` |
| **R10** | A function cannot return a place (`-> &T`) | **Shipped (`@PLN232` + `W0a`)** — `-> &T` / `-> const &T` place returns (`@FR-B-RefType-Return`), plus Pass 1 crossing fixes `@GH2707`–`@GH2711` | `loft-suite/rules/binding/B-RefType-Return/` |
| **R1** | No proof against aliasing or data races | **Documented & guarded (`W1d`, `W2a`)** — `@FR-C-Shared` + `@FR-C-Impure` checked; same-place aliasing guarded | `loft-suite/rules/calls/F-ParamHeap/`, `loft-suite/rules/concurrency/C-Det/` |
| **R2** | No moves, no consuming `self` | **By design (`@C86`)** — accessor lost-write pain closed through R10 (`-> &T`) | `loft-suite/rules/binding/B-Copy/` |
| **R3** | No dynamic dispatch on interfaces | **Runtime vtables declined (`@C175`); compile-time lifts shipped (`@PLN235`, `W6b`, `W6c`, `W7c`)** — default `fn` bodies, structural `Printable`, `B.Item` parameters, and `interface Sub: Base₁ + Base₂` superbounds | `loft-suite/rules/interfaces/{G-Default,G-Sat-Print,G-Companion,G-Iface,G-Scope}/` |
| **R4** | No syntax/AST macros (`macro_rules!`, `derive`) | **Macros declined (`@C174`); generic reflection & `#fields` shipped (`W6a`)** — `type_of`, `field_value`, `type_name`, and `for f in x#fields` specialise per monomorph | `loft-suite/rules/interfaces/G-Mono/`, `tests/parse_errors.rs` |
| **R5** | `map`/`filter`/`reduce` take only a vector | **Shipped (`#2658`, `#2712`, `W0d`, `W3e`)** — keyed collections & `iterator<T>` accepted, general `reduce` accumulators, eager `vector<U>` retained after `W3e` coroutine measurement | `loft-suite/rules/iteration/{I-Map,I-Reduce}/`, [`probes/90-gen-chain-bench.loft`](probes/90-gen-chain-bench.loft) |
| **R6** | Closures in collections & `par` context arguments | **`par` read-only context args shipped (`@PLN234` + `W0c`); collection limit guarded (`W2b`); closure lifetime bugs fixed (`W3e`, `W5b`, `W5c`)** | `loft-suite/rules/concurrency/C-Det/`, `loft-suite/rules/closures/{L-Escape,L-CapOwn}/` |
| **R7** | Slower than `rustc -O` | **Tracked by perf portal (`@C136`)** | [`PERF_PORTAL.md`](../../PERF_PORTAL.md) |
| **R8** | Small ecosystem, no Rust crates | **By design (`@C170`, `@PLN225`)** | `tests/lib_rustc_free.rs` |
| **R9** | Compatibility freeze not yet in force | **Owned by `@PLN102`** | [`COMPATIBILITY.md`](../../COMPATIBILITY.md) |

## Wave summary (`W0`–`W8`)

| Wave | Scope | Status |
|---|---|---|
| **W0 (`W0a`–`W0d`)** | Feature-crossing passes 1–4 (`-> &T`, default interface methods, `par` context args, non-vector combinators; probes `61`–`89`), now codified in [STABILITY_METHOD.md](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft) and extended by [@PLN236](../236-feature-crossings/README.md) | **Shipped** (`@GH2707`–`@GH2712` fixed and guarded) |
| **W1–W3** | `VS_RUST.md` & `00-vs-rust.html` executable sync, `@C174` & `@C175` decisions, `W3e` generator chain benchmark + chained-closure stand-down fix | **Shipped** |
| **W4 (`W4a`–`W4c`)** | `CONSUMER_REVIEW.md` gate + all 18 `2026-12` library and consumer upgrade PRs + `consumer-main-health.yml` | **Shipped** |
| **W5 (`W5a`–`W5d`)** | Re-scan against Rust (`W5a`), explicit-`return` synchronous closure capture leak fix (`W5b`), rebound captured `fn`-local stand-down + `store_records` parity (`W5c`), PR-gated citations in `VS_RUST.md` (`W5d`) | **Shipped** (`d98920697` + branch head) |
| **W6 (`W6a`–`W6c`)** | Monomorphised `type_of` / `field_value` / `#fields` (`@FR-G-Mono`), structural + `:j` `Printable` (`@FR-G-Sat-Print`), `B.Item` companion parameters (`@FR-G-Companion`) | **Shipped** (`d98920697`) |
| **W7 (`W7a`–`W7d`)** | Field-init shorthand `Pt { x, y }` / `Pt { x, ..base }` (`@FR-E-Record`), `warning[empty-body-return]` (`@FR-F-Return`), interface superbounds `interface Sub: Base₁ + Base₂` (`@FR-G-Iface`), and `is` / `is not V₁ \| … \| Vₖ` with diverging-guard captures and variant-set narrowing (`@FR-E-Is`, `@FR-N-Guard`) | **Shipped** |
| **W8 (`W8a`–`W8b`)** | Pass 5 crossing ([`probes/91-w6-w7-crossing.loft`](probes/91-w6-w7-crossing.loft)) across `-> &T`, default methods, closures, `par`, `--ship`, and `--width 32` + plan closure | **Shipped** |

## Documentation

- [x] [VS_RUST.md](../../VS_RUST.md) & [VS_RUST-history.md](../../VS_RUST-history.md) — rows 1–8 ("What sets loft apart") and rows 1–9 ("What loft lacks") backed by PR-gated suite/test checks (`W1a`, `W1d`, `W3e`, `W5d`, `W6a`–`W6c`, `W7c`).
- [x] [`00-vs-rust.html`](../../../00-vs-rust.html) via `tests/comparisons/` — § 3 (`-> &T`), § 6 (`x#remove`), § 10 (`warning[empty-body-return]` & `is not` guard narrowing), § 12 (superbounds, `B.Item` parameters, default `fn` bodies, structural `Printable`), § 14 (`@FR-C-Shared` + `@FR-C-Impure`) (`W1b`, `W7a`–`W7d`).
- [x] [SUBJECTS.md](../../SUBJECTS.md) — `ecosystem`, `parameters`, `generics` (`@C175`), `parallel`, and `metaprogramming` (`@C174`) (`W1c`, `W3a`, `W3d`).
- [x] [INTERFACES.md](../../INTERFACES.md), [INTERFACES-history.md](../../INTERFACES-history.md), [formal/interfaces.md](../../formal/interfaces.md), [formal/operational.md](../../formal/operational.md), and [formal/types.md](../../formal/types.md) — default method bodies, `@C175`, `B.Item` parameters, structural `Printable`, interface superbounds (`G-Iface`), field-init shorthand (`E-Record`), and `is` / `is not` alternation + guard narrowing (`E-Is`, `N-Guard`) (`W1c`, `W3d`, `W6b`–`W6c`, `W7a`, `W7c`–`W7d`).
- [x] [STDLIB.md](../../STDLIB.md) — combinator source kinds, eager `vector` returns, and general `reduce` accumulators (`#2658`, `#2712`, `W3e`).
- [x] [DESIGN_DECISIONS.md](../../DESIGN_DECISIONS.md) & [DESIGN_DECISIONS_SYNTAX.md](../../DESIGN_DECISIONS_SYNTAX.md) — `C174` (no syntax/AST macros) and `C175` (no runtime vtable interface structures) (`W3a`, `W3d`).
- [x] [LOFT_LITERALS.md](../../LOFT_LITERALS.md), [LOFT_CONTROL.md](../../LOFT_CONTROL.md), [LOFT_DESIGN.md](../../LOFT_DESIGN.md), [DIAGNOSTICS.md](../../DIAGNOSTICS.md), [OCAML_BAR.md](../../bars/OCAML_BAR.md), `tests/docs/09-enum.loft`, and `.claude/skills/loft-write/SKILL.md` — field-init shorthand (`W7a`), `empty-body-return` warning + `--explain` fixes (`W7b`), generic reflection/`#fields` (`W6a`), and `is` / `is not` alternation & guard narrowing (`W7d`).

## See also

[VS_RUST.md](../../VS_RUST.md) · [VS_RUST-history.md](../../VS_RUST-history.md) ·
[`restrictions.md`](restrictions.md) · [STABILITY_METHOD.md](../../STABILITY_METHOD.md) ·
[@PLN236](../236-feature-crossings/README.md) · [INTERFACES.md](../../INTERFACES.md) ·
[OWNERSHIP_MODEL.md](../../OWNERSHIP_MODEL.md) · [CONSUMER_REVIEW.md](../../CONSUMER_REVIEW.md)
