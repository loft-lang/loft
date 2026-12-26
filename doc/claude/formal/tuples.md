<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# formal/tuples.md — semantics for tuples (strict)

**Catalogue:** @F (tuples), @PLN89 (differential oracle). Reference: [TUPLES.md](../TUPLES.md).

> **Rules then deviations** (see [README](README.md)). This is the relation for **tuples** —
> anonymous positional products: construction, element projection, and destructuring. It extends
> [operational.md](operational.md) (eval order, assignment) and [calls.md](calls.md) (a tuple is
> a first-class argument / return). Every rule is a **user-visible contract** verified on both
> backends.

## Notation

Uses [operational.md](operational.md)'s `⟨e, σ⟩ → ⟨e', σ'⟩`. A tuple value is an ordered
`(v₁, …, vₙ)` with `n ≥ 2`; its type is `(τ₁, …, τₙ)`. `t.i` is the `i`-th element (0-based, a
compile-time index).

---

## Rules

### Construction — positional, left to right, at least two elements

```
  (T-Cons)   ⟨(e₁, …, eₙ), σ⟩   evaluates e₁, …, eₙ LEFT TO RIGHT (operational.md E-Left) into
             the tuple value (v₁, …, vₙ),  n ≥ 2.  A HEAP element is COPIED in, exactly as
             [binding.md](binding.md)'s `B-Copy` copies a plain bind: the tuple's element and
             the source are INDEPENDENT afterwards, and mutating either does not reach the
             other.  Aliasing is admissible only where it cannot be observed — the source is
             dead after the construction — which is the same last-use elision the STRUCT
             constructor already applies (`LOFT_NO_MOVE_ELIDE` restores the copy).  A
             PARAMETER handed to a tuple keeps aliasing its caller: that is `B-Ref-Alias`, and
             it is a property of the parameter rather than of the construction.  "A HEAP element"
             is every heap kind and every SOURCE: a local, a member of another tuple, a field or
             element PROJECTION, and a member read through a `&(…)` link.  It is decided by the
             member's TYPE and not by the base it is read off, so `(B-View-Base)` — which makes a
             plain bind off a BORROWED base a view — does not reach a literal's member; reading
             the two as one question is what left a COLLECTION member aliasing while its struct
             and tuple-member siblings copied (loft#1674).  `Parser::tuple_member_owned_copy` is
             the one home, and the question it asks of the member type is whether a copy would
             double-release a droppable, which `copy-of-droppable` refuses outright.
  (T-Paren)  a single parenthesised expression `(e)` is NOT a tuple — it is just grouping.  A
             tuple needs ≥ 2 comma-separated elements.
```

**In words.** `(3, 7)` builds a 2-tuple, evaluating the elements in source order. Tuples are
anonymous (no declared type name) and positional — the elements can be of different types
(`(integer, text)`). A lone `(e)` is ordinary parenthesisation, not a 1-tuple; the minimum tuple
width is 2. And a tuple given a heap local takes a COPY of it, so `t = (vl, 9); vl[0] = 41`
leaves `t.0[0]` unchanged — the same answer `S { v: vl }` and `[vl]` give, because a constructor
handing a value to a new name is the same step a plain bind is (D-tup-4).

### Projection — `.i` reads the i-th element

```
  (T-Proj)   ⟨t.i, σ⟩ → ⟨vᵢ, σ⟩         where t = (v₀, …, vₙ₋₁) and 0 ≤ i < n; i is a COMPILE-TIME
             index (a literal), and its type is τᵢ.  An out-of-range i is a STATIC error.
```

**In words.** `t.0` is the first element, `t.1` the second, and so on — the index is a literal
fixed at compile time (not a runtime value), so its element type is known statically and an
out-of-range `.i` is a compile error, never a runtime null. (Verified: `(3,7).0` is `3`,
`.1` is `7`.)

### Destructuring — bind the elements positionally

```
  (T-Destr)  ⟨(x₁, …, xₙ) = e, σ⟩ → bind each xᵢ to the i-th element of the tuple value of e.
             The arities must match (n members for an n-tuple), positionally.
             A member xᵢ is a NAME or any PLACE a lone assignment may target (a field, a
             nested field, a vector element).  e is evaluated ONCE, before any member is
             written, and each member is then the store  xᵢ = eᵢ  — with that store's
             conversion, narrowing, nullability and copy; a name the author declared keeps
             its declared type (N-Decl).
```

