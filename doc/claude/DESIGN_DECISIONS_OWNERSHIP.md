<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Design decisions — binding, ownership and closures

The entries of the [decision register](DESIGN_DECISIONS.md) about what a binding holds, who owns a heap value, when it is freed, and what a closure may capture.  Each states
the decision, its reason and what would reopen it; its **record** link opens the question, the
trade-offs and the evidence in [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md).

---

## C38 — Closure capture is copy-at-definition

**Decision.** A read-only scalar capture is a copy taken at definition; a struct capture references
the live original.  A scalar the body WRITES becomes a heap cell shared by the outer scope and the
one mutating closure (several are refused — @C74).  **Why.** Reference capture of scalars needs a
garbage collector or a borrow checker, neither fitting the store heap; a copy surprises least.

**Revisit when.** A critical program cannot be written ergonomically with these captures AND an
alternative is prototyped without destabilising the store-based heap.  Decided 2026-04, amended
2026-05-13 — [record](DESIGN_DECISIONS-history.md#c38--closure-capture-is-copy-at-definition).
**Holds at:** `loft-suite/attic/scripts/56-closures.loft::test_capture_timing`.
**Catalogue:** @F22 (closures & lambdas).

## C74 — A mutated scalar may be captured by only ONE closure

**Decision.** Two closures that can both be built on one run, capturing a scalar that either
mutates, are refused: *"sharing a mutable variable between closures is not supported — hold the
shared state in a struct field instead"*.  One mutating closure, any number of readers, and any
number sharing struct-field state stay supported, and so do closures that cannot coexist —
opposite arms of a branch or a `match`, or an arm that returns and the code after it
(`(L-CapOne)`'s exclusivity, `scopes::lambdas_are_mutually_exclusive`): on each run one of
them holds the cell.  What is counted is each closure's own captures, not the record the
closures of one fn field share.  **Why.** A shared scalar cell has no owner in the store model:
the first closure to die would free it under the others.

**Revisit when.** A real consumer's shape is materially clumsier as a struct AND the shared cell
gets a single defined owner first.  Decided 2026-06-10 — [record](DESIGN_DECISIONS-history.md#c74--a-mutated-scalar-may-be-captured-by-only-one-closure).
**Holds at:** `Parser::reject_shared_mutable_scalar_captures` (`src/parser/vectors.rs`);
`tests/issues.rs::issue_314_*`;
`loft-suite/rules/closures/L-CapWrite/two-counters-kept-in-one-struct-type-are-two-closures-over-a-variable-each.loft`,
`loft-suite/rules/closures/L-CapWrite/closures-that-cannot-both-be-built-may-write-one-scalar.loft`.
**Catalogue:** @F22 (closures & lambdas).

## C75 — A closure-carrying struct owns what its closures adopted

**Decision.** A struct whose fn field holds a capturing closure may leave the frame that built
it — returned, or written into a struct received as an argument.  The closure record is built
in the struct's own store and adopts its captures there, and the struct's drop cascade runs the
record's, so the struct owns that release like any other member's.  A copy of such a struct is
judged by `(H-Copy-Refuse)` and a move by `(H-Spent)`, as for any type that owns a release.  It
may be placed into another struct's field, and overwriting that field releases what the
displaced closures adopted.  A collection of such structs stays refused (@C116).  **Why.** `(L-Escape)` makes a closure an ordinary value;
building the record where the struct lives makes the transfer the ordinary ownership of a
member, with every release emitted code (CODEGEN_METHOD.md § Ownership and copy semantics are
emitted code).

**Revisit when.** @C116's collection refusal is reopened.  Decided 2026-06-10, revised
2026-10-05 (loft#1867, loft#1877) — [record](DESIGN_DECISIONS-history.md#c75--closure-carrying-struct-values-are-frame-bound).
**Holds at:** `OpChildRec` (`Parser::emit_fn_ref_field_write`), `Parser::cascade_fn_fields`,
`capture_adoption::claimed_into_delivered`;
`loft-suite/rules/closures/L-Escape/a-closure-escapes-in-a-struct-and-keeps-its-captures.loft`, `tests/issues.rs::issue_1867_*`.
**Catalogue:** @F22 (closures & lambdas).

## C77 — Binding ownership: heap aliases by default; `&` binds a live reference

**Decision.** `&` is a binding marker that binds a live reference — reads and writes go through to
an addressable source — not a general operator.  A plain binding follows
[@C86](#c86--whole-value-heap-binds-copy-aliasing-is-a-last-use-elision-the-rustc-rule): a
whole-value heap bind COPIES (aliased only when the source is dead), a projection (`a = vv[0]`, `w =
o.inner`) is a view, and in-place path mutation writes through.  (A projection bind copies now:
[@C181](#c181--a-bind-copies-the-compiler-removes-the-copy-where-it-cannot-be-observed--is-the-link).)  `&` exists to write through to
a parameter's content, and a stored `reference<T>` to reach a deep record inside another structure
without re-walking its keys.  Neither is a construction every combination of expressions must
accept: a combination beyond those uses may be refused, with the rewrite in the message, and no
cost is added to ordinary programs to admit one.  Ahead of that narrowing, what a Rust programmer
writes with `&mut` is admitted in its `&` spelling: the slot cursor (`cur = &t.left; …; cur =
cur.right`), a slot handed to a function (`take_min(node.right)` for `&mut node.right`), and a
place-returning accessor (`fn first(s: State) -> &Enemy { s.enemies[0] }`, `B-RefType-Return`).
**Why.** One uniform `&` for "I want the link",
instead of a copy-or-view choice made silently by the binding's form; and a refusal can be
dropped later, where a cost on every program cannot (@C79).  The Rust shapes are the exception
because loft's syntax stays close to Rust's, and a Rust programmer's first tree should compile.

**Revisit when.** Views by projection prove a net footgun for a real consumer — writes
propagating through an alias it did not intend.  Decided 2026-06-22, plain binds superseded by @C86, narrowed 2026-10-11, Rust's `&mut` shapes admitted 2026-11-06, `-> &T` return admitted 2026-11-27 — [record](DESIGN_DECISIONS-history.md#c77--binding-ownership-heap-aliases-by-default--binds-a-live-reference).
**Holds at:** [OWNERSHIP_MODEL.md § The law](OWNERSHIP_MODEL.md), @FR-B-Ref-Alias, @FR-B-RefType-Return.
**Catalogue:** @F21 (references `&T`).

## C79 — Ownership is internal; no user-facing borrow checker

**Decision.** No lifetime annotations and no borrow errors on ordinary code: the compiler always
finds a correct free, copy or move, copying when unsure; `&` is the one user-facing ownership
concept.  Where loft cannot honour an explicit ask — a `&` whose place the program then removes,
re-keys or replaces — it refuses the program rather than silently copy.  **Why.** Rust's borrow
checker is the hurdle loft exists to spare; a refusal can later be dropped without breaking anyone,
a silent substitute would freeze into the contract.

**Revisit when.** A measured cost from copying meets a narrow, clearly diagnosable surface — one
named case, never the general Rust model.  Decided 2026-06-24, widened 2026-08-05 — [record](DESIGN_DECISIONS-history.md#c79--ownership-is-internal-no-user-facing-borrow-checker).
**Holds at:** @FR-O-Complete, @FR-B-Ref-Reshape; [COMPATIBILITY.md](COMPATIBILITY.md).
**Catalogue:** @F21 (references `&T`).

## C83 — The internal representation follows the user-visible contract; never widen storage for implementation convenience

**Decision.** Storage is never widened for implementation uniformity: the internal model serves the
user-visible contract at the smallest encoding keeping its semantics.  `integer` is i64 on every
read and computation, while the IR keeps `Value::Int(i32)` / `Value::Long(i64)` and narrow fields
keep their width.  **Why.** The interpreter and heap are bandwidth-bound; doubling every stored
integer buys nothing a user sees (`formal/types.md` D2).

**Revisit when.** A measurement shows the compact-encoding dispatch costs more than the bandwidth
it saves on a specific hot path (then widen that path only), or a user can observe an i64 value
being clipped (then fix that path).  Decided 2026-06-24 — [record](DESIGN_DECISIONS-history.md#c83--the-internal-representation-follows-the-user-visible-contract-never-widen-storage-for-implementation-convenience).
**Catalogue:** @F3 (scalar types — integer), @F4 (width integers).

## C86 — Whole-value heap binds COPY; aliasing is a last-use ELISION (the rustc rule)

**Decision.** `p = o` of a whole heap value (struct, vector, vector-typed field) is a copy, aliased
only when the source is provably dead afterwards.  A struct-typed projection (`a = vv[0]`, `w =
o.inner`) is a view, materialised (a reported copy) when its container is reshaped, re-keyed or
reassigned — narrowed by [@C181](#c181--a-bind-copies-the-compiler-removes-the-copy-where-it-cannot-be-observed--is-the-link):
a projection bind copies, and the view is the compiler's where the copy cannot be observed.  `&` is the explicit live reference; reshaping a container under a live `&` is a compile
error.  **Why.** "Every variable is its own value" is the easiest rule to carry; a link is the
compiler's invisible optimisation or the programmer's explicit `&`.

**Revisit when.** Bind copies dominate a real consumer's profile and the elision cannot be
widened — which argues for widening `ElidePlan`, never for flipping the semantics.  Decided
2026-07-03 — [record](DESIGN_DECISIONS-history.md#c86--whole-value-heap-binds-copy-aliasing-is-a-last-use-elision-the-rustc-rule).
**Catalogue:** @F21 (references), @I60 (deps).
**Holds at:** `./scripts/idx tag:@C86`; `formal/binding.md` `(B-Ref-Reshape)`; [OWNERSHIP_MODEL.md § A view lasts as long as the thing it names](OWNERSHIP_MODEL.md#a-view-lasts-as-long-as-the-thing-it-names--and-loft-says-when-it-does-not).

## C88 — the scope-exit free gate stays dep-derived; simplify it (if ever) by promoting @PLN94's ownership oracle to authority, NOT by @PLN79's "drop the gate half + rely on idempotent free" (@PLN79 closed)

**Decision.** The scope-exit `OpFreeRef` gate in `src/scopes.rs` keeps its dep-derived half; "emit
more frees and rely on a free being idempotent" is declined.  **Why.** The concern — cleanup
correctness should not hang on dep-tracker precision — is real, but the right vehicle is one
ownership query (the `ownership_of` oracle) replacing the gate's special cases, not a blunter gate.

**Revisit when.** The `ownership_of` oracle graduates from observer to authority; making it the
free-emission authority is then a fresh plan.  Decided 2026-07-09 — [record](DESIGN_DECISIONS-history.md#c88--the-scope-exit-free-gate-stays-dep-derived-simplify-it-if-ever-by-promoting-pln94s-ownership-oracle-to-authority-not-by-pln79s-drop-the-gate-half--rely-on-idempotent-free-pln79-closed).

## C111 — a drop cascade reaches a container's death, not an element's removal

**Decision.** A drop runs when the value's OWNER dies, not when the value is taken out.  Moving a
droppable into a struct field, enum payload, collection element or another variable transfers the
release to that container's death (a copy whose source stays in use takes its own lease or is
refused — @C121).  A rebind releases the record it displaces.  Removing or overwriting a collection
element (`v.remove(i)`, `v[i] = x`) does NOT run its drop: close it first.  **Why.** Element removal
releases through the runtime free cascade; running user code there re-enters the interpreter from
the path the heap invariant rests on, for a drop that cannot fail or report.

**Revisit when.** A consumer churns a long-lived collection of live resources (a connection pool
that evicts, a cache of open handles).  Decided 2026-08-11, revised by @C121 — [record](DESIGN_DECISIONS-history.md#c111--a-drop-cascade-reaches-a-containers-death-not-an-elements-removal).
**Holds at:** `formal/heap.md` (H-Drop), (H-Drop-Not); `scopes::copy_moves_drop_from`;
`loft-suite/rules/ownership/O-Latest/a-whole-value-copy-of-a-droppable-releases-once.loft`.
**Catalogue:** @F-drop (`OpDrop`, @PLN125 arc B) · loft#849

## C115 — a closure cannot write through a captured `&` scalar parameter, and cannot rebind a captured heap parameter

**Decision.** A write to a `&` scalar parameter or a local link to a scalar (`(L-CapLink)`, owner,
loft#3012) from inside a closure, and a whole-value replace
(`p = …`) of a captured by-value heap parameter, are compile errors.  A captured local, a `&`
parameter that is only read, every mutation THROUGH a captured heap parameter (`p += [x]`,
`p[i] = v`, a field write), and a whole-value replace of a captured `&` HEAP parameter work: a
`&S` / `&vector` is shared, not copied, so the replace reaches the caller (`(L-CapRef)`).  **Why.** A closure holds a copy of the value, not the binding, so
neither write can reach the place it names; both compiled to a silently wrong answer.

**Revisit when.** A capture mechanism that carries the BINDING exists.  Decided 2026-09-02
(loft#1276, loft#1281) — [record](DESIGN_DECISIONS-history.md#c115--a-closure-cannot-write-through-a-captured--scalar-parameter-and-cannot-rebind-a-captured-heap-parameter).
Holds at `(L-CapRef)` and `(L-CapLink)`, [formal/closures.md](formal/closures.md).

## C116 — a collection element holds a plain fn-ref, never a capturing closure

**Decision.** A `vector` or keyed collection over a fn type refuses a capturing closure, at the
literal, at an element assignment, and at a call's argument whose callee keeps that parameter
in a collection or a fn field (loft#2492: the callee cannot see what its caller passes).  A function that
stores a function it is given is called by its name: it cannot be used as a value.  Per-element state goes in a struct FIELD, which may hold
one: `Stepper { advance: fn(x: integer) -> integer { x + step } }`.  **Why.** A collection has one
element layout and a closure's environment differs per lambda; carrying it would widen every
fn-typed collection and give the collection a second ownership discipline.  A struct field
co-locates the record (@C75).

**Revisit when.** Not stated.  Decided 2026-09-04 (loft#1358) — [record](DESIGN_DECISIONS-history.md#c116--a-collection-element-holds-a-plain-fn-ref-never-a-capturing-closure).
Holds at `Parser::refuse_capturing_closure_in_collection`.

## C121 — a copy of a droppable takes its own lease or is refused; the release no longer moves with a copy

**Decision.** A copy of a type with `OpDrop` and no `OpCopy` is refused on the line writing it when
the function does not own what it copies — a parameter, a container's member, a loop or `match`
binding, a capture, a spent name (`x = p`, `S { h: s.h }`, `return s.h`, `return p`); `OpCopy` makes
a second lease.  What the function owns MOVES on the line that writes it — a fresh value placed
where made, an owned local bound or placed whole, a `return` of what it owns, a block yielding its
own variable — and the name it left is spent (`(H-Spent)`).  **Why.** A release moving with a copy leaves a structure without its resource or
releases twice; inferring moves from later use lets a later line redefine an earlier one.

**Revisit when.** A consumer needs a droppable OUT of a container it keeps using — that wants a
named `take`, not an implicit move.  Decided 2026-09-15 — [record](DESIGN_DECISIONS-history.md#c121--a-copy-of-a-droppable-takes-its-own-lease-or-is-refused-the-release-no-longer-moves-with-a-copy).
Holds at `(H-Copy-Lease)`, `(H-Copy-Refuse)`, [formal/heap.md](formal/heap.md).
**Catalogue:** @F-drop (`OpDrop`) · @PLN163 · revises @C111's whole-value extension

## C124 — a `const` value reaches only a `const` parameter; semantics is judged by the line, optimisation by the proof

**Decision.** A value-const value may reach a record or collection parameter only if it is declared
`const` (including `fn(const T)` and builtin callbacks), and a `&` parameter never; judged by the
SIGNATURE, never the callee's body.  Both are errors; the plain case, `const-to-plain-parameter`,
shipped as a warning until every shipped library had declared its read-only parameters `const`.
**Why.** What a line means is decided by what is written on it and the signatures it
names (@C121); that a body does not write is a proof an optimisation may use, not a license.

**Revisit when.** A read-only helper cannot be declared `const` — a gap in `const`'s syntax to
close.  Decided 2026-09-15, an error from 2026-09-28 — [record](DESIGN_DECISIONS-history.md#c124--a-const-value-reaches-only-a-const-parameter-semantics-is-judged-by-the-line-optimisation-by-the-proof).
**Holds at:** `@C124` — `./scripts/idx tag:@C124`.
**Catalogue:** @PLN40 const-model rule 4 · `formal/binding.md` (Const-Value), D-bind-45 (closed) · loft#1540 · reads @C121 and @C122

## C125 — The store model stays simple: performance work removes objects, it does not add a second kind of object

**Decision.** A store is one object, identity is the store, a free releases a store.  An
optimisation may not add a second object kind (an arena record with pair identity); it removes
the temporary instead — `(R-ValueRecord)`, `(O-ViewField)`, `(R-Place)`, `(R-InPlaceLiteral)`,
`(R-ElemFirst)` — or reuses a store per call site.  **Why.** With one kind of value the programmer never
chooses between a long-lived store and a Rust-like local structure, and so cannot choose
wrong: which values live on the stack is the compiler's to prove (`(R-Apart)`), never a
decision in the program.  A model that grows a second object kind puts that choice back on
the programmer, becomes hard to reason about and so impossible to verify.

**Clarified 2026-10-30 (owner):** *"We cannot change the store itself, but we can introduce
short lived objects as long as the end result is the same."*  A SHORT-LIVED object the compiler
introduces outside the store — a value tree held in registers or on the stack, a view of bytes
that live elsewhere — is admitted, as `(R-Apart)` and `(R-ValueRecord)` already hold values
outside it, provided the program cannot tell: it has no identity or release a program observes,
and a value that reaches a store record is materialised there as the store value it always was
(`formal/ownership.md` `(O-SliceView)`, `formal/rewrites.md` `(R-Transient)`).  What stays
forbidden is changing the store itself or adding a second kind of STORE object.

**Revisit when.** Temporaries that cannot be removed or reused cost more than a few percent,
measured on the release binary with `perf`.  Decided 2026-09-17 — [record](DESIGN_DECISIONS-history.md#c125--the-store-model-stays-simple-performance-work-removes-objects-it-does-not-add-a-second-kind-of-object).
**Holds at:** `@C125` — the rule `(O-One-Kind)` in [formal/ownership.md](formal/ownership.md); guard `layout_golden.rs::every_heap_value_is_carried_as_a_dbref`
(a heap value is one `DbRef` on both backends — a second kind needs a second representation).
**Catalogue:** @PLN164 (Open design question E1, tier 1 / A1–A2) · reads @C122 · `formal/ownership.md` `(O-Buffer)`

## C128 — a yielded lambda owns copies of what it captures

**Decision.** Every heap capture of a lambda a generator yields is copied at the yield into a
store the closure record owns and releases; a lambda not yielded still shares, and a `&` capture
still aliases.  Eliding the copy where unobservable is allowed.  **Why.** Sharing would let the
closure outlive the frame that owns the value; a generator hands out values, not windows into its
state, as `(G-Own)` already says for a yielded record.

**Revisit when.** Not stated.  Decided 2026-09-25 — [record](DESIGN_DECISIONS-history.md#c128--a-yielded-lambda-owns-copies-of-what-it-captures).
**Catalogue:** loft#1676 · `formal/coroutines.md` `(G-Own)`

## C137 — A claim promises no value; a slot is read only after it is written

**Decision.** The store hands out claimed blocks whose bytes are undefined.  Every value is
written by the code that builds it — its source's fields, else its type's defaults — and a
type, constructor or reader that relies on a claim's bytes (zero included) is wrong.  A zeroed
claim is legitimate only as the implementation of a write the program makes anyway: `[0; n]`,
and a record whose every field defaults to zero built in place.  **Why.** Zero-on-claim hid
every such defect behind one memset per claim — a cost paid by every program (two 16 MB
passes in graphics' `canvas`) for a promise the formal rules never made, and the reason a
read-before-write stayed invisible until a different filler ran.

**Revisit when.** Not stated.  Decided 2026-10-05 — [record](DESIGN_DECISIONS-history.md#c137--a-claim-promises-no-value-a-slot-is-read-only-after-it-is-written).
**Holds at:** `@C137` — the rule `(H-Claim)` in [formal/heap.md](formal/heap.md); the nightly
`poison-claim` job (`LOFT_POISON_CLAIM=1` over both backends); guard
`loft-suite/rules/heap/H-Claim/a-par-text-result-leaves-its-output-record-intact.loft`.
**Catalogue:** `formal/heap.md` `(H-Alloc)` `(H-NewRec)` · reads @C125


## C141 — A decoded text or byte string may be a view into the bytes it was decoded from

**Decision.** Where a value is decoded out of a byte buffer, its text and byte-string fields
may be represented as VIEWS into that buffer — an offset and a length — and every operation
on such a field (a comparison, a per-character step, a length, a format) may run on the view,
wherever the program's results are the ones the owned form gives.  It is a representation the
compiler picks under the proof that the buffer outlives every read of the view and is not
written while the view is read; nothing in the language names it, and where the proof fails
the field is owned exactly as today.  **Why.** The contract is semantics (@C122): a decoder
that copies four texts and two byte strings out of a frame to answer one lookup does work the
program cannot observe, and the Rust reference never does it (`&str` into the frame).  It
stays inside @C125: no program holds a view by choice, so the programmer still never chooses
between two kinds of value — the compiler proves where a view is the same value.

**Decoded structure, read once.** A decoded value's STRUCTURE — its records, vectors and enum
values, not only its texts and byte strings — may be a view into the bytes too, but only for a
value that is read once and never leaves the function that decoded it
(`pa_text(pa_decode(frame), "op")`): the walk that reads it walks the bytes, and nothing is
built.  A decoded value the program keeps, hands out, or walks more than once is built as
today, so the cost of a value stays where the program can see it — a kept value is a built
one.  Validation is not deferred: whatever the decode reports about the whole frame (`ok`, a
truncated frame) it still reports up front.

**Revisit when.** Not stated.  Decided 2026-10-07 — [record](DESIGN_DECISIONS-history.md#c141--a-decoded-text-or-byte-string-may-be-a-view-into-the-bytes-it-was-decoded-from).
**Holds at:** `@C141` — the rule `(R-DecodeView)` in [formal/rewrites.md](formal/rewrites.md)
(instance 1 built: `src/lower/decode_view.rs`); guards
`loft-suite/attic/scripts/a-decoded-text-keeps-its-value-when-the-frame-changes.loft` (the boundary: a
decoded value keeps its bytes when its frame is written, grown, cleared or gone) and
`tests/scripts/a-decoded-text-is-read-where-it-lies.loft` (the rule's own cells).
**Catalogue:** `bench/portal/analysis/over-9x.md` § pluginabi `check_request` · reads @C122, @C125 · [APART_VALUES.md](APART_VALUES.md)

## C145 — No back references inside a store: what a reference points at never moves under it

**Decision.** A store keeps no back references — nothing records who points at a record, a
string or a vector — so a reference may only point where nothing moves while it lives.
- A **long-term** reference, held in another store's record, points at a record with a home of
  its own or at a field of one.  A string or a vector is reached through the field that holds
  it, never at its content, which the store may move.  A record inline in a `vector` or a
  `sorted` has no home of its own — growth relocates it, a sorted insert shifts it — so a link
  over a type (a keyed collection of it, anywhere in the program) lays out every collection of
  that type by reference (`array` / `ordered`), the records pushed out to homes of their own.
  A type held inline in another record lives at that record's home, so the link reaches every
  type that holds a linked one inline: a `vector<W>` with `W { p: T }` is laid out by reference
  as `vector<T>` is.  A `T?` slot holds its `T` in a record of its own instead: the slot is the
  tag beside that record's id.
- A **short-term** reference, a variable or a parameter, may point at string or vector content
  or at an inline record.  While it lives, the store it points into takes no addition to a
  string or a vector and the collection no reordering; a user-written view whose container is
  disturbed materialises or is refused instead (binding.md B-Disturb).
- **Removing** a record a long-term reference has named does not hand its space straight back:
  the record's position stays behind as a mark that no claim reuses, so the reference sees the
  record is gone and reads null.  The rest of the record's space is freed.  A null written into
  a `T?` slot removes the `T` it held, whatever writes it, and a value written into the slot
  later is a new `T` (the owner, loft#2762); a value written over a present `T` writes into it.
- **Re-pointing** a reference releases nothing.  A record the compiler built in its holder's
  store (`(H-RefHome)`) stays there until that store is freed, even when no holder names it
  any more: freeing it would need to know that no other holder or variable still names it,
  which is the bookkeeping this entry declines, paid on every reference write for a rare
  shape (a holder re-pointed to fresh records in a loop).

**Why.** Back references make every move a fix-up of every referrer and give every record a
list of who points at it.  Without them a store may grow, compact and re-sort freely and a
reference stays a plain position — provided the layout guarantees that a referenced thing does
not move, which is what these clauses say.  Removal is the one event a layout cannot hide, so
the removed record leaves its mark instead of a list of referrers; the mark costs one word.

**Revisit when.** Not stated.  Decided 2026-10-10 — [record](DESIGN_DECISIONS-history.md#c145--no-back-references-inside-a-store-what-a-reference-points-at-never-moves-under-it).
**Holds at:** `@C145` — `Stores::finish` (a keyed collection, a field group and a stored
`reference<T>` link a type), `Stores::link_inline_holders` (and so does every type holding a
linked one inline), `Stores::is_linked`, `Data::payload_has_home` (a `T?` slot's record),
and `Store::entomb` (the removal's mark); the
rules `(H-LongRef)`, `(H-ShortRef)`, `(H-Removed)`, `(H-RefElem)`, `(H-RefHome)` and `(H-RefSet)`
in [formal/heap.md](formal/heap.md), with the code sites that keep each; open defects:
@PLN236 P3-D25 (a tuple held in a vector element) and P3-D28 (a tuple member's `P?` nulled or
replaced); guards
`loft-suite/rules/heap/H-LongRef/a-stored-reference-keeps-its-record-when-the-collection-moves.loft`,
`loft-suite/rules/heap/H-LongRef/a-linked-type-held-inline-moves-out-with-its-holder.loft`,
`loft-suite/rules/heap/H-Removed/a-stored-reference-to-a-removed-record-reads-null.loft`,
`loft-suite/rules/heap/H-Removed/a-cleared-vector-releases-the-records-a-reference-named.loft`,
`loft-suite/rules/heap/H-Removed/a-null-written-into-a-nullable-slot-ends-the-record-a-reference-names.loft`,
`loft-suite/rules/heap/H-RefHome/a-stored-reference-cannot-outlive-the-record-it-names.loft`,
`loft-suite/rules/heap/H-RefHome/a-record-a-stored-reference-names-lives-as-long-as-its-holder-however-it-was-built.loft`,
`loft-suite/rules/heap/H-RefHome/a-stored-reference-its-record-outlives-reads-it.loft` and
`loft-suite/rules/heap/H-Stride/1670-a-vector-operation-walks-the-stride-its-layout-has.loft`.
**Catalogue:** reads @C125 · binding.md B-Disturb · `bench/portal/analysis/worklist.md` § 4 (`mesh_to_floats`)

## C150 — A collection's size() reports its representation, which the compiler may size

**Decision.** `size()` of a collection reports the memory its representation takes — for a
`hash`, the whole bucket table, its empty slots included — and that representation is the
compiler's to choose wherever the program's values are the ones the plain form gives: a
counted loop that fills a hash may reserve the table for the loop's inserts up front, and
`size(h)` then answers the reserved table.  What a program reads from a collection — its
length, its entries, its order — never moves.  **Why.** The contract is semantics, never
representation (@C122): a reservation is the same capacity choice a user's own `reserve(h, n)`
makes, and a vector's `size` already leaves its reserve out for exactly this reason.  Holding
the growth ladder fixed would have kept every keyed fill rebuilding and re-hashing its table
at each doubling (gridmesh `build_index`: −45 % with the reservation).

**Revisit when.** A program is found that relies on `size(h)` of a filled hash to mean the
growth ladder's step — then `size` grows a second, layout-free spelling, not the ladder back.
Decided 2026-10-08 — [record](DESIGN_DECISIONS-history.md#c150--a-collections-size-reports-its-representation-which-the-compiler-may-size).
**Holds at:** `@C150` — `(R-PushFill)`'s hash clause in [formal/rewrites.md](formal/rewrites.md);
guard `loft-suite/rules/rewrites/R-PushFill/a-counted-hash-fill-reserves-its-table.loft` (the reserved table's size
beside unchanged values); `loft-suite/rules/collections/Col-Bucket/pln110-size-hash.loft` measures the growth ladder
with fills the clause does not take.
**Catalogue:** `bench/portal/analysis/keyed.md` · reads @C122

## C154 — Store memory is not filled; only a store whose bytes leave the process is written whole

**Decision.** A store's buffer is allocated and grown without filling.  A store whose raw bytes
leave the process — an image written to a file, a placed library's arena, the REPL's resume
image, the stack census, a constant whose words a compiled program carries — is DEFINED:
zeroed at creation and on growth, or copied from an image, and only a defined store is read as raw bytes (`Store::raw_bytes` checks it).  The
allocator itself never reads a word a claim may hold: before a delete reads a free footer at
its left edge, it asks the claims whether a claimed block ends there.  A collection is saved
by `store_persist_copy`, which writes it rebuilt into a defined store, and read back by
`store_load`; there is no store whose file IS its live buffer.  **Why.** A claim promises no
value (@C137), so a fill writes memory no program may read — a cost every store paid, on
creation and on every growth.  Reading an unwritten byte is undefined behaviour in Rust, so
the reads that remain must be of written bytes, and one flag per store makes that checkable.
A bound store (`store_persist_bind`, with `store_release` and the durable sidecar of
`store_durable_check` / `store_durable_seal`) writes its live buffer to its file as it stands,
so every store that could be bound would have had to be filled; no library or consumer used
it, and the surface was removed before contract 1.

**Revisit when.** A program needs a file that follows a live collection without rewriting it;
such a store would be defined by construction.  Decided 2026-10-24 — [record](DESIGN_DECISIONS-history.md#c154--store-memory-is-not-filled-only-a-store-whose-bytes-leave-the-process-is-written-whole).
**Holds at:** `@C154` — `Store::defined` and `Store::claimed_block_ends_at` in `src/store.rs`,
`(H-FreeFooter)` in [formal/allocator.md](formal/allocator.md); guard
`store::tests::a_delete_never_reads_an_unwritten_claim` in the Miri job; loft in loft's constants
in `loft_crt_constant_database` (`selfhost/crt/shim/crt.c`), guard
`test_a_constants_store_is_zero_where_nothing_was_written` in `selfhost/crt/tests/store.loft`.
**Catalogue:** reads @C137 · `formal/heap.md` `(H-Claim)` · `formal/allocator.md` `(H-FreeFooter)`

## C180 — a closure that outlives the owner of a parameter it captured takes that store over

**Decision.** A closure shares a captured heap parameter (`(L-CapHeap)`), and a function returning
such a closure borrows that parameter: its return names it, and at the call the result borrows the
argument.  Where the result reaches a holder that outlives the argument's owner — a variable of an
outer scope, a field, a return — the closure takes the argument's store over on that run: the
owner's release is skipped, and the record's cascade releases the store once.  On a run where the
closure does not outlive it, the owner releases as before.  **Why.** Copying the parameter when
the closure escapes would give up the sharing `(L-CapHeap)` promises — a write to the argument
after the call is seen inside the closure — and change what existing programs answer; leaving it
as a borrow lets the closure read a store its owner has released.  Taking it over keeps both.

**Revisit when.** Now: the take-over is tested on each run at the owner's release, which is
a run-time lifetime mechanism ([RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md) row M6); it is owed
a static design that places the release at compile time.  Decided 2026-12-04 (owner,
loft#2747).
**Holds at:** `@C180` — `(L-CapOwn)` in [formal/closures.md](formal/closures.md); the take-over in
`src/capture_takeover.rs` (a captured struct, vector or fn-ref parameter's owner slot — a fn-ref
parameter's is `<p>__own` beside its closure record `<p>__clos`, released by the cascade's dispatch
on `<p>`'s d_nr, and its owners are the fn-ref local handed over and each compiler temp copied from
it, the store-back's displaced value (loft#2831) — filled by the
caller at the argument owner's release, at a loop pass's end that empties a vector over its store,
and before a loop's re-mint of a compiler temp or loop buffer; the owner of a field or element
argument, `mk(o.inner)`, `mk(vs[0])`, is the local it is read from, and a taken owner that holds
more than the captured member runs its type's `OpDropAllExcept(self, skip, depth, at)`, every
release but that member's — an element named by reference, `at`; one holder takes a store, and
a second closure over it stays a borrow); the store records' "Call, factory" origin; the guards
`loft-suite/rules/closures/L-CapOwn/2747-…` (a record parameter, a vector parameter, a field or
element, an owner holding more than the member, an element with hooked siblings) and `2831-…` (a
fn-ref parameter: stored back, returned, chained, two parameters, a holder kept past a pass).  Owed, each
still a borrow: a second closure over a store another holder took, when that holder ends first
(one store, two owners); a member of a compiler temp (`mk(O { … }.h)`); a field of a parameter
handed on through a second factory (`via(o)` calling `mk(o.inner)`); and a tuple element
(`mk(t.0)`).

## C181 — A bind copies; the compiler removes the copy where it cannot be observed; `&` is the link

**Decision.** A plain bind holds the source's value AT THE BIND, whatever the source is: a
scalar, a whole value, a field, an element, a nested or index read, a place return, an arm of a
value branch.  Nothing written afterwards — through the binding, or into the source place by any
route — reaches the other side.  The compiler keeps a projection bind as a view of the place
exactly where the copy cannot be observed: nothing writes through the binding, nothing writes
its place, and its container is not disturbed, while it is used.  `&` binds the live link,
which is the only spelling that writes through.  A loop variable, a pattern capture, a
parameter and a closure's capture are not binds: they stay views of what they name, except a
value-struct parameter, which holds the argument's value (@C198).  This
narrows [@C77](#c77--binding-ownership-heap-aliases-by-default--binds-a-live-reference) and
[@C86](#c86--whole-value-heap-binds-copy-aliasing-is-a-last-use-elision-the-rustc-rule), which
made a struct-typed projection a view by rule.  **Why.** One meaning for every bind is the rule
a reader can carry: a projection that viewed by default made the same spelling copy or alias by
the TYPE of the place, and a write through a binding reached a record the reader did not see
named.  The view stays as the implementation, so a bind only read costs no copy.

**Revisit when.** A copy the walk cannot remove dominates a real consumer's profile — which
argues for widening what the walk proves unobservable, never for a view by rule again.  Decided
2026-12-03 (the owner's ruling on @PLN236 finding 4,
[p2-recursive-types.md](plans/236-feature-crossings/p2-recursive-types.md)); delivered with the
lint that reports a copy written and dropped (@PLN236 P2-L1), under `freeze:broken`.
**Holds at:** `@C181` — the copy rule's events in `scopes::view_walk::collect_views_to_materialise`
(`src/scopes/view_walk.rs`), `(B-Copy)` and `(B-View)` in [formal/binding.md](formal/binding.md),
`(H-Copy)` / `(H-View)` in [formal/heap.md](formal/heap.md); guard
`tests/scripts/164-callee-disturb.loft` and the `loft-suite` cells under `binding/B-Copy`.
**Catalogue:** narrows @C77 and @C86 · @F21 (references) · `formal/binding.md` `(B-Copy)`, `(B-View)`

## C182 — The `?` of a writable place return is what the place holds; every place of a `τ?` is written alike

**Decision.** A writable `-> &τ?` names a place that HOLDS a `τ?` — a nullable field, a
`vector<τ?>` element, a `&τ?` parameter or link — or `null`, no place.  Through it a whole
write fills the slot and `= null` empties it, by a call, a link and a function value alike.
A place of a `τ` that may be missing (an element by index, a keyed lookup) is a `-> &τ`:
when it misses it names no place, a read gives null and a write is lost.  A `-> const &τ?`
may name either: nothing writes through it, and a read cannot tell a missing place from an
empty slot.  Every place of one `τ?` takes the same reads and writes, whichever field,
element, parameter or link it names, so what a write through a place does follows from its
signature and no call, link or parameter carries a kind at run time.  How a slot of `τ?` is
stored is the layout's to choose ([formal/layout.md](formal/layout.md) `(L-OutOfLine)`,
`(L-Null-Tag)`), on that one condition.  **Why.** One spelling meant two things — a slot
that can be filled and emptied, and a place that may not exist — and a function value of the
one type could hold either, so a fill through it had no answer the compiler could place; a
kind read at run time is the mechanism the owner rules out (2026-12-04, with the rule of
`RUNTIME_LIFETIME.md` (the register of run-time lifetime mechanisms)).  The read-only lookups
the libraries publish (`cbor`'s `get`, `pluginabi`'s `pa_get`) keep their `-> const &τ?`.
The entry states what a program may rely on and leaves the representation to the layout
rules, as @C122 asks of every contract (the owner, 2026-12-05).

**Revisit when.** A writable lookup that must also EMPTY its place (a removal through a place
return) is asked for by a real consumer — that is a removal operation, not a `?` on the place.
Decided 2026-12-04 (the owner, on @PLN236 P2-D6/D7: "no runtime mechanic at all … do
something here in our typing system").
**Holds at:** `@C182` — `Parser::missing_place_exit` (the exit check, called from
`check_place_return_value`) and `Parser::tagged_slot_form` (the slot form from the signature),
both in `src/parser/place_values.rs`; `(B-RefType-Return)` in
[formal/binding.md](formal/binding.md), its open deviation D-bind-29 (a `&τ?` parameter handed
back, until C18 step 6); guards: the `loft-suite` cells
`binding/B-RefType-Return/a-writable-place-return-fills-and-empties-its-slot`,
`…/a-writable-place-return-of-a-recursive-record-fills-and-empties-its-slot` and
`…/a-writable-place-return-of-a-place-that-may-be-missing-is-refused`, and the place matrix
(`plans/236-feature-crossings/probes/p2-recursive/place-matrix/place_matrix.py`).
**Catalogue:** narrows `(B-RefType-Return)` · C18 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C183 — A linked local of a recursive type lives in a head node

**Decision.** A local whose type is `τ` or `τ?` for a struct `τ` on a size cycle, and which a
`&` link names that is also re-pointed into a field (`cur = &head; cur = &cur.next`) or which is
handed to a `&` parameter, is stored as the field `f`
of a record of its own, `__head<τ> { f: τ? }`, made at function entry with `f` absent.  Every
use of the name is that field's use.  So every place a link to a list or tree node can name is a
field, a re-point from the local to a child (`cur = &cur.next`) changes no kind, writes nothing,
and the local reads every write made through the link.  Which locals get a head node is decided
at the end of pass 1 from what pass 1 saw; nothing is told apart at run time.  A use where the
local is PRESENT — declared `τ`, or a `τ?` a guard proved non-null, whose test of the local is
its field's tag test — reads the record the field holds, typed `τ`, as the local in its frame
slot reads, so the overload a method picks and the type of a field read are the frame-slot
local's; a whole write and a `&` hand-on name the field.  A local keeps its frame slot where the
head node would show in its meaning: a parameter (its caller decides its place), a local that is
itself a link, one a link also binds to something other than a field (a place return of a `&`
parameter), one copied whole (`x = head` copies where `x = h.f` views), and one a closure
captures.  A link that names such a local AND a field is refused at the bind of the local, the
way a text link that names two kinds of place is.  A struct-enum `τ` on a size cycle holds its
own type out of line too (`Neg { e: Expr }`), and its local takes the head node where a link
that names it is also re-pointed into a variant's child.  Such a link reads `τ?`; a link that
never steps keeps the frame slot and reads the local's own type (`(B-Ref-Intro)`), so the head
node is not seen in a type.  **Why.** A link that started at a frame slot
and stepped into a child field had to change its kind on the way, which the run-time slot tag
did (`SLOT_FIELD_BIT`) or which wrote the local (P3-D1).  The head node is what a programmer
writes by hand for the same walk, and it is right in every cell of the head-node matrix
(`link_matrix_headnode.py`, 300 of 300 on both backends).

**Revisit when.** A program needs a linked local that is also copied or captured — the refusal
names the hand-written head record as the cure — or the head node costs a measured allocation
in a hot loop.
**Holds at:** `@C183` — `src/parser/head_cells.rs` (`mint_head_cells`, the choice;
`head_cell_read`, the use; `refuse_mixed_head_link`, the refusal) and the slot-link facts in
`src/parser/expressions.rs`; `(B-OutOfLine)` in [formal/binding.md](formal/binding.md); switch
`LOFT_NO_HEAD_CELL=1`, `LOFT_HEAD_CELL_READS_SLOT=1` (the present use, `head_cell_unnarrow` its
write); guards: `tests/scripts/2701-*`, the `loft-suite` cell
`binding/B-OutOfLine/a-link-that-starts-at-a-local-walks-like-one-from-a-field` and
`a-link-from-an-enum-local-walks-its-variants`, and the @PLN236 probes
`p3-field-links/kind/i3`–`i5` and `uncrossed/v01b`.
**Catalogue:** narrows `(B-OutOfLine)` · C18 step 3 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C184 — Two `&` arguments, one inside the other, are refused where the callee writes the outer whole

**Decision.** A call that hands two `&` parameters a place and a place inside it
(`zap(t.left, t.left.left)`) is refused when the callee writes the OUTER parameter whole —
anywhere in its body or in what it calls, at any depth — and a call through a function value,
whose callee the call cannot see, is taken to do so.  A write INTO the outer record (@C185)
ends only what hangs below an out-of-line step inside it — a child record, an element — so a
pair whose inner place is in line inside the outer runs.  The same place handed twice is one place
(`(B-Ref-Alias)`) and runs; so do two siblings, and a pair whose callee writes only the inner
one whole or neither.  The fact is one bit per parameter, closed over the call graph when every
body is parsed, and the pair is read off the two arguments' places at the call; nothing is
tested at run time.  **Why.** A whole write of the outer place ends every place inside it, so a
write through the inner parameter after it was dropped, landed on the node that moved up, or
read a released record, in silence (P3-D4); inside the callee the two are unrelated parameters,
so only the call can see the pair.  Of the four alternatives tabled (refuse by shape alone; this;
the frame's liveness rule seen through the call; the ended subtree living on), this is the
simplest rule that reads as logical (the owner).

**Revisit when.** Real code needs the pair where the callee ends the outer only after its last
use of the inner (`nested/a07`): the frame accepts that order, and seeing it through a call needs
a fact per ordered pair of parameters.
Decided 2026-12-03 (the owner, on @PLN236 C15: "N2").
**Holds at:** `@C184` — `src/scopes/nested_ref_args.rs` (`whole_written_ref_params`, the fact;
`nested_ref_arg_refusals`, the call), run from `reshape_refusals`; `(F-ParamRef)` in
[formal/calls.md](formal/calls.md); switch `LOFT_NO_NESTED_REF_ARGS=1`; guards: the
`loft-suite` cells
`calls/F-ParamRef/two-ref-arguments-one-inside-the-other-are-refused-where-the-callee-writes-the-outer-whole`
and its control `…-run-where-the-callee-writes-neither-whole`; the @PLN236 probes
`p3-field-links/nested/a04`–`a13`.
**Catalogue:** narrows `(F-ParamRef)` · C15 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C185 — A write through a `&` parameter lands when the callee makes it

**Decision.** A `&` parameter is a link to the place its argument names — a variable, a field
or an element stored in line, a link's source — for the whole call, and a write through it
lands there when the callee makes it.  A WHOLE write of a record (`p = R { … }` through
`p: &R`) is written INTO the record the link names, as `h.f = R { … }` writes into the field:
the link still names the same place, so the holder handed beside it, the same record handed
by value, and a closure read the new record at once, and nothing is stored back after the
call.  A nullable record and a struct-enum are written into alike; an empty nullable place is
given a fresh record first, which the place holds and releases as any record it holds (a
`&S?` of a struct held out of line is a slot link, whose write is the slot's own).  Only the
record's owned parts end with the write: an in-line place inside it, and the record itself
handed by value beside the link, read the new value (`(B-Disturb)` as the same overwrite
written in the caller).  A call that hands an element with its vector to a callee that grows
or shrinks the vector and then replaces the element is refused, as its field-write twin is;
so is a call that may give a NEW record to a local a closure built before it captures (a
null or a may-be-null value written whole, any whole write into a nullable place): the
closure shares the record the local held at its build, and which record that is after the
call is a run-time fact (`(L-CapHeap)`).  **Why.** The
caller used to hand a record stored in line over as a copy and store it back at return, and a
whole write swapped the parameter's handle: a write through a second path was undone, an
index with an effect ran twice, the store-back landed in another element after a removal,
and a by-value parameter of the same record read the displaced one — each in silence
(P3-D5, D10, D12).  The owner ruled the live meaning the one programmers expect.

**Revisit when.** A program needs an element handed with its vector to a callee that grows
it and replaces the element: that waits for a link to an element to follow its element (C12);
or a captured local given a new record through `&`: that waits for a capture whose release
follows the local's record statically.
Decided 2026-12-03 (the owner, @PLN236 P3-R1: "the one the programmers expect").
**Holds at:** `@C185` — `Parser::param_written_into` (`src/parser/expressions.rs`) and its arm
in `towards_set` (`src/parser/collections.rs`); the template instance's whole write,
`Parser::lower_instance_param_write` (`src/parser/monomorph.rs`); the empty nullable place,
`Parser::install_into_empty_param` (`src/parser/collections.rs`); the call-site guards a swap
needed, `Scopes::call_may_displace` (`src/scopes/args.rs`); the captured-local refusal,
`captured_local_refusal` (`src/scopes/nested_ref_args.rs`); the record itself beside its link,
`names_only_the_record` (`src/scopes/reshape_refusals.rs`); `(F-ParamRef)` in
[formal/calls.md](formal/calls.md), `(B-Disturb)` in [formal/binding.md](formal/binding.md),
`(L-CapHeap)` in [formal/closures.md](formal/closures.md); switches `LOFT_NO_PARAM_WRITE_INTO=1`,
`LOFT_NO_ENUM_NULLABLE_WRITE_INTO=1` (the nullable and struct-enum half),
`LOFT_NO_CAPTURED_REF_REFUSAL=1`; guards: the
`loft-suite` cells
`calls/F-ParamRef/a-whole-write-through-a-ref-parameter-lands-in-the-place-when-the-callee-makes-it`
`binding/B-Ref-Reshape/an-element-handed-with-its-vector-to-a-callee-that-reshapes-it-and-replaces-the-element-is-refused`,
`closures/L-CapHeap/a-captured-local-a-callee-may-give-a-new-record-through-a-ref-parameter-is-refused`
and `binding/B-Disturb/a-whole-write-through-a-ref-parameter-ends-what-the-record-owned-for-a-view-beside-it`;
the @PLN236 probes `p3-field-links/alias/`, `kind/r1` `r2`, `element-link/x1` `x5`.
**Catalogue:** narrows `(F-ParamRef)` · P3-R1 and C18 step 4 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C186 — A link to an element of a keyed collection names a place under its key

**Decision.** `e = &c[k]` names the element under `k` of a hash, a `sorted` or an `index`.  A
whole write through it, `e = v`, is `c[k] = v` written at that element: `v` is copied into the
record and its key fields stay `k` — the fields a write through the link may not change — so
the link still names the element under its key (`(Col-Assign)`, `(B-Ref-Uniform)`).  Such a
link handed to a `&` parameter the callee writes whole is refused at the call: the callee
cannot know its place is keyed.  A record link names places of one kind, so `p = &l; p =
&c[k]` — a link to a variable re-pointed to a keyed element — is refused (`record-link-kind`,
`(B-Ref-Repoint)`), as the re-point to a field or a vector element already was.  **Why.** The
whole write copied the new record's key into the element, which no key found afterwards, and
the re-point was taken as a whole write of the element's own record into the variable, which
then released it under the collection — both in silence (P3-D31, P3-D32).  The rules gave the
answer: a link is used exactly as its place, and `c[k] = v` keeps `k`.

**Revisit when.** A program needs a keyed link handed to a callee that writes it whole: that
waits for the callee to learn the place's keys, a second form of it (C13's step 2).
Decided 2026-12-05 by the rules (`(B-Ref-Uniform)` with `(Col-Assign)`), building @PLN236 K6.
**Holds at:** `@C186` — `Parser::keyed_link_write` (`src/parser/collections.rs`, switch
`LOFT_NO_KEYED_LINK_WRITE=1`, the flag `Variables::is_keyed_link`); `keyed_link_refusal`
(`src/scopes/nested_ref_args.rs`); the `record-link-kind` refusal in the `&` bind lowering
(`src/parser/expressions.rs`, switch `LOFT_NO_RECORD_LINK_KIND=1`); `(Col-Assign)` in
[formal/collections.md](formal/collections.md), `(B-Ref-Repoint)` in
[formal/binding.md](formal/binding.md); guards: `tests/e1_code_set.rs` (`record-link-kind`), the
`loft-suite` cells `collections/Col-Assign/a-whole-write-through-a-link-to-a-keyed-element-keeps-its-key`,
`collections/Col-Assign/a-link-to-a-keyed-element-handed-to-a-callee-that-writes-it-whole-is-refused`
and `binding/B-Ref-Repoint/a-record-link-to-a-variable-re-pointed-to-a-keyed-element-is-refused`;
the @PLN236 probes `p3-field-links/element-link/c10j` `c10o`, `uncrossed/i10j`.
**Catalogue:** narrows `(Col-Assign)` · K6 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C187 — A call through a function value answers as the call it makes

**Decision.** A call through a function value hands its arguments to whatever the value holds,
so `(B-Ref-Reshape)`'s call half asks it what it asks a call by name.  Where the value can
hold one function — `g = spawn`, a lambda bound once — that function's facts answer: an
element and its container handed to a `g` that grows or removes from it are refused, as
`spawn(v[1], v)` is, and a `g` that only reads runs.  A closure disturbs what it captured as
it disturbs a parameter, so `g(v[1])` with `g` removing from a captured `v` is refused, unless
the element is dead where the closure disturbs `v` (the same liveness walk, on the closure's
body with its captures as variables).  Where the value can hold any function — a parameter of
the function making the call, a local given two, or one bind of it that names no function
(`g = noop; if c { g = p }`) — the call may grow or remove from every argument whose type
reaches a collection or a record field, and is refused for a reference the call itself hands
beside it: an element read (`f(v[1], v)`) or a `&` link.  A plain variable is
not such a reference: `(B-View)` already copies it where a call through a function value can
reach it, and its binding history (`acc = f(acc, x)` in a loop) is no alias.  **Why.** The
call half read `Value::Call` alone, so the same program through `g = spawn; g(v[1], v)`, a
lambda or a function parameter compiled and lost the callee's write, or landed it in the
next element after a removal — in silence (P3-D13; `f1`–`f4`, `s7`).  `(B-View)` already
says what the walk cannot see into counts as a write; this is its reshaping half.
A FUNCTION-VALUE PARAMETER holds what the program's calls hand it.  Where every call of its
function hands it a named function with nothing captured, or hands on a function-value
parameter of the caller's own that does the same (a forwarding cycle included), it holds one
of those functions and their facts answer, as for a local holding one.  The set is CLOSED only
when the program sees every call: a `pub` function, one from an interactive source (`<repl>`,
`<app>`, `<host>`), a function taken as a value, and a hand-over of a lambda with captures, a
local, a field or a call's answer leave it one that may hold any.  A private function's
callers are all in its own file, refused anywhere else.

**Revisit when.** A function type can say that a parameter is only read, which lets an unknown
callee hand an element and its container; or a program needs a keyed add inside a walk that
reads the walked element after it: a keyed add moves the element (`(B-Disturb)`), measured
— 500 adds lose the write through the walked record.
Decided 2026-12-06 by the rules (`(B-View)`, `(B-Ref-Reshape)`), building @PLN236 K6.
**Holds at:** `@C187` — the call half of `def_reshape_refusals`, `may_be_disturbed` and the
capture liveness in `param_dead_at_disturbance` (`src/scopes/reshape_refusals.rs`, switch
`LOFT_NO_FN_VALUE_RESHAPE=1`); `capture_view` (`src/scopes/disturbance.rs`); the closed
parameter in `FnParamTargets` (`src/scopes/fn_param_targets.rs`, switch
`LOFT_NO_FN_PARAM_TARGETS=1`, trace `LOFT_TRACE_FN_PARAM_TARGETS=1`); `(B-Ref-Reshape)`
in [formal/binding.md](formal/binding.md); guard: the `loft-suite` cell
`binding/B-Ref-Reshape/an-element-handed-with-its-container-through-a-function-value-is-refused`
and, for a parameter, `binding/B-Ref-Reshape/a-function-parameter-*`;
the @PLN236 probes `p3-field-links/element-link/f1`–`f4`, `s7`.
**Catalogue:** narrows `(B-Ref-Reshape)` · K6 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C188 — A plain parameter handed to a callee that writes it whole is rebound at the hand-off

**Decision.** Superseded by `(B-Ref-Source)` ([formal/binding.md](formal/binding.md), @PLN236
VP-R7): a plain parameter is never handed to a `&` parameter that can write it, so the hand-off
this entry gave a copy of its own is refused at the call, with the cure of declaring the
parameter `&`.  A `&const` parameter is no such hand-off: it cannot write the record.
**Why.** The copy kept `(F-ParamRebind)` (withdrawn:
[formal/calls-history.md](formal/calls-history.md)) only where nothing could tell it from the caller's
record, and needed four refusals for the paths where something could.  Refusing the hand-off
says the same thing at every site, with no copy point and no path analysis.

**Revisit when.** A program needs a plain parameter's record written whole by a callee and the
`&` cure does not express it.
**Holds at:** `@C188` — the argument form of `Parser::refuse_binder_link`
(`src/parser/binder_assign.rs`, the self-host's `refuse_binder_link`); guard: the `loft-suite`
cell `binding/B-Ref-Source/a-link-is-not-made-of-a-parameter-a-loop-variable-or-a-capture-refused`.
The copy it replaced: [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md#c188--a-plain-parameter-handed-to-a-callee-that-writes-it-whole-is-rebound-at-the-hand-off).
**Catalogue:** `(B-Ref-Source)` · step 8 of
[plans/236-feature-crossings](plans/236-feature-crossings/value-or-place-build.md) · @F21 (references)

## C189 — A growth moves its container's elements, not what they hold

**Decision.** Growing a container — an append, an insert, a keyed add — copies the bytes of its
elements, inline fields with them, and nothing else.  A place a further element read reaches
lies in a collection one of those elements holds, a record of its own (layout.md `(L-Ref)`: a
collection field is a record pointer), and the growth does not move it.  So a growth ends the
places ONE element read below the container — an element, a field of it, the slot of a
collection it holds — and leaves a `&` link or a view two or more element reads below alone:
`e = &c.teams[1].parts[1]; c.teams += [t]; e.n = 20` writes the element, and so does a callee
growing `c.teams` handed `c.teams[1].parts[1]` beside `c`.  A place grown at two depths ends
the places between them (`ContainerAt::deepest`).  A removal still ends every place below the
container, at any depth: it releases what the removed element owned.  **Why.** The refusal
said a container that outgrows its allocation moves every element, and refused a link into a
collection an element only points at — programs whose write lands (P3 probes `follow/n1`,
`element-link/c11a`; with the bound on, the matrix answered the hand-computed values on both
backends under strict stores and poisoning, and every control stayed refused).

**Revisit when.** A collection keeps the elements of a collection field inside its own bytes (a
fixed-size array field, a small-vector layout): a deeper place would then move with the
growth.  An out-of-line child (`(L-OutOfLine)`) is a record of its own as well, and a link
bound to it (`cur = &v[0].left`) keeps it across the growth for a read or a field write; a
whole write or a `null` through such a link writes the SLOT in the element, which moves, and
stays refused (`soundness/r02`, measured with five hundred appends).  A linked element type
(heap.md `(H-LongRef)`) keeps its records too, and is still ended: sparing it is a separate
change.
Decided 2026-12-06 by the rules (`(B-Disturb)`, layout.md `(L-Ref)`), building @PLN236 P3.
**Holds at:** `@C189` — `ContainerAt::deepest` and its merge (`src/scopes/disturbance.rs`),
`compose_param_at` (`src/scopes/places.rs`), the walk's `reach` (`shake_places_deeper`,
`shake_places_keyed_here`, `src/scopes/view_walk.rs`) and the call half (`arg_element_depth`,
`src/scopes/reshape_refusals.rs`); switch `LOFT_NO_GROWTH_REACH=1`; `(B-Disturb)` in
[formal/binding.md](formal/binding.md); guard: the `loft-suite` cell
`binding/B-Disturb/a-growth-leaves-a-place-inside-a-collection-an-element-holds`; the
@PLN236 probes `p3-field-links/follow/n1`, `element-link/c11a`.
**Catalogue:** narrows `(B-Disturb)`, `(B-Ref-Reshape)` · P3 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C190 — A removal proved after the walk's current element leaves its loop variable a view

**Decision.** A removal renumbers the positions after the one it removes (`(B-Disturb)`), so
it moves nothing of an element before it.  Where the compiler can see that a removal from the
walked vector lies after the walk's current element — `v.remove(k)` reached only where a
condition `x#index < k` (or `k > x#index`) held, as a loop's head test or an `if`, with neither
`k` nor `x#index` written since and no loop between the test and the removal that writes
either — that removal does not disturb the loop variable: it stays a view of its element and a
write through it lands (`while k > e#index { if v[k].t == e.t { v.remove(k) } k -= 1 } e.n +=
100` marks the element it walks).  Every other removal keeps `(I-Item)`'s copy: the index of a
removal is a run-time value, and the walk keeps no state to tell at run time.  **Why.** The
use case `follow/u1` — remove the later duplicates of the current element, then mark it — lost
its mark to the copy in every round, with an advice; @PLN236's ruling P3-R2 (C14, G2) wants the
loop variable to follow its element, and this is the part of it the compiler can prove
without a run-time test.

**Revisit when.** C13's step 4 lets the loop variable read the place the walk follows; this
proof then names the cases where that costs nothing.  A removal through a callee, or one
whose index is an expression (`v.remove(e#index + 1)`), is not proved yet.
Decided 2026-12-06 by the rules (`(B-Disturb)`, `(I-Item)`), building @PLN236 P3.
**Holds at:** `@C190` — `ProvenRemovals` (`src/scopes/index_proof.rs`) and
`ViewWalk::disturb_reshaped` (`src/scopes/view_walk.rs`); switch `LOFT_NO_INDEX_PROOF=1`;
`(I-Item)` in [formal/iteration.md](formal/iteration.md); guard: the `loft-suite` cell
`iteration/I-Item/a-removal-proved-after-the-current-element-leaves-the-loop-variable-a-view`;
the @PLN236 probe `p3-field-links/follow/u1`.
**Catalogue:** narrows `(I-Item)` · P3 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C191 — A link to an element follows it across an append in its frame

**Decision.** An append copies its container's elements to a new allocation and changes no
position, so a `&` link bound by a projection of element and field reads — `c = &v[1]`, `e =
&c.teams[1].parts[k]`, `p = &v[0].hq` — over locals not written since names its element again
when that projection is evaluated again.  The compiler binds the link again right after each
append in the link's own frame that it can follow, and a write through the link lands: `e =
&v[1]; v += [x]; e.n = 20` sets the element it named.  It follows an append made inline by a statement that does not itself name
the link, under a link no other event has ended; inside an `if` a bind holds where both arms
agree on its projection, and a bind made in a loop body does not cross its back edge or exit.
An integer local the projection reads that is written after the bind is read from a copy the
compiler takes at the bind (`k = 1; e = &v[k]; k = 2; v += [x]` names `v[1]`).  A loop's
appends are each followed in the body, so a use at the top of the next turn reads the element
too; the body is walked a second time whenever a link it shakes is still shaken at its end,
so a growth no re-bind follows still meets the next turn's uses.  Every other disturbance
under a live link stays refused, as `(B-Ref-Reshape)` says: a new value, an index the
compiler does not evaluate again (a call, a field of a record), and a growth inside a callee
its by-index form cannot follow; a refusal names the event that ended the link, not an append
before it that was followed.  An INSERT by position is followed where it is a statement of its
own in the bind's block, or in an arm of an `if` or a block of its own under it, into the vector the link names a whole element of, and reads nothing
of the link (C13 step 1): the position moves one up where the insert lay at or before it, an
insert outside the vector moves nothing, and the link is bound again after the new element is
written; in a callee's by-index form the same insert is followed, so the call runs (C193).  A REMOVAL by position is followed where it
is a statement of its own in the bind's block, or in an arm or a block under it, from the vector the link names an element
of, or a record field of one (C13 step 5): the link's position is a local the compiler writes beside the bind, taken one
down where the removal lay before it, and where the removal takes the link's own element that
element (for a field link, the field's record) is first copied into a keep the frame owns, which the link then names — it can be read
and changed, and the changes land nowhere (C14, the owner's G2).  A link bound by a LITERAL
KEY (`e = &b.by["two"]`, a `hash`, `sorted` or `index`) follows an add the same way: the key
still names its element after the add is filed, so the compiler binds the link again after the
filing, where the add writes its key with a literal that differs from the link's and reads
nothing of the link before it is filed.  An add under the link's own key replaces the element
(C14: the link keeps the replaced one) and a key no literal states proves nothing, so both stay
refused.  Each keep is null from the
function's entry and released at its end, whether a removal filled it or not.  A followed
removal ends the bind — after an `if`, where either arm followed one — so a later event under
the link is refused; a move in a loop under the bind is not followed, since the loop can run it
again after the bind ended.  Nothing is tested at run time; the copy of
an index is a local the compiler writes.  **Why.** @PLN236's
ruling P3-R2 (*a link follows its element*) and C13's step 1: the use case — spawn an element,
then update the current one through its link (`element-link/c1a`, `c8a`) — was refused in every
round, and the owner's direction is that an append under a link costs nothing at a use.

**Revisit when.** A growth inside a callee is followed by C193; a removal inside a callee waits
on the variant registry (@PLN239 P4).  A removal under a link to a vector field of an
element has no record to keep and stays refused.  A link bound by a place return or
to an out-of-line child is not a projection the compiler evaluates again, and stays refused.
Decided 2026-12-06 by the owner's ruling P3-R2 (C13 step 1), building @PLN236 P3.
**Holds at:** `@C191` — `scopes::link_reaim` (`src/scopes/link_reaim.rs`, run by
`Parser::check_reshape_under_reference` before the refusal; the removal's fix-up
`removal_fixups`, the insert's `insert_fixup`) and `ViewWalk::link_reaims` /
`followable_links` / `followable_removal_links` / `followable_insert_links`
(`src/scopes/view_walk.rs`); switch `LOFT_NO_LINK_REAIM=1`;
`(B-Ref-Reshape)` in [formal/binding.md](formal/binding.md); guard: the `loft-suite` cells
`binding/B-Ref-Reshape/a-link-follows-its-element-across-an-append-in-its-frame` and
`…/a-link-follows-its-element-across-a-removal-or-an-insert-in-its-block`, by key
`…/a-link-by-key-follows-its-element-across-an-add-under-another-key` and its refusal twin
(`keyed_follow`); the @PLN236 probes `p3-field-links/element-link/c1a`, `c8a`, `s9`, `c10c`.
**Catalogue:** narrows `(B-Ref-Reshape)` · P3 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · @F21 (references)

## C192 — On a list, a removal through a link is the word `#remove`

**Decision.** On a LIST node — a struct with exactly one field of its own kind — a removal
through a `&` link is written `l#remove`, and the whole write `l = l.next` from a field path
that starts at the link itself (`l.next`, `l.next.next`) is a compile-time error naming both
cures: `l#remove` to remove, `l = &l.next` to step.  `l#remove` is that unlink: the place the
link names takes `l.next`, and the link still names that place.  On a tree, `slot =
slot.right` stays, since it says which child takes the place, and `#remove` on a tree link is
refused.  A plain local or a by-value parameter (`cur = cur.next` with no `&`) walks and is not
touched; nor are `l = null`, `l = L { … }` and a field write `h.next = h.next.next`.
**Why.** The owner's C16 ruling (@PLN236): the step `l = &l.next` and the unlink
`l = l.next` differ by one `&` that may stand far from the line, and on a list the unlink drops
nothing the `walk-or-write` lint can see, so a forgotten `&` emptied a list in silence (the
probes `step/s1`, `s2`, `s5`, `s6`: a sum that consumed its list, an insert that dropped the
front).  Every loop that slips is also one someone could mean, so no warning can tell them
apart; a word for the removal can.  `#remove` already means "take the item I stand on out of
what holds it" on a loop variable and a cursor.  It lowers to the inline unlink, which is
measured 9–13% cheaper than a helper call wrapping it.  A
deliberate break: the published libraries and games held no such write; eight sites in five
test programs were rewritten.
**Holds at:** `@C192` — `Parser::refuse_list_unlink` and `Parser::remove_through_link`
(`src/parser/list_unlink.rs`), the hook in `Parser::iter_op` (`src/parser/collections.rs`),
`Data::list_link_field` (`src/data/fields.rs`); `(I-Remove)` in [formal/iteration.md](formal/iteration.md)
and `(B-OutOfLine)` in [formal/binding.md](formal/binding.md); guards: the `loft-suite` cells
`iteration/I-Remove/a-remove-on-a-list-link-unlinks-the-node-it-names` and
`binding/B-OutOfLine/a-whole-write-of-a-list-link-from-its-own-path-is-refused`; the @PLN236
probes `p3-field-links/remove/` and `step/`.
**Catalogue:** C16 of [plans/236-feature-crossings](plans/236-feature-crossings/README.md) ·
@F21 (references)

## C193 — An element handed with its container follows it across the callee's growth or removal

**Decision.** A call that hands a callee an element and the container it lives in — `spawn(v[1],
v)`, `add(c.teams[1].parts[1], c)` — where the callee only appends to that container, calls the
callee's BY-INDEX form: a second compiled body that takes the element's indices where it took
the element, binds the link `e = &all[i]` on entry, and is otherwise the callee.  A growth keeps
every position, so the in-frame rule (C191) then binds the link again after each append in the
callee, and every write lands in the caller's element.  The call names one body, chosen at
compile time from the definition and the call's shape; nothing is kept or tested at run time.
The forms are closed under the calls they make, so a link handed on to a second callee, or to
the callee itself (recursion), follows too, and a function value that holds one named function
with nothing captured (@C187) calls that function's form by name.  In a frame, a link open
across a call follows the call the same way where the callee, and everything it calls, changes
collections only by appending.  A callee's own call through a function value counts as the
same call does in a frame (@C187): a value holding one function answers with that function's
facts, a closure's captures included, so its growth is followed too; a value that may hold any
is taken to grow or remove from every heap value it is handed, and the refusal names that
hand-over.  A call is rewritten only where the refusal reads it as a hazard,
so a form exists only where a call names it; a form whose own body would still be refused is
withdrawn and the call keeps its refusal.  An insert by position the callee makes as a
statement of its own block, or of an arm under it, is followed in the form as in any frame
(@C191), so its call runs.
A call handed an element and the container the callee REMOVES from takes the form too (C13
step 5): the removal is then a move in the form's own frame, followed as in any (@C191), and
where it takes the element itself the callee's link names the kept copy (C14).
Refused as before: a move in a loop or made by a function the callee calls, a
move after a followed removal, a container the callee gives a new value, a keyed add under a key no literal states, a lambda with
captures, and a link the caller bound itself and hands on.  **Why.** @PLN236 C13 step 2 (the
owner's direction P3-R2, *a link follows its element*): the use case — an entity that spawns
another and then updates itself (`element-link/c2a`) — was refused in every round, and growth
in a callee is the common way it is written.

**Revisit when.** A keyed element across a callee's add under a computed key, and a container
the callee gives a new value, are the next reach (`element-link/c10h`, `s6`); both need a
design that keeps the no-run-time-test rule.  A removal inside a callee waits on C13 step 5's
callee half.
**Holds at:** `@C193` — `scopes::by_index` (`src/scopes/by_index.rs`, run by
`Parser::check_reshape_under_reference` before the re-aim, `withdraw_refused` after it), the
hazards `def_reshape_hazards` (`src/scopes/reshape_refusals.rs`), a callee's calls through a
function value `disturbance::through_fn_values` (`src/scopes/disturbance.rs`), and the in-frame half
`link_reaim::callee_appends_only` with `ViewWalk::disturb_via_calls` (`src/scopes/view_walk.rs`);
the twin tag `Assumption::ByIndex`; switch `LOFT_NO_BY_INDEX=1`, reasons
`LOFT_BY_INDEX=report`; `(B-Ref-Reshape)` in [formal/binding.md](formal/binding.md); guards:
the `loft-suite` cells
`binding/B-Ref-Reshape/an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal`,
`…/an-element-handed-with-its-container-to-a-callee-it-cannot-follow-is-refused` and
`…/a-callee-that-hands-its-container-to-a-function-value-it-cannot-see-into-is-refused`; the
@PLN236 probes `p3-field-links/element-link/c2a`–`c2h`, `c11c`, `s5`, `s7`, `x7`.
**Catalogue:** narrows `(B-Ref-Reshape)` · C13 step 2 of
[plans/236-feature-crossings](plans/236-feature-crossings/README.md) · step 3 of
[@PLN239 P4's variant registry](plans/239-runtime-lifetime-removal/p4-variant-registry.md) ·
@F21 (references)

## C194 — A name that views a place is not assigned; only `&` writes its place

**Decision.** A whole write (`=`) to a name that VIEWS a record living elsewhere — a loop
variable, a pattern capture (an `is` capture included), a by-value parameter — is refused, for
every type: the message names the binder and the cure.  A new value takes a name of its own
(`next = …`); a loop variable's element is replaced through its collection
(`v[x#index] = …`, or `l = &c[x.k]; l = …` for a keyed one); a parameter that should replace
the caller's value is declared `&`.  A local BOUND from such a name is the local's own: a whole
write to it rebinds it and leaves the place, and an update whose target is such a local is built
apart and bound.  Only a `&` name — a link, a `&` parameter — writes its place.  A compound
write (`p += q`) and a part write (`p.f = …`) are not whole writes and stay: they write the
place the name was handed, as `(Op-Compound)` states.  **Why.** The owner's ruling P4-R1
(@PLN236 P4, *"A plain name rebinds, only & writes its place"*) and the value-or-place ruling
VP-R1 that sharpened it: a write that may land in the place or may not is a question the reader
cannot answer from the line, so the line that would ask it is refused, and `&` stays the only
spelling of "write the place" (P2-R1).

**Revisit when.** A consumer program needs a whole write to a binder that neither cure
expresses without a second walk of its collection.
**Holds at:** `@C194` — `Parser::refuse_binder_assign` (`src/parser/binder_assign.rs`, the
self-host's `refuse_binder_assign` in `selfhost/src/el_ex_assign.loft`), and the same binders never made a
link whole, `Parser::refuse_binder_link` (`(B-Ref-Source)`, the self-host's `refuse_binder_link`), the `&` base and destination of an
update in `parse_object_update` (switch `LOFT_NO_UPDATE_THROUGH_LINK`); `(I-LoopNoAssign)` in
[formal/iteration.md](formal/iteration.md), `(P-CapNoAssign)` in [formal/binding.md](formal/binding.md),
`(F-ParamNoAssign)` in [formal/calls.md](formal/calls.md); guards: the `loft-suite` cells
`iteration/I-LoopNoAssign/a-loop-variable-is-not-the-target-of-an-assignment-refused`,
`…/a-new-value-takes-a-name-of-its-own-or-the-element-is-replaced`,
`binding/P-CapNoAssign/a-pattern-capture-is-not-the-target-of-an-assignment-refused`,
`…/a-new-value-takes-a-name-of-its-own-or-the-subjects-field-is-written`,
`calls/F-ParamNoAssign/a-parameter-is-not-the-target-of-an-assignment-refused`,
`binding/B-Copy/a-whole-write-to-a-plain-name-rebinds-it-and-leaves-the-place`,
`…/an-update-whose-base-is-a-link-reads-and-writes-the-record-it-links`,
`…/an-update-bound-to-a-link-parameter-copies-into-its-callers-record`,
`binding/B-Ref-Source/a-link-is-not-made-of-a-parameter-a-loop-variable-or-a-capture-refused`,
`…/a-link-is-made-of-a-local-a-part-or-a-link`.
**Catalogue:** `(F-ParamNoAssign)`, `(I-LoopNoAssign)` and `(P-CapNoAssign)` · P4-R1 and VP-R1 of
[plans/236-feature-crossings](plans/236-feature-crossings/value-or-place-build.md) · @F21 (references)

## C211 — A closure made in a loop is not kept past its pass where every pass shares a closure it calls

**Decision.** A closure built in a loop that captures another closure `x` takes a copy of `x`
where `x` captures plain values it does not write.  Where it cannot — `x` holds a collection, a
record, another closure or a value it changes, or a call answered it — storing the built closure in
a variable from outside the loop is refused, and so is returning it from a loop that gives `x`
another closure.  Calling it in its own pass, returning it where `x` stays what it was, and a
closure the caller passed in are untouched.
**Why.** Every pass and the frame share `x`'s record, so who releases it last was a fact of the
run: such programs released it twice or answered wrong.  Telling the cases apart needs a count or
a store compare at run time, which loft does not take on ([RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md)).
The rule is wider than the failures: storing one build and leaving the loop with `break` ran, but
two such loops did not, and neither did a store on any pass but the first.
**Revisit when.** A real program must keep such a closure and cannot write what `x` does inside it.
Decided 2026-12-23 (the owner, on loft#2961).
**Holds at:** `@C211` — `src/scopes/kept_closure.rs` (the refusal, run from `reshape_refusals`),
`src/scopes/capture_copy.rs` (the copy); `(L-CapKeep)` in [formal/closures.md](formal/closures.md);
switches `LOFT_NO_KEPT_CLOSURE_REFUSAL=1`, `LOFT_NO_CAPTURED_CLOSURE_COPY=1`; guards: the
`loft-suite` cells `closures/L-CapOwn/2961b-*`, `2961c-*` and its control `2961d-*`.
**Catalogue:** narrows `(L-CapKeep)` · `(L-CapOwn)` · `(L-CapHeap)`
