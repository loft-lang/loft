<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# SUBJECTS-history.md — closed gaps and superseded notes

The timeline behind [SUBJECTS.md](SUBJECTS.md).

## Comparison-page verification gap (closed 2026-10)

Measured on 2026-09-23, `doc/00-vs-rust.html` and `doc/00-vs-python.html` carried 28 hand-written loft code blocks that no test executed. [`@PLN176`](https://github.com/loft-lang/plans/issues/176) closed the gap with `tests/comparisons/*.loft` (executed by `wrap::comparisons` in `make ci`) and `scripts/rule_tags.py fences` (checking that every HTML block is a verbatim window of its program).

## `variables` — block and loop-variable scope (`loft#1600`)

On 2026-09-23 block-local scope end had landed (`local-out-of-scope`) while `for`-loop header variables still leaked past the closing `}` with their final value. Loop-variable scope end subsequently landed under `@FR-B-Scope` (`formal/binding.md`), so both block locals and loop variables end at their `}`.

## `parameters` — place-returning accessors (`@PLN232`)

[`@PLN232`](https://github.com/loft-lang/plans/issues/232) (`loft#2659`, merged in `#2700`) extended `@C77` to admit `fn f(...) -> &T` place-returning accessors (`@FR-B-RefType-Return`, `formal/binding.md`).

## `closures` — escaping in a struct field (`@C75` revision)

`@C75` originally kept closure-carrying struct values frame-bound (2026-06-10). Revised on 2026-10-05 (`loft#1867`, `loft#1877`, `(L-Escape)`), a struct whose `fn` field holds a capturing closure builds the closure record in the struct's store and adopts its captures there, so the struct may be returned or stored into a caller's struct while `@C116` still keeps collection elements to plain `fn`-refs.

## `generics` — `@PLN165` flexible generics (closed 2026-09-25)

[`@PLN165`](https://github.com/loft-lang/plans/issues/165) (`#1667`, `#1672`, revising `@C110` as `@C126`) delivered multi-parameter generics (`<T, U>`), generic `struct` and `enum` declarations (`G-Type`, `G-Regular`), overload selection (`G-Select`), and stdlib vector combinator methods.

## `ecosystem` — retiring Rust-crate bindings (`@PLN225`)

[`@PLN225`](https://github.com/loft-lang/plans/issues/225) retired the `rustc` backend, moving native library bindings from Rust crates to `#c` declarations and C99 shims ([PACKAGES_C_BINDING.md](PACKAGES_C_BINDING.md)).
