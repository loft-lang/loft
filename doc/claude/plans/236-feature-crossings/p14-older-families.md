<!-- Copyright (c) 2026 Jurjen Stellingwerff -->
<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->

# P14–P19 — the six families that had no pass

Passes P2–P12 were cut from the additions of the 2026-11 and 2026-12 cycles, so six of
the twenty surface families had no crossing pass done or queued
([families.md § What the list says](families.md#what-the-list-says)).  The owner added
them to this plan on 2026-12-07.  This page is their inventory, as
[p1-inventory.md](p1-inventory.md) is for P2–P12: what each family holds, what the
earlier passes already left at its door, and where its pass starts.  Nothing here is
probed yet.

- [The six passes](#the-six-passes)
- [How they differ from P2–P12](#how-they-differ-from-p2p12)
- [P14 — types and conversion](#p14--types-and-conversion)
- [P15 — expressions and evaluation order](#p15--expressions-and-evaluation-order)
- [P16 — tuples](#p16--tuples)
- [P17 — closures and function values](#p17--closures-and-function-values)
- [P18 — generators](#p18--generators)
- [P19 — stored data](#p19--stored-data)

## The six passes

The measures are those of [families.md § The families](families.md#the-families), taken
on `main` at `0526fcd0e` (2026-12-03): the rules the family holds, how many a `src/`
site cites, how many have a cell in the language suite and the cells under them, and
with how many of the other nineteen families the crossings ledger has a row.

| Pass | Family | Rules | Cited | With a cell / cells | Pairs, of 19 | Catalogue |
|---|---|---:|---:|---:|---:|---|
| P14 | 1 Types and conversion | 25 | 25 | 18 / 43 | 4 | @F3 scalars, @F4 sized integers, @F5 conversions, @F45 `sizeof`, @F46 aliases, @F97 `len` and `size`, @F107 reflection |
| P15 | 11 Expressions and evaluation order | 15 | 9 | 13 / 33 | 6 | @F27 `if` as an expression, @F31 `break` and `continue`, @F37 the operator set |
| P16 | 4 Tuples | 12 | 11 | 8 / 27 | 4 | @F11 tuples |
| P17 | 8 Closures and function values | 15 | 14 | 15 / 72 | 5 | @F22 closures and lambdas, @F23 function references |
| P18 | 16 Generators | 13 | 11 | 12 / 42 | 4 | @F34 `yield`, `yield from` |
| P19 | 19 Stored data: layout, images, upgrade | 51 | 47 | 16 / 28 | 2 | @F93 paged and remote loading, @F108 lazy binding, @F123 foreign stores, @F127 store upgrade |

**Order (owner, 2026-12-07): P17 and P15 run ahead of P6.**  The plan's passes after P5
run P17, P15, P6–P12, P14, P16, P18, P19: the two with questions already waiting first —
what a capture is, and two rules of evaluation already found broken — then the passes
cut from the cycles, then the other two of the base and the two that rest on it
([families.md § The rings](families.md#the-rings--a-proposal-for-the-owner)).  A pass
keeps its number; the number is its name, not its turn.  The pacing rule holds for each
([README § In-plan policy](README.md#in-plan-policy)): a pass waits until at most one
earlier pass has rulings unbuilt on `main`, so P17 waits as P6 did.  Two of its four
questions are consequences of P4-R1 and P5-R1, which that wait builds.  P13 keeps its
place: its ratchet reads every "cannot" of the user docs, these families' included.

## How they differ from P2–P12

- **A family, not a feature.**  P2–P12 each cross what one cycle shipped — one rule of
  a family's thirty-five.  These six cross the family's whole crossing set
  ([families.md § A family's crossing set](families.md#a-familys-crossing-set--what-crossed-counts)):
  each other family as its operand and it as theirs, the idioms of the three bars, every
  configuration, and no rule of its own left without a cell.  They are the first passes
  after which a family can be locked.
- **The crossing is generated where the rules name positions.**  Four passes showed
  that a cell written by hand keeps the neighbouring axes constant
  ([outlook.md](outlook.md#the-implementation-repeats-itself)).  Each of these passes
  starts by asking which of its rules a generator can cross, and writes that first.
- **Meaning first where a question is already waiting.**  P17 starts with a table of
  what a capture is, before any crossing: a batch run over an unsettled meaning records
  answers nobody can call right or wrong.

## P14 — types and conversion

`types.md`'s C-, I-, T- and W- rules, less the four that belong to other families.
Seven of its 25 rules have no cell.

Where the pass starts:

- **A local bound to a variant literal has the variant's type** — met three times from
  three families.  P2-G1 (a generic enum's variant literal) and P2-G2 (a variant on an
  operator's left) are fixed; P5-G5 is open (`==`, `!=` and the enum's `to_<type>`
  against a value typed as the enum).  Three reports of one subject is the sign of a
  rule restated per consumer.  The crossing: every consumer of a value × the value typed
  as its variant, and as its enum.
- **A conversion at 32 bits.**  P5-D4: at `--width 32` a conversion to the plain integer
  is refused as the rules spell it; the build names it for the 64-bit type (`to_integer`
  written `-> i64`, reached by `as i64`) — ruled C26-B+: `as integer` there converts, then narrows.  The crossing: every conversion of @F5 × the two widths.
- **A link's type.**  P4-W1: a link to a local of a recursive record type is typed `T?`,
  a warning at 64 bits and an error at `--width 32`.
- **Outside idioms**: C's and Rust's `as` between widths, a narrowing that does not fit,
  `character` to and from its number, a text parsed to each scalar, an alias used where
  its type is.

## P15 — expressions and evaluation order

The rest of `operational.md` (E-Op, E-Left, E-IfT, E-Seq, E-Eq, E-Index …) and of
`grammar.md` (G-Prec, G-Assoc, G-Lex-Num).  Nine of its 15 rules are cited at a site,
the lowest share of any family.

Where the pass starts:

- **Two of its rules are already found broken, from the operators' side.**  `(E-Left)`
  and `(F-Args)`: an operand that builds its record where it stands runs after a later
  call (P5-D5).  `(E-Once)`: eight forms run a place's index two or three times (P5-D6,
  P5-D9).  Both are this family's rules; P5 met them because its matrix counts how often
  and when an operand runs.
- **The first thing to read**: whether `scripts/slot_matrix.py`'s cells count how often
  and when an operand runs, or only what it answers.  If only the answer, the pass's
  generator is that matrix with the two counters P5's operand matrix carries.
- **Outside idioms**: a short-circuit whose right side writes, an argument list whose
  members write the same variable, a compound form whose right side changes its place,
  C's precedence of the bit operators against comparison, the sign of `/` and `%`,
  `**`'s grouping, an `if` or a block as an operand, a labelled `break` out of a nested
  loop.

## P16 — tuples

`tuples.md` and `C-Tuple`.  Four of its 12 rules have no cell.

Where the pass starts:

- **A tuple with a text member by value** (candidate F7,
  [f7-tuple-by-value.md](f7-tuple-by-value.md)): partly built.
- **A captured tuple** is the lambda's own when written, where a captured scalar's write
  reaches the outer name ([p5 § Not crossed](p5-user-operators.md#not-crossed)) — shared
  with P17, which settles it.
- **Right so far**: a tuple handed through functions costs what its scalars cost
  ([p5 § What exists](p5-user-operators.md#what-exists)); `-> &(…)` is admitted (P2-G3).
- **The five restrictions the `loft-write` skill lists** — no single-element tuple, no
  named members, no walk or whole-tuple rendering, non-null scalar members, no compound
  form on a tuple — are each a "cannot": the pass checks each is a rule with a refusal
  cell, or lifts it.
- **Outside idioms**: several results from one call, `(a, b) = (b, a)`, a tuple taken
  apart in a `for` and in a `match`, a tuple as a key, a tuple in a vector and in a
  field, a tuple inside a tuple.

## P17 — closures and function values

`closures.md` and `T-Chk-Lam`.  Every rule has a cell; the chapter's own `OPEN:` line
warns that it moved four times in one day.

**Probed 2026-12-08, ruled (P17-R1): [p17-closures.md](p17-closures.md).**  The pass started with MEANING — what a capture is, for each kind of value — as a table
of candidate rules over the programs people write
([DESIGN_PROTOCOL.md](../../DESIGN_PROTOCOL.md)).  What waited on that table:

- **A captured tuple against a captured scalar**, above.
- **A lambda that writes a captured scalar reads the outer name's later write on its
  next call** ([p5 § Not crossed](p5-user-operators.md#not-crossed)).
- **P4-R1** (ruled, not built): a whole write to a capture rebinds the name.  P4-D5 is
  the defect under it.
- **P5-R1's consequence for a captured value struct** (`everywhere/e05b`,
  [p5 § What waits on the build](p5-user-operators.md#what-waits-on-the-build)).

Then the crossing.  **Outside idioms**: a counter that keeps its count between calls,
a closure made in a loop over the loop's variable (the trap of JavaScript, Go and
Python), a closure answered by a function and called after its frame ended, one stored
in a field and in a collection, one handed to a combinator, to a `par` worker and to a
generator, a function that calls itself through a name it captured.

## P18 — generators

`coroutines.md`.  One of its 13 rules has no cell.

Where the pass starts:

- **Right so far**: a generator whose items are operator results, and `next` in every
  `for` form (P5 `conc/n02`, `n03`); the shared cursor is built (candidate C10).
- **Store lifetime is the neighbour that matters**: a generator's frame lives between
  two `yield`s, so what it holds — a store, a link, a walk's place — is held across
  code the generator does not see.
- **Outside idioms**: a walk left early with `break`, with what the frame held
  released once; a generator that never ends, cut by a count; `yield from` another
  generator; one generator walked from two places; a generator handed to a function and
  stored in a field; a generator over a collection that is written while it rests.

## P19 — stored data

The rest of `layout.md`, `structures.md` and `allocator.md`: 51 rules, 16 with a cell —
the thinnest family under the walk — and two pairs.

Where the pass starts:

- **Sort the rules first.**  Many of the 51 say how a record lies in a store, which no
  program can observe.  The crossing set is the rules a program CAN observe: what a
  stored value answers after it is written, closed, opened, and opened by another build.
- **P11 takes one piece of it**: a store image under an older layout (@F127).  P19
  takes the rest, and P11's cells are its starting set.
- **Configurations of its own**: a store written at one width and read at the other;
  written by the interpreter and read by `--native`; read over the network
  (`LOFT_NET_PROFILE`); mapped read-only (@F123).
- **Outside idioms**: save and load a program's state; a field added, removed, renamed
  or moved between two runs; a file too large to load whole; data read in place from a
  buffer another library owns.
