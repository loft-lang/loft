<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 251 — the steps

The design is [design.md](design.md); read its invariant, its ruling R1 and its findings
first, because the ORDER below comes from them.  Every step passes two tests, and says how:

- **Compared against** — while the step is half done, the old path and the new one both run
  and are compared *exactly*.  A step whose only check is "swap it and look" is too big.
- **Red on its own** — something fails if THIS step is done wrong, before the next one lands.
  A step that builds something nobody calls cannot fail, so it is not a step.

The instruments, all in the tree unless a step below makes them:

| Instrument | Compares |
|---|---|
| `scripts/introspect_diff.sh <before> <after>` | IR, bytecode, C and stderr, byte for byte, over the corpus: reads IDENTICAL for a pure move |
| `LOFT_STATE_TRACE=1` | a body's end state per walk, by NAME: its return, each local's type and dependencies |
| `scripts/return_drift.py`, `index/return_drift.tsv` | callers that read a return its callee then changed: a ratchet that may only fall |
| `selfhost/bench/lil_check.py`, `make lil-diff` | the self-hosted front end against the Rust one, layer by layer |
| `probes/order_twin.py` (step T2 makes it a script with a ratchet) | a program against itself with its functions reordered |

"Both backends" is `--interpret` and `--native`, with `LOFT_STRICT_STORES=1` and
`LOFT_POISON=1`.  "Both front ends" is the Rust parser and the self-hosted elaborator; a step
that changes what either emits changes both in ONE commit, the self-hosted side written first
(`plans/91-self-host/README.md` § Which compiler leads).

Effort letters: XS a sitting, S a day's work of one agent, M several, H a PR of its own.

## The arcs

| Arc | What is true afterwards | Steps | A program can tell |
|---|---|---|---|
| **T** | the order a program is declared in is measured, per program | T1–T3 | no |
| **S** | which function a call reaches, and every type, is read from declarations and the caller's own body | S1–S7 | **yes** — one refusal, one clause of `(N-Index)` gone, and S4 if the owner takes it |
| **H** | every declaration is read before any body (@PLN250) | H1–H4 | only programs @PLN250 lists |
| **R** | one function reads another body's facts | R1–R3 | no |
| **O** | every body is walked after the bodies it mentions | O0–O6 | **yes** — the rows of O6 |
| **X** | the machinery the order made idle is gone | X1–X5 | no |
| **F** | the facts found after the parser use the parser's groups | F0–F4 | rows, if F0 finds one |

T, S and H do not wait for each other.  R waits for nothing and is pure moves.  O waits for
T2, S2, H2 and R.  (S2 waits for nothing: alternative D is right in both orders as it stands.)  X waits for O6.  F waits for O3.

A cloud session can do T1, T2, T3's cells, S0, O0 (done) and F0: they measure and write.
Every other step builds the compiler and is a local checkout's.

---

## Arc T — the instruments

Nothing here changes what the compiler emits.

### T1 — the census under its script  ·  S

[`pass-state.tsv`](pass-state.tsv) becomes a column of `scripts/parser_state.py`: each field
of `Parser` gets the stratum that writes it, read from a map file beside
`selfhost/front/state-map.tsv`.  The 137 rows that cross the passes or are never cleared are
re-read against design.md § The strata, each by opening the field's writes.

- **Compared against:** `pass-state.tsv`, row for row; a row whose stratum changes on the
  re-read says why in the map.
- **Red on its own:** `parser_state.py --check` fails on a `Parser` field with no stratum, and
  on a crossing field mapped to no stratum.  A field added to `Parser` without a row fails
  the next run, which is the point: the count of crossing fields is a ratchet from here on.

### T2 — the order twin  ·  S

`scripts/order_twin.py`, grown from [`probes/order_twin.py`](probes/order_twin.py).  For each
program it writes twins — the functions reversed over all their slots, reversed inside each
run of adjacent functions, and (from O0 on) in mention order — and compares, by name:

1. what the program prints and its exit code, on both backends;
2. its diagnostics, sorted, positions masked;
3. per function, the final walk's `fn-end` line of `LOFT_STATE_TRACE` and its row of
   `loft introspect --show-ownership`.

Numbers a program prints of itself (a bytecode position, a store number) are masked:
`@FR-F-Order` leaves them out.  The result is `index/order_twin.tsv`, one row per program that
is not `same`, with a kind — `value`, `diagnostic`, `lowering`, `refused` — and a ratchet on
each kind's count.

The first reading is [`probes/order_twin.scripts.tsv`](probes/order_twin.scripts.tsv): of 400
programs under `tests/scripts`, 10 are not `same` with every function reversed, 6 with adjacent
functions reversed, on `--interpret`, by output only.  Each row is read before it is counted:
a harness fault is fixed in the harness, a real one becomes a row with its cause.

The second reading is the language suite
([`probes/order_twin.suite.tsv`](probes/order_twin.suite.tsv)): of the 1,819 cells that have
a `main` and two functions, 123 are not `same` with every function reversed (5 print or exit
differently, 118 stop), and 92 with adjacent functions reversed.  By the first line the twin
prints, none read further than that:

| Family | Cells | What the first line says |
|---|---|---|
| harness | 15 | the twin is written outside the cell's directory, so a library beside the cell is not found: the tool gives the twin its source's library path |
| parse | 18 | `Expect token )`, `Expect token ;`: the tree's shape is read from a declaration below (`call_of_call_below`) |
| name | 10 | `Unknown variable`: an enum value written bare, a function used as a value, `f#read` |
| type | 15 | `cannot change type from integer to E`, `Unknown field`: the first walk gave a local another type |
| diagnostic | 23 | a warning or a refusal the cell's own order does not give |
| answer | 15 | the cell's own assertion fails: a hook order, a value |
| store | 9 | `a store was freed twice`, a free of a store that is not there |
| panic | 15 | the compiler stops: `Too few parameters on i_4text_n_pick`, 10 cells at one line of `state/codegen.rs` |
| exit | 5 | a refusal the cell expects is not given, or the compiler panics where it refused |

So 108 cells: 34 in the attic and 74 in 16 chapters, `closures` 16 of them.  The `parse` and
`name` families are what arc H removes on its own — a declaration below is known before any
body is read — and the count after H2 is the check of that sentence.  The others are O6's.
Not measured: the same cells on `--native`, and through the self-hosted front end.

- **Compared against:** the controls.  `hook_order`, `hook_order_first`, `index_trust` and
  `index_trust_first` read `value`; `cycle_order` and `const_arg_below` read `lowering`;
  `local_join`, `late_local_target` and `declared_null` read `same`.
- **Red on its own:** a control that reads the wrong kind fails the run, so a harness that
  compares nothing cannot pass.  The `hook_order_first` control needs the second twin: with
  every function reversed it reads `same`, because `struct P` then lies below `pick` too and
  the hook runs again — a third order of one program, and a third answer.
- **Built** (6c75e915cb, a1d665fa45): `scripts/order_twin.py` and its ratchet
  `index/order_twin.tsv` over `tests/scripts` — 509 programs, 247 rows (refused 8, value 12,
  lowering 227).  What read as a difference but was the harness is masked in the harness
  (test order, diagnostic positions, split-local names, attributes that move with their
  function); TESTING.md says what the twin compares.  Not built yet: the mention-order twin
  (O0 on) and the controls' kind check.

### T3 — the order cells  ·  XS

`loft-suite/rules/calls/F-Order/`, one file per order, the expected output computed by hand:
`hook-above` / `hook-below` (four lines: the copy `pick` makes is dropped) and `trust-above` /
`trust-below`.  The `-below` cells carry `@EXPECT_FAIL` until O6.  `cycle_order` and
`const_arg` print the same in both orders, so they stay rows of T2 and get no cell.

