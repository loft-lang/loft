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
- **`map`, `filter`, and `reduce` over non-vector collections and generators (`@PLN231` R5 / `loft#2658`, `#2666`, `#2712`):** Lifted the vector-only source and accumulator restrictions (`D-iter-18` and `D-iter-19` closed) so `map`, `filter`, and `reduce` accept `vector`, `hash`, `sorted`, `index`, `trie`, `spatial`, and `iterator<T>` (`formal/iteration.md` `(I-Map)`, `(I-Filter)`, `(I-Reduce)`) and `reduce` folds into any scalar, `text`, tuple, struct, enum, or collection accumulator, leaving `text` sources to comprehensions (`[for c in t { … }]`) and lazy stage evaluation to `@PLN231` `W3e`.
