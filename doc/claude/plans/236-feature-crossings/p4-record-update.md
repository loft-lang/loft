<!-- Copyright (c) 2026 Jurjen Stellingwerff -->
<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->

# P4 — record update: what the copy costs, and the decision it asks for

The record update of @PLN236's fourth family — `d = Unit { hp: 0, ..u }`, `(E-Record)` with
`(B-Copy)` — examined for its DESIGN before its crossing batch: the update is defined as a
copy, and the idioms it was added for end their base at the update.  Nothing in loft was
changed.  Measured on `tuxedo-loft2` at `a441a9105`, the defect also on `main` at
`0526fcd0e`; probes in [probes/p4-record-update/cost/](probes/p4-record-update/cost/), run
with `probes/p3-field-links/run_probes.sh` on the interpreter with the store checks on,
`--native` and `--native --ship`.  The crossing batch (the update against the other
families and the configurations) was held until P2 was built (owner, 2026-12-03) and was
run on 2026-12-07 on `main` at `405faba78`: [§ The crossing batch](#the-crossing-batch).
It put one question to the owner — what a whole write to a view means, ruled the same
day (P4-R1) — and adds two conditions to C17's rule.

- [The reading](#the-reading)
- [The use cases](#the-use-cases)
- [What exists](#what-exists)
- [The alternatives, validated](#the-alternatives-validated) — ruled: in place where the answers are the same
- [The crossing batch](#the-crossing-batch) — 81 cells, 78 right on every configuration
- [The whole write to a view](#the-whole-write-to-a-view--ruled-p4-r1) — **ruled: a plain name rebinds, only `&` writes its place**
- [The literal that reads its target](#the-literal-that-reads-its-target-p4-d2) — a silent wrong answer on `main`
- [What of the in-place form is built](#what-of-the-in-place-form-is-built)
- [Found on the way](#found-on-the-way)
- [The re-run on the build](#the-re-run-on-the-build) — 148 of 148 cells, the view matrix 84 of 84
- [Not crossed](#not-crossed)

## The reading

`T { f: e, ..base }` means `d = base; d.f = e;` — a whole copy, then the named fields
written, each reading the base (`(E-Record)`, LOFT_DATA.md § Structs).  That is the right
meaning when the base lives on: a variant made from a template, a snapshot before a change.
It is also the spelling of three idioms in which the base ENDS at the update, and there
the copy is paid for nothing:

| Idiom | The program | What it pays today | Its in-place form, by hand |
|---|---|---|---|
| the target is the base | `u = Unit { hp: u.hp + 1, ..u }` | TWO copies of the record: 4.1 µs for 80 KB, where a fresh `d = Unit { .., ..u }` pays one (1.9 µs) | a field write: under the timer's resolution (`t01`) |
| the reducer | `fn step(s: State) -> State { State { tick: s.tick + 1, ..s } }`, called `s = step(s)` | one copy a step: 2.0 µs for 80 KB | a `&State` parameter: under the resolution (`t04`) |
| the persistent insert | `Tree { left: ins(t.left, k), ..t }`, called `t = ins(t, k)` | the tree, copied at every insert: 46, 174, 680, 2,797 ms for 500, 1,000, 2,000, 4,000 keys — quadratic | a `&Tree?` slot: 0, 0, 0, 1 ms (`t05`) |

Ship tier; the interpreter gives the same shape (6,592 ms against 62 ms at 4,000 keys).
Every answer is right on the three configurations and the store checker is silent: this is
a cost nobody is told about, not a wrong answer.  No diagnostic names it.

Where the OLD value is kept beside the new one — OCaml's persistence, OCAML_BAR tier E,
listed there as not measured — the copy is the meaning and it is paid in full: a node put
in front of a list of n with the old list kept costs 50 ns a node (1,016 ms for 200 of
them at n = 100,000, `t09`), where giving the old list up moves it and costs nothing.  The
loft spelling that shares exists and is ordinary: nodes in one vector, children by index,
an insert copies the path (`e12`).  It keeps all 4,000 versions of the 4,000-key tree in
1 ms and 60,767 nodes, where the update form keeps one version in 2,688 ms (`t12`).

## The use cases

Twelve programs, each right today on the three configurations (`u01`–`u12`), and the
in-place form of the five that end their base, written by hand and answering the same
(`h01`, `h02`, `h04`, `h05`, `h08`):

| Use case | Today | In place in a frame (U3) | In place across a call (U4) | The update consumes its base (U6) |
|---|---|---|---|---|
| `u01` the target is the base, a local | two copies | none (`h01`) | none | none |
| `u02`, `u03` an element, a field, updated from itself | a copy | none (`h02`); a view bound before reads the new record either way | none | none |
| `u08` the named fields read the base (a swap, a rotation) | a copy | none, the fields computed before any is written (`h08`) | none | none |
| `u11` a link to the local, then the self-update | a copy; the link reads the new record | none; the same answer | none | none |
| `u04` the reducer | a copy a step | as today | none (`h04`) | none, if the call moves its argument |
| `u05` the persistent insert | the tree at every insert | as today | none (`h05`) | none, the same |
| `u06` the base is read afterwards | a copy, meant | as today | as today | **refused** |
| `u07` one template, many variants | a copy each, meant | as today | as today | **refused** at the second variant |
| `u10` `T { ..u }`, a snapshot | a copy, meant | as today | as today | **refused** |
| `u09`, `u12` the old version kept | a copy, meant | as today | as today | **refused** |

## What exists

`cost/update_census.py` over 7,012 `.loft` files (this repository with the compiler
written in loft, the suite, the core libraries): **116 record updates.**  Fourteen are in
code that does work — eleven in the self-hosted compiler, three in the examples.
Thirteen keep their base: three snapshots with no field named (`Vars { ..vars }`), eight
copies of a position out of a definition, two variants of a template.  The fourteenth
copies a keyed entry with one field changed and adds it back under its key
(`examples/front_end.loft`): its base ends one statement later, which no alternative below
reaches, and its in-place form is the field write through the view it already holds.
Twelve updates
have their target as their base and eight are a function's result built from its
parameter: all twenty are the tests and probes of the rule itself.  The core libraries
have none.  So the form is used today as the copy it is defined as, and the three idioms
of [§ The reading](#the-reading) are written by nobody yet — they are what a programmer
from OCaml, Elm or Rust writes first.

One part of the language has already chosen: **for a type with a scope-end hook the
update MOVES its base.**  Reading the base afterwards is refused (`d04`,
`read-after-move`), and the reducer over such a type is refused (`d05`,
`copy-of-droppable`).  LOFT_DATA.md says of every update that the base keeps its value.

## The alternatives, validated

| | Alternative | Validated | Where it stops |
|---|---|---|---|
| U1 | by design: an update is a copy.  The docs say what it costs and name the in-place spelling; tier E of the OCaml bar closes as "no, by design", naming the by-index form | today's behaviour: twelve use cases right; `e12`, `t12` | the three idioms stay 2 copies a step, a copy a step and quadratic, and nothing says so |
| U2 | an `advice` where the target is the base, naming the field write | the site is syntactic; it reports on none of the fourteen updates in working code | a compiler that can prove the copy wasted can leave it out (U3); the reducer and the tree are not reached |
| U3 | **in a frame**: where the target of the statement is the base — a local, an element, a field, by a place with no effect of its own — the named fields are computed, then written into the base; nothing is copied | by hand `h01`, `h02`, `h08`: the same answers on three configurations; a view (`u02`) and a link (`u11`) read the same; a hook type comes out right where it is wrong today (`d01`–`d03`) | not across a call: the reducer and the tree stay |
| U4 | **across a call**: a function whose every result is an update of ONE parameter, or a fresh value, has a second form that takes the caller's record; a call that stores the result back into its argument uses it, every other call the form of today | by hand `h04`, `h05`: the same answers; 0 and 1 ms where the update form takes 16 and 2,797 | a second form of a callee, which the compiler does not have (C13 asks for one too); the old version kept (`u12`) is a copy as today |
| U5 | shared nodes, counted at run time — OCaml's own answer, and the only one that makes the kept old version cheap | **not validated**: nothing in loft counts the holders of a node; by hand the by-index form gives it with no count (`e12`) | run time on every node of every tree |
| U6 | Rust's meaning: the update consumes its base | it is the meaning for a hook type already (`d04`) | refuses five of the twelve use cases and thirteen of the fourteen updates in working code; changes `(B-Copy)` |

**Recommended: U3, with U1's sentence in the docs at once; U4 is the same rule one call
further and waits for the second form of a callee.**  The rule in one line: *an update
whose base ends at the update is written in place; where the compiler cannot prove that,
the code is today's.*  It changes no answer — the copy and the in-place write are told
apart only by the clock and by the hook that today runs wrongly — so it adds nothing to
the contract and takes nothing from it.  U2 falls away under it, U5 is a run-time cost on
every program for an idiom the by-index form already serves, and U6 breaks the uses the
form has today.

**Measured:** the answers of the twelve use cases and the five hand forms on three
configurations; the four timings on the ship tier and the interpreter; the census.
**The three items this page first listed as assumed, measured with the batch:**

- *U4's second form of a callee* is written by hand for seven shapes and answers as the
  update form does on every configuration: two exits that each update the parameter, an
  exit that returns the parameter itself, an exit that returns a fresh value, a
  composition of two such functions, a method, an exchange of two fields, and a function
  of two parameters, which is not admitted and keeps the copy (`inplace/s01`–`s07`); the
  parameter read after the call, written after it, aliased by a second parameter, and
  the result not stored back, each keep the copy and their answer (`inplace/i06`–`i10`).
  Still assumed: that the compiler can derive what the hand did, for every function the
  rule admits.
- *A named field that reads a CHILD of the base* has an in-place form, and it is not a
  temporary: a child read once whose own slot the update also names is MOVED between the
  slots — an exchange or a rotation permutes them and copies nothing.  No spelling in
  loft does that today: the update and the three-line exchange through a temporary both
  copy the children, 209 and 139 ms for 20 exchanges at the root of a 64,000-node tree
  and a quarter of that at 16,000 (`inplace/t01`, ship tier).  The form C17's builder
  must NOT take is the one the full literal already has, [§ The literal that reads its
  target](#the-literal-that-reads-its-target-p4-d2).
- *Why the self-update pays two copies*, read from `loft introspect`: the update is built
  in a temporary (`OpCopyRecord` of the base, then the field writes) and the temporary
  is then assigned to the target, a second whole copy; the temporary is held to the
  function's end.  That is the form for a target that is an element or a field, and for a
  local whose named fields read it: [§ What of the in-place form is
  built](#what-of-the-in-place-form-is-built).

**Ruled (owner, 2026-12-03): U3 and U4** — where the alternatives give the same answers,
the code is the fast one.  The cells that could have told a copy from an in-place write,
probed before the ruling was recorded: a closure holding the base reads the new record
either way (`x02`); a named field that leaves early leaves nothing half written, since the
fields are computed first (`x03`); and ONE cell does differ — a named field whose
expression writes the base (`u = Unit { hp: bump(u), ..u }`, `x01`): the base is read
before the fields run, so the write is not in the result today and would be in an in-place
one.  That case keeps the copy; the compiler has the fact (which callee writes which
parameter).  The rule and its two conditions:
[README.md § C17](README.md#c17--a-record-update-whose-base-ends-there-the-fast-code-no-decision).  Not built.

## The crossing batch

Run on 2026-12-07 on `main` at `405faba78`, where `@C181` (a bind copies) is built.
Nothing in loft was changed.  `probes/p3-field-links/run_probes.sh
probes/p4-record-update/<group>` runs a group on the interpreter with the store checks
on, `--native`, `--native --ship` and the static store checker; `--width 32` and the
browser were run beside it.

| Group | Cells | What it crosses | Result |
|---|---|---|---|
| `pair/` | 12 | a bind's copy (`@C181`) beside an update of its source: an element, a local, a field, the reducer, owned fields, a link and a bind together, a loop's previous value, a child, a chain of updates, a vector, a bind inside the callee | 12 right |
| `cross/` | 34 | a variant base (a local, a cast, through a call; a base typed as the enum is refused); a generic struct and a generic function; a `const` field; a keyed base, a keyed target and a link to a keyed element; a place return as base; a closure; `par`; `#width 32`; declaration order; a nested update; shorthand; a tuple member; `(E-Record)`'s order and once; a method; a comprehension; a loop variable; a `&` parameter's field; a match arm; a generator | 33 right since P4-G2 closed (`c06`); `c26` (a loop variable as target) answers against P4-R1: P4-D5 |
| `library/` | 7 | a library's records updated inside and outside it: public fields, a private field, a sealed type | 6 right; `l02` is P4-V1 |
| `inplace/` | 17, and a timing | what C17 still owed a cell: a field that reads a child of the base, a closure holding the base, the callee's second form by hand | 17 right |
| `docs/` | 11 | each sentence about the update in LOFT_DATA.md § Structs, the loft-write skill and OCAML_BAR H1 | 11 as the build answers; two sentences are stale (P4-L1, P4-L2) |

81 cells: 78 right, the same two refused and the same one wrong on the interpreter with
the store checks, under `--native`, `--native --ship` and `--width 32`; the static store
checker is silent on all 81; 20 of the 23 run as a browser page are right, the others
being `c26` and two literal cells of [§ The literal that reads its target](#the-literal-that-reads-its-target-p4-d2).

**The pairs are the guard C17's builder runs first.**  Two rules leave out a copy nobody
can see: `@C181` leaves out a bind's copy where the source is not seen changing, and C17
writes an update into its base where the base ends.  Each is right alone.  Together one
can break the other: an update written in place into a record that an elided bind still
names changes the bind.  The 12 `pair/` cells are that crossing; they are right today,
with the part of the in-place form that is built.

## The whole write to a view — ruled (P4-R1)

The commonest target of an update is its own base, and the base is often a name that is
a VIEW of a record living elsewhere: a loop variable, a pattern capture, a parameter.
What a whole write to such a name does is what C17's *"it changes no answer"* rests on,
and today it has four answers.

`view/view_matrix.py run [--native]` — 84 cells.  The name is a loop variable (over a
vector, over a hash), a capture, a parameter, a link or a `&` parameter; the write is a
literal, a literal that reads the name, an update with constant fields, an update that
reads the name, another variable, a call, a call that reads the name; the record with
and without a text field.  A cell prints what the name reads after the write and what
the place holds.  The two backends agree on every cell.

| The name | literal (also reading the name) | update, constant fields | update reading the name | variable, call |
|---|---|---|---|---|
| a link, a `&` parameter | writes the place | writes (`&` parameter: refused, P4-G1) | writes (the same) | writes |
| a parameter | rebinds, as `(F-ParamRebind)` says | **reads null afterwards** (P4-D3) | rebinds | rebinds |
| a capture | rebinds | **writes the place** | rebinds | rebinds |
| a loop variable | rebinds | **writes the place** | rebinds | **a store freed twice**, the run stops (P4-D4) |

A `&` name writes its place and a plain name rebinds — in every form but one.  The
update whose named fields do not read the base is written in place today
([§ What of the in-place form is built](#what-of-the-in-place-form-is-built)), and in
place means: into the record the name views.  So the copy form and the in-place form
give DIFFERENT answers when the target is a view.  C17's premise holds for a target that
owns its record and for a `&` name; for a view it does not, and the build shows it.

The rules state the meaning for one of the three views: `(F-ParamRebind)`, a whole write
to a parameter rebinds it locally.  For a loop variable and a capture no rule says:
`(I-Item)` calls the loop variable a view and speaks of "a write".

| | Rule | Validated | What it costs |
|---|---|---|---|
| W1 | **a plain name rebinds; only a `&` name writes its place** — `(F-ParamRebind)`, said of every view and every type | 36 of the 56 cells on a plain name answer so today, and a scalar loop variable does too (`for x in v { x = x * 2 }` leaves `v`); it is the object model of Java, Python and JavaScript — a field write reaches the element, an assignment does not | `for e in v { e = Unit { hp: 0, ..e } }` changes nothing in `v`; `never-read` says so only when `e` is not read afterwards.  6 cells change answer; the in-place update gains a condition |
| W2 | a whole write to a loop variable or a capture writes the place; a parameter rebinds | the update with constant fields does it today (6 cells) | a third kind of name beside the plain one and `&`; a scalar loop variable either follows — and a loop that uses its variable as a working value then writes the collection without a word — or is an exception; 24 cells change answer |
| W3 | a whole write to a loop variable or a capture is refused, the message naming `e.f = …` and `v[e#index] = …` — C# and Swift | not built; it can answer nothing wrong | refuses the working-value loops, which exist |

What exists (`view/loopvar_census.py` over 6,106 `.loft` files — this repository, the
suite, the libraries, the consumers): seven whole writes to a loop variable, each a
scalar or a text used as a working value (`x = x + 100`, `p = p + "!"`), five of them
tests of a rule.  No record loop variable is written whole anywhere.

**Ruled (owner, 2026-12-07): W1** — *"A plain name rebinds, only & writes its place."*
It was the recommendation: one rule for every type and every kind of name, the rule the
parameter already has in writing, the one most forms already follow, and it keeps `&`
the only spelling of "write the place" (P2-R1).  It was put to the owner because W1 and
W2 give different answers for one program a programmer will write:
`for e in v { e = Unit { hp: 0, ..e } }` leaves `v` as it was.

What follows from it, each with its cell:

- **The matrix is the guard**: `view_matrix.py` holds the ruling as its expectation —
  84 cells, **60 as ruled, 24 not**: the 6 that write a place through a plain name
  (P4-D5), the 2 that read null (P4-D3), the 12 that free a store twice (P4-D4) and the 4
  refused on a `&` parameter (P4-G1).  `cross/c26` expects `7 8 elf orc` and is not right
  today.
- **After the rebind the name is its own record**: a field write then reaches that
  record and not the element or the matched subject (`view/r01`, `r02`, right today); the
  element is written through a link (`view/r04`).
- **C17's first condition** reads: *the target is the base, and the target owns its
  record or is a `&` name* — a local that is not a view, an element, a field, a link.  A
  loop variable, a capture and a parameter keep the copy; a parameter is reached by U4,
  whose proof is the caller's.
- **A rebind nothing reads is told** (P4-L3): `for e in v { e = Unit { hp: e.hp + 1, ..e } }`
  now changes nothing by rule, and says nothing — `never-read` fires for the literal
  form and not when the new value reads the name (`view/r03`).  Under this ruling it is
  the mistake a programmer makes first, so the warning is part of the rule's build.
- **Owed with the build**: the rule in the chapters — `(I-Item)` and the capture's rule
  say of a whole write what `(F-ParamRebind)` says — its `@C` id, and these cells as
  suite cells under it.

## The literal that reads its target (P4-D2)

A full literal assigned to the record it reads — the exchange, the rotation and the
rebuild a programmer writes without `..` — answers wrong, silently, on `main`, the same
on the interpreter, under `--native` and `--width 32`, and for the two run there in the
browser; the store checker is
silent.  `literal/`, 26 cells, 8 wrong:

| The program | Expected | Answers |
|---|---|---|
| `a = Tree { key: a.key, left: a.right, right: a.left }` — a local, a field, an element (`a01`, `a07`, `a08`) | the children exchanged | the right child in BOTH slots; the left one is lost |
| `a = Tree { key: a.key, left: a.right, right: a.left.left }` (`a06`) | the grandchild `1` on the right | `5`, read through the slot written just before |
| `o = O { a: o.b, b: o.a }`, the fields structs stored in the record, with or without a vector in them (`b01`, `b06`) | exchanged | every field zero and every vector empty |
| `o = O { a: o.a, b: o.b }` — each field into its OWN slot, a rebuild that changes nothing (`b08`) | unchanged | every field zero |
| `o = O { a: o.b, b: In { … } }` (`b09`) | `a` is the old `b` | `a` is zero |

Right, and the boundary: the same literal assigned to a NEW name (`a12`, `b07`); through
a link or a `&` parameter (`a09`, `a10`); built in a callee and stored back (`a14`); the
children bound first (`a11`); the update form (`a13`, `b10`); a slot emptied before or
after it is read (`a03`, `a05`); one child into both slots (`a04`); a rotation whose
slots read only deeper records (`a15`); scalar, text and vector fields (`b02`–`b04`); a
vector of children rebuilt in another order (`b05`); a variant's children exchanged
through the names its pattern bound (`c01`).

The cause, read from `loft introspect`: for a target that owns its record the literal is
BUILT IN PLACE.  The field expressions are hoisted first, which is `(E-Record)` — reduce
the fields, then build — but a child field is hoisted as a VIEW of the target's own slot
(`OpRefFromChildRec`), not as a value, and a struct field stored in the record is not
hoisted at all; the target is then initialised again and the slots are filled from views
of what was just overwritten.  `(E-Record)` is the rule broken: every field is reduced
before the record is built, so every read of the target sees the old record.

This is the hazard C17's second sentence names — *the named fields are computed, then
written* — met in a lowering that already exists.  For C17 it fixes what "computed"
means: a named field that reads a child or a struct field of the base is taken OUT of
the base as a value before any slot is written — moved, where its own slot is named
too, and copied otherwise — never held as a view of a slot the update writes.  The
`literal/` cells are the guard for both lowerings.

## What of the in-place form is built

C17 was recorded as not built.  Part of U3 is: `u = Unit { hp: 0, ..u }` is one field
write today.  The count of `OpCopyRecord` the compiler emits for a self-update, by
target and by what the named field holds (fifteen programs, each answering right):

| The named field holds | target a local | target an element or a field |
|---|---|---|
| a constant, another variable, a call that does not mention the base | **no copy** — the field write | two copies: the element to a temporary, the temporary back |
| a read of the base (`u.hp + 1`), a call handed the base | **no copy** of the base where no value may write it: each is bound to a temporary, then written, and a record or vector read from the base is copied as `s = u.j` is, where a field write would change it (P4-N1, P4-N3); a value that may write the base (a call, a block, a function value) keeps the copy | **no copy** where the place is spelled with reads only and its base is that place: staged as a local's, the fields written into the place; a value that may write a variable the place names (the container, an index) keeps the copy |

`cost/t02`: 20000 updates of an element holding 10000 integers take 1 ms (80 with
`LOFT_NO_UPDATE_STAGE`), of a field 0 (40).

U4 is `@FR-R-Rebind` one shape wider: at `s = step(s)` the caller hands `s`'s record in as
the callee's buffer, and an exit that updates the parameter (`State { tick: s.tick + 1,
..s }`) copies that record onto itself, which leaves it as it is, then writes the named
fields.  `cost/t04`: 8000 steps over 10000 integers take 1 ms (12 with
`LOFT_NO_REBIND_PLACE`).  A fresh exit's empty vector field is cleared in the record,
not zeroed, so a reset arm is admitted too.  An exit that answers the parameter on one
arm and an update of it on the other is admitted however it is spelled: a tail `if`,
`return if …`, a `return` in each arm, an early `return s`.  The literal arm builds into the
buffer as a lone literal exit does (`literal_exits_into_buffer` reads the bare tail as an
exit, arm by arm).  `cost/t13`: 4000 steps over 10000 integers take 0 ms in every spelling
(5 to 6 with `LOFT_NO_REBIND_PLACE`), on both backends.  A composition, `both(s) =
tick(score(s))`, hands the inner call the buffer the outer one was given, at every call
(the composition clause), so `tick` updates in place what `score` filled; at `s = both(s)`
that buffer is `s`'s record.  `cost/t14`: 4000 rebinds take 0 ms (9 to 14 with
`LOFT_NO_REBIND_PLACE`).  The persistent tree insert `t = ins(t, k)` (`t05`) hands a
nullable `t` too (null: the callee mints), and `ins` hands its recursive call the child of
its buffer at the field the result goes to (the child clause, at every call), so at the
rebind each level's child is the parameter's and the path is written in place:
`cost/t05` at 4000 keys takes 1 ms native and 15 ms interpreted (2385 and 2868 with
`LOFT_NO_REBIND_PLACE`; the hand-written `&Tree?` form 1 and 6).  Admitted: `inplace/s01`, `s02`, `s03`, `s05`, `s06`; guards `loft-suite/rules/rewrites/R-Rebind/a-rebind-whose-callee-updates-its-parameter-writes-the-fields-in-place`,
`…/a-rebind-whose-callee-resets-a-vector-field-empties-it`,
`…/a-rebind-whose-callee-answers-its-parameter-or-an-update-of-it-writes-in-place`,
`…/a-composition-of-updates-builds-the-inner-one-in-the-outer-buffer`,
`…/a-persistent-tree-insert-writes-the-path-in-place`.  A text value, a child
exchange, a vector built from the parameter and a value with an effect keep the copy, as
does one shape whose cause is outside the rebind:

- `s04` as written, `tick(logit(s))`: `logit`'s vector field is built from the parameter
  (`log: app(s.log, s.tick)`) into its place, after the base copy, so at a rebind it would
  read the field it is replacing, and the rebind declines.  The composition still holds:
  one copy of the record where there were two (`cost/t14` `both_log`: within noise, the
  vector `app` builds is the cost).

It keeps its copy and answers right.  What is built already is also what writes through a view, against P4-R1
([§ The whole write to a view](#the-whole-write-to-a-view--ruled-p4-r1)).

## Found on the way

| ID | Kind | What | Evidence | Who decides |
|---|---|---|---|---|
| P4-D1 | Defect (a resource never released; `main` too, both backends) — **fixed** | a type with a scope-end hook, updated from itself: the hook ran AT the update, on the record still in use, and not at the scope's end (`drop 1 uses 0`, then `end 1`); in a loop it never ran.  The update moves `r`'s record into the new one and refills `r` in the same statement, so `r` is never spent (`(H-Spent)`): `scopes::handoff::value_moves_its_target` keeps `r` its release wherever the statement stands (a block, a loop, an arm), and a local promoted onto the return buffer moves as any owned local (switch `LOFT_NO_SELF_UPDATE_REFILL`) | `cost/d01`, `d02`; `self-update-hook/m01`–`m28`; the cell `H-Drop/a-self-update-runs-its-hook-once-on-the-record-it-ends-with` | the compiler; the store records now report a bare free whenever ANY store the variable may name reaches it live and undropped, so the loop and `while` forms read CAUGHT with the cure off.  They stay silent on two shapes the cell's assertions catch: a fresh rebind after the loop (`m12`) and an update in a function that returns the local (`m19`, `m25`, `m28`) |
| P4-L1 | Docs — **fixed** | LOFT_DATA.md § Structs said the base keeps its value; for a type with a scope-end hook the update moves it, as `d = u` does (`(H-Move)`), whether or not the type declares `OpCopy`: a later read is `read-after-move` (`(H-Spent)`), a parameter base `copy-of-droppable` (`(H-Copy-Refuse)`).  The sentence now says so | `cost/d04`, `d05`; a hook type with `OpCopy` moves the same | LOFT_DATA.md § Structs |
| P4-G1 | Gap — **closed (@C194)**: the base is judged by the record it links (`peel_link`, `@FR-C-Ref`), and an update bound to a `&` parameter is built apart and copied into the caller's record, so the `&` advice sees the whole write; switch `LOFT_NO_UPDATE_THROUGH_LINK`.  `view_matrix.py` reads 84 of 84 as ruled on both backends | a `&` parameter is refused as the base of an update (*"the base after `..` must be a `Unit` … got &Unit"*), so a function that changes its caller's record cannot use the form; under the ruling it is the in-place case itself | `cost/g01`; guard `loft-suite/rules/binding/B-Copy/an-update-whose-base-is-a-link-reads-and-writes-the-record-it-links` | the compiler; `(E-Record)` names no such exception |
| P4-D6 | Defect (`silent-wrong`, a store freed twice; both backends) — **fixed (@C194)** with P4-G1 | an update BOUND to a `&` parameter from another record (`u = Unit { hp: 4, ..w }`, `u: &Unit`) re-pointed the parameter at `w` where `u = w` copies into the caller's record: `w` took the named fields, the caller's record became `w`'s, and its store was freed twice.  The bind was typed as the literal's own type, so the `&` write path never ran.  The store checker's records reported it and the heap graphs vetoed it; the graphs now read each `&` parameter's store at an exit (`LOFT_RECORDS_NO_REF_PARAM_EXIT`) | guard `loft-suite/rules/binding/B-Copy/an-update-bound-to-a-link-parameter-copies-into-its-callers-record` | the compiler: `(B-Copy)`, `(B-Ref-Write)`; the checker |
| P4-L4 | Lint — **fixed with P4-G1** | `slow-reference-parameter` advised dropping the `&` of `fn set(u: &Unit) { u = Unit { hp: 1, ..u }; }`, whose update with constant fields was written over in place and left only field writes; without the `&` the update rebinds a copy and the caller's record no longer changes.  Built apart now, the write is the whole write the advice reads | `g02` of the P4-G1 probes | the lowering |
| P4-N1 | Cost — **built for a local** | the self-update pays two copies of the record, a fresh update one.  A local updated from itself now binds each named value to a temporary and writes the fields in place (`Parser::stages_need_the_copy`, switch `LOFT_NO_UPDATE_STAGE`); a value that may write the base (a call, a block, a function value) keeps the copy.  An element or a field as target is staged the same way, the fields written into the place | `cost/t01`: 82 ms against 38 ms; now 0 ms, the field write's cost; `cost/t02` for an element and a field; the matrices `n01`–`n16` and `p01`–`p24` (scratch, recorded in the guards) | the builder; guards `loft-suite/rules/binding/B-Copy/a-self-update-whose-fields-read-it-reads-what-it-held`, `…/an-update-into-a-place-whose-base-is-it-reads-what-it-held` |
| P4-D2 | Defect (`silent-wrong`; `main` at `405faba78`, both backends, the browser) — **fixed (L2)**: a field read of a part of the target is copied into a temp of its own before the build; a read of the place whole still moves | a full literal assigned to the record it reads loses or zeroes what it read: an exchange of children, a rebuild from the record's own struct fields | `literal/a01`, `a06`–`a08`, `b01`, `b06`, `b08`, `b09`; [§](#the-literal-that-reads-its-target-p4-d2); guard `loft-suite/rules/operational/E-Record/a-literal-assigned-to-the-record-it-reads-reads-the-old-record` | the compiler: `(E-Record)`, the fields are reduced before the record is built |
| P4-D3 | Defect (`silent-wrong`, both backends) — **fixed (@C194)**: the update is built apart and the parameter bound to it | a parameter updated from itself with constant fields reads null afterwards (`fn f(e: R) -> integer { e = R { x: 90, ..e }; e.x }` answers null); the caller's record is untouched, as it should be | `view_matrix.py`, `parameter upd` | the compiler: `(F-ParamRebind)` |
| P4-D4 | Defect (the run stops, both backends) — **fixed (@C194)**: the record is copied into a work reference the function owns and the loop variable keeps the view of its element (`Parser::rebind_loop_var_apart`, switch `LOFT_NO_LOOP_REBIND_APART`); `view_matrix.py` reads 80 of 84 as ruled on both backends, the rest P4-G1.  The neighbour found with it: `e = u[0]`, an element of ANOTHER collection, answered without a fault and wrote `u`'s record (`silent-wrong`); it is copied now | a loop variable assigned another variable or a call's result — `for e in v { e = w; }`, `e = mk(1)` — frees a store twice: *"a store was freed twice … a defect in the loft compiler"*.  The bind cleared the variable's deps (`rebuild_call_deps` for a call, the `var_copy_owns` strip for a variable), so the variable read as an owner, and the loop freed the walked store through it on every iteration | `view_matrix.py`, `loop-vector` and `loop-hash`, `var`, `call`, `call-self`; guard `loft-suite/rules/iteration/I-Item/a-loop-variable-rebound-to-a-call-or-a-variable-gets-a-record-of-its-own` (the whole write is refused since VP step 4, `@FR-I-LoopNoAssign`, and the guard went with it) | the compiler: `(I-Item)`, `(B-Copy)` |
| P4-R1 | **Ruling (owner, 2026-12-07)** | **A plain name rebinds, only `&` writes its place** — a whole write to a loop variable, a capture or a parameter gives the name a record of its own and leaves the place | [§](#the-whole-write-to-a-view--ruled-p4-r1); `view_matrix.py`, `view/r01`–`r04` | the rule's text, its `@C` id and guard: with the build |
| P4-D5 | Defect (`silent-wrong` under P4-R1, both backends) — **fixed (@C194)**: the update is built apart and the name bound to it; `view_matrix.py` reads 68 of 84 as ruled, the rest P4-D4 and P4-G1 | an update with constant fields whose target is a loop variable or a capture is written in place and so writes the element or the matched subject | `view_matrix.py`, `upd` on `loop-vector`, `loop-hash`, `capture` (6 cells); `cross/c26` | the compiler: the in-place update is for a target that owns its record or is a `&` name |
| P4-L3 | Lint — **built (@C194)**: `dead-assignment` at a loop variable's unread last write in its iteration; a write in a branch is not told | a whole write to a loop variable that nothing reads afterwards is told only when the new value does not read the name | `view/r03` | `never-read`, part of P4-R1's build |
| P4-G2 | Gap — **closed**: a literal of an open instance (`TV_OBJECT`, built by each monomorph) takes a `..base`, judged by the one judgement a concrete update makes (`judge_update_base`), and each instance builds the update as a concrete temporary is built — a record of its own, the base copied in, the named fields assigned over it, a collection field replaced.  An update's base also names the literal's instance, so `q = Pair { n: 9, ..p }` needs no annotation where no field names `T` (refused before, outside a generic body too) | an update inside a generic function, over a struct of the function's own type parameter, is a syntax error at the `..` (*"Expect token }"*): `fn with_n<T>(p: Pair<T>, n: integer) -> Pair<T> { Pair { n: n, ..p } }`.  The same function with every field named, and with the update's own expansion `q = p; q.n = n`, is admitted (`c06b`); so is the update over `Pair<integer>` | `cross/c06`, `c06b`; guards `loft-suite/rules/operational/E-Record/an-update-in-a-generic-function-copies-its-base-in-every-instance`, `…/an-update-whose-fields-name-no-type-variable-takes-its-bases-instance`, `…/a-generic-update-judges-its-base-as-the-concrete-update-does` | the compiler; `(E-Record)` has no such exception |
| P4-D7 | Defect (`silent-wrong`; `main` too, both backends) — **fixed** — found with P4-G2 | in a generic body, a whole write to a vector field of the function's own instance (`q.items = …`) appended a literal (`[1,2]` then `= [9]` read `[1,2,9]`) and dropped every other value (a local, a call, another field, a comprehension).  The template builds the value apart and each instance hands the write to the concrete vector-field arm (`assign_vector_field`).  With it, a field write through a generic `&` parameter is no longer refused as *"has & but is never modified"* (the write tracker reads the deferred `tvfieldset`).  Left: the generic `&` gets the `slow-reference-parameter` advice only for a field of a field, where its concrete twin gets it for every field write | `generic-field/d01`–`d20`; guarded in `loft-suite/rules/operational/E-Asgn/a-whole-write-to-a-vector-field-of-a-generic-struct-replaces-it` and `rules/calls/F-ParamRef/a-field-write-through-a-generic-ref-parameter-writes-the-callers-record` | the compiler: `(E-Asgn)` |
| P4-D8 | Defect (a refusal on the shipped tier and under `loft test --native`; `main` too) — **fixed** — found with P4-G2 | a small-struct function returning an update (`fn f(h: Hold) -> Pair { Pair { n: 1, ..h.p } }`) was refused by the C backend's value-record writer (*"a tuple expected, a Ref found"*; *"a value record field written twice"* where the base is a call's result), wider than filed: every base (a field, a local, a parameter, an element, a call) and every partial update, 12 of the 17 cells.  Plain `--native` takes no value records and compiles them; the shipped build refused them too, and the CLI then ran the program on the interpreter, so only `LOFT_REQUIRE_NATIVE=1` and the test runner said so.  The leaf writer knew field writes and a sub-record copied into a field, not the base copied whole into the buffer; it now takes that copy as a write of every field from the base, a later write replacing one, and reads each value where the program wrote it (a call's base is lifted into a tuple that is reset before the block ends) | `update-return/u01`–`u17`, scored on `--ship` with `LOFT_REQUIRE_NATIVE=1` | the C backend: `(R-ValueRecord)`; the suite cell `rewrites/R-ValueRecord/a-record-update-returns-its-fields-in-registers` |
| P4-D9 | Defect (a refusal; `main` too, both backends) — **fixed** — found with P4-D7 | in a generic body, a slice written whole to a vector field of the instance (`q.items = q.items[1..]`, a parameter's or another record's slice too) was refused: *"Cannot assign iterator<T> to a field of type vector<T>"*.  The arm that materialises a slice into a field (@P287) matched only the `OpGetField` spelling of a field place; it now takes the deferred `tvfield` (`open_field_place`) and hands the temp to the deferred write | `generic-slice/e01`–`e10`; guarded in `loft-suite/rules/collections/Slice-Value/a-slice-written-to-a-generic-structs-vector-field-is-a-fresh-vector` | the compiler: `(Slice-Value)` |
| P4-D10 | Defect (a refusal; `main` too, both backends) — **fixed** — found with P4-D7 | in a generic body, a whole write to a TEXT field of the instance (`q.t = "zz"`), and to a text field of a record reached through the instance's field (`q.ps[0].s = …`), was refused with the message for a file-scope constant.  The text arm's no-place check now knows a place rooted in the deferred `tvfield` (`roots_in_open_field`), and the field's own `=` is deferred as its `+=` already was | `generic-text/t01`–`t09`; guarded in `loft-suite/rules/operational/E-Asgn/a-whole-write-to-a-text-field-of-a-generic-struct-writes-it` | the compiler: `(E-Asgn)` |
| P4-D11 | Defect (a refusal; `main` too, both backends, the concrete body too) — **fixed** — found with P4-D9 | a slice written whole to a `vector<T>?` field (`q.items = q.items[1..]`, `items: vector<integer>?`) was refused: *"Cannot assign iterator<integer> to a field of type vector<integer>?"*.  The slice-into-a-field arm (@P287) asked `f_type` for a `Vector` without peeling the `?` (loft#917's selector, a fourth time); it peels it now, and its clear and append leave an absent field present | `nullable-slice/n01`–`n08`; guarded in `loft-suite/rules/collections/Slice-Value/a-slice-written-to-a-nullable-vector-field-replaces-it` | the compiler: `(Slice-Value)` |
| P4-D12 | Defect (`silent-wrong`: a `const` promise broken; `main` too, both backends) — **fixed** — found with P4-D10 | in a generic body, a field write through a `const` parameter of the function's own struct (`fn f<T>(b: const Bag<T>) { b.n = 5; }`; a text, a vector `=` and `+=`, an element, a `T` field, a slice, a field of a field alike) was admitted and wrote the caller's record.  `lhs_base_var` now sees through the deferred `tvfield` to its receiver, so `validate_write` refuses it as the concrete write (*"Cannot modify const parameter 'b'"*).  A widened refusal: gated here on the suite and the self-host corpus, not on the tester's try-gate | `generic-const/k01`–`k09`, `k12`; guarded in `loft-suite/rules/binding/Const-Value/a-field-write-through-a-generic-const-parameter-is-refused` | the compiler: `(Const-Value)` |
| P4-D13 | Defect (`silent-wrong`; `main` too, both backends) — **fixed** — found with P4-D11 | a reversed slice `v[rev(a..b)]` used as a value read FORWARD wherever its elements were copied in one block — an integer, float, boolean, `u8` or enum element — at a bind, a field write, a struct literal, a return, an argument, `+=`, `+`, an index and `=` over its own subject; a walk, a format, a comprehension, `as iterator` and every element kind copied one by one (text, records, nested vectors, a generic body) read it reversed.  No ruling was owed: `(Slice-Value)` says the block copy and the element copy are the same value, and a suite program already asserted the reversed format.  `slice_plan`, which the block copy and the in-place keep-range both ask, now declines a slice its builder recorded as reversed (`slice_cursors`), and the walk builds it; a forward slice keeps the block copy | `reversed-slice/c01`–`c41` (`want.txt` holds the hand values); `nullable-slice/r01`–`r03` | the compiler: `(Slice-Value)`; the suite cell `collections/Slice-Value/a-reversed-slice-holds-its-elements-in-the-order-it-walks-them` |
| P4-D14 | Defect (a hang; `main` too, both backends) — **fixed** — found with P4-D12 | in a generic body, a loop over a field of the instance whose body writes that field whole (`for x in q.items { q.items = [x]; }`) never ended, where the concrete twin walks what the field held before the first round and warns `loop-source-written`.  So did a write through a `&` parameter, a replace made by a generic callee, a field of a field, a sorted or hash field, and a slice walk answered a wrong count.  The walk-isolation pass knew a field only as `OpGetField`; it now reads the deferred `tvfield` as an `OpenField` step, which each monomorph resolves to its instance's `Field` (and lowers each source a rewrite splices back).  `is_repeatable_place` and the `loop-source-written` check take the deferred field too | `generic-walk/g01`–`g06`, `h01`–`h11`, `c01`–`c06`; guarded in `loft-suite/rules/iteration/I-Snapshot/a-generic-loop-that-writes-the-field-it-walks-walks-what-it-held` | the compiler: `(I-Snapshot)` |
| P4-D15 | Defect (`silent-wrong` on the interpreter, a refusal on native; `main` too) — **fixed** — found with P4-D14 | in a generic body, a local bound to a vector field of the instance (`v = b.items`) was no copy of it.  The open field is the deferred `tvfield` block, the second spelling of the `OpGetField` read: the vector-bind selector knew only the first, and the branch sinker read the block as a sequence and copied its last operand, the receiver `b`, as if it were the vector.  A walk of the local ran no round, a write to it read wrong values or panicked, a record element leaked, and native refused the function (*"does not carry this program yet: f: operator OpAppendVector"*), wider than filed: every write to such a local, not only a rebind in its walk.  The selector now reads a `tvfield` with its receiver as the base and the sinker takes it as a tail; each generic cell answers as its concrete twin, diagnostics included.  A wrong operand, not a lifetime decision: the store records read the control clean, as its IR frees what it makes | `generic-walk/g05`, `c05`; `field-bind/g_k0`–`g_k11` beside their twins `c_k*` | the compiler: `(B-Copy)`; the suite cell `binding/B-Copy/a-local-bound-to-a-vector-field-of-a-generic-instance-is-a-copy` |
| P4-D16 | Defect (a crash; `main` too, both backends) — **fixed** — found with P4-D14 | in a generic body, a whole write of a keyed field of the instance (`q.m = []`, `q.m = [E { … }]`; `hash`, `sorted`, `index`) panicked on the interpreter and crashed native.  The literal met its destination as the deferred `tvfield` block, read it as neither a field nor a variable, and seeded its work buffer from the field; both backends lower the buffer's re-initialisation (`__kvb = null`, `OpDatabase`) to a re-init of the store the name holds, so the write cleared the instance record's own store in place.  A `+=` on such a field dropped the records it was given.  The literal now builds apart for an open field, as a standalone one does, and each instance writes it in; `+=` files the records through `OpFillKeyed` (a keyed source, the field's number), a key the field holds already taking its place as in the twin | `generic-walk/j_*`, `j2_*`, `h08`, `h09` beside their twins; `keyed-field-write/g_m0`–`g_m11` beside `c_m*` | the compiler: `(E-Asgn)`; the suite cell `operational/E-Asgn/a-whole-write-to-a-keyed-field-of-a-generic-struct-replaces-it`; the checker's miss is P4-D19 |
| P4-D18 | Defect (`silent-wrong` on native, a panic on the interpreter, refusals; `main` too, both backends) — **fixed** — found with P4-D16 | a comprehension into a keyed collection, wider than filed.  Into a keyed struct field (`b.m = [for …]`, `b.m += [for …]`, `B { m: [for …] }`) it built THROUGH the field by the vector record protocol: the length read right, and no record could be found by its key (null on native, a corrupt reference and a panic on the interpreter).  Into a keyed local, a return, an argument, a `&` parameter or a generic body's keyed field it retyped its destination and was refused (*"cannot change type from hash<E[k]> to vector<E>"*), and `h += [for …]` did not parse.  A comprehension cannot know a key before its body runs, so it now builds a `vector<E>` of its own and files it by key: a field through its vector-value route, a keyed local or `__kvb` through `OpFillKeyed`, `+=` (a local, a `&` parameter, a capture) as `h += <vector>` does; a comprehension that reads the local it replaces reads it before the clear, which now follows the build's snapshot. A wrong record protocol, not a lifetime decision: no free is involved | `keyed-comprehension/k01`–`k27`, `c00`–`c05`; `keyed-field-write/g_m7`, `c_m7` | the compiler: `(I-Comp)`, `(Col-Insert)`; the suite cells `iteration/I-Comp/a-comprehension-into-a-keyed-collection-files-each-record-by-its-key` and `…/a-comprehension-into-a-keyed-field-finds-each-record-by-its-key` |
| P4-D19 | Defect (a checker miss) — **fixed** — found with P4-D16 | the store records read `__kvb = OpGetField(q, …); __kvb = null; OpDatabase(__kvb)` as a view dropped and a store minted; both backends re-initialise the store the name still holds, which is `q`'s (a keyed type has no place mint): the P4-D16 control read *"no problems"* while it cleared a record store in place.  The records ended no record on a keyed re-mint, and the graph set, which binds the keyed `= null` to null, vetoed what they did report.  A keyed `OpDatabase` now ends the record holding the viewed field — a local's is read after its end, a `&` parameter's is a `wrong-end` of the caller's store — in the records, and the graphs follow it from the names the records ended.  User code never reaches it: a keyed field bind copies (`OpReplaceKeyed`) | `keyed-field-write/g_m*` on the P4-D16 control: 11 of 11 broken probes RED, the control-correct `g_m7` and the fixed build clean; `keyed-remint/u1`–`u5` (user-level views) clean | the store records (`call.rs` `remint_ends_placed`, `shapes.rs` the re-mint): the unit tests `store_records::tests::a_keyed_remint_through_*`; the P4-D16 suite cell reads CAUGHT on the control (MISS with `LOFT_RECORDS_NO_KEYED_REMINT_ENDS`) |
| P4-D20 | Defect (`silent-wrong` of the command; `main` too) — **fixed** — found with P4-D8 | a program the C backend refuses, run with `--ship`, ran on the interpreter and said nothing: `loft --ship --out dist p.loft` ran the program, exited 0 and wrote no `dist`.  The refusal's fallback stopped with the reason only where native was asked for (`--native`, `LOFT_REQUIRE_NATIVE`), and `--ship` asks for the shipped native build without setting either; it now stops there too (exit 2, the reason).  `LOFT_C_REFUSE=<fn>` gives the guards a refusal a growing backend cannot take away | the P4-D8 control on `d8/m4`; `LOFT_C_REFUSE=main` on any program | the CLI: NATIVE.md § Native→interpreter fallback; `tests/exit_codes.rs::a_refused_program_stops_where_native_was_asked_for` |
| P4-D21 | Defect (a fallback that said nothing; `main` too) — **fixed** — found with P4-D20 | a default run of a program the C backend refuses fell back to the interpreter in silence in a source checkout too, where NATIVE.md's table says it names why, as the no-compiler fallback beside it does; it now prints the reason there and stays silent from a release | `LOFT_C_REFUSE=main` on any program | the CLI: NATIVE.md § Native→interpreter fallback; `tests/exit_codes.rs::a_refused_program_run_in_a_checkout_says_why_it_interprets` |
| P4-D22 | Defect (a refusal; `main` too, both backends) — **fixed** — found with P4-D18 | `h += w` on a `&hash<E[k]>`, `&sorted` or `&index` parameter, `w` a `vector<E>` (named, a call, empty), was refused (*"cannot change type from &hash<E[k]> to vector<E>"*): loft#1237's route asked `keyed_field_kt`, which does not read past the `&`, while the same append of a literal or a comprehension was carried.  It now asks `keyed_type_id`; a field through a `&` struct and a capture were already carried | `keyed-ref-append/e01`–`e11`; `keyed-comprehension/v7` | the compiler: `(Col-Insert)`, `(B-Ref-Alias)`; the suite cell `collections/Col-Insert/an-append-of-a-vector-through-a-keyed-reference-files-each-record-by-its-key` |
| P4-D23 | Defect (`silent-wrong`; `main` too, both backends) — **fixed** — found with P4-D13 | a reversed slice open at its upper end, `w[rev(1..)]` or `w[rev(-2..)]`, was EMPTY, as a walk and as a value, where `w[1..]` holds `[2,3]`; `rev(..2)`, `rev(1..3)` and `rev(-2..3)` were right.  The range closes with the `rev(`'s `)`, not the `]`, so the end was parsed as an expression and read null; an end that is not written is now the subject's length whichever token closes the range | `reversed-slice/c14`, `c21`, `c34`; `reversed-open/o01`–`o16` (`want.txt` holds the hand values) | the compiler: `(Slice-Value)`; the suite cell `collections/Slice-Value/a-reversed-slice-open-at-its-end-starts-at-the-last-element` |
| P4-D24 | Defect (a refusal on the C backend; `main` too) — **fixed** — found with P4-D13 | a slice of an enum vector, even forward (`w[1..3]`), was refused by the C backend (*"a slice of elements that are not scalars"*): `--native` stopped, a run in a checkout interpreted; the interpreter answered it.  The parser takes the one-block copy for every element `data::is_scalar` names, a plain enum among them, and the C guard kept a list of its own without it; it now takes a plain enum (`Parts::Enum` that `is_struct_enum` rejects), and a struct-enum still walks | `reversed-slice/c33`; `enum-slice/e01`–`e11` (`want.txt` holds the hand values) | the C backend: `(Slice-Value)`; the suite cell `collections/Slice-Value/a-slice-of-plain-enum-elements-is-a-fresh-vector-on-every-backend` |
| P4-K2 | Refusal, consistent; its message is not — **fixed** | a reversed text slice `s[rev(1..3)]` was refused as a value, a walk and a format alike with *"Expect token )"*, which names no rule and no cure.  It is now refused at the subscript: *"a text slice is not reversed"*, naming `rev([for c in s[a..b] { c }])`; a user `fn rev` is still called there | `reversed-slice/c24`–`c26`; `loft-suite/rules/collections/Slice-Value/a-reversed-text-slice-is-refused-by-what-it-asks.loft` | the parser's message |
| P4-D25 | Defect (`silent-wrong`, a use after free; `main` at `3a1ff6f654` too, both backends) — **fixed** — found with P4-D23 | in a generic body, a vector field of a local copy of the parameter, returned (`fn gen<T>(g: G<T>) -> vector<T> { q = g; q.a }`), read a freed store: `[]` or the next allocation's elements once the caller allocated again, a panic and a SIGSEGV under `LOFT_POISON=1`; a field of a field, a hash field and a copy of the copy too.  Wider than filed: `if c { return g.a; } [x]` handed the caller its own argument's field as an owned answer, freed twice.  The view walk read the record bind `q = g` as a view because the return is a collection, and an owned instance return copied only bare variables.  A whole record bind is judged a copy by the bound local's type (`@FR-B-Copy`), and an owned collection return copies every leaf that projects a store into its one `__ret_copy`; the concrete twin and a return that borrows on every path were right | `generic-field-return/m01`–`m16` (`want.txt` holds the hand values, `run.sh` scores both backends under `LOFT_POISON=1`; `w01`, `w14` the twin-shaped targets); `reversed-open/o08` under `LOFT_POISON=1` | the compiler: `(F-Ret)`; the records already follow it (CAUGHT with `LOFT_NO_VIEW_RETURN_COPY`); the suite cell `calls/F-Ret/a-generic-returning-a-field-of-its-own-record-hands-up-a-copy` |
| P4-K3 | Refusal the rules did not state — **decided and fixed** (owner: refuse) — found with P4-D23 | `for i in rev(1..)` was refused with *"a range bound is `null`"*, though no bound is written, while the cursor `rev(a..) as iterator<…>` said *"has no start"*; the rules named the reversed open form as a range.  `(I-RangeFrom)` now states the refusal — `a..` has no last value to start from — and the loop recognises the reversed open end and gives the cursor's words (one constant), in a filtered loop and a comprehension too; an enum's `A..` and a slice's `v[a..]` still reverse.  The alternative, walking down from the type's maximum, would start at 9223372036854775807 | `reversed-open/o16`; `k3/k01`–`k16` | the rule: `(I-RangeFrom)`, `(I-RangeNull)`; the parser; the suite cell `iteration/I-RangeFrom/a-reversed-open-range-over-integers-is-refused-in-every-position` |
| P4-D26 | Defect (`silent-wrong` on the interpreter, a refusal on the C backend) — **fixed** — found with P4-K3 | `for c in rev(Gr..)` over a plain enum ran no rounds on the interpreter and was refused on the C backend (*"a null without a type"*): the loop read the `)` closing `rev(` as its end bound and got a null.  The loop now marks that end open and `(I-Enum)`'s open end, the last variant, applies (`Ye Bl Gr`); the reversed cursor `rev(Gr..) as iterator<C>`, refused as having no start, builds a `rev(a..)` cursor.  Over integers and characters both stay refused (P4-K3) | `reversed-open/o17`, `reversed-open/d1`–`d5` | the parser (the loop's reversed open end, the reversed cursor) and the cursor snippet; the suite cell `iteration/I-Enum/a-reversed-open-enum-range-walks-down-from-the-last-variant` |
| P4-D27 | Wrong message, and a backend split — **fixed** — found with P4-D26 | A loop range starting at a value no rule walks was lowered as an integer range and refused with its counter's operator errors (*"No matching operator '+' on 'Ci' and 'integer'"*): a fielded variant, a text, a struct, a boolean, a vector; a `float` start ran on the interpreter, stepping by 1.0, and was refused by the C backend.  The loop now checks the start first (`range_start_refusal`): `(I-Range)` allows an integer, a character or a plain variant, a fielded variant gets `(I-Enum)`'s refusal, anything else is told what a range walks, and the cursor gives the same answer.  A cast after a range's end (`a..b as iterator<T>`, `a.. as iterator<T>`) casts the end alone, since `as` binds tighter than `..`; a lookahead at each range end (`range_end_casts_to_cursor`) refuses it once, naming the parentheses, in a loop, a bind, `rev(…)` and parentheses | `reversed-open/d4`–`d8`, `d27_*` | the loop range parse, the cursor, the four range-end parse sites; `(I-Range)`, `(I-Cursor)`; the suite cells `iteration/I-Range/a-range-starts-only-at-an-integer-a-character-or-a-plain-variant`, `iteration/I-Cursor/a-cast-after-a-range-end-names-the-parentheses` |
| P4-D28 | Defect (`silent-wrong`, a hang, a C refusal) — **fixed** — found with P4-D27 | A loop range whose bound was a `&integer` parameter typed the range by the reference: the hidden start, the counter and `x` were references to the caller's variable, so each step wrote it — `a..=5` answered `null` and left the caller's `4` at `6`, `a..6` and `a..a + 2` never ended, and the C backend refused (*"an & local bound to something other than a variable"*).  The range is now typed by what the reference refers to, for the start and the end, per `(I-Range)` (`x` is the value) and `(I-For)` (bounds taken once); a body that writes through the reference moves neither bound | `reversed-open/d28_r1`–`r6`; `d28/m` (twelve cases, hand values) | the loop range parse (the bounds' types); the suite cell `iteration/I-Range/a-range-over-a-reference-walks-its-value-not-the-callers-variable` |
| P4-D29 | Defect (`silent-wrong`, both backends; on the branch before the staging too) — **fixed** — found with P4-N3 | an update whose named field runs a function value that writes the base wrote that write into the result: `u = U { hp: call(g), ..u }` with `g` writing its captured `u` answered `2 elf` where `(B-Copy)` gives `2 orc`; a closure read from a field and called (`h.f()`) the same.  No value named `u`, so the update was written in place after the call.  A value that calls or hands on a function value now counts as touching the base, so it is staged and keeps the copy (`Parser::runs_a_function_value`) | scratch `c1`–`c5`; guard `loft-suite/rules/binding/B-Copy/an-update-whose-field-runs-a-function-value-reads-the-base-before-it` | the compiler: `(B-Copy)` |
| P4-G3 | Rendering the rules did not state — **decided and fixed** (owner: quoted) | `"{t[1..]}"` walked the slice as a cursor and rendered each element bare (`[bb,cc]`), where every other spelling of a text vector quotes (`["bb","cc"]`); a character slice lost its quotes too, a width padded each element, and `{t[1..]:j}` was refused.  The format now materialises a slice through `iterator_as_vector` and renders that vector, so `(Slice-Value)` holds in a hole; a slice is recognised by its builder's step block (`vector_slice_marked`), because a format loop `"{for x in v { x }}"` has the same node shape and keeps its element-by-element rendering.  `(F-Render)` now states the slice row and the nested quoting (quotes delimit, nothing escaped; `:j` escapes) | `g3/g`–`g9` | the rule: `(F-Render)`; the format (`append_data`); the suite cell `formatting/F-Render/a-slice-renders-as-the-vector-it-makes` |
| P4-D17 | Defect (a leak, a double free, a refusal; `main` too, both backends) — **fixed** — found by the `@FR-N-Shape` ratchet on the join | a whole write to a `for` variable was built apart (@C194) only for a present record: an `S` loop variable rebound to a value answering `S?` (`x = maybe(x.n)`, an `S?` variable, a nullable field, an element of a `vector<S?>`) was bound directly and leaked each record or freed a store twice, and a variable walking a `vector<S?>` so rebound freed a store twice.  A dense `S` written to that variable was refused (*"cannot change type from __nullable<S> to S"*).  `rebind_loop_var_apart` now holds the value once and copies it only when present (absent binds the null), and a variable walking a `vector<S?>` takes a tagged record of its own, written as an element's slot is (switch `LOFT_NO_LOOP_REBIND_ABSENT`).  The store checker reads it with the switch: `own_sweep.py --cell` CAUGHT (`store-leak`, `store-re-free`) | `rebind-optional/r1`–`r14`; guarded in `loft-suite/rules/iteration/I-Item/a-loop-variable-rebound-to-a-value-that-may-be-absent-gets-a-record-of-its-own-or-null` and `…/a-loop-variable-over-a-vector-of-optional-records-takes-a-dense-record` (the whole write is refused since VP step 4, `@FR-I-LoopNoAssign`, and the guard went with it) | the compiler: `(I-Item)`, `(B-Copy)`, `(L-Null-Tag)` |
| P4-V1 | Gap, against the form's own definition — **fixed** | from outside its library, an update of a `pub` struct with a private field was refused as a BUILD (*"`Card` cannot be built outside `updlib`"*), and one of a name-only type as building that type, though it names only `pub` fields and the copy carries the private one; its expansion `d = c; d.rank = 9` is admitted and answers the same.  (F-Visible) now says an update is admitted where its expansion is; a private field it names is refused as that field write | `library/l02`, `l02b`, `l03`, `l05`; `loft-suite/rules/calls/F-Visible/an-update-outside-its-file-is-admitted-where-its-expansion-is.loft` | one rule: an update is admitted where its expansion is |
| P4-K1 | Refusal, consistent; its message is not — **fixed** | a key field cannot be named in an update, as an assignment to it cannot (an update writes fields).  The refusal was the bare write's *"Cannot write to key field E.key create a record instead"*, which sends the author to the construct being refused; it now says the update keeps its base's key and names the literal that names every field (`c09b`) | `cross/c09`, `c09b`; `loft-suite/rules/binding/B-Copy/an-update-naming-a-key-field-names-the-literal-as-its-cure.loft` | the parser's message |
| P4-L2 | Docs — **fixed** | LOFT_DATA.md § Structs said a plain `saved = st.expect` is "a view of the place" that does not survive a change of the place; under `@C181` the bind is a copy and survives (`A3a I A3a` on both backends).  The sentence now says the plain bind is the same copy | `docs/k07` | LOFT_DATA.md § Structs |
| P4-N3 | Cost — **built for a local** | an exchange of two children copies them in every spelling loft has; the in-place form is a move between slots.  The update now costs what the hand temporary costs: each staged temporary is an author's bind (`Function::author_binds`), so the copy rule copies the child a field write would change, and the base is not copied | `inplace/t01`: 221/186 ms against 128/111 at 64000 nodes; now 195 against 195 on the interpreter, 174 against 145 natively; 232 with `LOFT_NO_UPDATE_STAGE` | the builder; guard as P4-N1's |
| P4-W1 | Defect (links, not the update) — **fixed** | a link to a local of a recursive record type (`t = &a`, `a: Tree`) was typed `Tree?`, so `k = t.key` was a nullable store: a warning at 64 bits and an error under `--width 32`, where the same link to a frame-slot local (`LOFT_NO_HEAD_CELL=1`) is `&Tree` and clean.  The head node (@C183) showed in a type.  A local now takes its head node only where a link re-points from it into a field or it is handed to a `&` parameter, as a struct-enum local already did; a link that never steps reads the local's own type (`(B-Ref-Intro)`) | `struct Tree { key: integer, left: Tree?, right: Tree? }` `fn main() { a = Tree { key: 4 }; t = &a; k = t.key; println("{k}"); }`; `loft-suite/rules/binding/B-OutOfLine/a-link-that-never-steps-reads-its-locals-own-type.loft` | @C183's choice of which locals |
| P4-D30 | Defect (a leak; `main` too, both backends) — **fixed** — found by the re-run | an update exit one of whose fields is an update itself, `Tree { right: Tree { key: 9, ..t }, ..t }`, never released the inner literal's store: the two passes number the `__ref_p2_N` work-refs in different orders, and pass 1's never-free mark for the outer literal (built in the caller's buffer) landed on the inner one.  `work_refs_p2` clears the mark at the mint, as `work_refs` does | `inplace/i03` (a rotation), `rotm/` (23 cells, scratch, in the guard); the records checker reports it on `main` | the builder; guard `loft-suite/rules/ownership/O-Derived/an-update-nested-in-an-update-exit-releases-its-own-store` |
| P4-N2 | The bar — **recorded**: E1 and E2 read WONTFIX by design with the timings | OCAML_BAR E1 and E2 read "not measured": measured here — the kept old list and the kept old tree are copied whole; the by-index form shares | `cost/t09`, `t12`, `e12` | the tier's verdict is C17's |

Noted, not examined: under `LOFT_STRICT_STORES=1` alone the reducer over an 80 KB state
stops at the 1 GiB store limit after 13,413 steps (13,413 stores of the state counted in
use), where the plain interpreter runs 20,000 inside the same limit; `t04` is sized to
fit the mode.

## The re-run on the build

On `tuxedo-loft2` at the receipt of P4-D30, which carries every fix and build of this pass
(`main` once it is merged; the first re-run, on `main` at `dc17c73ce` on 2026-12-08, read
140 of 144 cells and 68 of 84).

- **The cells**: 148 in this pass's directories (`pair/`, `cross/`, `library/`,
  `inplace/`, `docs/`, `literal/`, `cost/`, `view/`), **148 right** on the interpreter
  with the store checks on (`LOFT_STRICT_STORES`, `LOFT_POISON`) and on `--native`, the
  store records clean on every one.  The re-run found P4-D30 (`inplace/i03`, a leak).
- **The view matrix**: **84 of 84 as ruled** on both backends — 56 rebind, 28 write.
- **Open**: nothing of this pass.  What stays a cost is written above (`s04` as written
  keeps its copy); what was left out is the next section.

## Not crossed

Left out of the batch, by choice: a spatial and a trie as the keyed kind (a hash stands
for them); an update under a `par` worker of a type with a scope-end hook (P4-D1 is open
on the plain form); the browser for more than 23 cells; `--native --ship` for the
`literal/` and `view/` cells, which the interpreter and `--native` answer alike.  The
declaration-order pair exists for one cell (`cross/c19`), not for each.
