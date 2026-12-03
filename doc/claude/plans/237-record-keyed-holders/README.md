<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 237 — One store checker: the records and the heap graphs

## Status

**DONE 2026-12-01.**  Reference for what was built: [STORE_RECORDS.md](../../STORE_RECORDS.md)
§ The graph set beside the records (the graphs, their veto, their leak evidence, the walks, the
stores' facts, findings in the program's terms).  This file is a closure record only; the full
working document with every phase's measurements is [record.md](record.md).

No new surface a program can write: the plan changed the store checker and added debugging
switches only, so no crossing pass is owed.

## What it set out to do, and what it became

It opened to let the store records decide the kept-record hand-over's guards (loft#2719, a
closure kept in a fn-ref across loop passes).  The first probe falsified its premise (a record
keyed holder, P0).  What the hand-over needed was facts about several names on ONE path —
which record a fn-ref names on each arm, whether a slot still holds the store a later record
reads — and the records keep sets per name, merged over paths.  So a second layer was built
beside them: a set of heap graphs, each one path's heap (G0, G1), and the two were made one
checker (H1–H5).  The records keep what they judge best (the lowering's own decisions, leaks
with the pair relation, the scope check); the graphs judge path facts and veto the records'
false findings.

## Outcome per sub-arc

| Sub-arc | Outcome | Commit |
|---|---|---|
| P0 — the answer by hand | falsified the record-keyed holder; plan re-cut | `d07310b0d6` |
| P1–P3 | withdrawn by P0 | — |
| Q1 — a place for a fn-ref's closure | built; later retired by H3 (the veto covers it) | `bacfbf467e` |
| Q2 — slot-to-slot pairs | withdrawn: H2's veto reads the every-pass shape clean | — |
| Q3 — a slot keeps its null | built, measured, withdrawn (it added false findings) | in `record.md` |
| Q4 — the stash misses | answered by G1: the records' 8 misses are caught by the graphs | `dba094b386` |
| G0 — heap graphs beside the records | built; compared by `probes/shapes_compare.py` | `4f25e21150` |
| G1 — the graphs over the lowerings | the graphs catch every pair the records do and read every clean cell clean | `dba094b386`, `cf0953cfcf` |
| H1 — one checker, two layers | the graphs run wherever the records do; one report | `c8df772305` |
| H2 — the graphs veto false findings | per-event veto of use after end, re-free, double end, wrong end | `0c173d5939` |
| H3 — the records' path patches retired | 8 narrowings removed (472 lines); every measure identical | `327165725a` |
| H3b — the graphs judge leaks | leak evidence vetoes false leaks; 6 more narrowings removed | `91517da87f` |
| H4 — coverage from real defects | loft#2721's walk: every route reported with its cure off | `d74e732f42` |
| H5 — findings in loft terms | no compiler temp, op or store number in 754 findings | `5f36c1b0b6` |
| G2 — the graphs beside the running program | not built; moved to STORE_RECORDS.md § Open work | — |

Also built on the way: the stores' facts (`LOFT_STORE_FACTS`, from loft2, `64ec28eba6`);
three gaps in the graphs found by the leak evidence (`OpCopyRecord`'s move, a slot's free, a
`&` write-back); a double free of a generator's `??` fallback, found by the checker on a cursor
cell and fixed (`187974a54c`).

## The measured end state

On the joined tree (`d2f5d19658`): every clean suite cell reads CLEAN (1834); the `@catches`
pairs read 59 CAUGHT, 3 CAUGHT?, 5 MISS, 4 STATIC; `catches_records` 86 CAUGHT by the records
alone; the lifetime ratchet 0 over ~3000 programs; the stash shapes 12 CAUGHT, 30 CLEAN.  Of the
five MISS pairs, four (`LOFT_NO_OWNER_WITNESS`) are blind spots of both layers, listed in
`tests/catches_records.baseline`; the fifth (`LOFT_NO_PROTECT_AFTER_CALL`) is a leak the
records report, which the comparison does not count (it scores the lifetime kinds only).

## The headline insight

The first comparison showed the graphs went wrong exactly where they guessed at the lowering
instead of reading the records' own decision, and the records went wrong exactly where a fact
needs two names on one path.  So neither layer replaces the other: the graphs adopt the
records' decisions (the reduced product: a graph never binds what the records rule out), and
the records' path patches go once the graphs can veto what they guarded — measured patch by
patch, removed only where nothing moves.

## Open design questions — resolved

1. The closure's place: built in Q1, then retired by H3 (the graphs follow a closure record).
2. Slot-to-slot combinations: not needed; the graphs hold slots per path.

## Documentation

- `STORE_RECORDS.md` § The graph set beside the records — the graphs, the veto, the leak
  evidence, the walks, the facts, findings in loft terms (`c8df772305` … `5f36c1b0b6`); § The
  pair relation trimmed of the retired patches (`327165725a`, `91517da87f`); § Open work, G2.
- `../loft-suite/rules/closures/L-CapKeep/`: the one-pass, two-pass and every-pass stash cells
  (`f5137fb`, `84b8d59`); `heap/H-FreeTwice/a-generators-next-with-a-fallback-frees-the-fallback-once.loft`
  (`d3f6cac`).
- `tests/catches_records.baseline`: re-measured; `catches_records.py` names no entry to drop.
- `formal/closures.md` (`L-CapKeep`): unchanged — the rule already says one owner, decided by
  store identity; its `OPEN: 0` re-read at close.

## See also

- [record.md](record.md) — the plan's working document and every measurement.
- [STORE_RECORDS.md](../../STORE_RECORDS.md) — the checker this plan built.
- `probes/shapes_compare.py` — the combined checker's verdict per suite pair
  (`--extra LOFT_RECORDS_NO_<X>` measures a narrowing switched off).
- `probes/stash_matrix.py` — the 24 stash shapes of loft#2719.
- loft#2719, loft#2721 — the defects whose classes the checker now reports.
