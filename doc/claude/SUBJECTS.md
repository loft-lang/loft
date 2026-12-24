<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# SUBJECTS — the axes loft made a choice on, and where each choice is recorded

Every language comparison loft keeps — the user-facing
[vs Rust](../00-vs-rust.html) and [vs Python](../00-vs-python.html) pages, the agent-facing
[bars](bars/README.md) — is a different cut through the **same set of subjects**. A subject is
one axis on which loft took a position: absence, mutability, ownership, dispatch, generics,
parallelism, failure.

This file is the hub. Each subject says what loft's answer IS, **why** (a link, never a
restatement), and **how the claim is checked**. Comparisons and registers link in; the
rationale stays in its own register and is not copied here.

**Why one file and not one per language.** A per-language file makes the reader ask "what does
loft do about null?" once per language and answers it three times, in three voices, drifting.
The subject is the stable thing; the language is the lens. Adding a fourth lens must not add a
fourth rationale.

## The two columns that matter

**Rationale** — a link to the decision, never its text. `DESIGN_DECISIONS.md` is the declined-
features register and holds the reasoning; a subject row points at the `C` entry. A row whose
rationale is **`— none recorded`** is a real gap, not an omission in this file: it means loft
behaves a certain way and nobody wrote down why, and it is the first thing to fix about that
subject.

**Verified by** — what makes the claim checkable. In descending strength:

| | |
|---|---|
| `tests/docs/<page>.loft` | the reference page is GENERATED from a program that runs in `make ci`, so every sample on it is executed |
| `tests/scripts/<guard>.loft` | a corpus guard, both backends |
| `formal/<chapter>` rule | a `@FR-` rule with cited enforcement sites (`scripts/rule_tags.py sites`) |
| **`UNVERIFIED`** | nothing runs the code that states this claim |

## How the hand-written comparison pages stay verified

Of the reference pages, **`00-vs-rust.html` and `00-vs-python.html` are the only two with no
`tests/docs/*.loft` source**, because converting them to generated pages would lose their
side-by-side comparison columns. Instead, each `<h2 id>` subject on those two pages has a
working program in [`tests/comparisons/`](../../tests/comparisons/README.md) executed by
`wrap::comparisons` in `make ci` through the same `run_test` harness the reference pages use.

**The code on the page is checked against the code in the file:** `scripts/rule_tags.py fences`
verifies that every loft block on `00-vs-rust.html` and `00-vs-python.html` is a verbatim
window of `tests/comparisons/<section id>.loft`. History of closed subject gaps:
[SUBJECTS-history.md](SUBJECTS-history.md).

---

## The subjects

Anchors match the two comparison pages, which already agree on eight of them (`variables`,
`null`, `loops`, `enum-dispatch`, `closures`, `generics`, `formatting`, `parallel`) — the
shared anchor is the subject key.

### `null` — how absence is spelled

**loft's answer.** Absence is a value of the type, written `τ?`, with an in-band sentinel per
scalar. Nothing forces a call site to discharge it: a nullable field reads straight and answers
null, and `??` / `?` are offered at the point of use rather than demanded at every read. A
fit-failure yields null rather than stopping the program.