**In words.** `(a, b) = (5, 9)` binds `a = 5`, `b = 9` — a positional unpack. It composes with a
tuple-returning call: `(x, y) = pair()` unpacks the returned tuple directly (verified: `2 3`).
The members may be fields or elements as well as names: `(w.sq, w.sr) = hex(w)` writes two
fields, and because the right-hand side is evaluated first, `(p.x, p.y) = (p.y, p.x)` swaps.
Each member is an ordinary store (@C64, @C65), so `(s.f, b) = (300, 1)` into a `u8` field is
refused exactly as `s.f = 300` is, and into a `u8?` field holds null.

### Tuples as call arguments and returns

```
  (T-Ret)    a function may return a tuple type `(τ₁, …, τₙ)`; the returned tuple is an
             INDEPENDENT value (calls.md F-Ret), commonly unpacked at the call site by T-Destr.
```

**In words.** A tuple is a first-class value — you can return one (`fn pair() -> (integer,
integer)`), pass one, and unpack it at the caller. Returning a tuple is the idiomatic
"return two things," and the result is independent like any return (calls.md).

⚠ **A tuple YIELDED by a generator is the one position with a decided edge, and it lives in
another chapter.** `--native` refuses a `yield` whose tuple has a `text` member or a nested one,
naming the type and the cure (wrap it in a struct), where `--interpret` runs it —
[coroutines-history.md](coroutines-history.md) D-cor-2, closed 2026-08-28 with the channel ladder
that decided it. It is written down there and was not written here, so a reader of this chapter
met it as an ICE-shaped surprise (measured 2026-09-25, during the `(T-Destr)` walk). A decided
edge a reader cannot reach from the rule it bounds is, for that reader, undecided.

**A tuple type takes no `?`.** `(N-Opt)` licenses `τ?` for every τ and a tuple is the one former
with no representation for absence: it is its members' bytes, so `(L-Null)`'s sentinel has no
value to reserve and `(L-Null-Tag)`'s discriminant is for a struct stored INLINE. So
`(integer, integer)?` is refused at the declaration, in every position, naming the two cures —
nullable MEMBERS (`(integer?, text?)`), or a `struct` wrapper, which can be `?`. `(N-Index)`
still builds the type where the type parser cannot spell it (`v[i]` on a `vector<(τ, τ)>` IS
`(τ, τ)?`), and every USE of that value is a discharge: `t?` gives the members' defaults,
`t ?? (…)` a default of your own, and an undischarged member read or destructure is refused with
the same two cures. The gap between the rule and the model is
[types-history.md](types-history.md) D-Opt-NoNull, and loft#1423 carries the design call.

### Absence — a tuple type is never nullable; a tuple read as null is all-null members (`T-Absent`)