- **Compared against:** the hand-computed lines, never "the two orders agree".
- **Red on its own:** each `-above` cell passes today and each `-below` cell fails today;
  `make falsify` on the build before O6 is the receipt.  Each passes `lil_check.py`.

---

## Arc S — what a call reaches is read from declarations

Ruling R1 (design.md): a programmer can tell which function a call reaches.  Today the
nullability of an argument chooses between `m(τ)` and `m(τ?)`, and nullability is the one part
of a type the compiler infers from flow — `probes/narrowing_selects.loft` shows seven
narrowings choosing — and in one case from another function's body (`index_trust`).  This arc
takes nullability out of the choice, and the other body out of the type.  Why a close case
is refused: because a reader of the call cannot tell what runs, never because it is hard to
build.

### S0 — the census of close definitions  ·  XS

[`probes/null_overloads.py`](probes/null_overloads.py) over every tree a release reaches.
Measured here: no pair in `default/`, `lib/`, `selfhost/`, `examples/` or `loft-libs-core`;
one in `tests/scripts` (`2701-…`: `bump_tree(&Tree)` beside `bump_tree(&Tree?)`).  In
`loft-suite` (at the pinned `0b2d29e`): 25 pairs in 11 cells under `rules/` — `F-Recv` 2
cells, `Disp-Specific` 3, `Disp-Applicable` 2, `Disp-Key`, `Disp-Dynamic`, `C-Var`, `T-Syn`,
`B-OutOfLine` and `T-Destr` one each — and 2 in the attic.  Each is rewritten with S1: the
cells of `F-Recv` and `Disp-Key` become the refusal's cells, the others drop the twin.  Still
to run: the other `loft-libs-*` repositories, and the consumers' trees on a copy.

- **Compared against:** the compiler's own answer — a debug print where an overload set takes
  a member (`parser/dispatch.rs`), run over the same trees, lists the same pairs.
- **Red on its own:** the script reads signatures by a pattern; a pair the counter lists and
  the script does not is a fault of the script, fixed before S1 trusts its zero.

### S1 — two definitions that differ only by `?` are one  ·  S  ·  ⚑ a documented surface

