<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Design decisions — syntax, names and calls

The entries of the [decision register](DESIGN_DECISIONS.md) about the surface grammar, how a name resolves (imports, methods, shadowing), how generics are written and how large a program's parts may be.  Each states
the decision, its reason and what would reopen it; its **record** link opens the question, the
trade-offs and the evidence in [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md).

---

## C62 — No type annotations in `|x|` shorthand lambdas

**Decision.** `|x: T| { … }` is a compile error that points at `fn(x: T) -> R { … }`.  The
shorthand is for inferred parameters; the `fn(…)` form is the typed one.  **Why.** Typed
shorthand would make the two forms mean the same thing, turn the choice into a coin-flip, and
add parser branches for no capability the `fn` form lacks.

**Revisit when.** Never, short of a rewrite that removes the inferred/explicit distinction.
Decided 2026-04-17 — [record](DESIGN_DECISIONS-history.md#c62--no-type-annotations-in-x-shorthand-lambdas).
**Catalogue:** @F22 (closures & lambdas).

## C63 — A nested `fn` is a named lambda that may call itself

**Decision.** `fn name(…) -> R { … }` inside a body is `name = fn(…) -> R { … };` whose body may
use `name` (`@FR-L-FnNested`): it captures as a lambda does, and it is a local, in scope from its
definition on.  A generic `fn name<T>` and an `operator` inside a body are refused (`'fn'
definitions must be at file scope, not inside a function or block`).  **Why.** A local helper that
calls itself had no direct form: a lambda cannot capture the name it is being bound to
(`@FR-L-CapSelf`), so it moved to file scope and took every captured value as a parameter.  The
own name is a local of the body that borrows the captures the call was handed, so no closure
holds itself and no lifetime machinery is added.  Two nested functions that call each other stay
refused: the first would capture a function that does not exist yet.  Write them at file scope.

**Revisit when.** A consumer needs two local functions that call each other, or a generic one.
[Record](DESIGN_DECISIONS-history.md#c63--no-nested-fn-definitions-inside-fn-bodies), with the
earlier refusal and its reasons.
**Catalogue:** @F16 (functions & declarations), @F22 (closures & lambdas).

## C76 — Selective imports group with `()`, not Rust-style `{}`; flat comma list dropped

**Decision.** Import several names as `use lib::(a [as x], b, c);`; a single `use lib::name [as
bind];` is unchanged.  The flat list `use lib::a, b;` is an error ("import multiple names with
parentheses"), and `{}` is not accepted.  **Why.** `()` is loft's grouping delimiter and reads as
"these belong to `lib::`"; `{}` stays reserved for blocks and struct literals.

**Revisit when.** Nested path grouping (`use a::(b::c, d)`) is needed and parses without
colliding with the struct-literal or call grammar.  Decided 2026-06-14 — [record](DESIGN_DECISIONS-history.md#c76--selective-imports-group-with--not-rust-style--flat-comma-list-dropped).
**Holds at:** `tests/imports.rs::pln22_phase4_grouped_import`, `::pln22_phase4_flat_list_rejected`.
**Catalogue:** @F47 (library imports / module system).

## C81 — `&` stays one token, disambiguated by position (bitwise-and vs reference)

**Decision.** One `&` token: infix is bitwise-and, prefix is the reference annotation.  A prefix
`&` is a parse error anywhere but a binding, so position always decides.  **Why.** The rule is
total, Rust makes the same call, and a second sigil would add surface for no semantic gain.

**Revisit when.** A generated parser that cannot reproduce the positional rule hits a real
ambiguity.  Decided 2026-06-24 — [record](DESIGN_DECISIONS-history.md#c81---stays-one-token-disambiguated-by-position-bitwise-and-vs-reference).
**Holds at:** @FR-B-Ref-AnnotationOnly.
**Catalogue:** @F21 (references `&T`), @F37 (operators — bitwise `&`).

## C82 — loft's surface is deliberately not context-free

**Decision.** loft keeps constructs that need backtracking or lexer modes — type versus
variable, `S { … }` versus a block, `"{e}"` interpolation — and does not pursue a context-free
grammar; the hand-written parser is the grammar, and tooling reuses it.  **Why.** Those points buy
real ergonomics, and nothing has needed a generated parser.

**Revisit when.** A third-party grammar-based tool genuinely cannot reuse loft's parser AND the
context-sensitive points can be expressed without unbounded backtracking.
Decided 2026-06-24 — [record](DESIGN_DECISIONS-history.md#c82--lofts-surface-is-deliberately-not-context-free).

## C89 — No tuple-style enum variants; a matcher reads like grammar and is never forced

**Decision.** Enum payloads are always NAMED fields, read as `e.field`; positional variants
(`Ok(a)`) are permanently declined.  A structural matcher (the @PLN35 PEG patterns) stays, on two
conditions: it is never the only way to read data, and its surface reads like grammar notation,
not regex.  **Why.** A wrapped payload forces a matcher just to read a value, and that grows the
whole mitigation layer (`?`, `unwrap`, `if let`, combinators); named fields and `τ?` with `??`
remove the need for it.

**Revisit when.** Never for tuple variants.  The "reads like grammar" bar applies to each PEG
syntax choice.  Decided 2026-07-10 — [record](DESIGN_DECISIONS-history.md#c89--no-tuple-style-enum-variants-a-matcher-reads-like-grammar-and-is-never-forced).
**Holds at:** `@C89` — `loft-suite/attic/scripts/a-declined-form-is-refused-with-its-cure.loft` (the refusal names the cure).

## C92 — Compound assignment evaluates its place expression exactly once

**Decision.** `place op= rhs` (and the keyed-collection forms) evaluates the addressing
sub-expressions of `place` — index expressions, container-producing calls — exactly once, and
reads and writes through the same values.  Part of the contract-1 freeze.  **Why.** A second
evaluation of a side-effecting index reads one slot and writes another, a silent wrong answer;
C, Rust and Python all evaluate the place once.

**Revisit when.** No trigger recorded; frozen with contract 1.  Decided 2026-07-14 — [record](DESIGN_DECISIONS-history.md#c92--compound-assignment-evaluates-its-place-expression-exactly-once).
**Catalogue:** @F2 (operators). Closes the @PLN102 pre-freeze **F2** ("compound-assign double-evaluates its place"). Same class as the F4 assignment eval-order item — an evaluation count/order that would otherwise freeze as impl-defined.

## C95 — A definition a same-named method would silently shadow is a compile error (no silent redefinition)

**Decision.** A free function `foo(x: T, …)` is a compile error at the definition when a method
`foo` for first-argument type `T` exists — calls would dispatch to the method and the function could
never run.  The test is exact on the first-argument type, so sharing a name with a method on another
receiver stays legal.  Frozen with contract 1.  **Why.** An uncallable definition is a latent bug;
letting the user's definition win would let a program silently re-point a stdlib call.

**Revisit when.** No trigger recorded; the predicate follows the mangling if it ever keys on more
than the first parameter.  Decided 2026-07-15 — [record](DESIGN_DECISIONS-history.md#c95--a-definition-a-same-named-method-would-silently-shadow-is-a-compile-error-no-silent-redefinition).
**Catalogue:** @F2 (operators) / naming. Instances the platform rule *no runtime errors, ever* ([@C80](DESIGN_DECISIONS_FAILURE.md#c80--the-spreadsheet-fault-model-nothing-stops-a-running-calculation)) at its **compile-time valve**: what cannot work is *disallowed*, not run into a silent-wrong result. Surfaced by @C94 (adding stdlib `floor_mod` collided with an existing library helper).
**Holds at:** `src/data/functions.rs::add_fn`.

## C97 — A library's public symbols live under its module, not the global namespace (so the stdlib can grow without breaking a shipped lib)

**Decision.** A library's public symbols are `lib::name`, registered scoped to the library's source;
the stdlib is the only global namespace.  A library may define a free function with a stdlib name
(@C95 guards a program's own definitions); a library `self:`/`both:` METHOD named like a stdlib
method still errors — accepted.  **Why.** Global library symbols let any stdlib addition break a
published, immutable library, which absolute compatibility forbids.

**Revisit when.** No trigger recorded; frozen with contract 1.  Decided 2026-07-15 — [record](DESIGN_DECISIONS-history.md#c97--a-librarys-public-symbols-live-under-its-module-not-the-global-namespace-so-the-stdlib-can-grow-without-breaking-a-shipped-lib).
**Catalogue:** @F2 (operators) / modules + naming. A contract-1 compat decision — the precondition for a stdlib that is *both* absolute-compat *and* still growable.
**Holds at:** `src/data/functions.rs::add_fn`; `tests/imports.rs` `pln102_c97_library_may_define_a_stdlib_name`;
`.github/workflows/revalidate-libs.yml`.

## C98 — `use lib;` binds only the `lib` namespace; unqualified access is an EXPLICIT `use lib::*` / `use lib::(…)`, where the imported name wins

**Decision.** `use lib;` binds only the `lib::` qualifier; `use lib::*;` and `use lib::(a, b)`
bind names unqualified for the importing file only; `pub use lib::*;` / `pub use lib::(a, b);`
also pass them on to whoever imports that file (the rustc rule — a package entry offers its
modules this way), and a bare `pub use lib;` is refused, as is a bare `use self::m;` (a package's own
module has no qualifier to bind).  An explicitly imported name wins over a
same-spelled stdlib name, and `as` aliases resolve any clash.  A name that does not resolve
because of its import form says so and names both cures.  A file's own definition wins over a
name that `use lib::*` brings in, with one advice that it hides the library's, which stays
reachable as `lib::name`; against a name imported by itself (`use lib::(a, b)`) it is refused
(`formal/calls.md` `(F-Hide)`).  **Why.** A qualifying program cannot
collide with stdlib or library growth, an explicit import keeps its binding forever, and a
library's own imports do not leak into its consumers' namespace.

A library that gains a name breaks no program that imports it with `*`.

**Revisit when.** Programs call their own function where the library's was meant, in spite of the
advice.  Decided 2026-07-15, `pub use` and the rustc rule 2026-09-28, the own definition over `*`
2026-12-31 (owner) — [record](DESIGN_DECISIONS-history.md#c98--use-lib-binds-only-the-lib-namespace-unqualified-access-is-an-explicit-use-lib--use-lib-where-the-imported-name-wins).
**Holds at:** `@C98` — `./scripts/idx tag:@C98`.
**Catalogue:** @F2 (operators) / modules + naming. The name-resolution HOW that [@C97](#c97--a-librarys-public-symbols-live-under-its-module-not-the-global-namespace-so-the-stdlib-can-grow-without-breaking-a-shipped-lib) deferred — the rule that makes "the stdlib can grow without breaking a program" actually hold.

## C100 — `print` stays text-only (no bare `print(value)` or variadic `print`)

**Decision.** `print`/`println` take `text` only; any value, or several, print through the format
string (`print("{x}")`, `print("{a} {b}")`).  No bare `print(value)`, no variadic `print`.
**Why.** The capability already ships; the three-character sugar would force `print` to become an
overloaded method, breaking REPL completion and the poisoned-argument error recovery, and a
variadic `print` hides its separator where the format string writes it.

**Revisit when.** The owner wants the bare call enough to accept a print-specific argument
coercion (auto-insert `.to_text()` in the call checker); variadic `print` would also need the
no-variadics stance reversed.  Decided 2026-07-20 — [record](DESIGN_DECISIONS-history.md#c100--print-stays-text-only-no-bare-printvalue-or-variadic-print).
**Catalogue:** @PLN13 (beginner-friendly scripts — step 5).

## C101 — `std`/`core` are reserved package names; `std::name` is the stdlib's qualified form (the shadow escape hatch)

**Decision.** `std::name` is the stdlib's permanent qualified form and reaches a stdlib symbol
that a user definition or an import shadows; it is never required.  `std` and `core` are
reserved package names, refused by `loft new` and by the registry.  **Why.** The resolution rule
freezes with contract 1, so the escape hatch and the names that must never be a library are
fixed now, while no published package uses them.

**Revisit when.** No trigger recorded; frozen with contract 1.  Decided 2026-07-24 — [record](DESIGN_DECISIONS-history.md#c101--stdcore-are-reserved-package-names-stdname-is-the-stdlibs-qualified-form-the-shadow-escape-hatch).
**Catalogue:** @F2 (operators) / modules + naming; completes the @C97/@C98 namespace model.
**Holds at:** `src/libscan.rs` `RESERVED_PACKAGE_NAMES` / `is_reserved_package_name`; the guard in
`tests/imports.rs`.

## C110 — a generic's type variable stays in the FIRST parameter, and a keyed collection stays a record set

**Decision.** Superseded in part by
[@C126](#c126--a-generics-type-variables-are-unrestricted-a-keyed-collection-stays-a-record-set)
(type variables in any parameter; several per generic).  Still holding: keyed collections stay
record sets keyed on a named field (no `hash<K, V>`), and `hole_*` stays per-kind.  **Why.** A
record set carries its own key, so key and value cannot desync and one model covers all five keyed
kinds; a generic `hole<T>` would drop the per-kind opt-in keeping non-literal values out of SQL.

**Revisit when.** A multi-parameter keyed type has a use a record set cannot express.  Decided
2026-08-11, revised 2026-09-21 by @C126 — [record](DESIGN_DECISIONS-history.md#c110--a-generics-type-variable-stays-in-the-first-parameter-and-a-keyed-collection-stays-a-record-set).
**Holds at:** `@C110` — `loft-suite/attic/scripts/a-declined-form-is-refused-with-its-cure.loft` (the refusal names the cure).
**Catalogue:** @F26 (interfaces & bounded generics) · @F94 (type-directed interpolation)

## C112 — a binding position mints a local whatever else carries that name; the function stays reachable as a call

**Decision.** A name at any binding position — assignment, typed local, tuple-destructuring element,
parameter, `for` variable, struct field — mints a local whatever function carries that name; the
function stays callable in the same scope (`chr = 65` beside `chr(65)`): parentheses pick the
namespace.  **Why.** Otherwise every short verb a library exports is a word its consumers may not
use.  This does not reopen @C95 (a local re-points no call site).

**Revisit when.** A reported defect shows a local silently standing in for a function reference
the author meant — a bare name read as the local, with no type error, where the function was
intended.  A bare name of a different type is a compile error, so only a local holding a function
of the same type could do this.  Decided 2026-08-11 — [record](DESIGN_DECISIONS-history.md#c112--a-binding-position-mints-a-local-whatever-else-carries-that-name-the-function-stays-reachable-as-a-call).
**Holds at:** `loft-suite/attic/scripts/852-local-shadows-a-function-name.loft`;
`tests/imports.rs::pln102_c98_a_local_may_shadow_a_library_function`.
**Catalogue:** @F2 (operators) / modules + naming · [@C98](#c98--use-lib-binds-only-the-lib-namespace-unqualified-access-is-an-explicit-use-lib--use-lib-where-the-imported-name-wins)'s consumer-facing half · loft#852, loft#756

## C123 — one name has one body per receiver type; `both` is how a function takes both spellings

**Decision.** A method and a plain-parameter function of one name whose first parameter has the
same type are refused at the second declaration, in either order and at any arity; a function on
another type is an overload.  `self` and `both` now mean the same, so `both` is deprecated
(warning `both-receiver-deprecated`).  **Why.** When `x.doit()` and `doit(x)` can differ, reading
a line requires knowing how loft resolves it.

**Revisit when.** Never for two behaviours under one name on one type — the cure is a second name.
Remove `both` once no published version declares it.  Decided 2026-09-15 — [record](DESIGN_DECISIONS-history.md#c123--one-name-has-one-body-per-receiver-type-both-is-how-a-function-takes-both-spellings).
**Catalogue:** @F16 (method and function calls) · INC#8 · `formal/calls.md` (F-OneBody)

## C126 — a generic's type variables are unrestricted; a keyed collection stays a record set

**Decision.** A type variable may appear in any parameter, and a function, struct or enum may
declare several; one that appears in no parameter or field is refused.  Kept from @C110: keyed
collections stay record sets (no `hash<K, V>`), and the SQL `hole_*` family stays per-kind.
**Why.** "One variable, first parameter only" is a restriction no reader can derive, and `map` /
`reduce` need a second variable to stop being special forms.

**Revisit when.** A keyed type has a use a record set cannot express, or a target wants an OPEN
set of hole kinds.  Decided 2026-09-21 — [record](DESIGN_DECISIONS-history.md#c126--a-generics-type-variables-are-unrestricted-a-keyed-collection-stays-a-record-set).
**Catalogue:** @F25 (generics) · @F26 (bounded generics) · @F94 · revises @C110.

## C132 — operators are defined by the stdlib only; a user `fn Op…` is an ordinary function

**Decision.** Outside `default/*.loft`, a function named `OpLt`, `OpAdd`, `OpIndex`, `OpConv…`, …
binds no operator, is no operator template, and satisfies no operator interface (`Ordered`,
`Addable`, …): it is an ordinary function, callable by its name, and its definition says so
(a warning for `OpEq` / `OpNe` / `OpNot`, an advice otherwise).  An operator on a user type is
the designed spelling this entry asked for — an `operator` method (`operator compare`, `plus`,
`minus`, `times`, `divided_by`, `remainder`, `negate`, `to_<type>`, `next`, `to_text`; @PLN182,
formal/operators.md) — `==` stays structural (@C134), and `[…]` stays the built-in collections'.  A user type keeps structural `==` (@C91), its keyed
collections and named methods, and the key-based stdlib functions `sort_by`, `min_by`,
`max_by` and `sum_by` (@PLN182 Q11) order and total it by any key one call names.  **Why.** `fn Op<Name>` is the compiler's
operator table, designed for the stdlib: its names do not say the symbol (`OpMin` is `-`), three
comparisons derive from `OpLt` unseen, and an operator that calls user code is a place the reader
does not see what runs (CONTROL.md).  The user path produced six defects in one cycle.

**Revisit when.** A form a type cannot define yet (`**`, the bit operators, `[…]`) is needed by
a real program — through its reserved `operator` name, never `fn Op…`.  Decided
2026-10-01 — [record](DESIGN_DECISIONS-history.md#c132--operators-are-defined-by-the-stdlib-only-a-user-fn-op-is-an-ordinary-function).
**Guard:** `a-fn-named-for-an-operator-is-an-ordinary-function.loft` (no operator reaches a
`fn Op…`), `1580` / `1581` (`==` / `!=` stay field-wise beside one), `996-opindex-composite-subscript.loft`
(`[…]` refused), `1826b-a-template-member-alone-does-not-satisfy-a-bound.loft` (the template half).
**Catalogue:** @F26 (bounded generics) · @F37 (operators) · `formal/operators.md` (Op-Std) · loft#1833 (the work).

## C134 — `==` is always structural; no type defines its own

**Decision.** `==` and `!=` compare what two values hold, on every type at every depth, and no
program redefines them: `operator equals` is refused at its definition, naming the cure — a
named method for a comparison of the type's own (`same_second(self, other)`).  A plain `fn
equals` is an ordinary method.  `Equatable` declares nothing, and every type meets it.  **Why.**
The Go/Java choice, in the owner's words: "we allow everybody to write their own deep compares
but the `==` in loft stays reliable."  A user `==` is an unchecked contract — nothing makes it an
equivalence, keeps it agreeing with a key's hash and order, or bounds what it runs — and it
reaches every structural comparison that holds the type (a field, a vector, a keyed lookup), so
`==`'s cost and answer would stop being readable from the line.  With it structural, a key
stays found by its structure and no key rule is needed.

**Revisit when.** A real program needs `==` to mean something its structure does not — and then
as a question about that program's type, not by reopening user `==`.  Decided 2026-10-02 (owner,
via the @PLN182 P5b question).
**Guard:** `tests/parse_errors.rs` (`operator_equals_is_refused`),
`every-operator-form-reaches-the-definition-that-compiles.loft` (structural `==` at a program's type,
in a held field and through `Equatable`), `1580` / `1581` (a function named `OpEq` changes
nothing).
**Catalogue:** @F37 (operators) · `formal/operators.md` (Op-Eq) · @C91 (every type is
`Equatable`).

## C140 — private by default, `pub` is consent: fields, literals and variants

**Decision.** Everything a file declares is private to that file; `pub` gives consent to show
it.  A TYPE outside its file has one of three levels: **invisible** (not `pub`, named by no `pub`
signature of its file — it cannot be named), **name only** (not `pub`, but named by a `pub` fn's
signature or by a `pub` field's type of a visible type, transitively through type arguments —
it can be named, passed and stored, never built, and its variant names stay hidden) and **`pub`**
(as name only, and built: a struct literal when every field is `pub`, an enum's variants).  A
FIELD of a struct or of a variant is private to its file; `pub` on it makes it readable, writable
and matchable wherever its type is visible.  No `private` keyword, no opaque-type form.
**Why.** It keeps the pressure off the developer — a `pub fn`'s returned type is usable by its
caller with no extra ceremony — while no detail bleeds out without explicit consent.  A name-only
type with no `pub` field is OCaml's abstract type; with readable fields it is close to OCaml's
private type.  Printing, JSON and placement still carry every field: the rule is about code
depending on internals, not about the data being seen.

A TUPLE has no declaration: it is spelled inline where it is used, so its members are visible
wherever it is, and the only way to hide a value's parts is a declared type whose fields lack
`pub` — `pub` or not, the type is what owns them.  Privacy inside a tuple's spelling
(`(pub integer, u8)`) was declined (owner, 2026-10-06): no file would own it, and destructuring,
assignment to the plain spelling and type equality would each need a rule that rebuilds a struct.

A `type` ALIAS is a declaration, so its file owns it: a non-`pub` alias that a `pub` signature
names is ABSTRACT outside its file — abstract types with no new syntax (owner, 2026-10-07).
`type Handle = integer; pub fn open(…) -> Handle` lets a caller bind a `Handle`, hand it back to
a parameter declared `Handle`, keep it in a variable or field declared `Handle`, compare it with
`==` and print it; an operator, a member or element read, a method or parameter of `integer`,
destructuring, and a plain value handed where a `Handle` is declared are refused.  A
`vector<Handle>` holds `Handle`s: its elements read as `Handle`, and what never looks at an
element (`len`, `insert`, `+=`) is open while `sort` and `sum` are not.  The abstraction follows
the value wherever it goes — a tuple member, a branch's value, a pattern binder, a lambda's
parameter through `map` — and an `if` or `match` on a `Handle` reads it.  So
`type Data = (integer, text, boolean)` keeps a tuple's members private the way a struct's own
fields are.  In its own file, and as a `pub type`, an alias is the substitution it always was.
The abstraction is a fact the checker tracks beside the type (`parser::abstract_alias`), never
a change to it, so nothing emitted differs.

**A file shares with its directory by saying `#package`** (owner, 2026-10-27).  The file-local
default stays — an author should think about what escapes a file — and a file that is part of
something bigger says so: to the other files of its own directory and of the directory above
it, a `#package` file reads as if everything it declares were `pub` (`formal/calls.md`
`(F-Package)`).  Position supplies the group and the file supplies the consent; no manifest is
involved.  The directory above is included because deeper directories hold the details and the
level above composes them; privacy is there to enforce the right abstractions, not to hide
information, so a vendored file showing its internals to its consumer's tree costs nothing.
Tests are part of the package and not a layer: a file anywhere inside a `tests/` directory
reads that sharing as if it sat in the `src/` beside it.  The word `package` was chosen over `shared` because it hints that only the
current directory sees it.

**Revisit when.** A read-only field outside its file is asked for — declined (a function covers
it).  Sharing with a subdirectory or across directories is asked for by a real program — a
widening, so it stays open.
Decided 2026-10-06 (owner); `#package` 2026-10-27 (owner) — [record](DESIGN_DECISIONS-history.md#c140--private-by-default-pub-is-consent-fields-literals-and-variants).
**Holds at:** `@C140` — `./scripts/idx tag:@C140`: `tests/pub_visibility.rs`; every refusal
holds on every build.
**Catalogue:** @F47 / modules.  Extends [@C98](#c98--use-lib-binds-only-the-lib-namespace-unqualified-access-is-an-explicit-use-lib--use-lib-where-the-imported-name-wins) (`pub` items) to fields, literals and variants.

## C149 — one structural limit, 300, for every count a program has — a function's variables included

**Decision.** One number bounds a program's structure: an expression nests 300 levels deep, a
struct declares 300 fields, a function takes 300 parameters and binds 300 variables of its own,
a tuple holds 300 elements.  Each works at 300 on both backends, and the 301st is refused at
compile time with a message naming the limit (`crate::limits::LIMIT`).  No count has a number of
its own, and the variable count is not lifted for a function that happens to fit its frame.
**Why.** A programmer can know the limit only if it is the same number everywhere.  And the
count has to be the limit a programmer meets: the other bound on a function, its 64 KiB frame,
depends on what each variable holds, so a function that reached it first would be refused at a
size nobody can predict from the source.  At 300 the count arrives first for every ordinary
variable — 300 `text` parameters beside 300 `text` variables fit, as do 300 three-element
tuples — and the frame is met only where every variable is a tuple of 28 integers or more
(65536 / 300 is 218 bytes a variable).  A function past the count is split by its author; that
is the supported path and the message says so.

**Revisit when.** A function that cannot be split meets the count — generated code, or a
table-shaped initialiser — or a slot grows until 300 ordinary variables no longer fit the frame.
Decided 2026-10-12 (owner) — [record](DESIGN_DECISIONS-history.md#c149--one-structural-limit-300-for-every-count-a-program-has--a-functions-variables-included).
**Holds at:** `tests/scripts/the-variable-limit-arrives-before-the-frame-cap.loft` (the margin),
`the-counts-within-the-limit-compile.loft` beside `a-count-past-the-limit-is-refused.loft` (the
count itself) — under lowered limits per commit, and at 300 and 64 KiB in `tests/limits_full/`,
nightly; `tests/limits.rs` (the frame at 64 KiB, interpreted and compiled).
**Catalogue:** [LOFT.md § Limits](LOFT.md#limits) · [COMPATIBILITY.md](COMPATIBILITY.md) (the consumer function it refuses).

## C157 — a name is refused only when two definitions own it and nothing in its context picks one

**Decision.** A bare variant (`Red`) used as a value is the variant of the one enum the file can
see that owns the name: its own enums, what it imports with `use lib::*` or `use lib::(…)`, and
the stdlib's.  It needs no type context.  Where two visible enums own the name, the context picks
one — a declared type, a comparison, an argument, a return position, a field, or the other arms
of the same `if` or `match` (`if c { Red } else { Amber }`, `Amber` only `Light`'s, is a `Light`).
With nothing to pick one it is refused, `ambiguous variant 'Red' (a variant of Color, Light)`.
An instance of a generic enum (`Slot<integer>`) never qualifies alone: its `T` comes only from
the context.  **Why.** A rule that refuses a name nobody else owns makes an author qualify what
cannot be misread.  The reason for that refusal — a later enum must not change what an existing
line means — holds without it: a second owner turns the bare name into a refusal, never into the
other enum's value.

**Revisit when.** A library adding a variant name breaks consumers often enough that qualifying
every bare variant is the cheaper rule.  Decided 2026-10-28 (owner) — [record](DESIGN_DECISIONS-history.md#c157--a-name-is-refused-only-when-two-definitions-own-it-and-nothing-in-its-context-picks-one).
**Holds at:** `tests/reference/enum-variants.loft` (one owner, sibling arms of an `if` and a
`match`), `tests/reference/enum-variants-refused.loft` (two owners, no context).
**Catalogue:** [LOFT_DECLARATIONS.md § Enum-scoped variants](LOFT_DECLARATIONS.md#enum-scoped-variants-pln22).

## C161 — a capture of a pattern group binds the sub-slice the group matched

**Decision.** `g:( … )` in a slice pattern binds `g` to the elements the group consumed, as a
fresh `vector<T>` independent of the subject — the store `..rest` gets.  An alternation
`g:(A B | C)` binds the branch taken.  An optional group `g:( … )?` binds null when it matched
nothing, as every capture inside it is null then; `g` is `vector<T>?`.  A repetition `g:( V )*`
binds the V's the run collected, without the separators of a `*(Sep)`: the same vector
`( g: V )*` binds, and a run of zero is an empty vector, not null.  A `( … )` that is not a group
(a tuple element's pattern) is refused under a capture.  **Why.** `(P-Cap)` binds "p's result"
and said nothing of a group's; the sub-slice is the one answer defined for every group shape —
a single element, a sequence and a run — and it reuses `(P-Rest)`'s fresh-vector ownership.  The
element alone (`T?`) cannot describe a sequence, and a tuple of the inner captures repeats names
the group can already bind.

**Revisit when.** A program wants the group's position rather than its elements — a span type
would then serve both.  Decided 2026-11-06 (owner).
**Holds at:** `@C161` — `./scripts/idx tag:@C161`: `Parser::bind_alternation_group` and the
group capture in `Parser::parse_slice_pattern` / `parse_slice_repetition`
(`src/parser/control.rs`); `formal/matching.md` `(P-Cap)`; guard
`loft-suite/rules/matching/P-Cap/a-capture-in-or-of-a-group-binds-what-the-group-matched.loft`.
**Catalogue:** `formal/matching.md` `(P-Rest)`, `(P-Opt)`, `(P-Rep)`.

## C162 — a guard on a multi-pattern arm is asked of each listed pattern that matches

**Decision.** `p_a | p_b if g => body` tries the guard against each listed pattern that matches,
in order, under that pattern's own bindings; the first whose guard holds commits the arm, and the
arm fails only when none does.  So the arm answers as the two arms `p_a if g` and `p_b if g`
would, and the guard may run once per matching pattern.  An alternation nested inside a pattern
(a tuple element, a field sub-pattern, a slice element) commits to its first match before the
guard runs; a guard that rejects it rejects the arm.  **Why.** Merging two guarded arms into one
`|` arm, or splitting one, never changes what a program answers, and which pattern is written
first matters only when two of them pass the guard with different bindings.  It is the reading
Rust gives, and both backends already gave it at the arm.  The cost is a guard that can run more
than once, which a guard with a side effect shows.  The nested position keeps first-match because
a nested alternation is resolved by the value's tag at that position, and retrying it would make
every pattern a backtracking search.

**Revisit when.** A program wants a nested alternation retried after a failed guard — the arm's
retry would then have to reach inside the pattern.  Decided 2026-11-11 (owner: "the more or less
Rust version").
**Holds at:** `@C162` — `./scripts/idx tag:@C162`: the multi-pattern guard branches and the nested
alternation element in `src/parser/control.rs`; `formal/matching.md` `(P-Guard)`, `(P-Multi)`;
guard `loft-suite/rules/matching/P-Guard/a-guard-is-asked-of-each-listed-pattern.loft`.
**Catalogue:** `formal/matching.md` `(P-Alt)`, `(P-Atomic)`.

## C163 — a null written into a dense slot is the slot type's default

**Decision.** A record or struct-enum field, or a vector element of such a type, is stored
inline and has no null to hold.  A null written there — a bare `null`, or a `τ?` value under
`(N-Store)`'s warning — is the slot type's default, `construct_default(τ)`: what `e?` gives and
what the literal `S { rec: null }` already gave.  The default is the SLOT's type, so a `Circle?`
written into a `Shape` field takes `Shape`'s first-declared variant.  A type with no default
(`has_default` false: a record with a `reference<T>` field) refuses the store
at compile time, as it refuses `e?`.  A keyed collection's element is outside it: absence
under a key is a state the collection has (`(Col-Remove)`).  The warning stays: the program still stored a value that
can be null into a slot that cannot.  **Why.** Most loft types have a default, and a slot that
cannot hold null takes the default rather than ignoring the write (owner).  Skipping the store
left the old value in place, so `s.rec = null` and `S { rec: null }` answered differently.

**Revisit when.** A dense slot gains a presence word of its own — it could then hold the null
as a local does.  Decided 2026-11-11 (owner: "pushing null into something that doesn't know
what to do with it is the default").
**Holds at:** `@C163` — `./scripts/idx tag:@C163`: the field and element store in
`src/parser/expressions.rs` and `Parser::copy_ref` (`src/parser/operators.rs`);
`formal/types.md` `(N-Store)`; guards
`loft-suite/rules/types/N-Store/1720-a-nullable-written-to-an-enum-text-or-record-slot-is-reported.loft`,
`…/1720b-a-nullable-written-to-an-element-is-reported.loft` and `tests/heap_nstore.rs`.
**Catalogue:** `formal/types.md` `(N-Default)`, § Defaults.

## C168 — Where an item is declared changes nothing a program can observe; its internal numbers may differ

**Decision.** A program means the same whatever order its items are declared in — a struct,
an enum and its variants, an interface, a constant or a function used above its declaration
gives every value, diagnostic and release order it gives with the item above its first use
(`formal/calls.md` `(F-Order)`).  For a function that reads: a caller means the same whether
the function it calls stands above or below it in the file, the values it computes and the
order its release hooks run being those of its own locals.  The numbers the compiler gives definitions, variables and hidden stores are NOT part of
that: a callee declared further down is typed on the second pass, so its caller's hidden buffer
is numbered later and the frame declares its hidden stores in another order than its twin's.
That difference is allowed and is not removed.  **Why.** Only the observable half is a promise to
the program; making the numbering independent of position was built and measured — it moved 222
functions for no change in any value or release order, and a second front end that follows the
numbering would have had to change with it (owner).

**Revisit when.** A value, a diagnostic or a release order is found to depend on an item's
position — that is a defect of this decision's first half, not of its second.  Decided
2026-11-18 (owner: "keep track of the observable side of reordering, raw definition ids do not
have to be order independent") — [record](DESIGN_DECISIONS-history.md#c168--where-a-function-is-declared-changes-nothing-a-program-can-observe-its-internal-numbers-may-differ).
**Holds at:** `@C168` — `formal/calls.md` `(F-Order)` and its cells
`loft-suite/rules/calls/F-Order/` (every item kind, both orders); the frame-top declarations in
`Parser::parse_code` (`src/parser/expressions.rs`); `formal/heap.md` `(H-Drop)`; guard
`loft-suite/rules/heap/H-Drop/a-callee-declared-below-its-caller-changes-nothing-a-program-can-see.loft`
and, for a compound assignment to a local bound from a later function,
`loft-suite/rules/types/N-Join/a-compound-assignment-does-not-type-a-local-bound-from-a-later-function.loft`.

## C174 — No syntax or AST macros; compile-time metaprogramming uses types, reflection and generics

**Decision.** Loft has no token, AST or attribute macro facility (`macro_rules!`, procedural
macros, `#[derive]`).  Code that inspects or operates generically across program types uses loft's
own typed mechanisms instead: schema and value reflection (`type_of`, `type_named`, `field_value`
in `default/07_reflect.loft`), compile-time struct-field unrolling (`for f in x#fields`), typed
string-interpolation receivers (`fn lit` + `fn hole_<kind>`), monomorphised generics and interfaces
(`formal/interfaces.md`), and plain `.loft` generator programs (`lib/parser.loft`) when source
files are emitted.  Expanding compile-time capabilities (such as specialising reflection, `#fields`
or `:j` inside generic bodies, or widening compile-time constant folding) stays in scope; only
macro syntax expansion is declined.  **Why.** Macros add a second compile-time language that
hides generated code and types from the reader, `loft debug`, LSP and the formatter, while providing
little benefit once structural `==` (`@C91`, `@C134`), `"{x}"`, `:j` / `Type.parse`, schema-upgrading
stores (`store_load`), `#fields` and `LayoutDesc` reflection are built into every type (owner).

**Revisit when.** Multiple real consumers accumulate repetitive declaration boilerplate that
generics, interfaces (including default `fn` bodies), `#fields`, reflection and plain `.loft`
generators cannot express cleanly.  Decided 2026-11-29 (owner: "I do not want macros because they
do not aid us a lot… during compile time we can go further than today") —
[record](DESIGN_DECISIONS-history.md#c174--no-syntax-or-ast-macros-compile-time-metaprogramming-uses-types-reflection-and-generics).
**Holds at:** `@C174` — `src/lexer.rs` (`keywords()` defines no macro or `derive` keywords);
guard `c174_macro_and_derive_syntax_are_not_part_of_loft` in `tests/parse_errors.rs`.
**Catalogue:** @F107 (type reflection), @F111 (`#fields` iteration).

## C175 — Interfaces have no runtime vtable representation; compile-time generics may grow onto existing structures

**Decision.** An `interface` is a compile-time contract (`@FR-G-Scope`), never a runtime value
type (`x: Sizable = …` and `fn f(x: Sizable)` are refused): loft introduces no vtable, fat pointer
or FFI-like type-erased existential object at runtime (`@C125`).  Closed runtime polymorphism uses
`enum` variants with per-variant functions; open runtime callbacks use ordinary structs pairing data
fields with `fn(...)` fields (or closure fields, `@C75`).  By contrast, generalising generics and
interfaces **at compile time** — wherever specialisation lowers onto loft's existing concrete
`Store`/`DbRef` records, `LayoutDesc` descriptors, enums and `fn`-refs (`@FR-G-Mono`, e.g.
specialising `type_of`/`field_value`/`#fields`/`:j` inside `<T>`, interface composition, or naming
companion types in generic headers) — remains welcome.  **Why.** Every `Store` and `vector` in loft
has one known record layout (`@C116`, `@C117`), which structural `==`, `:j` and `store_load`
upgrades rely on; runtime vtable/FFI-like trait objects would add a second kind of runtime object,
whereas compile-time specialisation pays zero structural or ABI cost (owner).

**Revisit when.** Real consumers or libraries repeatedly hand-build multi-method vtable structs to
pass open-set implementations across package boundaries and no compile-time bound or enum fits.
Decided 2026-11-29 (owner: "generalizing our generics further, as long as that can be done within
the structures we already have in loft… prevent runtime ffi like structures, but during compile
time we can go further than today") —
[record](DESIGN_DECISIONS-history.md#c175--interfaces-have-no-runtime-vtable-representation-compile-time-generics-may-grow-onto-existing-structures).
**Holds at:** `@C175` — `src/parser/definitions.rs` (`@FR-G-Scope` interface-as-type refusal);
`formal/interfaces.md` `(G-Scope)`, `(G-Mono)`; guards
`an_interface_as_a_local_type_names_the_bound` in `tests/parse_errors.rs` and
`loft-suite/rules/interfaces/G-Scope/an-interface-is-a-bound-not-a-type-refused.loft`.
**Catalogue:** @F25 (generics), @F26 (interfaces & bounds).

## C176 — An `operator` definition is reached only through its form

**Decision.** An `operator` definition backs its form and is not called by name: `a.plus(b)`,
`plus(a, b)` and `x.to_text()` are refused, naming the form to write (`a + b`, `x as text`).  The
definition is registered under its form behind a `#` (`#plus`), a key no written call spells, so
the name stays free: a plain `fn plus` on the same type and a free `fn plus` are ordinary
functions beside it, the stdlib's operators on the built-in types included.  `compare` gets a
form of its own, `a <=> b`, the `Ordering` itself; `next`'s forms are the
walk `for x in c` and the step `c#next` (`#next` after any place that holds the cursor); `next(c)`
and `c.next()` are refused naming it — a cursor is a place (@PLN236 C10, C23-R9, `(I-Cursor)`).  This amends @PLN182 Q12,
which kept the definitions callable.  **Why.** One spelling per operation keeps the language
small (the owner: "I like the language to stay more or less clean"), and a definition that is
also a method took its name from the program: a type with `operator plus` could not have a
`fn plus` of another shape, and no program could have a free `plus` beside the stdlib's.
Keeping the named definitions (Kotlin's model, which @PLN182 chose) and changing only their key
keeps every form, bound and generic as it was; C# alone among the compared languages makes an
operator uncallable, and C++20, Ruby and PHP spell the three-way comparison `<=>`.

**Revisit when.** A program needs an operator's body as a function value, or a stream type has
no plain method to step it by — and then as a question about that program, by giving the
type the method, not by reopening the call.  Decided 2026-11-30 (owner, @PLN236 C9).
**Guard:** `loft-suite/rules/operators/Op-Name/an-operator-is-not-called-by-name-refused.loft`,
`…/an-operator-name-stays-free-for-a-program-s-own-function.loft`,
`loft-suite/rules/operators/Op-Order/a-three-way-comparison-is-the-compare-call.loft`.
**Catalogue:** @F124 (operators) · @F32 (`for` over a program's type) · `formal/operators.md`
(Op-Name, Op-Order) · @C132.

## C199 — A deviation from the coding standard is a `#` marker with its reason, read by the compiler

**Decision.** A routine or a loop that departs from the coding standard on purpose says so on
the line above it, with its reason, in a marker the compiler reads: `#recursive "<what bounds
the depth>"` (or `#recursive unbounded "<why>"`), `#long`, `#unmeasured` and `#allocates`
above a function; `#ends "<why>"`, `#bound <expression>` and `#endless "<why>"` above a `for`
or `while`.  A word names the property, not the rule's number.  The marker changes no answer;
a marker with no reason, or out of its place, is refused (`(F-Mark)`).  The C runtime, which no
compiler of ours reads, keeps the comment form (`/* @target: … */`, `/* @macro: … */`) and a
script as its guard.  **Why.** What the check has to know — whether a routine recurses,
whether a loop has an end of its own, how long a routine is — is what a parse knows and a text
scan does not, so a comment a script reads (`// @no-split:`) would guess; with the marker read
by the compiler, a missing marker, a marker with no text and a stale marker are three warnings
the deny-warnings rule already gates, and the form is the one `#test` and `#native` have.

**Revisit when.** The reason text needs checking beyond its presence (only `#bound` is
checked), or a cycle of mutual recursion wants one marker instead of one per routine.
Decided 2026-12-11 (owner, @PLN244 `coding-standard.md` § The markers).
**Guard:** `loft-suite/rules/calls/F-Mark/a-deviation-marker-changes-no-answer.loft`,
`…/a-marker-without-its-reason-or-its-place-is-refused.loft`;
`loft-suite/rules/calls/F-Long/a-routine-past-the-bar-without-its-reason-is-warned.loft`,
`…/a-routine-past-the-bar-says-why-it-is-one.loft`.
**Catalogue:** `formal/calls.md` (F-Mark), (F-Long) · @PLN244.

## C201 — A call's result nobody reads is a warning; `_ = f()` drops it on purpose

**Decision.** A statement that calls a routine answering a value, or calls through a function
value, and reads nothing of what it answers is warned (`dropped-result`), and the warning
gates.  The program says the drop is meant by binding the result to `_` (or to a name that
starts with `_`).  No routine is exempt by its kind: a status, a record, an optional and a
plain value are all results.  A statement that calls nothing and writes nothing (`x == 2;`,
`x + 1;`, `v[0];`) does nothing and is warned the same way; for `x == 2;` and `x + 1;` the
message says the write that was meant.  **Why.** A dropped result is reported by nothing else: a failed
`delete`, a `FileResult` whose `ok` is false, an absent optional and a false status all pass
silently and the program goes on as if they had worked.  `_ = ` costs four characters at a
site that means it, and turns every other drop into a finding.

**Revisit when.** A routine answers only for chaining (`b.bump(2)` returning `b`) at enough
sites that `_ = ` reads as noise: then such a routine could be declared as answering only for
chaining, as `coding-standard-build.md` step 6 allows.
Decided 2026-12-11 (owner, @PLN244 `coding-standard.md` rule 7).
**Guard:** `loft-suite/rules/calls/F-Unread/a-dropped-result-is-warned.loft`,
`…/a-result-dropped-on-purpose-is-quiet.loft`,
`…/3671-a-statement-that-does-nothing-is-warned.loft`.
**Catalogue:** `formal/calls.md` (F-Unread) · @PLN244.

## C203 — A loop that cannot be proved to end says so with a checked measure; a counted one says nothing

**Decision.** `#decreases e` above a loop is a progress assertion: `e`, an integer, is read
where each round starts and must be at least 0 and below its value the round before; a failure
halts a development run at the loop's line and is logged by `--production`, as an `assert`
is.  A `while` the compiler proves ends — one counter stepped by a constant toward a fixed
bound in every round, nothing else writing either — needs no marker, and one over it is
warned stale.  A loop invariant is an `assert` that starts the body, not a marker of its own.
A shipped build pays for none of it (@C202).  A cursor `match`'s sub-rule may carry a
`#decreases` or `#bound`, though no other check (`@FR-WF-Pure`): the marker states a fact of the
loop that ran, so trying the arm on input it rejects makes it no less true (owner, option B).
**Why.** A marker that only names a reason makes no loop safer; a measure the program checks
does, and it proves the end: a loop that passes its checks runs at most its first measure plus
one rounds.  A proof the compiler can make needs no text from the programmer, and a marker
over it is a doubt the code does not have.  An `assert` at the body's start already states an
invariant, checked every round and free in a shipped build, so a second spelling would only
be a second way to say one thing.
**Revisit when.** The analyzer (@PLN248) needs an invariant it cannot read off a leading
`assert`, or a loop needs a measure that is not an integer (a pair ordered lexicographically).
Decided 2026-12-13 (owner, @PLN244 `coding-standard-build.md` step 3d).
**Guard:** `loft-suite/rules/calls/F-Decreases/` (three cells), `…/F-Counted/` (two cells),
`tests/panic_halts_both_backends.rs` (`a_shipped_build_pays_nothing_for_a_loop_marker`, the
production row `decreases`).
**Catalogue:** `formal/calls.md` (F-Decreases, F-Counted, F-Mark) · @PLN244.

## C209 — A qualifier names only a library its file reaches through its `use`s

**Decision.** A qualifier `L::` in a file names `L` only when the file's own `use`s reach it,
directly or through the libraries they use; a file that writes no `use` reaches what is loaded
for its qualifiers, which in another package than the program's is only what that package holds
or declares in its `loft.toml`.  Any other qualifier is refused where it is written, with the cure `use L;`,
whatever other files load `L`.  **Why.** Accepting a library another file loaded made a file
compile or not by the order `main` named its `use`s, and made a file built on its own mean
something else than in the program — the per-file build compiles each file alone.  The parser
already called such a qualifier a forgotten `use`; this makes every build say so.

**Revisit when.** A program family needs one file to name, without a `use`, a library a
sibling loads (a test harness, a generated file) at enough sites that the `use` line reads as
noise.  Decided 2026-12-16 (owner, @PLN249's lil gate: five files refused alone).
**Guard:** `loft-suite/rules/calls/F-Reach/`.
**Catalogue:** `formal/calls.md` `(F-Reach)` · @PLN249.

## C204 — A plain enum is ordered by its declaration, and by nothing else

**Decision.** A plain enum (no variant carries fields) meets `Ordered` by the order of its
declaration: `a <=> b` compares the variant numbers, and `sort`, `min_of`, `max_of` and every
generic bounded by `Ordered` take it with no definition.  An `operator compare` on a plain enum
is refused where it is written, naming the two ways to sort by another order: `sort_by` with a
key, or a struct that holds the enum.  An enum whose variants carry fields keeps `operator
compare`, and a plain enum keeps every other operator.  **Why.** `<`, a `sorted` or `index`
keyed by the enum and a walk over it already use the declaration; an `operator compare` that
won only in `sort` would give one enum two orders, one in a vector and another in a keyed
collection.  The declaration as the only order costs no run-time step, and a program that
needs another writes it once, as a key or a type.

**Revisit when.** A program needs an enum whose numbers are fixed by a file format and whose
order differs, at enough sites that `sort_by` reads as noise.
Decided 2026-12-07 (owner, @PLN236 P5-R2) — [record](plans/236-feature-crossings/p5-user-operators.md#a-plain-enums-order--ruled-p5-r2).
**Catalogue:** @F124 (operators) · `formal/operators.md` `(Op-EnumNum)`, `(Op-Bound)`.
**Guard:** `loft-suite/rules/operators/Op-EnumNum/a-plain-enum-is-ordered-by-its-declaration.loft`,
`…/a-plain-enums-own-compare-is-refused.loft`,
`…/a-plain-enum-compared-with-another-type-is-refused.loft`.

## C205 — An operator that answers a value holds its operands read-only

**Decision.** `compare`, `plus`, `minus`, `times`, `divided_by`, `remainder`, `negate` and every
`to_t` hold an operand that shares the caller's store (a struct that is not a value struct, a
vector, a keyed collection) read-only: a write through it is refused where it is written,
naming the cure, a bind of the operand written and answered.  A value struct, a scalar and a
text operand are the operator's own values and stay writable.  `next`, `lit`, `hole_<kind>` and
the `copy` and `drop` hooks change their receiver by design and are not held.  **Why.** `a + b`
that changes `a` leaves `c = b + 1; d = b + 2` with `b` holding both, and the same body text
would write the caller in an `fn` and the operator's own copy under a value-operand rule; the
refusal gives the text one meaning.  The pure forms cost nothing: a bind of the operand and a
literal extending its field are built in the result, in place at `x = x + v` (`(R-Rebind)`).

**Revisit when.** A program needs an operator that both answers a value and changes an operand
— an accumulator the rebind cannot build in place.
Decided 2026-12-09 (owner, @PLN236 P5-R3) — [record](plans/236-feature-crossings/p5-user-operators.md#an-operators-operands-p5-q2).
**Catalogue:** @F124 (operators) · `formal/operators.md` `(Op-Const)`.
**Guard:** `loft-suite/rules/operators/Op-Const/an-operator-that-writes-its-operand-is-refused.loft`,
`…/an-operator-that-writes-its-other-operand-is-refused.loft`,
`…/an-operator-answers-without-changing-its-operands.loft`.

## C206 — A number on the left of an operator is written by the type on its right

**Decision.** A two-operand operator form (`compare`, `plus`, `minus`, `times`, `divided_by`,
`remainder`) may be defined with a built-in `self` — a number, a boolean, a character or a text
— when its other operand is a struct or enum declared in the same source:
`operator times(self: float, v: V2) -> V2` is what `2.0 * v` calls.  Nothing is commuted
(`10.0 - v` is a definition of its own), the right operand's type is asked only for where the
one definition lives, and a text's `+`, which already appends any value, takes none.
**Why.** `(Op-Home)` keeps one definition per pair: only the source that owns the right
operand's type can write it, and the stdlib names no type of a program, the same reason
`(Op-Conv)` lets a conversion INTO a type of this source take a foreign `self`.  It is the
shape Rust, C++, C#, Kotlin and Swift take, and every form it admits was refused before.

**Revisit when.** A program wants the pair for a type another library owns, or a stdlib type on
the right.
Decided 2026-12-09 (owner, @PLN236 P5-F1, "C25: B") — [record](plans/236-feature-crossings/p5-user-operators.md#a-number-on-the-left-p5-f1).
**Catalogue:** @F124 (operators) · `formal/operators.md` `(Op-Home)`.
**Guard:** `loft-suite/rules/operators/Op-Home/a-number-on-the-left-is-written-by-the-type-on-the-right.loft`,
`…/a-number-on-the-left-of-another-packages-type-is-refused.loft`.

## C215 — A construction whose result a reader would guess wrong is refused, with a plain way out

**Decision.** Where a glance at a line gives the wrong idea of what it does, and a plain spelling
says the same thing, the line is refused and the message names that spelling.  It is not given a
mechanism that makes it work.  Two constructions are refused by it:

- `place op= e`, and `place = place op e`, where a body shows that `e` changes `place` itself:
  take the value first (`x = f(o); o.n += x;`);
- two closures in fields of one struct that capture one value with a release of its own: give
  each closure a value of its own.

**Why.** `o.n += f(o)` with `f` writing `o.n` has two defensible answers, and a reader takes
whichever comes to mind.  An answer chosen by the language makes the line run and leaves the
wrong idea in place, for people and for agents alike; the machinery behind it is hard to get
right and is there for programs nobody should write.  The way out costs one line and says what
happens.

**What it is not.** A refusal needs a body that SHOWS the clash.  A write loft cannot see —
through a function value, or two names of one record — is not refused on suspicion: the rule of
the construction states what it answers.

**Revisit when.** A refused shape turns up in programs that have no plain way out.  Decided
2026-12-25 (owner) — [record](DESIGN_DECISIONS-history.md#c215--a-construction-whose-result-a-reader-would-guess-wrong-is-refused-with-a-plain-way-out).
**Holds at:** `@C215` — `src/parser/compound_writes.rs`, `src/parser/vectors.rs`; guards
`loft-suite/rules/operational/E-Asgn-Compound/a-right-side-that-changes-the-place-it-is-added-to-is-refused.loft`,
`loft-suite/rules/closures/L-CapFields/two-closure-fields-of-one-struct-over-one-value-are-refused.loft`.
**Catalogue:** `formal/operational.md` `(E-Asgn-Compound)` · `formal/closures.md` `(L-CapFields)`.

## C221 — A name that still exists is not declared again

**Decision.** `x: T = e` is refused where a variable `x` still exists: in the same block and in an inner one, at the
same type and at another.  The message names both ways out: `x = e` to change the variable that is there, or another
name for a new one.  After the block that bound `x` has ended the name is free, and two arms may each declare it.  A
loop variable, a pattern's name and a parameter keep the refusal they have.
**Why.** The line reads as a new variable and was a write to the outer one: `total: integer = 9` in a block changed the
`total` around it.  At another type it gave the outer variable that type without a word, so a `u8` held 900.  Making it
a new variable instead would let one name mean two things a few lines apart, which a loop variable may not either.
**What it costs.** A program that declares a name twice on purpose, to empty a list again, drops the type from the
second line.
**Not decided.** Whether a lambda's local may have the name of a captured one; both compilers refuse the declaration
today, with a message about the syntax.  And `const x = e`, with no type written, over a live `x`: it is a write to
that `x` today, with the warning that the value before it is never read.
Decided 2026-12-31 (owner, loft#3668).
**Holds at:** `@C221` — `src/parser/binder_assign.rs` (`refuse_redeclared_local`),
`selfhost/src/el_binder_refusal.loft` (`refuse_redeclared`); `(B-Declare)` in
[formal/binding.md](formal/binding.md); guard
`../loft-suite/rules/binding/B-Declare/3668-a-second-declaration-of-a-live-name-is-refused.loft`.
**Catalogue:** `formal/binding.md` `(B-Declare)`.

## C220 — What a call puts a closure in does not outlive the closure it calls

**Decision.** `fn held(f: fn() -> integer) -> H { H { h: fn() -> integer { f() } } }` answers a struct
whose closure calls `f`, and `f` stays its caller's.  So in `if c { f = made(5); o = held(f); }`, with
`o` from outside the block, the call is refused: `f` is released at the block's end.  The same goes for a
struct or a closure given by `&`, and for a closure made in the call's own line.  The cure the refusal
names is to bind `f` first beside `o`, ahead of the block, or, in a function that answers the struct, to
take the closure as a parameter.
**Why.** The kept closure read a released store: a crash or a wrong answer with no message.  Letting
the struct take `f` over would release a closure its caller still names.
**What it costs.** Programs whose run takes only the safe paths were right and are refused with the rest:
a store behind a condition that is false.  Where the one path there is
puts the closure away, every program probed read a released store.
**The second form.** A function that may give its `&` parameter the closure it is handed, on some paths
only (`fn cput(l: &fn() -> integer, f: fn() -> integer, c: boolean) { if c { l = f; } }`), is refused where it is
called.  After `cput(a, f, c)` that closure has one owner or two, and the text at the call does not say
which.  The way out is the choice at the call, `if c { a = f; }`, or a function that answers the closure.
A call that never gives it was right, and is refused with the rest.
**Revisit when.** A closure is a value with a copy of its own (@PLN239 P5).
Decided by the owner (loft#3402).
**Holds at:** `@C220` — `src/scopes/outlived_closures.rs` (`refusals`); `(L-CapOwn)` in
[formal/closures.md](formal/closures.md); switch `LOFT_NO_OUTLIVED_CLOSURE_REFUSAL=1`; guard
`loft-suite/rules/closures/L-CapOwn/3402-a-struct-that-outlives-the-closure-it-calls-refused.loft`, and
`3402c-a-closure-given-to-a-link-on-some-paths-refused.loft` beside it for the second form.
**Catalogue:** `formal/closures.md` `(L-CapOwn)`.

## C219 — A function answers a closure it was given or one it makes, never either

**Decision.** `fn either(c: boolean, f: fn() -> integer) -> fn() -> integer { if c { f } else { made(9) } }`
is refused at its definition; the refusal names both exits by their lines.  A function that always hands
back the closure it was given (`fn back(f: …) -> … { f }`) is fine called by its name, and cannot be
used as a value; a lambda answers neither a closure it captured nor one it was given.  The cure is one
for all three: a closure that calls the given one, `fn() -> integer { f() }`.
The same holds for two names of one function that hold on to the given closure or to one a loop makes,
while the loop gives them the next (`e = n; n = made(i)` after `n = f`): the function is refused, and one
name alone is fine.
**Why.** The caller releases a closure the function made and leaves one it was given to its owner.  Where
the answer is one or the other by the run, nothing in the text says which, and the compiler leaked
the made one, released the given one twice, or read it after its release.  A flag carried with the
closure is a run-time lifetime mechanism, and a copy of the given closure would not see what it writes.
**What it costs.** Programs whose answer was called and dropped at once were right in part and are
refused with the rest.  The libraries, the games and the compiler's own sources hold none.
**Revisit when.** A closure is a value with a copy of its own (@PLN239 P5).
Decided 2026-12-28 (owner, loft#3031).
**Holds at:** `@C219` — `src/parser/given_answers.rs` (`check_given_answers`); `(L-CapOwn)` in
[formal/closures.md](formal/closures.md); switch `LOFT_NO_GIVEN_ANSWER_REFUSAL=1`; guard
`loft-suite/rules/closures/L-CapOwn/3031-a-function-answers-a-given-closure-or-its-own-refused.loft`
and `3374c-two-names-that-hand-closures-on-in-a-loop-beside-the-callers-are-refused.loft` beside it.
**Catalogue:** `formal/closures.md` `(L-CapOwn)`.

## C218 — A closure over a closure has one name, and so has the closure it calls

**Decision.** After `sent = fn() { price() + 2 }`, `price` is not given another closure, and
`sent` is not given one either.  The refusal names the other closure and the cure: a name of its
own for the new one (`price2 = fn(…)`).  A name bound again BEFORE a closure captures it, and a
name whose closure calls no other closure, are free.
**Why.** `sent` goes on calling the closure `price` held when `sent` was made, and a reader of
`price = fn(…)` two lines later expects `sent` to charge the new price: the line reads wrong
(@C215).  It is also the shape in which who releases the first closure was a fact of the run.  Of
1120 generated programs that rebind such a name, the 952 refused ones held every double release and
wrong answer, and the 168 that remain are right.  What a captured name may hold when it is bound
once is @C217.
**What it costs.** Programs that were right are refused with the rest, also where the two binds lie
in blocks that never run together.  The libraries, the games and the compiler's own sources hold
none.
**Revisit when.** A program has no plain way to give the second closure a name of its own.
Decided 2026-12-27 (owner, loft#3075).
**Holds at:** `@C218` — `src/scopes/kept_closure.rs` (`rebound_closure_refusals`); `(L-CapOnce)` in
[formal/closures.md](formal/closures.md); switch `LOFT_NO_REBOUND_CLOSURE_REFUSAL=1`; guard
`loft-suite/rules/closures/L-CapOnce/a-name-in-a-chain-of-closures-is-bound-once-refused.loft`.
**Catalogue:** `formal/closures.md` `(L-CapOnce)` · narrows `(L-CapKeep)`.

## C217 — A captured name holds the closure of one owner

**Decision.** A closure does not capture a name that may hold another name's closure
(`price = if member { off } else { add }`), nor one that holds a closure written in the function on
one run and one a call answered on another.  The refusal names the capture, the line that gives the
name its closure, and the cure: a name for each closure, and the choice inside the closure that
calls them (`twice = fn(x) { if member { off(x) * 2 } else { add(x) * 2 } }`).  Nor is a closure that
another closure captured an arm of a choice (`s2 = if p { nine } else { s1 }`): the cure is the choice inside a
closure, or a `return` for each.
**Why.** Who releases the closure such a name holds is a fact of the run, so the compiler guessed:
in a function that returns in two places the closure was released twice, left in memory, or read
after its release.  With a name for each, the owner is read off the text, and so is what the closure
calls.
**What it costs.** Programs that return in one place were right and are refused with the rest.  The
libraries, the games and the compiler's own sources hold none.
**Revisit when.** A closure is a value with a copy of its own (@PLN239 P5).
Decided 2026-12-27 (owner, loft#3224); the arm of a choice 2026-12-28 (owner, loft#3274).
**Holds at:** `@C217` — `src/scopes/kept_closure.rs` (`Body::unowned`, `Body::chosen_after_capture`);
`(L-CapName)` in [formal/closures.md](formal/closures.md); switches `LOFT_NO_MIXED_CLOSURE_REFUSAL=1`,
`LOFT_NO_CHOSEN_CAPTURE_REFUSAL=1`; guards
`loft-suite/rules/closures/L-CapName/3224-a-captured-name-holds-the-closure-of-one-owner-refused.loft`,
`loft-suite/rules/closures/L-CapName/3274-a-captured-closure-is-no-arm-of-a-choice-refused.loft`.
**Catalogue:** `formal/closures.md` `(L-CapName)` · narrows `(L-CapOne)`.

## C213 — A loop has no `else` arm; a search that can miss is a function answering `T?`

**Decision.** A `for` and a `while` take no `else` arm.  `else` after a loop is refused, by the
rule for a statement that writes no place (`formal/heap.md` `(H-Write-Else)`, @C130).  What the
arm is used for is written with what loft has:

- a search that can miss is a function answering `T?`, read through `??` where it is called;
- a test for "nothing matched" is a function whose last value is the answer;
- a retry that gives up is a flag the loop sets.

**Why.** The arm would add a rule to learn and nothing a program cannot already say, and a
reader could not tell what it does from the text:

- The word is read two ways: Python runs the arm when no `break` happened, the Jinja and Twig
  template languages when there was no item.  Neither follows from `else`.
- `else` after a statement means "the write did not take" (@C130).  A loop's arm would give
  that position a second meaning.
- loft's own breaks would each need a rule: whether `x#break` out of an inner loop skips that
  loop's arm, and whether a `c#break` in a function the loop calls counts as a break.
- A missed search answered by a function is a value the caller can pass on; an `else` arm is
  not.
- The shape is rare: 23 of the 15,418 loops in this repository's loft sources set a flag,
  break, and test `if !flag`.

**Revisit when.** Consumers' code shows flag loops that a function answering `T?` cannot
replace, with `any(v, test)` and `all(v, test)` in the standard library and a first-match
routine over any cursor in the `iter` library.  Decided 2026-12-23 (owner, on the measurements in the record) —
[record](DESIGN_DECISIONS-history.md#c213--a-loop-has-no-else-arm-a-search-that-can-miss-is-a-function-answering-t).
**Holds at:** `@C213` — `src/parser/store_else.rs` (the refusal); guard
`c213_a_loop_takes_no_else_arm` in `tests/parse_errors.rs`.
**Catalogue:** `formal/heap.md` `(H-Write-Else)` · [bars/PYTHON_BAR.md](bars/PYTHON_BAR.md) E1.

## C212 — `map` and `filter` give back the kind they were given

**Decision.** One name each, and the receiver decides what it answers:

- over a vector or a keyed collection, `map` and `filter` answer a fresh vector;
- over a cursor (`iterator<T>`: a generator, `x as iterator<T>`), they answer a cursor: `f`
  runs for an item when a step takes it, and never for an item no step reaches;
- a vector slice (`v[1..3]`) is a vector here.

A programmer predicts a call with one sentence: *a vector in, a vector out; a cursor in, a
cursor out*.  The receiver's kind is in its declaration, so nothing is inferred from how the
result is used.

**Why.** A second pair of names (`lazy_map`, `lazy_filter`) makes the programmer pick an
implementation, and the wrong pick is silent: the eager form over an endless cursor never
returns, the lazy form over a vector gives a value that cannot be indexed.  Picking by the
CONSUMER (a `break` after the call, a `len` of the result) is refused: the same call would
change meaning when a line below it changes.  The receiver's kind is already what `for`,
`len` and indexing go by.

**What it costs.** A program that mapped or filtered a cursor and then used the answer as a
vector changes: `len` and an index are refused at compile time, and a format prints
`iterator` where it printed the items.  A program's own `map` or `filter` on `iterator<T>` is
refused, as any redefinition of a standard-library method is.

**One evaluation, whatever the chain is over.**  `map(filter(v, p), f)` over a vector runs
item by item, as it does over a cursor (`p` of the first item, `f` of it, then the second),
stops where its loop stops, and builds its vector where the result is stored: a bind, an
argument, a field.  A `for`, a comprehension or a `reduce` over the chain builds nothing.  A
stage a program stores (`s = filter(v, p);`) completes there, which the statement shows; so
does one walked in reverse (`rev(…)`) or in a format loop.  The vector form is the cursor
form collected (`[for y in map(v as iterator<T>, f) { y }]`): there is one implementation.

**A combinator never changes its source.**  The callback is handed what a cursor yields, so
a write through its parameter cannot reach the collection.  A callback named at the call (a
function or a lambda) that makes one is refused, naming the parameter; the cure is a copy
(`c = r; c.n = 9; c`) or a `for` loop.  A callback held in a variable is not read: its write
is to its own copy.

**What the one evaluation costs.**  Four things a program could rely on changed (recorded as
`freeze:broken`): the order of the calls in a chain whose functions both have a visible
effect; a callback that wrote its record parameter to change the source (now refused); a
`for` directly over a chain is a cursor walk, so `x#index`, `x#last` and `x#remove` are
refused there (`x#count` numbers the items); and such a loop follows an append to the
collection it walks, where the vector built first had the old length.

**Revisit when.** A consumer's code needs the whole vector of a cursor often enough that
`[for x in cur.map(f) { x }]` is a burden.  Decided 2026-12-23 (owner) —
[record](DESIGN_DECISIONS-history.md#c212--map-and-filter-give-back-the-kind-they-were-given).
**Holds at:** `@C212` — `src/parser/call_forms.rs` (`dispatch_call`: a cursor receiver leaves the
vector lowering; a fold takes a chain's cursor), `src/parser/collections.rs` (`stage_cursor`,
`collect_stage`, `walk_chain_cursor`, `report_chain_callback_writes`), `src/parser/fields.rs`
(`slice_receiver_method`: a slice receiver is a vector, so its `map` is the vector's),
`default/05_coroutine.loft` (the generators and the vector forms over them); guards
`c212_filter_over_a_cursor_runs_its_test_per_item_taken`, `c212_map_over_a_cursor_is_a_cursor`,
`c212_a_vector_keeps_its_vector`, `c212_a_chain_over_a_vector_is_one_walk` and
`c212_a_combinator_never_changes_its_source` in `tests/coroutine_matrix.rs`, and the four
refusals after `a_map_callback_that_writes_its_parameter_is_refused` in `tests/parse_errors.rs`.
**Catalogue:** `formal/iteration.md` `(I-Map)`, `(I-Filter)` · [STDLIB.md](STDLIB.md).

