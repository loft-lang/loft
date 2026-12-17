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
[probes/p5-user-operators/](probes/p5-user-operators/), run with its `one.sh`
(`MODE=interp|w32|native|ship|html|records`) on the interpreter with the store checks on,
`--native`, `--native --ship`, `--width 32`, in the browser (`--html`), and under the
store checker.  The crossing batch, the declaration order and the claims check followed
the same day on the same build: [§ The crossing batch](#the-crossing-batch),
[§ The claims check](#the-claims-check).  The first question was ruled that day
(P5-R1): **a value struct is a value everywhere**; the third too (P5-R2): **the
declaration is a plain enum's order**.  A second batch on the same build crossed what the
first left out and leans on no unbuilt ruling: [§ The second batch](#the-second-batch).

- [The reading](#the-reading)
- [The use cases](#the-use-cases) — 11 cells, 10 right
- [What exists](#what-exists) — the census and the cost
- [A value struct at a call](#a-value-struct-at-a-call--ruled-p5-r1) — **ruled (P5-R1): a value struct is a value everywhere**
- [An operator's operands (P5-Q2)](#an-operators-operands-p5-q2) — ruled A (P5-R3): `const`, after C17's second form
- [A plain enum's order](#a-plain-enums-order--ruled-p5-r2) — **ruled (P5-R2): the declaration is the order** — built (`@C204`)
- [A number on the left (P5-F1)](#a-number-on-the-left-p5-f1) — ruled C25-B (a built-in `self` where the other operand is a type of this source, as C#, Rust, C++ allow) — built (`@C206`)
- [The accumulator: C17's second form, widened](#the-accumulator-c17s-second-form-widened)
- [The crossing batch](#the-crossing-batch) — 98 cells in all, 78 right on the interpreter, every miss a finding or a cell awaiting a ruling's build
- [The claims check](#the-claims-check)
- [The second batch](#the-second-batch) — every form of expression as an operand (1,420 cells a configuration) and 31 cells; five defects, four of them silent; the tools; the cost's cause
- [The re-run on the builds](#the-re-run-on-the-builds) — every ruling built; 159 cells, right in five configurations and as ruled at 32 bits; the third column crossed; two defects fixed; P5-G6 ruled and built (`@C207`), three defects its matrix found fixed, one gap filed (P5-G7)
- [What waits on the build](#what-waits-on-the-build) — nothing left: the next pass (P17) may start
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
four to ten times three scalars — a plain struct costs the same, the keyword changes
nothing there ([the cost](#what-exists)) — and a tuple handed through functions costs the
same as the scalars.  So the tuple is the fast spelling of a small value today, and the tuple has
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
Value structs in working code are three types: `DateTime` and `Duration` in `time`
(one integer each; no other library and no consumer project uses `time`), and `Pos` in
the self-hosted interpreter's C-runtime bindings (`selfhost/crt`: a store place of three
integers, a parameter of at least 29 functions).  The other 83 declarations are tests,
suite cells and one plan spec; the stdlib and the consumer projects declare none.  In
7,499 `.loft` files outside this plan's probes, 149 functions and operators take a
value-struct parameter of their own file or of `time`, and the 29 take a `crt::Pos`; ONE
of them all writes it, the cell that pins today's answer (`tests/scripts/947`,
`poke_value947`).  One suite cell puts `operator compare` on a plain enum, in its
declaration order.

**The cost**, `--native --ship`, milliseconds ([probes/p5-user-operators/cost/](probes/p5-user-operators/cost/)):

| Probe | value struct | compound form | plain struct | scalars | tuple through functions |
|---|---|---|---|---|---|
| `t01` — one local, 20,000,000 steps of `p = p + v * dt` | 136 | 117 | 56 | 13 | 13 |
| `t06` — the same, each type's operators inlined | 59–87 | — | 59–87 | — | — |
| `t02` — 100,000 particles in a vector, 200 rounds | 36 | 37 | 39 | 47 (six float vectors) | — |

| Probe | n | by operator | by the form it stands for |
|---|---|---|---|
| `t03` — a tree built by `e = e + leaf(i)` | 500, 1000, 2000, 4000 | 9, 35, 178, 544 | 0 (the literal at the call) |
| `t04` — a path grown by `path += p` | 2000, 4000, 8000, 16000 | 1, 4, 36, 132 | 0 (`b.pts += [p]`) |

On the interpreter (`t01` at 2,000,000 steps, `t02` at 20 rounds): `t01` 733, 760, 669,
126, 322; `t02` 775, 736, 795, 467; `t03` 16, 67, 272, 1054; `t04` 4, 12, 40, 158.  On the
semantics build (`--native`, the same sizes) `t01` reads 111, 111, 110, 1, 19 — a hundred
times the scalars — which is the build every test and every `make` step runs.

**`t01`'s 136 against 56 is not the kind.**  The C generated for a value-struct local
and for a plain-struct local of the same fields is the same text, at the semantics tier
and at `--ship` (the two files differ in the source's name only).  With the two kinds swapped the times
stay with the positions; with `t01`'s second loop removed, the first runs in 59 ms as the
third does.  The `--ship` binary says where it is made: `t01`'s keeps `t_2V3__plus__fr`
as a function, and the fast programs keep no operator at all — the C compiler inlined
every one.  So an operator on a small record costs 60 ms or 130 for these steps by a
decision the program neither sees nor steers (`t06`: three types, four loops, each 59
to 87 over three runs).
What is left against the scalars' 13 is the local itself: a store record under both
keywords, its fields read from the store each round and written through the operator's
return buffer.  The rewrite's own trace names `p` a candidate value local and declines it
(`LOFT_TRACE_VALUEREC=1`: *"9 mentions, 8 accounted"*); the operators' parameters are
carried as tuples, for both kinds.

## A value struct at a call — ruled (P5-R1)

**Ruled (owner, 2026-12-07): B — a value struct is a value everywhere.**  A plain
`struct`, a vector and a keyed collection are untouched: a field write through such a
parameter reaches the caller with no `&`, as `(F-ParamHeap)` says.

What "everywhere" comes to, position by position ([probes/p5-user-operators/everywhere/](probes/p5-user-operators/everywhere/),
the same on all six configurations).  A write through a NEW NAME of a value struct
leaves the source; `&` is the only link; a write to a field's own place is no new name.

| Position | As ruled today? | Cell |
|---|---|---|
| a bind of a local, an element, a field | yes | `e01` |
| a loop variable over a vector of them, written by a field and whole | yes | `e04` |
| a field bound by a pattern (`match`, `if … is`) | yes | `e06` |
| a member taken out of a tuple; a tuple handed to a function | yes | `e07` |
| a parameter answered by the function, the answer then written | yes | `e08` |
| a lambda that WRITES its capture: the write lands in the outer name, as a captured scalar's does (`(L-CapWrite)`) | yes | `e05` |
| `&`: a local through a `&` parameter and a local link | yes (an element or a field: P5-D2) | `e10`; `value/v04`, `v05` |
| a field's own place (`s.h.x = 9`, `for u in us { u.h.x = 9 }`) writes | yes | `e11` |
| a plain parameter, written in the callee | **no** — the caller's changes | `e02`, `value/v01`, `v02`, `design/a02` |
| a method's `self`, written in the method | **no** — the receiver changes | `e03` |
| the argument's place written by a second route during the call | **no** — the parameter reads the new value | `e09`, `value/v03` |
| a lambda that only READS its capture holds the value of its creation, as a captured scalar does (`(L-CapScalar)`) | yes (R1 push 2) | `e05b` |

The last row is the ruling carried to a capture by the scalar's own rules; it was not
named when the question was put, so it is said here apart.

**Owed with the build** (the builder stream's): the rule's text in formal/calls.md beside
`(F-ParamTuple)` and its `@C` id; `(L-CapScalar)` and `(L-CapHeap)` naming the value
struct; P5-D2 first, since `&` becomes the only way to write an element in place; the
advice `slow-reference-parameter`, which must not send a `&V` back to the plain form;
@F95, @F21 and LOFT_DATA.md § Value structs; `tests/scripts/947`, which pins the answer
the ruling replaces; and the contract record — a documented surface changed on purpose.

The question as it was put follows.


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
| the callee only reads (every function found but one) | — | the same answer, the same code | the same |
| `fn moved(p: V) -> V { p.x += 1; p }` (`v02`) | `2 2 6 6`: the argument moves too | `1 2 5 6` | refused; `q = p` first |
| `fn bump(p: V) { p.x += 1; }` meant as a mutator | writes the caller | the callee's copy, told as a scalar's is (`never-read`); `&V` is the spelling | refused, naming `&V` |
| the argument's place written by a second route (`v03`) | `9` | `1`, as text answers `old` | must still pick `9` or `1` |
| an operator that writes an operand (`a02`) | both operands change | neither changes | refused |
| `(R-ValueLocal)` for the parameter | gated on the write set of the callee and everything it calls | no gate | no gate |

**Recommended, and ruled: B.**  One sentence covers the type — *a value struct is a value wherever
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

**Ruled (owner, 2026-12-09): P5-R3 — A, an operator's operands are `const`** (`next`
excepted).  *"take A"*.  A body that writes an operand is refused where it writes, as a
`const` parameter is today (`a03`).  The order holds: the builder widens C17's form across a
call first (a literal holding the operand whole, a bind of it written and answered, `a07`,
`a08`), so the pure accumulator is linear before the writing one is refused.  `a01` and `a05`
expect the refusal and keep today's answer as a `TODAY` line.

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
is the fast one; then the operands `const`.  Under P5-Q1's B the rule is true of a value
struct by P5-R1, and this question is about the plain struct only.

### The alternatives, run again after C24-R1 (2026-12-09, `main` at `3a1ff6f65`)

The interpreter and `--native` agree on every row; times are the loop of 16,000 steps
alone, measured with `ticks()`.

| program | A — the operands are `const` | B — a parameter like any other (today) | C — a value inside the body too, as P5-R1 gives a value struct |
|---|---|---|---|
| a body that writes `self` (`a01`) | refused where written: *"Cannot modify const parameter 'self'; remove 'const' or use a local copy"* | `s = a + b` changes `a` | admitted; the write lands in the operator's own copy |
| `c = b + 1; d = b + 2` (`a05`) | `b` keeps `[]`, `c` `[1]`, `d` `[2]` (`a07`, `a08`) | `b` holds `[1,2]` | as A |
| the accumulator `a += i`, 16,000 steps | 52–85 ms on every configuration, the square of the length, until C17's form is widened | 0–1 ms, linear | as A |
| beside C24-R1 (`a06`) | no write to place | the write reaches `a` in `a + b`, but not in `a + bump(a)`, where C24-R1 copies `a` first | the same everywhere |
| the same body text in an `fn` and in an `operator` | refused in one, so the text never means two things | means the same | writes the caller in the `fn`, a copy in the `operator`, silently |

What each rests on, checked:

- **No working operator writes an operand, `next` aside.**  A scan of every operator body
  under loft, its worktrees, the suite, the libraries and the consumers: 714 bodies; the
  only ones that write an operand are the 20 `operator next` bodies and P5's own design
  cells.  The scan can fail: it finds `a01`, `a02`, `a03` and `a05`.  So A refuses no
  program anyone has written, `next` excepted as the rule says.
- **The refusal is built.**  `const` on an operator's operand is refused at the write
  (`a03`), with a message that names the cure.
- **C is not built even where it is ruled.**  P5-R1 gives a value struct C's answer;
  `a02` still answers `11 11 99` for `11 1 20`.
- **B stops being one rule once C24-R1 is built.**  `a06` writes C24-R1's copy by hand:
  `a + b` leaves `a.c` at `11`, the copied `a3` keeps `1`.

**Built (P5-R3, `@C205`, `(Op-Const)`).**  The operands of a form that answers a value —
`compare`, `plus`, `minus`, `times`, `divided_by`, `remainder`, `negate`, every `to_t` — are
read-only where they share the caller's store; a write is refused naming the bind that cures
it.  `a01`, `a05` and `a06` are refused; `a02` (a value struct), `a04`, `a07` and `a08` answer
as before, `a07` and `a08` linear.  Both runners and loft-in-loft; `LOFT_NO_CONST_OPERANDS=1`
gives the previous answers.  Cells: `rules/operators/Op-Const/`.

The scan the rule rested on had missed four forms: compiled across the 461 files of this tree
and the suite that define an operator, the rule as ruled refused 34, every one an `operator
lit`, a `hole_<kind>`, or a `copy` or `drop` hook — forms that, like `next`, change their
receiver by design.  They are excepted for `next`'s reason.

The second measurement compares every diagnostic with the rule on and off, not one wording,
over the same files and this batch.  An operand IS a `const` parameter, so C124 applies to it:
handed to a helper's plain record parameter it is refused, naming the `const` the helper
declares when it only reads.  That reaches five suite cells and fourteen plan probes, each an
operator passing an operand to a read-only helper (`size(t)`, `ev(x)`, `vp_size(s)`); they
declare the helper `const`.  One helper writes: `R-WalkPlain`'s `c + c` removed an element
from its operand through `drop_one`, which the rule refuses, so that cell no longer has an
operator case (nor `241/p1a/c3e`).  The operand is `const` in the signature as well, decided
between the passes, because a header names a type declared further down as a stub and a call
can be checked before that header is read again (`cell an-operand-declared-below-its-operator-is-read-only-in-every-order`).
No library or consumer operator writes an operand or hands one to a plain parameter.

**Recommended, and ruled (P5-R3): A**, after C17's form is widened.  B gives an answer that
depends on the other operand once C24-R1 is built.  C gives the answers A gives
wherever A compiles, and differs only by admitting a body whose text writes the
caller in an `fn` and a copy in an `operator`; A refuses that text.  Both A and C make
the accumulator quadratic until the builder widens C17's form, which is why the order
holds.

## A plain enum's order — ruled (P5-R2)

**Ruled (owner, 2026-12-07): E1 — the declaration is the order.**  A plain enum meets
`Ordered` by its declaration, so `<=>`, `sort`, `min_of`, `max_of` and the bounded
generics take it with no definition (F4, now with its last clause replaced); and a plain
enum's own `operator compare` is refused where it is written.  An enum whose variants
carry fields keeps `operator compare`, and a plain enum keeps every other operator.

The cells state it: `design/b01` (the operator refused), `b03`, `b07`, `b09` (one order in
every form, `Ordered` met) are not so on this build; `b02`, `b04`, `b05`, `b06`, `b08`
(the declared `<`, another order by a key and by a wrapper, ties by a key, the other
operators) are.

**Built** (`@C204`): F4 itself, both backends and the lil port; the refusal and its cure,
naming `sort_by` with a key or a struct that holds the enum; `<=>` against another enum
refused; the sentences in `(Op-Back)`, `(Op-EnumNum)` and `(Op-Bound)`; @F124 and
LOFT_OPERATORS.md; `LOFT_NO_ENUM_DECLARED_ORDER=1` gives back the previous answers.  The
cells: `rules/operators/Op-EnumNum/a-plain-enum-is-ordered-by-its-declaration.loft` and the
two refusals beside it.  `design/b01`, `b03`, `b07`, `b09` now answer as ruled.  The crossings
this table deferred to the build answer as hand-computed on both backends: `Ordered` at a
nullable enum (`sm(null, Low)`, a `vector<Rank?>` sorted null first), an enum of another source
(`sort`, `max_of`, `<=>`), `<=>` on enum fields inside a struct's `compare` chained with
`then`, two bounded type variables at an enum and an integer, `min_of` and `max_of` of an empty
vector, `<=>` with a null on either side, and a `sorted` and an `index` keyed by the enum
walked over a key range (`[Low..High]`, `[Low..=High]`, `rev(…[..High])`, `[High..]`).  An `operator compare` on `Ordering` is refused
by `(Op-Home)` first.

The question as it was put follows.


F4 in the plan's register already holds half of this: a plain enum has `<` by its
declaration and does not meet `Ordered`, and the owner's direction is to allow it
(2026-11-30).  That is not built on this `main` (`design/b03`).  F4's recommendation
carried one clause this pass measured and now withdraws: *"a program's own
`operator compare` on its enum still wins"*.

Two rules answer one question differently.  `(Op-EnumNum)` gives a plain enum the order
of its declaration, which `<`, a `sorted` or `index` keyed by it and a walk over it use.
`(Op-Back)` lets `operator compare` define `<` for any type of the source.  Measured
(`design/b01`, `b02`, `b03` as they stood before the ruling):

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

**Recommended, and ruled: E1**, which changes F4's clause.  It is the only one that leaves a single
order, and it costs no run-time step.  An enum variant WITH fields has no declared `<`
and takes `operator compare` as a struct does (measured); the rule concerns the plain
enum only, and only `compare`: a plain enum keeps every other operator (`b08`).

**What each alternative rests on, probed.**

- *E1 leaves a program its other orders.*  `sort_by` with a key gives any order for one
  sort, a descending one included (`b04`); a wrapper type with its own `compare` gives
  one that `sort` and the bounded generics follow, while the enum keeps its declaration
  (`b05`).  What E1 takes away is an order with TIES written on the enum itself — two
  severities that sort as one — which becomes the key (`b06`) or the wrapper.
- *E2 cannot reach one order.*  With a reversing operator a range of variants, its
  reverse and a descending key `sorted<E[-r]>` still follow the declaration, as the
  numbers of `e as integer` must.  And an operator with ties makes two variants equal by
  the order and different by `==`: as a KEY they would have to be one key or two.  (Both
  measured before the ruling; the cells now state the ruling.)
- *The cost of an order held in a function* (`cost/t05`, 400,000 values): on the
  interpreter a sort by the operator takes 4,167 ms where the same numbers as integers
  take 5; on the ship tier 66 against 78, the call compiled away.  A keyed collection
  compares inside the runtime, where E2 would call back into the program at every
  comparison — reasoned, not built.

**Assumed, not measured:** that F4's order is built as the comparison of the two
numbers, which is what gives E1 the integer's speed on every tier.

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

### The alternatives, run (main @ `3a1ff6f65`, both backends)

- **Dispatch already keys on the pair.**  Among the left type's definitions the right
  operand's type picks one: `V2 * float` and `V2 * V2` live side by side (`design/c04`).  B
  adds pairs whose left is a built-in; it changes no lookup.
- **What A cannot spell.**  `k * v` has `v * k`; `k - v` and `k / v` have no operator form at
  all and take a named function (`design/c05`: `recip(a) * 8.0`).
- **No program asks yet.**  No consumer defines an operator; of the 47 published libraries
  only `time` does, with no number on the left.  The graphics libraries do their vector
  arithmetic on `vector<float>` with named functions (`scene3d`'s `times`, tile-world-game's
  `mul`, `drawing`'s `scaled`).
- **Other languages** (run: [`langs/`](probes/p5-user-operators/langs/), each printing
  `2 4 9 8` for `2.0 * a` and `10.0 - a`).  Rust admits `impl Mul<V2> for f64` because `V2`
  is local (its orphan rule); C++ a free `operator*(double, V2)`; Python asks the right
  operand's reflected `__rmul__` when the left declines; Ruby has `Float#*` ask the right
  operand to `coerce`.  Read, not run: C# declares `operator *(double, V2)` inside `V2` and
  requires one parameter to be the containing type — B's rule word for word; Kotlin an
  extension `operator fun Double.times(V2)`; Swift a static `*` in an extension of `V2`; Lua
  looks up `__mul` on the right operand when the left has none.  None commutes a form
  implicitly.

| | `2.0 * v`, `10.0 - v` | Rules touched | Measured |
|---|---|---|---|
| **A** as now | refused; write `v * 2.0`, and a named function for `10.0 - v` | none | `c01`, `c02`, `c05` |
| **B** a built-in `self` where the other operand is a type of this source | one explicit definition per form, nothing commuted | `(Op-Home)` gains the exception `(Op-Conv)` already has | the pair lookup exists (`c04`); Rust, C++, C#, Kotlin, Swift take this shape |
| **C** commute: `k * v` runs `v * k` | `2.0 * v` only; `10.0 - v` still has none | `(Op-Left)`'s "no form is commuted" goes | wrong for any product that does not commute (a matrix), and no language measured does it |
| **D** ask the right operand when the left has no member | as B, through a second name or a fallback order | `(Op-Left)`'s "the right operand's type is never asked" goes | Python, Ruby and Lua do this, each with a run-time protocol (`NotImplemented`, `coerce`); loft would decide it at compile time anyway, so it is B with one more name |

**Ruled — C25 (owner, 2026-12-09): B.**  It is the exception the rules already make for a conversion, for the same
reason (no two packages can claim one definition: only the source that owns the right
operand's type may write it, and the stdlib names no program type), and it keeps
`(Op-Left)` whole.  Nothing that runs today changes meaning: every form B admits is refused
now.  Since no program asks for it, when to build it is the builder's pacing.

**Built (`@C206`).**  The definition is keyed by its pair (`float#V2`) in the source of the right
operand's type and takes no slot on the built-in, so it neither meets nor joins the stdlib's
operators there; `a ⊕ b` with a built-in left asks that one key.  Measured on the way: a text's
`+` already appends any value, so `operator plus(self: text, p: P)` was admitted and never
called — the one pair the stdlib does answer; it is refused, saying so.  Guards:
`loft-suite/rules/operators/Op-Home/a-number-on-the-left-is-written-by-the-type-on-the-right.loft`
and its two refusals (another package's type, a text's `+`).

Measured: `c01`–`c05` on both backends, the four languages run, the census of operator
definitions.  Assumed: the four languages read and not run behave as their documentation
says; a library type as `self` (not a built-in) is left out, so that two libraries' types
need no rule about which of them owns the pair.

## A conversion at 32 bits (P5-D4) — ruled C26, B+

P5-D4 found that in a `#width 32` file a type's conversion to the plain integer seemed to have
no spelling.  It has one, but not the one the rules suggest: the build names a conversion for
the 64-bit type it answers, whichever file defines or asks for it.  Cells in
[`probes/p5-user-operators/width/`](probes/p5-user-operators/width/), main @ `3a1ff6f65`, both
backends:

| In a `#width 32` file | Answers |
|---|---|
| `operator to_integer(self: K) -> integer` (the file's `integer`, an i32) | refused: *"answers a type it names"* (`w01`) |
| `operator to_i64(self: K) -> i64` | refused: *"answers `integer`, whose conversion is `to_integer`"* (`w02`) |
| `operator to_integer(self: K) -> i64`, then `k as i64` | `5000000000` (`w05`) |
| the same `K`, `k as integer` | *"Unknown cast from K to i32"* (`w06`) |
| a 64-bit library's `to_integer` (as `time`'s `DateTime`), `s as i64` / `s as integer` | `5000000000` / *"Unknown cast from Stamp to i32"* (`w04`, `w03`) |
| `to_single -> single`, `to_float -> f64`; `k as single`, `k as f64`, `k as float` | `3 3 3`: the regime's `float` is `single` and reaches `to_single` (`w07`) |

Two rules pull apart here.  `(W-Name)`: in a regime file `integer` is the i32, and *"the name
means the same in a CAST: `x as integer` of a float … is the i32 of it, null where the number
does not fit"*.  `(Op-Conv)`: the definition answers exactly T, and *"a narrowed integer has no
`to_` name"*.  The build follows `(Op-Conv)` and treats the regime's i32 as a narrowed integer,
so `to_integer` is the 64-bit integer's name everywhere.  `(W-Name)` would make it the file's.

Who defines one: 1 numeric conversion in all the libraries and consumers on this machine,
`time`'s `operator to_integer(self: DateTime) -> integer` (milliseconds since the epoch,
past i32), and `time` makes no `width32` claim; none of the 27 libraries that claim it
defines one.

| | `to_integer` answers | `k as integer` in a regime file | `k as i64` there | What changes |
|---|---|---|---|---|
| **B** as built: the 64-bit type's name | the 64-bit integer; written `-> i64` in a regime file | refused (`w06`) | the conversion (`w04`, `w05`) | nothing; the refusals of `w01` and `w06` say nothing of `-> i64` or `as i64`, which is the cure |
| **B+** B, and `as integer` narrows | as B | the conversion, then `(W-Name)`'s narrowing: `7`, or null past i32 (`w03` null) | as B | `(W-Name)`'s cast sentence covers every conversion, not only a float's; `w01`'s refusal names `-> i64`; no working program changes |
| **N** the file's integer, as `(W-Name)` reads | the definer's `integer`: an i32 in a regime file (`w01` accepted) | the conversion; a 64-bit library's answer narrowed by `(W-Call)`, null for `time`'s milliseconds | nothing reaches it: `i64` has no `to_` name | `w04` and `w05` stop compiling (a working program broken); a regime library cannot convert to 64 bits |
| **I** `i64` gets its own name | as N, and `to_i64` answers the 64-bit integer | as N | `to_i64` | at 64 bits `to_integer` and `to_i64` name one type: a source may define both, and `(Op-Conv)`'s "exactly T" has two answers |

**Ruled — a conversion at 32 bits (C26, owner, 2026-12-09): B+.**  It keeps the one naming
the build already has, under which one definition serves both widths and a 64-bit library's
conversion reaches a regime program in full (`as i64`).  It completes `(W-Name)`'s cast sentence: `as integer` in a regime file is the
conversion and then the i32 of it, as for a float, so the natural spelling answers instead of
being refused.  N breaks `w04`/`w05` and leaves no route to 64 bits; I gives one type two
conversion names.

Measured: `w01`–`w07` on both backends, the count of definitions.  Assumed: the narrowing
`as integer` adds is the one `(W-Name)` states for a float, with no new message beyond the
two refusals that change.

Under B+ the cells' answers become: `w01` refused naming `-> i64`; `w03` null (`5000000000`
does not fit an i32); `w06` `7`; `w02`, `w04`, `w05`, `w07` as today.  The rule's text:
`(W-Name)`'s cast sentence reads "`x as integer` (`as float`) of a value that is not an
integer (a float) is the 64-bit conversion, then the i32 (the `single`) of it, null where it
does not fit", and `(Op-Conv)` says that in a regime file the i32 and the `single` are
reached that way, never named.

**Built (owner, 2026-12-11): B+ through `(I-Narrow)`.**  The assumption above did not hold:
an `i64` cast `as integer` in a regime file is not nulled but REFUSED (`(I-Narrow)`: a bare
narrowing is refused, `as integer?` and `as integer ?? v` are the checked forms), while a
float is nulled.  The owner chose the composition: `x as σ` into a narrowed integer is
`to_integer(x)`, then narrowed as any 64-bit integer is, so a type's conversion narrows exactly
as the integer it answers.  A 64-bit callee's plain `integer` answer crosses at the regime's
width first (`(W-Call)`), as any call's does.  The rule is written in `(Op-Conv)`.  The cells:
`w01` refused naming `-> i64`; `w03` `true` (W-Call's null); `w06` refused by `(I-Narrow)`,
`as integer?` `7`; `w02`, `w04`, `w05`, `w07` as before.  `LOFT_NO_CONVERSION_NARROW=1`
restores the old refusal.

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

**The bind shape, measured before the build** (`Path { big: vector<integer>, n }`, 2000
integers, 8000 steps of `c += i`; probes in the session scratchpad `acc/`).  An operator
already reaches the rebind: the update body `Path { n: self.n + 1, ..self }` takes 0 ms (6
with `LOFT_NO_REBIND_PLACE`), as the same body in a named function does.  The bind body
`r = self; r.big += [x]; r.n += 1; r` takes 20 ms interpreted and 12 native with the rebind
on or off: the rebind declines (*"an exit answers neither the parameter nor the buffer"*),
and each step copies the record twice — `r = self` is a `BindOrCopy` of the parameter, the
exit a `materialized_view_return` of `r` into `__retbuf`.  The body that writes its operand
(`self.big += [x]; …; self`) takes 0 ms: it is the target P5-R3 refuses.  Neither literal
spelling of the bind is a working form: `r = Path { ..self }` collapses to `r = self` with
`r` made the buffer parameter, and `r = Path { n: …, ..self }` builds apart and copies in;
both take 130–190 ms.

The build, as designed:

1. **The callee.**  A returned local `r` whose one bind is the whole of a by-value record
   parameter `p` of its type, answered on every exit, not captured and not bound in a loop,
   is built in the return buffer: the bind lowers as the update literal's base copy (the
   guarded mint of `__retbuf`, `OpCopyRecord(p, __retbuf)`) and `r` is renamed onto
   `__retbuf`.  `r = self` stays a copy (`(B-Copy)`); only where the copy lives moves.  An
   ordinary call then copies once where it copied twice.
2. **The rebind.**  At `x = f(x)` the buffer is `x`'s record and so is `p`: the copy is onto
   itself (`@FR-H-CopySelf`) and the writes land in place.  Admitted only where `p` is not
   mentioned after the bind — a read of `p` after a write to `r` would read the write — and
   the existing judgement of each write holds; every doubt declines, as `(R-Rebind)` does.

Failure paths the build must decline: a second bind of `r`; `r` captured, or handed to a
`&` parameter beside `p`; `p` nullable, or of another type than `r`; `r` bound in a loop; an
exit that answers something other than `r`; `p` read after the bind (at a rebind only).

**Built (the bind form)** on `tuxedo-loft2`, both runners and loft-in-loft, switch
`LOFT_NO_PARAM_COPY_BUFFER`; the rule text is `(R-Rebind)`'s new sentence.  Three sites: the
ladder renames such an `r` onto the buffer (`Parser::param_copy_bind`, pass 1; its appends
no longer read as rebinds), the bind lowers as the guarded mint and a copy into the buffer
(`copy_param_into_buffer`), and the rebind admits a buffer named after it (`param_copy`,
`param_copy_ok`).  Measured on the same probe: an ordinary step copies once (11 ms
interpreted, 6 native, from 20 and 12), and `c += i` takes 1 ms and 0 (in place).  A struct
with text, child, vector and keyed fields is admitted; a view of `p` read after the copy, a
copy of the other parameter and `x` handed twice decline.  Cell:
`rules/rewrites/R-Rebind/a-rebind-whose-callee-copies-its-parameter-and-writes-the-copy-writes-in-place`.

**Built (the extending literal, `a08`)**, same switch: a literal's vector field written as the
receiving parameter's same field extended, `Path { pts: self.pts + [p], n: self.n + 1 }`, is
written as the field copied in and each part appended (`split_extended_param_field`; a vector
literal of plain values is pushed, and counts as pure for the staging), so the rebind admits it
and appends in place: 32,000 steps take 10 ms interpreted against 168 with the switch.  A part
that reads the parameter, a doubled field, another field's source and parts that do not stage
decline.  Cell: `rules/rewrites/R-Rebind/a-rebind-whose-callee-extends-its-parameters-vector-field-appends-in-place`.

Left: a **value struct** operand (`(F-ParamValue)`) keeps its two copies, because its
parameter's shadow is the bind's source and pass 1 renames another local; and the **literal
holding the parameter whole** (`Add { l: self, r: o }`, `t03`) is not built: the caller's
operand would have to be moved into the callee's field across the call, which is
`(R-MoveLast)` through a call boundary and wants its own design.

## The crossing batch

50 cells beside the reading's 30 and the ruling's 12: `cross/` 27 (operators against recursive types, links,
`&` parameters, the record update, presence, `match`, bounded generics, a program's
interface, closures, collections, tuples, conversions, enums with fields, constants,
keyed records, `operator next`), `library/` 6, `order/` 4, `docs/` 13.  Each answer is
computed by hand in the cell's header; a cell that pins today's answer to an open
question says so there.

With the 12 cells of `everywhere/` and 6 more for the enum's order (`design/b04` to `b09`) that is 98.

| Configuration | Right, of 98 | Not right |
|---|---|---|
| the interpreter, store checks on | 78 | the eight findings and the twelve awaiting the two rulings, below |
| `--native`, `--native --ship` | 79 | the same, less `use/u11` (its leak shows only where the store checks run) |
| `--width 32` | 77 | the twenty, and `cross/x18` (P5-D4) |
| the browser (`--html`) | 79 | the same nineteen as `--native` (the browser logs a `print` without a line end as a line of its own; the runner joins them) |
| the store checker (`LOFT_OWN_ORACLE=check-records`) | silent on 97 | `use/u11` |

The eight findings: `design/d01` (P5-G1), `d02` (P5-G2), `use/u11` (P5-D1),
`value/v04`, `v05` and `cross/x04b` (P5-D2), `cross/x05` (P5-G3), `docs/k11` (P5-D3).
The eight that state P5-R1 and are not so on this build: `value/v01`, `v02`, `v03`,
`design/a02`, `everywhere/e02`, `e03`, `e05b`, `e09`.  The four that state P5-R2:
`design/b01`, `b03`, `b07`, `b09`.

**What the crossings show.**

- **The forms compose with every family tried.**  A recursive enum built and rewritten
  by operators keeps its operands (`x01`, `x03`); an order on a recursive record sorts
  (`x02`); a record update takes operator expressions that read its base, to a new name
  and onto the base (`x06`), and an operator's body may be an update (`x07`); a narrowed,
  defaulted or discharged operand and an operator that answers nothing (`x08`, `x09`); a
  `match` on the `Ordering` (`x10`); `Addable` and `Subtractable` generics, a compound
  form inside one (`x11`); a program's own interface with an operator member, met by a
  built-in type too (`x12`); a lambda that captures an operand (`x13`); `sort`, `max_of`,
  `contains` (`x14`); a tuple as operand and as result (`x17`); conversions chained
  (`x18`); an enum with fields ordered and summed (`x20`); a compound form on a field of
  a record found by key, with its index read once (`x22`, `x23`).
- **A library's type is used through its forms with no import of them** (`l06`: `use
  oplib;` alone); an operator on it from outside is refused, a conversion into this
  source's type from it is admitted, and its bounded generics take this source's types
  (`l02`, `l03`, `l04`).
- **The declaration order changes nothing** (`o01` to `o04`): uses before the operators,
  the operators before their type, an interface last, an operator whose body uses two
  declared after it.
- **A link is where it breaks.**  A `&` parameter of a program's type cannot be a LEFT
  operand (`x05`, P5-G3), and a link to a value-struct field does not write it
  (`x04b`, P5-D2) — the plain struct beside it does (`x04`).

## The claims check

LOFT_OPERATORS.md § Operators on your own type, @F124, @F37's last paragraph,
LOFT_DATA.md § Value structs and § First-grade custom types, and the `loft-write` skill
were read against the build; each claim that can be run is a cell in `docs/`.

**Right:** a plain `fn plus` drives nothing and the refusal says so (`k01`); `fn OpAdd`
is an ordinary function (`k02`); `a.plus(b)` is refused naming `a + b` (`k03`), and a
program's own `fn plus` lives beside the operator (`k04`); `!x` is the presence test
(`k05`); `[…]`, `**` and the bit operators are refused on a program's type, each naming
a named method (`k06`, `k07`); @F124's example prints the eleven values it says
(`k08`); `x as text` is the format hole (`k09`); the catalogue's `Scaled` interface
(`k10`); the right operand's exact type is preferred over a conversion in either order
of declaration (`k12`); `as` with no conversion is refused (`k13`).

**Not right:** P5-D3 (`k11`), and the stale sentences P5-L1, P5-L4 and P5-L5 below.

## The second batch

What the first batch left out and today's build can answer: none of it states a ruling
that is not built.  Same day, same build.

**Every form of expression in every operand position**
([operand/operand_matrix.py](probes/p5-user-operators/operand/operand_matrix.py)).
`scripts/slot_matrix.py` crosses the BUILT-IN operators with the forms of expression; a
program's operator is `decl:` in its outside table and gets no cell.  This generates that
crossing: 4 kinds of type (a plain struct, a value struct, a struct with a text field, an
enum with fields) × 20 operand positions (both sides of `+` and `-`, `*`, unary `-`, `<`,
`>=`, `<=>`, `==`, `as`, a hole, three compound forms, a chain, mixed precedence, an
argument, a `while` condition) × 18 forms (a local, a call, a field, an element, a
literal, `if`, `match`, a block, `??`, a method, a tuple member, an update, an operator's
result …; the enum has no update).  Each cell prints its answer, how often its operand
ran and when; the operators are modelled in the script, not read from a run.

| Configuration | Right, of 1,420 | Not right |
|---|---|---|
| the interpreter, store checks on; the same at `--width 32` | 1,240 | below |
| `--native`, `--native --ship`, the browser | 1,244 | the same, less the four crashes |

The 180: wrong order 132 (P5-D5: 36 for each struct kind, 24 for the enum); an index
run two or three times 27 (P5-D6, 2 a kind; and on the enum `??` over an element in each
of its 19 positions, P5-D9); refused 17, on the enum only (P5-G5); crashes 4 (P5-D8).
No cell leaks, with the text field too: the temporaries of a chain are released.

**Thirty-one cells** beside it — `iface/` 3, `conc/` 3, `shape/` 2, `resolve/` 4,
`eval/` 2, `hole/` 6, `once/` 11 — 15 right on the interpreter and at `--width 32`, 16 on
`--native`, `--native --ship` and in the browser; the store checker reports the three
cells of P5-D7 and is silent on the other 28.

**Right.**  `Numeric` met by a program's type, three bounds on one generic (`i01`); the
stdlib generics whose KEY is bounded — `min_by`, `max_by`, `sum_by`, `sort_by` — with a
program's type as the key (`i02`); `Printable` in a generic reaches the type's own
`to_text` (`i03`); a `par` worker that uses its element's operators and answers the type
(`n01`); a generator whose items are operator results, walked and collected (`n02`); a
type walked through `operator next` under a filter, `#count`, `break`, a comprehension
and a nested walk (`n03`); precedence and grouping (`s01`); a result used where it
stands — a field, a method, an index, a range bound, a condition (`s02`); an operator
whose RIGHT operand is a bounded generic (`r01`) or is declared `T?` and receives an
absent one (`r02`); operators between two types, chained, and on a recursive record
(`r03`); the place of a compound form addressed once (`c09`); an operator's RESULT in
the forms of P5-D9 runs once and is released once (`c11`); a container renders its
elements by their own `to_text` and `:j` does not (`h06`).  The `time` library's own 28
tests pass under the store checks (a scratch copy; its tree was not written).

**Not right — five defects, four of them silent.**

- **P5-D7: a hole frees the store its subject lives in.**  `s = "{v[0]!}"`, where the
  element's type has its own `operator to_text`, frees `v`'s store.  The next collection
  built takes that store, and `v` then IS it: `hole/h02` prints `91 100 3` for `4 4 2`
  on the interpreter, `--native` and `--native --ship`, and the run ends with *"a store was freed twice"* after
  the wrong answer is out.  The same for `?`, `??`, an optional field (`"{o.t!}"`), an
  enum with fields, `as text` and a spec (`h03`), and for an element or field of a
  call's result (`h04`).  Not for a value struct (`time`'s `DateTime` is one), the
  built-in rendering, a generic `Printable` function, or a subject that is a local, a
  constant index or a field path (`h06`).  Read from the compiler:
  `append_user_text_unless_null` binds a subject it may not repeat to a local
  `_hole_subject_N` of the record's type, which is then released as an owner whatever
  it views.  The static store checker reports each (`store-re-free`,
  `store-use-after-end`): no program in the suite has the shape.
- **P5-D6: the same hole runs its subject's index three times.**  `"{v[step(c)]}"`
  prints element 2 for element 0 (`h01`), also `"{ws[i()].t}"`, a keyed read, a width,
  `as text`.  The subject is written out for the null test, the presence test and the
  call; `is_repeatable_place` admits it because it asks about a place's BASE and not
  its index.
- **P5-D9: that predicate has eight more callers, and eight forms repeat the index.**
  Not operator forms — enum-with-fields elements and `E?` slots — found by following
  the predicate: an element written into an `E?` slot (`c01`), `is` with captures
  (three times, `c02`) and with plain alternatives (`c03`), an `E?` field read to a
  local (`c04`) or under `??` (`c07`), a slice of an element's vector field (`c05`),
  and **an element written with a literal** (`c06`): `es[step(c)] = Sphere { r: 9 }`
  writes the fields to element 0 and the tag to element 1 — `Circle {r:9} Sphere {r:2}`,
  two values the program never made.  An index that picks at random does this.  The
  eighth came out of the matrix: `es[i()] ?? d` over an enum with fields (`c10`; a
  struct element runs it once).  The null test, `!`, a text joined, the built-in hole
  and `match` run it once (`c08`).
- **P5-D5: a built left operand runs after the right one.**  `T { x: f() } + g()` runs
  `g` first when `g` answers a record: 108 cells of the matrix on each backend, every
  form that BUILDS its record where it stands (a literal, `if`, `match`, a block, `??`,
  an update); a function of two parameters does the same (`eval/v01`), and where the
  left reads what the right writes the answer changes (`v02`: 4 for 3).  `(E-Left)`,
  `(F-Args)`.  It is what is left of calls-history.md's D-call-30: `keep_operand_order`
  takes an earlier argument into a temp unless it is *"a heap value, which is passed by
  reference and read by the callee"* — true of a variable, not of a record built in the
  argument.  formal/calls.md reads `OPEN: 0`.
- **P5-D8: the interpreter crashes** (`SIGSEGV` in `OpAppendStackText`) in a function
  that answers a format text and holds a local text formed from a literal of a type
  with its own `to_text` (`h05`); `--native` answers.

**Fixed on 2026-12-10, on both backends and in loft-in-loft.**  P5-D7: the hole's held
subject adopts the subject's deps, so it borrows what it views and is never released as an
owner; a value struct still copies (`@FR-O-Borrow-Final`, switch `LOFT_NO_HOLE_SUBJECT_BORROWS`).
P5-D6 and P5-D9: `is_repeatable_place` asks that every operand beside a projection's base only
reads, and the literal written into a place that runs code is built apart and copied in
(`(E-Once)`).  P5-D5: a record operand built where it stands is bound ahead of a later
operand's hoisted call, to a temp that views what it answers (`(E-Left)`, `(F-Args)`).  The
operand matrix then reads 1,403 of 1,420 right on each backend; the 17 left are P5-G5.
P5-D1: a compound write to a loop variable is built apart as `e = e + d` is (@C194).  P5-D3:
an `e` is an exponent only where a digit follows it, so a width before a spec starting with
`e` is a width (`@FR-F-Spec`).  P5-D2: the value-struct copy pass leaves a `&` link's bind a view — a
local spelled `&`, and the carrier of a place handed to a `&` parameter (`@FR-B-Ref-Lvalue`).  P5-M1:
a use of a form on the program's own type is judged on the second pass, which has met every
`operator` definition — one written below the use backs it, and one refused is named beside the
use it cannot answer (`@FR-Op-Back`, `@FR-Op-Def`).

**A variant against its enum (P5-G5).**  The matrix's enum kind is refused in 17 cells,
none an operator's fault.  A local bound to a variant literal has the VARIANT's type,
and `mk() == a`, `a == mk()` and `mk() == Pt { x: 1, y: 2 }` are refused (*"No matching
operator '==' on 'T' and 'Pt'"*) where `(Op-Eq)` puts `==` on every type; `a as Score`
is *"Unknown cast from Pt to Score"* where the enum declares `to_score` and `a + a`
reaches the enum's `plus` — `(Op-Left)`: a variant on the left is its enum's member
(`resolve/r04`).  Typed as the enum (`b: T = a`), both answer.

**The tools.**  `loft api` lists a library's operators with their signatures and
comments; `loft debug` stops inside an operator, steps into one from `a + b` and back
out.  **`loft fmt --write` breaks every `a <=> b`**: it writes `a <= > b`, which no
longer compiles (*"Expected a value after `<=`"*) — any use of the form, not only an
operator's body (P5-T1).  `loft def plus` and `loft hover` on an operator's own line
find nothing (`def '#plus'` does); `loft symbols` lists `Money.#plus`, and for an
operator with a generic right operand a row `T#7#g2.scale`.

**What this says about the plan's method.**  Three of the five came out of the
generated crossing with its counter, D7 from bisecting one of those, D9 from reading one
predicate's callers; no hand-written cell of the first batch met any.  The slot matrix reaches none of them: it has no cell for a
program's operator, none for a hole over a type's own `to_text`, and none where an
enum-with-fields element is written or tested under an index that is a call.
P5-N1 was this stream's own wrong reading, one timing taken for a property of a
keyword; the generated C settled it in one diff.

## Found on the way

Not filed; each is for the builder stream.

| Id | Kind | What | Where |
|---|---|---|---|
| P5-G6 | Gap — **ruled and built** 2026-12-15, `f5258e60e4` (`@C207`); guard `H-Drop-Value/a-value-struct-with-a-drop-and-no-copy-is-refused-at-its-declaration` | a value struct with `operator drop` and no `operator copy` could be read by a function or method only as `&const Dv`, and could have no operator.  Ruled: a value struct that is released is also copied — `operator drop` without `operator copy` is refused at the declaration, naming the cure, so every value-struct position (a parameter, `self`, an operand) copies through the type's own hook | `design/d03` |
| P5-D12 | Defect (silent) — **fixed** 2026-12-15, `dec99f308e`; guard `H-Drop/a-member-of-a-returned-local-read-through-is-released-once`, both backends, both loft-in-loft halves, the checker CAUGHT | a droppable member read through a call that returns a LOCAL (`mk().h.n`, `fn mk() -> S { a = S { … }; a }`) was copied out and the result released whole beside the copy: the member's hook ran twice.  A literal tail was already read in place; a result delivered through the hidden return buffer now is too | `dd/c01`–`c11` |
| P5-D13 | Defect (silent) — **fixed** 2026-12-15, `c6bc9a80cd`; guard `H-Drop/a-member-of-an-unwrapped-call-result-read-through-is-released-once`, same reach | the same through a `!`-unwrapped call answering `S?` (`mk(1)!.h.n`): the unwrap's temp is now the holder the member is read through, after the absence test | `dd/c12`–`c23` |
| P5-D14 | Defect (crash) — **fixed** 2026-12-15, `d5ffdc6ee1`; guard `H-DropOnce/a-vector-of-a-value-struct-releases-each-element-where-it-lives`, same reach | every release of a `vector<D>` of a value struct with `operator copy` and `operator drop` ended the run: *"a value was released twice"*.  The value-struct copy pass turned the synthesized cascade's element walk into an owning copy; it now leaves a synthesized cascade alone | `db/b01`–`b10` |
| P5-G7 | Gap — **filed**, loft#2917; **ruled** (owner, 2026-12-16): a value no name holds dies when the expression that made it is finished, and a value taken out of one that dies then is moved (`w += mk()`).  Built by the stream that claimed it (`(H-Drop)`'s read clause) | a collection a call answers, whose elements own a droppable, runs no hook when it is only read (`len(mk())`, `mk()[0].n`, `for h in mk()`, an argument); bound, stored, appended or returned it releases once.  Present on `main` | `dd/c15`–`c39` |
| P5-D11 | Defect (silent, crash, refusal) — **fixed** 2026-12-15, `a76437dcdb`; guard `Op-Hook/a-value-structs-hooks-act-on-the-value-itself`, both backends and both loft-in-loft halves | a hook's `self` on a value struct got `(F-ParamValue)`'s entry copy, though the hook acts on the value itself (`(Op-Hook)`): `operator drop` alone was refused as a copy of a droppable; `operator copy` copied its own `self`, which ran `operator copy`, until the call stack overflowed; `operator lit` and `hole_<kind>` filled the copy, so a format target read its zero values (`5 15` read `0 0`) | `third/th04b`; scratch |
| P5-D10 | Defect (refusal) — **fixed** 2026-12-15, `d53a8b34a2`; guards `H-ConstRecord/a-constant-holds-four-byte-integers`, `a-32-bit-constant-holds-its-integers`, both backends and both loft-in-loft halves | a constant with a four-byte integer field or element was refused: an `i32` or `u32` field, a `vector<i32>`, and at `--width 32` every struct or vector constant of `integer` (`ORIGIN = V2 { x: 0, y: 0 }`).  The constant-store builder did not fold `OpSetInt4` / `OpSetInt4Raw` | `cross/x21` at `--width 32` |
| P5-D7 | Defect (silent, corrupts) — **fixed** 2026-12-10, `40df611728`; guard `O-Borrow-Final/a-format-holes-subject-held-aside-borrows-what-it-views.loft` | a hole, `as text` or `println` over a type with its own `operator to_text`, whose subject is discharged (`!`, `?`, `??`) or lies inside a call's result, frees the store the subject lives in; later reads and writes of the owner reach whatever took the store | `hole/h02`, `h03`, `h04` |
| P5-D9 | Defect (silent) — **fixed** 2026-12-10, `b7154e4dc5`; guard `E-Once/an-index-that-runs-code-is-reduced-once-in-every-form.loft` | `(E-Once)`: eight forms over enum-with-fields elements and `E?` slots run a place's index two or three times; an element written with a literal puts its fields and its tag in two elements | `once/c01`–`c07`, `c10` |
| P5-D6 | Defect (silent) — **fixed** with P5-D9 | the same hole over an indexed place runs the index three times | `hole/h01`; 8 matrix cells |
| P5-D5 | Defect (silent) — **fixed** 2026-12-10, `2dbd134f7d`; guard `E-Left/a-built-record-operand-runs-before-a-later-call.loft` | `(E-Left)`, `(F-Args)`: an earlier operand or argument that builds its record where it stands runs after a later call that answers a record | `eval/v01`, `v02`; 132 matrix cells |
| P5-D8 | Defect (crash) — fixed on `main` before this pass re-measured | the interpreter, in a text function with a local text formed from a literal of a type with its own `to_text` | `hole/h05` |
| P5-T1 | Defect (tool) — **fixed** 2026-12-10; guard `tests/host_call.rs::formatter_keeps_the_three_way_comparison_one_operator` | `loft fmt --write` splits the form `<=>` into `<= >`: the formatted source does not compile | scratch |
| P5-G5 | Gap — **fixed** 2026-12-10, `b84e43a8e9`; guard `Op-Left/a-variant-converts-through-its-enums-conversion`.  `==` and `!=` already answered; the conversion was the gap left.  The enum matrix reads 340 of 340 on each backend | a value typed as a VARIANT against one typed as its enum: `==` and `!=` are refused both ways, and the enum's `to_<type>` does not reach it, where its `plus` does | `resolve/r04`; 17 matrix cells |
| P5-D2 | Defect (silent) — **fixed** 2026-12-10, `6d717747d2`; guard `B-Ref-Lvalue/a-value-struct-element-or-field-is-a-place-a-link-names.loft` | a `&V` parameter, or a local link `r = &place`, given a value-struct ELEMENT or FIELD writes a copy: the place keeps its value and nothing is said; with a `&` parameter the C backend refuses the program instead (*"the C backend does not carry this program yet: main: a link to the construct Insert"*).  A local is written.  `(B-Ref-Lvalue)` names an element and a field as places | `value/v04`, `v05` |
| P5-D3 | Defect (refusal) — **fixed** 2026-12-10, `15c3a79953`; guard `F-Spec/a-width-before-a-types-own-spec-starting-with-e-is-a-width.loft` | a format hole with a WIDTH before a spec of the type's own that starts with `e` or `E` — `"{m:>8eur}"`, `"{m:8e}"` — is refused with *"Problem parsing float"*: the width and the letter are read as one number.  `{m:eur}`, `{m:>12date}` and `{m:*>8x}` answer.  `(F-Spec)`: the rest reaches the operator as written | `docs/k11` |
| P5-D4 | Defect (configuration) — **built** (B+ through `(I-Narrow)`, [§ A conversion at 32 bits](#a-conversion-at-32-bits-p5-d4--ruled-c26-b)) | at `--width 32` `operator to_integer` and `operator to_float` are refused (*"answers a type it names"*; *"answers `single`, whose conversion is `to_single`"*), and `to_i32` is refused at both widths: a conversion to the plain integer has no spelling at 32 bits, and one source cannot hold both widths.  `time` defines `operator to_integer` | `cross/x18` at `--width 32` — a decision, not a defect: [§ A conversion at 32 bits](#a-conversion-at-32-bits-p5-d4--ruled-c26-b) (C26) |
| P5-D1 | Defect (leak) — **fixed** 2026-12-10, `7e20e9582b`; guard `I-Item/a-loop-variable-rebound-by-a-compound-operator-gets-a-record-of-its-own.loft`, rewritten by VP step 2 as `I-Item/a-compound-operator-on-a-loop-variable-writes-the-element.loft` when the compound write began writing the element | `for e in v { e += d; }` rebinds as P4-R1 rules and leaves one store a round unreleased (*"NEVER FREED: 2 stores"* under the store checks; the static checker reports it) | `use/u11` |
| P5-G1 | Gap — **fixed** 2026-12-10, `93b2add5f3`; guard `Op-Home/an-operator-on-a-generic-struct-lives-with-its-template`; loft-in-loft now carries members of a generic struct's instance, except two concrete members of one name on two instances | no operator can be put on a generic struct: `operator plus<T: Addable>(self: Pair<T>, …)` and `operator plus(self: Pair<integer>, …)` are both refused with *"can only be defined where `Pair<…>` is declared"*, in the source that declares it; the first names the type `Pair<T#3>`.  A generic FUNCTION over the same struct is admitted.  `(Op-Home)` admits a type of the same source | `design/d01` |
| P5-G3 | Gap — **fixed** 2026-12-10, `3b678457b2`; guard `Op-Left/an-operator-on-a-link-is-the-operator-of-what-it-names`, which loft-in-loft passes too (its local link wrote nothing back until then) | a `&T` parameter of a program's type cannot be a LEFT operand: `p + d`, `-p`, `p < d` and `p += d` are refused with *"No matching operator '+' on '&V2' and 'V2'"*.  As the right operand, under `as`, under `==`, and for a built-in `T` it answers; a local link (`r = &u.pos; r += d`) does too.  `(Op-Left)` asks the operand's type, and `&` is its binding | `cross/x05`, `x05b` |
| P5-G4 | Gap — **fixed** 2026-12-10, `faee9e6d65`; guards `H-ConstRecord/a-struct-constant-is-read-in-place-and-copied-where-it-is-bound`, `F-Order/a-constant-read-above-its-declaration-through-a-field-or-a-method`, both passing on loft-in-loft.  A struct constant is the one element of a constant vector (`@FR-H-ConstRecord`); a field that holds a record or a value known only at run time is still refused, with the function cure.  On the way: a text constant's method read above its declaration was refused, and a script declaring a struct constant did not parse | a file-scope constant of a program's type (`ORIGIN`, `UNIT`, `ZERO`) is refused, plain struct and value struct alike, with its cure — a function of no arguments | `cross/x21` |
| P5-G2 | Gap — **settled by `(Col-Key)`**: the rule refuses a value struct as a key by name, permanently, on the owner's reason ("structs are mutable and keys are not"); reopening it is the owner's call, and the cure stays the scalar field the record carries | a value struct with `operator compare` cannot be the key of a `sorted`, `index` or `hash` (*"a key must be an immutable value — structs are mutable"*): events ordered by a `DateTime` are keyed by its number instead.  A value struct stored as a key is as fixed as the number it wraps, and the refusal's own text admits *"a tuple of those"* — the same fields without their names | `design/d02` |
| P5-N1 | Cost — **diagnosed, not built**: no measured workload runs the shape (PERFORMANCE.md, the owner's rule: no optimisation without a clear win somewhere).  `p = p + v * dt` keeps `p` a store record because `(R-ValueLocal)`'s IR pass declines a local that a rebind hands as its own buffer: a literal start (`p = V3 { … }`) is "a bind's buffer: another mention" (the literal's mint), a call start "a bind's buffer: witnesses another free"; the native pass declines the literal's mint too (`OpDatabase`, now named by `LOFT_TRACE_VALUEREC` and the decline census).  The fast form is priced by t01's own tuple row: 12 ms against 49–130 (ship tier, one core); the 63/130 split is the C compiler inlining or not, the emitted C being the same.  Bench 16–18, 12, 21 and 22 decline nothing for either reason.  **Build it when** a workload routine declines `R-ValueLocal` for "a bind's buffer: another mention" or "witnesses another free" (`make decline-census`) | `cost/t01`, `t06` |
| P5-M1 | Message — **fixed** 2026-12-10, `7f40416f8f`; guards `Op-Def/a-refused-definition-is-named-beside-the-use-it-cannot-answer-refused`, `Op-Back/an-operator-written-below-its-use-backs-the-form` | `operator plus(self: &M, …)` is refused where it is written only while nothing uses the form; with a use, the one error is *"No matching operator … declare `operator plus(self: M, other: M)`"*, which names a definition the source appears to hold.  The cause was wider: the first pass judged a use on the program's own type before it had met the definitions further down, so a VALID `operator plus` written below `a + b` was refused too (both backends, `main`).  The first pass now defers such a use; the second answers it, or names the definition's refusal and then the use | scratch |
| P5-M2 | Message — **fixed**; guard `Op-Left/two-variants-are-told-to-define-their-enums-operator-refused` | an order form on two variants WITH fields suggests *"declare `operator compare(self: Circle, other: Box)`"* — the variants where the enum is meant.  Found beside it, on `main` too, both answering wrong silently: an enum whose variants carry fields was taken as its variant number at an integer parameter, so `f(a)`, `a * 3` and `a < c` answered (`Circle { r: 5.0 } < Circle { r: 2.0 }` and its reverse both false, `==` saying they differ) — now refused, `C-Num/an-enum-whose-variants-carry-fields-is-no-number-refused`, `Op-Order/an-enum-whose-variants-carry-fields-has-no-order-without-compare-refused`; and an inline `P?` slot compared by its presence tag, so any two present records were equal — now by content, `E-Eq/an-inline-nullable-struct-slot-compares-by-content`.  Still open, the owner's call: a PLAIN enum at an integer parameter is its variant number (`f(High)` answers 20), where `(C-Num)` lists no such conversion and `(Op-EnumNum)` spells it `as integer` | scratch |
| P5-M3 | Message — **fixed**; guard `Op-Order/a-bare-variant-compared-is-its-own-enums-where-an-ordering-is-expected` | `Low <=> High` on a plain enum with no operator answers *"'Low' is not a variant of 'Ordering' — it belongs to 'Rank'"*: the bare variants are read against the RESULT's type.  With `@C204` the bare form answers in a format string; wherever an `Ordering` is expected (a binding, an argument, a return, an element) either operand was still read against it, the right one even beside a `Rank` local | scratch |
| P5-M4 | Message — **fixed**; guards `Op-Home/a-library-operator-not-pub-is-named-where-it-is-refused`, `Op-Home/a-form-another-package-type-lacks-is-left-to-its-package` | a library's operator that is not `pub`, used from outside, is refused with *"declare `operator minus(self: Money, other: Money)`"* — a definition the program may not write (`l02`).  The same cure stood for every form on another package's type: it now names the private definition, or the package that may define the form | `library/l05` |
| P5-M5 | Message — **fixed**: an operator form finds its method under either nullability, as `a.m(b)` does (`(F-Recv)`); guard `Op-Left/an-operator-on-a-nullable-self-takes-a-present-operand` | `operator plus(self: T?, …)` is admitted and matches no use (*"No matching operator '+' on 'T' and 'T'"*), where a `T?` RIGHT operand is honoured (`resolve/r02`); the second half — the refusal of ANY operator definition dropped once its form is used — went with P5-M1 | scratch |
| P5-M7 | Message — **fixed**: one decoder (`Definition::reader_name_of_key`) names a method `Type.name` and an operator by its form in a halt's trace, `stack_trace()`, the debugger's frame (both backends, and lil's run image and C writer), `loft symbols` (kind `operator`) and `loft def`; a bound's method stub is no symbol; `loft hover` answers on a method's or operator's definition.  Hover at a method's USE site still answers nothing (as before, for every method); guard `Op-Name/a-frame-names-a-method-by-its-type-and-an-operator-by-its-form` | the tools name an operator by its internal name: `loft symbols` (`Money.#plus`, and `T#7#g2.scale` for a generic right operand), the debugger's frame and a failure's trace (`t_5Money_#plus`); `loft def plus` and `loft hover` on the definition find nothing | scratch |
| P5-M6 | Message — **fixed** but the trace (→ P5-M7): `operator` in a body is refused by name (@C63, `parse_errors.rs::c63_operator_inside_fn_emits_diagnostic`); a duplicate method is reported once (`Disp-Key/a-second-method-definition-is-refused-once`) | `operator` written inside a function body is *"Expect token ;"*; `fn` there is *"'fn' definitions must be at file scope"*.  A second definition of one operator is reported twice (*"Cannot redefine 'plus'"*, *"cannot redefine method `plus` on `T`"*).  A failure's trace names the frame `t_1T_#plus` — as it names every method by its internal name | scratch |
| P5-L4 | Stale doc — **fixed** (LOFT_DATA.md and the stdlib's `plus`/`minus`/`times`/`negate` comments now say the form is how an operator is reached) | LOFT_DATA.md § First-grade custom types: an operator method is *"callable by its name as well"* — refused since `(Op-Name)` | `docs/k03` |
| P5-L5 | Stale doc — **fixed** (trap 2 is now that a loop variable writes through; the `..base` aside says a plain bind copies) | the `loft-write` skill's second top trap says a struct-element bind is a VIEW; its own § Copy or view and this build say it copies (@C181) | read, probed |
| P5-L1 | Stale doc — **fixed** in LOFT_DATA.md (a bind copies for every struct, `Point?` holds a point or null, operators through `operator`; the `self` / `both` line is no longer there); @F95's issue text corrected | LOFT_DATA.md § Value structs: *"operators via `OpXxx` methods"* (`(Op-Name)`: the `operator` keyword), *"A plain `struct` binding is a view"* without @C181's line between a whole bind and a projection, *"`self` / `both`"* (`both` is deprecated), *"`value struct?` is a compile error"* (formal/types.md: a value struct IS nullable); @F95 repeats the last | read |
| P5-L2 | Rule gap | no formal rule states what a value-struct parameter is: `(F-ParamHeap)` says *"a struct"*, and formal/VERIFICATION.md § Value structs marks the kind's rule text as a follow-up.  P5-R1 is that rule — **written: `(F-ParamValue)`, @C198** ([§ P5-R1's build](#p5-r1s-build-the-parameter-half)) | read |
| P5-L3 | Rule text — **fixed**: (Op-Conv) names the `T?` case; guard `Op-Conv/a-conversion-that-can-fail-answers-null` | `(Op-Conv)` says a conversion answers exactly `T`; `operator to_money(self: text) -> Money?` is admitted and `"x" as Money` answers null (`use/u07`) — which is what a text conversion needs.  The sentence wants the `T?` case | `use/u07` |

Also measured and right, with no finding: a character operand is taken as its number
(`a + 'x'`), a chained comparison is refused, an absent operand is warned about and
flows as null (`(Op-Result)`).

**Found while building P5-R3, both on `main` as well, both answering wrong silently** —
next to fix, each with its own commit:

- **A value struct declared below its operator** — FIXED (`formal/calls-history.md`
  D-call-35): `operator plus(self: N, o: N) -> N { self.v += o.v; self }` above `value struct
  N` let the write reach the caller's `a` (`8 16 16` for `8 5 10`).  Not an operator defect:
  every plain value-struct parameter missed its shadow, which pass 1 decides on a stub; the
  shadow is now given between the passes.
- **A lambda's by-value parameter** — FIXED (`formal/calls-history.md` D-call-36): its body
  was read without the shadows a function's has, so a write reached the caller.
- **An interface's `const` does not hold its implementations** — FIXED (`(G-Sat)` names the
  `const` of a member's parameter as part of its signature): a member declared `fn sc(self:
  const Self, …)` was met by a `fn sc(self: K, …)` that writes `self`, so a `const` value
  handed through the bound was written (`k.k` 5 → 6).  An implementation taking the parameter
  plain is refused, the cure naming the declaration to write (a struct enum's plain variant).
  Found beside it: a struct enum's dispatcher took every parameter plain, so a `const` enum
  value was refused by a method every variant declares `const`; it now carries the `const`
  its implementations share.  Guards: `G-Sat/a-const-member-is-met-only-by-a-const-implementation`,
  `…-takes-a-const-implementation-and-a-copied-scalar`,
  `Const-Value/a-const-struct-enum-reaches-a-method-every-variant-declares-const`.  The
  stdlib's `Scalable.scale` and `Walkable.children` keep a plain `self`: their documented
  spelling (`fn children(self: T)`, `tests/docs/25-generics.loft`), four test programs and
  four suite cells implement them plain, and a `const` member would refuse each.  So
  `resolve/r01`'s refusal — an operator's read-only operand handed to a plain `self` — is
  C124's answer, not a gap.

## P5-R1's build: the parameter half

Built on `tuxedo-loft2` (2026-12-11), both runners and loft-in-loft: `(F-ParamValue)`,
decision @C198.  The parser gives each plain value-struct parameter, `self` and `V?` included,
a shadow local (`__tp_<n>`) seeded with a copy at entry, and the body's uses name the shadow;
a closure that captures the parameter captures the shadow, and a generic instance with
`T = V` gets one too.  `opt::param_value_copy` drops the copy where no call of the function
can write a store (the judge `(F-ParamText)` asks) and the body only reads the shadow — one
returned, stored or captured keeps it.  The parser's staging and the scope pass's rebind check
count the shadow's reads as the parameter's (`param_record_readers`), since a dropped copy
reads the record a caller hands in as the return buffer.  A write to the copy that nothing
reads is `lost-write`; `advice[slow-reference-parameter]` no longer names a value struct.

- **The batch** (`one.sh`, interpreter and compiled, store checks and poisoning on): `value/v01`–`v03`,
  `design/a02`, `everywhere/e02`, `e03`, `e09` turn right; no cell that was right turns.
  `cost/t01`, `t02`, `t06` still run out of time on the interpreter under the store checks, as
  on main, and finish compiled.
- **The census** (`LOFT_TRACE_PARAM_VALUE_COPY=1`, `loft --check`, 2026-12-16 at `960e00e1cf`).
  The corpus with the suite (4,220 programs): 204 functions with 290 value-struct parameters;
  163 read the caller's value with no copy, 127 keep it — 70 where a call can write a store,
  44 where the body writes it (25 hand it on, 19 write a field), 12 where the entry is not the
  seed, 1 captured.  The libraries' `main` (seven repositories, 468 of 469 files checked): only
  `game/time` has one, 34 of 38 parameters with no copy, 4 kept (`DateTime`'s `to_text` and
  `month_name`, where a call can write a store).  The games' 185 files that check have none;
  their other files are refused on their own code (a retired spelling, a parameter assigned,
  an installed `graphics` 0.9.4), which is theirs to move.  Every kept copy is a conservative
  keep — a cost, never a value — and no measured workload declines on one, so none is worked.
- **Cells**: `rules/calls/F-ParamValue/` (the callee's write, by field, whole and `self`,
  over four argument kinds, and `&`; another route's write during the call); the
  `lost-write` guard in `tests/dead_code_lint.rs`.
- **Push 2** holds a value struct a closure only reads inline in its record, copied when the
  closure is built (`everywhere/e05b`); one a closure writes, and a `&V`, stays shared.  Cells:
  the value-struct cells under `rules/closures/L-CapScalar`, `L-CapHeap`, `L-CapRef`.  The
  table below still holds the crossings of the third column.

## The re-run on the builds

Every ruling of this pass is built on `tuxedo-loft2` (P5-R1 `@C198`, P5-R2 `@C204`, P5-R3
`@C205`, C25-B `@C206`, C26), so the batch ran again in its six configurations on
2026-12-15 at `89b4adc3f1`: 159 cells, the first two batches' with the third column's 11
and `design/d03` (P5-G6).

| Configuration | Right, of 159 | Not right |
|---|---|---|
| the interpreter, store checks on | 159 | — |
| `--native`, `--native --ship` | 159 | — |
| the browser (`--html`) | 159 | — |
| the store checker (`LOFT_OWN_ORACLE=check-records`) | silent on 159 | — |
| `--width 32` | 155 | `cost/t01`, `t06` (`float` is single there), `cost/t05` (its numbers pass 2³¹ and answer null, `types.md`, @C85), `cross/x18` (a 64-bit conversion, refused by C26 as ruled) |

The browser column of the earlier batches measured nothing: node could not load the
browser, and every cell's output was the loader's error.  This is its first reading;
`one.sh` now compares the END of the page's joined output, which also holds a cost cell's
timing line.  `cost/t01` finishes on the interpreter under the store checks, where it ran
out of time before.

Eight cells were restated to rulings made since they were written, each answer computed
again by hand: `use/u08` (a hook is written `operator drop`), `value/v06` and
`everywhere/e04` (@C194: no `=` on a parameter or a loop variable; `t += "new"` and a field
write stay), `docs/k02` (`fn OpAdd` is refused, `(Op-Std)`), `use/u11` (`(Op-Compound)`:
`e += d` writes the element, `11 12 23`), `cost/t05` (a plain enum takes no `operator
compare`, @C204), `design/d02` (`(Col-Key)`'s refusal), `resolve/r01` (C124's answer,
§ Found on the way).

**The third column** — what P5-R1 held back until it was built — is the `third/` cells,
each answer computed by hand.  Each answers so in every configuration; one defect, P5-D11,
was fixed on the way:

- a link to a part of a value-struct parameter writes the callee's copy (`th01`);
- a record update built from the parameter, and the parameter written after it, are three
  values apart (`th02`);
- a bounded generic's `T` met by a value struct, in this source and in a library, copies
  each argument (`th03`, `th05`);
- a value struct with hooks: without `operator copy` a writing parameter is refused
  (`th04`, `(H-Copy-Refuse)`), with one the copy takes its lease (`th04b`); a hook's own
  `self` is the value itself (P5-D11);
- a generator holds its own copy (`th06`), and a lambda that writes a captured parameter
  writes the callee's (`th07`);
- an element and a field handed to a plain parameter keep their values, handed to `&` are
  written (`th08`); a chain of methods that write `self` each write their own copy (`th09`);
- a parameter that is only read is not copied: `LOFT_TRACE_PARAM_VALUE_COPY` says `p views`
  (`th10`);
- whether `(R-ValueLocal)` drops its gate is P5-N1: diagnosed, and left until a workload
  routine declines for it.

P5-G6, the gap the rules left open, is ruled and built (`@C207`); its matrix found three defects, fixed (P5-D12 to D14), and one gap the rules cannot settle yet (P5-G7, loft#2917).

## What waits on the build

The owner, 2026-12-07: *"I do not want to run ahead of the implementations too much. We
will miss cases in probes when we do that."*  The rule is in the plan
([README.md § In-plan policy](README.md#in-plan-policy)); this is what it holds back
here, and why each item cannot be probed today.

Twelve of the 98 cells stated a ruling the build did not have.  Every ruling is built now
and the twelve answer as ruled ([§ The re-run](#the-re-run-on-the-builds)); the table keeps
what each held back:

| Ruling | Stated by | Cannot be probed until it is built |
|---|---|---|
| P5-R1 — a value struct is a value everywhere | `value/v01`–`v03`, `design/a02`, `everywhere/e02`, `e03`, `e05b`, `e09` | built (`@C198`) and crossed: [§ The re-run](#the-re-run-on-the-builds); `(R-ValueLocal)`'s gate is P5-N1 |
| P5-R2 — the declaration is a plain enum's order | `design/b01`, `b03`, `b07`, `b09` | built (`@C204`); crossed: a nullable enum, a keyed collection's range, a library's generic, an enum of another source, the refusal's text |
| C20 — an operator's operands are `const` | built (P5-R3, `@C205`, `(Op-Const)`) | crossed: `a07`, `a08` linear, and what the refusal reaches ([§ An operator's operands](#an-operators-operands-p5-q2)) |
| P4-R1, C17 — the whole write to a view; the update in place | `probes/p4-record-update/view/view_matrix.py` (60 of 84 as ruled) | [p4-record-update.md](p4-record-update.md) |

**Done on the branch that built the rulings** ([§ The re-run](#the-re-run-on-the-builds)):
each cell that states a ruling turned right, none that was right turned, and the third
column is crossed.  Run again at `960e00e1cf` (2026-12-16, after C13's loop and field-link
steps): 159 of 159 on the interpreter with the store checks, `--native` and the store
checker; `--width 32` the same four as ruled.  When the builds reach `main` the batch runs
once more there.  The next
pass — P17, by the owner's order of 2026-12-07 — may start.

## Not crossed

- **Whether B (P5-Q1) lifts `(R-ValueLocal)`'s gate** as its text implies: it waits on
  the build.
- **Captures beyond a value struct**: met while probing P5-R1 and left for the closures
  pass (P17) — a captured tuple written in a lambda stays the lambda's own where a captured
  scalar's write lands in the outer name, and a lambda that reassigns a captured scalar
  reads the outer's later write on its next call.
- **The store checker on `mk().hs[1].n`** (`dd/c06`, `V { hs: vector<H> }`): the run is right, and
  the checker names the `V` the caller mints in its buffer before the call (`OpDatabase`) as
  released without its hook.  The callee never fills that buffer: it mints a store of its own,
  so the caller's record is empty and never written.  A false finding over a wasted mint; no
  program in the suite has the shape.  It holds where the callee answers a LOCAL and the answer
  is only read (`len(mk().hs)`, `mk().hs[1].n`, in a loop too); a bound answer (`r = mk()`) and a
  literal tail mint nothing and are silent.  Still so at `960e00e1cf`; the read position's
  buffer is what loft#2917's read clause rewrites, so it is read again when that lands.
- **Why the C compiler inlines an operator in one program and not in another**
  (P5-N1): read from the binaries' symbols, not from the compiler.
