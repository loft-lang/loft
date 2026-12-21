<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 251 — Design: the front end in strata

The plan is [README.md](README.md); the ordered work is [steps.md](steps.md).  This file is the
hypothesis those steps test: the invariant, the owner's ruling on what a call may depend on,
what the probes changed in the plan, how each stratum is built from the code that exists, the
ways it breaks, and the decisions a step cannot take for itself.

Every claim about today's compiler below was **run**, on a debug build of the source at
`e87880233`, with `--interpret` and `--native`.  Its program is in [`probes/`](probes/) with the
answer it gave written at the top.  A claim read from the code and not run says so.

## The invariant, in the form a step can test

> **A walk of one body reads the declarations, its own body, and facts of other bodies that
> are FINAL.  It writes only its own row.**

A fact of another body is final in one of two ways: it is declared (stratum 1), or the walk
that makes it has ended.  Where neither holds — the other body is in the reader's own recursion
group — the reader takes the group rule (§ The group rule), the same for every member.

`@FR-F-Order` says a use site reads an item declared below it "as if the item were declared
first".  This design makes that sentence the construction: **every body is walked as if every
body it calls were declared above it.**

**How many sites assert this today.**  The pass a site runs in is tested at 1,385 places in 58
Rust files (`grep -o first_pass`, `src/`) and on 1,798 lines of the self-hosted elaborator
(`selfhost/src/el*.loft`).  Whether a callee was read before its caller is tested by
definition number at four sites, each with its own test — `callee >= self.context`
(`parser/calls.rs:860`), `backward_ref_defnr(op) < self.context` (`control.rs:12428`),
`d_nr > self.context && !pass2_bodies.contains(..)` (`call_args.rs:666`),
`self.context < self.pass1_defs` (`control.rs:8551`) — and through `pass2_bodies` at eleven
more.  A site that forgets the test is silent: it reads what the first pass left.  That is
`N × silence`, and `index_trust` below is one such site.  After the plan there is one reader
of another body's facts, and it cannot answer with a fact that is not final.

## Ruling R1 — a programmer can see which function a call reaches

The owner, 2026-12-18, on finding 1 below: *decisions inside loft, like which function you
actually call, must be easy enough for a programmer to know; where a situation has become
complex it is simplified again; two functions too close in definition are an error; nothing
near C++'s templates.*  The rule is in [GOALS.md § No gun](../../GOALS.md#no-gun-to-shoot-yourself-in-the-foot-with).

The refusal is for the programmer's sake, not the compiler's: the pair below is refused
because a reader of a call cannot tell which of the two runs, not because choosing is hard
to build.

What it changes here, measured:

- **Nullability is the one part of a type the compiler infers from flow**, and today it
  chooses between `m(τ)` and `m(τ?)` (`@FR-F-Recv`, `@FR-Disp-Key`).
  `probes/narrowing_selects.loft` calls one pair eight ways and reaches `opt`, `plain`,
  `plain`, `plain`, `plain`, `opt`, `plain`, `plain`: a test for null, a `!`, a `??`, a
  constant index and a guarded index each move the call to the other function.  An integer's
  width does not behave so: it is declared (`probes/width_declared.loft`).
- **So the pair is refused.**  Two definitions of a name that differ only by `?` are one
  definition, an error where the second is declared, and nullability ranks nothing in a set
  that differs elsewhere (step S1).  [`probes/null_overloads.py`](probes/null_overloads.py)
  finds no such pair in `default/`, `lib/`, `selfhost/`, `examples/` or `loft-libs-core`, one
  in `tests/scripts`, and 27 in 13 cells of the language suite, each written to state the
  pair.
- **And `(N-Index)`'s length-local clause goes** (step S2; ruling R2, the owner's, on the
  alternatives of steps.md S2):
  the trust in `n = len(v)` "while nothing after it writes `v`" is the one place a body
  reaches a type in another body.  Four alternatives were run with a switch at the one site
  that decides it.  Reading the callee's declaration (`const`) is still wrong with the callee
  declared below; removing the clause is right in both orders and changes no diagnostic in
  670 programs, no output in 477 scripts, and one cell of the suite's 3,608 — the clause's
  own (steps.md S2 has the table and what was not
  measured).

