<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN238 — dense inline hash tables

Issue: [loft-lang/plans#238](https://github.com/loft-lang/plans/issues/238).

## Status — DONE 2026-12-04

An inline hash table (`(Col-Inline)`, `(S-Inline)`) keeps its entries packed in insertion order,
each bucket naming its entry by the insertion number it already stored, so an empty bucket costs
its 8-byte slot and no entry space — on both backends, in memory and in a store image.  The
layout is additive (COMPATIBILITY.md § What is covered, 4): this build reads every older store,
and an older loft refuses a store holding `HASH` 4 rather than misreading it.

Where the content lives now:
- the layout and its rules: `doc/claude/formal/collections.md` `(Col-Inline)`, `(Col-Layouts)`,
  `structures.md` `(S-Inline)`; the load limit's measured reason at `src/hash.rs` `is_full`;
- the measurements: [keyed.md § What the dense inline table
  bought](../../../../bench/portal/analysis/keyed.md), and its "What is left" table for the one
  lever this plan left unmeasured (a narrower bucket tag);
- the crossings: [RULE_CROSSINGS-history.md](../../RULE_CROSSINGS-history.md), the `@FR-S-Inline`
  rows of 2026-12-04.

## Phases

| phase | what | result |
|---|---|---|
| P1 (6c27632515) | the dense layout in `src/hash.rs` and `src/c/loft_hash.h`, the image writer and both readers, placement `HASH` 4 (2 and 3 read as this build's, an older inline table made dense on load) | `build_index` C 6.94 → 5.32 ms (3.62× → 2.80× Rust), `field_add_cell` −7 %, no routine slower, every hash the twin's |
| P2 (cb19e0b10d) | C's typed integer removal tombstones the bucket its walk found | C `hash_remove` −8.7 % (1.61× → 1.47× Rust); the other removal routes keep the digest walk (a typed interpreter removal would be a fused op) |
| P3 (5f658bb2c4, 77e9754247; suite `ba6c054`) | the crossing pass | no defect in the layout; two pre-existing iteration defects fixed (below) |

## P3 — the crossing pass

The cells are in [`probes/p3/`](probes/p3/) (the layout × idioms, neighbours and configurations)
and [`probes/p3-walk/`](probes/p3-walk/) (removal and append in a walk), each with its value
computed by hand and a `@CONTROL` cell that fails.  Every cell answered as computed on the
interpreter (`LOFT_STRICT_STORES=1 LOFT_POISON=1`, `LOFT_LEAK_CHECK=1`), `--native`
(`LOFT_NATIVE_LEAK_CHECK=1`), `--native --ship`, `--width 32` (the memo cell overflows there, as
it must), `LOFT_NO_HALF_LOAD`, `LOFT_NO_HASH_INLINE`, `LOFT_NO_HASH_TAG`, across a library
(`p3/lib_use.loft --lib p3/lib`), and on the build before P1.

| finding | class | outcome |
|---|---|---|
| `x#remove` and `+=` in a `hash`, `trie` or `spatial` walk were refused, though `(I-Remove)` and `(I-Snapshot)` define both | deviation | fixed, [loft#2752](https://github.com/loft-lang/loft/issues/2752), D-iter-25 |
| `x#remove` in a walk over a call's answer re-ran the call and never ended | defect (a hang) | fixed, [loft#2753](https://github.com/loft-lang/loft/issues/2753) |
| `unordered(h)` gives a key added after a removal at a place the layout decides (the arena table reuses the slot, the dense one appends) | none: the order is the program's to leave to loft | stated in `(Col-Layouts)`; the cell asserts what every layout keeps |

Graduated: `loft-suite/rules/collections/Col-Inline/` (four cells), `I-Remove/` (two),
`I-Snapshot/` (one).

## See also

- [`probes/`](probes/): `densevar.py` and `loadvar.py` write the patched units of the design
  probe; `load_probe.loft` measures fill, hit, miss and remove per load; `build_index.loft` and
  `build_index.rs` are the routine and its twin.  To rerun one, emit the unit with
  `LOFT_RELEASE_PASS_PROBE=1 loft --emit-c <unit.c> <prog.loft>`, patch it with
  `densevar.py <unit.c> <out.c>`, and build with `cc -std=c11 -O3 … -lm -ldl -pthread`.
  `tagvar.py W|N|N2` writes the narrower-bucket-tag variants the same way, and
  `build_index_check.loft` reads `build_index`'s table back key by key (keyed.md § What is left).
- [PERFORMANCE.md § Finding what made a routine slower](../../PERFORMANCE.md).