`@FR-Disp-Key` drops nullability from the key: `m(τ)` beside `m(τ?)` is a redefinition, refused
where the second is declared, with the cure in the message (keep the `τ?` one and test
`self == null` in it).  `@FR-Disp-Specific` drops its nullability step: nullability ranks
nothing, so in a set whose members differ elsewhere the same member is reached whatever the
compiler knows about null at the call.  `@FR-F-Recv` keeps its first half (a lone `m(τ?)`
takes every receiver; a lone `m(τ)` takes a `τ?` with (N-Store)'s warning) and loses the pair.
This reverses a shipped surface (@PLN25), so it is one PR, labelled `freeze:broken`, with the
decision entered in the register as it lands: the refusal is its site, the cell its guard.

- **Compared against:** `loft introspect --show-resolution` over the corpus, before and
  after: every call of every program without a close pair reaches the same definition.
  S0's list is the whole difference.
- **Red on its own:** a cell declaring the pair is refused in both declaration orders; a cell
  with `f(a: integer?, b: u8)` beside `f(a: integer, b: integer)` reaches the same member for
  a nullable `a` and for `a` under `if a != null`; the falsified receipt is the build before.

### S2 — `(N-Index)` loses its length-local clause  ·  S  ·  ruling R2

`(N-Index)` reads `v[i]` as non-null for a constant index, a loop's own variable or counter,
an index tested against `len(v)`, and — the clause in question — arithmetic over a local
`n = len(v)` "assigned once, with v and every view of it written by no statement that can run
after it".  Whether a call writes `v` is read from the callee's body.  That clause is the one
place a body reaches a type in another body.

**The alternatives, each run.**  One switch at the one site that decides it
([`probes/trust_switch.patch`](probes/trust_switch.patch), not in the tree), six call shapes
([`probes/trust_cells.loft`](probes/trust_cells.loft)), the same with every callee below
`main` ([`trust_cells_below.loft`](probes/trust_cells_below.loft)), and the corpus: 670
programs through `--check` (`tests/scripts`, `tests/docs`, `examples`, the library tests,
`selfhost/bench/bgen_check.loft`) and 477 scripts run on `--interpret`.

| | What ends the trust at a call | The sentence a programmer needs | Callees above: which of the six reads are trusted | Callees below | Corpus |
|---|---|---|---|---|---|
| **A** | the callee's body writes the vector, through any call it makes (today) | read every function the call can reach | no call, a reader, a `const` reader, a built-in | **all six**, the two writers too: null into `integer`, silently | — |
| **B** | the vector goes to a parameter not declared `const` | read the callee's signature | no call, a `const` reader, a built-in | all six, as A | no diagnostic changes |
| **B′** | B, for the internal operators too | the same | none: the operators declare no `const` | none | not run: nothing is trusted |
| **C** | the vector goes to any call | none needed | no call only — `len(v)` itself ends it | all six, as A | no diagnostic changes |
| **D** | there is no such trust: the clause goes | "an index held in a local is not proven" | none | none: **the same in both orders** | no diagnostic and no output changes |

What the runs show:

- **A, B and C are all wrong with the callee below** (A and B run on `--native` too):
  `main`'s first walk does not know a function declared below it, so the call is not seen
  as a write at all.
  B and C become right only after the header sweep (H2); D is right today.
- **C is not a rule**: the standard library's `len` is a call, so the trust ends at the next
  `len(v)`.  It needs a list of readers, which is B.
- **Nothing in the corpus needs the clause for its types.**  With it gone no program gains a
  warning and no script prints another line.  The control
  ([`probes/trust_needed.loft`](probes/trust_needed.loft)) gains two warnings, so the run can
  fail.

**Taken: D** (the owner, 2026-12-18; ruling R2).  It is the only alternative whose answer a programmer reads off the call
site, the only one right in both orders before any other step, and it costs no program of
the corpus anything.  A program that held a length in a local writes `v[-1]`, an index tested
against `len(v)`, or `!`, which is what the warning already says.  The C backend's loop form
(`formal/rewrites.md` § The length-local form) keeps `length_locals` as its own fact: an
optimisation may read bodies, because it changes no type and no answer (`GOALS.md` § No gun).

Over `loft-suite` (3,608 cells at the pinned `0b2d29e`, `--check`) exactly one cell changes:
`rules/types/N-Index/a-length-local-and-a-loop-counter-read-non-null.loft`, the clause's own.
Its length-local half becomes the cell that the read is `τ?`.

Not measured: `selfhost/bench/lil_elab.loft` (the debug build's `--check` aborts on it, with
or without the switch), library sources no test of theirs reaches, the other `loft-libs-*`
repositories, the consumers.  The step's first half runs the switch over those.

- **Compared against:** the switch, on by default at the end: every program of the corpus,
  `lib/` and `selfhost/` prints and diagnoses as before, or is a row here with the spelling
  it changes to.  The C writer's loop form is compared apart: its rows of the perf portal do
  not move, since it keeps its fact.
- **Red on its own:** `trust-below` and `trust-above` both print `i|opt-null|0` / `i|null`
  with the warning, before any change of order; `trust_needed` warns twice; a cell with an
  index tested against `len(v)` stays trusted.
- **Built:** the clause is gone from both front ends (`index_leaf_of`, the port's `fits`);
  `length_locals` keeps only the loop form's fact.  `trust_cells` and `trust_cells_below`
  answer `opt` for all six shapes in both orders and now pass `lil_check`; `trust_needed`
  warns twice.  No warning changes over 669 programs (`tests/scripts`, `tests/docs`, the
  library tests, `examples`), and the suite passes on both backends (4,906 runs).  The
  clause's cell became two: `a-length-local-reads-nullable-in-either-order-warns`
  (falsified at 7d213fce5a) and `a-loop-counter-and-the-spellings-of-a-kept-length-read-non-null`.

### S3 — no walk reads another body for a type or a target  ·  XS

An assert, on in every build: from the start of a final walk to its end, the reads of another
body's row (step R1's reader) are tagged with what they decide, and a read that feeds a type's
nullability, a type's identity or the choice of a definition panics with the site.

- **Compared against:** the corpus runs with the assert on and nothing else changed.
- **Red on its own:** on a build before S2, `index_trust_first` trips it.  That is its falsified
  receipt, and it is what keeps R1 true after this plan.

### S4 — which definitions one name may have  ·  S  ·  rulings R3, R5 and R6

`(Disp-Specific)` ranks each argument against each parameter — exact, widened, lossy,
converted — adds a nullability step, compares definitions position by position, and
`(D-Rank)` with `(G-Select)` orders a generic member under a concrete one and one generic
under another by "admits strictly fewer types".  The question is whether a programmer can
tell from a call which definition that reaches.

**The alternatives, each run.**  One probe where a set is selected
([`probes/disp_census.patch`](probes/disp_census.patch), not in the tree) asks every
alternative at every call; the control is
[`probes/overload_ranks.loft`](probes/overload_ranks.loft), its answers computed by hand
before the run.

| | The rule | The sentence a programmer needs | `m(1, 2)` on `m(integer, float)` / `m(float, float)` | `q(b: u8)` on `q(integer)` / `q(float)` | `p([1])` on `p<T>(T)` / `p<T>(vector<T>)` |
|---|---|---|---|---|---|
| **A** | today: four ranks, a nullability step, generics ordered by what they admit | the chapter | `m(integer, float)` | `q(integer)` | `p<T>(vector<T>)` |
| **B** | the one definition whose parameter types ARE the argument types; else the only one that takes the call; else refused | "the one written for exactly these types, or the only one that fits" | refused | refused | refused |
| **C** | position by position, exact beats anything else, and nothing else is ranked | "the one that matches more of my arguments exactly" | `m(integer, float)` | refused | refused |
| **D** | today, but two generic members are never ordered against each other | A's, less `(G-Select)` | `m(integer, float)` | `q(integer)` | refused |

Every alternative reaches the same definition for an exact match (`f(5)` on `f(integer)` /
`f(float)`, `w(b: u8)` on `w(integer)` / `w(u8)`) and for a concrete definition beside a
generic one (`s(5)` on `s<T>(T)` / `s(integer)`).

**What the corpus uses.**  Over 654 programs of `tests/scripts`, `tests/docs` and `examples`,
the 15 library test files and four entries of the self-hosted compiler
(`bgen_check`, `lil_middle`, `lil_vm`, `run_front`), through `--check`:

- 10 calls go through an overload set at all, in 3 files; the libraries and the self-hosted
  compiler make none;
- at 6 of them one definition takes the call, at 4 two do, and all 4 are an exact match
  beside a generic member (`show`, `summary`, `touch`);
- **no call is decided by a rank**, so B, C and D each leave every call of the corpus where
  it is.

**Ruling R3 (the owner, 2026-12-18): the definitions are limited, not the call.**  B, C and D
each make a call harder to write: `q(b)` wants `q(b as integer)`.  That is the wrong side.
What is made sound is what a name may be DEFINED as; a call into a sound set needs no `as`.

**Alternative E — a set of definitions is refused where it is declared, when it holds:**

| Limit | The set it refuses | What that set does today | Probe |
|---|---|---|---|
| **null** (R1, step S1) | two definitions that differ only by `?` | routes on a nullability the flow infers | `narrowing_selects` |
| **range** | two that differ only by the range of an integer: `t(u16)` beside `t(integer)` | `t(b: u8)` is `ambiguous-call`, at every such call | [`range_tie`](probes/range_tie.loft) |
| **generic** | more than one definition with type parameters | `(G-Select)` orders them by what they admit: `p([1])` reaches `p<T>(vector<T>)` | `overload_ranks` |

With the three, what a call reaches is one sentence: **the definition written for these
types — a variant is also its enum, a ranged integer is an integer — before one that
converts an argument; the generic definition when no written one takes the call.**  A call
is never refused for a tie two ranges make, and no clause compares two generic definitions.

**What E costs**, by [`probes/set_limits.py`](probes/set_limits.py) (a reading of `fn`
lines) and the census joined to it:

- `default/`, `lib/`, `selfhost/`, `examples/`: no set outside a limit.  The standard
  library's `abs`, `min`, `pow` are `integer` beside `single` beside `float`: kinds, not
  ranges.
- `tests/`: 2 sets (`bump_tree`, S1's; `touch`, a range pair beside a generic).
- the suite: 49 sets in 26 rule cells and 16 in 9 attic cells, each written to state the
  clause its limit retires.
- **no call changes its answer and none gains an `as`.**  Of the suite's 83 calls a rank
  decides in a named set, 44 sit in a set a limit refuses and go with it.  The other 39 stay
  as they are, in three shapes the sentence above covers: a variant beside its enum at one
  position of several (18: `hit(Fireball, Crate)` reaches `hit(Fireball, Entity)`), a written
  definition beside the one generic (12), and one position where one definition takes the
  argument as it is and another converts it (9: a `u32` on `wu1(integer)` / `wu1(float)`).

[`probes/variant_fallback.loft`](probes/variant_fallback.loft) holds the three shapes that
stay; B refuses two of them and C one.

**The sentence's two tiers are the language's own.**  "Written for these types" is the
conversions that change no value — an integer into a range that holds it `(C-Int)`, a
variant into its enum `(C-Var)`, a present value into `τ?` `(N-Intro)`; "converts an
argument" is `(C-Num)`, where the value is rewritten.  The design behind both: what cannot
lose anything takes no `as`.  [`probes/implicit_conversions.loft`](probes/implicit_conversions.loft)
runs every conversion made without one, and four do lose something, on both backends:

| Implicit today | What is lost |
|---|---|
| `integer` into `float` | above 2^53: `9007199254740993` reads `9007199254740992` |
| `integer`, `u32` into `single` | above 2^24: `16777217` reads `16777216` |
| `integer` into `boolean`, at an argument only | `0` is `true`; at a declared local the same pair is refused |
| `integer` into `character`, at an argument only | a number that is no code point is an empty character; refused at a local |

They are outside this plan — S4 moves none — and are named here because the range limit
rests on the same design: a ranged integer is an integer, exactly.

**Ruling R5 (the owner, 2026-12-18): E is taken, and the generic definition is the
fallback** — reached only when no written definition takes the call.  So `t(3)` on
`t(float)` / `t<T>(T)`, `ambiguous-call` today by `(D-Rank)`, reaches `t(float)`: a refusal
becomes an answer and no program moves.

A user's `operator` members on one left type are a set by the right operand, and the limits
hold for them as for a function.  Of the 26 such sets in the measured trees one is outside
a limit: `times(V, u8)` beside `times(V, integer)`, in the suite cell that states the rank.

**Where a crossing is refused — ruling R6.**  Two definitions CROSS
when each is the closer one at a different position: `two(Fire, Ent)` beside
`two(Ent, Ice)`, or `m(integer, float)` beside `m(float, integer)`.  A call at their MEET —
`(Fire, Ice)`, `(integer, integer)` — is taken by both, and neither is closer.  E's limits
do not reach it.  The alternatives, each run
([`probes/cross_sets.py`](probes/cross_sets.py), `crossing_meet`, `crossing_open`):

| | The rule | What it does to the set without its meet | Sets it changes |
|---|---|---|---|
| **A** | today: the call that can reach the meet is refused | every call written at variants away from the meet runs (`fire-any 1`, `any-ice 2`, `any-any`); a call at `(Fire, Ice)` is `ambiguous-call`; and so is `two(Fire { n: 3 }, a)` with `a: Ent` holding a `Crate` — refused "at (Fire, Ice)", a pair the program never makes.  For numbers the cure is an `as` at the call: `m(1, 2 as float)` | none |
| **B** | the set is refused where it is declared, until the definition for the meet is written | one refusal, at the two definitions, naming `two(Fire, Ice)`.  With it written every call above runs and the meet is reached by variants and by enum-held values alike (`fire-ice 12`) | 8: 7 in cells that expect today's refusal, 1 (`hit`, `C-Var`) that runs today and needs `hit(Fireball, IceWall)` |
| **C** | no two definitions of a name may cross at all | the meet cannot be written either: a name is closer at one position only | 12: the 8, and the 4 sets that run today on their meet (`dy`, `mq`, `sel`, `les`) |
| **D** | the leftmost position decides | no refusal: `(Fire, Ice)` reaches `two(Fire, Ent)`.  Not run — no build has it; read off the definitions | none refused; the 7 expected refusals become answers |

No set of `default/`, `lib/`, `selfhost/`, `examples/` or `tests/` crosses; the suite has 12
that do, 10 over an enum and 2 over numbers.

**Ruling R6 (the owner, 2026-12-18): B is taken.**  A set whose definitions cross is refused
where it is declared, until the definition for the meet is written.  The crossing is a
property of two definitions, so that is where it is
reported, once, to whoever wrote them — today it surfaces at the first call that holds a
value at the enum, in code that may not own the definitions, for a pair of values it never
has.  The sentence is one a definer can check by reading the set: *where two definitions
each fit better at a different argument, the one for both is written*.  With every meet
written, each call has one closest definition, so `(Disp-Ambiguous)` has nothing left to
refuse at a call — and for numbers no call needs an `as`, which is R3.  C gives up the
two-position fallback four suite sets are written for; D is a rank the caller has to know,
and it makes the answer depend on the order the parameters were written in.  What B costs:
one definition added to one suite cell.

**What the language suite holds** (3,608 cells at the pinned `0b2d29e`;
[`probes/disp_suite.tsv`](probes/disp_suite.tsv) per rule).  991 calls go through a set; at
315 several definitions take the call: 205 exact, 84 decided by a rank, 26 refused today.

| | Calls that move or are refused | Cells | Where |
|---|---|---|---|
| **B** | 77 by a rank (and 38 that are S1's close pairs) | 23 (and 11) | the `dispatch` chapter 13 cells, `G-Select` and `G-Iface` 3, `C-Var` 1, `Op-Left` 1, the attic 5 |
| **C** | 60 | 18 | the same, less the cells where an exact position decides |
| **D** | 35 | 8 | `D-Rank` 2, `G-Select` 1, `G-Iface` 2, the attic 3 |

Every one of those cells is written to state a ranking rule: its header names
`Disp-Specific`, `D-Rank`, `G-Select` or the rule's crossing.  No cell written for anything
else has a call a rank decides.  So the ranks are tested and not used, in the suite as in the
libraries.  `Op-Left` is the one reach outside named functions: a user's `operator` members
on one left type are chosen by the right operand as a call is, so `a + b` with a `u8` on the
right and members for `integer` and `float` is `q(b)`'s case.

Not measured: `lil_elab` (the debug build's `--check` aborts on it); the other `loft-libs-*`
repositories; the consumers.  The built-in operators and the names with one definition per
receiver type are not sets and are not touched: a call there is chosen by its first
argument's type (`Data::select`).

- **Compared against:** the probe's line for every call of every tree a release reaches,
  before and after: a call into a set that stays reaches the definition it reached, and no
  call gains a diagnostic.  The suite cells that hold a refused set are each rewritten as the
  refusal of that set, naming both definitions — never deleted.
- **Red on its own:** one cell per limit, refused at the declaration with no call in the
  program; one for the crossing, `crossing_open` with its calls removed, refused at the two
  definitions and naming `two(Fire, Ice)`; `crossing_meet` printing what it prints today;
  the `C-Var` cell's `hit` given `hit(Fireball, IceWall)` and printing what it printed;
  `variant_fallback` and `q(b)` on `q(integer)` / `q(float)` as cells that print
  what they print today.  `t(3)` on `t(float)` / `t<T>(T)` prints `float`, where the build before
  the step refuses it.

### S5 — a boolean or a character slot takes no number  ·  S  ·  ruling R4

`(C-Only)` says `⤳` is the only implicit conversion, and `⤳` holds no `integer ⤳ boolean`
and no `integer ⤳ character`.  `(E-Truthy)` reads any value as present-or-absent at a
condition, `!`, `&&` and `||` — "and nothing else".  The compiler does more
([`probes/bool_char_slots.loft`](probes/bool_char_slots.loft), both backends):

| Stored without an `as` | Into | Today | What is lost |
|---|---|---|---|
| an integer, a float, a single, a text, a character, an enum | a `boolean` parameter, return, yielded value or field | accepted | `flag(0)` is `true`: the value becomes "is not null" |
| an integer | a `character` parameter | accepted | `55296` is no code point and reads as an empty character |
| a character | an `integer` parameter | accepted | nothing; its `as` is asked for at a local |
| any of them | a declared local (`b: boolean = n`) | refused, naming the `as` | — |

So one pair is accepted or refused by the position it is written in.  The cause is one
loop: `convert` takes every `OpConv…` operator the standard library declares, and the
operators a condition needs (`OpConvBoolFromInt`) and a character literal needs
(`OpConvCharacterFromInt`) are declared the same way as `OpConvFloatFromInt`.

**Ruling R4 (the owner, 2026-12-18): taken, but a character into an integer stays automatic,
everywhere** — step S6.

**The step:** a value store (`convert_store_as`: argument, return, yield, field, element)
takes none of `OpConvBoolFrom…` and `OpConvCharacterFromInt`.  The
condition (`convert_condition`), `!`, `&&`, `||`, the compiler's own presence tests and an
explicit `as` keep them.  `(Disp-Applicable)` loses "`character` or `boolean`" from its list
of implicit conversions.  The refusal is the one a local gets today, with its cure:
`n != null` or `n as boolean`, `n as character`.

**Measured** with [`probes/conv_census.patch`](probes/conv_census.patch) (not in the tree: it
prints each operator `convert` applies, and has a mode that refuses these at a store) over
4,609 programs — `tests/`, `examples/`, `lib/`, four entries of the self-hosted compiler and
the suite:

- conditions are where these operators are used: 10,955 distinct sites of `OpConvBoolFromInt`
  through the test face, against 5 through a store;
- with the stores refused, **three programs change, all suite cells**: `Disp-Applicable`'s
  `a-set-member-takes-every-argument-its-lone-twin-takes`, `G-Yield`'s
  `a-yielded-value-converts-into-its-element-type`, and `1925b` in the attic.  Each states
  the conversion; none is a program that uses it.  (The run also refused a character into
  an integer, which R4 keeps: that was a fourth cell, `1925` in the attic, and it stays.)
- nothing in `default/`, `lib/`, `selfhost/`, `examples/` or `tests/` changes, and a cell of
  conditions, `assert(n, …)`, `!v`, `n && !t` and every explicit `as` prints the same with
  the mode on.

`integer ⤳ float` and `integer ⤳ single` stay as `(C-Num)` has them: they round above 2^53
and 2^24, and the owner accepts that.

**Null detection is not what goes.**  The conversion to `boolean` exists to ask "is this
value there?", and every construction that asks it is a truthiness position or an operator
of its own: `if v`, `while v`, `assert(v, …)`, `!v`, `a && b`, `a || b`, `v ?? d`, `v?`, `v!`,
`v != null`, and the narrowing an `if v` gives.
[`probes/null_detect.loft`](probes/null_detect.loft) runs them all and prints the same four
lines with the refusal on as with it off.  What goes is the one spelling that is none of
them: the bare value in a boolean SLOT — `flag(v)`, `fn has(v: integer?) -> boolean { v }`,
`P { on: v }` — which reads as handing the value over and answers "is not null".  Written
`flag(v != null)` or `flag(!!v)` it says what it does, and both run today.

- **Compared against:** the census before and after: no `OpConvBoolFrom…` and no
  `OpConvCharacterFromInt` is applied at a store; every diagnostic of the corpus but the
  three cells' is unchanged; the five `→ boolean` rows and `integer → character` of
  [`probes/conv_matrix.tsv`](probes/conv_matrix.tsv) read `refused` in every column;
  `lil_check` agrees on `bool_char_slots`, the self-hosted front end refusing the same lines.
- **Red on its own:** `bool_char_slots` as cells — one per position, each refused naming
  the `as` — fail on the build before the step, where they print the three lines above; the
  condition cell passes before and after.  It breaks a program that compiled, so the
  change carries `freeze:broken`.

### S6 — a character is its code point, at every store  ·  S  ·  ruling R4

`⤳` gains one rule: `character ⤳ Integer[0, 0x10FFFF]`, the code point, the character null
reading as the integer null.  Nothing is lost by it, so by the design it takes no `as`.

Today ([`probes/conv_matrix.tsv`](probes/conv_matrix.tsv), row `character -> integer`): taken
at a parameter, a return, a field and an element, refused at a declared local.  And the
range is not asked — row `character -> u8`, with `'€'` (8364): a `u8` parameter and a `u8`
return hold 8364, a `u8` field and element hold 0, a local refuses; only the nullable
slots answer as `(I-Narrow-Opt)` says, null.

**The step:** the variable seam takes the pair as it takes `(C-Num)`'s
(`changes_representation`, `parser/expressions.rs`), and the conversion's result carries
the code-point range, so `(C-Int)` and `(I-Narrow)` decide a narrower slot as they do for
any integer: refused into a dense `u8`, checked into `u8?`.

- **Compared against:** the two rows of the matrix: `character -> integer` reads 8364 in
  every column, `character -> u8` reads `refused` in every dense column and null in every
  nullable one.  `'a'` into a `u8` slot is not a literal that fits (the value is not known
  where a variable holds it), so it takes the cure `(I-Narrow)` names.
- **Red on its own:** the `local` cell of the first row and the `param`, `return`, `field`,
  `element` and `assign` cells of the second each fail on the build before the step.

### S7 — one relation at every store  ·  S  ·  two defects the matrix found

The invariant S5 and S6 rest on: **a pair of types has one answer, whatever the store** —
LOFT_OPERATORS.md says a conversion's mode "depends on the types involved, not on the
context".  [`probes/conv_matrix.py`](probes/conv_matrix.py) asks it of 27 pairs at six
positions, each with the slot dense and nullable.  After S5 and S6 two seams still answer
on their own:

| Seam | Program | `--interpret` | `--native` |
|---|---|---|---|
| an assignment to a NULLABLE field makes no conversion | `x.f = a` with `f: float?`, `a: integer = 300` | prints the integer's bits as a float (`0.000…`) | `a float expected, a Int found` |
| | the same with `single` into `float?` | `null` | refused likewise |
| | a plain enum, a character into `integer?` | `i64::MIN + 2`, `i64::MIN + 8364` | refused; `8364` for the character |
| | a text into `boolean?` | panics, `index out of bounds` in `database/allocation.rs` | refused |
| a character into a `text` local | `b: text = ch` | `null` | `a text expected, a Char found` |

The dense field (`f: float`) converts on both backends and so does the literal
(`F { f: a }`), so the first seam is the nullable assignment alone.  Both are defects of
what is there, not of a ruling: the answer is wrong and nothing says so on the interpreter,
and the two backends disagree.  [defects.md](defects.md) lists them with every other defect
the plan's probes met.

**The step:** the nullable field assignment asks `convert_store` as the dense one does; a
character into a `text` local is refused as it is at every other store.

- **Compared against:** the matrix, whole: every pair's row is one answer among its dense
  columns and one among its nullable ones, each cell's value computed by hand, on both
  backends.  It becomes a suite cell per pair under `C-Num`, `C-Int`, `C-Only`.
- **Red on its own:** the `assign?` column of ten rows and the `local` cell of
  `character -> text` fail today.

---

## Arc H — every declaration before any body

@PLN250 owns the sweep and its cells; this arc is the part this design adds to it.

### H1 — a declaration half and a body half  ·  M

Each item function of both front ends is cut in two at the point its declaration is complete
(`parse_function`: after `add_fn`, before `parse_code`).  One step per item kind: function,
struct, enum, constant, interface, alias, `use`.

A parameter default and a field default are expressions: they belong to the body half, so
that they are walked with every declaration known (design.md finding 14).  The declaration
half records where the default starts and steps over it.

- **Compared against:** `introspect_diff.sh` IDENTICAL over the corpus; `lil_check` agrees.
- **Red on its own:** the two halves are called in today's order by today's caller, so a cut
  at the wrong point changes what is emitted and the diff shows it.

### H2 — the sweep, and the item index  ·  M

@PLN250 P1: the declaration halves run for every file before any body half.  While the sweep
steps over a body it records the item index (design.md § Stratum 0): where the body starts,
and the names it mentions.  The self-hosted side reads both from its tree.

- **Compared against:** `headers::declaration` of every definition after the sweep equals what
  it is today after pass 1, less the columns a body fills (@PLN249 B5); the mention sets of
  the two front ends are equal per body, by name.
- **Red on its own:** @PLN250's P0 cells turn green; a body whose recorded start is wrong
  fails O1's token comparison.  `param_default_below` and `field_default_below`, refused
  before the step, print what their `_first` controls print.
- **Built:** the mention sets, header and body.  The lexer collects what the header parse
  reads past the function's name, `skip_body` what the body holds (a string hole's code in,
  its format spec out); `LOFT_TRACE_MENTIONS=1` prints them, and the self-hosted side reads
  the same set from its tree.  Equal per body by name on 55 programs (`lil_diff --channels
  LOFT_TRACE_MENTIONS`).  Open: the body's start, for O1.

### H3 — layout after every lookahead  ·  S

The layout step (`reserve_late_return_buffers` and the passes around it, `passes.rs:1223`) is
named as one function with one precondition: every lookahead walk has ended.

- **Compared against:** IDENTICAL: it runs where it runs today.
- **Red on its own:** an assert that no `layout_blocked` record is left when the first final
  walk starts; a build that moves a lookahead walk after layout trips it.

### H4 — a constant without a type, typed on demand  ·  S

Design.md § Stratum 1.  The value is walked when a reader first asks for the type; a constant
reached again while its own value is being walked is an error naming the cycle.

- **Compared against:** every constant's type and value in the corpus equal today's.
- **Red on its own:** `untyped_const_below` prints `u|4|5` with no `const-reevaluated` advice;
  a two-constant cycle cell is refused.

---

## Arc R — one reader

### R1 — `row_of`, one site per step  ·  M in all, XS each

A function `row_of(callee)` (design.md § One reader) that answers each site exactly as that
site's own test answers today.  The sites, in this order: `calls.rs:860`, `call_args.rs:666`,
`control.rs:12428`, `control.rs:8551`, then the eleven uses of `pass2_bodies`, then the twins
in `selfhost/src/el*.loft`.

- **Compared against:** IDENTICAL after each site.
- **Red on its own:** `row_of` is given the site's old test as an argument for one commit and
  asserts the two answers equal over the corpus; the argument goes in the next commit.
- **Built** (63326b3009, eff027bfe6): the four order tests ask `row_of` in both front ends.
  Over 4,454 programs the old tests and `row_of` disagreed in 28 rows of 13 programs (bound
  stubs, pass-1 default values), and taking `row_of`'s answer emitted all 13 identically;
  the move then read IDENTICAL over 3,283 programs.  `control.rs`'s "this body had a first
  walk" is the reader's own question and stays with `pass2_bodies` until X2.

### R2 — every other read, counted  ·  S

`LOFT_TRACE_ROWS=1` prints each read of a definition's body-filled columns
(`placed_facts::FACTS` and the columns of @PLN249 B5) that does not come through `row_of`:
the reading function and the column.  Each printed site is moved to `row_of`, or marked as a
read of the body's OWN row.

- **Compared against:** IDENTICAL after each site moved.
- **Red on its own:** the count over the corpus is a ratchet that ends at zero; the accessor
  of those columns takes a token only `row_of` and a body's own walk can make, so a new
  direct read does not compile.
- **Open, the self-hosted twin:** `use_analysis::return_ownership`'s read of a fresh
  instance's code has no hook in the port (`25-generics`: Rust 9 lines, the port 0), and the
  port reads an interface default's instance before it counts as walked where Rust does not
  (`lil_diff --channels 'LOFT_TRACE_ROWS'`).
- **Built** (c29d920af3): the rule lives on `Data` (`src/rows.rs`), ten entry points report a
  read of a body that is not final, and `scripts/row_reads.py` keeps the ratchet
  `index/row_reads.tsv` (1,109 reads in 48 of 646 programs, 1,073 at `call_dependencies`);
  the map is [r2-reads.md](r2-reads.md).  The count reaches zero only with the walks in
  mention order (O3); the accessor token is not built.

### R3 — the implicit calls have mention edges  ·  S

For each kind of call a body makes without naming it — a drop or copy hook at a scope end, an
operator, a conversion, a field default, an iterator, a generic's template — the item index
gets the edge, from declarations alone (a local of a type with a hook mentions the hook).

- **Compared against:** the calls the final walks resolve, per body: every resolved callee is
  in the body's mention set.
- **Red on its own:** `row_of`'s `Late` count (design.md) over the corpus is zero, and a cell
  per kind — `hook_order` is the hook's — has a `Late` read with its edge removed.
- **Built:** the edges.  A mention set holds, besides names, every operator symbol, `as`,
  `for` and `"` for a string literal (`Lexer::mention_of`); the graph takes a symbol to the
  `operator` forms it calls and a type's name to the type's `operator` members, the hooks
  among them.  [`scripts/late_reads.py`](../../../../scripts/late_reads.py) walks each
  program's graph in mention order and classes every cross-body read
  (`LOFT_TRACE_ROWS=all`): `late` 0 and `no-node` 0 over `tests/` (646 programs) and the
  language suite (2,780 cells).  Removing both the operator and the type edges makes 18 reads
  `late` (`25-generics`, `30-formatting`, `the-reference-bounds-…`); either kind alone covers
  them.  No traced site reads a hook's row, so `hook_order`'s hook has no read to lose.  Three
  kinds need no edge: an instance is walked after its template, an interface's default body
  with its declaration, and a dispatcher built at a call is ready once what it routes to is
  walked.

---

## Arc O — the order

### O0 — the walk order, measured  ·  S  ·  Q6 decided: mention order

[`probes/walk_order.py`](probes/walk_order.py) reads three graphs over the functions of one
program.  It needs no compiler change but one line of dump
([`probes/dump_numbers.patch`](probes/dump_numbers.patch), applied, measured and reversed).

| | The graph | An edge from body A to body B |
|---|---|---|
| **B** | mention, by name | A's header, its body or a format hole holds B's name; or A calls B without naming it (an operator, a hook) |
| **D** | B, narrowed | as B, but not for a name that is a parameter or an assigned local of A |
| **D2** | B, narrowed less | as D, but only where A never writes a `(` after the name; and not for a name that stands only as a field |
| **C** | resolved | the compiler resolved a call, a function value or a `par` worker in A to B (`--dump`, the inliners off) |

**The twin — does the order change an answer?**  A twin is the program with every other item
first and then its functions in one order.  Today's compiler walks bodies in source order, so
the twin's order is the walk order.  Run on `--interpret`; the verdict is the exit code and
the output.

| | The suite: 1,805 cells | `tests/`: 596 programs |
|---|---|---|
| callee first over B, D or C, against source order | no cell changes; 110 are reordered | none; 29 are reordered |
| the functions reversed | 80 change: 77 refused, 3 others | 10 change |
| reversed, then callee first over B | all 80 answer as in source order | all 10 |
| … over D | all 80 | all 10 |
| … over C | 79: `F-Default/1758` stays refused, `Unknown variable 'k'` | all 10 |

Rows left out, each read by hand.  A twin whose baseline already differs from the program
(19 in the suite, 12 in `tests/`): it reaches a library beside the file, prints its own
line numbers, or is `698`, defect 13 of [defects.md](defects.md) — hoisting put its struct
above the function its default calls.  A `#cwd` line that has to stay above the first
function (1 and 8).  One program that prints its functions in declaration order, by
design.

The cell C leaves refused is finding 14: `fn call_d(k, t = mk(k))` reads `mk` in its HEADER,
and the call is resolved in each caller.  The calls a walk resolves are not the reads a walk
makes, so an exact order cannot be computed from them: it exists only while walking.

**The census — which calls are answered from a lookahead row?**  Counted per resolved call of
one body to another.  Today (A) that is every call whose callee is declared below; under an
order it is every call between two members of one group.

| | The suite: 3,100 programs, 30,299 functions | `tests/`: 1,134 programs, 8,302 functions | `lib/loft_syntax/src/syntax.loft`: 201 functions |
|---|---|---|---|
| **A**, today | 587, in 196 programs | 178, in 48 | 237 |
| **B** | 65, in 21 | 14, in 5 | 219 |
| **D** | 58 | 14 | 219 |
| **D2** | 57 | 14 | 208 |
| **C** | 56, in 19 | 14, in 5 | 192 |
| real calls the narrowing takes the edge of: D / D2 | 1 / 0 | 2 / 0 | 1 / 1 |
| of B's and C's: calls whose callee is ABOVE the caller | 38 / 29 | 7 / 7 | 66 / 57 |

- **B against C** is 8 calls in one suite cell, none in `tests/`: an attic cell whose test
  functions are named `i`, `k`, `p`, `q` and `s`, beside `bump(i: Inner)` — a parameter and
  a field named like a function.  (The ninth of the table is a call spelled `n_h2@cp1`,
  which the tool did not read when the suite ran; the pair does call each other.)  In the
  syntax library it is 27 of 237.
- **D loses real calls**: `area = c.area()`, a local named like the method it calls, in the
  user documentation's own enum page.  D2 loses none there and one in the syntax library,
  where a grammar pattern `(s: assoc)?` calls the rule `assoc` without a `(` beside a local
  of that name.  A lost edge is a `Late` read (design.md § One reader): sound, counted, and
  a call answered worse than B answers it.
- **Real code is one group.**  106 of the syntax library's 201 functions call each other in
  a circle, as a recursive-descent parser does.  No order takes that group apart: on
  balance B answers 18 calls more from a final row than today does, C 45.  What decides
  such a file is the group rule (step O3) and how good a lookahead row is (arc R), not Q6.
- **The last row is the group rule's cost, and it is new here.**  Today a member of a group
  reads a member declared ABOVE it by that member's final row.  The design's group rule has
  every member read every other by its lookahead row, so that the answer does not follow
  the declaration order.  Those calls — 29 in the suite, 7 in `tests/`, 57 in the syntax
  library under C — are answered from a final row today and from a lookahead row after
  step O3.  Where a lookahead row is right, both rules give the same answer; where one is
  wrong it is a defect of that row (`hook_order`), which the drift census counts.  So this is
  step O3's to settle by its own comparison, not a question of meaning: it takes the
  design's rule if the drift census reads zero inside groups, and until then keeps today's
  rule there (a member above is read by its final row), so that no call is answered worse
  than today.

**Q6 — the alternatives, each run:**

| | The order bodies are walked in | What the measurements give | What it costs |
|---|---|---|---|
| **A** | today: source order, twice | 80 suite cells and 10 test programs answer differently with their functions reversed; 587 + 178 calls read a lookahead row | nothing new; the plan's defects stay |
| **B** | callee first over the mention graph by name; a group by the group rule | every one of those programs answers as in source order; no program that runs today changes; 65 + 14 calls | groups by name: 8 calls, in one of 4,234 programs, are in a group no call makes |
| **C** | a callee is walked at the read that needs it | the same programs; 56 + 14 calls | a walk stopped in the middle of an expression, of a header (a default) or of a `par` check, in both front ends; and no order exists before the walk — nothing to print, to compare by twin (O2, O3) or to hold the two front ends to |
| **D** | B, less the parameters and locals | as B; 58 + 14 calls | 3 real calls lose their edge in the suite and the tests |
| **D2** | B, less the names a body never calls | as B; 57 + 14 calls | a rule about what counts as a call, kept the same in two front ends, for 8 calls in one attic cell |

**Taken: B, as the design has it, with the header in a function's mentions** (finding 14).
It is the plan's own choice and no question for the owner: what a program means does not
turn on it, and the rule it serves, `@FR-F-Order`, is written.  It repairs every program the twins found and changes none; the exact order buys 8
calls in 4,234 programs and costs the suspended walk, and its order cannot be written down
before the walk, which is what steps O2 and O3 compare against.  Narrowing is not worth its
rule: D is unsound on the documentation's own page, D2 gains one attic cell.  A group by
name that no call makes costs what a forward call costs today, and `row_of`'s `Late` count
and this census keep it visible.

Not measured: `default/`, `selfhost/` and the other libraries have no resolved graph here
(a file without a `main` dumps nothing, and the self-hosted front end did not finish a
debug-build dump); by name their groups are in finding 11.  The twins ran on `--interpret`
only, and on today's compiler: they show what an ORDER changes, not what the group rule
changes inside a group.  The suite's census ran before the tool read a call spelled
`n_f@cp1(…)`; one cell is known to move by it (A 3 to 4, B 1 to 2, C 0 to 2) and the suite
was not run again.  In the `tests/` twin, 14 programs share a file name with another and
their rows may hold the other's result; the tool names its twins apart since.  Of the
per-row results only the `tests/` census is kept
([`probes/walk_census.tests.tsv`](probes/walk_census.tests.tsv)); the twins and the suite's
census are the tool's to print again, some ten minutes each on a debug build.

- **Compared against:** each other.  A mention group that is no call group is a set of bodies
  the group rule treats worse than it must.
- **Red on its own:** the twin has controls that fail: each `_first` probe reversed is
  refused or prints something else, and callee first over B gives its own answer back;
  `hook_order` in mention order prints the fourth line its control prints.

### O1 — `resume_at`  ·  S

`Lexer::resume_at(source, offset)` in the Rust front end.

- **Compared against:** for every body of the corpus, the tokens read from `resume_at` equal
  the tokens the sequential read gave for the same span, positions included.
- **Red on its own:** a unit test over `default/` and `lib/`; a wrong offset from H2 fails it.
- **Built:** `Lexer::resume_at(at)` rebuilds the line source from the kept text and steps to
  the column; it refuses while a link is open.  The unit test
  `a_read_resumed_at_a_function_reads_what_the_sequential_read_did` resumes at every top-level
  `fn` of `default/` and `lib/*/src` and compares 40 tokens, positions included; a resume one
  column late fails it.  No port twin: the self-host walks a body from its syntax-tree node,
  so it has no cursor to move.

### O2 — the lookahead walks in mention order  ·  M  ·  behind a switch

`LOFT_WALK_ORDER=mention`, in both front ends.  The final walks stay in source order.

- **Compared against:** two things.  A program with no forward mention is IDENTICAL, switch
  on or off.  A program with one equals, by name, TODAY's compiler on its mention-order twin
  (T2 writes the twin): the same lookahead rows, since the twin's source order is the walk
  order.  A group member is compared with the twin that puts it first in its group.
- **Red on its own:** B3 of the design — `assert_pass2_def_attr_stable` and
  `check_argument_geometry` run in every build and fire when a final walk needs what its
  lookahead did not make.

- **Built:** `src/parser/walk_order.rs` (`LOFT_WALK_ORDER=lookahead` alone, `mention` with
  O3) holds the mention graph and its groups, ported from `scripts/late_reads.py`; the body
  sweep reads ahead with `resume_at`, steps over a body it already read, and saves and restores
  what the item it goes back to owns (its position, `pub_taken`, the last line marked).  The
  port is `selfhost/src/el_walk.loft`: `el_walk::ahead` puts the bodies first in the same order.
  Over the corpus 24 of 3,283 programs give other IR, each with a body read ahead
  (`LOFT_TRACE_WALK`); outputs equal except two, both fixed (a read ahead past the file's last
  item, and the `pub` a file's first item had taken).  Probes `walk_last_item`, `walk_first_pub`.

### O3 — the final walks in mention order, and the group rule  ·  M  ·  behind the switch

- **Compared against:** the twin, as in O2, now for the final rows and the output.  For
  groups the prediction is written before the step runs: `ev` lowers as in `cycle_order`,
  `od` as in `cycle_order_swapped`, in either declaration order.
- **Red on its own:** `return_drift.py` under the switch counts zero stale reads outside
  groups; one outside a group is a read that missed `row_of`.  The order twin under the
  switch reads `same` for `hook_order` and `const_arg_below`.
- **Built (the order; the group rule waits):** under `mention` pass 2's final walk takes the
  same order (`walks_final_in_mention_order`), and every walk starts from nothing read
  (`walk_restart`; the port restarts in `el::reset_uses`, the one call every pass driver makes).
  `hook_order` prints what `hook_order_first` prints.  Over the corpus 167 programs give other
  IR, 160 with the same output and exit, and 6 whose diagnostics only came in another order (O4
  puts them back).  `return_drift.py` under the switch: unsettled in 3 programs where source
  order leaves 19, and every stale read left is inside a group (`r663_a`/`r663_b`,
  `twin`/`twin_again`) or inside one item (a lambda's return read by the function that holds
  it).  The group rule itself stays out until the drift census reads zero inside groups (O0).
  Found on the way, both fixed in both front ends: an item read after a body read ahead lost its
  line marks (probe `walk_line_marks`), and the reshape refusal read a call's answer as any
  field of the record handed to it (`B-Disturb` cell
  `a-growth-of-one-field-leaves-an-element-a-callee-found-in-another`); source order had hidden
  the second only through a stale return read.  With them `lil_check` builds every tool under
  the switch and answers as without it (56 of 63 on the sample and the probes, the known
  failures).

### O4 — diagnostics in source order  ·  S

Printed sorted by (stratum, source, position) (design.md § Diagnostics).

- **Compared against:** every corpus program's diagnostics with the switch off, as a sorted
  list AND as printed: for a program with no forward mention they are the same bytes.
- **Red on its own:** a cell with a warning in a callee declared below its caller prints the
  caller's warning first.
- **Built:** each diagnostic carries the walk it came from and the place of the item that walk
  was reading, numbered by the header sweep; `Diagnostics::order_by_walk` sorts them stably at
  the end of `parse_main`, and the port's `compact_lines` reads its entries in the same order.
  The design's key (stratum, source, position) was not today's order — one function's
  diagnostics are not in position order, and a library's items are read in the middle of the
  main file — so the key is the walk's own.  Under the switch, `--check` over the corpus prints
  the same bytes and exit as without it for all 3,275 programs, the 213 with a body read ahead
  among them.  Probe `walk_diag_order`.

### O5 — the other drivers  ·  S

`parse_source`, `parse_virtual`, `parse_str`, the standard library's `parse_dir_inner`, the
self-hosted `lil_test_run`, and the cache key (B8, B11).

- **Compared against:** each driver on a program it can take, against the main driver.
- **Red on its own:** the T3 cells run through each driver that can take a file.
- **Built:** every driver that flips to pass 2 itself (`parse_source`, `parse_virtual`,
  `parse_str`, `parse_snippet`) now calls `begin_walk` there, as `reparse_main` does; without it
  pass 2 stepped over every body pass 1 had read.  `parse_dir_inner` reads each standard-library
  file through `parse`, the main driver.  The port's drivers (`lil_test_run`, `frontend`,
  `run_front`, `lil_elab`) already restart in `el::reset_uses`.  The cache key counts the
  switch (B11): `INERT_ENV` does not list it, and the standard-library image's key folds the
  semantic environment in.  Guard `tests/walk_order_drivers.rs` (`parse_str` and `parse_source`
  under the switch).  The F-Order cells through `loft debug` (`parse_str`) and a plain run answer
  alike in both orders.  The Rust test suite under the switch fails nothing the same binaries do
  not fail without it.  Its cold first run exposed a temp-file race of the image cache, fixed
  apart (`file_access::scratch_tag`).

### O6 — the default  ·  H  ·  ⚑ one commit, both front ends

The switch flips; `LOFT_WALK_ORDER=source` stays for bisecting until X.  Every row of
`index/order_twin.tsv` that changes is listed in the PR: a `value` row that turns `same` is a
defect closed, and any other change is read.

- **Compared against:** the suite and the corpus on both backends, `lil_check`'s image
  equality, the perf portal.
- **Red on its own:** the T3 cells lose `@EXPECT_FAIL`; `index/order_twin.tsv` reads zero
  `value` rows under both twins; the `Late` count is zero.
- **Before the flip:** the ratchet's twelve `value` and eight `refused` rows, read under the
  switch on their ten programs: six programs answer alike once the mention walk is on.  Two
  rows were the harness (a bytecode position unmasked; a claim above the first function is
  the file's own), and two were defects of both orders, fixed with a cell each: a default
  passing a parameter to a function declared below (#2938), a method above its record-variant
  enum (#2939), a method on a variant declared above its enum (#2940).  Under the switch the ten
  programs leave `lowering` rows only.
- **Files in a `use` cycle:** a cycle's units do not depend on the file the program entered
  through, and each equals its cut built alone (design.md § The group rule; the guard
  `tests/per_file_build.rs::the_files_of_a_use_cycle_lower_alike_from_either_entry`, the
  suite's `three-files-that-use-each-other-*` cells).  Two things made a cycle's lowering
  follow the entry: a signature the header sweep read before the type it returns was declared
  (settled at the sweep's end), and a walk that read ahead in its own file only, so a callee
  in the file the program entered through was read after its caller (design.md § The group
  rule).  A program file a library `use`s back is loaded twice (#2941).

---

## Arc X — what the order made idle

One commit each, in both front ends, each IDENTICAL over the corpus, each with the cell that
fails if it was still needed.

| Step | Goes | Its cell |
|---|---|---|
| X1 | `settle_returns`, `LOFT_PASS2_REPEAT` | `pass3_check.py` reads no differing end state before it goes: nothing is left for a repeat to settle outside a group, and inside one a repeat does not converge (design.md finding 3) |
| X2 | the four number tests and `pass2_bodies`, now arguments nobody passes | R1's assert, deleted with them |
| X3 | @PLN250's list: the untyped binds of pass 1, the declared-below part of `resolve_deferred_unknowns`, `claim_declared_type_names`, `pending_tuple_args` | @PLN250's P0 cells |
| X4 | the fields of `Parser` that T1 maps to "retired", one field per commit | `parser_state.py --check`: the count of crossing fields falls by one |
| X5 | `LOFT_WALK_ORDER` | the bisect docs name no switch that is gone |

Two things the README listed stay: the layout step (H3 names it) and the guard on parameter
counts between the walks, which is O2's alarm.

---

## Arc F — the facts found after the parser

### F0 — a program whose answer follows the visit order  ·  XS

`use_analysis::return_ownership`, `callee_param_writes` / `callee_written_params`,
`opt::non_sentinel` and `effect_confined` each walk the program with a cut of their own for
a cycle, and keep what the cut answered.  Read from the code, the answer for a member of a
cycle depends on which member was asked first.  Three programs tried here showed no change.

- **Compared against:** each walk run twice in one build, callers first and callees first,
  with a debug print of every row that differs.
- **Red on its own:** if no row differs over the corpus, F1–F4 are pure moves and say so; if
  one does, it is a cell first.

### F1–F4 — one walk per step onto the parser's groups  ·  S each

Each walk takes its order from the groups of O3 and its repetition from `fixpoint::solve`.

- **Compared against:** every row the old walk gives, over the corpus; a difference is a row
  here with the program that shows which answer is right.
- **Red on its own:** F0's print, kept as an assert that the two visit orders agree.

---

## Documentation

Beside the README's list, each with the step that changes it:

- `formal/dispatch.md` (`Disp-Key`, `Disp-Specific`), `formal/calls.md` (`F-Recv`), LOFT.md
  and the user docs on methods of a nullable receiver, `DIAGNOSTICS.md` (the refusal's code),
  CHANGELOG, the decision register — S1;
- `formal/types.md` (`N-Index`: the length-local clause goes), `formal/rewrites.md` § The
  length-local form (the fact is the C writer's own), LOFT.md on indexing, `WARNING_FIXES.md`,
  CHANGELOG — S2;
- `formal/dispatch.md` (`Disp-Specific`, `D-Rank`; `Disp-Ambiguous` becomes the refusal of
  a crossing at its declaration), `formal/interfaces.md` (`G-Select`), INTERFACES.md and
  LOFT.md on overloads, `DIAGNOSTICS.md` — S4;
- `formal/dispatch.md` (`Disp-Applicable`: its list of implicit conversions),
  `LOFT_OPERATORS.md` § Type-conversion rules (the pairs, and that a mode depends on the
  types alone), CHANGELOG — S5;
- `formal/types.md` (`⤳` gains `character ⤳ Integer[0, 0x10FFFF]`), `LOFT_OPERATORS.md`
  (the `character → integer` row: implicit) — S6;
- `formal/ownership.md` (`O-Borrow-Final`: "declared below" becomes "in the reader's group"),
  `formal/calls.md` (`F-Order`: the body-order case, held) — O6;
- `TESTING.md` (the order twin and its ratchet), `DEBUG_TRACE.md` (`LOFT_TRACE_ROWS`,
  `LOFT_WALK_ORDER` while it exists) — T2, R2, O2;
- `COMPILER_PARSER.md` § Two-pass design, § How a forward reference actually resolves, § The
  H5 two-pass contract; `COMPILER.md` § Pipeline overview — O6, and again after X.
