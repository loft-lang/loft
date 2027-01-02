<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/operational.md — small-step semantics for the stable core (strict)

**Catalogue:** @F38 (arithmetic safety), @F1 (null model), @F3 (scalar core) — the Goal-D backend contract. Roadmap: @PLN28, @PLN89.

> **Rules then deviations** (see [README](README.md)). This is a small-step evaluation
> relation for loft's **stable scalar core**, written for one purpose: to be the **shared
> contract both backends must satisfy**. Today the interpreter (`src/state/`) *is* the
> de-facto spec and the C backend (`src/c/`) is a separate implementation
> kept in agreement only by tests — so a disagreement is a test gap, not a definitional
> error. These rules turn that around: a program where the two backends step differently
> is **by definition** a bug in whichever one disobeys.
>
> Rough spot #3 from [FORMALIZATION.md](../FORMALIZATION.md). Pinned-behaviour sources:
> [LOFT.md § null](../LOFT.md) (in-band sentinels) and [LOFT.md § Arithmetic safety](../LOFT.md)
> (overflow / divide-by-zero — under @C80, these yield **null and continue**; `??` is the
> null-fallback). Scope note: this file covers the scalar core (values, arithmetic, the
> uncomputable→null discipline, evaluation order, assignment, `if`, sequencing). The rest of
> the operational semantics is split into sibling files (all 2026-07-04): [heap.md](heap.md)
> (store alloc/read/write/copy/free), [iteration.md](iteration.md) (`for` + combinators),
> [coroutines.md](coroutines.md) (generators), [concurrency.md](concurrency.md) (`par`),
> [calls.md](calls.md) (function call/return + parameter binding), [matching.md](matching.md)
> (`match` + exhaustiveness; + PEG patterns and the two new ops `OpMatchAnchor` / `OpMatchRevert`,
> @PLN35 SPEC-FIRST), [tuples.md](tuples.md), [closures.md](closures.md) (lambdas /
> closures / fn-refs), [formatting.md](formatting.md) (`"{x}"` interpolation + value→text
> rendering), and [interfaces.md](interfaces.md) (interfaces + generics — a static/typing area).
> Every sibling file is now at **0 own deviations** (closures' D-clo-1/2 closed 2026-07-04;
> formatting + interfaces written 2026-07-05). The operational contract is now written across the
> whole family — nothing is left to "the interpreter is the spec" except the differential-oracle
> meta-deviation (D-op-1) itself.

## Notation

- `σ` — the **store/environment** (variable ⟼ value, plus the heap).
- `⟨e, σ⟩` — a **configuration**: expression `e` to evaluate in store `σ`.
- `⟨e, σ⟩ → ⟨e', σ'⟩` — one **small step**.
- `v` — a **value**: an `integer` (64-bit), `float`, `boolean`, `character`, `text`, a
  heap reference, or **`null`**.
  (There is no trap/halt step in the core: an uncomputable result is the value `null`, not a
  halt — see `E-Uncomp`. The only runtime halts are the *explicit* `panic`/`assert` in
  dev/test, which are statements outside this scalar core.)

---

## Rules

### Values and null

```
  (E-Val)    a value v does not step (it is a normal form).
  (E-Null)   `null` is a value, represented IN-BAND by a specific reserved bit-pattern per
             scalar width — `integer` = `i64::MIN`; a narrow int = its top value (`u8` = 255);
             `float`/`single` = a reserved NaN; `character` = codepoint 0; a reference =
             `nullref`.  That pattern is a REAL, OBSERVABLE value, and it is RESERVED: it is
             EXCLUDED from the non-null range of `τ` (so a non-null `integer` is
             `[i64::MIN+1, i64::MAX]`, symmetric).  No legitimate non-null value equals it.
             Both backends MUST agree on the abstract value AND on the reserved pattern per
             width (the pattern is part of the observable contract, not a private encoding).
```

**In words.** A value is "done" — it doesn't evaluate further. `null` is a real value, not a
separate state; each scalar **width** reserves ONE bit-pattern for it (an `integer` null is
the smallest `i64`; a `u8` null is 255; a `float` null is a reserved NaN). That pattern is
**in-band and observable** — it is a value in the same slot — so the non-null value **range
excludes it** and no real value can silently be confused with null. (This corrects the earlier
claim that "how a backend encodes the sentinel is its business": the encoding is in-band, so it
IS observable and part of the frozen contract — see the null-sentinel keystone,
[plans/102-stability-contract/keystone-null-model.md](../plans/102-stability-contract/keystone-null-model.md).)
The cost — a *nullable* narrow type cannot store its one reserved value (`u8?` has no 255,
`integer?` no `i64::MIN`, `character?` no `'\0'`) — is a deliberate, documented limitation of
the in-band model, not a silent one.

### Evaluation order — left to right

```
  (E-Left)   in a binary form `e₁ op e₂` (op NOT short-circuiting), reduce e₁ to a value
             first, then e₂:
                 ⟨e₁, σ⟩ → ⟨e₁', σ'⟩   ⟹   ⟨e₁ op e₂, σ⟩ → ⟨e₁' op e₂, σ'⟩
                 ⟨v₁ op e₂, σ⟩ → ⟨v₁ op e₂', σ'⟩   when   ⟨e₂, σ⟩ → ⟨e₂', σ'⟩
  (E-And)    `e₁ && e₂` reduces e₁ first; if e₁ is false the whole form is false and e₂ is
             **NOT** evaluated (short-circuit); otherwise the form reduces to e₂.
  (E-Or)     `e₁ || e₂` reduces e₁ first; if e₁ is true the whole form is true and e₂ is
             **NOT** evaluated; otherwise the form reduces to e₂.
```

**In words.** Operands evaluate left first, then right — so any side effects (a call that
mutates the store) happen in source order. Both backends must use this order. The **only**
exceptions are the operators whose left operand can decide the result alone. The
short-circuiting logical operators `&&`/`||` (and their `and`/`or` spellings) reduce the left
operand, and evaluate the right operand *only* when the left has not already decided the
result. `??` does the same ((E-Coalesce) below): its right side is evaluated only when the
left is null, so a call written there does not run unless it is needed. Every other binary
op (arithmetic, comparison, a text `+`) evaluates both operands under E-Left: a null left
operand makes the result null (E-NullArg) and leaves no later operand out.

