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
The owner ruled the question the same day (P17-R1): **a written capture is a link**.

- [The reading](#the-reading)
- [The capture matrix](#the-capture-matrix) — 105 cells a backend, generated
- [The cells](#the-cells) — 22, 17 right
- [What it repeats from the earlier passes](#what-it-repeats-from-the-earlier-passes)
- [What a captured name is](#what-a-captured-name-is--ruled-p17-r1) — **ruled (P17-R1): a written capture is a link**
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
(§ What a captured name is).  105 cells; the interpreter with the store checks on and `--native` answer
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
What is new is the question below, ruled the same day, and it is the one those rulings share.

## What a captured name is — ruled (P17-R1)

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

**Ruled (owner, 2026-12-08): B — *"a written capture is a link"*.**  A name the
closure only reads is taken at the build, as an argument is at a call; a name the
closure writes is a link to the outer variable, and both sides see every write.  It is
what the build does for a number and a text in every cell that answers, on both
backends, and what LOFT_LITERALS.md § Closures says (*"writes propagate both ways"*);
the formal text of `(L-CapWrite)` is the one that differs.  It is decided where the
closure is compiled — does its body write the name — so nothing is tested at run time.
**71 of the matrix's 105 cells answer as ruled today; 34 do not.**

**What follows from it, without a further question** — the simplest reading of the
sentence, each a cell of the matrix:

- **A write INTO a captured value is a write of the name.**  A tuple's member and a
  value struct's field written inside a closure reach the outer name, as `x += 1` does
  for a number (`inner-into`, `into-count`).
- **Every kind alike.**  A tuple, an enum with fields and a record that was absent at
  the build, written inside, reach the outer name (13 cells and `x04`, today the
  closure's own).
- **The outer name's later whole write is seen by a closure that writes the name**, for
  a record and a collection as for a number (6 cells; today the closure keeps the old
  record).  A closure that only reads keeps the record of its build, as today
  (`(L-CapRebind)`).
- **A captured parameter is the function's own name**: written whole inside a closure
  it rebinds the parameter and leaves the caller's record, as P4-R1 says a whole write
  to a parameter does (4 cells; today refused, P17-G1).
- **A reader beside a counter has an answer** — the reader holds the value of its build
  — but the refusal of two closures over one written scalar is a decided limit (@C74),
  and lifting it is a call of its own.  The same for a write to a captured `&` scalar
  parameter (@C115): under the ruling it is a link to a link.

**What the ruling costs.**  Adding a write to a closure's body changes whether the
closure sees the outer's later writes.  Under A that could not happen; A would have
changed the documented behaviour of a reading closure and needed a rule that each pass
of a loop has a variable of its own.

**What waits on the build.**  The 34 cells; `(L-CapWrite)`'s text and LOFT_DESIGN.md
§ Closure capture, which say the outer's later write is not seen; the rule's `@C` id
and its guard.  Not measured: how many programs rest on a WRITING closure keeping the
old record after the outer name is rebound.

## Found

| ID | Kind | What | Cells | Owner |
|---|---|---|---|---|
| P17-R1 | **Ruling (owner, 2026-12-08)** | **A written capture is a link**: a name the closure only reads is taken at the build as an argument is; one it writes is a link to the outer variable | [§](#what-a-captured-name-is--ruled-p17-r1); `capture_matrix.py`, 71 of 105 as ruled | the rule's text, its `@C` id and guard: with the build |
| P17-C1 | Rule conflict | `(L-CapWrite)` and LOFT_DESIGN.md say the outer's later write is not seen; LOFT_LITERALS.md says both ways; the build does both ways | `count-outer-count`, `outer-count`, 4 scalar kinds | settled by P17-R1: both ways; the two texts follow the build |
| P17-D1 | Defect (silent) | a tuple written inside a closure — whole or one member — is the closure's own; the outer tuple is unchanged and no lost write is told.  Wrong under A, B and C | 8 matrix cells | the compiler |
| P17-D2 | Defect (silent) | an enum with fields written whole inside a closure is the closure's own | `enum inner-whole`, `parameter`, `reader-and-counter` | the compiler |
| P17-D3 | Defect (the run stops, both backends) | the outer name of a captured enum with fields, written whole after the build, frees a store twice; the store checker reports it | `cross/x07`; 3 matrix cells | the compiler: `(L-CapRebind)`, `(L-CapOwn)` |
| P17-D4 | Defect (silent) | a variant literal that reads the captured name it is assigned to answers null inside a closure | `cross/x08`; `enum count-twice`, `escape` | the compiler: `(E-Record)`, P4-D2's form |
| P17-D5 | Defect (silent) | a closure's whole write to a record that was absent at the build does not reach the outer name | `cross/x04` | the compiler; `(L-CapHeap)` shares nothing when there is no record |
| P17-G1 | Gap | a captured record or collection PARAMETER written whole inside a closure is refused (*"Cannot replace the whole value of the captured parameter"*), where a scalar parameter is admitted and stays the function's own | 4 matrix cells | admitted under P17-R1: the parameter rebinds |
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
