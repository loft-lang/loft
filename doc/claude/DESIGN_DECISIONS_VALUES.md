<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Design decisions — values, null and arithmetic

The entries of the [decision register](DESIGN_DECISIONS.md) about what a value is: the null model, integer and float arithmetic, equality, literals and type names.  Each states
the decision, its reason and what would reopen it; its **record** link opens the question, the
trade-offs and the evidence in [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md).

---

## C54.D — Rust-style numeric literal suffixes

**Decision.** No width suffixes (`34u8`, `100i32`); the width comes from the binding or
parameter type, or from `34 as u8`.  The one integer suffix is `l` (`123l`, an `i64`) and the
decimal ones are `f` (`single`) and `d` (`float`): the 32-bit regime makes a plain literal 32-bit
and a program on a 32-bit target needs a 64-bit literal without a binding (@PLN204,
[WIDTH32.md](WIDTH32.md)).  **Why.** Context typing already covers every common case;
suffixes would add lexer ambiguity and put the intent on the literal instead of the binding.

**Revisit when.** A real program needs a literal-size distinction `as <T>` cannot express
reasonably ("Rust does it" is not evidence).  Decided 2026-04-13 — [record](DESIGN_DECISIONS-history.md#c54d--rust-style-numeric-literal-suffixes).
**Holds at:** `@C54.D` — `loft-suite/attic/scripts/a-declined-form-is-refused-with-its-cure.loft` (the refusal names the cure).
**Catalogue:** @F4 (width integers), @F5 (type conversions — `as`).

## C64 — Tuple struct-ref elements use MOVE semantics (not copy + null)

**Decision.** A destructured tuple member binds as its TYPE
binds: a plain struct member is a VIEW of the tuple's member (formal/binding.md `(B-View)` — a
struct-typed projection names an interior place), a collection or `text` member is a COPY
(`(B-Copy)`), and a `value struct` member a value.  The tuple stays whole; nothing moves.
**Why.** After `(a, _) = t`, `t` is still read and a write through `a` reaches `t.0`.

