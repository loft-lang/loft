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
programs of the sample that compile, 37 walks are held by a mover of the walked type or one
that holds it:

| what counts as a store of its own | walks the calls would clear | left |
|---|---|---|
| a variable of the caller with no dependency (the measure as built) | 16 | 21 |
| and a built value — a record or vector literal handed in directly (a trial, not built) | 22 | 15 |
| and a call's result (a trial, not built) | 26 | 11 |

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
- With the stored reference and the function value refused, the measure still clears 16 of the
  37 walks of the sample.

## Open before step c: what "every call" means for a library

C3 is not settled for one case.  A package with a `loft.toml` is built as a unit of its own
(`opt::native_key::auto_cdylib_stem`: the artifact is named by the package's name and version)
and that artifact serves every program that uses the package.  A fact read off ONE program's
calls must not be compiled into it: another program may hand the same function two arguments
that share.  The measure reads every call of the compilation it runs in and does not know
this boundary.

What step c needs first, in this order:

1. Which definitions are compiled into an artifact that outlives the compilation — by the
   package their file lies under, and whether the interpreter's program cache
   (`LOFT_NO_CACHE`) is keyed by the whole program.  Read the code; do not assume.
2. For those, only calls from inside the same package count, and a function that can be
   called from outside it is not shown apart.
3. A cell: a library function cleared by one program's calls, and a second program that hands
   it two arguments that share.  It must be reported not apart in both.

The existing summaries have the same exposure to check on the way: the depth bound of
`build_vector_effect_maps` is read off the whole program too (it was half of loft#2779).
