<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 237 — The store records decide the kept-record hand-over's guards

## Status

Active — P0 done: it FALSIFIED the record-keyed holder this plan opened with
([`probes/answer.md`](probes/answer.md)); re-cut around what the three shapes need.  The
directory keeps its first name.  Tracked by
[`loft-lang/plans#237`](https://github.com/loft-lang/plans/issues/237) (`@PLN237`).

The store records ([STORE_RECORDS.md](../../STORE_RECORDS.md)) say who holds a store by the
VARIABLE NAMES that point into it (`SInfo::live`, `alts`, `ended`, `stale`, `handed_by`,
`cover`).  A capture in a closure record's owner slot is held by the names that reach the
record — `___clos_N`, a fn-ref (`first`), a kept view (`__kept_N`), a displaced value
(`__fkeep_N`) — and that fact does not survive their rebinds, resets and joins.  Over the
24 shapes of `probes/stash_matrix.py` (a closure kept in a fn-ref across loop passes) three
shapes read a false use after end of the captured local with every cure on, all present on
main (loft#2719 family; STORE_RECORDS.md § The pair relation, Open):

| shape | what reads wrong |
|---|---|
| stash every pass, rebind on one (`every_before_*`) | the displaced record's cascade ends the store the hand-over moved |
| stash on one pass, no rebind, one fn-ref (`one_none_1`) | the same, through the record a later pass displaces |
| stash under a parameter, no rebind, one fn-ref (`par_none_1`) | the same |

Two cures were built and measured, and taken out: keeping a slot's null (`hold` keeps only a
slot's stores, so the take reads as unreachable) changed nothing alone; with a cascade that
ends the store only on the alternatives naming its record, the use after end stayed and
false leaks appeared, because after a join `[w, first, ___clos_1]` claims two records hold
one store and the end depended on which generation of the record the drop read first.

## Goal

The records decide every guard the hand-over runs (`scopes::closure_keep_handover`), so the
three shapes read clean, nothing in the suite moves, and no `@catches` pair stops reading
CAUGHT.

P0's verdict: neither false finding is a lost holder.  Both are hand-over guards the checker
cannot decide, so it follows arms the program never takes — a fn-ref's closure against a
local (`distinct(OpFnRefClosure(__fkeep_5), __kept_2)`: `pairs::place_of` has no place for
`OpFnRefClosure(x)`) and a slot against a slot (`distinct(slot(___clos_1, 0),
slot(__kept_2, 12))`: `pair_places` drops slot-to-slot pairs).  And one exit's certain end
runs through ONE earlier record (`one_none_1`: `first` names R1 after R2 was built), which an
older-generation key cannot carry and the name `first` can.

## Effort + design

- **Effort:** MH
- **Design:** ~ (the pair relation's two missing place kinds; Q1 decides their shape)

## Composition matrix — Stage A

The spec is `probes/stash_matrix.py`: stash (every pass / one pass / under a parameter) ×
rebind of the captured local (none / before the build / after it / before it every pass)
× one or two fn-refs.  Today: 4 false findings, 8 misses with the hand-over off.  Done
means 0 false findings, and every cell's runtime still clean.  Beside it, the whole suite
under the records (`scripts/own_sweep.py --switch ''`: CLEAN 1774/1774 today) and
`scripts/catches_records.py` (77 CAUGHT of 118 today).  The axes held fixed: one captured
local minted by a call, a `for` loop of three passes, a closure with no arguments.

No crossing pass: the work is internal to the checker and ships no language surface.

## Sub-arcs

| Item | Source | Verify | Status |
|---|---|---|---|
| **P0** — the answer by hand | [`probes/answer.md`](probes/answer.md) | falsified if a certain end rests on the older-generation summary | Done — falsified the record-keyed holder |
| ~~P1–P3~~ — a holder type, record holders, the name stand-ins retired | — | — | Withdrawn by P0 |
| **Q1** — a place for a fn-ref's closure | `pairs::place_of`, `pair_places` | `OpFnRefClosure(x)` compared with a local is a pair the relation keeps, through the copy `__kept_N = ___clos_1` under `!distinct(OpFnRefClosure(first), ___clos_1)`; `one_none_1` and `par_none_1` read clean in `stash_matrix.py` with Q3, sweep CLEAN, no CAUGHT pair lost | Open |
| **Q2** — slot-to-slot pairs | `pair_places` (`(Slot, Slot) => {}`) | the hand-over's `distinct(slot(r, 0), slot(k, 12))` decided; `every_before_*` read clean with Q3, the same gates | Open |
| **Q3** — a slot keeps its null | `Run::hold` | a closure slot written from a value that may be null keeps `Pt::Null`, so the take arm is reachable; alone it moves no cell (measured), so it lands with Q1 and Q2, each under its own switch | Open |
| **Q4** — the misses | the 8 misses of `stash_matrix.py` | re-scored; a rebind shape CAUGHT gets a cell and `@catches`, and the catches baseline only shrinks | Open |

## Phase ordering

1. Q3 is a precondition of both Q1 and Q2 and can go red on neither alone, so it lands with
   the first of them, behind a switch of its own.
2. Q1 before Q2: `one_none_1` is the smaller program and its guard (a closure against a
   local) is the simpler place.
3. Q4 last: it reads what Q1 and Q2 made visible.

## Open design questions

1. **The closure's place.**  `Place::Var` of a fn-ref names the fn-ref, whose closure is a
   record store; `OpFnRefClosure(x)` compared by identity reads that store.  A place of its
   own (`Place::Closure(x)`), or the fn-ref's `Place::Var` read through its record — decided
   by which keeps the copy `__kept_N = ___clos_1` correlated with `first`.
2. **Slot-to-slot combinations.**  A combination today carries the record a SLOT place is
   read from (`Combo.0`); two slot places need both records.  Widening `Combo`, or a second
   relation for slot pairs — decided by how much of `pairs.rs` reads `Combo.0`.

## Cross-arc dependencies

- The hand-over and the witness (`scopes::closure_keep_handover`, `owner_witness_locals`,
  loft#2719) produce the IR these shapes read; this plan changes the checker only.
- [@PLN228](../228-scope-check-in-the-store-records.md) built the records' scope check
  beside them; no change to it is expected.

## Documentation

- `STORE_RECORDS.md` § The pair relation: the two new place kinds and their switches, and
  § Open: the first item removed, the second re-scored by Q4.
- `../loft-suite/rules/closures/L-CapKeep/`: a cell for each of the three shapes, read clean
  by the records.
- `tests/catches_records.baseline`: re-measured, shorter only.
- `formal/closures.md` (`L-CapKeep`): unchanged — the rule already says one owner, decided
  by store identity; its `OPEN:` line re-read.

## See also

- [STORE_RECORDS.md](../../STORE_RECORDS.md) — the records and the checker this plan changes.
- [formal/closures.md](../../formal/closures.md) — `@FR-L-CapKeep`.
- `probes/stash_matrix.py` — the instrument; run from the repo root.
- loft#2719 — the kept-closure defect whose hand-over the records follow.