**Revisit when.** `(B-View)` changes.  Decided 2026-05-11, superseded 2026-09-28 — [record](DESIGN_DECISIONS-history.md#c64--tuple-struct-ref-elements-use-move-semantics-not-copy--null).
**Holds at:** `@C64` — `loft-suite/attic/scripts/a-tuple-member-destructures-as-its-type-binds.loft`; `tests/tuple_matrix.rs` (the `e5_*` struct-ref cells).
**Catalogue:** @F11 (tuples).

## C65 — Tuple "structure value" element type folded into reference (E5 = E6)

**Decision.** A tuple element of a plain struct type is a reference to a record (E5), and of a
`value struct` type a value (E6): destructuring, projecting or copying the tuple gives an
independent value, on both backends.  **Why.** `value struct` (@PLN101) is loft's by-value struct.

**Revisit when.** Never for the fold; it no longer applies.  Decided 2026-05-11, superseded
2026-09-28 — [record](DESIGN_DECISIONS-history.md#c65--tuple-structure-value-element-type-folded-into-reference-e5--e6).
**Holds at:** `@C65` — `loft-suite/attic/scripts/a-tuple-member-destructures-as-its-type-binds.loft`.
**Catalogue:** @F11 (tuples).

## C69 — only a value whose type has a `?` becomes a `boolean` by itself

**Decision.** Where a `boolean` is wanted — a condition, `!`, `&&`, `||`, a `boolean` slot — a value
whose type has a `?` asks "is it there?".  A value without one is refused, with the test to write:
`x != 0`, `len(x) > 0`, `x != null`.  Boolean `!` negates, with `!null == true`.
**Why.** The conversion exists to detect null.  Read on any other value it looks like a test of the
value (`if count`, `if !handle`) and is one of nothing: `0`, `""` and `[]` are all there.  The type
says which of the two a reader has.

**Revisit when.** Consumers' programs show a kind of value whose written test is wrong or cannot be
written.  Replaces the null test on every type — [record](DESIGN_DECISIONS-history.md#c69--only-a-value-whose-type-has-a--becomes-a-boolean-by-itself).
**Holds at:** `src/parser/truth.rs`, `loft-suite/rules/operational/E-Truthy/3225-a-value-without-a-question-mark-is-no-test-refused.loft`.
**Catalogue:** @F37 (operators — unary `!`), @F1 (null model).

## C73 — `boolean` is three-state (false / true / null); `==` is raw, truthiness coerces

**Decision.** A `boolean` is one byte: `false` = 0, `true` = 1, `null` = 255, kept distinct
everywhere a boolean lives.  `==` and `!=` compare the raw value, so `null == false` is `false`
and `b == null` is the null test; `if`, `while`, `!`, `&&` and `||` treat null as false; `??`
tests for null, so `false ?? x` stays `false`.  **Why.** This is exactly what `integer` already
does (`0 == null` is `false`); coercing inside `==` would make boolean the one inconsistent type.

**Revisit when.** Never, short of a change to the in-band null model.  Decided 2026-06-10 — [record](DESIGN_DECISIONS-history.md#c73--boolean-is-three-state-false--true--null--is-raw-truthiness-coerces).
**Holds at:** `tests/scripts/292-pln17-three-state-boolean.loft`.
**Catalogue:** @F3 (scalar types — boolean), @F1 (null model).

## @PLN116 — the `x?` default-fallback operator + enum-field non-null soundness

**Decision.** Postfix `x?` (tightest precedence) yields `x`, or the type's default when `x` is
null; `a ?? b?` parses as `a ?? (b?)`.  One predicate decides "T has a default" for both `x?`
and an omitted field in `S{}`, a field a text parse leaves out, and a value a loader fills.
Every enum has a default: its first variant, or the first one whose own fields have defaults; an
optional one (`Color?`) defaults to null.  **Why.** One enum has one default wherever it is
asked, and an old text or store stays readable without a routine.  An enum's 0 is its null, so
the default is written as a variant's tag, never as zero.

**Revisit when.** An enum can nominate its own default variant — an additive extension, not a
change to this rule.  Decided before contract 1 — [record](DESIGN_DECISIONS-history.md#pln116--the-x-default-fallback-operator--enum-field-non-null-soundness).
**Holds at:** [plans/116-default-fallback-operator/](plans/116-default-fallback-operator/README.md).

## C85 — Overflow arithmetic types NON-null; the game keeps running (don't force `integer?` on every `*`/`+`/`-`)

**Decision.** `a*b`, `a+b` and `a-b` on `integer` type non-null; an overflow yields the null
sentinel at run time and execution continues — no trap, no wrap.  The reachable-fault operations
(`/`, `%`, `v[i]`, `s[i]`, text→integer parse) stay `τ?`.  A value equal to the sentinel
(`i64::MIN`, computed or read as data) reads as null; that collision is accepted.  **Why.**
`integer?` on the ubiquitous `*`/`+`/`-` would tax every expression for a fault players never hit; a
detectable null beats a plausible wrapped value.

**Revisit when.** No trigger recorded; the wide-`integer` sentinel is part of the contract-1
freeze, and narrow declared ranges follow [@C127](#c127--a-narrow-type-without--has-no-null-an-unfitting-value-takes-the-types-default-and-says-so).  Ratified 2026-07-13 — [record](DESIGN_DECISIONS-history.md#c85--overflow-arithmetic-types-non-null-the-game-keeps-running-dont-force-integer-on-every--).
**Catalogue:** @F38 (arithmetic safety), @F1 (null model). Refines [@C80](DESIGN_DECISIONS_FAILURE.md#c80--the-spreadsheet-fault-model-nothing-stops-a-running-calculation) and the @PLN25 `(N-Div)`/`(N-Arith)` rules (formal/types.md § DN3).

## C90 — Each nullable scalar reserves ONE bit-pattern for null (the in-band sentinel residual; accepted, frozen)

**Decision.** Each nullable scalar keeps one in-band reserved value, frozen with contract 1:
`integer` `i64::MIN`; narrow widths their top stored value (`u8?` → `255`); `boolean` `255`;
`character` codepoint `0`; `float`/`single` a reserved `NaN` (`±inf` are real values).  References
(`nullref`) and structs in a vector (`__nullable<S>`) are out-of-band.  A `τ?` is as wide as `τ`;
its reserved value cannot be stored as data.  **Why.** A tagged representation would widen every
`τ?`, un-densify `vector<τ?>` and reopen the layout to win back one extreme value per type; the
collision sites are guarded.

**Revisit when.** No trigger recorded; frozen with contract 1.  Decided 2026-07-13 — [record](DESIGN_DECISIONS-history.md#c90--each-nullable-scalar-reserves-one-bit-pattern-for-null-the-in-band-sentinel-residual-accepted-frozen).
**Catalogue:** @F1 (null / Optional), @F3 (scalar types), @F4 (width integers). Closes the @PLN102 pre-freeze [null-model keystone](plans/102-stability-contract/keystone-null-model.md) (option B); the sibling of [@C85](#c85--overflow-arithmetic-types-non-null-the-game-keeps-running-dont-force-integer-on-every--) (overflow yields the sentinel) and [@C80](DESIGN_DECISIONS_FAILURE.md#c80--the-spreadsheet-fault-model-nothing-stops-a-running-calculation) (the spreadsheet model).
**Holds at:** `loft-suite/attic/scripts/pln102-null-residual-golden.loft`.

## C91 — `==` compares content for every type, cycles included; `&a == &b` asks identity

**Decision.** `==`/`!=` compare CONTENT for every type — scalars, `text`, `struct`, `value struct`,
vectors, tuples, keyed collections — recursively through what the value owns and through
`reference<T>`, and terminate on cyclic values (a pair met again while it is being compared counts
as equal).  Identity is asked in the source: `&a == &b` / `&a != &b` compare whether both name the
same record; `&` on only one side is refused, and a scalar or `text` has no record to name.  That
two operands are one record is only the fast path of content equality, never its meaning, and a
`value struct` is a layout choice with the same `==`.  Key comparison and hashing in keyed
collections agree with `==`.  No `===`.  **Why.** Every variable is its own value (@C86), so an
identity `==` would answer by where a value is stored.  What `==` means is
decided by what is written; how fast it is, by the compiler.

**Holds at:** `@C91` — `./scripts/idx tag:@C91`: the `tests/scripts/c91-*.loft` guards (content,
collections, vectors, identity, keys, generics) and `tests/store_content_eq.rs`, both backends.

**Revisit when.** A consumer's content comparison costs more than it can carry and it truly asks
identity — the cure is `&a == &b`, not a cheaper `==`.  Decided 2026-07-13, content everywhere
and `&a == &b` 2026-09-28 (owner) — [record](DESIGN_DECISIONS-history.md#c91---is-value-by-value--reference-by-identity-bounded-never-a-reference-chase--reserved-for-opt-in-deep-equality).
**Catalogue:** @F1 (null / equality), @F2 (operators). Sibling of [@C86](DESIGN_DECISIONS_OWNERSHIP.md#c86--whole-value-heap-binds-copy-aliasing-is-a-last-use-elision-the-rustc-rule) (whole-value copy) and [@C90](#c90--each-nullable-scalar-reserves-one-bit-pattern-for-null-the-in-band-sentinel-residual-accepted-frozen) (the in-band sentinels).

## C94 — Integer `/` truncates toward zero and `%` takes the dividend's sign; `floor_mod` is the wrap-around helper

**Decision.** Integer `/` truncates toward zero (`-7 / 2 == -3`) and `%` takes the dividend's
sign (`-7 % 2 == -1`), so `a == (a / b) * b + a % b`; division by zero is null.  The wrap-around
case is `x.floor_mod(n)`, landing in `[0, n)` for a positive `n` (`(-1).floor_mod(3) == 2`).
**Why.** `/` and `%` are a matched pair, so the choice is which `/` is least surprising; cyclic
indexing is a distinct operation, and naming it makes the wrap visible at the call site.

**Revisit when.** No trigger recorded; the operator convention is frozen with contract 1.
Decided 2026-07-15 — [record](DESIGN_DECISIONS-history.md#c94--integer--truncates-toward-zero-and--takes-the-dividends-sign-floor_mod-is-the-wrap-around-helper).
**Catalogue:** @F2 (operators) / math. Fixes the sign convention for negative integer division at contract 1 — the one place a language must *pick* (C, Rust, Go, Java, JS truncate; Python, Ruby floor). Both are legitimate; the freeze needs one named default.

## C103 — `int` / `str` / `bool` are suggested, never legal (no cross-language type aliases)

**Decision.** `int`, `str`, `string`, `bool`, `u64`, `f32`, `char`, `double` and `long` stay
undefined; the error names the loft type (`data::builtin_type_alias`, a table, since edit
distance cannot reach these).  `i64` and `f64` are legal: they are the 64-bit spellings a
`#width 32` file needs, where `integer` is an `i32` and `float` a `single` (@PLN204,
[WIDTH32.md](WIDTH32.md)); elsewhere they are `integer` and `float`, `i64::MIN` still the null.  **Why.** Full-word type names mean fewer acronyms for a
newcomer and a small nudge against annotations inference makes pointless; an alias is permanent
surface after contract 1; and the lookalikes are not identities (`integer` excludes `i64::MIN`, the
null sentinel), which a suggestion tolerates and an alias would make silent.

**Revisit when.** Evidence that the suggestion is not landing — people hitting it repeatedly, not
once.  Decided 2026-07-24 — [record](DESIGN_DECISIONS-history.md#c103--int--str--bool-are-suggested-never-legal-no-cross-language-type-aliases).
**Holds at:** `tests/parse_errors.rs::t03_cross_language_type_aliases_suggest`.

## C119 — a tuple type is never nullable; a tuple that arrives absent is a present tuple of null members

**Decision.** A written `(τ, τ)?` is refused, naming its cures.  Wherever absence is synthesised
for a tuple, the answer is the present tuple of null members:
`optional((τ₁, …, τₙ)) ≡ (τ₁?, …, τₙ?)`.  **Why.** A tagged tuple layout would be re-asserted by
every tuple function and emitter, each a place to misread bytes silently; a tuple has no faithful
document form, so "every member null" is the natural reading of absence.

**Revisit when.** A consumer shows "absent tuple" and "tuple of nulls" carry different information.
Decided 2026-09-07 (loft#1423, loft#1451) — [record](DESIGN_DECISIONS-history.md#c119--a-tuple-type-is-never-nullable-a-tuple-that-arrives-absent-is-a-present-tuple-of-null-members).
Holds at `(T-Absent)`, [formal/tuples.md](formal/tuples.md).
**Catalogue:** @F1 (null model), @F (tuples).

## C120 — Integer arithmetic on native stays sentinel-aware after a fault; the non-null proof does not close over `+`, `-`, `*`

**Decision.** `+`, `-` or `*` over non-null operands is not proven non-null, so after an overflow
native carries null exactly as the interpreter does.  A plain operator is emitted only where a fact
established BEFORE the arithmetic rules out a fault (`(R-Range)`, `(R-GuardedChain)`,
`(R-BoundedNest)`), or where a fault flag rules it out AFTER a speculative run whose only
effect is on locals that are restored before the exact statement reruns (`(R-FaultFlag)`).  A published library always keeps the checks; a check-free release pass for a
game with fault-free checked runs may come, never as a default.  **Why.** A rewrite must leave every
observable value as the interpreter answers it, faults included.

**Revisit when.** Nothing reopens it; the successor is a range proof.  Decided 2026-09-15 — [record](DESIGN_DECISIONS-history.md#c120--integer-arithmetic-on-native-stays-sentinel-aware-after-a-fault-the-non-null-proof-does-not-close-over----).
Holds at [NATIVE.md § Optimisation tiers](NATIVE.md#optimisation-tiers--semantics-runs-performance-lanes-shipped-binaries).

## C127 — A narrow type without `?` has no null: an unfitting value takes the type's DEFAULT, and says so

**Decision.** A declared narrow range without `?` (`limit(lo, hi)` and the aliases
`u8`/`i8`/`u16`/`i16`/`u32`) has no null: an unfitting value takes the type's DEFAULT — zero where
the range holds it, else the bound nearest zero — for a local, field, element, parameter and return
alike.  Where the author can be made to choose, the narrowing is refused (`?`, `?? d` or `as T?`
cures it) — a local, a parameter, a field, an element, a cast; two shapes take the default and
carry the advice `narrow-fallback`: a compound step (`x += 10`), and the number a comprehension
gives to a list (`v: vector<u8> = [for i in 0..2 { n + i }]`, loft#3575) — advice, because the
default IS the promised answer (the two-tier rule).  Plain `integer` and `i32` keep @C85's sentinel — a
PRAGMATIC exemption, not a line to extend.  **Why.** Null-on-overflow depended on whether the range
left a spare code, so two non-nullable declarations behaved oppositely.

**Revisit when.** The `i32` exemption's cost changes (a program needs the full 32-bit range); that
clause is one predicate.  Decided 2026-09-23 — [record](DESIGN_DECISIONS-history.md#c127--a-narrow-type-without--has-no-null-an-unfitting-value-takes-the-types-default-and-says-so).
**Catalogue:** @F4 (width integers), @F1 (null model). Refines [@C85](#c85--overflow-arithmetic-types-non-null-the-game-keeps-running-dont-force-integer-on-every--) at the narrow end and settles `formal/types.md` `(N-Reserve)` against `(E-Uncomp-NN)`.
**Holds at:** `@C127` — `./scripts/idx tag:@C127`; `IntegerSpec::non_null_reads_null`;
`loft-suite/attic/scripts/1615-every-narrow-slot-answers-the-types-default-for-an-unfitting-value.loft`.

## C129 — No opt-in to the processor's arithmetic (no machine-dependent scope or type)

**Decision.** No declaration, scope, type or mode licenses wrapping integers or IEEE `inf`/`NaN`
as values; the sentinel checks are the semantics.  A check is retired only where the compiler
PROVES the value cannot be the sentinel.  The one opening kept is @C120's evidence-licensed
release tier.  **Why.** Machine-dependent arithmetic makes one program answer differently per
target, silently; a value-range proof is portable by construction.

**Revisit when.** Never for the machine-dependent form.  Decided 2026-09-08, amended 2026-09-15
(renumbered from a duplicate @C67) — [record](DESIGN_DECISIONS-history.md#c129--no-opt-in-to-the-processors-arithmetic-no-machine-dependent-scope-or-type).
**Catalogue:** @F38 (arithmetic safety).

## C139 — A tuple IS a record; foreign data is value-const and never presented as writable

**Decision.** A tuple is a record whose fields are named `0` … `n`: its layout is that record's,
each member is what a field of its type is, and a `&` link names a member as it names a field.
It may live on the stack.  Stored, it packs like any record, largest alignment first, which
changes neither a member's name (`t.0` stays the written first member) nor the text a tuple
prints as.  A native representation — a struct of native types in the compiled target's own
order — is an optimisation derived from the record layout, kept only where no program can tell
it apart.  FOREIGN data — any structure whose bytes loft does not own: a native library's text,
record, tuple or vector, a mapped file — presents as an ordinary loft type that is value-const
(`const T`, declared by its producer).  It is read in place, whole or in parts, without a copy;
a `&` link to a part is a read-only view; every write is a compile-time error whose cure is a
copy (`c = t.0 + "!"`).  **Why.** One layout for a tuple wherever it lives leaves nothing to
special-case in a link, a copy or a release, and a compiled target still gets its own
representation where it is unobservable.  A library's string read without being copied into loft's structure is the
point of foreign data, and making it value-const reuses a check loft already has, at compile
time, instead of a runtime refusal (@C80).

**Revisit when.** A foreign producer needs its data written in place by loft.  Decided
2026-10-06 (loft#1875, loft#1897, loft#1898) — [record](DESIGN_DECISIONS-history.md#c139--a-tuple-is-a-record-foreign-data-is-value-const-and-never-presented-as-writable).
Holds at `(T-Record)`, [formal/tuples.md](formal/tuples.md), `(L-Tuple)`,
[formal/layout.md](formal/layout.md), and `(Const-Foreign)`, [formal/binding.md](formal/binding.md);
the guards land with loft#1875, loft#1897 and loft#1898.

## C143 — A rendered record shows its null fields

**Decision.** A record's rendering lists every field it declares, a null one included:
`Point { x: 3, y: null, label: null }` renders `{x:3,y:null,label:null}`, and under `:j`
`{"x":3,"y":null,"label":null}`.  Nested records and records inside a vector follow the same
rule; inside a record every null is the word `null` (JSON `null` under `:j`).  The fields left
out are only the ones that are not values of the record — a variant's `enum` discriminator, an
internal `#`-named field, a secondary view of records a sibling field owns.  There is no switch.
**Why.** A rendering that drops a null field cannot be told apart from one whose type has no such
field; every common language's debug print lists null fields, and most JSON libraries write
`"key":null` by default.

**Revisit when.** A consumer needs the compact form — the answer is an opt-in, never a change of
the default.  Decided 2026-10-08 (owner) — [record](DESIGN_DECISIONS-history.md#c143--a-rendered-record-shows-its-null-fields).
**Holds at:** `@C143` — `./scripts/idx tag:@C143`: the record walker (`src/database/format.rs`,
both backends render through it), `formal/formatting.md` `(F-Render-Fields)`, guard
`loft-suite/rules/formatting/F-Render-Fields/a-record-renders-its-null-fields.loft`.
**Catalogue:** @F1 (null model) · `formal/formatting.md` `(F-Render)`.

## C156 — Every float-text conversion rounds correctly, an exact tie to the even digit

**Decision.** A float or single becomes text, and text becomes a float, by one rule on every
backend: correctly rounded to the nearest, an exact tie to the EVEN digit (IEEE 754
roundTiesToEven).  The default rendering is the shortest digit string that reads back as the
value — of the strings of that length that read back, the nearest, a tie to even, and the one
that reads back when only one of a tied pair does.  `.P` rounds the exact binary value held, a
tie to even (`{0.125:.2}` is `0.12`, `{2.675:.2}` is `2.67`).  A parse answers the nearest
float, a tie to even.  The default rendering uses no exponent.
**Why.** Ties-to-even is the rounding without bias and IEEE 754's default; `.P` and every parse
already followed it, and only the shortest form broke a tie away from zero — Rust's `core::fmt`
digit generator's choice, inherited rather than decided (a single's `1549.40625` printed
`1549.4063`).  One rule for the three conversions is what a reader can predict.  Rounding the
value HELD rather than the literal written is the only rule under which a rendering says what
the program computes with.  The cost is nothing measurable: a tie needs the exact binary
expansion to end one digit past the shortest form, which a few integer operations rule out for
almost every value before any extra work.
**Revisit when.** An exponent form for very large or small values is wanted — that is a separate
decision (today `1e21` is `1000000000000000000000`), and a change of every backend's output under
COMPATIBILITY.md.  Decided 2026-10-26 (owner) — [record](DESIGN_DECISIONS-history.md#c156--every-float-text-conversion-rounds-correctly-an-exact-tie-to-the-even-digit).
**Holds at:** `@C156` — `./scripts/idx tag:@C156`: the Rust runtime's one shortest-form writer
(`src/ops/number_text.rs` `push_shortest_f64`/`push_shortest_f32`, which `ops::format_float`, the
record walker `src/database/format.rs` and the storage conversions call) and its fixed writer
`push_fixed`; the C runtime's `loft_push_shortest` / `loft_push_fixed` / `loft_float_of_text`
(`src/c/loft_rt.h`); `formal/formatting.md` `(F-Float-Text)`; guards
`number_text::tests::shortest_breaks_a_tie_to_even` and `tests/c_emit.rs`
`float_text_rounds_ties_to_even_on_every_path`.
**Catalogue:** `formal/formatting.md` `(F-Render)`, `(F-Spec)`.

## C159 — A field that would contain its host is laid out out of line, with an inline field's values

**Decision.** A struct or struct-enum field whose type contains its host — `left: Tree?` in
`Tree`, `l: Expr` in `Expr`'s `Add` — is accepted and stored OUT OF LINE: the 4-byte number of a
child record in the host's own store.  It has an inline field's value semantics: a read is a
view, a write copies into the host's store (in place over a present child), a null write
releases the subtree, and copy, `==`, `{v}`, `:j` and the text parse treat the child as a nested
value.  No syntax marks it; the compiler knows, because inline layout is impossible there.  A
struct recursing through a non-null field is refused (`make it τ?`); an enum's other variants
end its recursion.  Two places sharing one node remain a `reference<T>`.
**Why.** A tree is the shape a compiler, a parser and a scene graph are made of, and the two
spellings a program had — a `vector<T>` of one, read through `[0] ?? panic(…)`, and a 12-byte
`reference<T>` with link semantics — cost a discharge at every read or three times the width,
and neither says what the program means.  `Parts::ChildRec` already copied, freed, compared and
round-tripped a co-located record for closures, so the representation costs one new write
operator.  Keeping the field's own type in the row lets every walker reuse that type's routine.
**Revisit when.** A program needs a child it can MOVE between hosts without a copy — that is a
move operator over this layout, not a different layout.
**Holds at:** `@C159` — `./scripts/idx tag:@C159`: `Data::field_is_out_of_line` (`src/data/fields.rs`),
the layout (`typedef::fill_database`), the write (`Stores::set_child_rec`, C `loft_set_child_rec`);
`formal/layout.md` `(L-OutOfLine)`, `formal/types.md` `(T-Recursive)`, `formal/binding.md`
`(B-OutOfLine)`, `formal/formatting.md` `(F-Render-Child)`; guards in
`loft-suite/rules/layout/L-OutOfLine/`.
**Catalogue:** `formal/layout.md` `(L-Ref)`.

## C160 — `e!` discharges a `τ?` with no default: the value, or a halt that names it

**Decision.** A postfix `!` written against a nullable operand — `v[i]!`, `find(x)!`,
`h.link!.name` — is the value when it is present and a halt (`panic`) when it is absent, the
message quoting the operand's source (`find(x) is null`) and the position the `!`'s; a
`--production` run reports that and goes on with the value absent (@C66).  It is
exactly `e ?? panic("<e> is null")`.  It needs no default, so it applies where `?` cannot: a
reference, a bare enum.  On an operand that cannot be null it warns
(`redundant-present`).  `x != y` is unchanged, and a `!` with a space before it is the prefix
negation of what follows.
**Why.** An invariant read — a table entry by its own index, a record an image guarantees — has
no sensible default, and a silent one turns a corrupt input into a plausible wrong answer; the
honest spelling was `?? panic("…")` at every such read (258 in the self-hosted ports).  @C89
declined Rust's mitigation layer (`unwrap`, `if let`); this is sugar inside the `τ?`-with-`??`
family, beside `x?` (@PLN116): `??` the default you give, `?` the type's, `!` none.  Kotlin
spells it `!!`, Swift `!`; one character matches `?`.
**Revisit when.** A program needs the halt to carry its own words — `?? panic("…")` stays the
spelling for that.  Decided 2026-10-30 (owner).
**Holds at:** `@C160` — `./scripts/idx tag:@C160`: `Parser::handle_present`
(`src/parser/operators.rs`), `Lexer::peek_glued`, the formatter's postfix rule
(`tools/fmt/whole.loft`); `formal/types.md` `(N-Present)`; guards in
`loft-suite/rules/types/N-Present/`.
**Catalogue:** @F96 (the discharges) · `formal/types.md` `(N-Default)`.

## C171 — A null text is an identity, never a content

**Decision.** A `text` is absent or a byte string, and a byte string may hold NUL bytes anywhere:
`""` and `"\0"` are present values.  Absence is spelled by identity in every representation — the
unset handle in a store, a view with no pointer, the Rust null static (`text_null::NULL_TEXT`), a
C owned text with a pointer and neither length nor room — never by bytes, so `text` reserves no
writable value, unlike the scalars of [@C90](#c90--each-nullable-scalar-reserves-one-bit-pattern-for-null-the-in-band-sentinel-residual-accepted-frozen).
An image whose sidecar predates version 3 may hold a null as a record of one NUL byte, and every
loader reads it as null.
**Why.** A content spelling is a value a program can write: a lone NUL read from input nulled
every text built from it, in every place it was held, on both backends.  An identity costs no
width — a slot holds a handle, a view a pointer — and leaves the digest and key order of stored
tables as they were, so old images keep their nulls and their lookups.
**Revisit when.** No trigger recorded.  Decided 2026-11-21 (owner) — [record](DESIGN_DECISIONS-history.md#c171--a-null-text-is-an-identity-never-a-content).
**Holds at:** `@C171` — `./scripts/idx tag:@C171`: `src/text_null.rs` (the Rust homes), the C
runtime's `loft_str_is_null` / `loft_text_is_null` (`src/c/loft_text.h`), `Store::text_is_null`
and `Store::legacy_nul` (stored); `formal/layout.md` `(L-Null-Text)`; guards the null-text matrix
`loft-suite/rules/layout/L-Null-Text/null-text-through-*.loft` and
`tests/store_upgrade.rs::cell_an_image_holding_the_nul_record_reads_null`.
**Catalogue:** @F1 (null / Optional); `formal/layout.md` `(L-Null-Text)`.

## C177 — Text is for a reader or for a reader-back: display and data are two renderings

**Decision.** A value becomes text in one of two modes, chosen by the SPELLING, never by the type.
**Display** — `"{x}"`, `println(x)`, `x as text` and every display spec (a width, an alignment, a
type's own named spec such as `{dt:date}`) — renders a type with its own `operator to_text` by
that operator at EVERY depth: the value itself, a vector's element, a struct's field, a
variant's field, a tuple member; a type without one by the built-in rendering `(F-Render)`.
**Data** — the `:j` spec (JSON, `:#j` pretty) — renders by the built-in rendering at every depth
and NEVER calls an override, the value itself included.  Only data text is promised to read
back (`text as T`, `T.parse`): a display text of a type with an override, or of one holding such
a type, is for a person and may not parse.  For a type that has no override and holds none, the
two modes write the same text.  **Why.** The owner: printing "is to inform the user of data
(that clearly needs the nice to_text definition) but it can also be used as a serializer of our
data and there we cannot trust the per type to_text to read back again for de-serialization."
One default rendering keeps output predictable; a programmer's own `to_text` clearly wins
wherever a person reads the value; and a serializer that called it would write text no reader
can take back.  An override took `:j` before, so `{m:j}` wrote the display text (`M1`), not
JSON; that is retired (`freeze:broken`).

**Revisit when.** A type needs its own DATA form — then as a writer and a reader declared
together and checked against each other, never by letting the display override reach `:j`.
Decided 2026-11-30 (owner, @PLN236 C11).
**Guard:** `loft-suite/rules/formatting/F-Mode/` (both modes at every depth, read-back of the
data form).
**Catalogue:** @F36 (format specifiers) · @F105 (the `to_text` hook) · `formal/formatting.md` `(F-Mode)`, `(F-Render)` ·
`formal/interfaces.md` `(G-Sat-Print)`.

## C198 — A value-struct parameter is the argument's value; `&` is the link

**Decision.** A plain parameter of a `value struct` type, `self` included, holds the argument's
value at the call, whatever the argument is read from: a local, an element, a field, a literal.
A write through the parameter, to a field or whole, stays in the callee; a write that reaches
the argument's place by another route while the call runs leaves the parameter as it was handed
over.  `&V` is the only parameter that writes the caller's value.  The compiler passes the
argument as a view of its place where nothing the call runs can write a store, and copies it
at entry everywhere else, so a callee that only reads costs what it did.  A written parameter
nothing reads after the write is reported (`lost-write`).  A closure that only reads a value
struct it captures answers the value the variable had when the closure was built, as a captured
scalar does; one that writes it, and a captured `&V`, shares the variable.  The compiler copies
at the build only where a write to the variable can follow it.  **Why.** A value struct is the
kind for small values (`Vec3`, `Point`, `DateTime`): a bind of one already copies (@C181), and
the call was the one place the same value wrote through, so a callee meant to compute a new
point moved its argument too, and an operator that wrote an operand changed both sides of an
expression.  One sentence now covers the kind, a scalar's rule (`(F-ParamScalar)`) and a
tuple's (`(F-ParamTuple)`).

**Revisit when.** A real consumer's profile is dominated by entry copies the store-write judge
cannot rule out: that argues for a sharper judge, not for a link by default.  Decided
2026-12-07 (the owner's ruling P5-R1, [p5-user-operators.md](plans/236-feature-crossings/p5-user-operators.md)),
under `freeze:broken`.
**Holds at:** `@C198` — `value_param_seed` in `src/parser/expressions.rs` (the parameter's
shadow local and its copy at entry; `promote_value_params` in `src/parser/generics.rs` for a
generic instance), `src/opt/param_value_copy.rs` (the copy dropped where
`opt::writes::call_writes_store` finds no write and the body only reads the shadow),
`param_record_readers` in `src/variables/mod.rs` (the shadow's reads count as the parameter's
where a caller hands the parameter's record in as the return buffer), `is_value_param_shadow` in
the same file (the shadow is the parameter's variable, not a compiler temp, to every bind that
reads it), `capture_storage` and `note_value_capture_writes` in `src/parser/vectors.rs` (a
capture no closure writes is held inline in the record), `share_unchanged_value_captures` in
`src/parser/closures.rs` (shared again where no write can follow the build),
`report_lost_parameter_write` in
`src/use_analysis.rs`, the `slow-reference-parameter` advice in `src/parser/operators.rs`;
`(F-ParamValue)` in [formal/calls.md](formal/calls.md); guards: the `loft-suite` cells under
`calls/F-ParamValue` and the value-struct cells under `closures/L-CapScalar`, `L-CapHeap`
and `L-CapRef`.
**Catalogue:** narrows @C181 (a value-struct parameter is no view) · @F95 (value structs) ·
@F21 (references) · `formal/calls.md` `(F-ParamValue)`, `(F-ParamHeap)`

## C207 — A value struct that is released is also copied

**Decision.** A `value struct` that declares `operator drop` must declare `operator copy`;
without it the drop's declaration is refused (`value-struct-drop-without-copy`), naming the
two cures: add `operator copy`, or declare the type a `struct`.  A plain struct may still
declare a drop alone.
**Why.** A value struct is defined by being copied — a parameter, `self` and an operator's
operands are the argument's value (@C198), and a field or element read out of a record is a
copy — while a drop without a copy says the value may never be copied (`(H-Copy-Refuse)`).  The
two together made a type that declared cleanly and was refused at nearly every use: every
parameter spelling but `&const`, every operator, a field or element bound, a vector of them —
each refusal at the use, none naming the declaration to change.  No library or consumer
declares such a type: every drop hook in them is on a plain struct, which is read in place.
**Revisit when.** A program needs a released value that is never copied and must still have
operators — the gap a read-only operand held in place would close (P5-G6's third alternative),
at the price of `(F-ParamValue)`'s promise for a `const` parameter.
Decided 2026-12-15 (owner, @PLN236 P5-G6, "implement this") — [record](plans/236-feature-crossings/p5-user-operators.md#found-on-the-way).
**Catalogue:** `formal/heap.md` `(H-Drop-Value)` · `formal/operators.md` `(Op-Hook)`.
**Guard:** `loft-suite/rules/heap/H-Drop-Value/a-value-struct-with-a-drop-and-no-copy-is-refused-at-its-declaration.loft`.

## C210 — An absent subject matches `null` and `_` only, for every kind of subject

**Decision.** A `match` (and an `is` pattern) on a `τ?` whose value is absent takes a `null`
arm, else `_` or a bare name, and no other arm: no literal (`false` included), no variant, no
struct pattern and no slice pattern (`[]` included).  A match with neither answers null, its
type is `τ?`, and `(N-Store)` reports where that null lands.  The rule is `formal/matching.md`
`(M-Absent)`; a `boolean?` keeps `(M-Bool)` for its two values only.
**Why.** Absence is a value of its own everywhere else: `null == false` is false, an absent
vector does not equal `[]`, `for` and `len` ask for a discharge, and a `text?`, an `integer?` and
an `E?` already fell past every value arm.  Three kinds of subject gave three answers — a
`vector?` took `[]`, a `boolean?` took the last arm, an `E?` answered null — and a `null` arm
written after `[]` was dead, silently.  With this one sentence every written `null` arm is live.
Of 82 files with a slice arm (the compiler in loft, `lib/`, `tests/`, the user docs, eight
library repositories, a game) none matched a nullable vector, so no program's answer changed;
Python's `None` and Rust's `None` take neither arm either.
**Revisit when.** A real program wants an absent collection read as the empty one often enough
that `match v ?? []` is a burden — the spelling for it exists and runs today.
Decided 2026-12-16 (owner, @PLN236 P7-R1) — [record](plans/236-feature-crossings/p7-match-completeness.md#p7-q1--an-absent-vector-as-a-match-subject-the-alternatives-each-run).
**Catalogue:** `formal/matching.md` `(M-Absent)`, `(M-Bool)`.
**Guard:** `tests/match_absent.rs`; the language suite's cells go to `loft-suite/rules/matching/M-Absent/` with the loft-in-loft mirror.

## C216 — A stored empty value becomes the default once its field lost the `?`

**Decision.** A store written with `score: integer?` loads into a program that declares
`score: integer`: a stored value stays, and a stored null becomes the default, the value a
constructor gives an omitted field.  It asks no `upgrade` routine; one may still give another
value.  The same holds for a list's elements, a tuple's members and `S?` to `S`.  A store
load refuses only a difference with no sensible value to take, and names the field.
**Why.** An old store stays readable without a routine.  The new definition is consistent, so the
file is no error: a refusal loses the data until somebody writes code, and handing the null on puts
an empty value in a field whose type says it has none.  A good default in the struct makes a routine
the exception, and a short one.
**Revisit when.** A program loses a distinction it needed: it had to tell the empty value from the
default after the load, and neither the compile-time `upgrade-null-dropped` nor `loft layout check`
had said so.
Decided 2026-12-27 (owner, loft#3148) — [record](DESIGN_DECISIONS-history.md#c216--a-stored-empty-value-becomes-the-default-once-its-field-lost-the-).
**Catalogue:** `formal/layout.md` `(L-Upgrade-Null)` · `formal/structures.md` `(S-Gate)`.
**Guard:** `tests/store_upgrade.rs` `a_stored_null_becomes_the_default_of_a_field_that_lost_its_question_mark`.
