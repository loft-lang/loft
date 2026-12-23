<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 — quiet answers: where a program answers and its text does not say why

A subject of its own, beside the family passes.  [@PLN251](../251-front-end-in-strata/README.md)'s
rulings R1 to R6 (owner, 2026-12-18) rest on one sentence: *a programmer can see what the
program does* — which function a call reaches, what type a value has
([GOALS.md § No gun](../../GOALS.md#no-gun-to-shoot-yourself-in-the-foot-with)).  Those rulings
cover call resolution and the conversions into `boolean` and `character`.  This page asks the
same question of the rest of the definition: **where else does a program get an answer that no
word at the site asks for?**

| Candidate | The quiet answer | The rule that gives it | Status |
|---|---|---|---|
| Q28 | a default that reads a field declared below it reads storage nothing wrote: 0, an empty vector, or a null inside a non-null type | `(F-Default-Field)` | ruled B (2026-12-22): a default reads a field above it or one with no default, through computed fields too; anything else refused where declared; built |
| Q29 | a plain enum is its variant number wherever an integer is expected — at some positions, and refused at others | `(C-Var)`, `(Op-EnumNum)` | ruled B (2026-12-22): a plain enum is a number only by `as`; two values of one enum still compare and order; built |
| Q30 | a value that is not there is "less than" every value, a sum that overflowed included | `(E-NullArg)`, `(E-Uncomp)` | ruled C (2026-12-22): the order kept, `ordering-of-a-nullable` warns at the site; built |

None of the three is a defect.  Each is a WRITTEN rule, and the interpreter and the C backend
keep it alike in every cell below, so each is a question of meaning
([README § In-plan policy](README.md#in-plan-policy)).  Nothing is built here: a ruling goes to
the builder stream with the cells that state it.

**Measured** 2026-12-18 on `laptop-superinstructions` at `bad793d9d`, a debug build, on
`--interpret` and `--native`.  Every probe carries what it prints today in its header, and
[`probes/quiet-answers/check.py`](probes/quiet-answers/check.py) runs all sixteen on both
backends in half a minute (16 of 16 as stated on `43663810f0`; a bent expectation reads
`MOVED`).  Q28's and Q30's rulings are built; Q29's alternatives are run by a prototype behind a
switch (§ Q29), not built.

## Q28 — a default reads a field its own default has not filled

`(F-Default-Field)` fills the omitted fields "in declaration order, with `$` bound to the
record as it stands".  LOFT.md says what that means for a read of a field below:
`struct S { a: integer = $.b, b: integer = 2 }` gives `a = 0`, "declare the field being read
first".  So one declaration answers three ways by where `b` stands and who writes it
([`d01`](probes/quiet-answers/d01_a_default_reads_a_field_below_it.loft)):

| `a: integer = $.b + 1` with `b: integer = 2` | `a` |
|---|---|
| `b` declared below, left to its default | 1 |
| `b` declared above | 3 |
| `b` declared below, supplied at the construction | 3 |

"As it stands" is storage nothing has written, and what it reads depends on the type
([`d02`](probes/quiet-answers/d02_what_an_unwritten_field_reads.loft)):

| The field read too early | Reads | What that value is |
|---|---|---|
| `integer`, `u8`, `float` | 0 | a number nobody wrote |
| `integer?` | 0, and `== null` is false | a PRESENT 0 where "not there yet" would be null |
| `boolean` | false | |
| `text`, a plain enum | null | a null inside a non-null type |
| `character` | the empty character | |
| `vector<integer>` | empty (`len` 0) | |
| a struct | its fields as 0 | |

An `init` field that reads a `computed` field below it goes further
([`d04`](probes/quiet-answers/d04_an_init_reads_a_computed_field_below.loft), measured
2026-12-22 on main eb6c43efab and on tuxedo-loft2 5ee3652d32): `a: integer init($.b * 5)` above
`b: integer computed($.c)` stops the interpreter with "Write to read-only store" and answers
`null` in a non-null `integer` on the C backend.  With `b` above `a` both backends answer 15.
B refuses it where the struct is declared, so neither answer is reachable.

The parameter's twin of the same sentence does not compile: `(F-Default)` binds a default to
the EARLIER parameters, and `fn two(n: integer = m, m: integer = 2)` is refused, `Unknown
variable 'm'` ([`d03`](probes/quiet-answers/d03_a_parameter_default_refuses_it.loft)).  And the
compiler already collects which default reads which field: a cycle (`a = $.b, b = $.a`) is
refused as `circular init dependency` (`check_circular_init`, `src/parser/definitions.rs`).

| | The rule | `d01`'s first row | What a programmer has to know |
|---|---|---|---|
| A | as now | 1 | the order of the fields, and what unwritten storage reads for each type |
| B | a default reads only a field ABOVE it, or one with no default (every construction writes that one first); any other read is refused where the struct is declared, naming the field to move | refused | nothing: what compiles reads a written field |
| C | defaults run in the order they read each other, a cycle refused as today | 3 | that two defaults with side effects run in an order the declaration does not show |

**Recommended: B.**  It is the parameter's rule, so the two kinds of default read alike: *a
default sees what stands above it and what the caller wrote.*  C answers more programs, but it
is an order the reader has to derive, and the fields' own order stays visible elsewhere
(`(F-Render-Fields)` prints in declaration order), so "the order does not matter" would be half
true.  **Cost, counted**
([`default_census.py`](probes/quiet-answers/default_census.py), the text of `default/`, `lib/`,
`selfhost/`, `examples/`, `tests/` and the suite): 10,686 structs, 8 with a `$` read in a
default, three reads of a field below — two of a field with no default, which B keeps, and
one that is the refused cycle already (`attic/scripts/72-parse-error-caveats.loft`).  No
program changes.  The published libraries and the games (re-counted 2026-12-22): 1,479 structs, no
`$` read in any default.

**Ruled B (2026-12-22), built.**  The walk goes through computed fields: `a: integer computed($.c)`
above `b: integer init($.a)` with `c: integer = 7` below would read `c` unfilled, so `b` is
refused naming `c` "through `a`"; a computed field's own reads stay free, since a read of it
after construction sees every field filled.  A `$` used whole (an argument, a method's receiver)
reads the field being filled, so it is refused too — no program has one.  The rule:
`(F-Default-Field)`; the cells: `loft-suite/rules/calls/F-Default-Field/a-default-that-reads-a-field-filled-after-it-is-refused.loft`
(eight refused shapes, falsified at eb6c43efab) and `a-default-reads-the-fields-filled-before-it.loft`
(the shapes that stay, with their values).  Re-counted at the build over the tree, the suite and
the published libraries: the cycle above is the only program refused.

## Q29 — a plain enum is a number where an integer is expected

`(C-Var)` holds, in a parenthesis, "plain `Enum ⤳ Integer` tag", and `(Op-EnumNum)` numbers the
variants in declaration order from 1.  With `enum Kind { Hot, Cold, Mild }` and `k = Cold`
([`e01`](probes/quiet-answers/e01_an_enum_where_an_integer_stands.loft),
[`e02`](probes/quiet-answers/e02_the_same_pair_refused.loft),
[`e05`](probes/quiet-answers/e05_an_inferred_local_refuses_it.loft)):

| Taken, `k` is 2 | Refused |
|---|---|
| an argument for `integer`, `integer?`, `u8` | an argument for `float`, though `(C-Num)` widens an integer to one |
| `k + 1`, `1 + k`, `k * 10`, `-k`, `c += k` | `k + t` for two different enums |
| `k < 3` | `k == 2` |
| `n: integer = k`, a field in a literal, `s.n = k`, a return | `n = 0; n = k` |
| `[k, k]` as `vector<integer>`, `v += [k]`, `v[k]`, `0..Mild` | `k: Kind = 2`, an argument for `Kind` from 2 |

So the pair `Kind`, `integer` has two answers by the operator (`<` against `==`) and by how a
local was declared — the shape @PLN251 step S5 found for `boolean`, and against the sentence
its step S7 rests on: *a pair of types has one answer, whatever the store*.  One store parts
the backends, the seam S7 lists: `q.n = k` into an `integer?` field stores 2 on the interpreter
and the C backend does not carry the program
([`e04`](probes/quiet-answers/e04_an_enum_into_a_nullable_field.loft)).

**The number starts at 1**, because 0 is the enum's null (`(L-Enum)`).  A table with one row a
variant, indexed by the variant, reads its SECOND row for the first variant and null for the
last ([`e03`](probes/quiet-answers/e03_an_enum_as_an_index.loft): `first:cold last:null`).
C, Rust's `as usize`, Java's `ordinal()` and Go's `iota` count from 0 (their definitions; not
run here), so the idiom a programmer brings is off by one and nothing at `names[k]` says a
conversion happened.

| | The rule | `plus(k)`, `k + 1`, `names[k]` | `k < Mild`, `a <=> b`, `sort` |
|---|---|---|---|
| A | as now | 102, 3, `cold` | as now |
| B | a plain enum becomes an integer only by `as integer`; `(C-Var)` loses its parenthesis | refused, naming `k as integer` | as now: `(Op-EnumNum)` orders two values of ONE enum, no integer involved |
| C | as B at an operator and an index, taken at a store | 102, refused, refused | as now |

**Recommended: B.**  `as integer` is the spelling `(Op-EnumNum)` already defines, and `==`, the
float slot and the inferred local already ask for it: B gives the pair one answer.  With the
`as` written, `names[k as integer]` is still off by one, but the reader sees a number being
made and the rule that says which.  C keeps the two answers: `n: integer = k` taken and `k == 2`
refused, and `e04`'s store into an `integer?` field still parts the backends.

**Cost, counted** 2026-12-22 on tuxedo-loft2 at `43663810f0`
([`q29_prototype.patch`](probes/quiet-answers/q29_prototype.patch) with `LOFT_Q29_CENSUS=1`,
[`q29_census_agg.py`](probes/quiet-answers/q29_census_agg.py)): 5,226 programs — the tree, the
language suite, the published libraries and the three games — every one reaching the second
pass, 495 sites where a plain enum becomes an integer, each counted once:

| Where | Sites | Under B |
|---|---|---|
| an operator over two values of one enum (`a == b`, `d > North`) | 478 | kept: no integer is in the text |
| a written `as integer` | 10 | kept |
| an argument, a declared bind | 6 | refused: three suite cells that state this conversion (`Disp-Specific` `cv5`, `C-Var`, `T-Sub/1932`) |
| `k + 1`, `-k`, `c += k`, `v[k]`, `[k, k]`, `0..Mild`, a return, a field | 0 | nobody writes one outside these probes |

**The alternatives, run.**  The same patch with `LOFT_Q29_RULE=B` or `C` refuses an implicit
conversion where each rule would, everywhere but an operator over two values of one enum and a
written `as`.  On `e01`, B refuses all twenty conversions and C the eight at an operator, an
index and a range; `e04` is refused under B and still parts the backends under C.
[`e06`](probes/quiet-answers/e06_every_position_with_as_integer_written.loft), `e01` with the
conversion written, answers what `e01` answers today under A, B and C on both backends — with
one spelling to learn: a `u8` slot takes `k as u8`, since `k as integer` into it is a narrowing.
Over the 309 programs with a conversion of their own, B refuses only the three cells above (a
reference receiver, `self == Red` with `self: &Colour`, is one enum too; the prototype missed
it), and C refuses none.

**Ruled B (2026-12-22), built.**  `as` is the one conversion of a plain enum into an integer:
`Parser::convert` and `can_convert` take it only where the program asks — an `as`, or an
operator over two values of one enum (a `&E`, an `E?`, and a `never` beside one count as that
enum, so `v > Unknown` after an unknown name adds no second error).  Every refusal names the
cure, `as integer` (`as u8` for a `u8` slot), at the argument, the operator, the return, the
declared local, the field, the element, the index and the overload set.  `e04` is refused on
both backends now, its split gone.  The rule: `(Op-EnumNum)`, with `(C-Var)`'s parenthesis
removed; the cells: `loft-suite/rules/operators/Op-EnumNum/a-plain-enum-is-a-number-only-where-as-says-so-refused.loft`
(fifteen positions) and `a-plain-enum-is-a-number-where-as-says-so.loft` (the same positions
with `as`, and the same-enum forms that stay); the three cells that stated the old conversion
write `as integer`.  Re-checked at the build over all 5,226 programs against `17a200647d`: only
those three cells and `tests/scripts/36-parse-errors.loft` changed, the last by the second
error the `never` operand now avoids.

## Q30 — a missing value passes every "less than" test

`(E-NullArg)`: null is contagious in arithmetic, `==` is definite, and an ordering "places null
at the LOW extreme".  It is uniform over `integer`, `float`, `text` and `character`, and was
made so on purpose (`D-op-null-1`,
[formal/operational-history.md](../../formal/operational-history.md)).  What it answers
([`n01`](probes/quiet-answers/n01_null_orders_below_every_value.loft)):

| Program | Answer |
|---|---|
| `p.age < 18` for a person with no age | true — and `p.age >= 18` false |
| `x - 3 < 0` with `x` null | true, though `x - 3` is null |
| `big + 1 < 3` with `big` the largest integer; `7 / 0 < 3` | true, true: `(E-Uncomp)` makes both null, in a non-null `integer` |
| `[5, null, 2]` sorted | `[null,2,5]` |

The rules agree with each other: after `if y < 3` the value is still `integer?`, so the
compiler knows the test proved nothing about null
([`n02`](probes/quiet-answers/n02_an_ordering_proves_nothing_about_null.loft)).  The quiet part
is the turn: arithmetic carries "this could not be computed" along as null (@C80, the
spreadsheet model), and the first ordering test turns it into a definite yes.  A spreadsheet's
`#DIV/0! < 3` stays an error.

| | The rule | `p.age < 18`, no age | `p.age >= 18`, no age | A sort |
|---|---|---|---|---|
| A | as now | true | false | null first |
| B | an ordering with a null operand is false both ways (IEEE's NaN, SQL's unknown) | false | false | needs a rule of its own; `!(a < b)` is no longer `a >= b` |
| C | A's meaning, and an ordering operator with a `τ?` operand WARNS, naming the cure: `p.age ?? 0 < 18`, or a test first | true, with the warning | false, with the warning | null first, no warning: a sort is not an operator at the site |

**Recommended: C.**  B moves the quiet answer to the other branch and breaks the total order.
C keeps the meaning that was ruled and makes the site say it, the way a nullable stored into a
non-null slot already warns (`(N-Store)`) and a nullable in a format hole does (ruling W in
this plan).  It does not reach the overflow row: there the null sits in a non-null `integer`,
and no type at the site shows it.

**Cost, counted 2026-12-22** on tuxedo-loft2 @ a4820a70b1
([`q30_census.patch`](probes/quiet-answers/q30_census.patch),
[`q30_census_agg.py`](probes/quiet-answers/q30_census_agg.py)): 4,651 programs, each site
counted once.  C warns at 192 of 26,914 ordering sites (0.7 %); 77 of them are in code that is
not a test of null itself:

| Corpus | Orderings | With a `τ?` operand |
|---|---|---|
| loft in loft (`selfhost/`, `lib/loft_*`) | 17,370 | 38 |
| the published libraries | 4,650 | 18 |
| moros | 132 | 10 |
| tile-world-game | 1,392 | 4 |
| the standard library (`default/`) | 71 | 4 |
| the in-tree libraries | 111 | 1 |
| the language suite and `tests/` | 2,905 | 115 |
| installed registry releases the games use | 283 | 2 |

The shapes: an element read (`v[i] < x`, which `(N-Index)` types `τ?`), a field declared
`τ?`, and a call that answers `τ?` (`inner.find("://") >= 0`).  The standard library's four
are its sort's `keys[j] < keys[i]`, where only the library can act on them.

## Q31 — a lambda that calls the name it is assigned to

`fact = fn(n: integer) -> integer { … n * fact(n - 1) }` reads as recursion.  When `fact` is
not bound yet the call is refused, and the message names the cure, a file-scope `fn`
(P17-G2; [`r01`](probes/quiet-answers/r01_a_lambda_calls_its_name_before_it_is_bound.loft)).
When `fact` was bound once before, even to a placeholder, the line compiles and the lambda
calls the placeholder: `(L-CapHeap)` keeps what the name held at the build.  `fact(5)` answers
0 and `fib(10)` answers 0 on both backends, and nothing warns
([`r02`](probes/quiet-answers/r02_a_lambda_calls_its_name_bound_before.loft)), though the
refusal says a lambda "cannot call the variable it is being assigned to".  Python,
JavaScript and Go answer 120 and 55.  The same shape written to wrap the previous function,
`log = fn(s: text) -> text { log("[x] {s}") }`, wraps it in loft and recurses in Python
([`r03`](probes/quiet-answers/r03_a_lambda_wraps_the_function_its_name_held.loft)).  So the
line does not say which of the two it means.

**Counted** (a scan of every lambda bound to a name, both forms, an upper bound): 2,061 in the
tree, the language suite, the 13 library repositories and the consumers; none calls its own
name outside these probes and P17's `i09`.

| | Rule | `r01` | `r02` | `r03` | The corpus |
|---|---|---|---|---|---|
| A | as now | refused | `0 0` | wraps | nothing changes |
| B | inside `name = fn …`, `name` is the function being defined (OCaml's `let rec`) | `120` | `120 55` | endless recursion | nothing changes |
| C | a lambda that calls the name it is assigned to is refused, bound or not, in `r01`'s words | refused | refused | refused; `base = log` runs | nothing refused |

C's cures run today: a file-scope `fn` answers 120 on both backends, and `r03`'s `base = log`
answers what the wrapper does.

**Ruled C (2026-12-22), built.**  `(L-CapSelf)` in [closures.md](../../formal/closures.md): a
lambda built on the right-hand side of `name = …` does not capture `name` where it is the name's
first binding or a rebinding of a function value, and a call or a read of it there is refused,
naming a file-scope `fn` for recursion and `base = name` for a wrapper.  A rebinding of a data
value is not refused.  `r02` and `r03` are now refused; the suite cells are under
`closures/L-CapSelf/` (the refusal at every form and depth, and what the rule leaves running).
Re-checked at the build over the 5,226 programs of Q29's census against `1989494a32`: no
program's errors change.

## Q32 — a lambda assigned to a field that it calls

`(L-CapSelf)` refuses `fact = fn(n) { … fact(n - 1) }` for a local.  The same shape on a field,
`h.f = fn(n) { … h.f(n - 1) }`, compiles and recurses: the lambda shares `h`'s record
(`(L-CapHeap)`), so `h.f` inside reads the field when the lambda runs, and by then it holds the
lambda itself.  `fact(5)` is 120, and the shape written as a wrapper recurses too, the earlier
function gone ([`s01`](probes/quiet-answers/s01_a_lambda_assigned_to_a_field_it_calls.loft),
both backends).  Python answers both lines the same way.  Under every alternative a wrapper on
a field names its base as a file-scope `fn` (`h.f = fn(s) { base("[x] {s}") }` runs); the
Python spelling `old = h.f` is refused already, since a closure read from a field may only be
called where it is read, and so is storing a closure held in a local into the field.  A vector element cannot hold a
capturing lambda, so the field is the only other place the shape can be written.

**Counted** (a scan, an upper bound): 111 lambdas assigned to a field in the tree, the suite,
the 13 library repositories and the consumers; none calls the field it is assigned to.

**A defect beside it, whichever way Q32 is ruled (fixed with the ruling, below).**  A record whose field holds a lambda that
captures the record is never freed: `h.f = fn(n) { n + h.x }` leaks `h` with no call of `h.f`
in it, `o.h.f` capturing `o` leaks `o`, two records each holding a lambda that captures the
other leak both, and in a loop one record leaks each pass (both backends).  The frame's release
of `h` waits on the adopting closure record (`free_unless_record_built`), and that record lives
inside `h`.  `(L-CapOwn)` gives the release to the frame, since a record written into a field
of the frame's own holder does not leave it, so it is a defect, not a question.  B would refuse
two of these shapes and leave the mutual pair, so the decision does not cure it.

| | Rule | `h.f(5)` | the field wrapper | The corpus |
|---|---|---|---|---|
| A | as now: a field is read when the lambda runs (`(L-CapSelf)` names the boundary) | `120` | recurses | nothing changes |
| B | refuse it as for a local: a lambda on the right of `place = …` that reads `place` | refused | refused; the wrapper names its base as a file-scope `fn`, which runs (`old = h.f` is refused already: a field's closure is called only where it is read) | nothing refused |
| C | the lambda reads the field as it was at the build | `0` | wraps | nothing changes; a capture of a record no longer reads it as it stands, against `(L-CapHeap)` |

**Ruled A (2026-12-23), built.**  `(L-CapSelf)` in [closures.md](../../formal/closures.md) says
where it stops: a field is no name, so `h.f` inside the lambda reads the field when it runs, and
a wrapper on a field names its base as a file-scope `fn`.  The cell is
`closures/L-CapSelf/a-lambda-assigned-to-a-field-reads-the-field-when-it-runs` (both nested
depths, a wrapper, a field written after the build).  The holder leak is fixed with it:
`(L-CapOwn)` now says that a record built in a field of a struct whose release leads back to the
capture's is left behind, so it lets go of the capture and the frame frees the store.  This
covers the struct itself, a ring of two or three, a nested field, a build in an `if` or a loop,
and an early `return`.  The cell is
`closures/L-CapOwn/a-record-in-a-field-of-what-it-captured-is-released-by-the-frame`, and
`LOFT_NO_HOSTED_CAPTURE_RELEASE=1` brings the leak back, which the checker reports.

## Checked, and one rule

| What | The rule | Finding | Probe |
|---|---|---|---|
| a condition (`if`, `!`) over every type | `(E-Truthy)` | "is it there?" alike: 0, `""` and an empty vector are there, only null is not, a boolean must also be true | [`k01`](probes/quiet-answers/k01_a_condition_asks_is_it_there.loft) |
| null in arithmetic; overflow; `/ 0`; float `inf` and NaN | `(E-NullArg)`, `(E-Uncomp)` | null carries; an integer that cannot be computed is null; a float keeps `inf`, its NaN reads null | [`k02`](probes/quiet-answers/k02_null_and_what_cannot_be_computed.loft) |
| arithmetic on a narrow integer | `(E-Uncomp)` | `u8 + u8` is an integer (300); into a `u8?` it is null | [`k03`](probes/quiet-answers/k03_a_narrow_integer_computes_wide.loft) |
| a template's target type by position | `(F-Target-Pos)` | built at every typed position; the rule's LIST is short by eight that the compiler keeps: a field assignment, an element, an append, a `yield`, a parameter default, a field default, a `match` arm, the right side of `??` | [`k04`](probes/quiet-answers/k04_every_typed_position_builds_the_target.loft) |

The last row is a wording item for `formal/formatting.md`, not a question: the rule's first
sentence ("every position that has one") is what the compiler does, and its list wants the
eight positions with `k04` as their cell.

## Not looked at

- An operand count for Q29 (above).
- A struct-enum beside an integer, and an enum through a generic's `T`.
- Text against a number, `character` arithmetic, and collections compared with `<`.
