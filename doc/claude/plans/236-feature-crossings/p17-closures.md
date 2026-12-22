<!-- Copyright (c) 2026 Jurjen Stellingwerff -->
<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->

# P17 — closures: what a captured name is

@PLN236's pass over closures and function values
([formal/closures.md](../../formal/closures.md)), started at the owner's word on
2026-12-08 ahead of the pacing rule, because it repeats questions the earlier passes
already asked.  Nothing in loft was changed.  Measured on `main` at `dc17c73ce`;
probes in [probes/p17-closures/](probes/p17-closures/).  Two batches, the same day.

The first found that **a write to a captured name means four different things, by the
kind of value the name holds**, and that the formal chapter, the user docs and the build
gave three answers.  The owner ruled it (P17-R1): **a written capture is a link**.

The second crossed the rest — the other kinds, every configuration, the neighbours, the
ownership edges, the decided limits and the docs' claims.  What it found is one level
up from the first: **a closure that writes its capture reaches a parallel worker past
the compile-time check**, by five routes.  The interpreter stops on a run-time lock; the
compiled build runs, and loses updates.  And a lambda that answers the type parameter
of a generic function crashes.

- [The reading](#the-reading)
- [The capture matrix](#the-capture-matrix) — 171 cells a configuration, 119 as ruled
- [The ownership matrix](#the-ownership-matrix) — 128 cells, 122 right
- [The cells](#the-cells) — 105, 81 right
- [A writing closure in a parallel worker](#a-writing-closure-in-a-parallel-worker)
- [A lambda that answers a generic's type](#a-lambda-that-answers-a-generics-type)
- [The other neighbours](#the-other-neighbours) — generators, a library, the decided limits, the docs
- [What it repeats from the earlier passes](#what-it-repeats-from-the-earlier-passes)
- [What a captured name is](#what-a-captured-name-is--ruled-p17-r1) — **ruled (P17-R1): a written capture is a link**
- [One fact, asked in five places](#one-fact-asked-in-five-places) — a recommendation
- [Found](#found)
- [Not crossed](#not-crossed)

## The reading

A closure over a counter, a total, a log, a record or a growing vector does what the
programmer of any language expects: the counter counts, the caller reads the count,
two closures write one record, a closure made in a loop holds that pass's value.  Every
idiom tried is right on every configuration but one, and that one is refused with its
cure named.  So is a closure handed to a generator, made in a generator's frame, made
by a library, handed to one, and everything the user docs claim about closures.

The trouble starts when both sides write.  `x = …` inside a closure reaches the outer
name for a number and a text; replaces the outer record in place for a struct and a
collection; and silently stays the closure's own for a tuple, an enum with fields, a
function value and a record that was absent.  `x = …` outside, after the closure is
made, reaches the closure for a number the closure also writes, and for nothing else.
The formal chapter has a rule for each of these — nine capture rules, by kind — and no
sentence that says what a captured name is.  That is one rule collecting exceptions,
and it is the same question P2, P4 and P5 each settled for a bind, a plain name and a
value struct.

The second trouble is what a function type does not say.  `fn() -> integer` is the type
of a named function, of a closure that reads and of a closure that writes a variable of
its maker.  Five checks need to know which, each asks in its own way, and the routes one
of them follows another does not ([§ One fact](#one-fact-asked-in-five-places)).

## The capture matrix

[capture/capture_matrix.py](probes/p17-closures/capture/capture_matrix.py) crosses 16
kinds of captured value with 12 orders of reads and writes on the two sides: the closure
reads; the outer name is written whole or into after the build; the closure writes whole
or into; it counts twice; it counts, the outer writes, it counts again; a reading
closure beside a counting one; the closure leaves its function; the captured name is a
parameter.  Each cell prints what the closure answers and what the outer name holds, and
the script gives the answer of three candidate rules (§ What a captured name is).
**171 cells; the interpreter with the store checks on, `--width 32`, `--native`,
`--native --ship` and the browser answer alike in every one; 119 are as ruled.**

| Kind | Cells | As ruled | What a write does today |
|---|---:|---:|---|
| integer, `integer?`, float, text, a plain enum | 45 | 40 | **rule B**: read only, the closure holds the value of its build; written by the closure, the name is shared both ways.  A reader beside a counter is refused, as decided (@C74; 5) |
| struct, `struct?`, vector, vector of records, `hash`, `sorted`, `index` | 84 | 63 | **rule C** (the chapter as written): a whole write inside replaces the shared contents; the outer name written whole afterwards moves away, and the closure keeps the old record — also when the closure writes it (14).  A captured parameter written whole is refused (7) |
| tuple | 12 | 4 | **no rule, 8 cells**: a write inside — whole or to a member — is the closure's own; the outer tuple never changes, and nothing says so |
| value struct | 12 | 7 | as a struct, where P5-R1 makes it a value (4); the parameter is refused (1) |
| enum with fields | 9 | 2 | a whole write inside is the closure's own (4), and the outer name written after the build frees a store twice (3) |
| function value | 9 | 3 | **no rule, 6 cells**: `x = other_fn` inside is the closure's own, silently |

Of the 171: 92 are the same under every rule, 43 pick a rule (11 A or B, 16 B or C, 14 C,
2 A), 20 fit none, 16 are refused — 5 as decided, 8 a captured parameter written whole,
3 the double free.  In the browser the three print the fault after the answer, where
the other four stop.

The first batch ran 10 of the kinds on two configurations: 105 cells, 71 as ruled.  The
same ten are 72 now, because the enum's count reads before it writes — its literal that
reads the name it is assigned to is a fault of its own (`cross/x08`) and hid the
capture's answer in two cells.  A keyed collection's count is written the same way for
the same reason (`cross/x09`).

## The ownership matrix

[own/own_matrix.py](probes/p17-closures/own/own_matrix.py) crosses the same 16 kinds
with the 8 edges the chapter names for a closure record's lifetime: a closure built on
each pass of a loop and dropped, one pass kept in a name declared outside, the kept one
counting on; closures in the two arms of an `if`, in an arm that returns and after it,
in two `if`s that can both run; a fn-ref copied out of a struct field that is then
overwritten; a struct with a counting closure answered by a function, then rebound.
**128 cells: 122 right on the interpreter and at `--width 32`, 123 on `--native`,
`--native --ship` and in the browser.**  The static store checker
(`LOFT_OWN_ORACLE=check-records`) reports nothing on any of them.

| Edge | Rule | Right of 16 |
|---|---|---:|
| a loop's passes, dropped / one kept / the kept one counts on | `(L-CapKeep)` | 15 / 16 / 16 |
| opposite arms / an arm that returns / two `if`s | `(L-CapOne)` | 16 / 11 / 16 |
| copied out of a field / a struct answered and rebound | `(L-CapKeep)`, `(L-Escape)` | 16 / 16 |

The six: five are one refusal — a written scalar in an arm that returns and in the code
after it, refused as *"captured by 2 closures"* where one of the two is built on any run
(P17-G4).  The sixth is an enum with fields written by a closure built on each pass of a
loop: the interpreter stops on *"a store was freed twice"*, `--native` answers 69, and
the static checker is silent (P17-D3).

## The cells

105 cells with a hand-computed answer: **81 right** on the interpreter and at
`--width 32`, 83 on `--native`, `--native --ship` and in the browser.  The two more are
`gen/g10` and `g11`, whose answer is right and whose unfreed store only the
interpreter's check sees.  The static store checker reports `cross/x07` and nothing else.

| Group | What | Cells | Right |
|---|---|---:|---:|
| [idiom/](probes/p17-closures/idiom/) | what a programmer brings from another language | 14 | 13 |
| [cross/](probes/p17-closures/cross/) | the earlier passes' rulings inside a closure | 9 | 4 |
| [par/](probes/p17-closures/par/) | a parallel worker and a parallel arm | 18 | 12 |
| [gen/](probes/p17-closures/gen/) | generators | 12 | 10 |
| [generic/](probes/p17-closures/generic/) | a closure in a generic function | 12 | 6 |
| [library/](probes/p17-closures/library/) | across a library's boundary | 10 | 8 |
| [refused/](probes/p17-closures/refused/) | the chapter's decided limits and the cures they name | 12 | 10 |
| [docs/](probes/p17-closures/docs/) | the claims of the user docs, as programs | 18 | 18 |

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
| `x07` | the outer name of a captured enum with fields, written after the build | the answers print, then *"a store was freed twice"*, every configuration |
| `x08` | `x = A { a: ea(x) + 1 }` inside a closure, `x` captured | answers null (`null null` for `11 12`), silently; the same line outside a closure answers 11 |
| `x09` | `h = [K { k: 1, a: h[1].a + 1 }]` for a `hash`, a `sorted` and an `index` — no closure in it | reads its target empty (`0 0 0 11` for `11 11 11 11`), silently; a vector is right |
| `par/p13`–`p17`, `library/l08` | a closure that writes its capture, in a parallel worker | [§](#a-writing-closure-in-a-parallel-worker) |
| `generic/t05`, `t06`, `t08`, `t09`, `t10`, `t11` | a lambda that answers the generic's `T` | [§](#a-lambda-that-answers-a-generics-type) |
| `gen/g10`, `g11` | a generator dropped before its end, a closure in its frame | the answer is right; what the closure adopted is never freed |
| `library/l09` | a caller builds a library's struct with a capturing closure in its field | the LIBRARY's own function stops compiling |
| `refused/r10` | two counters, each over its own variable, in two values of one struct type | refused: *"`x` is … captured by 2 closures"*; it is captured by one |
| `refused/r11` | a written scalar in an arm that returns and after it | refused the same way; one closure is built on any run |

## A writing closure in a parallel worker

The rule is decided (@C93, [THREADING.md](../../THREADING.md)): a worker's inputs are
read-only, and *"a write to shared parent state is a data race, which loft disallows
rather than run"* — at compile time, where the worker is named.  The direct forms are
refused, each with its cure: a function value as the worker (`p07`), a capturing closure
as a worker's function argument or in a tuple argument (`p08`, `p09`), a capturing fold
(`p10`), a worker that writes a record handed to it (`p11`), an arm that writes an
enclosing local (`p12`).  A closure a worker makes over its own locals and reads of its
parameters is right (`p01`, `p02`), and so is a closure made in an arm (`p06`).

**Five routes carry a closure that writes its capture into a worker, and none is
refused:**

| Route | Cell |
|---|---|
| the closure is the field of a struct argument | `par/p13`, `p13b` |
| …or of a variant argument | `par/p14` |
| the worker makes a closure that writes the worker's record parameter — `p11` with the write inside a lambda | `par/p15` |
| a `parallel` arm calls a closure made outside it, or hands it to a named function | `par/p16`, `p17` |
| a library runs the workers; its caller builds the struct | `library/l08` |

| Configuration | What happens |
|---|---|
| the interpreter, `--width 32` | the run stops at a worker's write: a Rust panic, *"Write to read-only store … (locked by: borrow_locked_for_light_worker)"*, exit 101, a backtrace, no line of the program |
| `--native`, `--native --ship` | the program runs.  `p13b` — 400 items, 1000 calls each, 4 workers — must count 400,000 and printed 190,306 and 262,517; six more runs gave 400,000 twice, 340,593, 320,516, 299,553 and 390,758.  Nothing is reported.  The four-item cells print the right count |
| the browser | one thread: 400,000 |

So one program has three behaviours, and the compiled one is a wrong answer that
differs from run to run.

**What the rule gives, without a further question.**  P17-R1 says a written capture is
a link, and a worker already takes no link: a `&` parameter of a worker is refused
(*"a par worker's inputs are read-only"*).  So a closure that writes a captured name, or
writes into a captured record, is refused by whatever route it reaches a worker, and a
closure that only reads is admitted — it holds values taken at its build.  That is what
`p05` and `library/l08b` do today, and they are right.  Today's refusal of every
capturing closure as a direct function argument (`p08`) is wider than this and stays as
decided.  The cells expect the refusal the direct form gets.

### The build (P17-D6)

**The invariant.**  No closure that writes a captured name, or writes into a captured
value, runs in a `par` worker or a `parallel` arm, whatever route brings it there.
The compiler decides this; nothing is checked at run time.

**The fact, computed in one place.**  `closure_writes_capture(lambda)`
(`src/scopes/par_writes.rs`) asks whether the lambda writes a capture.  It runs the
worker write walk over the lambda's body, with the closure record as the tainted root,
so it follows the calls the body makes as the worker check does.  The lambda's
`mutated_captures` list cannot answer this: it is syntactic.  Probed with a write
through a callee (`bump(r)`) and through a nested lambda, the outer lambda's list was
empty for both.

**Three sites ask it, one per route:**

| Route | Site | Cells |
|---|---|---|
| a worker builds a writing closure over state it was handed | the worker write walk: a closure BUILT from tainted state, whose lambda writes the capture filled from it, is a write of that state.  The same rule, applied inside a lambda, covers a nested lambda | `p15` |
| a struct or variant argument carries the closure, directly or through a library's function | `closure_flow.rs`, after every body is final: a worker argument whose value carries a writing closure is refused at the `par` site, and a call argument that does is refused at the call when the callee hands that parameter to a worker, directly or through a further call (the fixpoint the keep check already runs) | `p13`, `p13b`, `p14`, `l08` |
| a `parallel` arm calls or hands on a closure made outside it | the arm check in `parallel.rs`: the closure's written captures are enclosing writes | `p16`, `p17` |

A value carries a writing closure when the function writes such a lambda into a field
or payload rooted at it: `OpSetInt4(x…, pos, FnRefDnr(t))`, with `t` set to the
lambda's number.  A variable it was assigned from carries the same closure.

**What stays admitted.**  A closure that only reads (`p05`, `l08b`).  A closure a
worker makes over its own locals (`p02`).  A closure an arm makes (`p06`).

### The build (P17-D3, D2, D4)

**The cause.**  `(L-CapHeap)` shares a captured record, and an enum with fields is a
record in a store, but `Parser::closure_attr_type` mapped a struct, a vector and every
keyed collection to the shared `DbRef` and let the struct-enum fall through to an inline
copy.  Each D3, D2 and D4 symptom follows from that one copy:

| Symptom | Through |
|---|---|
| a rebind of the local frees a store twice, or leaks (`x07`) | the local stayed `captured`, so the move hand-off and the in-place rebind both stood down, while no record held its store |
| the loop form frees twice on the interpreter only | the pass's rebuild released the displaced capture as `OpGetDbRef` from a slot that held the enum inline |
| a write inside the closure, or through the variable after the build, is not seen (D2) | each side had its own copy |
| `x = A { a: ea(x) + 1 }` inside the closure answers null (D4, `x08`) | the variant reset cleared the copy before its value read it |

**The cure, at the storage decision.**  The struct-enum is shared like a struct
(`LOFT_NO_ENUM_CAPTURE_SHARE` copies it again).  Four sites read the same fact, and each
now treats the enum as it treats a struct:

- the body reads the capture back as the enum, so a variant literal converts;
- a capture read is not taken for a `reference<E>` field (`is_stored_ref_read`), so a rebind
  inside the closure does not repoint;
- the capture slot is a place whose self-reading literal stages first (`capture_slot_place`);
- the closure record adopts the local's store when the closure outlives the frame
  (`capture_adoption_owns_free`), and @C185 and the captured-parameter refusal ask
  `closure_attr_type` (or the same type list) rather than `Reference` alone.

**The checker.**  The records report a closure build that releases through a capture slot
holding its value inline (`release_through_inline_slot`).  The heap graphs do not follow
a slot's storage form, so they cannot veto that finding.  With the cure off, `x07`, the
literal, variable, call and `E?` rebinds, and the loop form all read CAUGHT.

**Measured.**  The enum row of `capture_matrix.py` went from 2 to 6 of 9 as ruled.
`count-outer-count` and `outer-count` give the struct's rule-C answers (P17-R1's build).
`parameter` is now refused as the struct is (P17-G1).  The 20-cell matrix behind the
suite cell answers its hand-computed values on both backends, with the store checks on.

## A lambda that answers a generic's type

`make_adder` with the type a parameter:

```loft
fn keep<T>(x: T) -> fn() -> T { fn() -> T { x } }
fn main() { a = keep(7); println("{a()}"); }
```

The interpreter crashes (SIGSEGV; for a text it prints the answer and then panics), and
`--native` refuses: *"the C backend does not carry this program yet: main: a function
value __lambda_keep_0_in_i_7integer_n_keep with a hidden __retbuf buffer"*.
[generic/generic_matrix.py](probes/p17-closures/generic/generic_matrix.py) crosses 6
lambda shapes with 8 types for `T` — 48 cells, 31 right, the same 31 on both backends —
and puts the boundary at **a lambda that answers a `T` it captured**: the capture
itself, or a field of a captured generic struct (`t11`).

| The lambda | integer, float, boolean, text, tuple, plain enum | struct | vector |
|---|---|---|---|
| captures a `T` and answers it — called in place or returned | crash; `--native` refuses | frees twice in place; right when returned (`t07`) | frees twice |
| captures nothing, takes and answers a `T` | right (`t03`) | the answer IS the argument, then frees twice (`t10`) | right |
| captures an integer, takes and answers a `T` | right | frees twice | right |
| captures a `T`, answers an integer; takes a `T`, answers an integer | right (`t04`) | right | right |

The record column is a second fault: `r = g(s)` through a generic function whose lambda
answers `T` gives `r` and `s` one record — `r.a = 9` prints `9 9` where the same
function with the type written out prints `9 7` (`t10b`) — and the record is freed
twice, on every configuration.  A closure over a bounded `T` that calls the bound's
method, and a capturing closure handed to a generic function, are right (`t01`, `t02`).

## The other neighbours

**Generators — right, but for a walk left early.**  A counting closure handed to a
generator (`g01`), made in its frame and counting across yields (`g02`), a generator of
closures (`g03`), a closure over a generator sharing its cursor (`g04`), over the walk's
variable (`g05`), one closure in two frames (`g06`), a comprehension and `map` over a
generator (`g08`), two frames counting apart (`g09`).  `g07` is P17-R1 inside a frame:
the frame doubles a number between the closure's calls, and the closure counts on from
it.  A generator dropped before its end — after two reads (`g11`) or by `break` (`g10`)
— releases its frame's own record (`g11b`) and not what a closure in the frame adopted:
the interpreter's store check reports one store never freed, and the static checker is
silent.

**A library — right, with one refusal that lands on the wrong side.**  Counters from a
library's factory, a closure over a library's record writing its `pub` field, one made
inside writing its private field, a callback, a library closure over its file-scope
constant and its private function (`l01`–`l03`); a capturing closure handed to a library
function that keeps it is refused where the caller hands it over (`l04`, `l05`), and a
closure written outside does not reach a private field (`l06`).  `l09`: the caller
builds the library's `Holder` with a capturing closure in its field — which a struct
field may hold — and the library's `pub fn hold(f) -> Holder { Holder { f: f } }`, which
the program does not call, stops compiling: *"only inline lambda literals can be stored
in fn-ref struct fields; non-inline … sources are not yet supported when the source
closure may capture (P215-deferred)"*, at a line of the library.

**The decided limits — as decided, and the cures work.**  A capturing closure in a
collection, by literal and by append (`r01`, `r02`); a struct holding one in a vector
and in a keyed collection, also when built before it is put in (`r03`, `r04`); two
closures over one written scalar (`r05`); a write to a captured `&` scalar (`r06`).
Each message names a cure, and each cure runs: the state in a struct beside a function
that captures nothing (`r07`), the shared state in a record (`r08`), a local copy
written back (`r09`).  Two refusals reach further than their reason: `r10` and `r11`.

**The docs — every claim holds.**  18 claims of LOFT_LITERALS.md § Closures,
LOFT_DESIGN.md § Closure capture, LOFT_DATA.md and the chapter's conformance list, each
as a program: 18 right.  One sentence is out of date in its wording: § Who frees a
shared capture names `ch = w.chunks[1]` as a local that views into something else.
Since P2-R1's build a bind copies, so a closure over `ch` writes the copy, and over
`l = &w.chunks[2]` the element (`docs/d09`).  The `loft-write` skill's second trap says
the same of a struct-element bind and warns off a swap through a temporary, which now
swaps.

## What it repeats from the earlier passes

| Earlier | What it settled | In a closure |
|---|---|---|
| P2-R1 | a bind copies; `&` is the link | holds: a bind of a capture inside a closure is a copy, and the lost write is told (`x02`).  The capture itself is not a bind: a record is shared |
| P4-R1 | a plain name rebinds, only `&` writes its place | **the opposite for a captured record**: `u = Unit { hp: 0, ..u }` inside a closure writes the outer record (`x01`, `7 0`); it rebinds for a tuple and an enum; outside, it rebinds.  A captured PARAMETER written whole is refused |
| P4-D2 | a literal that reads its target | the form inside a closure over an enum answers null (`x08`), and a keyed collection's literal reads its target empty anywhere (`x09`) |
| P4-D4 | a loop variable rebound frees a store twice | the same fault on a captured enum rebound (`x07`) and on one written by a closure built on each pass of a loop |
| P3, (L-CapRef) | a link is followed | holds: a closure over a `&S` parameter and over `l = &r` writes the place (`x05`, `i10`) |
| P5-R1 | a value struct is a value everywhere | not built: captured, it is a struct (`x06`; 4 matrix cells) |
| P5-D9, P5-G5 | an enum with fields answers differently from a struct | again: 7 of its 9 matrix cells are not right, where a struct's are |
| P5, (E-Asgn-Compound) | a compound form through a type's own operator | holds on a captured record (`x03`) |

Most of what is wrong in the first batch is an earlier pass's finding met again at one
more site.  What is new there is the question below, and it is the one those rulings
share.  What is new in the second batch — the worker, the generic — no earlier pass met.

## What a captured name is — ruled (P17-R1)

The chapter says how each kind is captured and never what the name IS, so each new kind
— a tuple, an enum, an absent record, a value struct, a function value — got whatever
its storage gave.  Three rules can be stated in one sentence each, and they answer
differently:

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
| a tuple, an enum, a function value, an absent record written inside | reaches the outer name | reaches | reaches | the closure's own |
| the user docs' example: `greeting = "Bye"` after the build | the closure greets "Bye" | "Hello" | "Hello" | "Hello" |
| every idiom cell (`i01`–`i15`) | as today | as today | as today | — |

**Ruled (owner, 2026-12-08): B — *"a written capture is a link"*.**  A name the
closure only reads is taken at the build, as an argument is at a call; a name the
closure writes is a link to the outer variable, and both sides see every write.  It is
what the build does for a number and a text in every cell that answers, on every
configuration, and what LOFT_LITERALS.md § Closures says (*"writes propagate both
ways"*); the formal text of `(L-CapWrite)` is the one that differs.  It is decided where
the closure is compiled — does its body write the name — so nothing is tested at run
time.  **119 of the matrix's 171 cells answer as ruled today; 52 do not.**

**What follows from it, without a further question** — the simplest reading of the
sentence, each a cell of the matrix:

- **A write INTO a captured value is a write of the name.**  A tuple's member and a
  value struct's field written inside a closure reach the outer name, as `x += 1` does
  for a number (`inner-into`, `into-count`).
- **Every kind alike.**  A tuple, an enum with fields, a function value and a record
  that was absent at the build, written inside, reach the outer name (18 cells and
  `x04`, today the closure's own).
- **The outer name's later whole write is seen by a closure that writes the name**, for
  a record and a collection as for a number (14 cells; today the closure keeps the old
  record).  A closure that only reads keeps the record of its build, as today
  (`(L-CapRebind)`).
- **A captured parameter is the function's own name**: written whole inside a closure
  it rebinds the parameter and leaves the caller's record, as P4-R1 says a whole write
  to a parameter does (8 cells; today refused, P17-G1).
- **A worker takes no link**, so no closure that writes its capture
  ([§](#a-writing-closure-in-a-parallel-worker)).
- **A reader beside a counter has an answer** — the reader holds the value of its build
  — but the refusal of two closures over one written scalar is a decided limit (@C74),
  and lifting it is a call of its own.  The same for a write to a captured `&` scalar
  parameter (@C115): under the ruling it is a link to a link.

**What the ruling costs.**  Adding a write to a closure's body changes whether the
closure sees the outer's later writes.  Under A that could not happen; A would have
changed the documented behaviour of a reading closure and needed a rule that each pass
of a loop has a variable of its own.

**What waits on the build.**  The 47 cells that are not a decided refusal;
`(L-CapWrite)`'s text and LOFT_DESIGN.md § Closure capture, which say the outer's later
write is not seen; the rule's `@C` id and its guard.  Not measured: how many programs
rest on a WRITING closure keeping the old record after the outer name is rebound.

### The build: one cell per written name

**The invariant.**  A name a closure writes is held in a cell, whatever its kind; the
outer function and every closure that writes it read and write it only through the cell.
A scalar already is (`scalars_to_box`, `__cell_<T>`).  `capture_matrix.py` (`run`, the
interpreter) has 126 of 171 cells as ruled; the 45 others:

| Cells | Kind | Today | Stage |
|---|---|---|---|
| 5 | a scalar read by one closure and counted by another | refused, @C74 — a decided limit | — |
| 8 | tuple: a write inside, or the outer's write after it (P17-D1) | the closure's own | 1 |
| 6 | fn value (P17-D9) | the closure's own | 1 |
| — | a generic `T` written inside (P17-D7 `t09`) | decided on the type variable | 1 |
| 18 | value struct and every heap kind: the outer's whole write after a writing closure | the closure keeps the old record | 2 |
| 8 | a captured record parameter written whole inside (P17-G1) | refused | 2 |

**What the scalar cell assumes.**  Probed by letting `cell_stem` accept a tuple
(`LOFT_PROTO_CELL_TUPLE`, removed): 3 of 12 tuple cells answered, 8 refused.  The read
is `OpGet<T>(cell, 0)` from a table of scalar ops (`auto_deref_boxed_scalar`) and the
write its `OpSet` twin, so `.0` read the cell and a whole write could not assign a tuple
to the cell's field.  A cell of any other kind reads and writes `cell.value` through the
ordinary field read and field assignment: one site for the read, one for each write
(the outer body's, the closure body's).

**Stage 1, the stack kinds.**  A tuple, a fn value and a `T` bound to a scalar are copied
when a closure only reads them, so nothing but the writers and the outer name ever reach
the cell.  A tuple with a text member and a fn value holding a closure record make the
cell own what its value owns.

**Stage 1, the fn value — what it needs beyond the tuple.**  Probed the same way
(`LOFT_PROTO_FN_CELL`, removed): 2 of 9.  A call `x()` resolves a fn LOCAL
(`try_fn_ref_call`) and finds a cell — "Unknown function x"; it has to call the cell's
`value` as `h.f()` calls a field.  `x = nx(x)` writes a call's answer into a fn field,
which `emit_fn_ref_field_write` refuses.  And a cell a program also stores a capturing
closure in becomes a field that can hold one, which `(L-FieldCall)` then forbids to pass
on — where the plain local may be passed today.  So the fn cell holds plain functions;
a capturing closure written into a name another closure writes has no cell yet.

**Stage 1, the generic `T` (`t09`).**  An instance substitutes types into the template's
IR, lambdas included (`instantiate_template_lambda`); whether a capture takes a cell is
decided while the TEMPLATE is parsed, where `x` is the type variable (`Reference` of
`T`'s def), so no instance boxes it.  Either the template boxes a written capture of a
type variable in a cell generic over `T`, substituted with the rest, or each instance
rewrites its substituted IR to the cell form.

**Stage 2, the nullable records (loft#2949): built 2026-12-22, by ruling A below.**  A captured
`S?` or enum-with-fields `E?` local a closure writes lives in a cell `__cell_opt_rec_<type>`, and
every closure over the name reads through it.  The dense records and collections are not built:
the fork below is theirs.

**Stage 2 waited on a fork.**  A struct binding copies (`y = x; x.a = 50` leaves `y.a`), so
for the outer function a cell overwritten in place cannot be told from a rebind.  But a
closure that only READS a record shares it (`(L-CapHeap)`), and the ruling says it keeps
the record of its build when the outer name is written whole — while a writing closure
over the same name sees the new one.  One cell gives the reader the new record; keeping
two records needs an owner decided on the run, which is no compile-time decision.  The
program that shows it: `g` reads `x.a`, `c` writes `x.a += 1`, then `x = S { a: 100 }`,
then `g()`, then `c()` — printing `c`'s first answer, `g`'s, `c`'s second and `x.a`: today
`11 11 12 100` on both backends, as ruled `11 11 101 101`, with one cell `11 100 101 101`.
The alternatives, each measured (the hand-spelled programs are `probes/p17-closures/fork/`):

| | What it does | The fork answers | Reader beside a writer, no whole write (8 heap kinds, right today) | Machinery |
|---|---|---|---|---|
| A | a name any closure writes is one cell; every closure over it, reader too, reads through it | `11 100 101 101` (hand-built with a shared holder, both backends) | unchanged, `11 11 11` | the stage-1 cell; no refusal, no owner question |
| B | refuse a reader beside a writer when the name is written whole after the reader's build (outer or inside a closure) | refused | unchanged — no whole write, no refusal | a text check, as @C74 |
| C | the reader copies at its build | `11 10 101 101` (hand-built, both backends) | **all 8 change** to `11 10 11` — it stops seeing the writer's field writes | a copy per reader |
| D | as ruled: the reader keeps its build's record across the whole write | `11 11 101 101` | unchanged | not spellable in loft (a struct bind copies); the record is shared until the write and split after it, so with the write under an `if` its owner is decided on the run — a run-time lifetime mechanism |

**Owner, 2026-12-17: A.**  C breaks eight right cells and D needs what the language forbids; the choice was A or B.  A
is what a closure over a variable does in most languages (the reader sees the rebind), and
for a scalar @C74 refuses the reader-and-writer pair today, so A would suggest admitting that
pair too.  B keeps the ruling's word for the reader and refuses only the fork.

## One fact, asked in five places

A recommendation of this stream, for the builder; nothing here needs the owner.

A function type does not say whether the value behind it captures, or whether it writes
what it captured.  Five checks need that, and each has its own way of finding out — their
messages come from five files of `src/parser/` (`collections.rs`, `parallel.rs`,
`closure_flow.rs`, `vectors.rs`, `closures.rs`):

| The check | Its message | Where it does not reach |
|---|---|---|
| a worker writes no parent state (@C93) | *"… writes captured `r` — a par worker's captured state is READ-ONLY"*, *"function argument for 'f' must be a named function or non-capturing"* | a closure in a struct or a variant; a write inside a lambda the worker makes; a library's worker (P17-D6) |
| an arm writes no enclosing state | *"cannot write or mutate enclosing-scope variable … inside a parallel arm"* | a closure the arm calls or hands on (P17-D6) |
| a collection holds no capturing closure (@C116) | *"a capturing closure cannot be passed to 'hold' as 'f': 'hold' keeps it …"* | it follows a closure through a call and into a library (`l04`, `l05`) — the one that does |
| a written scalar has one closure (@C74) | *"captured by 2 closures"* | it counts the closures of a function's text, so two that cannot both be built (P17-G4); and the closures of one struct type's field, so two over different variables (P17-G3) |
| a fn field takes a capturing closure only as a literal | *"only inline lambda literals can be stored in fn-ref struct fields"* | it fires in a function that fills the field from a parameter once any caller puts a capturing closure in that struct type's field, so a caller's closure fails a library (P17-G5) |

In [DESIGN_PROTOCOL.md](../../DESIGN_PROTOCOL.md)'s terms this is one invariant restated
at five sites, where a route one site misses is silent.  The collection rule already
carries the fact with the value, through calls and across a library.  The recommendation
is that one fact — *captures nothing, reads, or writes* — is computed once for a
function value and travels with it the way that rule's does, and that the five checks
ask it.  It is a compile-time fact; P17-R1 needs the same one to decide whether a
capture is a link.

## The re-run on the build (2026-12-16)

The batch was run again on `tuxedo-loft2` at `12ce2a3f23`, before any P17 build, to see
what the cycle's merges moved.  Three groups of cells had gone stale and were restated:

- `gen/g04`, `g06`, `g09`, `g11`, `g11b` stepped a generator with `next(a)`; the step is
  `a#next` now (C23-R9).
- `par/p14` bound a closure field by pattern, `Call { f } => f()`, which
  `(L-FieldCall)` (loft#2873) refuses.  It is matched `f: _` and called `c.f()`.
- The ownership matrix's `field-copy` and `field-return` edges keep a closure read out of a
  struct field, in a local or a return.  `(L-FieldCall)` refuses both, so each now wants
  that refusal (`refused: …` in `own_matrix.py`).

| Batch | 2026-12-08 on `main` | Now | What moved |
|---|---|---|---|
| capture matrix | 119 of 171 as ruled | 122 | the value struct a closure only reads is copied at the build (P5-R1's capture half) |
| ownership matrix | 122 of 128 | 122 | — the same six: P17-G4 (5), P17-D3's loop |
| cells | 81 of 105 | 87 | P17-D7's scalar column (fixed 12-09); `gen/` restated |

**The capture matrix, cell by cell, against the rulings.**  The 49 cells not as ruled:

- 14 heap cells (struct, `struct?`, vector, records, `hash`, `sorted`, `index`;
  `outer-count`, `count-outer-count`) answer by rule C.  P17-R1 is not built.
- 8 tuple, 4 enum with fields and 6 function-value cells write the closure's own copy:
  P17-D1, P17-D2 and P17-D9, the same ruling unbuilt.
- 2 value-struct cells (`outer-count`, `count-outer-count`) are P5-R1's write half.
- 3 enum cells stop on P17-D3's double free.
- 5 scalar `reader-and-counter` cells are refused as decided (@C74).
- 8 heap `parameter` cells are refused.  VP-R1 and VP-R9 rule that `=` on a captured
  parameter is refused ([value-or-place.md](value-or-place.md)), so P17-G1 is answered:
  the refusal is the ruled answer.  Its scalar twins are still admitted, until
  value-or-place step 9 is built.

**The cells still wrong:**

- P17-D5: `x04`; P17-D9 and P17-D7's `generic/t09` (a lambda that writes a captured
  `T`): each a written capture the ruling makes a link, built with P17-R1.
- The gap P17-G2 (`i09`): answered by Q31, ruled C — the refusal stands and now covers a rebinding too (`(L-CapSelf)`).
- `docs/` holds, 18 of 18.

**P17-D6 fixed on this branch.**  Every route is refused at compile time: `p13`, `p13b`,
`p14`, `p15`, `p16`, `p17` and `l08`, plus probes that write through a callee, through a
nested lambda, and through a captured record, and one that passes through two functions.
`p01`, `p02`, `p05`, `p06` and `l08b` are unchanged.  Two cells stay admitted beside them:
a worker closure that counts its own local over a record parameter (`202;204;206;208`), and
a reading closure in the same field type as a writing one (`1028`).

**Found on the way — P17-N1.**  `(L-FieldCall)` names its cure: match the field
`f: _` and call it on the matched value.  That cure draws `variant-field-unchecked`:
`match c { Call { f: _ } => c.f() … }` does not narrow `c` to `Call` inside the arm.  **Fixed**: a match arm proves its subject holds the variants its patterns name, from
the guard through the body, as `is` does (`LOFT_NO_ARM_VARIANT_PROOF`); guard
`N-Guard/a-match-arm-proves-its-subject-holds-the-variants-its-patterns-name`.

## Found

| ID | Kind | What | Cells | Owner |
|---|---|---|---|---|
| P17-R1 | **Ruling (owner, 2026-12-08)** | **A written capture is a link**: a name the closure only reads is taken at the build as an argument is; one it writes is a link to the outer variable | [§](#what-a-captured-name-is--ruled-p17-r1); `capture_matrix.py`, 119 of 171 as ruled | the rule's text, its `@C` id and guard: with the build |
| P17-C1 | Rule conflict | `(L-CapWrite)` and LOFT_DESIGN.md say the outer's later write is not seen; LOFT_LITERALS.md says both ways; the build does both ways | `count-outer-count`, `outer-count`, 5 scalar kinds | settled by P17-R1: both ways; the two texts follow the build |
| P17-D1 | Defect (silent) | a tuple written inside a closure — whole or one member — is the closure's own; the outer tuple is unchanged and no lost write is told.  Wrong under A, B and C | 8 matrix cells | **fixed** (R1 stage 1): a written tuple takes a cell, read and written as its `value` field (`LOFT_NO_STACK_KIND_CELLS`); tuple column 11 of 12, the twelfth @C74's; guard `L-CapWrite/a-tuple-a-closure-writes-is-a-link-to-the-outer-variable` |
| P17-D2 | Defect (silent) | an enum with fields written whole inside a closure is the closure's own | `enum inner-whole`, `count-twice`, `reader-and-counter`, `parameter` | **fixed** with P17-D3; `parameter` is refused as a struct's is (P17-G1) |
| P17-D3 | Defect (the run stops) | the outer name of a captured enum with fields, written whole after the build, frees a store twice; the static checker reports it.  The same enum written by a closure built on each pass of a loop frees twice in the interpreter only, and the static checker is silent | `cross/x07`; 3 matrix cells; `own_matrix.py enum loop-count` | **fixed**: [§ The build](#the-build-p17-d3-d2-d4); suite cells `L-CapHeap/a-captured-struct-enum-is-shared-as-a-struct-is`, `L-CapHeap/a-captured-struct-enum-a-callee-may-give-a-new-record-is-refused` |
| P17-D4 | Defect (silent) | a variant literal that reads the captured name it is assigned to answers null inside a closure | `cross/x08` | **fixed** with P17-D3: the capture slot stages as a place |
| P17-D5 | Defect (silent) | a closure's whole write to a record that was absent at the build does not reach the outer name | `cross/x04` | the compiler; `(L-CapHeap)` shares nothing when there is no record |
| P17-D6 | **Defect (silent on the compiled build)** | **a closure that writes its capture runs in a parallel worker**, by five routes the compile-time check does not follow.  The interpreter stops on a run-time lock with a Rust panic; `--native` runs and loses updates — 400,000 counted as 190,306 | `par/p13`–`p17`, `library/l08` | **fixed** (`8ff3285c9e`, `36b9dca3aa`): [§ The build](#the-build-p17-d6); suite cells `C-Det/a-closure-that-writes-its-capture-reaches-no-par-worker`, `C-Arms/an-arm-running-a-closure-that-writes-enclosing-state-is-refused` |
| P17-D7 | Defect (crash; and silent) | in a generic function, a lambda that answers a `T` it captured crashed the interpreter for a scalar, a text, a tuple and a plain enum, and `--native` refused it: fixed (d7de684c5e), the lambda's return now reads its type variables off the return type.  The record and vector columns answer right on both backends since (`generic_matrix.py`, 48 of 48).  Open: a lambda that WRITES a captured `T` (`t09`) — the template decides the cell on `T`, a type variable, so an instance at a scalar holds the variable inline while the lambda shares it: `10 10` in the interpreter, a refusal in `--native`; under P17-R1 the written capture is a link whatever `T` is, so it is built with the ruling | `generic/t05`, `t06`, `t08`, `t09`, `t10`, `t11`; `generic_matrix.py`, 43 of 48 | the compiler: `(G-Mono)`, `(B-Copy)` |
| P17-D8 | Defect (leak) | a generator dropped before its end does not release what a closure in its frame adopted; the static checker is silent | `gen/g10`, `g11` | **fixed**: a stopped frame releases what its body's end releases — each local that end frees, after the drop routine the body runs on it, where its scope holds every yield; the same fixed a frame local's hook never run, a record a loop's closure borrows and a call's lifted answer left allocated; the records report a stop's leak (`LOFT_NO_STOPPED_FRAME_CASCADE`, `LOFT_RECORDS_NO_STOP_LEAK`); guards `L-CapOwn/a-generator-stopped-before-its-end-releases-what-its-closures-adopted`, `G-Hold/a-generator-stopped-before-its-end-releases-each-heap-local-its-end-releases-once` |
| P17-D9 | Defect (silent) | a function value written inside a closure is the closure's own | 6 matrix cells | the compiler; settled by P17-R1 |
| P17-D10 | Defect (silent) | a `hash`, `sorted` or `index` literal that reads the name it is assigned to reads it empty — with no closure in the program | `cross/x09` | **fixed**: the literal's staged reads of its destination move to its head and the `=` clear goes after them, at a local, a field, a `&` parameter and a captured local in a lambda (`LOFT_NO_KEYED_STAGE_CLEAR`); guard `E-Asgn/a-keyed-literal-that-reads-the-collection-it-replaces-reads-it-before-the-clear` |
| P17-G1 | Gap | a captured record or collection PARAMETER written whole inside a closure is refused (*"Cannot replace the whole value of the captured parameter"*), where a scalar parameter is admitted and stays the function's own | 8 matrix cells | admitted under P17-R1: the parameter rebinds |
| P17-G2 | Gap, told | a function value cannot call itself through its name; the message names the cure | `idiom/i09` | **answered** by Q31 (ruled C): refused, bound or not, `(L-CapSelf)` |
| P17-G3 | Gap, and its message | two counters, each over a variable of its own, kept in two values of ONE struct type are refused; the message says each variable is *"captured by 2 closures"*, which it is not.  Two struct types are admitted | `refused/r10`, `r10b` | **fixed**: the refusal counts each closure's own captures, not the record one fn field's closures share (`LOFT_NO_OWN_CAPTURE_COUNT`); guard `L-CapWrite/two-counters-kept-in-one-struct-type-are-two-closures-over-a-variable-each` |
| P17-G4 | Gap | @C74 counts the closures in a function's text: two that cannot both be built — an arm that returns, and the code after it — are refused, where `(L-CapOne)` already knows they are exclusive | `refused/r11`; 5 `arms-return` cells | **fixed**: @C74 asks `(L-CapOne)`'s exclusivity walk, keyed by lambda (`LOFT_NO_EXCLUSIVE_CAPTURERS`); @C74's text narrowed to closures that can coexist; guard `L-CapWrite/closures-that-cannot-both-be-built-may-write-one-scalar` |
| P17-G5 | Gap, addressed to the wrong side | a caller that builds a library's struct with a capturing closure in its field makes the library's own function — one that fills the field from a parameter, not called — stop compiling, at a line of the library, with a plan tag and *"not yet supported"* in the message | `library/l09` | **fixed**: a fn parameter written into a closure-holding field keeps its function number, as a named function does — a capturing argument is already refused at the call (`LOFT_NO_KEPT_PARAM_FIELD`); no diagnostic is left to address; guard `L-Escape/a-function-parameter-kept-in-a-field-compiles-whatever-the-callers-build` |
| P17-G6 | Gap, and its message | a capture handed to a `&` parameter inside its closure (`g = fn() { bump(x); … }`) is refused with *"Cannot pass a literal or expression to a '&' parameter"*, for a struct, an enum with fields and a vector alike; `(L-CapHeap)` shares the record, so the call writes it | the D3 matrix's `m8` | **fixed**: the capture is a place for the `&` check; a nullable `&` parameter is refused with its reason (@C185); guards `L-CapHeap/a-captured-record-handed-to-a-ref-parameter-inside-its-closure-is-the-variable`, `…-nullable-record-…-is-refused` |
| P17-G7 | Defect (silent) | a captured SCALAR or text handed to a `&` parameter inside its closure (`k = fn() { incr(n); n }`) writes the closure's copy: the next call sees it, the variable outside does not, where `n += 1` in the same body reaches it by `(L-CapWrite)` | `cross/x11` | **fixed**: the walk that lists a closure's writes counts a `&` argument, direct or through a function value; guard `L-CapWrite/a-capture-handed-to-a-ref-parameter-inside-its-closure-is-a-write-the-closure-makes` |
| P17-D11 | Defect (use after free) | a closure nested in a closure that writes a captured scalar (`k = fn() { g = fn() { n += 1 }; g(); n }`) reads the scalar's cell after it is freed: `6 -2401053088876216593` under poison, `6 6` without | `cross/x13` | **fixed**: the inner record borrows a cell its frame does not assign, as loft#2504 made it borrow any other relayed capture (`LOFT_NO_RELAY_CAPTURE_BORROW`); the records' report of it is one the heap graphs cannot veto; guard `L-CapOwn/a-closure-nested-in-a-closure-borrows-the-scalar-cell-it-relays` |
| P17-D12 | Defect (crash) | a lambda's OWN scalar local that a closure nested in it writes (`k = fn() { m = 1; g = fn() { m += 2 }; g(); m }`) panics the interpreter at run time, and `--native` refuses it (*"a reference expected, a Int found"*); the same lines in a plain function answer 3 | `cross/x14` | **fixed**: a lambda's body is a closure parent as a function's is: its written locals are cells on pass 2, and the end-of-body steps run for it, so two closures writing one of its scalars are refused (`LOFT_NO_LAMBDA_CLOSURE_PARENT`); guards `L-CapWrite/a-lambdas-own-scalar-a-closure-nested-in-it-writes-is-a-cell`, `two-closures-in-a-lambda-writing-its-scalar-are-refused` |
| P17-L1 | Doc | LOFT_LITERALS.md § Who frees a shared capture and the `loft-write` skill's second trap describe a bind of a struct element as a view; since P2-R1's build it is a copy | `docs/d09` | the docs |
| — | Known | a captured value struct is a struct | `cross/x06`; 4 matrix cells | P5-R1's build |

**The static store checker** was run on the 105 cells and the 128 cells of the ownership
matrix.  It reports `cross/x07` and misses two other store faults: P17-D7's record freed
twice (`generic/t10`) and P17-D8.  It now also reports P17-D3's loop form.

## Not crossed

- **What the build of P17-R1 makes reachable.**  52 matrix cells change their answer or
  stop being refused; every cell is run again on that build, and the kinds the ruling
  moves — a tuple, an enum, a function value — get the neighbour cells a number has now.
- **A captured closure.**  A closure that captures a closure it then replaces is the
  `fn` kind with a capturing value; here the function values capture nothing.
- **`trie` and `spatial`**: the two keyed collections the matrix leaves out.
- **Depth**: a closure three levels deep, a link through two closures, and a closure
  kept across a `yield from`.
- **Cost**: what a call through a capturing closure, a counter's write and a copied
  fn-ref cost against the same code written with a struct — no cell measures it.
- **The surfaces P13 owns**: the "cannot" ratchet over the user docs.  This pass's
  `refused/` cells are its closure rows.
