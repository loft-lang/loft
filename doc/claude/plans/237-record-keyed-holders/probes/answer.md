<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN237 P0 — the answer by hand

The question P0 asks: does each certain end the two shapes need rest on a holder the
record-keyed design can carry, or on the older-generation summary `R'` (every earlier record
of the build site), which cannot carry a certain end?  Built from the IR of
`stash_matrix.py`'s `one_none_1` and `every_before_1` (`loft introspect`, every cure on), the
runs their `main` makes, and the checker's trace (`LOFT_STORE_TRACE=n_run`).  `W` is the store
`w` names, `Rn` the record built on pass `n`, `.0` its view slot of `w`, `.12` its owner slot.

## one_none_1 — stash on pass 1, no rebind, one fn-ref

| pass | what runs | owner of `W` after |
|---|---|---|
| 0 | R0 built, `.12 = __own_w = W`; `first` does not name R0, so the pass end gives `W` back (`__own_w = R0.12`, `R0.12 = null`) and frees R0 | `__own_w` |
| 1 | R1 built, `.12 = W`; `first = R1` displaces the initial plain `fn`, whose drop ends nothing; no hand-over runs | R1 (kept by `first`) |
| 2 | `___clos_1` reset (`first` holds R1); R2 built, `.12 = __own_w = null`; pass end: `R2.12` (null) differs from `w`, nothing given back; R2's cascade frees nothing | R1 |
| exit | `first()` reads `R1.0 = W`; `OpFreeRef(__own_w)` frees nothing; `first`'s cascade frees `W` | ended once |

At the exit `first` names R1 while R2 is the site's latest record: R1 is in `R'`.  The
certain end of `W` runs through ONE earlier record, which `Record(R')` cannot name.  The
present checker carries it through the NAME `first`, which is exact here.

The false use after end comes from a path the loop's abstraction admits and the program never
takes: a stash on two passes, the later one displacing an earlier record.  On that path the
hand-over runs and moves `W` into the new record, so the displaced record's cascade frees
nothing.  The checker instead reaches the cascade with `W` still in the displaced record's
slot, through the arms where the hand-over's guards find nothing to do: `__kept_2` null or
not the displaced closure (`distinct(OpFnRefClosure(__fkeep_5), __kept_2)`).  Concretely
those arms run only when `first` held no record, so its drop ends nothing; the checker loses
that `__kept_2` IS `first`'s closure because `__kept_2 = ___clos_1` was written under
`!distinct(OpFnRefClosure(first), ___clos_1)`.  Missing: an identity between a fn-ref's
closure and a local.

## every_before_1 — stash every pass, `w` rebound before the build on pass `r`

| run | pass-by-pass | exit |
|---|---|---|
| `run(1, 1)` | R0 owns `W0`; pass 1 rebinds to `W1`, R1 owns `W1`, the hand-over finds `R1.0 ≠ R0.12` (no take) and R0's drop frees `W0`; pass 2 takes `W1` from R1 into R2 | `first = R2` frees `W1` |
| `run(0, 2)` | pass 1 takes `W0` into R1; pass 2 rebinds to `W2`, no take, R1's drop frees `W0` | `first = R2` frees `W2` |
| `run(9, 9)` | each pass takes `W0` into the new record | `first = R2` frees `W0` |

At the exit `first` names the CURRENT record, so a record key would carry that end.  The
false finding is the displaced record's cascade ending the store `w` names: on the no-take
arm (`distinct(slot(___clos_1, 0), slot(__kept_2, 12))`) the displaced slot holds a store
OTHER than `w`'s, which the checker does not know because the relation keeps no slot-to-slot
pair (`pairs.rs`, `pair_places`: `(Slot, Slot) => {}`).  Missing: an identity between two
slots.

## Verdict

**The record-keyed design is falsified for its purpose.**

1. One shape's exit end rests on one earlier record (`one_none_1`): the older-generation key
   cannot carry it, while the name reaching that record can.
2. Neither false finding is a lost HOLDER.  Both are guards of the hand-over the checker
   cannot decide, so it follows arms the program never takes:
   - a fn-ref's closure against a local (`OpFnRefClosure(x)` has no place in
     `pairs::place_of`);
   - a slot against a slot (`pair_places` drops the pair).
3. Following the take itself also needs the null a slot may hold (`hold` keeps only a slot's
   stores), which the measured attempt showed is not enough on its own.

What the three shapes need is the pair relation extended to the hand-over's guards: a place
for `OpFnRefClosure(x)` and slot-to-slot pairs, with the slot's null kept.  That is a re-cut
of this plan, not its P1.
