<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# STORE_RECORDS_PAIRS.md — the pair relation of the store records

Part of [STORE_RECORDS.md](STORE_RECORDS.md), which describes the records themselves and the checks
that read them.

The state keeps one value set per place, so a join pairs any value of one place with any value
of another.  Where a loop pass rebinds a captured local on one arm only (`w = mk(); for … { if
c { w = mk(); } … fn(…) { … w … } … }`), that pairing invents a path: "the record's owner slot
names the older store" from the rebinding arm beside "`w` names that store" from the other.  The
identity test that decides the record's give-back (`OpDistinctStore(OpGetDbRef(r, off), w)`,
`@FR-L-CapKeep`) then has a DISTINCT arm on which the cascade ends the store `w` still names.

`src/store_records/pairs.rs` keeps, for each pair of places an identity test in the function
compares (two locals, or a record's slot and a local), the COMBINATIONS of what they name that
occur together, each marked where the two are known to be one store (two equal keys of the older
generation may be two stores).  A slot is also paired with the local written into it
(`OpSetDbRef(r, off, __own_w)`), so the owner witness stays tied to the record: on the path
that ran no pass no record exists and the witness names `w`'s store, on every other the record
does and the witness is null.  Each combination carries the record its slot is read from,
so a write lands per combination even where the local may name several records:

| Event | The relation |
|---|---|
| a bind of a local | its pairs are forgotten (`bind`); a plain copy (`x = u`, `OpRefAlias(u)`) then takes `u`'s combinations, or the identity with `u` |
| a bind from a value branch an arm of which hands a local `t` over as its tail (`b = if c { …; _ncr_1 } else { g() }`), `t` assigned on no other arm | the pair of `b` and `t` takes the union: `b` IS `t` on that arm, and `t` names what it named before the branch beside anything `b` names on the others (`pairs_branch_bound`; `LOFT_RECORDS_NO_BRANCH_PAIRS=1` keeps the product) |
| a bind from a slot read (`x = OpGetDbRef(r, off)`, a give-back) | `x` takes the slot's combinations; where they show `x` and a local naming ONE store on every path, `x` is a copy of that local (`copies`, its must-holder sets) |
| a slot write `OpSetDbRef(r, off, u)` into one record | the slot's pairs take `u`'s combinations, read from that record |
| any other change of what a place names | the pairs are forgotten; a narrowing needs nothing, as every read filters by the places' current values |
| a join | each side's combinations, the product where a side kept none |
| `demote` | the keys are renamed; two places that both named the current store name ONE older store |
| the identity test | each arm keeps the combinations that can take it and narrows both places to them; an arm with none cannot run; where NEITHER has one the relation has lost the run and decides nothing (`LOFT_RECORDS_NO_ARM_LEFT=1` ends the walk there) |
| a cascade that ends a store the slot holds on SOME combinations | a MAY end: the store stays live where another name holds it, and the pair's local is no stale name of it unless a combination has both naming it |
| `k = fn() …`, a build that fills the record `r` | each capture slot of `r` is paired with `k` as they stand; a call through `k` reads what a slot holds while `k` names `r`.  A loop fills one record in every pass, so where a pass skips the build the slot still names an earlier capture, beside a `k` that is another closure (`LOFT_RECORDS_NO_CALLED_SLOT=1`) |

A join of a nulled slot with a held one keeps only the held stores (`join_slots`); the relation,
written where the null was, keeps a slot's null while its record is one the local names.  A
missing entry reads as the product of the two places' values, so the relation only ever
removes combinations a path cannot have.  `LOFT_RECORDS_NO_PAIRS=1` keeps none (the bisect
switch); `LOFT_STORE_TRACE` prints each kept pair as `pairs: (slot,w)[#2:#0=#0 #2:#1',#1]`
(`=` one store).  Guard: the suite cell
`rules/closures/L-CapKeep/2719-a-rebind-on-one-arm-of-the-pass-leaves-the-other-arm-its-store.loft`,
clean only with the relation.

Around the relation, the holder sets follow a record that outlives a pass which rebinds `w`:

- An owner-slot write `OpSetDbRef(r, off, __own_w)` copies the witness's membership of the
  holder sets and alternatives to the record, as a plain copy `x = u` does
  (`LOFT_RECORDS_NO_SLOT_COPIES_HOLDERS=1`).
- A null written into a slot drops the record from the holder sets of what the slot held,
  before `hold` reads the slot (`LOFT_RECORDS_NO_NULL_SLOT_FORGETS=1`).
- In the SAME arm of `OpDistinctStore(OpGetDbRef(r, off), q)`, `q` joins every holder set
  naming the record for a store no other owner slot holds (`LOFT_RECORDS_NO_SAME_SLOT_HOLDS=1`).
- A free that resets a record local to null drops `live_some` naming it, as a bind does
  (`LOFT_RECORDS_NO_RESET_FORGETS_SOME=1`).

Guard for these: the suite cell
`rules/closures/L-CapKeep/2719-a-bound-closure-rebuilt-after-a-rebind-on-one-arm-gives-the-store-back.loft`
(a build after the condition, on its other arm, and on another pass than the rebind).

A record a fn-ref keeps from an earlier pass is reached through a typed VIEW `__kept_N`
(`scopes::closure_keep_handover`), which the records read as a closure-record local
(`decide::is_record_name`): a slot write through it is a capture write, and it is no other
holder of a record a fn-ref's drop releases.

The HAND-OVER (`first = f` on two passes: the displaced record hands its owner slot to a live
record viewing the store) is judged by both layers.  The records keep one rule of their own: a
fn-ref names one record at run time, so its drop is ONE cascade, and a store the slots of two
records it may name both hold (two generations of one build site, after a loop) is ended once
(`LOFT_RECORDS_NO_DROP_ONCE=1` ends it per record, a false double end).  The rest is the
graphs': which record the displaced fn-ref names on each arm, and whether its slot still holds
the store a later record reads, are facts about several names on one path, which they follow
and the records' sets do not; a records finding they followed with every target known is
vetoed (§ The graph set beside the records).

Guards: `rules/closures/L-CapKeep/2719-a-closure-stashed-on-every-pass-leaves-one-owner-of-its-capture.loft`
(CAUGHT with `LOFT_NO_KEPT_RECORD_HANDOVER` or `LOFT_NO_KEPT_CAPTURE_WITNESS`, by the graphs),
`2719-a-closure-stashed-on-two-passes-hands-its-capture-to-the-record-that-reads-it.loft`
(rebinds before and after the build), `2719-a-closure-stashed-on-one-pass-keeps-its-capture-past-the-later-builds.loft`
(a stash on one pass, by a literal or a parameter) and
`2719-a-closure-stashed-on-every-pass-reads-the-local-a-pass-rebound.loft` (clean only with
the graphs' veto).