```
  (T-Absent)  a TUPLE TYPE is never nullable — `(τ₁, …, τₙ)?` is refused BY NAME at every
              declaration (types.md N-Opt: a tuple is its members' bytes and has no value to
              spend on absence).  ABSENCE BELONGS TO THE `?`, NOT TO THE MEMBERS: exactly one
              tuple can be absent, the IN-FLIGHT `(τ₁, …, τₙ)?` that a read which MISSES
              produces — `v[121134133]` on a vector<(τ₁, τ₂)> (N-Index), a keyed miss, a generic
              `T?` instantiated at a tuple, a decoded document whose key is missing.  That type
              lives in a local VARIABLE and nowhere else: no author can DECLARE it, and the
              compiler carries it with the `?` on the outside (`Optional` around whichever home
              the value lives in — the stack tuple, or the `__tuple<…>` record a heap-carrying
              tuple is boxed into).  Every OTHER tuple EXISTS, whatever its members hold: a
              written `(τ₁?, …, τₙ?)`, a declared member-nullable return, a field read.
              `(null, null)` written down is a tuple that is THERE, holding two nulls.

              So the operators split, and the split is decided by the TYPE ON THE LINE even
              though both spellings hold the same all-null bytes at run time:
                `t?` / `t ?? d`   discharge an ABSENCE — legal on the in-flight tuple, and a
                                  REFUSAL on a tuple that exists, which has none.  The refusal
                                  is on the SUBJECT: `(N-Index)` trusts a CONSTANT index, so
                                  `v[0]` is typed without the `?` yet is still an element read
                                  that can miss, and it discharges like `v[i]`.
                `t == null`       asks the in-flight tuple's MEMBERS — all null is how that
                                  absence is represented — and is constantly FALSE for a tuple
                                  that exists (`!=` constantly true).
                                  `v[5] == null` at a trusted index is an element read, typed
                                  without the `?`: it asks whether the ELEMENT is there, so a
                                  stored `(null, null)` is not null and a miss is.
                `a == b`          compares tuples that EXIST, element by element; a side that is
                                  absent makes `==` false and `!=` true.
                `t.i`             is `τᵢ?` on an in-flight tuple (N-Prop); N-Store polices where
                                  it lands, and discharging THAT member is the cure the refusal
                                  above names.
              An in-flight tuple STORED into a slot whose members are each nullable is the
              sanctioned move: the nulls land, and the slot then holds a tuple that exists.  A
              slot with a non-null member keeps N-Store's report, per member.

              ⚠ The in-flight tuple carries NO TAG (the layout a stack `(τ, τ)?` would need is
              declined in DESIGN_DECISIONS @C119), so an element that EXISTS holding all-null
              members is indistinguishable from a miss — `v[i] == null` is true for both.  That
              is a consequence of the representation, not a defect, and `1477b` pins it.

              Owner rulings: 2026-09-07 (loft#1423) a tuple has no faithful document form, so
              its absence is presented as the tuple that exists with nothing in it; 2026-09-16
              settles the rest of the paragraph above — `?`/`??` reach the in-flight tuple only,
              and a tuple a program writes down exists.  D-tup-10 closed there.
```

### Representation — a tuple IS a record (`T-Record`)

```
  (T-Record)  a tuple (τ₀, …, τₙ) IS a record whose fields are named 0 … n.  Each member is
              what a field of its type is — a narrow integer is narrow, a `text` member is the
              tuple's own text — and obeys every rule a record field obeys: a copy is a copy of
              each member (binding.md B-Copy), a release releases each, and `&t.i` names member
              i as `&r.f` names field f (binding.md B-Ref-Lvalue).  It may live on the stack,
              and where it lives changes nothing about its members.  The record layout is the
              DEFINITION (layout.md L-Tuple); any other representation — the interpreter's
              stack form, a struct of native types in a compiled target's own field order — is
              derived from that layout and kept only where no program can tell the difference,
              a `&` link to a member included (@C139).  A tuple handed over by a native library
              in its own representation is FOREIGN data (binding.md Const-Foreign).
```

**In words.** A tuple is a struct whose fields happen to be called `0`, `1`, … instead of having
names. So everything a struct field does, a member does: a `u8` member holds a `u8`, a `text`
member is the tuple's own text, copying a tuple copies its members, and a `&` link can name a
member (`c = &t.0`) exactly as it names a field. The compiler may keep a tuple in a faster form — a
plain Rust tuple on `--native`, a stack form in the interpreter — but only where nothing the
program does can tell that form from the record.  The record is the LAYOUT, not the passing rule:
a tuple is a value, so a tuple handed to a by-value parameter is the callee's own, members
included ([calls.md](calls.md) `F-ParamTuple`), where a record parameter shares its store.

### Reference tuples — `&(…)` writes the caller's elements in place