After S1 and S2 the README's premise holds as a rule: **a call's target and every type are
read from the declarations and the caller's own body.**  What a walk still reads of another
body is what lowering needs — dependencies, ownership, hidden buffers, purity — and step S3
asserts that no such read reaches a type or a target.

**Held against the same rule** (Q8, since answered by rulings R3, R5 and R6): `(Disp-Specific)` ranks four kinds of
conversion per argument, and `(D-Rank)` with `(G-Select)` orders a generic member under a
concrete one and "the one admitting strictly fewer types" above another generic.  That last
clause is the nearest thing in the rules to C++'s partial ordering.  Step S4 runs the
alternatives.

### Ruling R3 — the definitions are limited, not the call

The owner, 2026-12-18: a rule that keeps a call readable by asking the caller for an `as` it
did not need changes the wrong side.  What is made sound is the definition side — which
definitions one name may have — and a call into a sound set is written as it is today.  So
an alternative that refuses a CALL two definitions take is out; one that refuses the SET
where it is declared is what S4 measures.

### Ruling R5 — three limits, and the generic is the fallback

The owner, 2026-12-18, on S4's alternative E: a name may not have two definitions that
differ only by `?` (R1), nor two that differ only by an integer's range, nor more than one
generic definition.  A call reaches the definition written for its types — a variant is
also its enum, a ranged integer is an integer — before one that converts an argument, and
the generic definition only when no written one takes the call.  `(D-Rank)`'s
"incomparable with a conversion" and `(G-Select)`'s order of two generics go with it.

### Ruling R6 — a crossing is refused where it is declared

The owner, 2026-12-18, from four alternatives run (steps.md S4).  Two definitions cross
when each is the closer one at a different argument: `two(Fire, Ent)` beside
`two(Ent, Ice)`.  The set is refused at the two definitions until the one for both —
`two(Fire, Ice)` — is written.  With every meet written each call has one closest
definition, so `(Disp-Ambiguous)` has nothing left to refuse at a call, and no call of a
number set needs an `as` (R3).  The sentence a definer checks by reading the set: *where two
definitions each fit better at a different argument, the one for both is written.*

## What is already there

