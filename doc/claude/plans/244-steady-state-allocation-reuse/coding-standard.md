<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN244 — the coding standard held against our loft code

**Status: ruled clause by clause (owner, 2026-12-11); nothing of it is built, and the
steps to build it are in [coding-standard-build.md](coding-standard-build.md).**  The ten
rules, the owner's direction and rulings, what a read of our code found, and the spelling
of the markers.  [README.md](README.md) measures Rule 3; the rest is work that
wants a plan of its own, and this file is what that plan starts from.

- [The ten rules](#the-ten-rules)
- [The rulings](#the-rulings)
- [What was found](#what-was-found)
- [The census](#the-census)
- [The markers](#the-markers)
- [Not settled](#not-settled)

## The ten rules

The bar is JPL's ten rules for safety-critical code ("The Power of Ten").  The whole set is
listed so that the scope is a choice a reader can see; **this plan evaluates Rule 3 only, and
only by running the routine** — a routine's verdict is what its memory did in a measured
window, never what its source suggests.  A source that reads clean can still hold a closure
that claims memory on every call; only a run shows it.

| # | The rule | Loft's reading | Evaluated here |
|---|---|---|---|
| 1 | Simple control flow: no `goto`, no `setjmp`/`longjmp`, no direct or indirect recursion | Recursion is **allowed**; **unbounded** recursion is not | Memory side only: a recursive routine is measured like any other, so its claims must settle at its prior high-water depth.  Proving a depth bound is static work, outside this plan |
| 2 | Every loop has a fixed upper bound | A property of the source | No — the standard's CS-2 ([build](coding-standard-build.md)): `loop-without-end`, `#bound` checked; [@PLN248](../248-analyzer/README.md) reads its markers |
| 3 | No dynamic memory allocation after initialisation | Never imposed on the surface; the engine and the shipped libraries target the **near-NASA steady state** — claim at a new high-water mark, reuse older allocations below it | **Yes — the subject of this plan** |
| 4 | No function longer than one printed page (about 60 lines) | A property of the source | No |
| 5 | At least two assertions per function, on average | A property of the source | No — [@PLN248](../248-analyzer/README.md), where an assertion is the marker that stands before a site |
| 6 | Every data object declared at the smallest possible scope | A property of the source | No |
| 7 | A caller checks every non-void return value; a callee checks its parameters | A property of the source | No — the caller's half is the standard's CS-6 ([build](coding-standard-build.md)): `dropped-result`; the callee's is [@PLN248](../248-analyzer/README.md)'s |
| 8 | The preprocessor only includes headers and defines simple macros | Applies to the C runtime only | No |
| 9 | Pointers restricted: one level of dereference, no function pointers | Applies to the C runtime only | No |
| 10 | All warnings on from the first day, zero warnings, a static analyser run daily | A property of the project's gates | No |

**Out of scope, on purpose:** static analysis of rules 1, 2 and 4–10, and a claim of full
coverage — which routines no benchmark exercises is not a question this plan answers.  Both
can be taken up later without changing what is measured here.

**Where this leads (owner): the full standard is held against loft and its libraries as
annotated deviations, not as a rule to adhere to.**  A place that does not meet one of the ten
rules is not rewritten for it; it is ANNOTATED, and the annotation carries the mitigation — what
keeps the deviation safe (a recursion whose depth its input bounds, a claim that only happens at
a new high-water mark, a loop a store's size ends).

**The annotations live in the source of the routine, and nowhere else.**  There is no separate
register to keep in step with the code: the annotation sits on the routine it speaks for — a
loft routine, a C runtime function, a Rust one — moves with it, is reviewed in the diff that
changes it, and is deleted with it.  A listing of every deviation is GENERATED from the source
when someone wants one; it is never edited.  The precedent is `@no-split: <why>`: a marker in
the source that a guard reads.

**A validation points out where an annotation is missing.**  For each rule it can detect a
deviation from, it reports three things: a deviating routine with no annotation, an annotation
with no mitigation text, and an annotation on a routine that no longer deviates (a stale one
reads as a risk that is not there).  It can only ask for what it can detect: a static rule's
deviations come from the source, and Rule 3's come from the measurement in this plan — so for
Rule 3 a missing annotation is reported for the routines a benchmark runs, and a routine nothing
measures is not flagged.

**Why annotate instead of gate:** the annotations are read when the need arises.  When a
routine turns out to be the source of a problem, they say at once which rules it deviates from
and what was relied on to keep that safe — so the choice between replacing it with a better
implementation and strengthening its mitigations is made from what is written down, not from a
fresh audit.  Two requirements follow: the lookup is **by routine** (one query lists a routine's
annotations and those of what it calls), and a mitigation is written to be judged later — it
names the condition it relies on, so a reader can tell whether the problem at hand broke that
condition.

## The rulings

**Who is held to it, and how far (owner, 2026-12-11).**  The libraries, the loft-in-loft
code and our own projects are held to one standard, so every deviation from any of the ten
rules carries its annotation in all of them — a recursion with no depth bound above all, which
says so.  A `--ship` build is given no limit for any of it: *"we do not stop a running game,
never."*  So Rule 1's development stop at `limits::MAX_CALL_DEPTH` stays a development aid,
and what keeps a shipped recursion from ending the program is the growable stack (@PLN177),
not a check.

**Rule 2, as ruled (owner, 2026-12-11).**  The standard is about how we build our own
routines, not about what loft can express.  A loop with no end of its own — a `while`, an
open range, a custom iterator, a `for` over what its body grows — is annotated with what ends
it; one that is meant never to end (a game's main loop) is annotated as that.  The obvious
case has a spelling that is easy to write.  A `for` that ends is not a deviation and carries
nothing.

**Rule 3, as ruled (owner, 2026-12-11).**  It is judged per routine: a routine is in the
measured set, or it is added to it because it is worth measuring, or it carries an annotation
that says measuring it is unnecessary.  The set this plan measures is the current one, not
the limit — a game and our own compiler can be measured the same way.

**Rule 4, as ruled (owner, 2026-12-11).**  The bar is 100 lines, the one Rust's
`clippy::too_many_lines` already holds, for a loft routine as for a Rust one: a routine over
it carries its reason in the source, and one without is reported.  It is a simple check, so
it is added.

**Rule 5, as ruled (owner, 2026-12-11).**  Loft's typing is stricter than the ANSI C the
standard was written for, so fewer assertions are needed and no count per routine is held.
What states an assumption is counted as what it is: `e!` (`(N-Present)`), a record's own
validations (a field's `limit(…)`, a field's `assert(…)` checked on every write, a `const`
field, a narrow type) and `assert`.  A loop with no end of its own carries an annotation or
assertions.  More diagnostics may move to the warning tier.  The Rust source is left as it
is, its `debug_assert!`s included: the standard is held against loft code.

**Rule 6, as ruled (owner, 2026-12-11).**  A record or collection parameter its routine never
writes says `const`; one that does not is a warning, by the test a `&` nothing replaces is held
to.  The count is taken first.  A user's project can switch this warning off quickly; a
library and our own code cannot.

**Rule 7, as ruled (owner, 2026-12-11).**  A call whose result is dropped is a warning; the
result is dropped on purpose with `_ = …`.

**Rule 8, as ruled (owner, 2026-12-11).**  Loft code has no preprocessor and meets the rule.
Of the C runtime, the skin @PLN243 leaves in hand-written C is held to the standard, with
annotations; the rest is left as it is until @PLN243 rewrites it, and a routine arrives in loft
already meeting the standard.  Vendored BearSSL is third-party code and the emitted C is
generated: neither is held to it.

**Rule 9, as ruled (owner, 2026-12-11).**  The pointer half is met: `&` is the permission to
override and a link is made of a local, a part or a link (@PLN236), and a `reference<T>` is
one level.  The function-pointer half is answered in the language and not by an annotation: a
function type lists what the function it holds may do, as `iterator<T[…]>` lists what a
cursor keeps (`(I-Keep)`), a plain function type means *only computes*, and the check is made
where the function is handed over.  A parameter states the ceiling; no effect variable.  The
properties named so far: it writes something it captured, it reaches a host capability, it
may call back into the routine it is handed to.  Memory stays with rule 3's measurement.  A
lambda written at its call needs nothing.

**Rule 10, as ruled (owner, 2026-12-11).**  Warnings are denied wherever our own loft code is
built — `selfhost/` and our projects' own builds, as for the libraries.  The blanket
`.allow_warnings` file goes; in its place is the opt-out of one named warning, which a user's
project may use and a library and our own code may not.  The validation that lists missing
annotations runs on the nightly schedule with the other checks.

## What was found

Read on `tuxedo-main-next` at `d82d3e7b`, 2026-12-11; counts are text counts over `lib/` and
`selfhost/src` unless said, tests apart (the figures § The census took replace theirs), and the probes ran on the interpreter and `--native`
of `tuxedo-loft2` at `a3d38b08`, which agree.

| # | What holds today | What does not | Asked by the ruling |
|---|---|---|---|
| 1 | No `goto` in the language.  A development build stops a call chain at 10,000 frames, direct or mutual, naming the function | A ship build has no stop and crashes (CAVEATS.md); no routine says what bounds its depth; only a self tail call runs as a loop | an annotation on every recursive routine; @PLN177 for the ship build |
| 2 | 9,738 `for` loops against 704 `while` (48 `while true`): the bounded form is nine in ten | nothing tells a `while` that ends from one that does not; a `for` over what a call grows runs on (probe: stopped by its own `break` at 100,000) | an annotation or assertions on every loop with no end of its own |
| 3 | 229 routines measured, all clean; the census gates in `make ci` | the measured set is the benchmarks': `lib/` has 4,934 routines, `selfhost/src` 7,014; no project is measured per frame | per routine: measured, or annotated as not needing it |
| 4 | Rust: `too_many_lines` at 100 gates, 247 functions carry a reason | no check on a loft routine: 325 are over 100 lines (100 in `lib/`, 225 in `selfhost/src`; a text count found 810 over 60), none says why | the same bar and the same reason for a loft routine |
| 5 | `e!` is written 13,230 times, 1.1 a routine; a read past the end, a division by zero and a value past a narrow type answer null or the default and cannot corrupt (probe) | a relation between values has no check (`mid(v, 2, 0)` answers `2`); 3 of about 700 `while` loops have an assertion near them; a field's `limit(…)` is written 10 times and a field `assert` relating two fields nowhere; a step past a narrow type is an advice | no count; loops annotated or asserted; the advice reconsidered for the warning tier |
| 6 | A local ends with its block (`local-out-of-scope`), nothing mutable sits at file level, a constant is not assigned (probe) | `const` is written on 5 parameters of 11,948 routines here; a read-only record parameter that does not say so is reported by nothing.  The refusal of an assignment to a constant reads *"Not implemented operation = for type integer"* | the warning above |
| 7 | A parameter's validity is its type's and its record's validations (rule 5).  `_ = f()` drops a result on purpose | a dropped result is reported by nothing: a plain value, a record whose `ok` is false, an absent optional, a false status and a failed `delete` all pass, and the program prints `done` (probe).  The standard library's file operations answer a `FileResult` nothing makes a caller read | the warning above; its count needs a line in the compiler |
| 8 | Loft code has no macro, no token pasting and no conditional compilation; `#rust` bodies (387) are confined to the standard library | the C runtime: 632 `#define` (172 function-like), 596 conditionals, 4 token-pasting and 8 variadic macros in 42 headers.  The six skin files @PLN243 keeps hold 114 conditionals, 3 variadic macros and 70 function-like macros in 1,659 lines today; the 482 conditionals of the part it rewrites follow the target-specific line into the skin | the skin annotated: a conditional names its target, a variadic or multi-line macro says why a function would not do |
| 9 | No pointer arithmetic, no pointer to a pointer; 6 `reference<T>` fields; no `interface` is declared in `lib/`, `selfhost/src` or the libraries read.  A function type already takes a capability suffix (`f: fn(text) -> boolean fs#update` compiles; what it enforces there was not checked), and whether a closure writes a capture is decided where it is compiled (P17-R1) | 80 parameters or fields are typed `fn(…)` (the libraries 58, `lib/` 22, `selfhost/src` none).  A function value may write what it captured and may call back into the routine it was handed to, and no signature says so (probes) | the function type's list, above |
| 10 | Warnings are denied in the published libraries' CI and in `make test-packages` for `lib/`, where no package carries `.allow_warnings`; `miri`, the library and consumer health runs and the switch comparison run nightly, CodeQL weekly | no gate denies warnings for `selfhost/`; `dryopea` and `crawler` set no deny; `moros` sets it and switches it off with `.allow_warnings` in five of its packages; the 22 advice codes never gate.  How many warnings our own packages draw was not measured | the rulings above; the projects' part is reported to their streams |

## The census

`LOFT_CS_CENSUS` ([coding-standard-build.md § Step 1 as built](coding-standard-build.md#step-1-as-built))
on `agents-work` at `7b87c797`, 2026-12-12, over every `.loft` file outside a `tests/`
directory: the eight `loft-libs-*` repositories at their `main`, `crawler` at `72150af`,
`dryopea` at `fd06171` and `moros` at `425f2c5`, each on a copy.  A site is counted once;
each row names the build step that answers it.

| Kind | `lib/` | `selfhost/src` | `selfhost/front` | libraries | crawler | dryopea | moros |
|---|---:|---:|---:|---:|---:|---:|---:|
| routines on a call cycle (step 4) | 973 | 2238 | 15 | 11 | 1 | 1 | 3 |
| routines calling through a function value (steps 4, 7) | 6 | 1 | 26 | 23 | 0 | 0 | 6 |
| `while` loops (step 3) | 194 | 462 | 8 | 258 | 17 | 2 | 20 |
| `while true` loops (step 3) | 9 | 39 | 0 | 12 | 0 | 0 | 0 |
| `for` over an open range (step 3) | 0 | 0 | 3 | 0 | 0 | 0 | 0 |
| `for` over a program's own iterator (step 3) | 0 | 0 | 2 | 1 | 0 | 0 | 0 |
| `for` over a program's own generator (step 3) | 0 | 0 | 0 | 3 | 0 | 0 | 0 |
| routines over 100 lines (step 2) | 100 | 225 | 1 | 18 | 29 | 0 | 12 |
| read-only record or collection parameters without `const` (step 5) | 3913 | 8003 | 90 | 952 | 176 | 34 | 171 |
| dropped call results (step 6) | 208 | 184 | 4 | 120 | 134 | 7 | 9 |
| parameters of function type (step 7) | 22 | 0 | 4 | 56 | 0 | 0 | 14 |
| fields of function type (step 7) | 0 | 0 | 10 | 2 | 0 | 0 | 0 |
| sources no compile reached | 0 of 161 | 0 of 183 | 0 of 206 | 4 of 219 | 0 of 234 | 1 of 118 | 0 of 241 |

- **No site carries a marker yet.**  Every count is work for its step, or a marker.
- **The self-hosted compiler walks its trees by recursion:** 2,238 of its routines sit on a
  call cycle, and the routines of `lib/` that it is built from add 973.  Step 4 asks each
  cycle for its bound.
- **What is not reached:** `loft-libs-game`'s `fixstep`, three `hex_*` packages of
  `loft-libs-world` and one repro in `dryopea` compile through no test and alone are refused
  before pass 2.  A part of a package refused alone is otherwise counted on what its
  second pass read, so the many failed compiles of the projects lose no site.
- **Checked by hand:** every `while`, file by file, against a text count, and every routine
  over 100 lines against a brace count (325 both).  The `for` sites, the call cycles,
  the dropped results and the calls through a function value were read site by site in
  samples.

## The markers

**Ruled (owner, 2026-12-11): this spelling, read by the compiler.**  A deviation is said by a `#` marker with its reason, on
the line above the routine or the loop it speaks for, and the compiler reads it:

```loft
#recursive "depth: the nesting of the expression being parsed"
fn parse_expr(p: Parser) -> Node { … }

fn drain(work: vector<Task>) {
  #bound len(work)
  while len(work) > 0 { … }
}

fn main() {
  #endless "the game's main loop; ends when the window closes"
  while true { … }
}
```

| Marker | On | Says |
|---|---|---|
| `#recursive "<what bounds the depth>"` | a routine | it may call itself, directly or through others (rule 1) |
| `#recursive unbounded "<why that is acceptable>"` | a routine | the same, and nothing bounds the depth |
| `#ends "<what ends it>"` | a loop with no end of its own | why it terminates, in words (rule 2) |
| `#bound <expression>` | the same | at most that many rounds — CHECKED: a development run halts and names the loop, `--production` logs and goes on, as `assert` does.  The easy form for the obvious loop, and the assertion half of *an annotation or assertions* |
| `#endless "<why>"` | the same | it runs until something outside stops it |
| `#long "<why it is one routine>"` | a routine over 100 lines | the reason Rust's `#[expect(clippy::too_many_lines, reason = …)]` carries (rule 4) |
| `#unmeasured "<why measuring is unnecessary>"` | a routine | it is outside the measured set on purpose (rule 3) |
| `#allocates "<what keeps that safe>"` | a routine | it was measured and reaches the OS heap once warm (rule 3) |

A word names the property and not the rule's number, so the source reads as a statement about
the routine.

**Why a marker and not a comment.**  The precedent the direction names, `// @no-split: <why>`,
is a comment a script reads.  What the validation has to know here — does this routine recurse,
has this loop an end of its own, how long is this routine — is what a parse knows and a text
scan does not (the brace-matching counts of [§ What was found](#what-was-found) are reading
aids for that reason).  With a marker the three reports of [§ The ten rules](#the-ten-rules)
are three warnings — a deviation with no marker, a marker with no text, a marker on a routine
that no longer deviates — which rule 10 already denies everywhere; the listing by routine,
with the markers of what it calls, is the compiler's to print; and the form is the one
`#test` and `#native` have and @PLN243 plans for `#floor(1)` and `#no_store`.

**What it takes.**  A new marker is a language change, in both generators: today
`#recursive "…"` above a function is refused (*"Unknown file directive '#recursive'"*) and a
`#` line inside a body does not parse (probes, `tuxedo-loft2` at `a3d38b08`).  Whether a line
that starts with `#` in a body can be told from `x#break` and `e#index`, which follow a name,
was not checked in the parser.

**The C skin** has no compiler of ours to read a marker, so it keeps the comment form and a
script as its guard: `/* @target: esp32 */` on a conditional, `/* @macro: <why a function would
not do> */` on a variadic or multi-line macro.

**Two weaknesses.**  The text is prose, and only its presence is checked; `#bound` is the
exception.  A mutual recursion carries the marker on every routine of its cycle.

## Not settled

- **Count not taken:** the warnings our own packages draw today.
- **Not verified:** what the capability suffix on a function type enforces today; what the
  `setjmp` in `loft_lazy.h` guards; how the C runtime's 596 conditionals divide between targets
  and build modes.
- **Owed to other streams:** warnings denied in `dryopea` and `crawler`; `moros`'s five
  `.allow_warnings` files.
- **The opt-out of one named warning** for a user's project (rules 6 and 10): where it is
  written — the project's `loft.toml` is the candidate — and how a library is refused it.
