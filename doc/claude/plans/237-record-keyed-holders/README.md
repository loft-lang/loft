<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 237 — A record holds a captured store by its store key

## Status

Open, `status:future` — design partial, nothing built.  Tracked by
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

The records name a record that holds a captured store by the record's STORE key, so the
three shapes read clean, nothing in the suite moves, and no `@catches` pair stops reading
CAUGHT.

## Effort + design

- **Effort:** MH
- **Design:** ~ (the holder; the older-generation question is open, P0 decides it)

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
| **P0** — the answer by hand | this file § Open questions 1 | `probes/answer.md`: the holder state at the take, the pass-end join, the displaced cascade and the exit for `every_before_1` and `one_none_1`, each certain end named with the holder that carries it; falsified if one rests on a summary (older-generation) holder | Open |
| **P1** — a holder type | `SInfo` in `src/store_records.rs` | every holder set keyed by `Holder::{Var, Record}`, only `Var` used: `stash_matrix.py`, the suite sweep, `catches_records.py` and `own_sweep.py --chapter closures` with each `LOFT_NO_KEPT_*` switch all byte-identical to before | Open |
| **P2** — record holders | `Run::hold`, `demote`, `end_record_slots`, `end_slots` | an owner-slot write holds by `Record(k)`; `demote` renames `Record(k)` to the older key; a record's end (its cascade, its free) ends by `Record(k)` as `end_only` ends by a name, alternatives included; a slot keeps its null.  `stash_matrix.py` reads 0 false findings; sweep CLEAN; no CAUGHT pair lost; `LOFT_RECORDS_NO_RECORD_HOLDERS=1` gives back today's table | Open |
| **P3a** — retire the name stand-in on a reset | the substitution that makes a fn-ref a holder when `___clos_N` is reset | removed with the P1 comparison against P2: identical findings | Open |
| **P3b** — a null slot write forgets by record | `NULL_SLOT_FORGETS` (forgets the variable written through) | the same comparison | Open |
| **P3c** — `__kept_N` no record name | `decide::is_record_name` | the same comparison | Open |
| **P4** — the misses | the 8 misses of `stash_matrix.py` | re-scored; a rebind shape CAUGHT gets a cell and `@catches`, and the catches baseline only shrinks | Open |

## Phase ordering

1. P0 first: it can kill the design for the cost of a page.  A certain end that needs one
   earlier record — not every earlier one — means the older generation cannot carry it,
   and P2 needs a key per pass or the pair relation over slot places instead.
2. P1 before P2, so P2's diff is the semantics alone.
3. P3's three removals one at a time, each against P2's table: a stand-in the record
   holders make redundant is deleted, one that still decides a finding stays and says why.
4. P4 last: it reads what P2 made visible.

## Open design questions

1. **The older generation as a holder.**  `SKey { older: true }` stands for every earlier
   record of a build site.  A cascade of ONE earlier record ends what that record holds,
   so it can end `Record(older)`'s stores only maybe — which is the false leak the measured
   cure produced.  Under `@FR-L-CapKeep` (one owner per captured store) the exit's certain
   end may come from the store's other holder instead (`__own_w` or the current record);
   P0 checks that for each shape.
2. **Which name sets take record holders.**  `live` and `alts` do; `ended` and `stale`
   answer a READ of a name, which a record holder never is (a read through a record is
   `use_points`); `handed_by` and `cover` likewise.  P1 settles each.
3. **The pair relation.**  `pairs::Place::Slot(var, off)` keys a slot by the variable naming
   its record — the same churn.  Keyed by the record store as well, or left: decided by
   whether P2 needs a slot pair at all.

## Cross-arc dependencies

- The hand-over and the witness (`scopes::closure_keep_handover`, `owner_witness_locals`,
  loft#2719) produce the IR these shapes read; this plan changes the checker only.
- [@PLN228](../228-scope-check-in-the-store-records.md) built the records' scope check
  beside them; no change to it is expected.

## Documentation

- `STORE_RECORDS.md` § The record: the holder model (a name or a record store), and
  § The pair relation, Open: the first item removed, the second re-scored by P4.
- `STORE_RECORDS.md`: the `LOFT_RECORDS_NO_RECORD_HOLDERS` switch beside the others.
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
