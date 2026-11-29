<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 235 — Default method bodies on interfaces (`@FR-G-Default`)

[loft-lang/plans#235](https://github.com/loft-lang/plans/issues/235) · spun off from [`@PLN231`](231-against-rust/README.md) (`W3d` / R3)

> **Status — DONE 2026-11-29 (`status:finished`).**
> Reference for the post-plan contract lives in [`doc/claude/formal/interfaces.md`](../formal/interfaces.md) (`@FR-G-Default`, `@FR-G-Iface`, `@FR-G-Sat`, `@FR-G-Scope`) and [`doc/claude/INTERFACES.md`](../INTERFACES.md#default-method-bodies).  This file is a closure record only.

## Outcome summary

| Step | Outcome | Key sites |
|---|---|---|
| **P0** — Fix `@GH2704` (`-> Self` bound return at `T = text`) | **Shipped** | `src/parser/monomorph.rs` (`reconcile_monomorph_call_abis`), `loft-suite/rules/interfaces/G-Mono/2704-a-bound-method-returning-self-at-text-delivers-its-value.loft` |
| **P1** — Parse default `fn` bodies + `(G-Sat)` + cycle & diamond checks | **Shipped** | `src/data.rs`, `src/parser/definitions.rs`, `src/parser/bounds.rs` |
| **P2** — Bounded + concrete call resolution (`(G-Mono)` × `(G-Select)` × `@C98`) | **Shipped** | `src/parser/{monomorph,dispatch,fields,calls,control,generics}.rs`, `src/state/codegen.rs` |
| **P3** — Self-hosted elaborator parity (`0 differ` on Gate E) | **Shipped** | `selfhost/src/{syntax,el_definitions,el_dispatch,el_ex_base,el_ex_call,el_ex_object}.loft`, `selfhost/front/cells/an-interface-declares-default-method-bodies.loft` |
| **P4** — Formal rules, falsified suite guards, docs & closure | **Shipped** | `doc/claude/formal/interfaces.md`, `loft-suite/rules/interfaces/G-Default/*` |

## Adjacent defects fixed along the way

| # | Defect | Resolution |
|---|---|---|
| 1 | `-> Self` bound-method call at `T = text` (`@GH2704`) panicked `--interpret` and returned `""` on `--native` | `reconcile_monomorph_call_abis` wraps substituted `__ref_N: Text` in `OpCreateStack` (`#default ref`) and initialises `__ref_N = ""` |
| 2 | Forward-called empty-body `{ }` function (`caller_dnr < callee_dnr`) jumped to bytecode address `0` on `--interpret` | `State::def_code` (`src/state/codegen.rs`) runs `patch_forward_calls` on `body_is_null` and `is_empty_stub` early-return paths |
| 3 | `-> &scalar` / `-> const &scalar` forwarding call (`self.slot_ref()`) left `place_ref_ret` block typed as scalar instead of `RefVar`, slicing 4 bytes off the returned `DbRef` | `Parser::lower_refvar_return_leaves` (`src/parser/control.rs`) updates `bl.result = self.vars.tp(t_nr).clone()` |
| 4 | Retired `__retbuf` dependency on `-> vector<Self>` bound call retargeted to owned-return monomorph leaked the returned vector store | `reconcile_monomorph_call_abis` (`src/parser/monomorph.rs`) and `fill_instance` (`selfhost/src/el_ex_call.loft`) strip retired buffer deps |

## Documentation

- [x] [`doc/claude/formal/interfaces.md`](../formal/interfaces.md) — `(G-Default)` defined, `(G-Iface)`, `(G-Sat)`, and `(G-Scope)` updated.
- [x] [`doc/claude/INTERFACES.md`](../INTERFACES.md) — `§ Default method bodies`, capability table, `§ What is out of scope`, and Go comparison table updated.
- [x] [`doc/claude/LOFT_DESIGN.md`](../LOFT_DESIGN.md), `tests/reference/interfaces.loft`, & `tests/docs/25-generics.loft` — worked `Summarizable` default + override examples added and HTML docs regenerated.
- [x] [`doc/claude/VS_RUST.md`](../VS_RUST.md) row 3 & [`doc/00-vs-rust.html`](../../00-vs-rust.html) § 12 — *"an interface method cannot have a default body"* removed and default `fn` bodies noted.
- [x] [`doc/claude/plans/231-against-rust/README.md`](231-against-rust/README.md) (`W3d`) & [`restrictions.md`](231-against-rust/restrictions.md) (`R3`) — default method bodies marked shipped via `@PLN235`.
- [x] `.claude/skills/loft-write/SKILL.md` & `.claude/skills/loft-write/references/program-shape.md` — default interface method syntax and override note added.
- [x] `CHANGELOG.md` — default method bodies on `interface` (`### New`) and `@GH2704` fix (`### Bug fixes`) recorded.

## See also

[INTERFACES.md](../INTERFACES.md) · [formal/interfaces.md](../formal/interfaces.md) ·
[formal/dispatch.md](../formal/dispatch.md) · [`@PLN231`](231-against-rust/README.md) ·
[`@PLN235`](https://github.com/loft-lang/plans/issues/235)