```
  (T-Ref)     a BINDING may be declared `&(τ₁, …, τₙ)` — a parameter, or a local written
              either way binding.md B-Ref-Intro allows (`b: &(…) = a`, `b = &a`).  It denotes
              the bound tuple itself: a projection `p.i` reads that tuple's element and an
              assignment `p.i = e` writes it, both through the tuple's stored reference at the
              element's own offset — the same `(ref, offset)` pair an ordinary struct FIELD
              uses (binding.md B-Ref).  For a parameter the tuple is the CALLER's; for a local
              it is the source variable's, so the two positions are one mechanism and not two.
              A tuple PATTERN over the binding, and a DESTRUCTURE of it (`(a, b) = p`), are
              each a projection of every element at once, so both read each element through the
              reference exactly as `p.i` does, and a heap member read that way borrows the tuple
              rather than owning a copy.  Reading the binding as a tuple has ONE home,
              `Parser::ref_tuple_subject`; a site that tests the type for `Type::Tuple` instead
              answers no for both representations and refuses what this rule admits.
  (T-Ref-Rep) the tuple a `&(…)` names is a `__tuple<τ₁, …, τₙ>` RECORD — the same record a
              heap-tuple RETURN, the loop variable over a `vector<(…)>`, a `vector<(…)>`
              element and a struct's tuple field already are, so a link names each of them
              the way a `&S` names a record.  A tuple LOCAL that is the source of such a link —
              bound to a `&` local or passed to a `&(…)` parameter, declared above or below the
              call — is built as that record; every other tuple local keeps its stack form, so
              a program with no `&(…)` is unchanged by this rule.  The record's members are the
              LOCAL's types, never the literal's: `w: (integer, Entity) = (1, IceWall { … })`
              is a `__tuple<integer,Entity>`, because a variant widens into its enum (types.md
              `(C-Var)`), and `t: (u8, integer) = (250, 5)` is a `__tuple<u8,integer>`, because
              the link names the declared tuple.
  (T-Ref-El)  every τᵢ is a scalar (`integer` of any width, `float`, `single`, `character`,
              `boolean`, a value enum) or a type a struct FIELD can hold — `text`, a struct, a
              vector, a keyed collection, a struct-enum.  What the record cannot spell or lay
              out as a field is a STATIC error naming the element type: a NULLABLE element, a
              fn-ref, a nested tuple.  A `&(…)` containing a type declared LATER in the file
              is the record form it is with the type declared first (calls.md
              `(F-Order)`).  Never a runtime fault and never an ICE, and
              asked wherever the `&` is WRITTEN, so a `&(…)` a signature refuses cannot be
              accepted at a local.
  (T-Ref-Src) the source of a `&(…)` is a tuple PLACE: a tuple variable, a vector element
              (`b = &v[0]`, `b: &(…) = v[0]`, `f(v[0])`) or a struct field (`b = &s.pair`,
              `f(s.pair)`), at any depth (`&h.rows[1]`).  The link names the record holding the
              tuple, and a write through it lands there.  A tuple LITERAL or a CALL RESULT names
              no place, so a `&` to one — a bind, an annotated bind, a `&(…)` argument — is a
              STATIC error naming the places a link can take; declining is binding.md
              B-Ref-Reshape's rule, where a link cannot be honoured loft refuses the program
              rather than downgrading it to a copy.
```

**In words.** `fn sw(p: &(integer, integer)) { t = p.0; p.0 = p.1; p.1 = t }` swaps the caller's
tuple in place — that is what a reference tuple is for. The same annotation on a LOCAL means the
same thing (`a = (1, 2); b: &(integer, integer) = a; b.0 = 5` leaves `a.0 == 5`), and so does a
link to a stored tuple: `sw(rows[2])` swaps the vector's third element and `q = &h.pair; q.0 = 9`
writes the struct's field. Every reference tuple is the record a `&S` would be, so a tuple and a
struct with the same members link, read and write alike, on both backends and at the same cost.

What stays refused is what the `__tuple<…>` record cannot spell or lay out as a field: a
NULLABLE element, a fn-ref, a nested tuple. The refusal names the element type and the two
cures — a **struct** instead, whose fields of any type write through a `&` parameter, or the
tuple by value with a new one returned.

⚠ **This paragraph and the conformance entry below both read as a blanket `text` refusal until
2026-09-10, and that had stopped being true on 2026-09-03**, when `(T-Ref-Rep)`'s record-backed
form landed and `&(text, text)` began swapping a caller's pair like any other. The claim
survived because it is prose beside a rule that contradicts it, and the guard that would have
caught it (`reference-tuple-heap-elements-link.loft`) asserts the ADMISSION rather than the
refusal — so nothing red ever pointed here. A conformance line is a measurement with a date on
it, not a standing fact.

