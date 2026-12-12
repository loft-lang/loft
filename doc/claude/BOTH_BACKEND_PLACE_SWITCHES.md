<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: the value or the place

Which switch gives back the previous meaning of a write to a name that stands for a place —
a parameter, a `&` parameter, a loop variable, a capture — and what checks it.  Each is the
first bisect step for the change @PLN236 made there ([value-or-place-build.md](plans/236-feature-crossings/value-or-place-build.md)).
The change is made at parse time, so both backends run the same IR, and agreement between them
proves nothing: hand-computed cell values and the switch A/B are the evidence.  The other
lowering rewrites are in [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md).

**`LOFT_NO_AMP_CONCAT_VALUE=1`** (`@FR-Col-Concat`, `@FR-B-Ref-Write`, parse time) refuses a
concatenation into a `&vector` parameter that does not start with it (`walls = other + [w]`) as
before; with it off the concatenation is a value of its own and the whole write replaces the
caller's vector (`amp_concat_is_a_value`).  The first bisect step for a wrong vector behind a
`&vector` parameter after a whole write.

**`LOFT_NO_SELF_SLICE_DEPS=1`** (`@FR-Col-Concat`, parse time) types the destination of a
concatenation whose first operand reads it — `v = v + [x]`, `out = out[0..at] + [g] + …` —
with the operand's dependencies again.  With it off the destination keeps its own, so it names
no store it does not own — not a slice's scratch store, which the exit frees, and not itself,
which a later `v += [y]` would read as no backing yet.  The first bisect step for elements
missing after a concatenation into its own operand, or a leaked scratch store per call.

**`LOFT_NO_VP_COMPOUND_PLACE=1`** (`@FR-Op-Compound`, parse time) makes `p ⊕= q` with a
program's operator rebind `p` to the operator's answer again, where `p` is a parameter, a `&`
parameter, a loop variable or a capture; with it off the answer is written into the place the
name stands for, key fields kept (`compound_into_place`, `copy_keeping_keys`).  The first
bisect step for a compound write through a shared name that the caller does not see, a keyed
element filed under its old key, or a leaked answer.  `own_sweep.py --cell` reads CAUGHT on
the cells that carry `@catches: LOFT_NO_VP_COMPOUND_PLACE`.

**`LOFT_NO_VP_PARAM_ASSIGN=1`** (`@FR-F-ParamNoAssign`, parse time) admits `=` on a parameter
that is not `&` again, lowered as a local rebind of the parameter (`(F-ParamRebind)`'s former
reading).  With it off `p = e` is refused, the message naming a name of its own or `&`.  The
first bisect step for a program the refusal stopped; the switch and the rebind lowering go
together once the refusal has held a release.