An operand's value is its CONTENTS.  A text or vector variable that a later operand can write
is taken into a temp of its own first (`scopes::args::copy_written_text_operands`,
`copy_written_vector_operands`; a vector's temp is a store minted and freed for it), so
`v[set(v)]` indexes the vector as it was before `set` replaced it or wrote an element.  An
operand nothing later can write is read in place: `v[len(v) - 1]` copies nothing
(`scopes::args::writes_vector` reads a callee's body to tell).  The copy is a READ's: the place
of a write is a location in the live vector (`E-Asgn`), so `v[f(1)] = 3`, its compound forms, a
field of the element and an element handed to a record parameter address `v` itself
(`scopes::args::place_operand`).
`LOFT_NO_COPY_WRITTEN_TEXT=1` / `LOFT_NO_COPY_WRITTEN_VECTOR=1` leave the operand in place: the
first bisect step for a wrong answer where one expression both reads and writes a text or a
vector.  Guards: `loft-suite/rules/operational/E-Left/`.

### A place is addressed when its operands have run

```
  (E-Place)  a PLACE `p` — a path with an element step in it (`e.f[i].g`, with `!` or `?` on a
             step), or a call of a `-> &τ` function — that is an operand of a form, or its left side:
                 1. the sub-expressions that address `p` (each index and key, each argument of the
                    call) are reduced to values where `p` is written, in order, each ONCE;
                 2. the other operands of the form are reduced, by (E-Left);
                 3. the ADDRESS of `p` is taken over the values of step 1 and read or written.
             A position of step 1 names the ELEMENT that stood there.  Where step 2 moves that element
             in its list (an insert, a removal, a reverse, a sort), a write to `p`, or to an element of the
             list as a whole, goes to the element at its new position:
                 `v[1] = f(v)`, `v[1].n = f(v)`, f puts one in front   ⟹   v[2] is written
             Where step 2 removes it, or puts another record in its place that `p` goes deeper into,
             the write goes nowhere, and the author is told where the program names that element.
             A list that is given new contents as a whole keeps the position.
             Beside a sort the new position is counted before an element is moved, by the comparison the
             sort makes: an `operator compare` runs more often there.  Of equal elements, the one that
             stood in front stays in front.  Where the key function of a `sort_by` itself moves a list on
             the way to `p`, the write goes nowhere, and the author is told.
             Where step 2 inserts into, removes from or reorders a list, and changes only lists that
             lie outside the one the element of `p` stands in, the address is taken in the store as
             step 1 left it.  In every other case it is taken in the store as step 2 left it.
             A `-> &τ` call answers ONE PATH where each exit of its body names the same path from the
             same parameter, its positions and keys being numbers.  Behind such a call `p` is that
             path, below the argument, with the positions and keys the call found in step 1; and a
             position names the element there too.  Behind another call the address is taken in the
             store as step 2 left it.
             A `-> &τ` call whose body has an effect of its own is reduced whole in step 1.
             Where an index or key behind it may move the list its answer lies in:
                 the form only reads there   ⟹   it reads the record as it was after the call
                 the form writes there       ⟹   it writes to `p` as the call's one path;
                                                 refused where the call answers no one path
             The value of `c[k] = v` with `c` keyed, and of a write to a list whose records another
             collection shares, counts there as an index does.
  (E-Place-Held)  an element of a list in what a `-> &τ` call answers (`def(e, n).l[i]`), handed
             as argument `a` to a function that moves or replaces a list of the same holder:
                 the function only reads `a`   ⟹   `a` is the element as it was at the call
                 the function writes `a`       ⟹   refused, where `a` is used after the move
             A name bound to such an element is the element as it was at the bind; a loop over a
             slice of such a list, whose body moves it, walks the list as it was.
```

**In words.** `e.defs[1]!.list[grow(e)]` finds the element after `grow` has run: when `grow` adds
to `e.defs` and the list moves, the path still names element 1. A write is the same:
`e.defs[1]!.list += [grow(e)]` adds to the element where it now lies. `def(e, 1).list[grow(e)]`,
with `fn def(e: E, n: integer) -> &D { e.defs[n]! }`, is that path under a name
((B-RefType-Return), binding.md) and answers alike.

A `grow` that puts a record in FRONT is the other case. In `e.ds[0]!.c[0]!.l = front(e)`, index 0 named
a record before `front` ran, and names the new one afterwards. The element lies in the list `c`, which
`front` leaves alone, so its address is found first and the write reaches the record the index named.
A field of the record itself, `e.ds[0]!.n = front(e)`, lies in the list `front` changes, so no address of it
stands. There the position moves with the element, as a walk's `x#index` does ((I-Index), iteration.md): the
compiler keeps it in a local and writes its change beside the insert or the removal. A function that makes the
 move runs in a form that is handed the position and moves it (`parser::place_follow`). Behind a key,
 `g.nums[k]!.items[0]!.n = num(g, j)`, the two keys say whether it is the same list: `k` is kept as it was where the place
 is written, and the position moves where the key of the move is equal to it. Where it calls a function
 it was handed (`run(e, front)`), the call says which one that is, and the form is one for that function. For a function of another
 file the caller's file asks for the form of that one place, with the type of each key that is not known there and the function
 that is handed on, and the file that owns the function makes it and answers
 what the call does to the element (`parser::place_follow::list_forms`, `program_asks`). A write whose operands
move nothing has no such local. What is not followed yet is D-op-29.

A path differs here from a VARIABLE, whose contents are its value: `v[set(v)]` reads the list `v`
held before `set` ran ((E-Left)), and `e.v[set(e)]` reads the one `e.v` holds after it.

A function that counts, or adds the element it answers, has an effect that may neither run twice
nor move behind a later operand. Its call runs in its turn, and an index that may move the list
reads the elements the call reached before it: `pick(e, 0).h[grow(e, 1)]` looks in the record as `pick`
answered it. A write there, `pick(e, 0).l[grow(e, 1)] = 9`, would go to that copy and be lost. So the compiler
writes a second form of `pick`, which does all `pick` does and hands out the position it found (`0`), and the
write goes to `e.ds[i].l[…]` by its path (`parser::place_links`). A `pick` that answers one of several places has
no such path; there the write is refused, and the key is taken first, `k = grow(e, 1);`. A key that only reads, or moves another list, leaves
the record where it is, and the write lands. A link is another thing than a written place: `r = &v[0]!` names
a room, and a sort puts other contents there.

A record filed under a key is searched for in its collection after the value is made, and an element of a
list that shares its records with a hash is filed there too, so for these the value counts as well:
`pick(e, 0).h[3] = R { a: 3, l: grow(e, 9) }` with a `pick` that answers no one path is refused, and
`v = grow(e, 9);` goes first.

A name that a pattern captured, `c` in `if e.ds[0]!.s is Box { c } { c += [grow(e)] }`, stands for the path
it was found by, `e.ds[0].s.c`, in a statement that writes through it and moves the list itself. The
position is taken where the pattern binds `c`, and follows its element; after the statement `c` names the
element where it stands. An operand that takes the element away or gives it a new value ends the capture as
(P-Cap-View) says: the write lands nowhere, and `c` keeps what it matched (`parser::place_follow::captures`,
`scopes::capture_writes`).

An element handed to a function is held while that function runs, and no address taken before it
survives the list's move. `f(e, def(e, 0).list[1]!)`, with `f` growing the list, gives `f` a copy
when it only reads the element. A write to a copy would be lost, so a function that writes the
element after the move is refused, as (B-Ref-Reshape) refuses the path written out.

Which of the two an operand is, `scopes::args::list_move` answers. Enforced by
`scopes::args::lift_moved_places` for the operands of a call, by
`scopes::link_keep` for an element handed to a function or walked by a slice and for a read beside such
an index, by `scopes::acting_links` for the write that is refused, by
`scopes::held_places` for a place the lowering holds in a name of its own, and by
`Parser::link_answer_holder`, which reads through the place instead of a copy.
`LOFT_NO_MOVED_PLACE_LIFT=1` takes every address where the path is written, and
`LOFT_NO_LINK_IN_PLACE=1` copies the record a called link answers, and `LOFT_NO_LINK_KEEP=1`
hands every such element over in place
([the switches](../BOTH_BACKEND_PLACE_SWITCHES.md)). Oracles: `loft-suite/rules/operational/E-Place/`,
`loft-suite/rules/binding/B-RefType-Return/3430-a-list-field-of-a-called-link-is-the-callers-own.loft`.

### An operand is reduced once

```
  (E-Once)   an operand written once in a form is reduced ONCE per execution of that form,
             whatever expression it is — a variable, a call, a field or an element read, a
             `?? d`, an `if`, a block.  A lowering that needs the value in two places (the
             read and the write of a compound assignment, the start and each step of a
             walk) binds it once and uses the binding; it never repeats the operand's
             expression.  Another count holds only where the form's own rule gives one:
               zero or one    the right operand of `&&` / `||` (E-And, E-Or); a fallback
                              (E-Coalesce); an assert's message (E-Assert); an arm of an
                              `if` or a `match` that is not taken
               once a step    the condition of a `while` (I-While); the filter and the body
                              of a `for` and of a comprehension (I-Filter, I-Comp)
  (E-Field)  ⟨e.f, σ⟩         reduce e to a record once, then read its field f.
  (E-Index)  ⟨e[i], σ⟩ and ⟨e[a..b], σ⟩ over a text
                              reduce e first, then the index or the bounds left to right,
                              each once (E-Left); then read the character or the slice.
  (E-Is)     ⟨e is [not] [Qual::]V₁ [{ f̄, ḡ: p̄ }] | … | [Qual::]Vₖ [{ f̄, ḡ: p̄ }], σ⟩
                              reduce e once; the answer is whether its variant is in {V₁ … Vₖ}
                              and each pattern p̄ beside that variant matches its field
                              (matching.md (P-Position)), asked after the variant and in the order
                              written (inverted under contextual `not`; `Qual::` may name the
                              declaring library or enum).  A field named alone is bound; a pattern
                              p̄ binds nothing, and a name in one is refused.  The bound fields
                              f̄ hold wherever the test held: in `e₁ and e₂` those of e₁ hold in
                              e₂, and those of both where the whole holds — the body of an `if` or a
                              `while`, what a filter lets through, the arm a guard stands before
                              (matching.md (P-Guard)).  Under `or` or `??`, and behind an `and` for
                              `is not`, the body runs where the test did not hold as well: refused,
                              as is one name bound by two tests.  Every arm in a capturing `|` alternation binds the
                              same field set `{ f̄ }` with compatible types (including out-of-line
                              recursive children, binding.md (B-OutOfLine), and closures capturing a
                              narrowed binding, closures.md (L-CapOwn)): in `then` for `if e is …`,
                              in `else` for `if e is not … { … } else { … }`, and in the remainder
                              of the enclosing block when `if e is not … { S }` has no `else` and
                              `S` diverges (types.md (N-Guard)).
  (E-Record) ⟨T { f₁: e₁, …, fₙ: eₙ [, ..base] }, σ⟩
                              a bare identifier field `fᵢ` with no `:` desugars to `fᵢ: fᵢ` in a
                              named struct, generic-struct (interfaces.md (G-Type)), or enum-variant
                              literal or update (not in an anonymous `{ … }`); reduce e₁ … eₙ (after
                              `..base` when present, binding.md (B-Copy), ownership.md (O-Move)) in
                              the order they are WRITTEN, each once, then build the record; the
                              names f₁ … fₙ differ, so a field given twice is refused; a field
                              left out without `..base` takes its declared default.
```

**In words.** However an operand is spelled, it runs once.  That is what a reader assumes of
`v[next()] += 1` and of `for x in load() { … }`, and it is rustc's answer; it is also where a
compiler goes wrong without anyone seeing it, because a statement whose operand ran twice
still gives the right result whenever the operand has no effect of its own.  A plain
variable is reduced once by construction, so only an operand of another FORM shows the
fault — which is why the rule is stated over every form, and checked that way.

The exceptions are exactly the operands a form may leave out or repeat by its own rule, and
each is named above.  Nothing else is an exception: an operand that a lowering needs twice
is bound (`scopes::args`, where a hoisted operand keeps its place in the order, cites this
rule).  `(E-Field)`, `(E-Index)`, `(E-Is)` and `(E-Record)` state the count for four forms
no other rule covered; a record's fields are reduced in the order the literal WRITES them,
not the order the type declares them.  A collection's own lookups are `(Col-Lookup)`,
`(N-Index)` and `(Slice-Value)` in their chapters.

*Guard:* the slot matrix — `tests/slot_matrix.rs` over `scripts/syntax_slots.tsv`, which
puts a counted operand of every form into every operand position, on both backends.

### Arithmetic — uncomputable yields null (the spreadsheet model)

```
  (E-Op)        ⟨v₁ op v₂, σ⟩ → ⟨v, σ⟩          where v = v₁ op v₂ is representable
  (E-Uncomp)    ⟨v₁ op v₂, σ⟩ → ⟨null, σ⟩       where the result is NOT computable — `v₁ op v₂`
                                                overflows the type, or op is `/`/`%` with
                                                v₂ = 0.  The result is **null**; evaluation
                                                CONTINUES (it never halts).
                                                FLOAT and SINGLE are the exception, because
                                                for them "not computable" is decided by IEEE
                                                and not by this rule: `5.0 / 0.0` is `inf`, a
                                                REPRESENTABLE value, so it is not null.  Only
                                                what IEEE makes a NaN is — `0.0 / 0.0`, and
                                                `x % 0.0` — since the float null IS the NaN
                                                (E-Null).  Overflow follows the same line:
                                                `1.0e308 * 10.0` keeps `inf`.
  (E-Uncomp-NN) ⟨v₁ op v₂, σ⟩ → ⟨default(τ), σ⟩ where the result is not computable AND the
                                                target type τ cannot HOLD null (a non-nullable
                                                declared range).  (E-Uncomp) answers null, and
                                                a slot that cannot hold null cannot take that
                                                answer, so the next best thing is τ's DEFAULT —
                                                the value the program would have had if nobody
                                                had assigned: `0` for every integer width whose
                                                range admits it, else the bound nearest zero.
                                                NEVER a value derived from the machine
                                                representation.  A wrapped, truncated or
                                                reinterpreted result is the WORST answer
                                                available: it is in range, type-correct, and
                                                unrelated to the computation, so nothing
                                                downstream can tell it from a real one.  The
                                                processor's behaviour is an implementation
                                                detail and never the semantics.
  (E-NullArg)   any op with a `null` operand produces `null` (null is CONTAGIOUS),
                EXCEPT the two families below.
                COMPARISONS are DEFINITE against the reserved pattern and UNIFORM across
                every scalar type:
                  `null == null` → true;  `v == null` / `null == v` → false (v non-null);
                  `!=` is the exact complement of `==`;
                  equality holds for `integer`, `character`, `float`, `single`, `boolean`
                  and `text` alike;
                  ordering (`<` `>` `<=` `>=`) places `null` at the LOW extreme —
                  `null < v` → true, `v < null` → false, `null < null` → false —
                  the SAME for every ORDERED type: `integer`, `character`, `float`,
                  `single`, `text`.  `boolean` carries equality without ordering
                  (see below), so the ordering half does not reach it.
                An ordering with an operand TYPED `τ?` warns (`ordering-of-a-nullable`): the
                test answers for a missing value as for the lowest one, and the site says
                whether it means that — a guard first, `?? d`, or `!`.  The order itself
                stays; a null inside a non-null `τ` ((E-Uncomp)'s overflow) shows in no type
                and is not warned.
  (E-Truthy)    `if` / `while` / `assert`, `!e`, both operands of `&&` / `||` and the filter
                of a loop read a `boolean`, and a `null` there reads as `false`: the answer
                is a DEFINITE two-state boolean, so `true && null` is `false`, not `null`.
                Elsewhere a `null` boolean stays null under (E-NullArg).
                A value of another type becomes a `boolean` BY ITSELF only when its declared
                type has a `?`, and then it asks whether the value is there.  That holds at
                those places and wherever a `boolean` is stored: a parameter, a result, a
                field, an element, a member of a tuple, an arm or a `??` default beside a
                `boolean`.  (A name declared `boolean` takes no other type, `(C-Only)`.)
                A name a guard proved present keeps the `?` it was declared with.
                Every other value is REFUSED there (`test-not-written`): the test is
                written, `x != 0`, `len(x) > 0`, `x != null`.
  (E-Truthy-1)  and a value that is there is true, whatever it is: `0`, `""` and `[]` of an
                `integer?`, `text?` and `vector<τ>?` are true.  Falsity is absence.
  (E-Eq)        `==` compares CONTENT for every type (DESIGN_DECISIONS @C91): a scalar
                by its value (`0.0 == -0.0`; null equals null), a `text` by its
                characters, a `struct` or `value struct` field by field in declaration
                order with each field's own `==`, a struct-enum by its variant and then
                its fields, an `S?` held inline (a field, an element) as the `S?` it
                spells (absent equals absent; never by its presence tag), a tuple element
                by element, a vector or array by length and
                then element by element in order, an ordered keyed collection pairwise
                in its order, a `hash` by count and then each record against the one its
                key finds in the other, and a `reference<T>` by the record it names.  A
                pair met again while it is being compared counts as equal, so a cyclic
                value terminates.  Two operands that are one record are equal — the fast
                path, never the meaning.  IDENTITY is asked in the source: `&a == &b` /
                `&a != &b` answer whether both name one record, and `&` on one side only
                is refused.  No type redefines it (operators.md `(Op-Eq)`, @C134).  `!=` is
                the exact complement of `==` for every type, with each operand evaluated
                once.  Against the `null` literal `==` is the presence test, and two
                nullable operands are equal when both are absent.  Two vectors of
                DIFFERENT element types compare element by element in the same way when
                each element pair has a `==` without an `as` — the integer widths,
                `float` and `single` by value, nested vectors when their elements do — and
                are refused otherwise (`character` against `integer`, `boolean`, `text`,
                an enum).
  (E-Eq-Key)    a keyed collection's key comparison and key hash agree with `==` on the
                key's type: two keys are one entry exactly when `==` answers true.
```

**In words.** Arithmetic gives the obvious result when it fits. When it *can't* — overflow,
divide/modulo by zero — it yields **null** and the program **keeps running**; it does not
halt.  Where the value has to land somewhere that cannot hold null — a non-nullable declared
range — it takes that type's **default** instead (E-Uncomp-NN), which is `0` wherever the
range admits it.  What it is never allowed to be is whatever the hardware happened to leave
in the register: a wrapped or truncated result is in range, type-correct and unrelated to the
computation, which makes it indistinguishable from an answer.  Null says "this did not
happen"; the default says "this did not happen and I could not tell you"; a wrapped number
says nothing at all, and says it convincingly.  *"I could not tell you"* is the half
(E-Uncomp-Seen) removes: an author who cares writes `if !place` on the next line and is
told, while the value the slot holds is untouched — so the default stays the default for
every program that says nothing. Comparisons are the first exception to contagion: they let you *test* for null
(`x == null`) and give a **total order** with null sorting first, and this is **uniform across
scalar types** — `null == null` is always true, never type-dependent. (`float`/`single` null was
a NaN, so `null == null` used to be false and ordering unordered — deviation D-op-null-1, CLOSED
by keystone step 2 (2026-07-10); both are now uniform with the integer/char behavior.)

**Equality is what the value holds (E-Eq).**  Every variable is its own value (@C86), so `b = a`
makes a `b` equal to `a` whatever the type, and a `value struct` versus a `struct` — a layout
choice — cannot change an answer.  What `==` means is decided by what is written; how fast it is,
by the compiler: that two operands are one record answers `true` at once, and a cycle ends
because a pair already under comparison counts as equal.  A program that asks whether two names
are ONE record says so, `&a == &b`.  There is no `===`.  `!=` answers the complement of whatever
`==` answers, a type's own `OpEq` included — at a concrete site as inside a `<T: Equatable>` body
(issue #1581).  One place on both sides (`p.y == p.y`) has one answer whatever it holds, so the
comparison is warned (`self-compare`), and so is an order that is not the type's own.
(E-Eq-Key) keeps a keyed collection from disagreeing with `==`: a `hash` that held `0.0` and
`-0.0` as two entries while `0.0 == -0.0` answered true would be two answers to one question.

**`boolean` has equality but no ordering, and the ordering clause used to claim it anyway.**
`null == null`, `null == false` and `!=` all answer per the rule on a `boolean?`, but `<` on two
booleans is REFUSED at compile time — *"No matching operator '<' on 'boolean' and 'boolean'"* —
because no `OpLtBool` exists and `default/01_code.loft`'s `Ord` interface lists
`integer`/`single`/`float`/`text` and deliberately not `boolean`. That is a decision, not a gap:
`false < true` is a convention a program should have to spell out. The rule listed `boolean` in
the ordering clause for its whole life regardless — an over-claim measured and corrected by the
`@FR-E-NullArg` walk (2026-08-29), which is the kind of thing an uncited rule accumulates.

**The second exception is truthiness (E-Truthy).** `&&`, `||`, `!` and the `if`/`while`/`assert`
condition are not contagious — they read a null operand as `false` — which is
[DESIGN_DECISIONS.md @C73](../DESIGN_DECISIONS.md)'s three-state boolean, and is why `&&`/`||`
type as the non-null `boolean`. It is a genuinely separate exception from comparisons and was
simply missing here, so E-NullArg read as forbidding behaviour the language ships and documents.
See D-op-6 for what that cost.

**A `match` arm GUARD is deliberately NOT one of those positions, and that is not an oversight
to file.** It REFUSES a nullable — *"guard must be boolean, got boolean?"* — where the
neighbouring `if` coerces. The rule says "and nothing else" for exactly this reason: a guard
chooses between ARMS, so a null silently reading as "skip this arm" picks a different branch
with nothing said, while an `if`'s two outcomes are both written at the site. The cure is
spellable (`mb() ?? false`, `mb() == true`) and the diagnostic names it. Every listed position
was verified on both backends; the guard's refusal was too.

**Float division by zero is `inf`, and that is a decision, not an oversight.** `(E-Uncomp)`
read as covering it for years and the code never did; the carve-out above was added by the
`@FR-E-NullArg` walk (2026-08-29) after the rule sent it hunting a bug that was not there —
the third time an incomplete rule in this family produced a false positive. The reason is
recorded at `OpDivFloat` in `default/01_code.loft`: forcing NaN (loft#983) made ONE expression
answer two things — `inf` inline, where the `*Nullable` peer is emitted, and `null` once bound
or returned — split division from float OVERFLOW, which keeps `inf` in every position, and
made `a / b ?? 0.0` select the peer that never yields null, so the idiom every numeric library
uses to defend a divide guarded nothing. Integer `/0` stays null: an integer has no `inf` to
answer with.

**Under all of it is the spreadsheet model** ([DESIGN_DECISIONS.md @C80](../DESIGN_DECISIONS.md)):
a cell that can't compute shows null and never stops the other cells. A fault is *local* — it
degrades one value, never the whole run. The same holds for every uncomputable step (an
out-of-bounds index, a deref of an absent value): null, continue.

**Float `==` is exact, never epsilon.** For two *non-null* floats, `==`/`!=` compare the IEEE
values exactly — `1.0 == 1.0000000001` is **false**, `0.1 + 0.2 == 0.3` is **false** (the sum is
`0.30000000000000004`), and `!=` is the exact complement of `==`. There is no tolerance band. The
ordering operators (`<` `<=` `>` `>=`) agree with it: among non-null floats they form a **total
order** — NaN cannot occur (it is represented as null, D-op-null-1), so exactly one of `a < b`,
`a == b`, `a > b` holds for every pair, and no value is ever both `<` and `==` its neighbour.
`single` (32-bit) behaves the same. Verified both backends.

### Integer division and modulo — truncate toward zero, dividend-sign remainder

```
  (E-Op-IntDivMod)   refines (E-Op) for integer `/` and `%`: `/` TRUNCATES toward zero and
                     `%` returns the remainder with the SIGN OF THE DIVIDEND, so
                     `a == (a / b) * b + a % b` holds for every non-zero `b`:
                       -7 / 2  == -3      7 / 2  == 3       -7 / -2 == 3
                       -7 % 2  == -1      7 % -2 == 1       -7 % -2 == -1
                     (E-Uncomp still governs `b = 0`: both `/` and `%` yield null — and
                     `MIN / -1`, whose quotient does not fit, AND `MIN % -1`, whose
                     remainder would be 0: the pair is one operation whose quotient
                     overflows, so both halves are null, on both backends.)
```

```
  (E-Concat)  `+` JOINS into a text when one operand is text and the other is text or a
              character, or when both are characters: `'a' + 'b'` is "ab", `'a' + "cd"` is
              "acd", `"cd" + 'a'` is "cda".  A CHARACTER with an INTEGER is arithmetic on
              the code point and answers an integer, whichever side the character is on:
              `'a' + 1` and `1 + 'a'` are both 98, and `c += 1` on a character place is
              refused because that integer does not fit it — `(c + 1) as character` is the
              next letter.  A character with any other operand (a float, a boolean, a
              record) is refused at compile time and names interpolation, `"{c}{x}"`, as the
              spelling that puts the two side by side.  Once a run has joined (a text on the
              left), every later `+` joins: `'a' + 'b' + 1` is "ab1".
```

**In words.** Integer `/` drops the fractional part toward zero rather than flooring toward
`-∞` — `-7 / 2` is `-3`, not `-4` — and `%` always carries the sign of the **dividend**, its
matching remainder (`-7 % 2` is `-1`, `7 % -2` is `1`). This is the C/Rust convention, one of
two legitimate, self-consistent choices (the other floors, as Python/Ruby do) — so it is a
place a backend could silently diverge (Rust's native `/`/`%` already truncate; an
interpreter or a future backend implemented against a floor-toward-`-∞` intuition would not),
which is exactly why it belongs in the shared contract rather than being left "the obvious
result when it fits." The stdlib `floor_mod(a, b)` is the companion for the cyclic case that
genuinely wants the divisor's sign and a `[0, b)` result — `floor_mod(-7, 2) == 1` — so
circular indexing (`grid[(i - 1).floor_mod(w)]`) never silently reads a negative index the
way a bare `%` would. [DESIGN_DECISIONS.md @C94](../DESIGN_DECISIONS.md) (commit `a2eaba66`);
verified both backends.

### `??` — a non-null fallback (no trap mode)

```
  (E-Coalesce)   ⟨e ?? d, σ⟩ → ⟨v, σ⟩   if  e → v  with v ≠ null     (d is NOT evaluated)
                 ⟨e ?? d, σ⟩ → ⟨d, σ⟩   if  e → null                (d is reduced only now)
```

**The fallback is evaluated only when it is needed.** `e` is reduced first, once. When it
answers a value, `d` is not reduced at all: a function call written as the fallback does not
run, and its effects do not happen. When `e` answers null, `d` is reduced then, once. It is
what a programmer expects of a default — the cost and the effects of computing one are paid
only by the case that uses it — and it is what makes `cache[k] ?? compute(k)` usable. Both
backends agree; the slot matrix holds it with a counted call on the right of a present and of
an absent left (`rd-coal-right-present`, `rd-coal-right-absent` in
`scripts/syntax_slots.tsv`).

**In words.** `??` supplies a fallback for a null: `(a * b) ?? 0` is "a*b, or 0 if it couldn't
compute." There is **no** context-dependent "trap-suppression mode" any more — an op yields
null whether or not it sits under `??` (@C80); `??` just decides what to do with that null.
(This is what closes the old D-op-3.)

### `assert` — the message is for the failure

```
  (E-Assert)     ⟨assert(c, m), σ⟩ → ⟨(), σ'⟩        if  ⟨c, σ⟩ → ⟨true, σ'⟩     (m is NOT evaluated)
                 ⟨assert(c, m), σ⟩ → halt with m'      if  ⟨c, σ⟩ → ⟨false, σ'⟩
                                                       and ⟨m, σ'⟩ → ⟨m', σ''⟩   (m is reduced only now)
```

**In words.** `assert` reduces its condition first, once.  When the condition holds, the
message is not reduced at all: a call written in it does not run, and its effects do not
happen.  When the condition fails, the message is reduced then, once, and the run halts
with it — a development or test run; a `--production` run reports it in the log and goes on
(@C66).  A shipped build (`--ship`) never halts on one and evaluates as little as the program
allows (@C202): an assertion whose condition has no effect is gone, condition and message, and
one whose condition has an effect evaluates the condition and nothing else.  So a shipped build
answers as the program with its assertions deleted.  The same holds for a field's `assert`, and
for a call of a function that answers nothing and is assertions once they are gone (`assert_eq`,
`assert_ne`, a user's checker) when no argument has an effect.  An effect is a call whose gate
updates or appends ((Cap-Safe)), a write to a store the condition did not make, a call through
a function value, or a call of a function whose body has one; an unknown counts as one.  `assert` is in this the same as `??` ((E-Coalesce)): the operand that is only
needed on one path is evaluated only on that path.  It is therefore NOT an ordinary call
under `(F-Args)`, whose arguments are all reduced before the body.

Two consequences a test must know: a message that would itself fault stays unseen until
the assertion fails, and a side effect written in a message cannot be relied on.  The
condition is a truthiness position ((E-Truthy)).  The slot matrix holds both operands with
a counted call (`ct-assert`, `ct-assert-message` in `scripts/syntax_slots.tsv`).

### `x?` — a fallback to the TYPE's default (@PLN116)

```
  (E-Default)   ⟨e?, σ⟩ → ⟨v, σ⟩                        if  e → v  with v ≠ null
                ⟨e?, σ⟩ → ⟨construct_default(τ), σ'⟩    if  e → null
                                                        where τ is e's STATIC type and, for a
                                                        record / collection τ, σ' is σ extended
                                                        with a FRESHLY constructed value
```

**In words.** `x?` is `x ?? <the default the type gives>`, so it reduces exactly like
`(E-Coalesce)` except that the fallback is not written at the site — it comes from the type.
`construct_default` and its domain `has_default` are defined once in
[types.md § Defaults](types.md); `x?` on a type with no default does not reach this rule at
all, because it is rejected at compile time.

Two things this rule is pinning that are easy to get wrong:

- **The fallback is chosen by the STATIC type, not the runtime value.** There is no value to
  inspect — `e` reduced to `null`, which carries no type. So `(E-Default)` is the one
  evaluation rule that reads the typing derivation, and a backend must therefore resolve the
  default at compile time. (`(E-Coalesce)` needs no such thing: its fallback is an
  expression already in the program.)
- **The default is a FRESH value, never a shared one.** For a record or collection, each
  evaluation of `e?` constructs its own — `points[i]?` twice yields two distinct `Point{}`s.
  A shared singleton would alias: mutating one discharge's result would be visible through
  another's, which the ownership model ([ownership.md](ownership.md)) forbids for a value
  the expression owns.

**Falsifying program.** The two discharges sit at opposite ends of the precedence ladder
([grammar.md `(G-Post-Default)`](grammar.md)), so on a *binary* result they need opposite
parenthesisation — the one place they are not interchangeable by eye:

```loft
a = 10;  b = 0;
a / b ?? 0      // 0     — `??` is LOOSEST, so it discharges the division
(a / b)?        // 0     — same, parenthesised
a / b?          // refused — `?` is TIGHTEST: this is `a / (b?)`, a divisor of 0 (types.md `(N-Default-Div)`)
```

### Observability — a dropped write is reported where it is UNGUARDED

```
  (E-Report)   an uncomputable divide/modulo-by-zero yields null (a float one `inf`) and,
               at an UNGUARDED site, logs ONE Warn-level `divide_by_zero` line — wherever
               the operation sits: a statement, a `return`, an argument, a format-string
               hole (F-FaultSafe), on both backends.  An index read out of range does the
               same with `index_out_of_bounds`.  A GUARDED site (the operand of `??` / a
               following null-check) emits the silent `*Nullable` op and logs nothing; the
               value is the same either way.  Integer OVERFLOW stays silent: its null is
               the signal (also the rustc-release default — never a wrapped wrong answer).
               `--dev-soft-halt` names each fault in development, at the same position
               the log line names (@C80, owner 2026-10-21).
               A DROPPED WRITE (H-Write-Else's "did not take", a lock fault excepted, which
               reports its own under (H-WriteLocked)) is reported the same way, ONCE, in every
               build kind, when the statement has no `else`: an index out of range by the
               access that found it (`index_out_of_bounds`, naming the index and the length),
               an absent key or a null view by the write (`write_dropped`).  A store with an
               `else` reports nothing (the arm owns the failure).  The line names the
               statement on both backends.

  (E-Uncomp-Seen)  `place = v else { B }` (H-Write-Else) is the form that observes it; the
               older `if !place` on the next statement stays accepted, with this meaning.
               Where (E-Uncomp-NN) applies — the target type cannot hold null, so the
               slot took `default(τ)` and the null IS NOT the signal — the failure is
               nonetheless OBSERVABLE, by `!place` in the condition of the `if` that is the
               statement immediately after the store.  It answers true exactly when
               (E-Uncomp-NN) fired for that store and false otherwise, and it changes
               NOTHING else: the slot holds the same `default(τ)` it holds with no test
               written, and the store is then a GUARDED site under (E-Report).
               One statement further apart the observation is not available, because the
               only thing that could carry it is the place, and the place is storage —
               a status bit beside every element would cost the density the narrow widths
               are declared for.  Absent the test, nothing is produced.
```

**In words.** The fault stays a *value*, never a halt (E-Uncomp), but loft is not blind to it:
an uncomputable you did **not** defend — a bare `a / 0` — also writes one Warn log so it is not
invisible, while a site you *explicitly* defended (`a / b ?? 0`) is silent because you already
said how to handle it. A read bound to a name is guarded by the first statement that mentions the
name, if that asks whether the value is there (`if x == null`, `if !x`, `absent = x == null`, a `match`
with a `null` arm).  A comparison (`x == 3`) hands the null on, and a later `x ?? 0` has `x` for its
operand and not the read, so the read reports. Overflow is silent everywhere — common enough that a per-site log would
be spam, and the null result already shows it. The Warn is **silent on a default CLI run** (no
logger attached) and surfaces when a logger is — which is how a test *validates* the fault fired
(see `runtime_logging.rs::prod_divide_by_zero_logs_and_continues`). The opt-in `--dev-soft-halt`
debug flag still surfaces these recoverable faults (uniformly: div0, overflow, OOB) for one-shot
breakage triage — it is an explicit debugging tool, NOT a dev/test/prod mode, so it does not break
E-Uncomp's mode-independence.

### State steps

```
  (E-Var)    ⟨x, σ⟩ → ⟨σ(x), σ⟩
  (E-Asgn)   ⟨x = v, σ⟩ → ⟨v, σ[x ↦ v]⟩                 (the LHS place reduces first —
                                                        left-to-right — THEN the RHS, by E-Left)
  (E-Seq)    ⟨v ; s, σ⟩ → ⟨s, σ⟩
  (E-IfT)    ⟨if true { s } else { t }, σ⟩ → ⟨s, σ⟩      (and E-IfF for false)
```

**In words.** A variable steps to its stored value; an assignment reduces its left-hand
place first (left-to-right), then its right side, then updates the store; a sequence drops a
finished statement; an `if` picks the branch
its (already-evaluated) condition selected.  A place given the value it holds (`p.x = p.x;`)
changes nothing, and is warned (`self-assign`). Standard — pinned here only so both backends
share them.

A right side that a `break`, `continue` or `return` leaves has no value `v`, so the step that
updates the store is never taken: the place holds what it held, whatever part of the value was
made by then.  The same goes for `op=`, whose step 5 is the only write.  Guards:
`loft-suite/rules/operational/E-Asgn/3604-a-value-that-is-left-writes-nothing.loft` and its twin
under `E-Asgn-Compound/`.

### Compound assignment — the place evaluates exactly once

```
  (E-Asgn-Compound)   ⟨place op= e, σ⟩ steps as:
                      1. reduce place's ADDRESSING sub-expressions — index exprs, a
                         container-producing call — to values, EXACTLY ONCE, binding
                         each to a hoisted temp slot t̄ (left-to-right, by E-Left);
                      2. ⟨t̄, σ⟩ → ⟨v₁, σ⟩                       (read through t̄)
                      3. ⟨e, σ⟩ → ⟨v₂, σ⟩                       (reduce the RHS)
                      4. ⟨v₁ op v₂, σ⟩ → ⟨v, σ⟩ or ⟨null, σ⟩    (by E-Op / E-Uncomp)
                      5. σ' = σ[t̄ ↦ v]                          (write through the SAME t̄)
                      ⟨place op= e, σ⟩ → ⟨v, σ'⟩
```

**In words.** `place op= e` is not the naive desugaring `place = place op e` — that would
reduce `place`'s addressing sub-expressions **twice** (once to read, once to write), and if
one of them is side-effecting or divergent (`w[next()] += 5` where `next()` returns 1 then 2),
the read and the write land on **different slots** — a plausible-looking, silently wrong
result with no error. Instead, the addressing sub-expressions — an index, or a call that
produces the container/struct being indexed — are evaluated **exactly once** and bound to a
temp; both the read and the write go through that same temp. This holds for **every** place a
compound assignment can target, including a struct field at a nonzero offset reached through
a call-index (`w[idx()].y += 5` calls `idx()` once, and reads/writes the same element's `y`)
and nested indices (`m[i()][j()] += n` evaluates `i()` once and `j()` once, not per read/write
or per nesting level). Contrast `E-Asgn`: a plain `x = v` already writes its place once, so
there is no double-eval to close. [DESIGN_DECISIONS.md @C92](../DESIGN_DECISIONS.md); verified
both backends — `loft-suite/attic/scripts/pln102-f2-place-once.loft`.

**Step 4 is `(E-Op)` on BOTH operand types, and step 5 writes the result.** The operator is
resolved on the place's type and the right side's OWN type, exactly as the plain `place op e`
is: `f += 1` on a `float` adds an integer to a float, and `a -= 1` reaches
`OpMin(self: V, o: integer)`. The place keeps its type, so a composed value it cannot hold is
refused naming all three (*"`+=` on integer with float computes float, which the integer place
cannot hold"*). A right-side struct literal is a value of its own, never built into the place.
At a RECORD place (a field, an element, a `&` link to one) step 5 copies the composed record
into the place, as `=` does there. Oracles:
`loft-suite/rules/operational/E-Asgn-Compound/1819-a-compound-assignment-computes-its-operator-on-both-operand-types.loft`,
`loft-suite/rules/operational/E-Asgn-Compound/1819b-a-compound-result-the-place-cannot-hold-is-refused.loft`.

**A list literal is worked out whole before its list grows.**  Step 3 reduces every part of
`v += [e₁, e₂, …]`, in the order written (`E-Left`), and step 5 appends them together.  So what a
part adds to the same list through another name stands before all of them, and a part written
ahead of a call has the value from before it, whatever the element type, and whatever the number
of parts.  Oracles:
`loft-suite/rules/operational/E-Asgn-Compound/3745-a-literal-is-worked-out-before-its-list-changes-by-another-name.loft`,
`loft-suite/rules/operational/E-Asgn-Compound/3745-a-literal-keeps-its-order-however-long-it-is.loft`.

**A right side whose body shows a write of the place is refused (@C215)**, with the way out in
the message: take the value first (`x = f(o); o.n += x;`).  The written-out `place = place op e`
is the same statement and is refused with it; `place = e op place` reads the place after `e` and
is not.  Shown is an assignment or a list operation inside `e`; a call of the same file whose
body writes the same field or the whole record, or hands it to a call that changes anything of
it; and a call of another file that changes anything of what it is handed, whose body a file
built alone does not read.  A write no body shows — through a function value, or through two
names of one record — is not refused, and such a line answers by the steps above for a number
and a text, while a list keeps both additions.  Oracles:
`loft-suite/rules/operational/E-Asgn-Compound/a-right-side-that-changes-the-place-it-is-added-to-is-refused.loft`,
`loft-suite/rules/operational/E-Asgn-Compound/a-right-side-that-leaves-its-place-alone-is-added.loft`.

### Compound assignment through a discharge — the `?` is on the READ

```
  (E-Asgn-Discharge)  ⟨place? op= e, σ⟩  →  ⟨place op= e, σ'⟩   where
                      σ' = σ[place ↦ construct_default(τ)]   when σ(place) = null
                      σ' = σ                                 otherwise
                      — and `place` is addressed EXACTLY ONCE, by (E-Asgn-Compound).
                      A discharge is not a place: `place?` is a VALUE, and what the `?`
                      says on the left of an assignment is which value to READ when the
                      place is null.  The write lands in `place`.
                      `place? = e` therefore means `place = e` — a plain assignment has
                      no read to discharge.
                      ⟨place! op= e, σ⟩  →  halt "place is null"      when σ(place) = null
                                         →  ⟨place op= e, σ⟩        otherwise
                      — the `!` says the value is there (N-Present), so an absent place
                      halts as reading `place!` does, BEFORE `e` runs, for every type a
                      place has.  `place! = e` reads nothing and is `place = e`.
                      An explicit `(a ?? d)` names two values and no place; it takes no
                      assignment at all.  ENFORCED at the assignment dispatcher, above
                      `assign_var_nr` — reached any later, a `text` target is an ICE
                      rather than a diagnostic (loft#1212).
```

**In words.** `x? += 3` on a null `x` is `3`, not null: the `?` picked what to read, the
statement still writes `x`. It is the accumulate-from-the-zero idiom, and it composes with
the once-only rule above — the place's addressing is evaluated once for the read, the
discharge and the write together. For a COLLECTION the discharge is what `op=` already
does (appending to a null collection builds the empty one first), so `b.d? += [r]` and
`b.d += [r]` agree; for a scalar or `text` they differ, because a bare `op=` PROPAGATES
(`(N-Prop)`: `null + 3` is null) and that difference is the whole reason to write the `?`.
Delivering the discharge reads the place a second time — once to ask whether it is null,
once to write the default in — so it is read through the temp (E-Asgn-Compound) already
binds, never off the spelling the author wrote. `w[idx()]? += 1` therefore calls `idx()`
**once**, and the discharge and the operation land on the element that one call named; read
off the original spelling instead it calls twice and reads one element while writing the
next, which is the corruption the once-only rule exists to prevent.
`x! += 3` halts on a null `x`, a collection included, and is `x += 3` otherwise.
[DESIGN_DECISIONS.md @C92](../DESIGN_DECISIONS.md), [types.md (N-Default)](types.md);
verified both backends — `loft-suite/attic/scripts/1205-a-discharged-place-writes-through-to-its-place.loft`.

**A discharge INTERIOR to the place is a different question, and this rule does not reach it.**
`h.i?.x = …` discharges `h.i` and then names `.x`, so the target is an interior place
(`H-View`) and the statement is an ordinary write — there is no `place?` at the top for the
rule above to rewrite. What still has to hold is that the write RESOLVES to the binding it
reaches: `h.i?.x = …` roots at `h` exactly as `h.i.x = …` does, so
[binding.md (Const-Value)](binding.md) keeps rejecting it on a `const h`. While the resolver
stopped at the discharge and answered "no binding at all", it did not — a `const` parameter
was mutated in silence and the caller saw the new value, on both backends, with no diagnostic
(loft#1211). One home answers what a discharge was applied to for both questions, so which
place a discharged TARGET was reading and which binding a write THROUGH one reaches cannot
drift apart; verified both backends —
`loft-suite/rules/binding/Const-Value/a-value-const-binding-refuses-a-write-whatever-name-or-route-reaches-it-refused.loft` (its interior-discharge section),
`loft-suite/attic/scripts/1211b-a-place-behind-an-interior-discharge-is-written.loft`.

---

## Deviations

**OPEN: 4.**
- **D-op-1** — there is no shared operational semantics — the interpreter is the spec.  Not
  resolvable in a release: two implementations, and nothing links them into one executable
  semantics outside the tests that run both; @PLN89's differential oracle narrows it, and each
  divergence it catches is filed on its own.
- **D-op-2** — interpreter/native divergences are test-caught, not definition-caught.  Not
  resolvable in a release, for D-op-1's reason.
- **D-op-28** *(loft#3482)* — (E-Place-Held), an element of a NESTED list the called function lets grow by a path <!-- doc-lint: ok -->
  with a `!` (`e.defs[0]!.list += […]`).  Handed as a written-out path (`e.defs[0]!.list[1]!`) it is
  read from the room the list left; handed as `def(e, 0).list[1]!` to a function that also writes
  it, the write is lost instead of refused; issue #3482 holds the repro.

- **D-op-29** *(loft#3532, loft#3724)* — (E-Place), a write beside an operand that moves its element, where <!-- doc-lint: ok -->
  the position does not follow.  It lands in the element that stands at the old position afterwards: behind a
  `-> &τ` call that answers no one path, or the element of an argument that is no path itself; beside a `sort_by` whose key function is not known where it is called; where
  a literal whose fields are all plain values is written over a whole element (`v[1] = D { n: f(v) }`); beside a call through a function value whose function is not known where it is
  called, is a closure handed on that captured the list, or one handed on that moves the list it is given
  (`run(e, fn(e: E) -> integer { e.ds.insert(0, new(k)); 9 })`, with `k` from outside); in a function that calls itself, or is reached again
  through others, where more than one level holds such a write to one list: the outermost follows, those below it do not
  (`e.ds[k - 1]!.n = wr(e, k - 1)` in `wr`); where the operand moves the list a member of a linked
  group is itself written in; and where the operand reaches the list by another name than the place does, and that
  name or the place's stands for an element (`d = &h[0]!; d.l[1]!.n = front(h[0]!.l)`).  A `-> &τ` call with an effect of its own that answers no one path is refused there.

The full register — these entries in full, plus every closed one with its dates and
issue numbers — is the companion [operational-history.md](operational-history.md).

## Conformance

The pinned rules are checkable directly: `5 / 0` is **null** and execution continues (an
unguarded site also logs a `divide_by_zero` Warn — **only with a logger attached**, i.e.
`--log-conf`/a `log.conf` beside the script; `raise_recoverable` is a no-op when
`database.logger` is `None`, so a bare run shows nothing and that silence is not a
counter-example to this rule); `a + 1` at `a = i64::MAX` is **null** and
continues; `(i64::MAX + 1) ?? 0` is `0` (E-Coalesce); `integer` null is `i64::MIN`.
(E-Truthy) is checkable the same way and needs the RAW compare to see it: `b: boolean =
true && maybe()` is `false`, so `b == false` is true and `b == null` is false — `!b` cannot
tell those apart, because `!` is itself a truthiness position. Guard
`loft-suite/rules/operational/E-Truthy/a-boolean-operator-answers-a-definite-boolean.loft`.
D-op-1/D-op-2's falsifier is any program where the interpreter and `--native` disagree —
e.g. #433's cbor `read_value` (interp `20`, native E0308 pre-fix). When the rules become the
shared oracle, that disagreement is the definitional error, and this doc is the definition it
fails against.