| Need | What exists | Where |
|---|---|---|
| a body's end state, by name, per pass | `LOFT_STATE_TRACE=1`: `state <pass> … fn-end <fn> ret=… var <n> <name>=<type>[deps]` | `parser/state_trace.rs`; twin `selfhost/front/state_diff.py` |
| callers that read a return its callee then changed | `LOFT_RETURN_DRIFT=1`, `scripts/return_drift.py`, the ratchet `index/return_drift.tsv` (28 programs) | @PLN233 |
| lower a body again from where pass 2 began it | `BodyStart` (return, attributes, variables, pass 1's body), `begin_final_body`, the per-parse tables cleared in `reparse_main` | `parser/mod.rs:331`, `passes.rs:633` |
| is a second lowering equal to the first | `scripts/pass3_check.py` (`LOFT_PASS2_REPEAT=always`): end states and diagnostics | @PLN233 |
| every file's bytes kept for the whole parse | `Lexer::switch` / `parse_snapshot` | `lexer.rs:2889` |
| step over a body | `skip_braced_block` | `parser/control.rs:944` |
| groups of a call graph, callees first | `frame_calls::sccs_of_all`, `work_buffer::callee_first_groups`; twin `el_buffers::callee_first_groups` | `frame_calls.rs:163`, `work_buffer.rs:716`, `el_buffers.loft:121` |
| a least or greatest fixpoint, each round applied at once | `fixpoint::solve` | `fixpoint.rs` |
| every `Parser` field, how long it lives, its self-hosted mirror | `scripts/parser_state.py` → `plans/91-self-host/parser-state.md` | @PLN91 |
| what a header keeps of a definition, and the facts of its body | `headers::declaration`, `scopes::placed_facts::FACTS` | @PLN249 |
| the two front ends, layer by layer | `make lil-diff`, `lil_check.py` | @PLN91 |

The syntax tree is there too, in one front end: `lib/loft_syntax` (83 node kinds, an arena of
integer indices, each node pointing at its first token).

## Findings that change the plan

Each row is a probe pair or a reading of the code, and what it does to the README's design.

| # | Finding | Probe | Consequence |
|---|---|---|---|
| 1 | **A fact of one body reaches a TYPE and a chosen TARGET in another.**  `(N-Index)` trusts `j = len(w)` as an index while nothing writes `w`; whether the call in between writes `w` is read from the callee's body.  With the callee above, `w[j - 1]` is an `integer?` and `h(x: integer?)` is chosen; with it below, the caller's first walk does not know the callee, the call counts as no write, `h(x: integer)` is chosen and is handed null, with no diagnostic. | `index_trust`, `index_trust_first`, `trust_cells`, `trust_cells_below` | Ruling R1: the clause goes, and the pair `h(integer)` / `h(integer?)` is refused (steps S1, S2).  Until then a body's final types need its callees' facts; after, no type does. |
| 2 | **Body order changes what a program prints, and skips a drop hook.**  `pick` copies into its buffer in both orders; with `pick` below, its caller reads the result by the return `pick` had on pass 1 and never drops the copy.  With `struct P` declared below `pick` as well, the copy is dropped again: three orders, two answers. | `hook_order`, `hook_order_first` | The order cell is a value cell, not a comparison of lowering. |
| 3 | **A recursion has no fixed point under today's delivery rules, and facts are replaced and pruned, not only grown** (@PLN233: `f(n) { match n { NdSpan { inner } => f(inner), _ => n } }` reads `[0]` and gives `[1]`, reads `[1]` and gives `[0]`; `dep.retain` at `control.rs:15550`; `returned_ref_ool` is set and withdrawn at `place_values.rs:587`). | read | The README's "a fact only grows, so the repetition ends" does not hold.  No repetition: § The group rule. |
| 4 | **Inside a recursion group the lowering follows declaration order.**  The member declared first takes `__retbuf` as its hidden parameter, the other `__ref_1`; swap them and the roles swap. | `cycle_order`, `cycle_order_swapped` | The group rule must be the same for every member. |
| 5 | **A constant handed to a read-only function declared below is copied**: a store, an append and a free per call. | `const_arg_below`, `const_arg_first` | One of the four number tests.  One reader replaces them (§ One reader). |
| 6 | **A call's exact target needs the body's final local types**, which a single walk in source order does not have at the call. | `late_local_target` | A body keeps its two walks: a lookahead and a final one (§ The strata). |
| 7 | **Pass 1's errors hide pass 2's.**  Three errors, one reported.  The test suite relies on it (TESTING.md § An error fixture asserts ONE pass, never both). | `errors_staged` | The staging stays; diagnostics are ordered by walk, then position (§ Diagnostics). |
| 8 | **The Rust lexer cannot start at a saved position** (`link` / `revert` replay only while a link is open; `restart` drops links), and it keeps every file's bytes. | read | The Rust front end needs one new entry, not a tree (§ Stratum 0). |
| 9 | **Layout reads the bodies.**  A struct's fn-field layout depends on which lambdas any body assigns to it (`passes.rs:1128`, `typedef.rs:1566`); a `par` call site boxes its worker's tuple return (`passes.rs:1305`); a written capture turns a local into a cell (`definitions.rs:4173`). | read | Layout is settled after every lookahead walk and before any final walk, as today. |
| 10 | **The type of a local that holds a function carries the result's dependencies of the function assigned to it.**  A declared `fn(…)` type carries none, and a call through it gives an owner. | `fn_value_deps` | Q3 of the README is answered by what the compiler does: taking a function as a value reads its facts; a declared fn type gives the safe answer. |
| 11 | **Real code calls downward; the test corpus does not.**  By name, inside one file: 37 of 740 files under `tests/scripts`, `tests/docs` and `examples` have a body that mentions a function declared below it (1% of bodies); 121 of 169 under `lib/` (18% of bodies) and 176 of 206 under `selfhost/src` (21%).  Groups by name reach 114 functions (`lib/loft_syntax/src/syntax.loft`). | [`probes/mention_census.py`](probes/mention_census.py) | The order a program is read in is tested where it matters least.  Step T2 measures every corpus program against its reordered twin. |
| 12 | **One in forty test programs does not survive its functions being reversed.**  Of 400 programs under `tests/scripts`, 10 print something else, stop with an error or panic the compiler (`Unknown definition`); 6 of 394 when only adjacent functions swap.  In the language suite it is one in seventeen: 108 of 1,819 runnable cells, among them 15 compiler panics, 9 wrong releases of a store and 15 cells whose own assertion fails.  Read by output on `--interpret`; the rows are sorted by their first line and not read further. | [`probes/order_twin.py`](probes/order_twin.py), [`order_twin.scripts.tsv`](probes/order_twin.scripts.tsv), [`order_twin.suite.tsv`](probes/order_twin.suite.tsv) | The order twin is an instrument that goes red today (step T2). |
| 13 | **The shape of the tree is read from a declaration.**  `mk(3)()` is a call on a call's result only when the parser holds `mk`'s return type: with `mk` declared below, the second `(` is `Expect token ;` and the program is refused on both backends; with `mk` above it prints `c|4|5`.  18 suite cells stop this way with their functions reversed (`f(x)()`, `g(3)#next`, a lambda's `return`). | `call_of_call_below`, `call_of_call_first` | A refusal by order, so no rule of the language: arc H gives every body all declarations, and the twin's `parse` family going to zero is its check. |
| 14 | **A declaration reads functions too.**  A parameter default and a field default are expressions inside a declaration.  `t: integer = twice(k)` is refused (`Unknown variable 'k'`) with `twice` declared below, a vector field default (`= mk()`) is refused with the struct above `mk`, and a `par` worker declared below its loop is refused for a write it does not make.  The call a parameter default makes is resolved in each CALLER, so the calls resolved for the function that declares it do not hold it. | `param_default_below`, `field_default_below`, `par_worker_below` | A function's mentions are read from its header as from its body, and a default is walked with the bodies, not parsed with the declaration.  And the calls a walk RESOLVES are not the reads a walk MAKES — which is what an exact order would have to follow (Q6). |

The premises the README probed hold, with one correction each:

- *A function's type is never read from its body* — but a short lambda's return type is
  (`short_lambda_return`), inside the body that holds it.
- *Typing reads declared nullability, not the body* (`declared_null`) — for a return type.
  Finding 1 is the case where a body is read, and step S2 closes it.
- *A declaration never needs a body's type*: a field always writes `name: type` (`Expect token
  :` without it), `limit(…)` and `size(…)` take literals only, a constant without a type is
  typed by its value from declarations alone (`untyped_const_below`).

## The strata, as the design builds them

One decision carries the rest: **the body walker is kept, and driven in strata.**  Today's
first pass over a body is a lookahead walk, today's second pass is the walk that types, decides
and lowers.  A second typer beside them would be a second implementation of 170,000 lines of
Rust and 128,000 of loft, with nothing to compare it with until it was complete.

| # | Stratum | What runs | Reads | Writes |
|---|---|---|---|---|
| 0 | **Syntax** | self-hosted: `loft_syntax`'s tree.  Rust: the file's kept bytes and an index of its items | the text | per item: its kind and name, where its header and each of its bodies start, the names each body mentions |
| 1 | **Declarations** | the declaration half of each item function | stratum 0 | what `headers::declaration` keeps, less the columns a body fills |
| 2 | **Lookahead** | today's first walk of a body, once per body, in mention order | stratum 1, the body, the lookahead rows of bodies in earlier groups | the body's lookahead row: its variable table as its own writes give it, the definitions it makes, what layout needs from it |
| — | **Layout** | once, for the whole unit | strata 1 and 2 | every record's layout, every function's attribute list |
| 3+4 | **Facts and code** | today's second walk of a body, once per body, in mention order | all of the above, the fact rows of bodies in earlier groups | the body's final types, its IR, its fact row |

What a stratum writes stays apart even where one walk writes two things: a caller reads a
callee's fact row and never its IR.  The fact row is what a header carries of a body
(@PLN249 B5): the columns of `Definition` a body fills and `placed_facts::FACTS`.

**The unit** is what one `parse_main` covers today: an entry file and every file it uses.  The
standard library's files stay units of their own, read before the program, each in its order.
A file placed from a header (@PLN249) enters at stratum 1 with its fact rows final.

**Each body is read twice, as today.**  What goes is everything a walk reads of ANOTHER body
that is not final.  The 1,385 tests of the pass stay: they tell the lookahead walk from the
final walk of one body.  Folding those two walks into one is not this plan (Q7).

### Stratum 0 — items and what they mention

The self-hosted front end has the tree.  The Rust front end gets an **item index**, filled
while the header sweep steps over each body: the body's source and byte offset, and the set of
identifier and operator tokens between its braces.  One new lexer entry, `resume_at(source,
offset)`, starts a walk at a body.  The bytes are the ones the first read kept, so every walk
of a body reads the same text.

A full tree in the Rust front end would change what every parse function reads its input from.
Nothing here waits on it (Q5).

### Stratum 1 — declarations

@PLN250's header sweep, built on a split this design adds: each item function becomes a
declaration half and a body half (`parse_function` is one function of some 980 lines today, its
signature ending at `add_fn` and its body starting at `parse_code`).  The split is a pure move.

A constant without a declared type is typed last in this stratum, by walking its value with the
lookahead walker when a reader first needs it; a constant that reaches itself that way is an
error.  Today pass 1 types it with what it knows and pass 2 replaces both type and value
(`definitions.rs:2488`).

### Mention order

The **mention graph** has an edge from body A to body B when A's text holds a token that is a
name B is declared under: a function or method name, or an operator symbol B defines.  A's
text is its body and its header: a parameter default is an expression (finding 14).  It is
read from stratum 0, needs no type, and does not depend on declaration order.  Every call a
walk can resolve is an edge of it; it also has edges that are no call (a local named like a
function, an overload not chosen).

Bodies are walked **callee first over the mention graph's groups**, the roots taken in source
order and a group's members in source order.  So:

- a program whose bodies mention nothing declared below them is walked in source order, exactly
  as today: its IR is byte-identical, numbers included.  That is 95% of the files of the test
  corpus on this machine, by name (finding 11);
- no walk is suspended.  A body is walked from its first token to its last, as today, and only
  the ORDER of whole bodies changes.  The alternative — start the callee's walk at the call
  that needs it — is exact, and needs a walk to stop in the middle of an expression (Q6).

Both walking strata use the same order.  Implicit calls need an edge too: a drop or copy hook
at a scope end, an operator, a conversion, a field default, an iterator, a generic's template.
Each kind is found by a counter, not by review (§ One reader).

### The group rule

A **group** is a strongly connected set of the mention graph: bodies that mention each other,
or one that mentions itself.

> **Inside a group, a member reads another member — and itself — as a caller reads a callee
> declared below it today**: by its declaration and its lookahead row.  And a member's final
> walk keeps the return its lookahead walk fixed (`O-Borrow-Final`'s clause, unchanged).

No repetition, so nothing has to converge (finding 3).  The answer for a group exists today and
can be read off: each member lowers as it does today in the program where it is declared first
in its group.  `cycle_order` gives `ev`'s expected lowering and `cycle_order_swapped` gives
`od`'s.

**The walk moves between files.**  The mention order is one order over every file: before a
body, the walk reads each unread body the order puts first in its own file, and each one in
another file that the body reaches through its mention set.  So a callee in another file is
read before its caller even when that file is the one the program entered through and is
stopped at its `use` of the caller's file: which file of a `use` cycle the program reached
first does not change what any body reads, and each file's unit is the same from every entry
(@PLN249's gate).  A body read in another file is read with that file's state: its source, its
line count, the `pub` its `use` region took, and the `use` names of the header sweep, lent
while it is read (that file may be stopped above one of its `use`s) and taken back after, so
that its own `use` still loads the library; `@FR-F-Reach` is checked after the pass.

What a group still risks is what every caller above its callee risks today: a member whose
final walk does not keep the return its lookahead fixed.  The drift census counts those
(`return_drift.py`), and after the plan it counts them inside groups only.  Each is a defect of
that body's lookahead, to fix there (@PLN233's third row, 43 functions when it was measured).

### One reader

Every read of another body's row goes through one function, `row_of(callee)`, which answers
one of three things:

| Answer | When | The reader |
|---|---|---|
| `Final(row)` | the callee is in an earlier group | uses the row |
| `Group` | the callee is in the reader's own group | takes the group rule |
| `Late` | neither: the mention graph has no edge for this read | takes the group rule, and the read is counted (`LOFT_TRACE_ROWS=1`) |

`Late` is sound — it is today's read of a callee declared below — and it is a defect: an
implicit call the mention graph does not know.  The count must be zero over the corpus before
the order becomes the default.

The four number tests and the `pass2_bodies` tests become calls of this reader, one site per
step.  Until the order changes, `row_of` answers each site exactly as its own test does today,
so the step is a pure move.

### Diagnostics

A walk reports as it goes, so the order of reports would follow the order of walks.  They are
printed sorted by **(stratum, source, position)**: the lookahead walks' diagnostics, then the
final walks', each in source order.  That is today's order.  A unit whose lookahead stratum
reported an error does not run the final stratum, as pass 1 stops pass 2 today.

So for one program the printed diagnostics change only where a final walk now reads a fact it
could not read before (a lint that waited for a callee to be final, `places.rs:640`).  Each such
change is a row of step O6.  Which errors a program with several gets (`errors_staged`) is not
changed by this plan.

### Numbering

A definition a walk makes is numbered when the walk makes it, so numbers follow mention order.
For a program walked in source order nothing moves.  For the others `@FR-F-Order` lets numbers
differ, and the comparison is by name: the state trace, the ownership table and the
diagnostics print names.

The two front ends change order in the same commit, behind the same switch, so the self-hosted
image and the Rust one never disagree at a commit (README Q1).

### Facts found after the parser

Some rows are filled by walks after the parser, each over the whole program with its own cut
for a cycle, remembered: the result's ownership (`use_analysis::return_ownership`: six rounds
for a function that calls itself, the safe answer for two that call each other), the
parameters a function writes as one question at a time (`closures::callee_param_writes`,
`use_analysis::callee_written_params`: a function met again answers "writes nothing", and the
answer is kept), `opt::non_sentinel`, `effect_confined`.  Read from the code: what such a walk
answers for a member of a cycle depends on which member it was asked about first.  No program
was found whose answer changes with it (three programs, not kept: a constant handed into a
cycle whose write is reached from either member).  Arc F takes them one at a time onto the groups the parser already has.

## The census

[`pass-state.tsv`](pass-state.tsv) is P0's table in a first reading: 417 `Parser` fields and 42
fields of `Data`, `Definition`, `Attribute`, `Function` and `Variable`.  118 of the 417 cross
the passes and 19 more are never cleared.

| Reads as | Fields | Crossing |
|---|---|---|
| per-body working state | 209 | 0 |
| stratum 2 | 58 | 35 |
| retired by the header sweep or the order | 50 | 34 |
| stratum 0 | 34 | 24 |
| stratum 3 | 21 | 10 |
| a setting | 19 | 1 |
| stratum 1 | 16 | 12 |
| stratum 4 | 7 | 0 |
| **fits no stratum of the README** | 3 | 2 |

The three are `length_locals`, `length_local_read` (finding 1) and `par_worker_defs` (finding
9).  Both fit the strata as this design builds them: the first is read by the final walk, the
second is settled at layout.  Step T1 re-reads the 137 crossing rows against this file's
strata and puts the table under `scripts/parser_state.py`.

`probes/mention_census.py` reads one file at a time and by name, so it counts edges the
compiler would not and misses the ones that cross files: its numbers size the question and
step O0 measures it.

## Ways it breaks

| # | Failure | What shows it |
|---|---|---|
| B1 | A walk reads another body's row without `row_of` | the order twin differs for that program (step T2) |
| B2 | An implicit call has no mention edge | the `Late` count is not zero |
| B3 | A final walk needs a temporary its lookahead did not make, because the lookahead read a row that was less final | `assert_pass2_def_attr_stable` and `check_argument_geometry`, which run in every build |
| B4 | Mention edges that are no calls weld bodies into a group that has no recursion | the group census: groups by mention against groups by the calls the final walks resolved |
| B5 | A group member's final walk changes the return its lookahead fixed | the drift census inside groups |
| B6 | Per-body state survives from one body's walk into the next, and the next is now a different body than in source order | the order twin; `pass3_check.py` for the tables a second lowering finds filled |
| B7 | Layout is asked for before every lookahead walk ended | a `layout_blocked` record at the first final walk: an assert |
| B8 | A second driver keeps the old order (`parse_source`, `parse_virtual`, `parse_str`, the standard library's `parse_dir_inner`, the self-hosted `lil_test_run`) | each driver runs the order cells |
| B9 | A definition made in mention order is numbered differently by the two front ends | `lil_check`'s image equality under the switch |
| B10 | Diagnostics come out in walk order | a cell with a warning in a callee below its caller: the printed order is the source order |
| B11 | A cached or placed unit holds rows made in the old order | the cache key counts the switch (`cache.rs` `INERT_ENV` does not list it) |

## Questions

Q1–Q4 are the README's.

- **Q1** — answered here: no window.  The order is behind one switch in both front ends and the
  default flips in one commit.
- **Q2** — open, not blocking: a generic instance is made by the final walk that asks for it,
  as today, after its template's final walk (a mention edge).
- **Q3** — answered by finding 10.
- **Q4** — the standard library's files stay units of their own.  Two bodies of 167 in
  `default/`, in one file, mention a function declared below them (by name), so a number can
  move in that file; `stdlib_ops::verify` pins the operators.
- **Q5** — decided here; no rule of the language is in it.  The README gives the Rust front end a syntax tree of its own.  This
  design needs only the item index.  Is the tree still wanted, as a plan of its own?  For: one
  parse of each body, and both front ends walk the same input.  Against, inside this plan:
  every parse function changes what it reads from, and no step here can go red for lack of it.
- **Q6** — decided here, by measurement (steps.md O0): mention order, or the callee's walk started
  at the read that needs it.  The second has no groups by name; it needs a walk suspended in
  an expression, a header or a `par` check, in both front ends, and its order does not exist
  before the walk.  O0 found no group without recursion that changes a program's answer:
  callee first by name gives every program the twins broke its own answer back and changes
  none.  Taken: mention order by name, unnarrowed, the header among a function's mentions
  (finding 14).  The rule this serves is the owner's and is written, `@FR-F-Order`: the
  order of a program's functions is not part of the program.
- **Q8** — answered (rulings R3, R5, R6), from ruling R1: do `(Disp-Specific)`'s four ranks
  and `(G-Select)`'s "admits strictly fewer types" pass the rule that a programmer can tell
  which function a call reaches?  Four alternatives were run (steps.md S4).  No call of the test programs, the
  libraries or the self-hosted compiler is decided by a rank; in the language suite 84 are,
  all in the 23 cells written to state the ranking rules.  Answered by rulings R3 and R5: the
  definitions are limited and the call is left alone.  Ruling R6 closes the last part: two
  definitions that cross are refused at the declaration until the definition for both is
  written.
- **Q9** — answered, ruling R2: `(N-Index)` loses the clause (alternative D of step S2).
- **Q10** — answered, ruling R4 (the owner, 2026-12-18): a number is not stored into a
  `boolean` or `character` slot without an `as` — `(C-Only)` and `(E-Truthy)` never allowed
  it; a character into an integer is automatic at every store; an integer into `float` or
  `single` stays automatic, its rounding above 2^53 and 2^24 accepted.  Steps S5–S7; the
  check is one matrix, every pair at every store.
- **Q7** — decided here: this plan removes what crosses BODIES.  The two walks of one body
  stay, and with them the tests of the pass; one walk per body is not a goal of it.

## See also

- [README.md](README.md), [steps.md](steps.md).
- [233-settled-return-protocols.md](../233-settled-return-protocols.md) — the drift census,
  pass 3, why pass 1 answers differently.
- [250-every-body-after-every-header](../250-every-body-after-every-header/README.md) — the
  header sweep.
- [249-per-file-compile/design.md](../249-per-file-compile/design.md) — B5, the header.
- `formal/calls.md` (`F-Order`, `F-Recv`), `formal/dispatch.md` (`Disp-Key`, `Disp-Specific`),
  `formal/ownership.md` (`O-Borrow-Final`), `formal/types.md` (`N-Index`, `N-Join`).
- `COMPILER_PARSER.md` § The H5 two-pass contract.
