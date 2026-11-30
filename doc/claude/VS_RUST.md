<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# VS_RUST.md — what sets loft apart from Rust, and what it lacks

This page answers one question for the maintainers: where loft stands against Rust, at the
level of what a program can rely on rather than syntax.  The user-facing page
[`doc/00-vs-rust.html`](../00-vs-rust.html) compares the syntax and is built from
`tests/comparisons/*.loft`.  Every claim below names the check behind it: a PR-gated suite cell,
an integration test or the doc that owns it.  A claim without a check has no place here.

## What sets loft apart

| # | Claim | Checked by |
|---|---|---|
| 1 | **The heap is a database.**  Stores, keyed `hash`/`sorted`/`index` collections and store images (`store_persist_copy`, `store_load`) are part of the language.  A collection can be bound to an image or to `sqlite:` and fetch on a miss. | `default/02_files.loft`; [LAZY_STORES.md](LAZY_STORES.md); [DATABASE.md](DATABASE.md) |
| 2 | **Stored data survives a changed definition.**  A store written under one struct layout loads under the next: a new field takes its default, a removed one is dropped, a removed variant reads null.  A rename is two steps and a one-step rename is refused. | `tests/store_upgrade.rs`; [STRONG_POINTS.md § 2](STRONG_POINTS.md) |
| 3 | **A calculation fault is a value, not a stop.**  Overflow (`i64::MAX + 1`), an index out of range (`v[99]`) and division by zero each give null and the program runs on.  A text parse must be discharged where it is written (`"abc" as integer ?? -1`): a bare `as integer` is a compile error. | `tests/comparisons/exceptions.loft`; `loft-suite/rules/operational/E-Uncomp/1246-a-nullable-narrow-slot-answers-null.loft`; `loft-suite/rules/types/N-Div/153-n-div-quotient-is-nullable.loft`; `loft-suite/rules/types/N-Parse/an-asserted-text-parse-is-refused.loft`; [@C80](DESIGN_DECISIONS_FAILURE.md) |
| 4 | **An explicit failure stops only during development.**  A failed `assert` or a `panic` halts a normal run, including a `--native --ship` build; under `--production` it is logged and the program continues. | `tests/runtime_logging.rs`; `tests/exit_codes.rs`; `loft-suite/rules/operational/E-Assert/an-asserts-message-is-reduced-only-when-it-fails.loft`; [LOGGER.md § Production Mode](LOGGER.md); [@C66](DESIGN_DECISIONS_FAILURE.md) |
| 5 | **One source, every target, through two backends.**  The interpreter (and the REPL) and the C backend; wasm (`--native-wasm`), a browser page (`--html`), Android (`--native-android`) and ESP32 (`--native-esp`) all build through C.  A backend stays only while it answers every program as the others do. | `loft --help`; [@C170](DESIGN_DECISIONS_PLATFORM.md); [C_BACKEND.md](C_BACKEND.md) |
| 6 | **No lifetimes and no capture modes.**  A struct or collection parameter is shared with the caller; `&` adds whole-value replacement; `-> &T` / `-> const &T` returns a live mutable or read-only place into an argument (`@C77`, `@FR-B-RefType-Return`); `const` refuses every write through the name.  A closure picks its capture from the type. | `loft-suite/rules/binding/B-RefType-Return/`; `tests/comparisons/parameters.loft`; [00-vs-rust.html § 3, § 11](../00-vs-rust.html) |
| 7 | **Built-in type reflection, `#fields` unrolling and structured `"{…}"` interpolation.**  `type_of`, `type_named` and `field_value` expose record schemas and values as data without `derive` crates (`@F107`), `for f in s#fields` walks a struct's scalar fields at compile time (`@F111`), `<T: Printable>` formats structs, enums and vectors structurally or as `:j` JSON (`@FR-G-Sat-Print`), and `lit` + `hole_<kind>` hands literal text and each hole separately to SQL or HTML builders (`@PLN124`) — including inside monomorphised `<T>` generics (`@FR-G-Mono`). | `default/07_reflect.loft`; `loft-suite/rules/interfaces/G-Mono/reflection-and-field-iteration-specialise-per-monomorph.loft`; `loft-suite/rules/interfaces/G-Sat-Print/printable-formats-structs-enums-vectors-and-json-in-generics.loft`; `tests/reference/interpolation-values.loft` |
| 8 | **Parallel loops and generators are built in.**  `for x in v par(b=f(x), n)` and `yield`/`iterator<T>`, with no crate and no async runtime. | `tests/comparisons/parallel.loft`; `loft-suite/rules/concurrency/C-Det/a-par-worker-reads-typed-context-arguments.loft`; `loft-suite/rules/coroutines/G-Yield/a-generator-keeps-its-links-tuples-and-text-copies-across-a-yield.loft`; [THREADING.md](THREADING.md); [COROUTINE.md](COROUTINE.md) |
| 9 | **Scripts can be admitted into a host under a capability policy.** | `src/sandbox.rs`; [SANDBOX.md](SANDBOX.md) (@PLN86) |
| 10 | **Data layout is chosen in the source** (narrow widths `u8`…`i32`, placement), and a `--ship` build drops the fault checks for speed. | [LOFT.md § Primitive types](LOFT.md); [NATIVE.md § Optimisation tiers](NATIVE.md) |

