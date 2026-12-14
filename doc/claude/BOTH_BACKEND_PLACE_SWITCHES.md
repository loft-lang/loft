<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: the value or the place

Which switch gives back the previous meaning of a write to a name that stands for a place —
a parameter, a `&` parameter, a loop variable, a capture — and what checks it.  Each is the
first bisect step for the change @PLN236 made there ([value-or-place-build.md](plans/236-feature-crossings/value-or-place-build.md)).
The same holds for the order a write reduces its place against its right side — `(E-Asgn)`,
`(E-Asgn-Compound)` — when the right side writes the place
([p15-evaluation-order.md](plans/236-feature-crossings/p15-evaluation-order.md)).  Each change
is made at parse time or in the scope pass, so both backends run the same IR, and agreement
between them proves nothing: hand-computed cell values and the switch A/B are the evidence.  The other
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

**`LOFT_NO_AMP_BLOCK_VALUE=1`** (`@FR-B-Ref-Write`, parse time) takes a block that writes a
`&vector` parameter for a build into it again: `v = { v = [9]; [4] }` and `v += { v = [9]; [4] }`
become a plain rebind that points the link into the block's store, freed when the function
returns.  With it off, a block counts as built into the parameter only when its value is the
parameter (`assign_refvar_vector`).  The first bisect step for a freed store or lost contents
behind a `&vector` written from a block.

**`LOFT_NO_REBOUND_PLACE_LIFT=1`** (`@FR-E-Asgn`, scope pass) leaves a write's place where it
stands when its right side rebinds the place's root (`v[0] = { v = [9, 9]; 5 }`): the element
reference is taken first and the write lands in the store `v` named before the right side ran
(`args::lift_rebound_place`).

**`LOFT_NO_COMPOUND_OLD_VALUE=1`** (`@FR-E-Asgn-Compound`, scope pass) lets a text or vector
append read its place after a right side that writes it: `s += { s = "X"; "y" }` answers `Xy`,
`v += { v = [9]; [4] }` answers `[9]`.  With it off the place's value is taken first — a text
into a temp, a vector into a store of its own — and the place written after the right side
(`args::read_compound_place_first`).  The first bisect step for a lost old value or a kept
write out of such an append.
