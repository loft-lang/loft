<!-- Copyright (c) 2026 Jurjen Stellingwerff -->
<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->

# P5 — user operators: the small value they are for, and the questions it asks

The operators of @PLN236's fifth family — `operator plus`, `compare`, `to_<type>` on a
program's own type, [formal/operators.md](../../formal/operators.md) — examined for their
DESIGN before their crossing batch.  The forms themselves answer as their rules say on
every use case tried.  What the reading found is in the type they are written for: a
small value (`Vec3`, `Point`, `DateTime`) is a `value struct`, and a value struct is a
value where it is bound and a link where it is passed.  Nothing in loft was changed.
Measured on 2026-12-07 on `main` at `405faba78`; probes in
[probes/p5-user-operators/](probes/p5-user-operators/), run with
`probes/p3-field-links/run_probes.sh` on the interpreter with the store checks on,
`--native`, `--native --ship`, `--width 32`, and under the store checker.  The crossing
batch against the other families, the declaration order and the claims check are owed:
[§ Not crossed](#not-crossed).

- [The reading](#the-reading)
- [The use cases](#the-use-cases) — 11 cells, 10 right
- [What exists](#what-exists) — the census and the cost
- [A value struct at a call (P5-Q1)](#a-value-struct-at-a-call-p5-q1) — **the owner's call**
- [An operator's operands (P5-Q2)](#an-operators-operands-p5-q2) — recommended, after C17's second form
- [A plain enum has two orders (P5-Q3)](#a-plain-enum-has-two-orders-p5-q3) — **the owner's call**
- [A number on the left (P5-F1)](#a-number-on-the-left-p5-f1) — a feature candidate
- [The accumulator: C17's second form, widened](#the-accumulator-c17s-second-form-widened)
- [Found on the way](#found-on-the-way)
- [Not crossed](#not-crossed)

## The reading

**The docs name the use, and the working code does not use it.**  LOFT_DATA.md § Value
structs names `Vec2`, `Vec3`, `Point`, `Rect`, `Colour` and `Version` as the types an
operator is for.  The census ([§ What exists](#what-exists)) finds 15 operator
definitions in working code, 14 of them in the `time` library; the world libraries, whose
subject is geometry, define none and hand points around as unpacked scalars and tuples
(`cross3(ok2, om, ak, am, …)`, `quad_add(q, a: (float, float, float), …)`).

**The cost explains half of it.**  In a vector — where a game holds its points — operator
arithmetic on a value struct costs what six vectors of floats cost.  As a local it costs
four to ten times three scalars, and a tuple handed through functions costs the same as
the scalars.  So the tuple is the fast spelling of a small value today, and the tuple has
no operators.

**The meaning explains the other half.**  A tuple and a text are values at a call: the
callee's write stays in the callee.  A value struct is not: a callee that writes a field
of its parameter writes the caller's local, vector element or field
(`value/v01`), so `s = a + b` can change `a` and `b` (`design/a02`).  @F95 says so —
*"The copy is the bind, not the call"* — and `tests/scripts/947` pins it.  The other
channel is closed: a `&` parameter or a local link given a value-struct element or field
writes a copy and says nothing (`value/v04`, `v05`, P5-D2).  For a value-struct element
the plain parameter is the link and `&` is the copy.

**One rewrite pays for that meaning.**  `(R-ValueLocal)` carries a small record parameter
as its fields, and must decline wherever the callee, or anything it calls, writes a
record of that type — *"because a by-value parameter is a VIEW of the argument's place"*
(the rewrite's own text, `loft-suite/attic/scripts/a-small-record-parameter-is-carried-as-a-tuple.loft`).
Were a value struct a value at a call, that condition has nothing left to guard for it.
This is read from the rewrite's condition, not built.

## The use cases

Cells in [probes/p5-user-operators/use/](probes/p5-user-operators/use/); each answer is
computed by hand in the cell's header.

| Cell | What the program does | Result |
|---|---|---|
| `u01` | a small vector: `+`, `-`, a scale, a unary minus, the three compound forms | right |
| `u02` | an integer literal where the definition takes a float; a chain of two scales | right |
| `u03` | one `compare`: the four order forms, `<=>`, a stable `sort`, the bounded generics | right |
| `u04` | two `minus` on one type, picked by the right operand (a date less a date, less a span) | right |
| `u05` | a compound form on an element, a field, a link to an element, a field of a loop variable | right |
| `u06` | each operand once, left to right; `*` before `+`, a unary minus before both | right |
| `u07` | `as` through `operator to_money`, answering null for a text that is no number | right |
| `u08` | a type with a scope-end hook as operand and result: four made, four released | right |
| `u09` | an operand that may be absent is warned about as a call's argument is | right |
| `u10` | a compound form whose operator answers another type than the place holds: refused | right |
| `u11` | a compound form on a loop variable rebinds it (P4-R1) | the answer is right; two stores are never released (P5-D1) |

## What exists

**The census** (this repo, the suite, the library repos, the consumer projects).
Operator definitions: 15 in working code — 14 in `time` (`DateTime`, `Duration`), 1 in
`lib/process` — and 335 in tests and the suite.  No working operator writes an operand.
The only value structs in the libraries are `DateTime` and `Duration`.  In 7,499 `.loft`
files outside this plan's probes, 149 functions and operators take a value-struct
parameter and ONE writes it: the cell that pins today's answer (`tests/scripts/947`,
`poke_value947`).  One suite cell puts `operator compare` on a plain enum, in its
declaration order.

**The cells.**  30 in [probes/p5-user-operators/](probes/p5-user-operators/) (`use/` 11,
`design/` 13, `value/` 6), each on five configurations: 24 answer as their header says
on the interpreter with the store checks on and at `--width 32`, 25 on `--native` and
`--native --ship`, and the store checker is silent on 29.  The six that do not are the
findings: `design/b03` (P5-Q3), `d01` (P5-G1), `d02` (P5-G2), `use/u11` (P5-D1, seen
only where the store checks run), `value/v04` and `v05` (P5-D2).  A cell that pins
today's answer to an open question says so in its header.

**The cost**, `--native --ship`, milliseconds ([probes/p5-user-operators/cost/](probes/p5-user-operators/cost/)):

| Probe | value struct | compound form | plain struct | scalars | tuple through functions |
|---|---|---|---|---|---|
| `t01` — one local, 20,000,000 steps of `p = p + v * dt` | 136 | 117 | 56 | 13 | 13 |
| `t02` — 100,000 particles in a vector, 200 rounds | 36 | 37 | 39 | 47 (six float vectors) | — |

| Probe | n | by operator | by the form it stands for |
|---|---|---|---|
| `t03` — a tree built by `e = e + leaf(i)` | 500, 1000, 2000, 4000 | 9, 35, 178, 544 | 0 (the literal at the call) |
| `t04` — a path grown by `path += p` | 2000, 4000, 8000, 16000 | 1, 4, 36, 132 | 0 (`b.pts += [p]`) |

On the interpreter (`t01` at 2,000,000 steps, `t02` at 20 rounds): `t01` 733, 760, 669,
126, 322; `t02` 775, 736, 795, 467; `t03` 16, 67, 272, 1054; `t04` 4, 12, 40, 158.  On the
semantics build (`--native`, the same sizes) `t01` reads 111, 111, 110, 1, 19 — a hundred
times the scalars — which is the build every test and every `make` step runs.

## A value struct at a call (P5-Q1)

**What is measured** (`value/v01` to `v06`; the answers are the same on the interpreter,
`--native`, `--native --ship` and `--width 32` unless said):

| The argument is | plain `p: V`, the callee writes `p.x` | `q: &V`, the callee writes `q.x` or `q` whole | a local link `r = &place`, then written |
|---|---|---|---|
| a local | the caller's local changes | written | — |
| a vector element | the element changes | NOT written: the interpreter answers the old value and says nothing; the C backend refuses the program (*"a link to the construct Insert"*) | not written, both backends, nothing said |
| a struct field | the field changes | not written, as above | not written, as above |

And beside it: a tuple parameter and a text parameter are values at the call (`v06`);
a callee that writes its value-struct parameter to build its result changes the
argument (`v02`: `b = moved(a)` leaves `a` moved too); an argument whose place is written
by another route during the call reads the new value, where a text reads the value at
the call (`v03`: `9 old`).

**The alternatives, over the programs that tell them apart.**

| Program | A — a link (today, @F95) | B — a value, as a tuple and a text are | C — a write to the parameter is refused |
|---|---|---|---|
| the callee only reads (148 of 149 found) | — | the same answer, the same code | the same |
| `fn moved(p: V) -> V { p.x += 1; p }` (`v02`) | `2 2 6 6`: the argument moves too | `1 2 5 6` | refused; `q = p` first |
| `fn bump(p: V) { p.x += 1; }` meant as a mutator | writes the caller | the callee's copy, told as a scalar's is (`never-read`); `&V` is the spelling | refused, naming `&V` |
| the argument's place written by a second route (`v03`) | `9` | `1`, as text answers `old` | must still pick `9` or `1` |
| an operator that writes an operand (`a02`) | both operands change | neither changes | refused |
| `(R-ValueLocal)` for the parameter | gated on the write set of the callee and everything it calls | no gate | no gate |

**Recommended: B.**  One sentence covers the type — *a value struct is a value wherever
it goes: bound, passed, stored; `&` is the only link to one* — and it is @C181's sentence
(*a bind copies, `&` is the link*) carried to the call.  It is the scalar's rule
(`(F-ParamScalar)`: a write inside is a local update) and the tuple's
(`(F-ParamTuple)`), so no new idea enters.  The code is today's wherever the callee does
not write, which is every function found but one.  C differs from B only by refusing
what a scalar parameter is allowed.

What B rests on, said apart from what is measured.  **Measured:** today's answers above;
that a tuple and a text already are values at a call; the census.  **Assumed, not
built:** that the copy can be left out wherever neither the callee nor a second route
writes — the existing copy pass for a value-struct BIND decides the same question
(VS-Elide, formal/VERIFICATION.md), and `(F-ParamText)` is built on the same condition.
**Owed before B can ship:** P5-D2, since `&` becomes the only way to write an element in
place; the advice `slow-reference-parameter`, which today tells the writer of `q: &V`
that *"field mutation already propagates to the caller without it"*; and the contract
record, because @F95, @F21 and `tests/scripts/947` state A — B is a change of a
documented surface, made on purpose.

## An operator's operands (P5-Q2)

An operator's operand is a parameter like any other, so on a plain struct a write
through it reaches the caller by `(F-ParamHeap)`: `s = a + b` changes `a` (`design/a01`).
Declared `const`, the write is refused where it is written (`a03`), and a body that
binds the operand first and writes the bind is admitted (`const self`, `r = self; …`).
No working operator writes an operand.

The candidate rule is *an operator's operands are `const`* (`next` excepted: taking an
item changes the source by design).  One probe speaks against making it now.  The
operator that writes AND answers its left operand is today's only linear accumulator
(`design/a05`): `path += p` runs 16,000 appends in 4 ms on the interpreter, where the
pure form takes 158 ms and grows with the square.  The same cell shows why it cannot
stay: `c = b + 1; d = b + 2` leaves `b` holding both points.

**Recommended:** the rule, in this order — C17's second form widened first
([§ The accumulator](#the-accumulator-c17s-second-form-widened)), so the pure operator
is the fast one; then the operands `const`.  Under P5-Q1's B the rule is already true of
a value struct, and this question is about the plain struct only.

## A plain enum has two orders (P5-Q3)

F4 in the plan's register already holds half of this: a plain enum has `<` by its
declaration and does not meet `Ordered`, and the owner's direction is to allow it
(2026-11-30).  That is not built on this `main` (`design/b03`).  F4's recommendation
carried one clause this pass measured and now withdraws: *"a program's own
`operator compare` on its enum still wins"*.

Two rules answer one question differently.  `(Op-EnumNum)` gives a plain enum the order
of its declaration, which `<`, a `sorted` or `index` keyed by it and a walk over it use.
`(Op-Back)` lets `operator compare` define `<` for any type of the source.  Measured
(`design/b01`, `b02`, `b03`):

| | no operator | `operator compare` that reverses the declaration |
|---|---|---|
| `Low < High` | `true` | `false` |
| `v.sort()`, `min_of(v)`, `<=>` | refused: *"'Rank' does not satisfy interface 'Ordered'"* (F4) | follow the operator |
| a `sorted` and an `index` keyed by it; `for r in Rank` | the declaration | the declaration |

So where the operator wins, the enum sorts one way in a vector and the other way in a
keyed collection.

| Alternative | What a program gets | Cost |
|---|---|---|
| E1 — the declaration is the order; a plain enum meets `Ordered` by it (F4); `operator compare` on one is refused | one order everywhere; `sort` works with no definition; another order is `sort_by` or a reordered declaration | refuses one suite cell (whose operator restates the declaration); an enum whose numbers are fixed by a file format and whose order differs writes `sort_by` |
| E2 — the operator wins everywhere, keyed collections included | one order for `<` and the collections | every key comparison of such an enum calls a function where today it compares an integer; `for r in Rank` still walks the declaration, so two orders remain |
| E3 — the operator wins where F4 said (today's answer with the operator) | two orders | — |

**Recommended: E1**, which changes F4's clause.  It is the only one that leaves a single
order, and it costs no run-time step.  An enum variant WITH fields has no declared `<`
and takes `operator compare` as a struct does (measured); the rule concerns the plain
enum only.

## A number on the left (P5-F1)

`v * 2.0` has a spelling and `2.0 * v` has none.  `(Op-Left)` asks the left operand's
type alone, and `(Op-Home)` refuses the definition that would answer — *"`times` is a
stdlib operator on `float`"* (`design/c01`, `c02`).  A conversion already has the
exception this needs: `(Op-Conv)` admits a foreign `self` INTO a type of this source
(`c03`).

The candidate, recorded for the owner and not built: a built-in `self` is admitted where
the OTHER operand is a type of this source.  The definition stays explicit and written
once, nothing is commuted (a matrix times a vector must not be), and the stdlib can hold
no definition it could collide with, since the stdlib names no type of the program.

## The accumulator: C17's second form, widened

`t03` and `t04` are P4's reducer again (`s = step(s)`), reached through an operator:
`e = e + leaf(i)` and `path += p` copy the left operand on every step.  C17 already
rules the fast code — *an update whose base ends at the update is written in place* —
and its form across a call (U4) reads *"every result is an update of ONE parameter"*.
Two operator bodies are not updates in that wording and are the same case:

- a literal that holds the parameter WHOLE as one field — `Add { l: self, r: o }` (`t03`);
- a bind of the parameter, written, then answered — `r = self; r.pts += [p]; r` (`t04`).

Both end the parameter at the result when the caller's left operand ends at the call,
which a compound form `a ⊕= b` guarantees by its definition (`(Op-Compound)`:
`a = a.m(b)`).  No decision: the answers are the same, so the code is the fast one.
The wording of U4 wants those two shapes added; that is the builder stream's.

## Found on the way

Not filed; each is for the builder stream.

| Id | Kind | What | Where |
|---|---|---|---|
| P5-D2 | Defect (silent) | a `&V` parameter, or a local link `r = &place`, given a value-struct ELEMENT or FIELD writes a copy: the place keeps its value and nothing is said; with a `&` parameter the C backend refuses the program instead (*"the C backend does not carry this program yet: main: a link to the construct Insert"*).  A local is written.  `(B-Ref-Lvalue)` names an element and a field as places | `value/v04`, `v05` |
| P5-D1 | Defect (leak) | `for e in v { e += d; }` rebinds as P4-R1 rules and leaves one store a round unreleased (*"NEVER FREED: 2 stores"* under the store checks; the static checker reports it) | `use/u11` |
| P5-G1 | Gap | no operator can be put on a generic struct: `operator plus<T: Addable>(self: Pair<T>, …)` and `operator plus(self: Pair<integer>, …)` are both refused with *"can only be defined where `Pair<…>` is declared"*, in the source that declares it; the first names the type `Pair<T#3>`.  A generic FUNCTION over the same struct is admitted.  `(Op-Home)` admits a type of the same source | `design/d01` |
| P5-G2 | Gap | a value struct with `operator compare` cannot be the key of a `sorted`, `index` or `hash` (*"a key must be an immutable value — structs are mutable"*): events ordered by a `DateTime` are keyed by its number instead.  A value struct stored as a key is as fixed as the number it wraps, and the refusal's own text admits *"a tuple of those"* — the same fields without their names | `design/d02` |
| P5-N1 | Cost | a value-struct local under operator arithmetic costs 136 ms where a plain struct costs 56 and three scalars 13 (ship tier), and a hundred times the scalars on the semantics build.  The cause is not read | `cost/t01` |
| P5-M1 | Message | `operator plus(self: &M, …)` is refused where it is written only while nothing uses the form; with a use, the one error is *"No matching operator … declare `operator plus(self: M, other: M)`"*, which names a definition the source appears to hold | scratch |
| P5-M2 | Message | an order form on two variants WITH fields suggests *"declare `operator compare(self: Circle, other: Box)`"* — the variants where the enum is meant | scratch |
| P5-M3 | Message | `Low <=> High` on a plain enum with no operator answers *"'Low' is not a variant of 'Ordering' — it belongs to 'Rank'"*: the bare variants are read against the RESULT's type | scratch |
| P5-L1 | Stale doc | LOFT_DATA.md § Value structs: *"operators via `OpXxx` methods"* (`(Op-Name)`: the `operator` keyword), *"A plain `struct` binding is a view"* without @C181's line between a whole bind and a projection, *"`self` / `both`"* (`both` is deprecated), *"`value struct?` is a compile error"* (formal/types.md: a value struct IS nullable); @F95 repeats the last | read |
| P5-L2 | Rule gap | no formal rule states what a value-struct parameter is: `(F-ParamHeap)` says *"a struct"*, and formal/VERIFICATION.md § Value structs marks the kind's rule text as a follow-up.  P5-Q1's answer is that rule | read |
| P5-L3 | Rule text | `(Op-Conv)` says a conversion answers exactly `T`; `operator to_money(self: text) -> Money?` is admitted and `"x" as Money` answers null (`use/u07`) — which is what a text conversion needs.  The sentence wants the `T?` case | `use/u07` |

Also measured and right, with no finding: a character operand is taken as its number
(`a + 'x'`), a chained comparison is refused, an absent operand is warned about and
flows as null (`(Op-Result)`).

## Not crossed

- **The crossing batch**: operators against the other families (recursive types, field
  links, record update, presence and narrowing, match, generics and interfaces,
  closures, collections, libraries) and the configurations at batch size.  The 30 cells
  here ran on five configurations; the browser was not run.
- **The declaration order** of an operator and its type, its uses, and a library's.
- **The claims check** of @F124, @F37, @F26's operator interfaces, LOFT_OPERATORS.md and
  the `loft-write` skill; LOFT_DATA.md § Value structs was read (P5-L1).
- **The cause of P5-N1**, and whether B (P5-Q1) lifts `(R-ValueLocal)`'s gate as its
  text implies.