## What loft lacks

| # | Gap | Checked by |
|---|---|---|
| 1 | **No compile-time proof against aliasing.**  `const` covers the name it marks; another name for the same struct still writes it, and one struct passed to two parameters of a call is aliased inside it.  No two `par` workers write one store: each shares its starter's stores read-only (`@FR-C-Shared`) and is refused any write to a parameter (`@C93`).  A worker that prints or touches a file has an undefined result (`@FR-C-Impure`), and nothing checks for it.  The compiler checks its OWN output (the store-records checker reports a leak, double free or out-of-scope use as a compiler defect), but nothing proves a user's aliasing safe the way the borrow checker does. | `loft-suite/rules/calls/F-ParamHeap/same-place-heap-parameters-alias.loft`; `loft-suite/rules/binding/Const-Value/a-value-const-binding-refuses-a-write-whatever-name-or-route-reaches-it-refused.loft`; `loft-suite/rules/concurrency/C-Det/a-par-worker-refuses-wrong-or-mutating-context-arguments.loft`; `loft-suite/rules/concurrency/C-Det/par-workers-refuse-writes-through-place-returns-links-and-tuple-closures.loft`; [STORE_RECORDS.md](STORE_RECORDS.md) (@PLN228) |
| 2 | **No moves.**  A whole-value bind copies (`b = a; b.x = 5` leaves `a.x` at 1), and there is no consuming `self`: a method's receiver is shared with the caller. | `loft-suite/rules/binding/B-Copy/a-re-bind-of-a-whole-local-copies-in-every-spelling.loft`; [@C86](DESIGN_DECISIONS_OWNERSHIP.md) |
| 3 | **No runtime dynamic dispatch on interfaces.**  `x: Named = A{…}` is refused (`@C175`: no runtime vtable or fat-pointer interface objects, while compile-time generics — including `interface Sub: Base₁ + Base₂` superbounds, `@FR-G-Iface` — lower onto concrete types).  Enum variants dispatch per variant, and structs with `fn` fields cover open callback sets.  History: [VS_RUST-history.md](VS_RUST-history.md). | `loft-suite/rules/interfaces/G-Scope/an-interface-is-a-bound-not-a-type-refused.loft`; `loft-suite/rules/interfaces/G-Iface/an-interface-extends-superinterfaces.loft`; `tests/parse_errors.rs` (`an_interface_as_a_local_type_names_the_bound`); [@C175](DESIGN_DECISIONS_SYNTAX.md); [INTERFACES.md § What is out of scope](INTERFACES.md) |
| 4 | **No syntax or AST macros (`macro_rules!`, proc macros, `derive`).**  Metaprogramming uses reflection (`07_reflect.loft`), `#fields` unrolling, `<T: Printable>` structural/`:j` formatting (`@FR-G-Sat-Print`), typed `"{…}"` builders, and monomorphised `<T>` generics (`@FR-G-Mono`) instead (`@C174`).  History: [VS_RUST-history.md](VS_RUST-history.md). | `tests/parse_errors.rs` (`c174_macro_and_derive_syntax_are_not_part_of_loft`); `loft-suite/rules/interfaces/G-Mono/reflection-and-fields-on-non-struct-monomorph-refused.loft`; [@C174](DESIGN_DECISIONS_SYNTAX.md); `src/lexer.rs` `keywords()` |
| 5 | **`map` and `filter` materialise each stage, and `map`/`filter`/`reduce` refuse `text` as a source.**  They accept `vector`, `hash`, `sorted`, `index`, `trie`, `spatial` and `iterator<T>` (`(I-Map)`, `(I-Filter)`, `(I-Reduce)`), and `reduce` folds into any scalar, `text`, tuple, struct, enum or collection accumulator; `text` as a source is refused in favour of a comprehension (`[for c in t { … }]`).  Each `map` or `filter` call answers a fresh `vector`, so chaining allocates an intermediate vector; single-pass chaining uses `[for x in src if p(x) { f(x) }]` or `for x in src if p(x)` (and early-exit streaming uses an `iterator<T>` generator).  History: [VS_RUST-history.md](VS_RUST-history.md). | `loft-suite/rules/iteration/I-Map/2658b-a-text-is-not-a-combinator-source.loft`; `loft-suite/rules/iteration/I-Reduce/2712-non-vector-reduce-folds-into-heap-accumulators.loft`; `loft-suite/rules/iteration/I-Map/combinators-cross-closures-views-links-tuples-and-generators.loft`; `formal/iteration.md` `(I-Map)`, `(I-Filter)`, `(I-Reduce)` |
| 6 | **Two closure limits.**  A capturing closure cannot be stored in a collection (a struct field holds one); a `par` worker is a named function (never a closure), though read-only structs, collections, tuples, text and non-capturing `fn` values pass as explicit context arguments. | `loft-suite/rules/closures/L-Escape/a-capturing-closure-is-not-an-element-of-a-collection.loft`; `loft-suite/rules/closures/L-Escape/inferred-collection-of-closure-carrying-struct-refused.loft`; `loft-suite/rules/concurrency/C-Det/a-closure-or-fn-value-is-not-a-par-worker-refused.loft`; `loft-suite/rules/concurrency/C-Det/a-par-worker-reads-typed-context-arguments.loft` |
| 7 | **Slower than `rustc -O` on most routines.**  The C backend's median is 1.43× the Rust reference over 220 routines, 4 over 3× and 44 at or under 1×; the `--ship` build's median is 1.30×, none over 3×.  Keyed collections and short-lived temporaries are the slow classes. | `bench/portal/results/laptop.tsv` (one x86_64 machine); [PERF_PORTAL.md](PERF_PORTAL.md) |
| 8 | **A small ecosystem, and no access to Rust's.**  A library's native part is a C shim bound by `#c`; one written as a Rust crate is refused.  The registry holds dozens of libraries, not tens of thousands. | `tests/lib_rustc_free.rs` (`a_rust_only_native_part_is_refused_by_its_librarys_name`); [@C170](DESIGN_DECISIONS_PLATFORM.md); [LIBRARY_AUTHORING.md](LIBRARY_AUTHORING.md); [plans/225-retire-rustc-writer](plans/225-retire-rustc-writer/README.md) |
| 9 | **The compatibility promise is not in force yet.**  [COMPATIBILITY.md](COMPATIBILITY.md) promises that a working program keeps working from `contract` 1, the 1.0 freeze, and that freeze has not been declared. | [COMPATIBILITY.md](COMPATIBILITY.md) |

## Absent on purpose

These look like gaps from Rust's side and are decisions; reopening one is a design question,
not a missing feature.

- **No `Result` and no unwinding.**  A failure is a value (null), discharged with `??` (my
  default) or postfix `?` (the type's default) — [@C80](DESIGN_DECISIONS_FAILURE.md),
  [LOFT_OPERATORS.md § The `x?` operator](LOFT_OPERATORS.md).
- **No user-visible borrow checker** — ownership is internal ([@C79](DESIGN_DECISIONS_OWNERSHIP.md)).
- **No `x[i]` on a user type**: `[…]` belongs to the built-in collections, a type reads through
  a named method ([INTERFACES.md § Indexing](INTERFACES.md), @C132).
- **`==` is always structural**; no type defines its own ([@C134](DESIGN_DECISIONS_SYNTAX.md)).

## Keeping this page true

A row changes when its check changes.  Before restating a row elsewhere, re-run its guard or test
on a fresh build of `main`; when a limitation stops holding, delete the row and update
[`00-vs-rust.html`](../00-vs-rust.html)'s cell in `tests/comparisons/` in the same commit.
