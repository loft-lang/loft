<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# VS_RUST-history.md — closed comparison gaps

The timeline behind [VS_RUST.md](VS_RUST.md).

## Closed gaps

- **Place-returning accessors (`-> &T`, `@PLN232` / `loft#2659`, `#2700`):** Extended `@C77` and `formal/binding.md` (`@FR-B-RefType-Return`) so an accessor can return a live `&T` place into its argument rather than copying.
- **`map`, `filter`, and `reduce` over non-vector collections and generators (`@PLN231` R5 / `loft#2658`, `#2666`):** Lifted the vector-only source restriction so `map`, `filter`, and `reduce` also accept `hash`, `sorted`, `index`, and `iterator<T>` (`formal/iteration.md` `(I-Map)`), leaving `text` to comprehensions (`[for c in t { … }]`), non-vector collection accumulators in `reduce` to `D-iter-18`, and multi-stage fusion to the rewrite layer.
