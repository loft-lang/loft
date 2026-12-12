<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 — the value or the place: one rule under eight rulings

**Status: ruled in twelve points (owner, 2026-12-10); nothing here is built, and the
steps to build it are in [value-or-place-build.md](value-or-place-build.md).**  Measured
on `tuxedo-loft2`: the six programs at `8328a3f2`, every later cell at `a3d38b08`.  The
rulings are not yet numbered decisions ([§ Still open](#still-open) holds each with its
cells), two gaps have to close before the rule can be built
([§ What must be built first](#what-must-be-built-first)), and thirteen findings are for the
builder stream ([§ Found on the way](#found-on-the-way)).  The interpreter and `--native`
agree on every measured answer below but `f09`, which answers on neither.

- [Why this doc](#why-this-doc)
- [The rule](#the-rule)
- [Six programs](#six-programs)
- [What exists](#what-exists)
- [Measured by the compiler](#measured-by-the-compiler)
- [The eight rulings against the rule](#the-eight-rulings-against-the-rule)
- [What the rule changes](#what-the-rule-changes)
- [What must be built first](#what-must-be-built-first)
- [Still open](#still-open)
- [Crossings the rules already settle](#crossings-the-rules-already-settle)
- [The other uses of the link](#the-other-uses-of-the-link)
- [What `&` expresses](#what--expresses)
- [What other languages do](#what-other-languages-do)
- [Found on the way](#found-on-the-way)
- [Measured and assumed](#measured-and-assumed)

## Why this doc

The passes of this plan put one or two questions to the owner each, and
[outlook.md](outlook.md) reads that as a definition that converges.  Eight of those rulings
are about one subject — when a name is its own value and when it stands for a place that
lives elsewhere — and each answers it for one more form: a bind, a loop variable, a
parameter, a whole write, a value struct, an operator's operand, a capture.  The formal
text has those eight sentences and not the one they follow from.

This doc writes that one rule, checks the eight against it, and shows with programs a
programmer writes what it changes.  Its cells and its census are in
[probes/value-or-place/](probes/value-or-place/).

## The rule

The owner, 2026-12-10, in three steps:

- *"Cutting or staying should not be something that should be done as a by effect.  I am
  inclined here to make cutting an error."*
- *"A variable has a type, we disallow changing that type during a function, being a
  parameter is part of that type.  So cutting it into a normal variable is a type change
  we disallow."*
- *"I think we should also disallow `fn foo(n: integer) { n = 3 }` … but we still allow
  `n += 1`; because of the same rule."*

Written out:

> **A variable's type is its value type and how it is bound, and neither changes during a
> function.**  A name is bound in one of four ways:
>
> | Bound as | Which names | The name stands for |
> |---|---|---|
> | its own value | a local; a parameter, loop variable or pattern capture of a value type (a scalar, text, a tuple, a value struct) | a value it holds |
> | shared | a parameter, loop variable or pattern capture of a record type (a struct, an enum with fields, a vector, a keyed collection) | the place it was handed |
> | a link, `&` | a `&` parameter, a local `r = &place` | the place it names |
> | `const` | a `const` parameter | what it was handed, read only |
>
> **A parameter is never the target of `=`** unless it is a link.  A compound form `⊕=`
> updates the value the name stands for.

`(binding.md)` already calls `&τ` *"the type of a variable that is a live link"*, and a
variable's type cannot change today (`a = 1; a = "text"` is refused: *"Variable 'a' cannot
change type from integer to text; use a new variable name"*).  The rule adds the shared
binding to what that sentence covers.

How a name is bound belongs to the VARIABLE and not to its value: an operator, a method
and an assignment see the value type.  (`route += more` on a `&Path` is refused today with
*"No matching operator '+=' on '&Path' and 'Path'"*, P5-G3: the link was read as part of
the operand's type.)

What a write is, by the binding, on a parameter:

| The write | its own value (`n: integer`) | shared (`walls: vector<…>`, `p: Part`) | link (`a: &T`) | `const` |
|---|---|---|---|---|
| a field, an element | — | writes the caller's | writes the caller's | refused |
| `x ⊕= y` | updates the callee's copy | updates the caller's | updates the caller's | refused |
| `x = y` | **refused** | **refused** | replaces the caller's | refused |

So `x = y` on a parameter has one meaning — replace what the caller holds — and compiles
only where the signature says `&`.  The permissions grow along `const` → plain → `&`, and
`(F-ParamRebind)`'s last sentence stays true: *"replace is the one thing `&` adds"*.

Changing a signature is then loud or neutral in both directions: adding `&` to a plain
parameter makes no existing statement mean something else (an assignment was an error
before), and removing it turns every assignment into a compile error.  Today both
directions change what `x = y` does and say nothing.

## Six programs

Each is a cell in [probes/value-or-place/](probes/value-or-place/); its `// TODAY:` line is
what both backends print.  *Under the rule* is computed by hand; where the cure compiles
today it was run, and its answer is the one given.

### 1. A turn loop — `e01_turn_loop.loft`

```loft
for u in units {
  if u.hp == 0 { u = respawn(u); }
  u.turns += 1;
}
```

Three units, the second dead.  **Today `1 0 1`**: the counter of the replaced unit went to
the loop variable's own record and is gone, and nothing is said.  **Under the rule** the
assignment is refused; `units[u#index] = respawn(u)` is the spelling, and it answers
`1 1 1` (run).

### 2. A set kept in a parameter — `e02_set_in_a_parameter.loft`

```loft
fn note(set: vector<integer>, adds: vector<integer>, drop_at: integer, gone: integer) {
  for a in adds {
    if a#index == drop_at { set = [for y in set if y != gone { y }]; }
    set += [a];
  }
}
```

Add 1, add 2, remove 1, add 3.  **Today the caller holds `[1,2]`**: every add up to the
first removal, and nothing after it.  This is the shape of
`selfhost/src/el_ex_assign.loft::fresh_through`, whose Rust original
(`src/parser/control.rs::fresh_on_every_path`) takes `&mut Vec<u16>` and calls `retain`.
**Under the rule** the assignment is refused; with `set: &vector<integer>` the caller
holds `[2,3]`, the Rust answer (run).  The port would not have compiled as written.

### 3. An operator or a function — `e03_operator_or_function.loft`

```loft
a = p + nudge(p);            // an operator
b = add(p, nudge(p));        // a function
c = add_const(p, nudge(p));  // a function whose parameters are `const`
changed = p != moved(p);     // the use case of C24-R1
```

`nudge` moves `p` in place and answers the correction.  **Today `901 901 901 false`**: all
four read the position after the nudge.  With C24-R1 built the first and the last read the
contents (`1`, `true`) and the two functions do not.  The rule's fourth binding is where
that is settled: [§ Still open](#still-open), point 5.

### 4. Helpers over a list — `e04_list_helpers.loft`

The caller starts with `[1]`; `other` is `[4,4,4,4]`.  Each helper ends with
`walls += [8]`, to show what the name stands for afterwards.

| The helper's body | `walls` in the helper | The caller's list, today | Under the rule |
|---|---|---|---|
| `walls += [7]` | `[1,7]` | `[1,7]` | the same |
| `walls = []`, then `+= [8]` | `[8]` | `[1]` | refused |
| `walls = other`, then `+= [8]` | `[4,4,4,4,8]` | `[1]` | refused |
| `walls = walls + [7]`, then `+= [8]` | `[1,7,8]` | **`[1,7,8]`** | refused; `walls += [7]` |
| `walls = other + [7]`, then `+= [8]` | `[4,4,4,4,7,8]` | **`[4,4,4,4,7,8]`** | refused; a `&` parameter |

Today an assignment to a vector parameter writes the caller's vector when its right side
is a `+` whose left operand is a vector, and cuts the name loose otherwise (`[7] + walls`
cuts).  On the two lines that write, the compiler says *"a parameter's assignment stays in
this function"*.  Under the rule there is no line to tell apart: `=` is refused and `+=`
appends.

### 5. A program's own collection — `e05_own_collection.loft`

```loft
fn extend_vector(route: vector<integer>, more: vector<integer>) { route += more; }
fn extend_path(route: Path, more: Path) { route += more; }   // Path defines `operator plus`
```

**Today `vector 2 | path 1`**: `(Op-Compound)` makes the second `route = route + more`, a
whole write, and the caller's path keeps its length.  **Under the rule** `⊕=` updates the
value the name stands for, so the caller's path grows as its vector does: `vector 2 |
path 2`.  Ruled so: point 1 of [§ Still open](#still-open).

### 6. A parameter as a working value — `e06_working_value.loft`

```loft
fn rotor(p: Part) -> Part { p = limb(p, 1); limb(p, 2) }
```

The shape of `dryopea/src/catalogue.loft::cat_rotor`.  **Today `caller 1 | answer 2`**: the
caller's part gained the first limb, written through the parameter before it was cut
loose, and not the second.  **Under the rule** the assignment is refused; `q = limb(p, 1);
limb(q, 2)` gives the same two answers (run) and says which record each limb goes to.

## What exists

`probes/value-or-place/param_census.py` lists every write to the bare name of a plain
parameter in 7,042 `.loft` files — this repository, the libraries, dryopea, moros,
crawler, hexbody, routing, lavition.

**The counts are upper bounds.**  The script is a reading aid and no parser: it matches a
function's braces after blanking comments, strings and character literals, and still loses
a function's end in some files, so a local of a later function is counted as a parameter
of an earlier one; a name captured by a lambda and a shadowing local are counted too.  A
row was trusted only where its sites were opened.

| The write | Hits | What was opened |
|---|---|---|
| `p += …` on a vector, a hash, a sorted, an index | 601 | not opened one by one; the idiom is the helper that fills a collection it was handed |
| `p += …` on a record | 8 | all a `File` written with the stdlib's own `+=` |
| `p = …` on a vector, a hash | 29 | tests and probes of the rebind rule, miscounted locals, and two real ones: `ir_stream.loft::fuse_list` and `el_ex_assign.loft::fresh_through` (program 2) |
| `p = …` on a record | 39 | tests and probes of the rebind rule, and one real one: `dryopea/src/catalogue.loft::cat_rotor` (program 6) |
| `p = …` or `p ⊕= …` on a scalar or a text (`--value`) | 31 | tests of the rule and lambdas writing a captured name; every hit opened outside a test is a local, so no real site is confirmed |

`const` is written on 2,503 parameters of roughly 22,000 functions in the libraries and the
consumers (a `grep` count).  P4's census of loop variables (6,106 files) found seven whole
writes, each to a scalar or a text, five of them tests.

So: appending through a parameter is common, assigning to one is rare outside the tests of
`(F-ParamRebind)`, and of the three real assignments one is a defect.  The compiler's own
count, below, replaces these rows where they differ.

## Measured by the compiler

The counts above are a script's.  These are the compiler's: `tuxedo-loft2` at `a3d38b08`
with two count lines added (`probes/value-or-place/vp_census.patch`, on with
`LOFT_VP_CENSUS=1`) — one where an assignment is lowered, for every `=` and `⊕=` whose
target is a bare declared parameter, loop variable or capture; one in
`ensure_rebind_witness`, tagged with its caller.  Each was first shown to fire on the cells
of this doc (`e01`, `e04`, `e05`, `e06`, `b01`, `b10`, `r02`, `l13`).  Run with `--check`
over 8,621 single programs (the suite, this repository's tests and doc programs) and 106
packages by their entry file (`census_run.sh`, `census_pkg.sh`).

**What was compiled.**  89 of the 106 packages; of the single programs 7,412; the rest
stop on an error, which a cell may expect.  **Not compiled, so not counted:** `dryopea`, `crawler`,
`loft-libs-graphics/graphics`, `selfhost/crt` and four of `dryopea`'s repro packages stop
on an error with this build and these library versions (`tile-world-game` stops after its
count lines); eight directories with a `loft.toml` have no entry file; and a source no
entry file reaches is not read.

| In packages (real code) | Sites | Where |
|---|---|---|
| `=` on a record or vector parameter | 24 | all in the self-host's own sources, 14 functions: `vector_return` (6, its `code`), `concat_operand` (3), `finalize_place_return` (2), `free_vars` (2), `scan_set` (2), `keyed_for`, `keyed_literal`, `keyed_slice`, `link_argument`, `wrap_slot_place_call`, `rewrite`, `walker_call`, `fuse_list`, `fresh_through` |
| `=` on a scalar parameter | 11 | the self-host: `assignment_inner`, `followed_removal_node` (2); `tile-world-game`: `drift` (2), `one_hand` (5), `push_on_ground` |
| `=` on a capture | 5 | the self-host: three scalar, two text (`type_of`) |
| `=` on a loop variable | 1 | the self-host: `literal`, a scalar `k`; no `⊕=` on one |
| `⊕=` on a collection parameter | 345 | 341 vector appends, 3 hash, 1 sorted: the helper that fills what it was handed |
| `⊕=` on a record parameter through a program's operator | 0 | point 1 changes the answer of no program compiled here |
| `⊕=` on a scalar parameter | 1 | `tile-world-game` |
| a `&` parameter written, by `=` or `⊕=` | 306 parameters | 181 scalars (167 assigned), 44 texts, 81 collections of which 74 are only appended to; no `&` record is assigned or compound-written by its bare name |

So the script's *"three real assignments"* was low by an order: 41 statements in 23
functions, 33 of them in the self-hosted compiler and 8, all scalars, in one consumer.
The self-host is read through its 26 entry files (`selfhost/front`, `lil`, `compare`,
`cover`, `bench`); five of the `bench` drivers stop on an error, so a source only they
reach is not counted.

| In tests, suite cells and doc programs | Programs |
|---|---|
| `=` on a parameter | 57 suite cells, 17 tests, 13 doc programs |
| `=` on a loop variable | 8 suite cells, 2 tests, 22 doc programs |
| `=` on a capture | 7 suite cells, 3 doc programs |
| `⊕=` on a loop variable | 1 suite cell, 3 tests, 5 doc programs |

**The other forms** (a `grep` over the fetched sources; tests and the suite apart):

| Form | Written |
|---|---|
| `-> const &T`, withdrawn | **8 functions in shipped code**: `loft-libs-core/cbor` (2, one the public `get`), `loft-libs-graphics/stage` (3: `node_ref`, `layer_ref`, `view_ref`), `loft-libs-plugins/pluginabi` (1), `dryopea` (2).  Each reads through a `const` parameter; `-> T` on such a function answers the same (`s15`: `1 2 \| 1`) |
| `-> &T` | 12 functions: `dryopea` 5, `loft-libs-graphics/stage` 3, `routing` 2, `crawler` 1, `moros` 1.  Each returns a part of a plain parameter, which the ruling keeps |
| a `reference<T>` field | 3, in `loft-libs-graphics/graphics` |
| a local link bind | `dryopea` 67, `loft-libs-graphics` 30, `loft-libs-world` 28, `moros` 10; not split into part and whole |

**A `&` the program would mean the same without** (point 12).  Today's advice is said of
33 parameters in this repository — 31 in four files of the self-host
(`el_walk_places`, `el_walk_replace`, `el_walk_position`, `el_diag`), 2 in
`loft_testkit`: the parts-only case.  The append-only case is at most the 74 collections
above (one handed on to a callee that replaces it is not unused).  So step 10b cleans
between 33 and 107 parameters here; in the libraries and consumers that compiled, 9 `&`
parameters are written at all.

**@PLN239's 316.**  Its inventory attributes 316 run-time deciders to *"a parameter's
rebind witness `__rbw_`"*.  `__rbw_<buf>` is the entry witness of a promoted RETURN
BUFFER (`Variables::entry_witness_name`, `(O-Buffer)`); a parameter's rebind witness is an
unnamed work reference (`ensure_rebind_witness`), which a count by name cannot see.  By
caller, over the same run: the compiler's own return and work buffers ask for that
witness at 2,698 sites in real code and 701 in tests; a written statement asks for it at
16 in real code (the record and vector assignments above) and 190 in tests.  So the row
counts return buffers, and what step 3 removes from @PLN239's reason R3 is those 16 and
their tests — to be re-attributed there.

### Every kind, by the census in the compiler (step 0)

Step 0 put the census in the compiler (`src/vp_census.rs` names each kind and the step it
serves) and ran it on `firewall02-pln239-variants` at `8e3e67c161` (2026-12-11) with
`probes/value-or-place/census_corpus.sh`: 7,814 single programs (the suite at
`loft-suite-pln241`, this repository's tests and doc programs; 6,058 compile) and 120
package entries, every tree on a copy.  The C23 steps moved the language ahead of the
libraries' `main`, so the libraries are read with their C23 branches merged
(`c23-test-marks`, `c23-file-position`, `c23-operator-drop-test-marks`) and the consumers at
their December branches (`dryopea` and `tile-world-game` at `loft-2026-12-tests-run`,
`crawler` at `loft-2026-12-upgrade`), which resolve their libraries as published.  96
entries compile.

| Kind (step) | Real code: sites |
|---|---|
| `=` on a parameter (3) | the self-host 25, `tile-world-game` 8, `dryopea` 1 — the first run's 41 statements, less the ones rewritten since |
| `=` on a capture, a loop variable (4) | the self-host 6 and 1 |
| a link made of a plain parameter (8) | the self-host 1 |
| a write through a disturbed view (6) | the self-host 3, each a local view; no loop variable |
| `-> const &T` (10) | `dryopea` 4, `loft-libs-graphics` 3, `loft-libs-core` 2 (`loft-libs-plugins` was not read) |
| a closure writing a captured parameter (9) | `lib/` 29, the self-host 11 — all appends and parts, which the body may write too; no `=` |
| a `&` re-pointed, a `&` stored in a `reference<T>` field (9, 10) | none |
| a `&` the program would mean the same without (10a, 10b) | parts only: the self-host 31, `lib/` 2; a collection never written whole: the self-host 120, `lib/` 32, 4 in the libraries |

The tests, the suite and the doc programs hold the rest: `=` on a parameter at 205 sites in
73 programs, on a loop variable 64 in 31, on a capture 10 in 6; a link made of a binder 138
in 64; a re-pointed `&` parameter 118 in 81; `-> const &T` 45 in 22; a closure's `=` on a
captured binder 31 in 12.  `census_count.py` prints the whole table from the run's output.

**Not read.**  Crawler's top-level tools stop on `Library 'region' not found` (they are run
with a `--lib` of crawler's own); the self-host's five `bench` drivers stop on a library they
do not declare (`cgen_names`, `ir`, `lex`), as on the first run; dryopea's `loft_repros` and
two of its `probe/` packages stop as the repros they are.  Two refusals are loft's, both on
`main` too (today's release refuses them alike): `loft-libs-graphics/graphics` stops on
`copy-of-droppable` at `mesh3d-0.1.6`'s `self.materials += [smat]`, a struct of a text and
floats — `mesh3d` alone compiles, and the same function in a program of its own answers; and
`selfhost/crt`'s own check stops because it defines `store_verify`, a standard-library name,
which as a dependency it may.

**The self-host's census** (`selfhost/src/vp_census.loft`, `el_vp_census.loft`) agrees with
Rust's on 88 of the probe cells' 97 lines, by kind, function, name and line; a written text
parameter and a tuple member are reported as Rust reports them.  The rest: the
`amp-same` kinds have no site in the self-host, which has neither `slow-reference-parameter`
nor the *"never modified"* refusal; `f07` is refused there before the census point (a lambda
writing a captured parameter of its function); and `disturbed-write` follows a difference in
the self-host's view walk, owed to @PLN91 — it copies no view out where Rust does (`b07`
answers `1 0 10` where Rust answers `0 0 10`, `d03` `11 1 10` for `0 1 10`) and copies one out
where Rust does not (`d01` runs where Rust refuses the append, `d04` answers `2 0 200` for
`2 11 211`).

## The eight rulings against the rule

| Ruling | Under the rule | Why |
|---|---|---|
| `(B-Copy)`, @C181 — a plain bind copies | derives | a local is bound as its own value |
| `(I-Item)` — a loop variable is a view | derives | a shared binding.  Its disturbance clause changes the binding at run time: [§ Still open](#still-open), point 3 |
| `(F-ParamHeap)` — a parameter shares the caller's store | derives | a shared binding |
| `(F-ParamRebind)`, P4-R1 — a whole write to a view rebinds | **withdrawn** | a rebind is the change of binding the rule refuses.  Its sentence *"replace is the one thing `&` adds"* stays |
| P5-R1 — a value struct is a value everywhere | derives | a value type; unbuilt |
| C24-R1 — an operator's operand is a value, a call keeps `(F-ParamHeap)` | an exception by form, unless a `const` parameter's argument is its contents at the call | [§ Still open](#still-open), point 5 |
| C20 — an operator's operands are `const` | consistent | it gives an operator's parameters the fourth binding |
| P17-R1 — a written capture is a link | consistent | decided once for the name, from the whole body |

`(Op-Compound)` — *"`a ⊕= b` is `a = a.m(b)`"* — is a ninth text on the subject, and the
rule replaces its wording: read as written it makes `n += 1` the refused assignment.

## What the rule changes

- **Rule texts.**  `(F-ParamRebind)` and P4-R1 are withdrawn for a parameter;
  `(Op-Compound)` is restated as an update of the value the name stands for; the shared
  binding is added beside `&τ` in binding.md and types.md.
- **Work built this week.**  P4-R1 is built on `tuxedo-loft2`, with a view matrix of 84
  cells that expects the rebind on a plain name; those cells expect a refusal instead.
  P5-D1's cure of 2026-12-10 (a compound write to a loop variable is built apart) cures a
  path the rule removes.
- **Defects that become unreachable** where a rebind of a record-typed name is refused:
  P5-D1; P4-D3, P4-D4 and P4-D5 of the view matrix; VP-D1 and VP-D3 below.
- **@PLN239.**  *"Did the callee rebind its parameter?"* is one of the questions its
  run-time deciders answer (reason R3), and its inventory counts 316 rebind witnesses
  (`__rbw_`).  Under the rule a plain parameter is never rebound.  How many of the 316 are
  record-typed is not measured.
- **Programs.**  The three real sites change by one line each.  The tests, suite cells and
  probes that pin `(F-ParamRebind)` become cells that expect the refusal.
- **The contract.**  A program that compiles today is refused, and a documented surface
  changes on purpose: `freeze:broken`, recorded where the change lands.
- **The warning.**  `never-read` fires today where a parameter is assigned before it is
  read.  The refusal is wider: it also covers a parameter read first and replaced
  afterwards, which is silent today.  Its message names both cures — a new name for a
  working value, `&` to replace what the caller holds.

## What must be built first

The refusal's message has to name a spelling that compiles.  Two do not, today:

| The spelling | Today |
|---|---|
| `walls = other + [w]` on `walls: &vector<integer>` | refused: *"cannot build a concatenation directly into the `&` vector parameter 'walls'; assign the concatenation to a local first"* (the local works) |
| `route += more` on `route: &Path`, `Path` with its own `operator plus` | refused: *"No matching operator '+=' on '&Path' and 'Path'"* (P5-G3) |

## Still open

Each is the owner's; the first two decide how far the rule reaches.

1. **Ruled (owner, 2026-12-10): a compound write to a shared record whose `+` the program
   defines updates the caller's** (program 5; a loop variable's `e += d`, `b11`).  The
   operator's answer is written into the place, as an append is: a program's own
   collection behaves as a vector does, and `for e in v { e += d; }` updates each element.
   The consequence the owner accepted: such a `+=` can replace the whole record through a
   plain name, so `&` adds *"may be the target of `=`"* and no longer *"may be replaced"*.
2. **Loop variables and pattern captures.**  **Ruled for a loop variable (owner,
   2026-12-10): P** — *"being a loop variable is also part of its type so cutting that
   would be a type change too."*  Read here as the parameter's rule on every type: `=` on
   a loop variable is refused, a scalar one included, as `n = 3` is on an integer
   parameter, and `x += 1` stays.  **Ruled the same day for a pattern capture:** it
   follows too.
   The three answers that were put, each run on both backends (`b01`–`b11`):

   | | `=` on a record-typed one | `=` on a scalar or text one | What the cells show |
   |---|---|---|---|
   | P — every binder name follows the parameter | refused | refused | the cures answer as today: a local for a working value (`b02`: `15 [1,2,3]`, as `b01`), the index for a vector's element (`b08`: `1 1 1 10`), the subject's field for a capture (`b09`: `18 18 x`) |
   | T — by type | refused | allowed | a scalar one is a value of its own and nothing is lost (`b01`, `b10`); a range's walk does not follow an assignment to its variable (`b03`: `[0,3,2,3,4,5]`) |
   | N — parameters only | rebinds, as P4-R1 | allowed | program 1 keeps `1 0 1` and its keyed twin `1 0 0` (`b06`); with point 1 ruled, `p += q` then writes the element and `p = p + q` leaves it |

   What the cells add:
   - **A keyed element is replaced inside its walk through a link, not by its key.**
     Writing it by its key (`c[k] = …`) disturbs the walk, the loop variable becomes a
     copy for every element, and no counter lands (`b07`: `0 0 10`, with `view-copied`
     and `lost-write`).  A link by the key written whole (`l = &c[u.name]; l = …`)
     replaces the element, keeps its key and disturbs nothing (`x05`: `1 1 10`; a sorted
     collection and a vector by index, `x06`).  This line first said no spelling exists;
     the link was not tried then.  The refusal's message names `v[e#index] = …` for a
     vector and the link for every kind.
   - **Text is a value on every binder but one.**  A text parameter, a text loop variable
     and a text capture of a struct's field are values of their own (`b04`); a text
     capture of an enum variant's payload is a view, and `+=` on it changes the subject
     (`b05`: `ay` against `a`).  LOFT_CONTROL.md states the view for every text capture.
     The rule's table lists text as a value type, so the table or that sentence gives way
     (VP-D4).
   - **Cost.**  P4's census of loop variables found no whole write to a record-typed one
     and seven to a scalar or a text, five of them tests; pattern captures are not counted.

   **Recommended: P.**  The owner refused `n = 3` on an integer parameter *"because of the
   same rule"*, and a scalar parameter is as much a value of its own as a scalar loop
   variable is; T would make the loop variable the exception to that sentence.  P is one
   sentence — *only a local or a link is the target of `=`* — it closes point 4, and it
   costs the two non-test sites of the seven.
3. **`(I-Item)`'s disturbance clause.**  **Ruled (owner, 2026-12-10): W** — a loop
   variable the body disturbs is bound read only, and a write through it is refused.
   Read here as covering the last row of the first table too: a write after the
   variable's own element was removed is refused on that path.  As written, the variable is a view until the
   collection is disturbed and a value of its own after: a write before lands, a write
   after does not.  That is a binding that changes in the body.  The build does something
   else, by the route (`d01`–`d12`, both backends):

   | The disturbance | Today |
   |---|---|
   | the walked vector grown by its own name | refused: *"Cannot add elements to 'v' while it is being iterated"* (`d01`) |
   | the same growth inside a call; a keyed element replaced by its key | accepted; the variable is a copy **for the whole body**, decided from the body and not at run time: no write lands, the one before the disturbance included, in an iteration that disturbs nothing included (`d02`: `0 0 0 500 4`, where the text gives `11 1 11 500 4`; `d03`).  `view-copied` and `lost-write` are said |
   | the same call, and the variable not used after it | the variable stays a view and every write lands (`d10`: `1 1 1 501 4`), as heap.md `(H-Materialise)` says: *"a view whose last use precedes the disturbance is unaffected"* |
   | the walked field given a whole new vector | accepted; the walk goes on over the old vector (`(I-Replace)`) and the variable is a copy for the whole body (`d12`), with `loop-source-written` and `view-copied` |
   | a key field written through the variable | refused: *"Cannot write to key field"* (`d11`) |
   | the walk removes its variable's own element (C14) | the variable stays a view; for the removed element the writes before land, the write after lands nowhere, at run time, and nothing is said (`d04`) |

   A body that only reads its variable while a call grows the collection is accepted
   without a word, and the walk visits the added element (`d05`: `[0,1,2,500]`).

   Three answers for the second row:

   | | A write through a disturbed loop variable | A body that only reads | Against the rule |
   |---|---|---|---|
   | W — the variable is bound read only | refused; `lost-write` becomes the error | as today | holds: the binding is decided once for the name, from the whole body, as P17-R1 decides a capture; no write is lost |
   | D — the disturbance is refused on every route | — | refused too (`d05`) | holds, and no binding is chosen by effect; the first row's refusal on every route the compiler sees |
   | E — the build as it is, stated as the exception | lands in the copy, with a warning | as today | holds only in the letter: the binding is fixed, and it is one the body chose without the author asking |

   The cures compile today and answer as computed by hand: a walk by index (`d06`) and
   collect-then-apply (`d07`), both `11 11 11 500 4`; for a keyed collection collect the
   replacements (`d08`) or write the fields (`d09`), both `1 1 10`.

   The rules say two things here.  `(H-Materialise)` puts the copy AT THE BIND, by
   whether the variable is used after a disturbance anywhere in the body — the build.
   `(I-Item)`'s *"a write made BEFORE the disturbance reaches the collection"* holds only
   where nothing uses the variable after it (`d10`); read for `d02` it promises `11 1 11`
   and is the changing binding the rule refuses.  Whatever is chosen, that sentence is
   restated (VP-D5).  The third row is a question of its own: after `v.remove(u#index)` the
   variable names no element, on that path only.

   **Recommended: W**, and for the last row of the first table the same refusal on the
   path after the removal.  D is the stricter reading of *"not as a by effect"* and costs the reading
   bodies, which are not counted.
4. **A generic body.**  In `fn f<T>(p: T) { p = … }` the parameter is refused under the
   rule whatever `T` is, and so is a loop variable over `vector<T>` under point 2's
   ruling: closed.
5. **Is a `const` binding a value?**  **Ruled (owner, 2026-12-10): V1** — the argument
   handed to a `const` parameter is its contents at the call; inside the body the name
   shares, as `(F-ParamHeap)` says.  Confirmed against V2 on meaning alone, the cost of
   a copy set aside: *"the programmer should always be aware of the fact that we return a
   record here that is stored elsewhere … semantics leans towards letting const be a
   limitation inside the function and not 'we get a copy of a small part of something
   else'."*  So `const` is a promise the function makes — it does not write through the
   name — and not a guarantee it is given.  Kept (owner) with its first half on
   `(E-Left)`: an argument is evaluated before a later one runs.  A `const` name cannot be written through (the
   write, and handing it to a parameter that is not `const`, are refused), so what tells
   *shares* from *holds the contents it was handed* is a write by another route.  There
   are two kinds of route, and the cells keep them apart (`c01`–`c07`, both backends):

   | The other route | The program | Today |
   |---|---|---|
   | a later ARGUMENT of the same call writes the place, before the body runs | `add_const(p, nudge(p))`, program 3 | `901`: the position after the nudge |
   | the BODY writes it through a sibling parameter | `both(p, p)`, `both(a: const Pos, b: Pos) { b.x = 9; a.x }` (`c01`); a part and its holder (`c02`) | `9`, as `(F-ParamHeap)` says: *"even when the other parameter is declared `const`"* |
   | the same, where the call cannot see that the two are one record | `outer(m, n) { both(m, n) }`, called `outer(p, p)` (`c03`) | `9` |

   A text argument is its value at the call on both routes already (`(F-ParamText)`;
   `c05`: `ar`).  Three answers:

   | | A later argument writes it | The body writes it through a sibling | What it takes |
   |---|---|---|---|
   | S — it shares, as written | `901` | `9` | nothing; C24-R1 stays an exception by form: an operator differs from a function of its signature |
   | V1 — the ARGUMENT is its contents at the call | `1`, what a bind in front gives today (`c06`: `1 true`) | `9` | C24-R1's copy at every `const` parameter and not only at an operator's: where a later argument can write the place, decided at compile time.  An operator's operands are `const` (C20), so C24-R1 follows and an operator means what a function of its signature means |
   | V2 — the BINDING holds its contents for the whole call | `1` | `1`, what a bind in front gives today (`c04`: `1 9 \| 1 9`) | a copy wherever a writable sibling may reach the same store.  `c03` shows the call cannot always see that, so the copy is taken on a type test, or a call the compiler can see through is refused and `c03` stays `9` |

   The first version of this point said program 3 was the only program that tells the two
   apart, and recommended *"a value"* at the cost of V1.  `c01`–`c03` are others: V1 does
   not make a `const` binding a value, it makes the ARGUMENT one — a sentence of
   `(E-Left)` about a call's arguments, and no change to the rule's table, where a `const`
   name stays *what it was handed, read only*.  An operator's body has no sibling that can
   write (both operands are `const`), so for an operator V1 and V2 answer the same.

   **Recommended: V1**, ruled before C24-R1 is built: it removes the one thing that would
   stand apart from every other language and changes nothing inside a body.  V2 is the
   only one under which `const` means *does not change while I hold it*; its copies are
   not counted, and `c03` says a static refusal cannot give it.

   Beside the question: a `const` parameter is assignable today (`c07`: `7 1`), which the
   rule refuses as it does for a plain one.  And a parameter has one `const`, before the
   type; a field has two (LOFT.md § const axes: before the name freezes the slot, before
   the type the contents).  Under the rule a plain parameter is a field's `const v: T`,
   a `const` one its `const v: const T`, and `&` its `v: T`: the binding the rule adds to
   a variable's type is the axis a field already has.

6. **A text on a capture: a value, or a view?**  **Ruled (owner, 2026-12-10): TV** — a
   text is a value on every binder.  The rule's table lists text as a value
   type.  LOFT_CONTROL.md § match says a text capture is a view of the subject, as a
   vector capture is.  The build does neither (`b04`, `b05`, `t01`–`t03`, both backends):

   | A text, bound as | A write through the name | The place written by its own path, the name read after |
   |---|---|---|
   | a parameter | the callee's own (`b04`) | the text as handed (`(F-ParamText)`, `c05`) |
   | a loop variable over `vector<text>` | its own (`b04`) | — |
   | a capture of a struct's field | its own: the subject keeps `a` (`b05`) | the text as captured: `a` after the subject became `ay` (`t01`) |
   | a capture of an enum variant's payload | **reaches the subject**: `ay` (`b05`; nested, by the innermost holder, `t02`) | the text as captured: `a` after the subject became `ay` (`t01`) |

   So the enum variant's capture is written through and not read through: no reading of
   *view* or of *value* gives that pair.  Two answers:

   | | The one row that changes | The texts |
   |---|---|---|
   | TV — a text is a value on every binder | the enum variant's write stays in the arm: `ay` becomes `a`, and nothing says so unless a lint is added | the rule's table as written; LOFT_CONTROL.md's sentence goes |
   | TW — a text capture is a view | three cells change: the struct's write reaches the subject, and both reads after a write give `ay` | the table gains an exception: a text is a value on a parameter and a loop variable, a view on a capture |

   The spellings that write the subject's text compile today and answer as computed by
   hand: its own path inside the arm (`e.items += "y"`, `t01`), a `&text` parameter and a
   `&` bind of the field (`t03`: `a!`).

   **Recommended: TV.**  Seven of the eight cells already say value, a text is a value on
   the two other binders, and under the rulings above `s += "!"` on a capture then means
   what `n += 1` does.  What it costs is a change no diagnostic announces; the programs
   that write an enum variant's text through its capture are not counted.

7. **Point 1's compound write on a record whose type has key fields.**  **Ruled (owner,
   2026-12-10): KK** — the place keeps its key fields.  Point 1 writes
   the operator's answer into the place a shared name stands for.  The answer is a whole
   record, key fields included, and the place may be an element of a keyed collection
   — which a callee cannot know of its parameter.  What the rules and the build say of a
   whole write to such a place (`k01`–`k07`, both backends):

   | The write | Today | The rule |
   |---|---|---|
   | a key field, by any route — a parameter, the element's path, a local in no collection | refused: *"Cannot write to key field Unit.name"* (`k01`) | `(Col-Key)`: read only for the whole type once a collection keys on it |
   | `w.units["a"] = Unit { name: "z", hp: 2 }` | the place keeps `a` and takes `hp 2` (`k02`) | `(Col-Assign)`: the subscript names the key; the record's own key fields *"do not choose the place"* |
   | the same through a link, `l = &w.units["a"]; l = …` | the same (`k03`; a sorted collection, `k04`) | `(Col-Assign)`: *"its key fields stay"* |
   | that link handed to a callee that writes its `&` parameter whole | refused at the call (`k05`) | @C186: the callee *"cannot know its place is keyed"* |
   | `w.units["a"] += r`, the program's `plus` answering another key | the element is found under neither key afterwards, and nothing is said (`k06`); a local takes the answer, `az 3` | none: `(Col-Assign)` promises the place reads what was written (VP-D7) |

   Three answers for a compound write through a shared name, where the type has key
   fields:

   | | `u += o` on a keyed element, `plus` answering key `az` and `hp 3` | What it takes |
   |---|---|---|
   | KK — the place keeps its key fields | `a 3` | `(Col-Assign)`'s sentence for a link, read for every shared name.  Decided by the type, as `(Col-Key)` is, so the callee need not know its place.  A local's `u += o` gives `az 3`: the statement differs by the binding in one more field |
   | KR — refused where the type has key fields | refused; the fields are written one by one (`k07`: `a 3 \| a 5`) | one refusal on the type test of `k01`.  A `plus` that keeps its left operand's key, the usual one, is refused with it |
   | KC — the argument is refused at the call | refused where the callee compound-writes its parameter | @C186 widened to a plain parameter: a refusal the callee's BODY decides and its signature does not show |

   **Recommended: KK.**  It is the answer the owner gave for `=` on a keyed place
   (2026-09-28, loft#1716), it needs no knowledge the callee lacks, and it leaves the
   usual operator working.  What it gives up is said in its row.

8. **A whole write that reaches a binder name by another route.**  **Ruled (owner,
   2026-12-10): LF** — *"we have a slightly different meaning on & than most languages.
   This is not a pointer, it is the syntax that allows to override the original
   parameter."*  So a name that may not be overridden is not the source of a `&`; read
   here as covering a link receiver too (`l14`).  The rule refuses
   `p = …` on a parameter, a loop variable and a capture.  Three routes reach the same
   name without that statement: a link bound to it (`l = &p; l = …`), a `&` parameter it
   is handed to (`set(p)`), and a closure that captures it.  Today (`l01`–`l08`, both
   backends):

   | The route | a record parameter | a scalar parameter | a record loop variable |
   |---|---|---|---|
   | a link bound to the name, written whole | cut from the caller's: `9 1` (`l01`) | its own value changes: `3 1` (`l02`) | the vector keeps its elements: `1 2` (`l03`) |
   | the name handed to a `&` parameter that writes it whole | cut: `9 1` (`l06`) | `3 1` (`l07`) | **the element is replaced**: `9 9` (`l08`) |
   | a closure that assigns the captured name | refused: *"the replacement would reach the caller, where a rebind of a parameter is local to this function"* (`l04`) | `3 1` (`l05`) | — |

   So the cut the rule refuses is reachable by two routes, the loop variable answers two
   ways by the route, and the one refusal that exists gives as its reason the rebind the
   rule withdraws.  Two answers:

   | | `l01`, `l06` | `l02`, `l05`, `l07` | `l03`, `l08` | What it means |
   |---|---|---|---|---|
   | LR — refused by every route | refused | refused | refused | the rule's sentence is about the NAME and not about one statement: a link to a binder name is not written whole and is not handed to a `&` parameter, and a closure does not assign one.  `l04` stays, with a new reason |
   | LP — the route writes what the name stands for | `9 9`: the caller's record is replaced | `3 1`, as today | `9 9` both | `(B-Ref-Write)` as written, with the rule's table: a link to a shared name links the place.  A function replaces its caller's record with no `&` in its signature, and `n = 3` is one `&` away |

   **LF — the link itself is refused** (the owner's question, 2026-12-10: *"a & indicates
   that we override the origin directly.  Should we forbid the & on there directly?"*).
   A parameter, a loop variable or a capture that is not itself a link is not the source
   of a `&`: not of a bind (`l = &p`), not as the argument of a `&` parameter (`set(p)`),
   not as the receiver of a method whose `self` is a link (`p.reset()`, which cuts today
   with no `&` written at the call: `l14`, `9 1`).  Against LR:

   | | LR | LF |
   |---|---|---|
   | decided from | whether the link is written whole, so for a call from the callee's BODY, as @C186 is | the line itself and the callee's signature |
   | `l = &p` that is only read or written by field | allowed | refused; it says nothing `p` does not |
   | `inc(n)` with `inc(q: &integer) { q += 1; }` on a scalar parameter | open: is that a whole write? | refused; a local is the working value (`l11`) |
   | what stays | — | a link to a PART of the name (`l = &p.inner`, `l12`: `9 9 \| 9 9`) and a `&` parameter handed on or linked (`l13`: `9 9 \| 9 9`) |

   The cures compile today and answer as computed by hand: the forwarding
   function says `&` itself (`l09`: `9 9`), the element is linked by its place
   (`l10`: `9 9`), a local is the working value (`l11`: `3 1 \| 9 1`).

   **Recommended: LF.**  Point 1 already lets `⊕=` replace a record through a plain name;
   LP would add `=` by one more token and leave the refusal of `p = …` a matter of
   spelling.  LR and LF both keep what a signature without `&` promises — no `=` reaches
   the caller's record — and LF does it without reading a callee's body, in one sentence:
   *a link is made of a local, of a part, or of a link.*  How many calls hand a plain
   parameter or a loop variable to a `&` parameter is not counted.  Not crossed: a pattern capture on the three routes, a capture in a
   closure of a loop variable, and a link to a PART of a binder name (`l = &p.inner`),
   which names a place of the caller's and is not this question.

9. **A closure that writes a parameter, a loop variable or a capture it captures.**
   **Ruled (owner, 2026-12-10): CM** — the closure may write what the body may.
   P17-R1 rules that a written capture is a link, the `&` inferred.  Point 8 rules that
   such a name is not the source of a `&`.  The two meet where a closure writes a
   captured binder name, which the function's own body may write with `⊕=` and by field
   and not with `=`.  Today (`l04`, `l05`, `f01`–`f09`, both backends):

   | The closure's write | a scalar parameter | a record parameter | a record loop variable | a `&` parameter |
   |---|---|---|---|---|
   | `=` | its own value: `3 1` (`l05`) | refused (`l04`) | **the element is replaced**: `9 9` (`f05`) | a record: the caller's is replaced, `9 9` (`f06`) |
   | `⊕=` | its own value counts: `3 1` (`f01`) | the caller's: a vector `3 [1,7,7]` (`f03`), the program's operator `11 11` (`f04`) | — | a scalar: refused, *"a closure captures a scalar BY VALUE"* (`f07`) |
   | a field | — | the caller's: `3 3` (`f02`) | the element: `11 12` (`f05`) | — |

   A closure that writes a SCALAR loop variable answers on neither backend (`f09`, VP-D9).

   `=` is refused by the rulings on either reading: the name may not be assigned, by any
   route.  What is open is `⊕=` on a name that is its own value — the counter of `f01`:

   | | `c = fn() { n += 1; }` on a scalar parameter | What it means |
   |---|---|---|
   | CM — the closure may write what the body may | `3 1`, as today | point 8 is about the `&` a programmer WRITES: it would give the name a power it has not.  The inferred link gives none — through it the closure does what the body does, and one table reads for both |
   | CL — point 8 reaches the inferred link | refused; the closure counts in a local (`f08`: `3 1`) | no link to a binder name exists, written or inferred.  `n += 1` is then allowed in the body and refused one brace deeper |

   A shared record needs no link on either reading: a closure that only reads a record
   holds what an argument holds, and a field write, an append and point 1's compound
   write update the caller's (`f02`–`f04`).

   **Recommended: CM.**  The reason given for point 8 is the power to override, and the
   inferred link carries none.  Beside the question, for the build: a captured `&`
   scalar is refused with a reason P17-R1 withdrew (`f07`), and the closure's `=` on a
   record loop variable goes with the ruling of point 2 (`f05`).

10. **Should a loop variable have a link form?**  **Ruled (owner, 2026-12-10): FN** —
   no link form.  A parameter is written three ways —
   plain, `&`, `const` — and the `&` one is *the syntax that allows to override the
   original*.  A loop variable has the plain form only (`x01`: `for &x in v` and
   `for x: &integer in v` are refused), and under point 2 its `=` is refused.  What
   overrides an element inside a walk today (`x02`–`x06`, both backends):

   | The element | The spelling | Answer |
   |---|---|---|
   | a scalar or a text of a vector | `v[x#index] = x * 2`; `l = &v[x#index]; l = …`; a walk by index | `[2,4,6]` each (`x03`); a text `["a!","b!"]` (`x04`) |
   | a record of a vector | `v[u#index] = …` (`b08`); `l = &v[u#index]; l = …` (`x06`) | `1 1 1 10`; `1 1 10` |
   | a record of a hash or a sorted | `l = &c[u.name]; l = …` (`x05`, `x06`) | `1 1 10`; by the key itself the walk is disturbed (`b07`) |
   | — | `x *= 2` on a scalar loop variable | the vector keeps `[1,2,3]` (`x02`); `never-read` is said only where nothing reads `x` after |

   Two answers:

   | | `for &u in units { if u.hp == 0 { u = respawn(u); } u.turns += 1; }` | What it takes |
   |---|---|---|
   | FN — no link form | refused; the element is linked or indexed in the body, as above | nothing new.  The refusal of point 2 names two spellings, both run |
   | FL — `for &x in c` | the element is replaced and the counter lands: what `x05` and `x06` answer with the link written in the body | a new form with the rules a link in a walk already has (`(B-Ref-Reshape)`, `(Col-Assign)` for a key); `x *= 2` on a `&` scalar then writes the element |

   **Recommended: FN.**  No program in P4's census writes a record loop variable whole,
   so the form would serve the cells of this doc; every case has a spelling that runs;
   and a second kind of loop variable is a complexity the owner has not asked for.  FL
   is the answer if the parameter's three forms are to hold for every binder name.

11. **A link to a WHOLE local, `b = &a`.**  **Ruled (owner, 2026-12-10): WK** — it
   stays.  Point 8's sentence admits it: *a link is
   made of a local, of a part, or of a link.*  The owner accepts its re-point (*"first we
   overrode 'a' and now 'b' is valid"*), and asked that a place of the callee's frame
   never be returned.  What is left is whether the form itself stays.  It is written five
   times in `lib/` and `selfhost/`, all in test programs.

   | | `l = &a; if second { l = &b; } l = Pos { x: 9 }; l.x += 3;` | What it takes |
   |---|---|---|
   | WK — it stays | `1 12 \| 12 2` (`w01`): the target is chosen once and written twice | nothing; the re-point the owner accepts needs two things to point at, and a local is one |
   | WR — a link is made of a part or of a link only | refused; each target is written out in its branch (`w02`: `1 12 \| 12 2`) | one refusal.  `l = &a` over a `&` parameter stays (`s14`), so the choosing link survives for the callers' values and not for the function's own |

   **Recommended: WK.**  A local is the one name its function may always override, so a
   link to it gives no power the function lacks; and without it the re-point has only
   parts and `&` parameters to move between.

12. **A `&` that replaces nothing: a permission, or a claim?**  **Ruled (owner,
   2026-12-10): a permission, and one diagnostic in place of the refusal.**  The refusal
   dates from when `&` was written before a type to ask for a link in place of a copy;
   *"if without the & it would function the same that is the same case.  But perhaps we
   can make everything a warning now.  Because it is more an aid for the programmer (be
   aware that you are allowing things here that you probably do not want)."*  So the test
   is one — would the program mean the same without the `&`? — and it is said of `a01`,
   `a02` and `a03` alike, in words of meaning.  An implementation of an interface method
   whose receiver is `&Self` does not pass that test (`a06`: without the `&` it does not
   satisfy the interface), so nothing is said of `a05` and it compiles.  Its tier is
   **`warning`** (owner: *"still strict for libraries, I do not like the semantic problems
   here in our code"*): a plain run prints it and runs, and a library's checks and this
   repository's own, which run with `LOFT_DENY_WARNINGS=1`, fail on it.  DIAGNOSTICS.md
   keeps `warning` for what can give a wrong result; the reading here is that a signature
   is what a library promises its callers, and a `&` nothing uses is a wrong promise.
   The owner's ground: *"I want to have warnings that can push libraries in the correct
   direction.  When I would read that library's code it would set me on the wrong
   foot."*  So the tier's test has a second half: a diagnostic also gates where the code
   tells its READER something the program does not mean.  `&` is *the syntax that
   allows to override the original*.  What a signature with `&` says of a body that never
   does (`a01`–`a06`, both backends):

   | The body | Today |
   |---|---|
   | only reads the `&` parameter | refused: *"has & but is never modified; remove the &"* (`a01`) |
   | writes its parts, never the whole | accepted, with the advice `slow-reference-parameter` (`a02`) |
   | only appends to a `&` vector | accepted, nothing said (`a03`), though the append reaches the caller without `&` |
   | replaces it on one path | accepted (`a04`: `1 9`) |
   | implements an interface whose receiver is `&Self`, and only reads | refused as `a01` is (`a05`); without the `&` it is refused as not satisfying the interface (`a06`).  **A type whose method replaces nothing cannot implement that interface** |

   Two answers:

   | | `a01` | `a02`, `a03` | `a05` | What `&` says |
   |---|---|---|---|---|
   | UP — a permission | accepted | accepted | accepted | *this function may replace the original*: a statement of the SIGNATURE, to its callers.  A body that uses none of it is told so as advice, in those words |
   | UC — a claim | refused | refused | refused, unless an implementation is excepted | *this function replaces the original*: the body decides whether the signature is legal, and an interface needs an exception from it |

   **Recommended: UP.**  The rule is the signature's and the body is checked against it,
   not the other way round; UC is a signature read off the body, and `a05` with `a06`
   shows where that ends.  Under UP the three tiers of today become one advice, said
   wherever no path replaces — `a03` included — and the refusal of `a01` goes.

13. **VP-Q1 — point 1's compound write through an enum PARAMETER.**  **Ruled (owner,
   2026-12-11): QR** — no current code breaks: the step-0 census finds no compound write to a
   struct-enum parameter in the corpus, the libraries or the consumers.  Built with step 2.  A
   caller's local typed as one variant (`s = Box { w: 1, h: 2 }`) is handed to `s: Shape`, and
   the program's `plus` answers another variant (`Dot { w: 7 }`).  Written into the place, the
   caller's `s` would hold a `Dot` its type does not allow; `&Shape` already refuses that
   argument.  Step 2 leaves an enum parameter rebound, as before the rule: the caller keeps
   `Box {w:1,h:2}`, and the record the rebind displaced is never freed (`D-opr-2` in
   operators.md; `m9` in step 2's probes).  A loop variable and a capture over an enum
   collection are written, since their element type is the enum.

   | | the caller's `s` | the leak |
   |---|---|---|
   | QR — refuse the argument | a variant-typed local handed to an enum parameter the callee writes with `⊕=` is refused, as `&Shape` refuses it; an enum-typed local is written | gone |
   | QW — write and widen | the argument is refused only where the variant is used after the call | gone |
   | QK — keep the rebind | `Box`, and point 1 does not hold for an enum parameter | stays: needs its own cure |

   **Recommended: QR.**  It is the rule `&Shape` keeps already, and point 1 then holds for every
   shared record without an exception.

## Crossings the rules already settle

Two crossings of the rulings above were run and need no ruling (`n01`–`n05`, both
backends); a third, the write that lands nowhere, was ruled on its own:

- **A write through a shared name that stands for nothing.**  A nullable parameter whose
  argument is absent: heap.md `(H-WriteNull)` makes a write through it a step that
  changes nothing, and a field write and an append do that (`n01`: the arguments stay
  absent).  Point 1's compound write is a write into the place, so it follows: the
  caller's stays absent, and the name too.  Today the name holds a record of its own
  afterwards (`n02`, VP-D10).  The default idiom `if p == null { p = Pos { … }; }` is an
  assignment the rule refuses; `q = p ?? Pos { … }` answers the same (`n03`: `7 7 3`),
  and a `&` parameter fills the caller's variable (`n04`: `7`).
- **A write that lands nowhere.**  A write through a missing key (`w.units["zz"].hp = 5`),
  past a vector's end (`v[7] = 9` on three elements) or through an absent optional
  (`h.p.x = 4`) changes nothing and says nothing, on both backends, as `(H-WriteNull)`
  says.  **Ruled (owner, 2026-12-10): that is fine** — `v[7] = 9 else { … }` is the
  spelling for a program that wants to act on it.  What is left is the write the compiler
  can see ALWAYS lands nowhere (a constant index past a vector whose length it knows), which
  nothing reports today.
- **A compound write in a generic body.**  `total += x` on a parameter of type `T` is
  refused (*"operator '+=' requires a concrete type"*, `n05`), so no generic body
  updates its own value for one `T` and its caller's for another.

## The other uses of the link

Point 8's ruling reads `&` as *the syntax that allows to override the original*.  The
owner asked what the uses of `&` beyond a parameter are for, and whether a strict `&`
wants another spelling for them; a re-point is not in question (*"first we overrode 'a'
and now 'b' is valid"*, `s08`: `5 9`).  Each use, what it is for, and how often it is
written in `lib/` and `selfhost/` of this repository (a `grep`; tests apart; the libraries
and the consumers are not in this count), with `s01`–`s08` on both backends:

| The use | What it is for | Written | Against *override the original* |
|---|---|---|---|
| a `&` parameter | the callee may replace the caller's value | 363 functions | the meaning itself |
| a local link to a PART, `e = &counts[name]` | one name for a place written more than once | 35 | holds: the part is overridden, and without the `&` the bind is a copy (`(B-Copy)`) |
| a local link to a whole local, `b = &a` | a second name for a local | 5, all in the self-host's kernels and cells, which are test programs | holds, and says nothing `a` does not |
| a place-returning function, `-> &T` | a place computed by a function: `first(w).x += 10`, `first(w) = …`, `l = &first(w)` answer as the place written out does (`s02`, `s03`: `11 50 51`) | 0; 15 in tests | holds — the call is the place.  **But** its body may return a plain parameter WHOLE, and `whole(a) = Pos { x: 9 }` then replaces the caller's record with no `&` in the signature (`s01`: `9`): the route point 8 closed, open again |
| a read-only place, `-> const &T` | a read that takes no copy | 0; 3 in tests | **nothing is overridden.**  A read and a plain bind answer as `-> T` does (`s04`: `1 1 \| 1 1`); only a `const` link bound to the call tells them apart, by reading the source as it is now (`s05`: `7`) |
| a stored reference, a `reference<T>` field | a record that names a record of another collection | 2 struct fields, both in self-host kernels; the standard library answers `vector<reference<T>>` from its ordering functions | **another thing under the same sign**: binding.md calls it *"a DIFFERENT type former"*.  The `&` at the store changes nothing — with it and without, the same pointer (`s06`: `111 12 \| 111 12`) |
| a `&` parameter re-pointed, `a = &b` in the callee | — | not counted | the parameter is cut from its argument and stays a link: the first argument is left, the second replaced (`s07`: `1 9`) |

Three of these do not fit the strict reading, and one question follows from each:

- **`-> const &T`** is a pointer in the sense the owner rules out: no override, only
  *do not copy*.  `(B-View)` already makes a bind a view wherever the copy cannot be
  observed, and C17 does the same across a call, so *do not copy* is the compiler's to
  decide and `-> T` says everything a reader needs.  **Recommended: withdraw `-> const
  &T`.**  What goes with it is `s05`, a read-only name that follows its source.
- **The `&` at a `reference<T>` store** is optional and changes nothing.  **Recommended:
  refuse it there**, so that `&` has one meaning and `(B-Ref-AnnotationOnly)` loses its
  one exception; the field's type already says a pointer is stored.
- **`-> &T`** fits, and nothing outside the tests writes one.  It carries most of the
  rules a link needs beyond a binding (`(B-RefType-Return)`: one root parameter on every
  exit, a place in every position).  Two answers: **keep it**, with point 8's sentence
  read for its body — it returns a part, or a `&` parameter, never a plain parameter
  whole — or **withdraw it** and write the place out, as `s03` does.  **Recommended: keep
  it with that sentence** if a consumer uses it; that is not measured here.

**Ruled for `whole` (owner, 2026-12-10):** *"this looks to me like an invalid function
because we allow to override a parameter that is out of scope after the function
returns.  It could be valid on `fn whole(p: &Pos) -> &Pos` because then it links to the
original var instead."*  The build already says this of a scalar and a text parameter
(*"cannot return a place from by-value parameter 'n' — it is a copy in 'w's frame;
declare `n: &…`"*, `s09`) and of a local; it admits the record parameter because that one
shares the caller's record, so the place outlives the call (`s01`).  Under the ruling one
sentence covers all three: a place-returning body returns a `&` parameter (`s10`: `9`) or
a part of a parameter, never a plain parameter whole.

**Ruled the same day:** *"we disallow linking to a local copy of a structure.  That
structure is out of scope in my opinion too.  We can withdraw `-> const &T` and we can
refuse the `&` on storing."*  So:

- a place return roots in nothing of the callee's frame: not a local, and not a local
  that holds a copy of a part (`s11`, refused today as *"rooted in local 'q'"*) — read
  here as a sentence about what a function may return a place of, and not as a refusal
  of a link to a whole local inside its own function (`b = &a`);
- `-> const &T` is withdrawn: `-> T` is the read, and whether it copies is the
  compiler's;
- the `&` at a store into a `reference<T>` field is refused, and
  `(B-Ref-AnnotationOnly)` has no exception.

A re-pointed `&` PARAMETER (`s07`) is the owner's to place: it is the re-point the owner
accepts for a local, and it is also a parameter that stops standing for what it was
handed, which point 2's argument calls a change of type.  The cells: written, re-pointed
to its sibling and written again, one parameter name replaces both arguments in turn
(`s12`: `5 10`); re-pointed to a local of the callee, its later write stays in the callee
(`s13`: `1 9`).  A local link re-pointed over the two parameters does the first without
touching either parameter (`s14`: `5 10`).  **Ruled (owner, 2026-12-10): a `&` parameter is not
re-pointed** — it stands for its argument for the whole function, and the local link is
the spelling for a name that moves.

## What `&` expresses

The owner, 2026-12-10, on every ruling above that touches `&`: *"we stay far away with &
as 'how should this function' and keep it in 'what do we express' territory …  It may
look to a programmer as stating what a computer should do for them, but we keep it very
much in the: they state the rules, we implement an efficient implementation against
those rules."*

So `&` is a statement about MEANING — this name may override the original — and never
an instruction about passing, copying or indirection.  The formal chapters already hold
that line for a bind (`(B-View)`: *"an OPTIMISATION of (B-Copy), not a meaning"*) and a
parameter (`(F-ParamText)`: *"a representation choice"*).  Read for this doc:

- **What each form says.**  A plain parameter: *I read it and may change its parts.*
  `const`: *I only read it.*  `&`: *I may replace it.*  A local link to a part: *this
  name is that place.*  None says how the value travels.
- **Why the two forms went.**  `-> const &T` and the `&` at a `reference<T>` store said
  nothing about meaning; the first was a request not to copy.
- **The rulings are sentences about answers.**  VP-R5 is *the argument is its contents
  at the call*, and whether a copy is made is the compiler's; VP-R4 is *a write through
  that variable is refused*, and whether the variable was copied out is the compiler's.
- **The words to keep out of a rule and a message.**  *Pointer, copy, frame, store,
  indirect, slow*: they describe one implementation.  Messages that speak so today, met
  in the cells of this doc: `slow-reference-parameter` (*"`&` … only slows it down
  here — a `&`-reference is double-indirect on every access"*, where the meaning is
  *nothing here replaces the original, so `&` says nothing*); *"it is a copy in 'w's
  frame"* and *"its frame is freed when 'mk' returns"* (`s09`, `s11`); *"a container
  that outgrows its allocation moves every element"* (`view-copied`); *"a closure
  captures a scalar BY VALUE"* (`f07`).  VP-M2.

## What other languages do

From the languages' definitions, not from a run.

| | The same in | Rust |
|---|---|---|
| a bind gives the name its own value | Swift and C# structs, C++, Go structs | `=` never aliases: it moves, and a copy is `.clone()` |
| a record parameter shares; a part write reaches the caller | Java, Python, JavaScript, Kotlin classes | `&mut` at the definition and the call |
| a parameter is not assignable | Swift, Kotlin, Scala; C# for a `foreach` variable | the default: assignment needs `mut` |
| `&` replaces what the caller holds | C++ references, Swift `inout`, C# `ref` | `*p = x` through a `&mut` |
| `⊕=` is an operation of its own on its left place | C++, Swift, Kotlin (`plusAssign`), Python (`__iadd__`) | `AddAssign`, which takes `&mut self` |

Each half of loft's model is a known one: a bind is value semantics, a record parameter is
call by sharing.  In the languages that share at a parameter a bind shares too; loft copies
at a bind and shares at a parameter for one type, as Fortran and Ada do, and both of those
make the aliasing program illegal or erroneous where loft defines its answer.  Rust refuses
every program that tells the contents from the store; loft declined that on purpose
(VS_RUST.md).

With the rule, loft joins the languages in the third and fifth rows.  What would still
stand apart from all of them is an operator that differs from a function of its signature
(point 5).

## Found on the way

For the builder stream; not filed.  VP-D1, VP-D3 and VP-M1 are on paths the rule removes.

| Id | Kind | What | Where |
|---|---|---|---|
| VP-D1 | Defect (silent) | a whole write to a vector parameter or loop variable whose right side is a `+` with a vector on its left writes the place, against P4-R1 and against the warning on the same line | `e04` |
| VP-D2 | Defect (port) | `fresh_through` removes from its `set_fresh` parameter with a whole write where the Rust original calls `retain` on a `&mut Vec`: after a removal the caller keeps the removed variable and loses every later add.  Read, not run: no failing program was built | `selfhost/src/el_ex_assign.loft:4036`; `e02` is its shape |
| VP-D3 | Defect (store), **fixed by step 2**, loft#2894 | a compound write to a by-value record parameter through the program's operator ends with *"a store was freed twice"* on the interpreter under the store checks; `--native` answers.  P5-D1's cure covers the loop variable only | `e05` |
| VP-D4 | Defect or rule | a text capture is a value of its own from a struct's field; from an enum variant's payload it is written through and not read through; LOFT_CONTROL.md § match states the view for both — [§ Still open](#still-open), point 6 | `b05`, `t01`, `t02` |
| VP-D7 | Defect (silent), **fixed by step 2**, loft#2893 | a compound write with the program's operator on a keyed place (`c[k] += r`) leaves the element found under neither its old key nor the answer's | `k06` |
| VP-D8 | Defect (leak) | a link to a record loop variable written whole leaves two stores unfreed at exit on the interpreter | `l03` |
| VP-D9 | Defect (crash) | a closure that writes a scalar loop variable it captures: the interpreter panics (`fn_call_ref`), `--native` refuses the program as not carried | `f09` |
| VP-D10 | Defect, **fixed by step 2** | point 1's compound write through an absent argument gives the name a record of its own, and the interpreter reports a store not freed | `n02` |
| VP-D11 | Doc (@PLN239) | the inventory's row *"a parameter's rebind witness `__rbw_`"*, 316, counts the entry witness of promoted return buffers | [§ Measured by the compiler](#measured-by-the-compiler) |
| VP-D6 | Doc | LOFT_DECLARATIONS.md says a plain bind of a `-> &T` call views the record and warns that changing `-> T` to `-> &T` turns callers' binds into views; the bind copies (@C181), as the rule's table needs | `r01` |
| VP-D5 | Rule text | `(I-Item)` says a write made before the disturbance reaches the collection; that holds only where the variable is not used after it (`d10`).  Where it is, the variable is a copy from its bind and that write is lost too, as `(H-Materialise)` says | `d02`, `d03`, `d10` |
| VP-M2 | Messages | five diagnostics give a mechanism as their reason — a slower access, a frame, an allocation, a capture by value — where a rule of meaning is the reason | [§ What `&` expresses](#what--expresses) |
| VP-M1 | Message | *"a parameter's assignment stays in this function"* is printed on the two shapes of VP-D1, where it does not | `e04` |

## Measured and assumed

- **Measured**: the six cells and the cures of programs 1, 2 and 6, on the interpreter
  (store checks on) and `--native`, on `tuxedo-loft2` at `8328a3f2`; that a variable's
  type cannot change and that a scalar parameter's compound write is local; the two
  refusals of [§ What must be built first](#what-must-be-built-first).
- **Measured, point 2**: `b01`–`b11` on the interpreter and `--native`, on
  `tuxedo-loft2` at `a3d38b08`; each cell's `// TODAY:` line is what both print.
- **Measured, point 3**: `d01`–`d12`, the same build and backends.
- **Measured, point 5**: `c01`–`c07`, the same build and backends.
- **Measured, point 12**: `a01`–`a06`, the same build and backends.
- **Measured, point 11 and the settled crossings**: `w01`, `w02`, `n01`–`n05`, the same
  build and backends.
- **Measured, point 10**: `x01`–`x06`, the same build and backends.
- **Measured, point 9**: `f01`–`f09`, the same build and backends.
- **Measured, the other uses of the link**: `s01`–`s14`, the same build and backends.
- **Measured, point 8**: `l01`–`l14`, the same build and backends.
- **Measured, point 7**: `k01`–`k07`, the same build and backends.
- **Measured, point 6**: `t01`–`t03` and `r01`, the same build and backends.
- **Counted by the compiler**: [§ Measured by the compiler](#measured-by-the-compiler),
  with what it did not compile.
- **Counted, as upper bounds**: the census rows, as said above them.
- **Assumed**: every *under the rule* answer that is not marked run; the cost of V1 in
  point 5, which rests on C24-R1's own reading of `writes_vector`; that an operator's
  body reaches its operands by no route but its two parameters; the other languages' rows.
- **Not crossed**: a removal the compiler proves lies after the variable's position
  (@C190) and a move the variable follows (C13); how many bodies read a disturbed loop
  variable; a whole capture at the arm root, a loop variable in a generic body, a
  sorted or an index as the walked collection, a keyed
  collection as the parameter's type, `par`, and the closures of P17.