**Rationale.** [@C90](DESIGN_DECISIONS.md) (one bit-pattern reserved per nullable scalar) ·
[@C80](DESIGN_DECISIONS.md) (the spreadsheet fault model — nothing stops a running calculation) ·
[@C85](DESIGN_DECISIONS.md) (overflow types non-null; the game keeps running) ·
[@C127](DESIGN_DECISIONS.md) (a declared narrow range has no null; an unfitting value takes the
type's default)

**Verified by.** `formal/types.md` `(N-Reserve)`, `formal/operational.md` `(E-Uncomp)` /
`(E-Uncomp-NN)` · `loft-suite/attic/scripts/1615-every-narrow-slot-answers-the-types-default-for-an-unfitting-value.loft` ·
`loft-suite/rules/operational/E-Uncomp/1246-a-nullable-narrow-slot-answers-null.loft` · `tests/docs/23-safety.loft` · **`tests/comparisons/null.loft`**

**Seen from.** vs Rust §2 (against `Option<T>`) · vs Python §2 (against a universal `None`) ·
OCAML_BAR D1

---

### `variables` — declaration and mutability

**loft's answer.** No `let`, no `mut`; first assignment declares and infers, and a variable is
mutable. A local bound inside a block or a `for` loop header ends at its closing `}`; reading it
after is `local-out-of-scope`. `const` is opt-in and is a *semantic* claim judged from the line,
not an optimisation hint.

**Rationale.** [@C124](DESIGN_DECISIONS.md) (a `const` value reaches only a `const` parameter;
semantics is judged by the line) · the mutable-by-default choice itself is **— none recorded**

**Verified by.** `formal/binding.md` `@FR-B-Scope` · `tests/docs/01-keywords.loft` · **`tests/comparisons/variables.loft`**

**Seen from.** vs Rust §1 · vs Python §1

---

### `parameters` — ownership at the call boundary

**loft's answer.** Ownership exists and is internal. A heap value binds by copy, aliasing is a
last-use elision, a collection parameter is already shared, `&` binds a live reference for
write-back, and `-> &T` / `-> const &T` returns a live mutable or read-only place into an
argument. There is no user-facing borrow checker.

**Rationale.** [@C79](DESIGN_DECISIONS.md) (ownership is internal; no user-facing borrow
checker) · [@C77](DESIGN_DECISIONS.md) (heap aliases by default; `&` and `-> &T` bind a live
reference) · [@C86](DESIGN_DECISIONS.md) (whole-value heap binds COPY; aliasing is a last-use
elision)

**Verified by.** `formal/ownership.md` and `formal/binding.md` (the `@FR-B-*` / `@FR-O-*`
families, incl. `@FR-B-RefType-Return`, with cited sites) · `doc/claude/OWNERSHIP_MODEL.md` is
the north star · **`tests/comparisons/parameters.loft`**

**Seen from.** vs Rust §3

---

### `enum-dispatch` — choosing behaviour by type

**loft's answer.** A function name may have several definitions distinguished by the concrete
types of all parameters; the most specific applicable one is selected. Enum payloads are named
fields read directly, and `match` is for dispatch, never forced for extraction.

**Rationale.** [@C89](DESIGN_DECISIONS.md) (no tuple-style enum variants; a matcher reads like
grammar and is never forced) · [@C123](DESIGN_DECISIONS.md) (one name has one body per receiver
type) · [@PLN162](https://github.com/loft-lang/plans/issues/162) § *What NOT to take from
Julia* holds the non-goals

**Verified by.** `@F122` · `plans/162-multiple-dispatch/RULES.md` (deviations OPEN: 0) ·
`tests/introspect_dispatch.rs` · `tests/docs/09-enum.loft` · **`tests/comparisons/enum-dispatch.loft`**

**Seen from.** vs Rust §10 · vs Python §5 (against `isinstance`) · OCAML_BAR F1, F2

---

### `closures` — what a closure may capture

**loft's answer.** Capture is picked from the variable's type and usage. Same-scope capture
works, and a closure stored in a struct field may leave the frame because the struct's store
adopts its captures (`(L-Escape)`). A mutated scalar may be captured by at most one closure; a
collection element holds a plain `fn`-ref rather than a capturing closure; a closure cannot
write through a captured `&` scalar parameter or rebind a captured by-value heap parameter.

**Rationale.** [@C38](DESIGN_DECISIONS.md) (copy-at-definition) ·
[@C74](DESIGN_DECISIONS.md) (a mutated scalar captured by only ONE closure) ·
[@C75](DESIGN_DECISIONS.md) (a closure-carrying struct owns what its closures adopted) ·
[@C115](DESIGN_DECISIONS.md) (no write through a captured `&` scalar or rebind of a by-value heap parameter) ·
[@C116](DESIGN_DECISIONS.md) (a collection element holds a plain fn-ref, never a capturing
closure) · [@C62](DESIGN_DECISIONS.md) / [@C63](DESIGN_DECISIONS.md) (no `|x|` annotations; a
nested `fn` is a named lambda)

**Verified by.** `formal/closures.md` · `tests/docs/26-closures.loft` ·
`tests/closure_matrix.rs` · **`tests/comparisons/closures.loft`**

**Seen from.** vs Rust §11 · vs Python §8 · OCAML_BAR B1–B6 · LUA_BAR LC2

---

### `generics` — type variables and bounds

**loft's answer.** Inferred across one or more type variables (`<T, U>`), with structural
interface bounds (including default `fn` method bodies and `Self.Item` companion associated
types), ranked overload selection alongside concrete definitions, and generic `struct` and
`enum` declarations across library boundaries. Type variables are unrestricted and a keyed
collection stays a record set.

**Rationale.** [@C126](DESIGN_DECISIONS.md) (a generic's type variables are unrestricted; a
keyed collection stays a record set) — which *revised* [@C110](DESIGN_DECISIONS.md), so read
them in that order · [@C175](DESIGN_DECISIONS.md) (no runtime vtable/type-erased interface
representation; compile-time generics may grow onto existing store and value structures)

**Verified by.** `formal/interfaces.md` (`G-Mono`, `G-Select`, `G-Type`, `G-Regular`,
`G-Default`, `G-Companion`, `G-Scope`) · `tests/docs/25-generics.loft` ·
`tests/scripts/the-goal-program-of-flexible-generics.loft` · `INTERFACES.md` ·
**`tests/comparisons/generics.loft`**

**Seen from.** vs Rust §12 · vs Python §11 · OCAML_BAR tier A (A1–A6, B6)

---

### `exceptions` — how failure is reported

**loft's answer.** No exception handling and no programmer-side `try`/`catch`. A recoverable
failure is a value (`FileResult`); an internal bug fails at startup, not at runtime; a
production program never aborts on a user-attributable edge case.

**Rationale.** [@C66](DESIGN_DECISIONS.md) (production programs never abort on user-attributable
edge cases) · [@C67](DESIGN_DECISIONS.md) (fail at startup, not at runtime — no programmer-side
try/catch) · [@C80](DESIGN_DECISIONS.md) (the spreadsheet fault model)

**Verified by.** `tests/docs/23-safety.loft` · `tests/docs/13-file.loft` · `formal/` @C80's rule
family · **`tests/comparisons/exceptions.loft`**

**Seen from.** vs Python §9

---

### `collections` — what a container is

**loft's answer.** Typed and built in, with keyed collections as record sets: insert dedups,
the subscript is uniformly key-addressed, two `index` collections over one element type and key
are refused, and a keyed collection is refused as a vector element.

**Rationale.** [@C68](DESIGN_DECISIONS.md) (keyed collections dedup on insert) ·
[@C99](DESIGN_DECISIONS.md) (a keyed subscript is uniformly KEY-addressed) ·
[@C113](DESIGN_DECISIONS.md) / [@C114](DESIGN_DECISIONS.md) / [@C117](DESIGN_DECISIONS.md) /
[@C118](DESIGN_DECISIONS.md)

**Verified by.** `tests/docs/07-vector.loft`, `10-sorted`, `11-index`, `12-hash` ·
`formal/collections.md` · `tests/scripts/158-keyed-fast-paths.loft`

**Seen from.** vs Python §7 · LUA_BAR tier A

---

### `parallel` — the concurrency unit

**loft's answer.** `par(...)` is a built-in parallel for-loop. Workers accept explicit read-only
context arguments (structs, collections, tuples, text, scalars and non-capturing `fn` values),
and any write to a worker parameter is a compile error. Browser `--html` builds run `par` on Web
Workers when cross-origin isolation is available and fall back to sequential execution otherwise.

**Rationale.** [@C93](DESIGN_DECISIONS.md) (a `par` worker's shared parent state is read-only)
· [@C3](DESIGN_DECISIONS.md) (browser Web Worker pool with sequential fallback)

**Verified by.** `formal/concurrency.md` (`@FR-C-Det`, `@FR-C-Shared`, `@FR-C-Impure`) ·
`tests/docs/19-threading.loft` · `THREADING.md` · **`tests/comparisons/parallel.loft`**

**Seen from.** vs Rust §14 · vs Python §10

---

### `formatting` — how a value becomes text

**loft's answer.** Embedded expressions in a text literal; every string is a format string.
`print` stays text-only — no bare `print(value)`, no variadic `print`.

**Rationale.** [@C100](DESIGN_DECISIONS.md) (`print` stays text-only) ·
[@C142](DESIGN_DECISIONS.md) (a null in a `{…}` hole renders plain `null`, never its cause) ·
[@C143](DESIGN_DECISIONS.md) (a rendered record shows its null fields)

**Verified by.** `tests/docs/30-formatting.loft` · **`tests/comparisons/formatting.loft`** ·
`loft-suite/rules/formatting/F-FaultSafe/a-hole-whose-value-faults-or-is-null-renders-plain-null.loft` ·
`loft-suite/rules/formatting/F-Render-Fields/a-record-renders-its-null-fields.loft`

**Seen from.** vs Rust §13 · vs Python §6

---

### `ecosystem` — what ships and what is bound

**loft's answer.** A minimal standard library; capability comes from libraries under their own
module namespace, and native libraries bind C through `#c` declarations and small C99 shims
([PACKAGES_C_BINDING.md](PACKAGES_C_BINDING.md)); Rust crates cannot be bound. `server` ships
TCP and WS primitives, not an HTTP framework.

**Rationale.** [@C170](DESIGN_DECISIONS.md) (a backend stays only while it answers every program
as the others do) · [@C78](DESIGN_DECISIONS.md) (mechanism in the engine; no black boxes above
it) · [@C84](DESIGN_DECISIONS.md) (`server` ships minimal primitives) ·
[@C97](DESIGN_DECISIONS.md) / [@C98](DESIGN_DECISIONS.md) / [@C101](DESIGN_DECISIONS.md) (module
namespacing) · [BROADENING.md](BROADENING.md) § Domain fit matrix holds the per-domain
reasoning

**Verified by.** `tests/docs/17-libraries.loft` · `tests/lib_rustc_free.rs` · the library
catalogue (`make libcatalogue`)

**Seen from.** [VS_RUST.md](VS_RUST.md) § 8 · vs Python §13

---

### `metaprogramming` — acting on types without macros

**loft's answer.** No token, AST or attribute macros (`macro_rules!`, procedural macros,
`#[derive]`). Code that inspects or operates generically across program types uses built-in
schema and value reflection (`type_of`, `type_named`, `field_value`), compile-time field
unrolling (`for f in x#fields`), typed `"{…}"` interpolation builders (`lit` + `hole_<kind>`),
monomorphised generics, and plain `.loft` generator programs (`lib/parser.loft`). Compile-time
specialisation may grow further onto existing structures; syntax expansion is declined.

**Rationale.** [@C174](DESIGN_DECISIONS.md) (no syntax or AST macros; compile-time
metaprogramming uses types, reflection and generics) · [@C134](DESIGN_DECISIONS.md) (`==` is
always structural)

**Verified by.** `@F107` (`default/07_reflect.loft`, `tests/reference/reflection.loft`) · `@F111`
(`tests/scripts/45-field-iter.loft`) · `tests/reference/interpolation-values.loft` ·
`tests/parse_errors.rs` (`c174_macro_and_derive_syntax_are_not_part_of_loft`)

**Seen from.** [VS_RUST.md](VS_RUST.md) § 7 (What sets loft apart), § 4 (What loft lacks)

---

### `loops` — how a loop ends and what follows it

**loft's answer.** `for` walks a source and `while` takes a condition; `while true` is the
endless form. A loop the compiler cannot prove ends says so with a marker, and a counted one
says nothing. A loop has no `else` arm: a search that can miss is a function answering `T?`,
read through `??` where it is called.

**Rationale.** [@C213](DESIGN_DECISIONS.md) (a loop has no `else` arm) ·
[@C203](DESIGN_DECISIONS.md) (a loop that cannot be proved to end says so with a checked
measure). Why the endless form is `while true` and not a `loop` keyword is not recorded: the
table below.

**Verified by.** `tests/parse_errors.rs` (`c213_a_loop_takes_no_else_arm`) · `formal/heap.md`
`(H-Write-Else)` · `formal/calls.md` `(F-Decreases)`, `(F-Counted)` ·
**`tests/comparisons/loops.loft`**

**Seen from.** vs Rust §5 · vs Python §4 (no `while … else`), §15 (no `for … else`) ·
[bars/PYTHON_BAR.md](bars/PYTHON_BAR.md) E1

---

### Subjects with no recorded rationale

These have a documented behaviour and a user-facing comparison section, and **nothing says
why**. Each is a candidate `C` entry, and writing one is cheap now and expensive once someone
has built on the behaviour.

| subject | where it shows | what is missing |
|---|---|---|
| `loops` | vs Rust §5, vs Python §4 | why there is no `loop` keyword (`while true` is the form); OCAML_BAR carries this as an *erratum*, which is not a decision. The `else` arm is decided: @C213 |
| `filtered-loops`, `loop-attributes`, `named-break` | vs Rust §6–8 | these are features (`@F`), not decisions — but the comparison presents them as trades, and the trade is unrecorded |
| `methods` | vs Rust §9 | methods by `self` name rather than `impl` blocks; [@C123](DESIGN_DECISIONS.md) covers one name per receiver type but not the absence of `impl` |
| `structs` | vs Python §3 | structs instead of classes AND dicts — two refusals presented as one |
| `signatures` | vs Python §12 | defaults and named arguments, but no `*args` |
| `xor` / `exponentiation` | vs Rust §4, vs Python §14 | `^` is XOR and `**`/`pow()` exponentiates — a spelling choice against two languages' habits |
| `iterators` | vs Python §15 (`tests/comparisons/iterators.loft`); measured in [bars/PYTHON_BAR.md](bars/PYTHON_BAR.md) | the rules state each behaviour and nothing says why: `map` and `filter` build a vector from every source, a generator included (`(I-Map)`, `(I-Filter)`); a generator has no `return` value (`(G-Return)`); a second name for a generator shares it and nothing copies one (`(G-Hold)`); the step has one spelling, `g#next` (`(I-Cursor)`); an item type cannot be nullable |

---

## What links here

| register | how it connects |
|---|---|
| [DESIGN_DECISIONS.md](DESIGN_DECISIONS.md) | holds every rationale; a subject row links to the `C` entry and never restates it |
| `@F` catalogue (`loft-lang/features`) | holds the user-facing description of a capability; a subject names the `@F` where one exists |
| `loft-lang/plans` | holds work in flight; a subject with a `planned` answer names the plan and its arc |
| GitHub issues | a defect against a subject's stated answer; the [bars](bars/README.md) record ten of them, all closed |
| [bars/](bars/README.md) | measure a subject against one other language; the bar row is evidence, this file is the position |
| `doc/00-vs-rust.html`, `doc/00-vs-python.html` | the user-facing cut; their anchors are this file's subject keys |

**Direction matters.** The links run FROM a subject TO the register that owns the answer, not
the other way. A subject row that grows its own rationale paragraph has become a second home
for it, and the two will drift — which is the failure this file exists to prevent, not to
commit.
