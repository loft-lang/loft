<!-- Copyright (c) 2026 Jurjen Stellingwerff -->
<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->

# P17 — closures: what a captured name is

The first batch of @PLN236's pass over closures and function values
([formal/closures.md](../../formal/closures.md)), started at the owner's word on
2026-12-08 ahead of the pacing rule, because it repeats questions the earlier passes
already asked.  Nothing in loft was changed.  Measured on `main` at `dc17c73ce`;
probes in [probes/p17-closures/](probes/p17-closures/).  The idioms a programmer brings
answer right.  What the batch found is underneath them: **a write to a captured name
means four different things, by the kind of value the name holds**, and the three texts
that describe it — the formal chapter, the user docs, the build — give three answers.

- [The reading](#the-reading)
- [The capture matrix](#the-capture-matrix) — 105 cells a backend, generated
- [The cells](#the-cells) — 22, 17 right
- [What it repeats from the earlier passes](#what-it-repeats-from-the-earlier-passes)
- [What a captured name is (P17-Q1)](#what-a-captured-name-is-p17-q1) — the owner's call; B recommended
- [Found](#found)
- [Not crossed](#not-crossed)

## The reading

A closure over a counter, a total, a log, a record or a growing vector does what the
programmer of any language expects: the counter counts, the caller reads the count,
two closures write one record, a closure made in a loop holds that pass's value.  Every
idiom tried is right on both backends but one, and that one is refused with its cure
named.

The trouble starts when both sides write.  `x = …` inside a closure reaches the outer
name for a number and a text; replaces the outer record in place for a struct and a
vector; and silently stays the closure's own for a tuple, an enum with fields and a
record that was absent.  `x = …` outside, after the closure is made, reaches the closure
for a number the closure also writes, and for nothing else.  The formal chapter has a
rule for each of these — nine capture rules, by kind — and no sentence that says what
a captured name is.  That is one rule collecting exceptions, and it is the same
question P2, P4 and P5 each settled for a bind, a plain name and a value struct.

## The capture matrix

[capture/capture_matrix.py](probes/p17-closures/capture/capture_matrix.py) crosses 10
kinds of captured value (integer, `integer?`, float, text, a tuple, a value struct, a
struct, an enum with fields, a vector, a vector of records) with 12 orders of reads and
writes on the two sides: the closure reads; the outer name is written whole or into
after the build; the closure writes whole or into; it counts twice; it counts, the outer
writes, it counts again; a reading closure beside a counting one; the closure leaves its
function; the captured name is a parameter.  Each cell prints what the closure answers
and what the outer name holds, and the script gives the answer of three candidate rules
(§ P17-Q1).  105 cells; the interpreter with the store checks on and `--native` answer
alike in every one.

| Kind | Cells | What a write does today |
|---|---:|---|
| integer, `integer?`, float, text | 36 | **rule B in all 32 that answer**: read only, the closure holds the value of its build; written by the closure, the name is shared both ways.  A reader beside a counter is refused, as decided (@C74) |
| struct, vector, vector of records | 36 | **rule C** (the chapter as written): a whole write inside replaces the shared contents; the outer name written whole afterwards moves away, and the closure keeps the old record — also when the closure writes it |
| tuple | 12 | **no rule, 8 cells**: a write inside — whole or to a member — is the closure's own; the outer tuple never changes, and nothing says so |
| value struct | 12 | as a struct, where P5-R1 makes it a value; 2 cells fit no rule |
| enum with fields | 9 | **1 right**: a whole write inside is the closure's own (5 cells, 4 of them answering null), and the outer name written after the build frees a store twice (3) |

Of the 105: 52 are the same under every rule, 27 pick a rule (9 A or B, 10 B or C, 6 C,
2 A), 15 fit none, 11 are refused — 4 as decided, 4 a captured parameter written whole,
3 the double free.

## The cells

22 cells with a hand-computed answer, [idiom/](probes/p17-closures/idiom/) and
[cross/](probes/p17-closures/cross/): **17 right**, the same 17 on the interpreter, at
`--width 32`, on `--native`, on `--native --ship` and in the browser.  The store checker
is silent on 21 and reports `x07`.

**Right.**  Two counters from one factory count apart (`i01`); a closure made in a loop
holds that pass's loop variable, also when kept past the loop — the trap of JavaScript,
Go and Python is not there (`i02`); a callback in `map` adds to an outer total (`i03`);
a counting closure handed to a function (`i04`), kept in a struct field (`i05`), made
inside a closure, reading and writing (`i06`, `i06b`); over a loop variable that is a
record (`i07`), a pattern's capture (`i08`) and a link (`i10`); a text log (`i12`); two
closures over one record (`i14`); a returned closure that grows its vector (`i15`).

**Not right.**

| Cell | What | Today |
|---|---|---|
| `i09` | a function value that calls itself by its name | refused, the message names the cure (a file-scope `fn`) |
| `x04` | a closure fills a record that was absent at the build | the outer name stays absent, silently (`1 -1` for `1 4`) |
| `x06` | a reading closure over a value struct holds the value of its build (P5-R1) | reads the outer's later write (`100 100` for `10 100`); waits on P5-R1's build |
| `x07` | the outer name of a captured enum with fields, written after the build | the answers print, then *"a store was freed twice"*, both backends |
| `x08` | `x = A { a: ea(x) + 1 }` inside a closure, `x` captured | answers null (`null null` for `11 12`), silently; the same line outside a closure answers 11 |

## What it repeats from the earlier passes

| Earlier | What it settled | In a closure |
|---|---|---|
| P2-R1 | a bind copies; `&` is the link | holds: a bind of a capture inside a closure is a copy, and the lost write is told (`x02`).  The capture itself is not a bind: a record is shared |
| P4-R1 | a plain name rebinds, only `&` writes its place | **the opposite for a captured record**: `u = Unit { hp: 0, ..u }` inside a closure writes the outer record (`x01`, `7 0`); it rebinds for a tuple and an enum; outside, it rebinds.  A captured PARAMETER written whole is refused |
| P4-D2 | a literal that reads its target | the form inside a closure over an enum answers null (`x08`) |
| P4-D4 | a loop variable rebound frees a store twice | the same fault on a captured enum rebound (`x07`) |
| P3, (L-CapRef) | a link is followed | holds: a closure over a `&S` parameter and over `l = &r` writes the place (`x05`, `i10`) |
| P5-R1 | a value struct is a value everywhere | not built: captured, it is a struct (`x06`; 5 matrix cells) |
| P5-D9, P5-G5 | an enum with fields answers differently from a struct | again: 8 of its 9 matrix cells are not right, where a struct's are |
| P5, (E-Asgn-Compound) | a compound form through a type's own operator | holds on a captured record (`x03`) |

Most of what is wrong here is an earlier pass's finding met again at one more site.
What is new is the question below, and it is the one those rulings share.

## What a captured name is (P17-Q1)

The chapter says how each kind is captured and never what the name IS, so each new kind
— a tuple, an enum, an absent record, a value struct — got whatever its storage gave.
Three rules can be stated in one sentence each, and they answer differently:

- **A — one variable.**  A captured name is the outer variable.  Either side sees every
  write of the other.  JavaScript, Python, Go, Swift, C#.
- **B — taken at the build; a link when the closure writes it.**  A name the closure
  only reads is handed over when the closure is made, as an argument is at a call: a
  value is copied, a record is shared.  A name the closure writes whole is a link to
  the outer variable, both ways.  This is P2-R1's vocabulary, with the `&` inferred.
- **C — the chapter as written.**  A scalar's write lands outside and the outer's later
  write is not seen (`(L-CapWrite)`); a record written whole inside replaces the shared
  contents and the outer name rebound moves away (`(L-CapRebind)`).

| Program | A | B | C | Today |
|---|---|---|---|---|
| `x = 10; g = fn { x }; x = 100; g()` | 100 | 10 | 10 | 10 — also for a record |
| `c = fn { x += 1; x }; c(); x = 100; c()` | 101 | 101 | 12, and `x` is 12: the 100 is lost | 101 for a number; 12 for a record, with `x` 100 |
| the same, the outer write before the first call | 101 | 101 | 11 | 101; 11 for a record |
| `g` reads, `c` counts; `c(); g()`, a number | 11 | 10 | 10 | refused; a record answers 11 under each rule and today |
| a tuple, an enum, an absent record written inside | reaches the outer name | reaches | reaches | the closure's own |
| the user docs' example: `greeting = "Bye"` after the build | the closure greets "Bye" | "Hello" | "Hello" | "Hello" |
| every idiom cell (`i01`–`i15`) | as today | as today | as today | — |

**Recommended: B.**  It is what the build does for a number and a text in all 36 cells,
on both backends, and what LOFT_LITERALS.md § Closures says (*"writes propagate both
ways"*); the formal text of `(L-CapWrite)` is the one that differs, and C's lost update
is the answer no programmer would predict.  B is decided where the closure is compiled
— does its body write the name — so nothing is tested at run time.  It keeps the
documented *"captured at definition time"* and the loop cell `i02` without a rule about
loop variables.  And it is one sentence over every kind: a tuple, an enum, a value
struct and an absent record follow from it, where today each needs its own rule.

**What B changes.**  A record or collection the closure writes whole: the outer name
written whole afterwards is seen by the closure (today the closure keeps the old
record: 6 matrix cells).  A tuple, an enum with fields and an absent record written
inside reach the outer name (today the closure's own: 13 cells and `x04`).  A captured
record parameter written whole rebinds the function's parameter, as P4-R1 says a whole
write to a parameter does (today refused: 4 cells).

**What speaks for A.**  B has one property a reader may trip over: adding a write to a
closure's body changes whether the closure sees the outer's later writes.  Under A
that cannot happen.  A costs the documented behaviour of a reading closure, and needs a
rule that each pass of a loop has a variable of its own.

Not measured: how many programs rest on a WRITING closure keeping the old record after
the outer name is rebound.  A reading closure keeps it under B as today.

## Found

| ID | Kind | What | Cells | Owner |
|---|---|---|---|---|
| P17-Q1 | Question of meaning | what a captured name is; three rules, B recommended | the matrix | the owner |
| P17-C1 | Rule conflict | `(L-CapWrite)` and LOFT_DESIGN.md say the outer's later write is not seen; LOFT_LITERALS.md says both ways; the build does both ways | `count-outer-count`, `outer-count`, 4 scalar kinds | settled by P17-Q1 |
| P17-D1 | Defect (silent) | a tuple written inside a closure — whole or one member — is the closure's own; the outer tuple is unchanged and no lost write is told.  Wrong under A, B and C | 8 matrix cells | the compiler |
| P17-D2 | Defect (silent) | an enum with fields written whole inside a closure is the closure's own | `enum inner-whole`, `parameter`, `reader-and-counter` | the compiler |
| P17-D3 | Defect (the run stops, both backends) | the outer name of a captured enum with fields, written whole after the build, frees a store twice; the store checker reports it | `cross/x07`; 3 matrix cells | the compiler: `(L-CapRebind)`, `(L-CapOwn)` |
| P17-D4 | Defect (silent) | a variant literal that reads the captured name it is assigned to answers null inside a closure | `cross/x08`; `enum count-twice`, `escape` | the compiler: `(E-Record)`, P4-D2's form |
| P17-D5 | Defect (silent) | a closure's whole write to a record that was absent at the build does not reach the outer name | `cross/x04` | the compiler; `(L-CapHeap)` shares nothing when there is no record |
| P17-G1 | Gap | a captured record or collection PARAMETER written whole inside a closure is refused (*"Cannot replace the whole value of the captured parameter"*), where a scalar parameter is admitted and stays the function's own | 4 matrix cells | follows P17-Q1 |
| P17-G2 | Gap, told | a function value cannot call itself through its name; the message names the cure | `idiom/i09` | a feature candidate, on evidence |
| — | Known | a captured value struct is a struct | `cross/x06` | P5-R1's build |

## Not crossed

- **Configurations**: the matrix ran on the interpreter and `--native` only; the cells
  on all five.
- **The other kinds**: `hash`, `sorted`, `index`; a function value as the capture; a
  plain enum; a nullable record that is present.
- **The other neighbours**: a closure handed to a `par` worker and to a generator; one
  made in a generator's frame; generics (a closure over a `T`); a closure in a library
  called from outside it.
- **Ownership at the edges the chapter names**: `(L-CapKeep)`'s loop runs, `(L-CapOne)`'s
  arms, a closure copied out of a struct field — each has guards; none is crossed with
  the kinds above.
- **The chapter's decided refusals** (a capturing closure in a collection, two closures
  over one written scalar) as "cannot" claims with a cell each: P13's.
