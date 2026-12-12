// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @F21 — References `&T`: the value-or-place census
// @PLN236 — the value or the place: the census by the compiler (value-or-place-build.md step 0)

//! The value-or-place census: an OBSERVER at every site a later step of the value-or-place
//! build refuses or changes.  No answer changes; off, it costs one env read per site.
//!
//! On with `LOFT_VP_CENSUS=1`, each site prints one tab-separated line to stderr:
//!
//! ```text
//! VPCENSUS <kind> <function> <name> <file>:<line>:<col> <detail>
//! ```
//!
//! On, the program cache is not read ([`crate::cache::program_cache_enabled`]): every run
//! parses, so a program censused twice reports twice.
//!
//! A corpus sweep greps the lines (`probes/value-or-place/census_run.sh`, `census_pkg.sh`)
//! and counts them per kind.  The kinds, each with the build step that changes its sites:
//!
//! | Kind | The site | Step |
//! |---|---|---|
//! | `assign:<binder>:set` | `=` on a parameter, a loop variable or a capture | 3, 4 |
//! | `assign:<binder>:compound` | `⊕=` on one of them | 2 |
//! | `assign:linkparam:<set\|compound>` | a whole write through a `&` parameter (stays) | 10a |
//! | `repoint:linkparam` | `a = &b` on a `&` parameter | 9 |
//! | `link-of:<binder>` | a link made of a plain parameter, a loop variable or a capture: detail `bind`, `arg`, `receiver`, `return` | 8 |
//! | `amp-store` | a `&` at a store into a `reference<T>` field | 10 |
//! | `return:const-amp` | `-> const &T` or `-> &const T` | 10 |
//! | `closure-assign:<binder>` | a closure replaces a captured binder whole | 9 |
//! | `closure-write:<binder>` | a closure writes a captured binder otherwise (`⊕=`, a part) | 9 |
//! | `disturbed-write:<loopvar\|local>` | a write through a view the body's disturbance copies out | 6 |
//! | `amp-same:<read\|parts\|collection>` | a `&` parameter the program would mean the same without | 10a, 10b |
//!
//! `<binder>` is `param`, `loopvar` or `capture` — the three binders `(VP-R1)` names.  A
//! report is a site for a reader to confirm, not a verdict: `amp-same:collection` is a `&`
//! collection never written whole in its body or by a callee, so only appended to or
//! written by element.

/// Is the census on?  Read once per process.
#[must_use]
pub fn on() -> bool {
    crate::env_once!(std::env::var_os("LOFT_VP_CENSUS").is_some())
}

/// One census line.  `at` is `(file, line, col)`; tabs and newlines in the free-text
/// fields are flattened so a line stays one record.
pub fn report(kind: &str, func: &str, name: &str, at: (&str, u32, u32), detail: &str) {
    let clean = |s: &str| s.replace(['\t', '\n'], " ");
    eprintln!(
        "VPCENSUS\t{kind}\t{}\t{}\t{}:{}:{}\t{}",
        clean(func),
        clean(name),
        at.0,
        at.1,
        at.2,
        clean(detail)
    );
}