---

## Deviations

**OPEN: 0.**  D-tup-20 opened and closed 2026-12-26 ([history](tuples-history.md)); D-tup-19 opened and closed 2026-09-27 (below); D-tup-18 opened and closed 2026-09-26 (below); D-tup-17 opened and closed 2026-09-26 (below); D-tup-16 opened and closed
2026-09-25 (below); D-tup-15 opened and closed 2026-09-22 ([history](tuples-history.md)).

D-tup-14 OPENED AND CLOSED 2026-09-15 (loft#1532): `(T-Cons)` copies a heap member in and
`layout.md (L-Tuple)` makes a member a field, and a member WRITE honoured neither.  `w.i = e`
put `e`'s handle into the slot, so a named source — a local, a field, a vector element, another
tuple's member, a vector local — stayed a second name for the member, and the record the write
replaced was released by nobody; for a droppable member the construction's own scope-end release
then ran on a freed store.  A literal member built from a field PROJECTION aliased the same way,
because `Parser::tuple_member_owned_copy` copied a local or a tuple member and nothing else.
Closed in two halves.  The write copies through the literal's own helper, which now takes a
record projection as a place — for a record that owns no DROPPABLE.  A droppable projected out of
a live container keeps its alias as a member, literal or written: copied, it would be released
twice, the double release its struct-field, payload, push and vector-literal siblings already
carry in `tests/ownership_drop_gate.baseline` (`c_field_field`, `c_elem_push`, …), and the
hand-off that moves the container's release to the copy is the cure those share.  The scope pass hands a member a later write names to the tuple
ALONE at its literal (`Scopes::written_tuple_members`), so each write releases the record it
displaces — without its hook, `heap.md (H-Drop-Not)`, as the struct-field write does — and
disarms the claimant of the value it writes.  Guards: `a-value-written-into-a-tuple-member-is-copied-in.loft`
(the copy, and a droppable member's trace) and `a-tuple-member-write-releases-the-record-it-replaces.loft`
(the release).

D-tup-13 OPENED AND CLOSED 2026-09-10 (loft#1509): `(T-Proj)` says `t.i` reads that element and
`heap.md (H-Drop)` runs the hook once per resource, and a RETURNED member satisfied neither —
it read as a ZEROED record, or its resource went missing and its store leaked.  A tuple
member's own backing is minted by `Parser::tuple_member_owned_copy`, which asked the SHARED
`__ref_N` sequence; that mint deliberately re-finds a promoted RETURN BUFFER when the type
matches, because pass 2 re-minting the same name for the same ROLE is how the buffer is found
again (`Vars::retypes_argument`).  A member's backing is a different role.  So in a function
whose return type is that record, the member's store and the return buffer were ONE variable,
and the materialised-view return re-mints the buffer before copying into it: the member's
record was cleared just before it was read.  Returning the member that DREW the buffer handed
the caller the cleared record; returning anything else lost that member's resource, because the
literal's copy had already suppressed its source's own drop.

The scope is the RETURN TYPE, not the tuple.  `fn r() -> S { s = S{…}; t = (s, 5); return S{…} }`
— where nothing in the source connects the two — lost the member's resource and leaked its
store, while the same body returning a DIFFERENT record type was always correct.  That pair is
what the guard pins the axis with.

The rule was already written for the site.  `Vars::work_refs_p2` exists because *"a mint site
that can fire ONLY on pass 2 must not draw from the shared `__ref_N` sequence"* (loft#848, the
same collision for a block used as a value), and `tuple_member_owned_copy` opens with
`if self.first_pass { return None; }`.  Cure: that one mint draws from the pass-2 sequence.
Guard `a-returned-tuple-member-is-not-the-return-buffer.loft`, nine cells, scoring the release
trace with the leaked store as an independent second channel.

⚠ Three shapes the same guard's neighbours reach are NOT this entry and stay in `heap.md`
D-heap-1: a copy off a tuple PARAMETER's member, a bound projection returned
(`x = t.0; return x`), and a nested member returned (`return t.0.0`).  Each releases twice for
its own reason and none of them was the buffer collision — measured against a pristine control
build, where all three read exactly as they do with this one fixed.

D-tup-12 closed 2026-09-10: `(T-Proj)` spells a projection `.i` with a LITERAL index, and a
tuple has no other member.  A record-backed tuple is carried as the SYNTHETIC STRUCT
`__tuple<…>`, whose attributes are named `_0`, `_1`, …, and that home's projection site
claimed the member only when the next token was ALREADY an integer — a guard on the token
rather than an answer about it.  So a named member fell past it to the ordinary struct-field
reader, and `_0` was a second, undocumented spelling of `.0` that both READ and WROTE: `t._0`
answered `11` and `t._0 = 99` reached the vector's bytes, on both backends, while the same
source over a plain local was refused by name.  Which spelling a program could use was decided
by a REPRESENTATION choice with nothing in the source to show it — the stack local, the vector
element by a constant or variable index, the struct field, the `&(…)` parameter, the function
parameter and an all-integer return all refused; the `vector<(τ, τ)>` loop variable, the nested
loop variable and a heap-carrying return admitted.

Two further defects came out of the same fallthrough.  A named member reported *"Unknown field
`__tuple<integer,text>`.name"* — loft#1498's class exactly, a diagnostic naming a def the
author cannot write, about a member kind a tuple does not have; `Data::def_is_authored` is the
predicate that exists for it and this path never reached one.  And the refusal at all THREE
homes left the offending member in the token stream, so every one of them dragged a second
`Expect token ;` behind it — the cascade loft#868 removed from the unknown-receiver path,
still standing on this one.  Consuming the name is not enough on the LEFT of an assignment
(`t._0 = 9` then reads as `t = 9`, and the reader is told their tuple *"cannot change type
from `__tuple<integer,text>` to integer"*), so the errored member carries `fields.rs`'s
`Value::Drop` marker, which the assignment path already reads.

Two smaller faults on the same rule came out of the same pass and are closed with it.  The
index was read with `has_integer`, which matches only `LexItem::Integer`; the lexer switches
to `LexItem::Long` above `i32::MAX`, so `t.2147483647` reported out-of-range and
`t.2147483648` reported *"requires a numeric index"* about a literal that plainly is one —
one value apart, deciding which refusal on a width the author never chose.  And `.i` on a
receiver that is NOT a tuple reported *"Expect a field name"*, the token rather than the
situation; it now names the receiver's type and the cure for its kind, which is where
`(T-Paren)`'s warning about `(e)` finally reaches a reader.

Closed by giving the two questions ONE home each — `tuple_member_not_a_literal` and
`tuple_index_out_of_range` in `parser/operators.rs`, cited from all three sites.  Three copies
of one refusal is what let a fourth spelling of it be a token GUARD instead: the guard reads
as an answer until you ask what happens when it does not hold.  Guards: the six cells in
`102b-pass1-expected-errors.loft` (falsified against `2e408acc8` on both backends; the two
stack-tuple cells are the control that says the three homes were made to AGREE rather than all
moved).  `contract: settled` — the rule already said the member is a literal index; nothing
about the language changed, only which spellings reach it.

D-tup-11 closed 2026-09-08 (loft#1423): `(T-Absent)` says a tuple is absent when EVERY member
is null, and the null question has ONE home shared by `t == null` and `t ?? d`.  Neither held.
`coalesce_not_null` carried its own convention — *"a tuple is null when its FIRST FIELD is its
type's null sentinel"* — which is the SAME test as the rule's for an index miss, where
`OpGetVectorNullable` nulls every member at once, and a different one for every tuple a program
builds partly present: `t: (integer?, integer?) = (null, 2)` was discharged WHOLLY, so
`(t ?? (9, 9)).1` answered `9` and the present `2` was gone, silently, on both backends.  And
`t == null` had no answer at all — it fell past every gate in the comparison lowering and was
refused *"No matching operator '=='"* for a type whose `??` beside it worked, so the language
had a null question a tuple could be asked one way and not the other.  Closed as an OR-fold over
the members in `coalesce_not_null`, which `null_test`'s new tuple arm negates rather than
restating: two spellings each carrying their own member walk is what let the first-member
convention live in one of them unseen.  Guards `1477` (the `??` half: 4 of 10 cells fail on the
pre-fix build, and the six that pass are every cell whose FIRST member is present) and `1477b`
(the `==` half, held apart because it does not COMPILE there).  A third defect fell out of the
same site: the null TEST asked the nullable→non-null STORE face, so `??` reported *"a nullable
`integer?` is stored into a slot of the non-null type `boolean`"* — a slot the author never
wrote, at the site of their own discharge — and a tuple made the count its ARITY.  @FR-N-Store
admits a test, which `null_test` already knew and the coalesce did not; they now admit alike.

⚠ A fourth surfaced only once the walk reached every member, and it is the one worth carrying
forward: `coalesce_not_null`'s arms match some types in their **BARE spelling only**
(`matches!(tp, Type::Boolean)`), because every previous caller peeled `Optional` before reaching
them.  A member type arrives UNPEELED, so a `boolean?` member missed its arm, fell to the generic
truthiness convert, and `false` read as ABSENT: `(integer?, boolean?) = (null, false)` took the
default while the same tuple with a bare `boolean` member kept its value, and a direct
`b: boolean? = false; b ?? true` was right all along.  Peeled at the recursion.  The reason this
needed its own guard cell is that its three neighbours — `0`, `""`, `0.0` — were right without
it, so a zero-valued-member family that omitted the boolean would have read as covered.

D-tup-9 closed 2026-09-05: a tuple literal member typed by a generic's type
variable is copied for every binding — a record or a scalar by @PLN153 phase 1, a vector or a
keyed collection by the @FR-F-Ret walk's boxed monomorph return (loft#1365).  The non-generic
shape is D-tup-8, closed.

The full register — every entry, open and closed, with its dates and issue numbers — is
the companion [tuples-history.md](tuples-history.md).

## Conformance

- **Absence (`T-Absent`)** — a tuple is absent only when EVERY member is null, and both
  spellings of the question agree: `(null, 2) ?? (9, 9)` keeps the `2` and `(null, 2) == null`
  is `false`, while `(null, null)` takes the default and answers `true`.  Checked with the
  absent member at the FRONT, at the BACK and in the MIDDLE, at arity 2 and 3, with a `text`
  and a nested-tuple member, and for both spellings of the type — the written `(τ?, τ?)` and
  the in-flight `(τ, τ)?` an index miss produces.  Both backends.  A conformance entry naming
  one member of a family is a claim about that member (see the history file's note on the
  keyed half), so the front/back/middle split is the point of the list rather than its length.
- **Construct + project (`T-Cons` / `T-Proj`)** — `t = (3, 7); t.0` is `3`, `t.1` is `7`.
- **Destructure (`T-Destr`)** — `(a, b) = (5, 9)` binds `a=5, b=9`.  A member binds as its type
  binds: a STRUCT member is a VIEW (`B-View`; measured 2026-09-28 from a local, a call return, a
  vector element, a struct field and a loop variable), and
  with a COLLECTION or `text` member on
  both backends (2026-09-10), each binding is a COPY as `B-Copy` requires, checked by mutating
  each side and reading the other: from a LOCAL tuple (`t = ("alpha", v)`, then `v += […]` and
  `b += […]` leave `t.1` at its own length), from a CALL return, from a vector ELEMENT by a
  constant index, from a struct FIELD, from a LOOP variable, and at arity 3 with the heap member
  in the MIDDLE.  By a VARIABLE index it is refused — that value is `(τ, τ)?` by `(N-Index)` and
  the refusal names the two cures, which is `(T-Absent)` and not a gap.
- **Return independence (`T-Ret`)** — a tuple built from a LOCAL that dies at the return is
  live at the caller: `fn mk() -> (text, vector<integer>) { local = [7,8,9]; ("alpha", local) }`
  unpacks to a 3-element vector reading `7` and `9` at its ends, both backends, under strict
  stores.
- **Tuple return + unpack (`T-Ret` + `T-Destr`)** — `fn pair() -> (integer,integer) { (2,3) }`,
  `(x, y) = pair()` binds `x=2, y=3`.
- **Reference tuple (`T-Ref`)** — `fn sw(p: &(integer, integer)) { t = p.0; p.0 = p.1; p.1 = t }`
  swaps the CALLER's tuple: `(1,2)` reads back `2,1`. Verified on both backends for every
  admitted element type — `integer`, `float`, `single`, `character`, `boolean` — uniform and
  mixed (`&(integer, boolean, character)`), and at width 3 so the last element is reached
  (`loft-suite/attic/scripts/1006-reference-tuple-element-types.loft`).
- **A stored tuple is a place (`T-Ref-Src`, `T-Ref-Rep`)** — a vector element, a struct field, the
  element of a vector held in a field, a member of such a link and a link forwarded on each link
  by a `&` bind, an annotated bind and a `&(…)` argument, across a loop and a nine-member tuple of
  every member kind, with a callee declared below its caller; every written place's neighbours
  are asserted unchanged (`loft-suite/rules/binding/B-Ref-Lvalue/a-stored-tuple-is-a-place-a-link-names.loft`).  A tuple
  literal and a call result are refused once each, in all three spellings
  (`a-tuple-value-has-no-place-to-link.loft`).  A program with no `&(…)` lowers to the same IR
  as before the record form, measured over the corpus with `loft introspect`.
- **Refused element types (`T-Ref-El`)** — a NULLABLE element (`&(text?, text)`), a fn-ref
  (`&(fn() -> τ, …)`) and a NESTED TUPLE are STATIC errors naming the element type, never an
  ICE (`loft-suite/rules/closures/L-FnAbsent/102-expected-errors.loft`). A bare `text` element and a struct element
  are ADMITTED — the record-backed form, measured 2026-09-10 on both backends and guarded by
  `loft-suite/attic/scripts/reference-tuple-heap-elements-link.loft`.
- **Not a tuple (`T-Paren`)** — `.i` on a receiver that is not a tuple names the receiver's
  type and the cure for its KIND: `v.0` on a vector says to index it (`[0]`), `s.0` on a
  struct says to name the field, and a scalar gets the rule itself — `(e)` is grouping, not a
  1-tuple.  That last is the case `T-Paren` exists for: `x = (5); x.0` reads a tuple element
  off an `integer`, and the reader used to be told only *"Expect a field name"*, about the
  token rather than the situation.  A trailing comma is refused separately and by name
  (*"Tuple literals require at least 2 elements"*), so `(5,)` is not a 1-tuple either.
- **Static index (`T-Proj`)** — `t.5` on a 2-tuple is a compile error, not a runtime null.
  Asked of all THREE homes a tuple has (2026-09-10, both backends): the stack `Type::Tuple`,
  the record-backed `__tuple<…>` a `vector<(τ, τ)>` loop variable and a heap-carrying return
  carry, and a `&(…)` reference tuple.  Each reports the same two refusals — an out-of-range
  literal index, and a member that is not a literal at all — and each reports exactly ONE
  error, because the refusal now consumes the offending member instead of leaving it for the
  statement parser (`102b-pass1-expected-errors.loft`).  The index is read as a LONG, so an
  index above `i32::MAX` reports out-of-range like every smaller one: the lexer changes token
  kind there, and which of the two refusals a program earned used to turn on that width.  The positive half, that `.0`/`.1`
  read the same element from every home and still WRITE through a loop variable, is
  `822-vector-tuple-spellings.loft`.  The home is what made this worth asking three times:
  see D-tup-12.
- **Heap element is COPIED (`T-Cons`)** — `t = (h, 9); h[2] = …` leaves `t.0` at its old length
  for EVERY heap element type, not just the vector the paragraph above names: `hash`, `hash<τ>?`,
  `sorted`, `index`, `trie`, `spatial`, and a DEEP case with a nested `vector<text>` inside the
  element. Both backends
  (`loft-suite/rules/tuples/T-Cons/1230-a-keyed-tuple-element-owns-a-copy.loft`).

D-op-1's falsifier applies: any program where the interpreter and `--native` disagree on a
tuple's element order, values, or a projection is the definitional error this doc names.
