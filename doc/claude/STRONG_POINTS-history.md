<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# STRONG_POINTS-history.md — retired framings and closed turn-offs

The timeline behind [STRONG_POINTS.md](STRONG_POINTS.md). The working doc states what holds today; this companion records retired framings and superseded turn-offs.

## § 3 — Predictable memory: from refcount removal to compile-time store verification

- Plan-57 ([`@PLN2`](https://github.com/loft-lang/plans/issues/2), closed 2026-06) removed the hidden store reference count so scope end became the sole lifetime rule, and the crawler survival guide ([`loft#248`](https://github.com/loft-lang/loft/issues/248)) documented the early lifetime workarounds that motivated `LOFT_STORE_GUARD`.
- [`@PLN228`](https://github.com/loft-lang/plans/issues/228) (2026-11; [STORE_RECORDS.md](STORE_RECORDS.md)) added independent compile-time store-lifetime verification (`src/store_records/`, `tests/ownership_oracle.rs`) across the full corpus so leaks, double frees, and use-after-frees are caught over the IR before a program runs, rather than relying only on debug-assertion runtime sweeps.

## § 6 — From three backends to two

Until [`@PLN225`](https://github.com/loft-lang/plans/issues/225) retired the `rustc` writer (`@C170`, 2026-11), § 6 described the interpreter, `rustc` native, and wasm as three separate backend implementations. Desktop `--native`, `--native-wasm`, `--html`, Android, and ESP32 now all compile through the single C backend alongside the interpreter.

## § 8 — From bound Rust crates to `#c` and ANSI-C shims

Until [`@PLN225`](https://github.com/loft-lang/plans/issues/225) retired the `rustc` backend (2026-11), § 8 was titled *"Inherits the Rust ecosystem — and its stability"* and framed native library capability around binding crates from `crates.io` (`regex`, `reqwest`, `rust_decimal`) in-language. Native library bindings now go strictly through `#c` declarations and small ANSI-C shims compiled by the C backend's own C compiler ([PACKAGES_C_BINDING.md](PACKAGES_C_BINDING.md), [THIRDPARTY.md](THIRDPARTY.md)).
