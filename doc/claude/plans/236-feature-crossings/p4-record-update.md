<!-- Copyright (c) 2026 Jurjen Stellingwerff -->
<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->

# P4 — record update: what the copy costs, and the decision it asks for

The record update of @PLN236's fourth family — `d = Unit { hp: 0, ..u }`, `(E-Record)` with
`(B-Copy)` — examined for its DESIGN before its crossing batch: the update is defined as a
copy, and the idioms it was added for end their base at the update.  Nothing in loft was
changed.  Measured on `tuxedo-loft2` at `a441a9105`, the defect also on `main` at
`0526fcd0e`; probes in [probes/p4-record-update/cost/](probes/p4-record-update/cost/), run
with `probes/p3-field-links/run_probes.sh` on the interpreter with the store checks on,
`--native` and `--native --ship`.  The crossing batch itself (the update against the other
families and the configurations) is not run, and **is held until P2 is built** (owner,
2026-12-03).

- [The reading](#the-reading)
- [The use cases](#the-use-cases)
- [What exists](#what-exists)
- [The alternatives, validated](#the-alternatives-validated) — ruled: in place where the answers are the same
- [Found on the way](#found-on-the-way)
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
**Assumed, not measured:** that U4's second form can be derived for every function it
admits (two shapes by hand: a field computed from the base, and a child replaced by the
recursion's result); that a named field which is a CHILD read from the base
(`t = Tree { left: t.right, right: t.left, ..t }`, right today in `p2-recursive/a07`) has
an in-place form — by hand a temporary bound to a child is a view, not a value, so no
hand form was written; why the self-update pays two copies (not read from the emitted
code).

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

## Found on the way

| ID | Kind | What | Evidence | Who decides |
|---|---|---|---|---|
| P4-D1 | Defect (a resource never released; `main` too, both backends) | a type with a scope-end hook, updated from itself: the hook runs AT the update, on the record still in use, and not at the scope's end (`drop 1 uses 0`, then `end 1`); in a loop it never runs.  A field write on the same record runs it once, at the end (`d03`), which is what LOFT_DATA.md § Scope end gives: a whole copy moves the value, and its owner's death releases it | `cost/d01`, `d02`; the store checker reports the straight-line form (`store-copied-lease … released without its drop hook`) and is silent on the loop | the compiler; the checker's miss on the loop is its own row |
| P4-L1 | Docs | LOFT_DATA.md § Structs says the base keeps its value; for a type with a hook the update moves it and a read of the base is refused | `cost/d04`, `d05` | the sentence, with the hook rule it follows from |
| P4-G1 | Gap | a `&` parameter is refused as the base of an update (*"the base after `..` must be a `Unit` … got &Unit"*), so a function that changes its caller's record cannot use the form; under the ruling it is the in-place case itself | `cost/g01` | the compiler; `(E-Record)` names no such exception |
| P4-N1 | Cost | the self-update pays two copies of the record, a fresh update one | `cost/t01`: 82 ms against 38 ms | the builder; it goes with U3 |
| P4-N2 | The bar | OCAML_BAR E1 and E2 read "not measured": measured here — the kept old list and the kept old tree are copied whole; the by-index form shares | `cost/t09`, `t12`, `e12` | the tier's verdict is C17's |

Noted, not examined: under `LOFT_STRICT_STORES=1` alone the reducer over an 80 KB state
stops at the 1 GiB store limit after 13,413 steps (13,413 stores of the state counted in
use), where the plain interpreter runs 20,000 inside the same limit; `t04` is sized to
fit the mode.

## Not crossed

The update against the other families and the configurations — the batch P4 owes: a
variant base (`..(n as Bin)`), a generic struct, a `const` field, a keyed element as the
target (where the update may write the key, P3-D11's neighbour), a base that is a place
return, an update inside a closure and under `par`, `#width 32`, the browser and a
library; the declaration-order pair of each.  Of the in-place forms: a named field that
reads a child of the base, and a base captured by a closure in the same statement.
