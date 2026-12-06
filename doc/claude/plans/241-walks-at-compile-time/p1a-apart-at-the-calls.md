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
| C1 | two of the caller's variables with no dependency between them (`Type::depend`) share no store | a field that is a `reference<T>` or a `&` link into the other's store; a bind the compiler keeps as a view (`(B-View)`) without recording the dependency; a call's result that is one of its arguments |
| C2 | arguments rooted at two parameters of the caller are apart when the caller's own pair is, at all of ITS calls | a recursion whose first call is apart and whose inner call hands one place to both |
| C3 | every call of the function is seen | a function taken as a value, a worker of `par`, a generator resumed later, an operator the compiler calls (`to_text`, `compare`), a library compiled without its callers |
| C4 | two places under one root are not shown apart | none: this is the refusing direction; `(B-Ref-Reshape)`'s overlap measure could admit some later |

## Steps

| step | what | proof |
|---|---|---|
| **a — the measure** | report only: the pass, and a reason `move_param_apart_at_calls` in the census for a walk it would clear; every walk stays registered | the census, with the reason each remaining pair is not shown apart |
| **b — the cells** | one cell per row of C1–C3, each a program where the two parameters DO share and the walk's vector changes under it; each must be reported not apart by step a | the cells, both backends |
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
