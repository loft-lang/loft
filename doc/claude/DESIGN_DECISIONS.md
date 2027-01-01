<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Closed-by-Decision Register

Questions evaluated and decided, so they do not come back every session: before proposing one as a
feature, fix or plan item, read its entry — if nothing material has changed, it stands.  An entry
states the decision, its reason and what would reopen it; its **record** link opens the question,
trade-offs and evidence in [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md).
[SUBJECTS.md](SUBJECTS.md) groups the entries by axis;
[DESIGN_DECISIONS_RULES.md](DESIGN_DECISIONS_RULES.md#using-the-register) says how an entry is read,
added and held by a guard.

Every entry, by the subject it decides.  Ids are one flat sequence across the subject files;
`./scripts/idx next-decision` names the next free one.  What each entry still owes — an uncited site,
a guard that does not exercise it — is its line in
[DESIGN_DECISIONS_WORKLIST.tsv](DESIGN_DECISIONS_WORKLIST.tsv) (`make decisions`; a new entry gets its line
from `python3 scripts/decisions.py sync`, then is classified).  `./scripts/idx decisions` shows
which entries nothing verifies, `./scripts/idx decision:C<n>` shows one.

## Values, null and arithmetic — [DESIGN_DECISIONS_VALUES.md](DESIGN_DECISIONS_VALUES.md)

- [C54.D](DESIGN_DECISIONS_VALUES.md#c54d--rust-style-numeric-literal-suffixes) — Rust-style numeric literal suffixes
- [C64](DESIGN_DECISIONS_VALUES.md#c64--tuple-struct-ref-elements-use-move-semantics-not-copy--null) — Tuple struct-ref elements use MOVE semantics (not copy + null)
- [C65](DESIGN_DECISIONS_VALUES.md#c65--tuple-structure-value-element-type-folded-into-reference-e5--e6) — Tuple "structure value" element type folded into reference (E5 = E6)
- [C69](DESIGN_DECISIONS_VALUES.md#c69--only-a-value-whose-type-has-a--becomes-a-boolean-by-itself) — only a value whose type has a `?` becomes a `boolean` by itself
- [C73](DESIGN_DECISIONS_VALUES.md#c73--boolean-is-three-state-false--true--null--is-raw-truthiness-coerces) — `boolean` is three-state (false / true / null); `==` is raw, truthiness coerces
- [C85](DESIGN_DECISIONS_VALUES.md#c85--overflow-arithmetic-types-non-null-the-game-keeps-running-dont-force-integer-on-every--) — Overflow arithmetic types NON-null; the game keeps running (don't force `integer?` on every `*`/`+`/`-`)
- [C90](DESIGN_DECISIONS_VALUES.md#c90--each-nullable-scalar-reserves-one-bit-pattern-for-null-the-in-band-sentinel-residual-accepted-frozen) — Each nullable scalar reserves ONE bit-pattern for null (the in-band sentinel residual; accepted, frozen)
- [C91](DESIGN_DECISIONS_VALUES.md#c91---compares-content-for-every-type-cycles-included-a--b-asks-identity) — `==` compares content for every type, cycles included; `&a == &b` asks identity
- [C94](DESIGN_DECISIONS_VALUES.md#c94--integer--truncates-toward-zero-and--takes-the-dividends-sign-floor_mod-is-the-wrap-around-helper) — Integer `/` truncates toward zero and `%` takes the dividend's sign; `floor_mod` is the wrap-around helper
- [C103](DESIGN_DECISIONS_VALUES.md#c103--int--str--bool-are-suggested-never-legal-no-cross-language-type-aliases) — `int` / `str` / `bool` are suggested, never legal (no cross-language type aliases)
- [C119](DESIGN_DECISIONS_VALUES.md#c119--a-tuple-type-is-never-nullable-a-tuple-that-arrives-absent-is-a-present-tuple-of-null-members) — a tuple type is never nullable; a tuple that arrives absent is a present tuple of null members
- [C120](DESIGN_DECISIONS_VALUES.md#c120--integer-arithmetic-on-native-stays-sentinel-aware-after-a-fault-the-non-null-proof-does-not-close-over----) — Integer arithmetic on native stays sentinel-aware after a fault; the non-null proof does not close over `+`, `-`, `*`
- [C127](DESIGN_DECISIONS_VALUES.md#c127--a-narrow-type-without--has-no-null-an-unfitting-value-takes-the-types-default-and-says-so) — A narrow type without `?` has no null: an unfitting value takes the type's DEFAULT, and says so
- [C129](DESIGN_DECISIONS_VALUES.md#c129--no-opt-in-to-the-processors-arithmetic-no-machine-dependent-scope-or-type) — No opt-in to the processor's arithmetic (no machine-dependent scope or type)
- [C139](DESIGN_DECISIONS_VALUES.md#c139--a-tuple-is-a-record-foreign-data-is-value-const-and-never-presented-as-writable) — A tuple IS a record; foreign data is value-const and never presented as writable
- [C143](DESIGN_DECISIONS_VALUES.md#c143--a-rendered-record-shows-its-null-fields) — A rendered record shows its null fields
- [C177](DESIGN_DECISIONS_VALUES.md#c177--text-is-for-a-reader-or-for-a-reader-back-display-and-data-are-two-renderings) — Text is for a reader or for a reader-back: display (a type's own `to_text` at every depth) and data (`:j`, built-in, reads back)
- [C156](DESIGN_DECISIONS_VALUES.md#c156--every-float-text-conversion-rounds-correctly-an-exact-tie-to-the-even-digit) — Every float-text conversion rounds correctly, an exact tie to the even digit
- [C159](DESIGN_DECISIONS_VALUES.md#c159--a-field-that-would-contain-its-host-is-laid-out-out-of-line-with-an-inline-fields-values) — A field that would contain its host is laid out out of line, with an inline field's values
- [C160](DESIGN_DECISIONS_VALUES.md#c160--e-discharges-a-τ-with-no-default-the-value-or-a-halt-that-names-it) — `e!` discharges a `τ?` with no default: the value, or a halt that names it
- [C171](DESIGN_DECISIONS_VALUES.md#c171--a-null-text-is-an-identity-never-a-content) — A null text is an identity, never a content
- [C198](DESIGN_DECISIONS_VALUES.md#c198--a-value-struct-parameter-is-the-arguments-value--is-the-link) — A value-struct parameter is the argument's value; `&` is the link

## Binding, ownership and closures — [DESIGN_DECISIONS_OWNERSHIP.md](DESIGN_DECISIONS_OWNERSHIP.md)

- [C38](DESIGN_DECISIONS_OWNERSHIP.md#c38--closure-capture-is-copy-at-definition) — Closure capture is copy-at-definition
- [C74](DESIGN_DECISIONS_OWNERSHIP.md#c74--a-mutated-scalar-may-be-captured-by-only-one-closure) — A mutated scalar may be captured by only ONE closure
- [C75](DESIGN_DECISIONS_OWNERSHIP.md#c75--a-closure-carrying-struct-owns-what-its-closures-adopted) — A closure-carrying struct owns what its closures adopted
- [C77](DESIGN_DECISIONS_OWNERSHIP.md#c77--binding-ownership-heap-aliases-by-default--binds-a-live-reference) — Binding ownership: heap aliases by default; `&` binds a live reference
- [C79](DESIGN_DECISIONS_OWNERSHIP.md#c79--ownership-is-internal-no-user-facing-borrow-checker) — Ownership is internal; no user-facing borrow checker
- [C83](DESIGN_DECISIONS_OWNERSHIP.md#c83--the-internal-representation-follows-the-user-visible-contract-never-widen-storage-for-implementation-convenience) — The internal representation follows the user-visible contract; never widen storage for implementation convenience
- [C86](DESIGN_DECISIONS_OWNERSHIP.md#c86--whole-value-heap-binds-copy-aliasing-is-a-last-use-elision-the-rustc-rule) — Whole-value heap binds COPY; aliasing is a last-use ELISION (the rustc rule)
- [C88](DESIGN_DECISIONS_OWNERSHIP.md#c88--the-scope-exit-free-gate-stays-dep-derived-simplify-it-if-ever-by-promoting-pln94s-ownership-oracle-to-authority-not-by-pln79s-drop-the-gate-half--rely-on-idempotent-free-pln79-closed) — the scope-exit free gate stays dep-derived; simplify it (if ever) by promoting @PLN94's ownership oracle to authority, NOT by @PLN79's "drop the gate half + rely on idempotent free" (@PLN79 closed)
- [C111](DESIGN_DECISIONS_OWNERSHIP.md#c111--a-drop-cascade-reaches-a-containers-death-not-an-elements-removal) — a drop cascade reaches a container's death, not an element's removal
- [C115](DESIGN_DECISIONS_OWNERSHIP.md#c115--a-closure-cannot-write-through-a-captured--scalar-parameter-and-cannot-rebind-a-captured-heap-parameter) — a closure cannot write through a captured `&` scalar parameter, and cannot rebind a captured heap parameter
- [C116](DESIGN_DECISIONS_OWNERSHIP.md#c116--a-collection-element-holds-a-plain-fn-ref-never-a-capturing-closure) — a collection element holds a plain fn-ref, never a capturing closure
- [C121](DESIGN_DECISIONS_OWNERSHIP.md#c121--a-copy-of-a-droppable-takes-its-own-lease-or-is-refused-the-release-no-longer-moves-with-a-copy) — a copy of a droppable takes its own lease or is refused; the release no longer moves with a copy
- [C124](DESIGN_DECISIONS_OWNERSHIP.md#c124--a-const-value-reaches-only-a-const-parameter-semantics-is-judged-by-the-line-optimisation-by-the-proof) — a `const` value reaches only a `const` parameter; semantics is judged by the line, optimisation by the proof
- [C125](DESIGN_DECISIONS_OWNERSHIP.md#c125--the-store-model-stays-simple-performance-work-removes-objects-it-does-not-add-a-second-kind-of-object) — The store model stays simple: performance work removes objects, it does not add a second kind of object
- [C128](DESIGN_DECISIONS_OWNERSHIP.md#c128--a-yielded-lambda-owns-copies-of-what-it-captures) — a yielded lambda owns copies of what it captures
- [C137](DESIGN_DECISIONS_OWNERSHIP.md#c137--a-claim-promises-no-value-a-slot-is-read-only-after-it-is-written) — A claim promises no value; a slot is read only after it is written
- [C141](DESIGN_DECISIONS_OWNERSHIP.md#c141--a-decoded-text-or-byte-string-may-be-a-view-into-the-bytes-it-was-decoded-from) — A decoded text or byte string may be a view into the bytes it was decoded from
- [C145](DESIGN_DECISIONS_OWNERSHIP.md#c145--no-back-references-inside-a-store-what-a-reference-points-at-never-moves-under-it) — No back references inside a store: what a reference points at never moves under it
- [C150](DESIGN_DECISIONS_OWNERSHIP.md#c150--a-collections-size-reports-its-representation-which-the-compiler-may-size) — A collection's size() reports its representation, which the compiler may size
- [C154](DESIGN_DECISIONS_OWNERSHIP.md#c154--store-memory-is-not-filled-only-a-store-whose-bytes-leave-the-process-is-written-whole) — Store memory is not filled; only a store whose bytes leave the process is written whole
- [C181](DESIGN_DECISIONS_OWNERSHIP.md#c181--a-bind-copies-the-compiler-removes-the-copy-where-it-cannot-be-observed--is-the-link) — A bind copies; the compiler removes the copy where it cannot be observed; `&` is the link
- [C182](DESIGN_DECISIONS_OWNERSHIP.md#c182--the--of-a-writable-place-return-is-what-the-place-holds-every-place-of-a-τ-is-written-alike) — The `?` of a writable place return is what the place holds; every place of a `τ?` is written alike
- [C183](DESIGN_DECISIONS_OWNERSHIP.md#c183--a-linked-local-of-a-recursive-type-lives-in-a-head-node) — A linked local of a recursive type lives in a head node
- [C184](DESIGN_DECISIONS_OWNERSHIP.md#c184--two--arguments-one-inside-the-other-are-refused-where-the-callee-writes-the-outer-whole) — Two `&` arguments, one inside the other, are refused where the callee writes the outer whole
- [C185](DESIGN_DECISIONS_OWNERSHIP.md#c185--a-write-through-a--parameter-lands-when-the-callee-makes-it) — A write through a `&` parameter lands when the callee makes it
- [C186](DESIGN_DECISIONS_OWNERSHIP.md#c186--a-link-to-an-element-of-a-keyed-collection-names-a-place-under-its-key) — A link to an element of a keyed collection names a place under its key
- [C187](DESIGN_DECISIONS_OWNERSHIP.md#c187--a-call-through-a-function-value-answers-as-the-call-it-makes) — A call through a function value answers as the call it makes
- [C188](DESIGN_DECISIONS_OWNERSHIP.md#c188--a-plain-parameter-handed-to-a-callee-that-writes-it-whole-is-rebound-at-the-hand-off) — A plain parameter handed to a callee that writes it whole is rebound at the hand-off
- [C189](DESIGN_DECISIONS_OWNERSHIP.md#c189--a-growth-moves-its-containers-elements-not-what-they-hold) — A growth moves its container's elements, not what they hold
- [C190](DESIGN_DECISIONS_OWNERSHIP.md#c190--a-removal-proved-after-the-walks-current-element-leaves-its-loop-variable-a-view) — A removal proved after the walk's current element leaves its loop variable a view
- [C191](DESIGN_DECISIONS_OWNERSHIP.md#c191--a-link-to-an-element-follows-it-across-an-append-in-its-frame) — A link to an element follows it across an append in its frame
- [C192](DESIGN_DECISIONS_OWNERSHIP.md#c192--on-a-list-a-removal-through-a-link-is-the-word-remove) — On a list, a removal through a link is the word `#remove`
- [C193](DESIGN_DECISIONS_OWNERSHIP.md#c193--an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal) — An element handed with its container follows it across the callee's growth or removal
- [C194](DESIGN_DECISIONS_OWNERSHIP.md#c194--a-name-that-views-a-place-is-not-assigned-only--writes-its-place) — A name that views a place is not assigned; only `&` writes its place

## Syntax, names and calls — [DESIGN_DECISIONS_SYNTAX.md](DESIGN_DECISIONS_SYNTAX.md)
- [C132](DESIGN_DECISIONS_SYNTAX.md#c132--operators-are-defined-by-the-stdlib-only-a-user-fn-op-is-an-ordinary-function) — operators are defined by the stdlib only; a user `fn Op…` is an ordinary function
- [C134](DESIGN_DECISIONS_SYNTAX.md#c134---is-always-structural-no-type-defines-its-own) — `==` is always structural; no type defines its own
- [C176](DESIGN_DECISIONS_SYNTAX.md#c176--an-operator-definition-is-reached-only-through-its-form) — an `operator` definition is reached only through its form; `a <=> b` is `compare`'s
- [C199](DESIGN_DECISIONS_SYNTAX.md#c199--a-deviation-from-the-coding-standard-is-a--marker-with-its-reason-read-by-the-compiler) — A deviation from the coding standard is a `#` marker with its reason, read by the compiler
- [C201](DESIGN_DECISIONS_SYNTAX.md#c201--a-calls-result-nobody-reads-is-a-warning-_--f-drops-it-on-purpose) — A call's result nobody reads is a warning; `_ = f()` drops it on purpose
- [C203](DESIGN_DECISIONS_SYNTAX.md#c203--a-loop-that-cannot-be-proved-to-end-says-so-with-a-checked-measure-a-counted-one-says-nothing) — A loop that cannot be proved to end says so with a checked measure; a counted one says nothing
- [C204](DESIGN_DECISIONS_SYNTAX.md#c204--a-plain-enum-is-ordered-by-its-declaration-and-by-nothing-else) — A plain enum is ordered by its declaration, and by nothing else
- [C205](DESIGN_DECISIONS_SYNTAX.md#c205--an-operator-that-answers-a-value-holds-its-operands-read-only) — An operator that answers a value holds its operands read-only
- [C206](DESIGN_DECISIONS_SYNTAX.md#c206--a-number-on-the-left-of-an-operator-is-written-by-the-type-on-its-right) — A number on the left of an operator is written by the type on its right
- [C209](DESIGN_DECISIONS_SYNTAX.md#c209--a-qualifier-names-only-a-library-its-file-reaches-through-its-uses) — A qualifier names only a library its file reaches through its `use`s
- [C215](DESIGN_DECISIONS_SYNTAX.md#c215--a-construction-whose-result-a-reader-would-guess-wrong-is-refused-with-a-plain-way-out) — A construction whose result a reader would guess wrong is refused, with a plain way out
- [C221](DESIGN_DECISIONS_SYNTAX.md#c221--a-name-that-still-exists-is-not-declared-again) — A name that still exists is not declared again
- [C220](DESIGN_DECISIONS_SYNTAX.md#c220--what-a-call-puts-a-closure-in-does-not-outlive-the-closure-it-calls) — What a call puts a closure in does not outlive the closure it calls
- [C219](DESIGN_DECISIONS_SYNTAX.md#c219--a-function-answers-a-closure-it-was-given-or-one-it-makes-never-either) — A function answers a closure it was given or one it makes, never either
- [C218](DESIGN_DECISIONS_SYNTAX.md#c218--a-closure-over-a-closure-has-one-name-and-so-has-the-closure-it-calls) — A closure over a closure has one name, and so has the closure it calls
- [C217](DESIGN_DECISIONS_SYNTAX.md#c217--a-captured-name-holds-the-closure-of-one-owner) — A captured name holds the closure of one owner
- [C213](DESIGN_DECISIONS_SYNTAX.md#c213--a-loop-has-no-else-arm-a-search-that-can-miss-is-a-function-answering-t) — A loop has no `else` arm; a search that can miss is a function answering `T?`
- [C212](DESIGN_DECISIONS_SYNTAX.md#c212--map-and-filter-give-back-the-kind-they-were-given) — `map` and `filter` give back the kind they were given
- [C207](DESIGN_DECISIONS_VALUES.md#c207--a-value-struct-that-is-released-is-also-copied) — A value struct that is released is also copied
- [C210](DESIGN_DECISIONS_VALUES.md#c210--an-absent-subject-matches-null-and-_-only-for-every-kind-of-subject) — An absent subject matches `null` and `_` only, for every kind of subject
- [C216](DESIGN_DECISIONS_VALUES.md#c216--a-stored-empty-value-becomes-the-default-once-its-field-lost-the-) — A stored empty value becomes the default once its field lost the `?`

- [C62](DESIGN_DECISIONS_SYNTAX.md#c62--no-type-annotations-in-x-shorthand-lambdas) — No type annotations in `|x|` shorthand lambdas
- [C63](DESIGN_DECISIONS_SYNTAX.md#c63--a-nested-fn-is-a-named-lambda-that-may-call-itself) — A nested `fn` is a named lambda that may call itself
- [C76](DESIGN_DECISIONS_SYNTAX.md#c76--selective-imports-group-with--not-rust-style--flat-comma-list-dropped) — Selective imports group with `()`, not Rust-style `{}`; flat comma list dropped
- [C81](DESIGN_DECISIONS_SYNTAX.md#c81---stays-one-token-disambiguated-by-position-bitwise-and-vs-reference) — `&` stays one token, disambiguated by position (bitwise-and vs reference)
- [C82](DESIGN_DECISIONS_SYNTAX.md#c82--lofts-surface-is-deliberately-not-context-free) — loft's surface is deliberately not context-free
- [C89](DESIGN_DECISIONS_SYNTAX.md#c89--no-tuple-style-enum-variants-a-matcher-reads-like-grammar-and-is-never-forced) — No tuple-style enum variants; a matcher reads like grammar and is never forced
- [C92](DESIGN_DECISIONS_SYNTAX.md#c92--compound-assignment-evaluates-its-place-expression-exactly-once) — Compound assignment evaluates its place expression exactly once
- [C95](DESIGN_DECISIONS_SYNTAX.md#c95--a-definition-a-same-named-method-would-silently-shadow-is-a-compile-error-no-silent-redefinition) — A definition a same-named method would silently shadow is a compile error (no silent redefinition)
- [C97](DESIGN_DECISIONS_SYNTAX.md#c97--a-librarys-public-symbols-live-under-its-module-not-the-global-namespace-so-the-stdlib-can-grow-without-breaking-a-shipped-lib) — A library's public symbols live under its module, not the global namespace (so the stdlib can grow without breaking a shipped lib)
- [C98](DESIGN_DECISIONS_SYNTAX.md#c98--use-lib-binds-only-the-lib-namespace-unqualified-access-is-an-explicit-use-lib--use-lib-where-the-imported-name-wins) — `use lib;` binds only the `lib` namespace; unqualified access is an EXPLICIT `use lib::*` / `use lib::(…)`, where the imported name wins
- [C100](DESIGN_DECISIONS_SYNTAX.md#c100--print-stays-text-only-no-bare-printvalue-or-variadic-print) — `print` stays text-only (no bare `print(value)` or variadic `print`)
- [C101](DESIGN_DECISIONS_SYNTAX.md#c101--stdcore-are-reserved-package-names-stdname-is-the-stdlibs-qualified-form-the-shadow-escape-hatch) — `std`/`core` are reserved package names; `std::name` is the stdlib's qualified form (the shadow escape hatch)
- [C110](DESIGN_DECISIONS_SYNTAX.md#c110--a-generics-type-variable-stays-in-the-first-parameter-and-a-keyed-collection-stays-a-record-set) — a generic's type variable stays in the FIRST parameter, and a keyed collection stays a record set
- [C112](DESIGN_DECISIONS_SYNTAX.md#c112--a-binding-position-mints-a-local-whatever-else-carries-that-name-the-function-stays-reachable-as-a-call) — a binding position mints a local whatever else carries that name; the function stays reachable as a call
- [C123](DESIGN_DECISIONS_SYNTAX.md#c123--one-name-has-one-body-per-receiver-type-both-is-how-a-function-takes-both-spellings) — one name has one body per receiver type; `both` is how a function takes both spellings
- [C126](DESIGN_DECISIONS_SYNTAX.md#c126--a-generics-type-variables-are-unrestricted-a-keyed-collection-stays-a-record-set) — a generic's type variables are unrestricted; a keyed collection stays a record set
- [C140](DESIGN_DECISIONS_SYNTAX.md#c140--private-by-default-pub-is-consent-fields-literals-and-variants) — private by default, `pub` is consent: fields, literals and variants
- [C149](DESIGN_DECISIONS_SYNTAX.md#c149--one-structural-limit-300-for-every-count-a-program-has--a-functions-variables-included) — one structural limit, 300, for every count a program has — a function's variables included
- [C157](DESIGN_DECISIONS_SYNTAX.md#c157--a-name-is-refused-only-when-two-definitions-own-it-and-nothing-in-its-context-picks-one) — a name is refused only when two definitions own it and nothing in its context picks one
- [C161](DESIGN_DECISIONS_SYNTAX.md#c161--a-capture-of-a-pattern-group-binds-the-sub-slice-the-group-matched) — a capture of a pattern group binds the sub-slice the group matched
- [C162](DESIGN_DECISIONS_SYNTAX.md#c162--a-guard-on-a-multi-pattern-arm-is-asked-of-each-listed-pattern-that-matches) — a guard on a multi-pattern arm is asked of each listed pattern that matches
- [C163](DESIGN_DECISIONS_SYNTAX.md#c163--a-null-written-into-a-dense-slot-is-the-slot-types-default) — a null written into a dense slot is the slot type's default
- [C168](DESIGN_DECISIONS_SYNTAX.md#c168--where-an-item-is-declared-changes-nothing-a-program-can-observe-its-internal-numbers-may-differ) — where an item is declared changes nothing a program can observe; its internal numbers may differ
- [C174](DESIGN_DECISIONS_SYNTAX.md#c174--no-syntax-or-ast-macros-compile-time-metaprogramming-uses-types-reflection-and-generics) — no syntax or AST macros; compile-time metaprogramming uses types, reflection and generics
- [C175](DESIGN_DECISIONS_SYNTAX.md#c175--interfaces-have-no-runtime-vtable-representation-compile-time-generics-may-grow-onto-existing-structures) — interfaces have no runtime vtable representation; compile-time generics may grow onto existing structures

## Collections — [DESIGN_DECISIONS_COLLECTIONS.md](DESIGN_DECISIONS_COLLECTIONS.md)

- [C68](DESIGN_DECISIONS_COLLECTIONS.md#c68--keyed-collections-dedup-on-insert--and-collkeyvalue) — Keyed collections dedup on insert (`+=` AND `coll[key]=value`)
- [C99](DESIGN_DECISIONS_COLLECTIONS.md#c99--a-keyed-collections-subscript-is-uniformly-key-addressed-lookup--range--removal-never-positional) — A keyed collection's subscript is uniformly KEY-addressed (lookup / range / removal), never positional
- [C104](DESIGN_DECISIONS_COLLECTIONS.md#c104--a-slice-on-a-lazily-bound-collection-never-fetches-a-range-is-an-explicit-call) — a slice on a lazily-bound collection never fetches; a range is an explicit call
- [C105](DESIGN_DECISIONS_COLLECTIONS.md#c105--a-hash-that-owns-its-entries-keeps-them-in-its-bucket-table-a-shared-one-keeps-tagged-slots) — a hash that owns its entries keeps them in its bucket table; a shared one keeps tagged slots
- [C113](DESIGN_DECISIONS_COLLECTIONS.md#c113--two-index-collections-over-one-element-type-and-key-are-refused-not-made-to-work) — two `index` collections over one element type and key are refused, not made to work
- [C114](DESIGN_DECISIONS_COLLECTIONS.md#c114--a-keyed-collection-is-refused-as-a-vector-element-not-given-an-element-form) — a keyed collection is refused as a vector ELEMENT, not given an element form
- [C117](DESIGN_DECISIONS_COLLECTIONS.md#c117--a-linked-groups-members-must-share-one-element-layout-the-tag-aware-dense-read-is-declined) — a linked group's members must share one element LAYOUT; the tag-aware dense read is declined
- [C118](DESIGN_DECISIONS_COLLECTIONS.md#c118--an-append-to-an-absent-collection-instantiates-it-empty-and-fills-it-refusing-or-warning-is-declined) — an append to an ABSENT collection instantiates it empty and fills it; refusing or warning is declined
- [C146](DESIGN_DECISIONS_COLLECTIONS.md#c146--a-hash-tables-bucket-count-is-a-power-of-two) — A hash table's bucket count is a power of two
- [C147](DESIGN_DECISIONS_COLLECTIONS.md#c147--an-index-is-a-btree-of-key-parts-and-record-numbers-kept-apart-from-the-records) — An `index` is a B+tree of key parts and record numbers, kept apart from the records
- [C151](DESIGN_DECISIONS_COLLECTIONS.md#c151--a-hash-walks-in-key-order-a-walk-that-needs-no-order-says-unorderedh) — A hash walks in key order; a walk that needs no order says `unordered(h)`
- [C152](DESIGN_DECISIONS_COLLECTIONS.md#c152--a-data-structure-may-have-several-layouts-side-by-side-and-every-build-reads-and-writes-them-all) — A data structure may have several layouts side by side, and every build reads and writes them all
- [C195](DESIGN_DECISIONS_COLLECTIONS.md#c195--a-vector-walk-follows-its-moves-in-the-compiled-code-where-the-compiler-can-prove-the-form-the-walk-table-serves-the-rest) — A vector walk follows its moves in the compiled code where the compiler can prove the form; the walk table serves the rest

## Failure — [DESIGN_DECISIONS_FAILURE.md](DESIGN_DECISIONS_FAILURE.md)

- [C66](DESIGN_DECISIONS_FAILURE.md#c66--production-loft-programs-never-abort-on-user-attributable-edge-cases-development-may-halt) — Production loft programs never abort on user-attributable edge cases (development may halt)
- [C67](DESIGN_DECISIONS_FAILURE.md#c67--fail-at-startup-not-at-runtime-no-programmer-side-trycatch-for-internal-bugs) — Fail at startup, not at runtime (no programmer-side try/catch for internal bugs)
- [C80](DESIGN_DECISIONS_FAILURE.md#c80--the-spreadsheet-fault-model-nothing-stops-a-running-calculation) — The spreadsheet fault model: nothing stops a running calculation
- [C130](DESIGN_DECISIONS_FAILURE.md#c130--a-store-carries-its-own-failure-arm-else-after-the-assignment) — A store carries its own failure arm: else after the assignment
- [C131](DESIGN_DECISIONS_FAILURE.md#c131--a-cast-to-a-variant-answers-the-variant-a-provable-miss-is-refused-an-unproven-one-defaults-and-warns) — A cast to a variant answers the variant: a provable miss is refused, an unproven one defaults and warns
- [C148](DESIGN_DECISIONS_FAILURE.md#c148--a-parsed-value-carries-its-own-parse-errors-wherever-the-whole-value-goes) — A parsed value carries its own parse errors, wherever the whole value goes
- [C142](DESIGN_DECISIONS_FAILURE.md#c142--a-null-inside-a--hole-renders-plain-null-never-the-reason-it-is-null) — A null inside a `{…}` hole renders plain `null`, never the reason it is null
- [C155](DESIGN_DECISIONS_FAILURE.md#c155--a-tail-self-call-the-frame-cannot-jump-stays-a-call-with-a-warning-never-silently) — A tail self-call the frame cannot jump stays a call with a warning, never silently
- [C196](DESIGN_DECISIONS_FAILURE.md#c196--a-fault-that-abandons-a-call-releases-what-that-call-made-at-the-calls-end-teardown-not-a-decision-about-an-owner) — A fault that abandons a call releases what that call made, at the call's end: teardown, not a decision about an owner
- [C200](DESIGN_DECISIONS_FAILURE.md#c200--the-exit-code-names-the-phase-that-stopped-the-run-several-outcomes-give-the-most-severe) — The exit code names the phase that stopped the run; several outcomes give the most severe
- [C202](DESIGN_DECISIONS_FAILURE.md#c202--a-shipped-build-carries-no-assertion-what-it-skips-has-no-effect) — A shipped build carries no assertion; what it skips has no effect
- [C208](DESIGN_DECISIONS_FAILURE.md#c208--exitn-ends-the-program-at-the-call-what-was-written-is-out-no-program-code-runs-after-it) — `exit(n)` ends the program at the call: what was written is out, no program code runs after it

## Backends, execution and libraries — [DESIGN_DECISIONS_PLATFORM.md](DESIGN_DECISIONS_PLATFORM.md)

- [C3](DESIGN_DECISIONS_PLATFORM.md#c3--wasm-par-runs-sequentially) — WASM `par()` runs sequentially
- [C70](DESIGN_DECISIONS_PLATFORM.md#c70--no-per-library-ir-snapshot--cache) — No per-library IR snapshot / cache
- [C71](DESIGN_DECISIONS_PLATFORM.md#c71--native-libraries-compile-scripts-interpret--the-steady-state-execution-model) — Native libraries compile, scripts interpret — the steady-state execution model
- [C72](DESIGN_DECISIONS_PLATFORM.md#c72--repl-session-resume-does-not-persist-rng-generator-state) — REPL session resume does not persist RNG generator state
- [C78](DESIGN_DECISIONS_PLATFORM.md#c78--the-rust-engine--loft-library-boundary-mechanism-not-genre-and-no-black-boxes-above-the-engine) — The Rust-engine ↔ loft-library boundary: mechanism not genre, and no black boxes above the engine
- [C84](DESIGN_DECISIONS_PLATFORM.md#c84--server-ships-as-minimal-tcpws-primitives-not-a-fully-featured-http-framework) — `server` ships as minimal TCP/WS primitives, not a fully-featured HTTP framework
- [C87](DESIGN_DECISIONS_PLATFORM.md#c87--rust-template-path-is-kept-do-not-migrate-it-away-to-per-op-emitters-pln81-closed) — `#rust"..."` template path is KEPT; do NOT migrate it away to per-Op emitters (@PLN81 closed)
- [C135](DESIGN_DECISIONS_PLATFORM.md#c135--loft-has-no-unsafe-construct-representation-is-observable-only-at-a-native-boundary-or-a-file-backed-store) — loft has no unsafe construct; representation is observable only at a native boundary or a file-backed store
- [C136](DESIGN_DECISIONS_PLATFORM.md#c136--a-routine-over-3-its-rust-twin-is-a-defect-a-class-whose-median-is-over-3-is-a-systemic-one) — A routine over 3× its Rust twin is a defect; a class whose median is over 3× is a systemic one
- [C93](DESIGN_DECISIONS_PLATFORM.md#c93--a-par-workers-captured-parent-state-is-read-only-a-write-to-it-is-a-compile-error) — A `par` worker's captured parent state is read-only; a write to it is a compile error
- [C96](DESIGN_DECISIONS_PLATFORM.md#c96--library-shipping-is-keyed-on-trust-root-presence-a-key-present-machine-ships-autonomously-a-key-absent-one-defers) — Library shipping is keyed on trust-root presence: a key-present machine ships autonomously, a key-absent one defers
- [C102](DESIGN_DECISIONS_PLATFORM.md#c102--a-release-binary-says-nothing-when-it-falls-back-to-the-interpreter) — a release binary says nothing when it falls back to the interpreter
- [C106](DESIGN_DECISIONS_PLATFORM.md#c106--c-has-one-arity-ceiling-for-both-backends-and-it-was-raised-rather-than-lowered) — `#c` has ONE arity ceiling for both backends, and it was raised rather than lowered
- [C107](DESIGN_DECISIONS_PLATFORM.md#c107--the-c-signature-decides-whether-a-vector-carries-a-count-not-the-loft-type) — the C signature decides whether a `vector` carries a count, not the loft type
- [C108](DESIGN_DECISIONS_PLATFORM.md#c108--a-vectort-and-the-c-pointee-are-two-spellings-of-one-layout) — a `vector<T>` and the C pointee are two spellings of ONE layout
- [C109](DESIGN_DECISIONS_PLATFORM.md#c109--a-float-return-crosses-c-a-float-argument-still-does-not) — a float RETURN crosses `#c`; a float ARGUMENT still does not
- [C122](DESIGN_DECISIONS_PLATFORM.md#c122--the-contract-is-semantics-a-rewrite-is-free-wherever-its-conditions-are-validated-and-a-library-api-is-the-one-boundary) — The contract is semantics; a rewrite is free wherever its conditions are validated, and a library API is the one boundary
- [C133](DESIGN_DECISIONS_PLATFORM.md#c133--a-development-build-uses-the-startup-cache-loft_no_cache1-turns-it-off) — A development build uses the startup cache; `LOFT_NO_CACHE=1` turns it off
- [C138](DESIGN_DECISIONS_PLATFORM.md#c138--every-scalar-in-a-store-sits-on-its-natural-boundary-the-bytecode-stays-byte-packed) — Every scalar in a store sits on its natural boundary; the bytecode stays byte-packed
- [C144](DESIGN_DECISIONS_PLATFORM.md#c144--a-nullable-value-record-carries-a-presence-word-an-absent-one-holds-its-fields-nulls) — A nullable value record carries a presence word; an absent one holds its fields' nulls
- [C153](DESIGN_DECISIONS_PLATFORM.md#c153--what-the-interpreter-can-use-lives-in-opt-a-compiled-targets-decisions-in-lower-a-backend-only-spells) — What the interpreter can use lives in `opt`, a compiled target's decisions in `lower`; a backend only spells
- [C158](DESIGN_DECISIONS_PLATFORM.md#c158--a-library-declares-no-c-compile-or-link-flags-its-c-reaches-the-system-by-dlopen) — A library declares no C compile or link flags; its C reaches the system by `dlopen`
- [C164](DESIGN_DECISIONS_PLATFORM.md#c164--an-app-carries-the-files-its-program-names-by-one-rule-on-every-target) — An app carries the files its program names, by one rule on every target
- [C165](DESIGN_DECISIONS_PLATFORM.md#c165--a-shim-includes-a-declared-dependencys-header-by-the-dependencys-name) — A shim includes a declared dependency's header by the dependency's name
- [C166](DESIGN_DECISIONS_PLATFORM.md#c166--a-published-librarys-range-stays-in-the-api-line-of-its-floor) — A published library's range stays in the API line of its floor
- [C167](DESIGN_DECISIONS_PLATFORM.md#c167--a-security_critical-advisory-refuses-the-package-release-it-names) — A `security_critical` advisory refuses the package release it names
- [C169](DESIGN_DECISIONS_PLATFORM.md#c169--a-c-unit-carries-its-whole-runtime-no-build-compiles-the-runtime-apart) — A C unit carries its whole runtime; no build compiles the runtime apart
- [C170](DESIGN_DECISIONS_PLATFORM.md#c170--a-backend-stays-only-while-it-is-semantically-equal-to-the-others) — A backend stays only while it is semantically equal to the others
- [C172](DESIGN_DECISIONS_PLATFORM.md#c172--a-debug-session-answers-only-whoever-holds-its-runs-token) — A debug session answers only whoever holds its run's token
- [C173](DESIGN_DECISIONS_PLATFORM.md#c173--a-library-loads-from-what-the-run-says-then-what-the-project-declares-then-what-lies-in-a-directory) — A library loads from what the run says, then what the project declares, then what lies in a directory
- [C178](DESIGN_DECISIONS_PLATFORM.md#c178--every-loader-walks-what-it-loads-so-no-access-tests-a-length-a-write-tests-a-lock-only-where-a-lock-set-at-run-time-can-reach-it) — Every loader walks what it loads, so no access tests a length; a write tests a lock only where a lock set at run time can reach it
- [C179](DESIGN_DECISIONS_PLATFORM.md#c179--lock-is-removed-a-value-is-made-read-only-by-const-refused-when-the-program-is-built) — `#lock` is removed: a value is made read-only by `const`, refused when the program is built
- [C214](DESIGN_DECISIONS_PLATFORM.md#c214--a-package-is-refused-to-its-own-author-for-a-name-its-lofttoml-may-not-hold) — A package is refused, to its own author, for a name its `loft.toml` may not hold
- [C197](DESIGN_DECISIONS_PLATFORM.md#c197--file_map-trusts-other-programs-not-to-change-the-file-while-its-vector-lives) — `file_map` trusts other programs not to change the file while its vector lives
- [C222](DESIGN_DECISIONS_PLATFORM.md#c222--self-update-follows-the-kind-of-loft-that-runs-a-version-by-name-is-the-users-choice) — `self-update` follows the kind of loft that runs; a version by name is the user's choice
- [C180](DESIGN_DECISIONS_OWNERSHIP.md#c180--a-closure-that-outlives-the-owner-of-a-parameter-it-captured-takes-that-store-over) — A closure that outlives the owner of a parameter it captured takes that store over
- [C211](DESIGN_DECISIONS_OWNERSHIP.md#c211--a-closure-made-in-a-loop-is-not-kept-past-its-pass-where-every-pass-shares-a-closure-it-calls) — A closure made in a loop is not kept past its pass where every pass shares a closure it calls
