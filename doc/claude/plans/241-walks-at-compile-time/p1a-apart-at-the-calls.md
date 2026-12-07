<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN241 P1a — two parameters proved apart at the calls

What P1 leaves is one shape ([README § What P1 leaves, and why](README.md#what-p1-leaves-and-why)):
a function walks a vector it was handed and calls on with a context record whose fields a
callee changes, and the declared types allow the handed vector to be one of those fields.
Whether it IS one is a fact of each call, not of the function.

## The invariant

**A walk whose only movers sit under another parameter keeps its plain step when every call of
the function hands those two parameters arguments that share no store; one call that cannot
show it leaves the function as it is, table and all.**

Re-assertion count: one site decides (the pass that reads every call, before the walks are
registered); `(R-WalkPlain)` reads its answer.  No twin is built in this form: the answer is
per function and pair of parameters, over the whole program.  A twin per call
([239 § the variant registry](../239-runtime-lifetime-removal/p4-variant-registry.md)) is the
next form, wanted only if single calls that cannot show it hold back functions whose other
calls can.

## The claims it rests on, each to be tried before the rule is switched on

| | claim | what would prove it false |
|---|---|---|
| C1 | two of the caller's variables with no dependency between them (`Type::depend`), neither holding a stored reference, share no store | a field that is a `reference<T>` or a `&` link into the other's store; a bind the compiler keeps as a view (`(B-View)`) without recording the dependency; a call's result that is one of its arguments |
| C2 | arguments rooted at two parameters of the caller are apart when the caller's own pair is, at all of ITS calls | a recursion whose first call is apart and whose inner call hands one place to both |
| C3 | every call of the function is seen | a function taken as a value, a worker of `par`, a generator resumed later, an operator the compiler calls (`to_text`, `compare`), a library compiled without its callers |
| C4 | two places under one root are not shown apart | none: this is the refusing direction; `(B-Ref-Reshape)`'s overlap measure could admit some later |

## Steps

| step | what | proof |
|---|---|---|
| **a — the measure** | report only: the pass, and a reason `move_param_apart_at_calls` in the census for a walk it would clear; every walk stays registered | the census, with the reason each remaining pair is not shown apart |
| **b — the cells** | `probes/p1a/`: one program per way the two arguments DO share, each reported not apart by step a and each answering `1 2 3 4` while its walk is registered.  C1: a `&` link to the context's field, a `-> &` call's result, a stored reference, two links into one record, a loop variable, a `match` capture.  C2: the caller's own parameters, handed one place a call up.  C3: a function value in a local, as an argument and in a field; a method call; an operator; a method per variant; a generic instance; a call from a lambda | the cells, both backends, and the census row for each |
| **c — the rule** | a walk the measure clears keeps its plain step, behind `LOFT_NO_WALK_APART_CALLS=1` | the cells and the sample, with the rule on and off |

## What the measure says

Step a is built (`Parser::param_pairs_shared_at_calls`; the decline census,
`LOFT_DECLINE_CENSUS_FN=<file>`, lists under `R-WalkPlain/apart-at-calls` each
pair of parameters some call does not show apart, with the first reason found).  Over the
programs of the sample that compile, 38 walks are held by a mover of the walked type or one
that holds it (37 before the census gave each walk its own site, 1135b816d6):

| what counts as a store of its own | walks the calls would clear | left |
|---|---|---|
| a variable of the caller with no dependency (the measure as built) | 13 | 25 |
| and a call's result and a block (the trials, built: § The trials) | 20 | 18 |

The trials were first estimated, out of 37 and before the library refusal, at 22 and 26.

Why a pair is not shown apart, in `selfhost/front/cgen.loft` (1,910 pairs): the caller's own
parameters are not shown apart, 900; an argument is a built value, 479; both arguments are
rooted at one variable, 247; an argument is a call's result, 135; the function is taken as a
value, 131; an operator's result or a choice, 18.  With both trials the first falls to 599 and
the one-variable class is 263.

So a built value and a call's result are each a claim worth its cell (C1), and the
one-variable class is what C4 leaves.

## What the cells found

- **A stored reference breaks C1 as first written.**  A record with a `reference<T>` field
  reaches a store that no dependency of its variable names (`c1c`): the measure showed the
  pair apart.  An argument whose type can hold one is now refused
  (`data::type_holds_stored_ref`), which is why C1 names it.
- **A plain bind and a call's plain result are copies** (`v = c.items`, `d = same(c)`): the
  two do not share, and the measure either shows them apart or, where the variable keeps a
  dependency, declines — the refusing direction.
- **A walk a callee changes deeper than any walked place was not followed at all**
  (loft#2779, fixed): found by these cells, since each is a small program whose only walk is
  of a parameter.
- **A function value is its definition's number as a plain integer** (`g = f`, an argument, a
  field), not always a `FnRef`: the measure missed it (`c3a`).  It now counts every integer
  that is a function's number as that function taken as a value — the refusing direction, since
  an unrelated number that large keeps one function on the table.
- **The other call forms are ordinary calls in the IR** and are read as such: a method, an
  operator (`c + c`), the dispatch over an enum's variants (a function of its own whose calls
  hand its parameters on), a generic instance, a lambda's body.
- **A `par` worker cannot hold the shape**: a write to state the worker was handed is refused
  at compile time, so no mover sits under its second parameter.
- **A generator** takes its arguments at the call like any function; a walk that yields is
  registered for that reason before this one is asked.
- With the stored reference and the function value refused, the measure cleared 16 of the
  37 walks of the sample; the library refusal below leaves 13.

## A library is built without its callers

C3 as first written read "every call of the compilation".  That is not every call of a
function that another compilation can reach:

- **A library package is its own unit.**  A package with a `loft.toml` is compiled from a
  parse of the package alone (`native_artifact::parse_library_alone`: a program of nothing but
  `use <name>;`), and the artifact's key holds the loft that built it and the sources it
  carries, not the program (`native_adopt::adopt_shared_cdylib`).  It serves every program
  that uses the package.  The standard library's compiled unit is built the same way
  (`compiled_stdlib`).
- **In that parse a `pub` function has no call at all**, so "no call shares" holds of it
  emptily; and in a program's own compilation one program's calls are not the next one's.
- **The interpreter's program cache is not such a unit**: it is keyed by the entry file and
  holds the whole program.

So the measure refuses, before it reads a call (`Parser::callable_from_outside`): every
function of the standard library, and every `pub` function whose file lies under a
`loft.toml` and is not the entry file.  A function that is not `pub` stays eligible: a
library's surface is its `pub` items, and a program that names one past it is refused at
compile time — measured for a call, a function value and a method call.  Its callers are then
all in the package, in any compilation that holds it, and a `pub` caller that hands its own
parameters on is caught by C2.

The cell is `probes/p1a/c4_library/`: one package and two programs.  `c4a` calls `walk` with
two arguments that are apart and `c4b` hands it one vector twice.  Before the refusal the
measure cleared `walk` in `c4a`; now it reports it not apart in both, and both programs
answer as hand-computed on both backends, the library run from its own unit.

**When the refusal is what holds.**  In the package's own unit a `pub` function that the
package never calls is refused already, because no call names it.  The refusal is the only
thing that holds when the package calls the function itself with arguments that are apart:
that unit then sees one call, apart, and a program's call that hands it one vector twice is
not in view.  `tests/walk_apart_at_calls.rs` is that shape.  On a build without the refusal,
`loft --interpret` answers `1 2 4` there, because it runs the package from its own unit.  The
C backend answers right, and `loft --tests` builds no unit of a package of its own, so no
suite cell reaches the case.  `c4b` alone (the package never calls `walk`) passes without the
refusal.

**What it costs:** 13 of the 38 walks are still cleared (16 before); the three lost are in
two `pub` functions of files the sample's programs `use` from the `selfhost` package.  The
two trial rows of the table above were taken before this refusal.

**The other summaries.**  `build_vector_effect_maps` reads its depth bound off the walks of
the compilation, so a library's own unit has a smaller bound than a program holding it.
Since loft#2779 a change deeper than the bound is kept by its root, so the bound decides how
exactly a change is placed, never whether it is kept; `c4b` is that case (the library walks a
parameter and its callee changes a field of the other).

## Step c — the rule, and what verifies it

A walk the measure clears keeps its plain step (`param_move_reason` answers
`move_param_apart_at_calls`, and `move_reason` registers it only under
`LOFT_NO_WALK_APART_CALLS=1`).

- **The sample:** registered walks 41 → 28, the 13 the measure reports, in 11 functions.
  The 25 walks under `move_param` are the same 25 with the rule on and off, so the rule
  clears nothing its measure does not report.  The five programs that abort in the compiler
  abort either way and are not counted.
- **The cells:** three suite cells under `rules/rewrites/R-WalkPlain/`, one per claim
  (C1, C2, C3), on both backends.  On a build whose measure answers "apart" for every pair,
  every case where the two arguments share answers `1 2 4` for `1 2 3 4` (the receipt patches
  are in `tests/falsified/`).
- **The library case:** `tests/walk_apart_at_calls.rs` (§ A library is built without its
  callers).
- **The suite:** green with the rule on, after the new test binary joined a subject.

## The trials — a call's result and a block

Two kinds of argument name no variable and were left unplaced; each is now rooted at a store.

- **A call's result** delivered through a hidden return buffer lives in the place the caller
  hands as that buffer (`result_buffer_root`): a new store, apart from every other argument.
  A `-> &` callee returns a place and has no buffer, so its result stays unplaced.
- **A block** is where the place it ends in is (`built_value_root`), when each base of that
  place is a store the block opens (`OpDatabase`: a record or vector literal) or a variable
  from outside it (the null check of `x!` ends in its operand).  A variable the block sets and
  does not open is a temporary whose store no dependency may name: refused.  In the sample the
  blocks are mostly `x!`, not literals; the census still labels a refused one "a built value".
- A value that holds a stored reference stays refused by its root's type, as for a variable.

**What verifies it.**  The cell
`rules/rewrites/R-WalkPlain/a-fresh-value-handed-to-a-walking-function-is-apart.loft`:
eleven calls, each its own walking function; the six apart are cleared and the five that share
stay followed — a result or a built record holding a `reference<Bag>`, a block ending in the
moved record, a block opening one store and ending in another, a `-> &` result.  Its patch
roots a block at the first store it opens and reads no stored reference; three tests then
answer `1 2 4` on both backends.  The sample: 26 → 19 registered walks.  The probes of @PLN236
and this plan whose emitted C changes with the trials (143) answer the same with them on and
off on both backends, and so do the 70 sample programs on the interpreter.  No cell reaches the
refused temporary: it is the refusing direction, kept because no rule says such a temporary
owns its store.

## What holds the last 18, and what a twin would cost

Measured 2026-12-07 with a throwaway print of every call's answer and of each shared pair's
reason (removed again).  The 18 `move_param` walks sit in 13 functions of the `selfhost`
package (`selfhost/loft.toml`), reached by five entry programs under `selfhost/`; no bench
lane registers a walk.

- **Where the chains end.**  Followed through the calls that hand a caller's own parameters
  on, almost every shared pair ends at a `pub` function of the package: "callable from
  outside the unit it is built in" (`range_guard`, `parallel_block`, `close_open`,
  `tuple_def`, `stmt`, `loop_stmt`, …).  The rest end at "taken as a value" (the grammar of
  `syntax.loft` names its rules as function values), "both arguments rooted at one variable"
  (`char_walk_loop` 1,3, `walk`, `find`, `free_before_use`) and "no place" (a choice, an
  operator's result, a built value).  The refusals are right: the package is built as a unit
  of its own (`native-auto/`) and serves every program.
- **A twin would reach almost all of them.**  Every walk function has a pair that some call
  shows apart, directly or through a caller whose pair is shown apart; only three pairs have
  no such call (`call` 2,3 in one program, `char_walk_loop` 1,3, `range_guard` 2,3).
- **But a twin per call is not enough.**  The calls shown apart mostly rest on the caller's
  own parameters, so the twin must be carried down the chain: a twin of every function
  between an apart call and the walk.  In `compare/scoped.loft` that is 310 (function, pair)
  contexts in 167 functions; in `front/cgen.loft` 282 in 139 — the statement recursion of
  the C writer (`stmt` → `stmt_kind` → `ops_stmt` → `stmts_upto`) twinned whole.  The `pub`
  originals keep the followed walk for callers outside the unit, so the count of registered
  walks would not drop; only the twinned calls would run plain.
- **The ratchet.**  The rewrite census (`scripts/rewrite_census.py`, every PR) already holds
  the benches at zero registered walks: on a fixed body a walk is admitted or registered, and
  a lost admission fails.  The 19 are outside that body, and one selfhost program takes about
  a minute to census on the release binary.

## What the rule asks first

- A `Deeper` mover gives `move_param_type_unknown` in a small program, which is asked before
  the calls: the calls proof needs no type, so the rule asks it first.
- The entry points a harness calls (`main`, a test) are calls no compilation holds.  Not
  measured: whether one can take two heap arguments; the rule refuses an entry point that does.
