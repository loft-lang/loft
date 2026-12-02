<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# VS_RUST-history.md — closed comparison gaps

The timeline behind [VS_RUST.md](VS_RUST.md).

## Closed gaps

- **Place-returning accessors (`-> &T` / `-> const &T`, `@PLN232` / `loft#2659`, `#2700`, `#2707`–`#2711`):** Extended `@C77` and `formal/binding.md` (`@FR-B-RefType-Return`) so an accessor can return a live `&T` or `const &T` place into its argument rather than copying.
- **Default `fn` method bodies on interfaces (`@PLN235` / `loft#2701`–`#2704`):** Extended `formal/interfaces.md` (`@FR-G-Default`) so `interface` declarations can carry default `{ … }` bodies on `fn` members that implementors inherit or override at compile time.
- **Read-only typed context arguments in `par` (`@PLN234`):** Aligned `par(...)` worker calls with `formal/concurrency.md` (`@FR-C-Det`, `@FR-C-Shared`) so workers accept read-only structs, collections, tuples, `text`, scalars and non-capturing `fn` values as explicit context arguments while refusing writes (`@C93`).
- **`map`, `filter`, and `reduce` over non-vector collections and generators (`@PLN231` R5 / `loft#2658`, `#2666`, `#2712`, `W3e`):** Lifted the vector-only source and accumulator restrictions (`D-iter-18` and `D-iter-19` closed) so `map`, `filter`, and `reduce` accept `vector`, `hash`, `sorted`, `index`, `trie`, `spatial`, and `iterator<T>` (`formal/iteration.md` `(I-Map)`, `(I-Filter)`, `(I-Reduce)`) and `reduce` folds into any scalar, `text`, tuple, struct, enum, or collection accumulator, leaving `text` sources to comprehensions (`[for c in t { … }]`).  `W3e` measured lowering `map`/`filter` into `iterator<T>` coroutine generators (2,000 elements × 2,000 iterations): `17.3–20.1 ms` on `--native --ship` and `375 ms` on `--interpret`, against `5.1–8.0 ms` / `154 ms` for eager vectors and `2.4 ms` / `106 ms` for `[for x in v if p { f }]` (`OpCoroutineNext` state-machine resume blocks `-O3` inlining/vectorisation), so `map` and `filter` keep their eager `vector<U>` contract.
- **Compile-time reflection, `#fields`, structural `Printable`, and companion parameters in `<T>` generics (`@PLN231` `W6a`–`W6c`):** Specialised `type_of`, `field_value` (single-position and path, including narrow integer vectors under `--width 32`), `type_name`, and `for f in x#fields` per concrete monomorph (`@FR-G-Mono`), extended `Printable` (`@FR-G-Sat-Print`) so structs, enums, variants, `vector<T>`, and 2-parameter `operator to_text(self, spec: text)` format via `"{x}"`, `"{x:j}"`, `.to_text()`, and `x as text` inside `<T: Printable>` generics, and admitted companion types (`B.Item`) in generic parameter position (`@FR-G-Companion`).
- **Interface superbounds (`interface Sub: Base₁ + Base₂`, `@PLN231` `W7c`):** Lifted the `@FR-G-Scope` superinterface refusal so an `interface` declaration can extend one or more superinterfaces (`@FR-G-Iface`), inheriting their required methods, operators, companion types, and default `fn` bodies (with sub-interface default overrides taking precedence and `<T: Sub>` ranking strictly more specific than `<T: Base>` in overload sets), while keeping `@C175` (no runtime vtable interface values).
