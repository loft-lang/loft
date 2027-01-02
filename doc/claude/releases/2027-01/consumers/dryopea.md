<!--
Copyright (c) 2027 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `dryopea` — 2027-01 game review

Read at `9d2f3a0` (2026-12-30).  Every probe ran on `origin/main` @ `3effb36ab`, interpreter and `--native`.

## 1 — `lifted`

All cited loft issues (401 places) are closed.  The natural forms below answer right on both backends, so the detour can go:

- **loft#918**, a local bound to a call of a function declared lower in the file: `src/compare.loft:539`, `emit.loft:477`,
  `maps.loft:220`, `reduce.loft:125`, `scenario.loft:214`, `spawn.loft:2427,2439`, `part_mesh.loft:76`,
  `tests/26_l5_the_alpha.loft:235`.
- **loft#969**, calls of two libraries in turn over one list of records: `src/entity_view.loft:417` makes ten sweeps where one will do;
  also `play_view.loft:120`.
- **loft#974**, a record with a list, read through a function: `src/errand.loft:963`, `play.loft:221`, `poi.loft:806`, `spawn.loft:624`.
- **loft#876** and **loft#870**, reading a record of more than six fields from JSON, with defaults and absent values:
  `src/damage.loft:498`, `tests/d4_the_person.loft:126`, `tests/01_e2_palette.loft:215`.
- **loft#962**, a constant made from a constant of another file: `tests/20_a3_the_catalogue.loft:174`, `c9_the_fill.loft:117`,
  `c4_the_trap.loft:127` and five of the `30_r*` tests.
- **loft#894**, a function that answers a place (`-> &T`) is written through: `scenario.loft:230`, `part_mesh.loft:316` and six tests.
  A function that answers a record (`-> Enemy`) still answers a copy, and `lost-write` warns.
- **loft#3233**: `LOFT_PER_FILE=0` in `Makefile:158`, `scripts/dist.sh:15`, `scripts/validate.sh:47` and `scripts/validate_gl.sh:50` can
  go once the loft in use has the cure of 2026-12-28.  Not probed.

`loft_repros/`: of the twelve programs of one file, eight no longer fail and can be deleted by that folder's own rule:
`const_vector_with_a_negative_is_empty`, `format_struct_with_hash_field`, `forward_call_bound_to_a_local`, the index of an answered
list, the JSON cast in a tail return, `missing_file_struct_return`, the struct cast through a local text, and the struct through two
tail calls.  Of the other four: an absent JSON number in a field that cannot be absent gives 0; an omitted field and a write to an
answered record are now reported; a loop variable ends with its loop.  The seven programs with a folder of their own were not run.

## 2 — `beliefs`

- "A loop variable belongs to the whole function" (122 functions carry a prefix for it).  No longer true: it ends with its loop, and a
  read after it is refused (`local-out-of-scope`).
- `src/part.loft:314`: calling `rig_world_seg3` there crashes the interpreter.  Not probed.  The walk that stands there is the cheaper
  form in any case, as its comment says.
- `src/persist.loft:36`: `store_persist_bind` is retired.  Holds; its code uses the new name.

## 3 — `canon`

- About 150 loops count an index over a list by hand (`poi.loft`, `compare.loft`, `spawn.loft`, `waves.loft`).  Where the body reads only
  the element, `for p in pois` says it, and loft then knows that the index is in range.

## 4 — `reinvented`

The functions the tool names (`field`, `keys`) are helpers of single tests with another meaning.

## Outcome

- Handoff to the project's own agent: nothing was changed in its repository.  In order: `entity_view.loft` (the one that also gains time), the JSON cast in `damage.loft`, the order of declarations (loft#918), then the repros.
