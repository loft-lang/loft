<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 235 — Default method bodies on interfaces (`@FR-G-Default`)

[loft-lang/plans#235](https://github.com/loft-lang/plans/issues/235) · spun off from [`@PLN231`](231-against-rust/README.md) (`W3d` / R3)

## Status

Open (`status:future`) — design complete and probed on both `--interpret` and `--native`; no implementation yet.

## Goal

Allow `fn` declarations inside an `interface` to carry a default `{ … }` body (`@FR-G-Default`) that satisfies `@FR-G-Sat` when an implementor omits the method, yields to any concrete override, and compiles to monomorphic zero-overhead calls on both backends and in `selfhost`.

## Effort + design

- **Effort:** S–M (five small independently-validated steps `P0`–`P4`)
- **Design:** ✓ (single-home lowering onto existing `DefType::Generic` + `@FR-G-Select` + `@FR-G-Mono`)

## The design — one invariant, zero new runtime machinery

**Invariant (`@FR-G-Default`).** *An interface member `fn m(self: Self, p̄) -> R { body }` on `interface I` keeps its ordinary member stub `child_nr` (`__iface_<I>#<arity>_<m>`) and attaches `default_fn = tmpl_nr`, a compiler-synthesised `DefType::Generic` template `<__Self: I>(self: __Self, p̄[Self ↦ __Self]) -> R[Self ↦ __Self] { body }`; `C ⊨ I` demands only bodyless members while still signature-checking any override `C` declares, and every call site resolves `C`'s own method first and instantiates `default_fn` at `C` otherwise.*

### Why this representation lands short (verified by probes)

Probed against hand-desugared `<S: I>` twins on both `--interpret` and `--native` (`LOFT_STORES=warn LOFT_POISON=1`):

1. **Declaration-time checking comes for free.** Parsing `body` inside `tmpl_nr` with `__Self` bounded by `I` (`create_bound_method_stubs(holder_nr, &[iface_nr])`) immediately checks `body` at the `interface` declaration for unknown methods on `Self`, `@C124` `const-to-plain-parameter` violations, return-type mismatches, and `Self.Assoc` associated-type bounds (`@FR-G-Companion`) — even if no type ever instantiates `I`.
2. **Concrete overrides, chaining, and multi-interface ambiguity already exist in `@FR-G-Select` (`src/parser/dispatch.rs`).**
   - Registering `tmpl_nr` into `m`'s overload set gives `tmpl_nr` rank `GENERIC` (`0x80`, `dispatch.rs:45`) gated on `self.satisfies(tmpl_nr, &bindings)` (`dispatch.rs:264`).
   - Any concrete `fn m(self: C, …)` ranks `EXACT` / `WIDENED` / `LOSSY` (`0..=3`) and beats `tmpl_nr` automatically.
   - When `C` satisfies two unrelated visible interfaces `Short` and `Long` that both default `summary`, `select_overload` already emits `error[ambiguous-call]: summary(C) is ambiguous — it is taken by summary<…: Short>(…) and summary<…: Long>(…)`; defining `fn summary(self: C)` resolves the tie, and calling inside `<T: Short>` uses `Short`'s bound stub unambiguously.
   - When default `clamp` calls default `greater_than` and `Fast` overrides `greater_than`, `clamp` instantiated at `Fast` resolves `self.greater_than(…)` to `Fast`'s override.
3. **Zero runtime cost.** `tmpl_nr` monomorphizes in the parser (`@FR-G-Mono`) before bytecode or C emission, producing the exact IR a hand-written helper for `C` produces.

### Decided boundaries and edge rules

- **`fn` members only (`operator` members stay signature-only).** Writing `{ … }` on an `operator` member in an `interface` is refused naming a `fn` method as the cure. In Loft `< <= > >=` already derive from `operator compare`, `==` / `!=` are structural (`@C134`), and user operators belong explicitly to the type that declares them (`@C132`).
- **Mutual-default cycles are rejected statically (`@C80`).** An interface may default every member (e.g. `fn tag(self: Self) -> text { "item" }`), or offer symmetric defaults (`eq` from `ne` and `ne` from `eq`). In `satisfaction_failures(iface_nr, concrete_nr)`, walk the call graph restricted to the subset `U` of `iface_nr`'s defaulted members that `concrete_nr` did *not* override; a cycle in `U` reports `'{C}' satisfies '{I}' only through mutually recursive defaults ({cycle}) — implement at least one of them` at compile time rather than overflowing the call stack at run time.
- **Module visibility (`@C98` / `@FR-F-Visible`).** At a concrete call `x.m(…)` or `m(x, …)`, a default template from `interface I` is a candidate only when `I` itself is visible in the calling file (`default/`, same file, `#package`, or imported via `use lib::*` / `use lib::(I)`). Adding a `pub interface` to an un-imported library never hijacks or renders ambiguous a consumer's calls.
- **Declaration order inside `interface I` does not matter.** Pass 1 registers all `__iface_<I>#<arity>_*` stubs and `type Assoc` children of `I`; pass 2 seeds `__Self`'s bound stubs from the complete child list before parsing each default body, so an earlier default method may call a required or defaulted method declared below it in `I`.

## Composition matrix — Stage A

Every cell below must pass on both `--interpret` and `--native` (`LOFT_STORES=warn LOFT_POISON=1`):

| Axis | Cells |
|---|---|
| **Implementor kind** | primitive (`integer`, `text`), `value struct`, heap `struct` (with `text`/collection fields), struct-enum (`Shape` with variant dispatcher) and concrete variant (`Circle`), generic struct (`Box<T>`) |
| **Return shape of default** | `void`, scalar (`boolean`, `integer`), `text` (`__work_1` promotion), `Self` (value copy independence on heap `struct`, stack return on scalar, `&text` buffer on `text` via `P0`), `vector<Self>` (`__retbuf`), associated type `Self.Rows` (`@FR-G-Companion`), place return `-> &U` / `-> const &U` (`@FR-B-RefType-Return`) |
| **Override & chaining** | (1) default calls required; (2) default A calls default B, neither overridden; (3) default A calls default B, B overridden on `C` (A must reach `C`'s B); (4) A itself overridden on `C`; (5) default declared *above* the sibling member it calls inside `interface I`; (6) `interface I` declared *below* generic caller |
| **Call spelling** | bounded `x.m(…)` and `m(x, …)` inside `<T: I>`; concrete `c.m(…)` and `m(c, …)` outside generics; named and default arguments on `m` |
| **Refusals (compile-time)** | override with wrong parameter or return type; mutual default cycle with neither member implemented on `C`; ambiguous concrete `c.m()` across two visible interfaces both satisfied by `C` (and cured by concrete override on `C` or `<T: I>` bound); un-imported library interface's default not reached under bare `use lib;`; `{ … }` body on `operator` interface member; `@C124` `const` violation inside default body at declaration |

## Sub-arcs and phased implementation

| Step | Scope & code references | Verify | Status |
|---|---|---|---|
| **P0 (`XS`)** — Fix `@GH2704` (`-> Self` bound return at `T = text`) | Convert substituted `Reference(holder)` `__retbuf` work-ref to `RefVar(Text)` `work_text` (`v_set(wt, "")`) when a bound-method return specialises to `text` (`src/parser/generics.rs` `fill_monomorph_body`, `src/parser/monomorph.rs:1220`). | `@GH2704` reproducer (`call_clamp("z", "a", "m") == "m"`) green on `--interpret` + `--native`, `LOFT_POISON=1`. | Open |
| **P1 (`S`)** — Parse default `fn` bodies + `(G-Sat)` + cycle check | Add `default_fn: u32` (`u32::MAX`) on `Definition` (`src/data.rs`), copied onto `t_stub_nr` in `set_bound_stub_signature` (`src/parser/definitions.rs:7085`). In `parse_interface` (`src/parser/definitions.rs:7478-7581`), refuse `{ … }` on `operator` members; for `fn` members with `{ … }`, mint `DefType::Generic` `n___iface_dflt_<d_nr>#<arity>_<m>` over a fresh `__Self` holder bounded by `d_nr` and parse its body through the standard function-body path (pass 2 seeds all `d_nr` stubs first). In `satisfaction_failures` (`src/parser/bounds.rs:359-511`), skip missing-member error when `default_fn != u32::MAX`, keep signature checks when `found != u32::MAX`, and reject cycles in un-overridden defaults. | Declaration diagnostics (`@C124`, bad return, `operator` body, mutual-default cycle) fail as expected; `C ⊨ I` holds for omitted defaulted member. | Open |
| **P2 (`S`)** — Bounded + concrete call resolution (`(G-Mono)` × `(G-Select)`) | **Bounded:** in `re_resolve_call` (`src/parser/monomorph.rs:172`), when `resolved == u32::MAX` and `def.default_fn != u32::MAX`, return `def.default_fn`; skip premature `truncate` when `def_type(new_d) == DefType::Generic` (`src/parser/monomorph.rs:1220`) and reconcile hidden-buffer args in `instantiate_nested_generics` (`src/parser/monomorph.rs:643-765`) once the monomorph `inst_nr` exists. **Concrete:** register `default_fn` in `m`'s overload set (`Data::add_fn` / `dispatch.rs`), filter concrete candidates by interface visibility (`@C98`), route `x.m(…)` into `parse_method_selecting` when visible default candidates exist (`src/parser/fields.rs:608`), and strip `n___iface_dflt_…` in `generic_method_call` (`src/parser/control.rs:18409`). | Full Stage-A matrix green on `--interpret` and `--native` (`LOFT_STORES=warn LOFT_POISON=1`). | Open |
| **P3 (`S`)** — Self-hosted elaborator parity | Accept optional `block` body on `KwFn` in `interface_member` (`selfhost/src/syntax.loft:908`, `SIFn`); lower default `fn` templates, satisfaction, and call resolution in `selfhost/src/el_definitions.loft:2208`, `selfhost/src/el_dispatch.loft:1090`, and `selfhost/src/el_ex_base.loft`. | `python3 selfhost/front/elab_gate.py` agrees `0 differ` on all new `G-Default` cells. | Open |
| **P4 (`XS`)** — Formal rules, suite guards, docs & closure | Add `@FR-G-Default` in `doc/claude/formal/interfaces.md` (updating `(G-Iface)`, `(G-Sat)`, `(G-Scope)`); add falsified positive & negative suite cells under `loft-suite/rules/interfaces/G-Default/`; complete all [§ Documentation](#documentation) items and close `@PLN235`. | `make suite ARGS="@FR-G-Default"`, `falsify-review.py --check`, `rule_tags.py`, `doc_lint.py --gate`, `find_problems.sh --changed`. | Open |

## Cross-arc dependencies

- **[`@GH2704`](https://github.com/loft-lang/loft/issues/2704)** — `-> Self` bound-method return ABI at `T = text` (`P0` above; fixes both required and defaulted `-> Self` methods on `text`).
- **[`@GH2701`](https://github.com/loft-lang/loft/issues/2701), [`@GH2702`](https://github.com/loft-lang/loft/issues/2702), [`@GH2703`](https://github.com/loft-lang/loft/issues/2703)** — orthogonal `&T` method registration, `self: &Self` double-free, and `&T` generic inference bugs uncovered during the same audit; none block `self: Self` / `self: const Self` default methods.

## Documentation

- [ ] [formal/interfaces.md](../formal/interfaces.md) — add `(G-Default)`, update `(G-Iface)`, `(G-Sat)`, and remove default method bodies from `(G-Scope)` out-of-scope list.
- [ ] [INTERFACES.md](../INTERFACES.md) — document default method bodies, override precedence, mutual-default cycle refusal, and update `§ What is out of scope` + Go comparison table.
- [ ] [LOFT_DESIGN.md](../LOFT_DESIGN.md) & `tests/docs/25-generics.loft` (regenerated via `cargo run --bin gendoc`) — worked example of an interface with a default method and an override.
- [ ] [VS_RUST.md](../VS_RUST.md) row 3 & [`00-vs-rust.html`](../../00-vs-rust.html) / `tests/comparisons/generics.loft` — remove *"an interface method cannot have a default body"*.
- [ ] [`plans/231-against-rust/README.md`](231-against-rust/README.md) (`W3d`) & [`restrictions.md`](231-against-rust/restrictions.md) (`R3`) — mark default method bodies shipped via `@PLN235`.
- [ ] `.claude/skills/loft-write/SKILL.md` — add default interface method syntax and override note.
- [ ] `CHANGELOG.md` — record default method bodies on `interface` under `### New`.

## See also

[INTERFACES.md](../INTERFACES.md) · [formal/interfaces.md](../formal/interfaces.md) ·
[formal/dispatch.md](../formal/dispatch.md) · [`@PLN231`](231-against-rust/README.md) ·
[`@PLN235`](https://github.com/loft-lang/plans/issues/235)
