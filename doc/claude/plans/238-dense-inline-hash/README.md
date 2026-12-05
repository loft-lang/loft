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

P4 halves that slot: a table whose key parts are all fixed-width takes 4-byte buckets at its
first rebuild while it has at most 2^24 buckets (§ P4), placement `HASH` 5.  It met two of its
three written predictions; C `hash_update` on a 5,000-entry table is +3.5 % wide and +5.1 %
narrow, over the 2 % bar ([keyed.md § What the narrow bucket bought](../../../../bench/portal/analysis/keyed.md)).

Where the content of P1–P3 lives:
- the layout and its rules: `doc/claude/formal/collections.md` `(Col-Inline)`, `(Col-Layouts)`,
  `structures.md` `(S-Inline)`; the load limit's measured reason at `src/hash.rs` `is_full`;
- the measurements: [keyed.md § What the dense inline table
  bought](../../../../bench/portal/analysis/keyed.md);
- the crossings: [RULE_CROSSINGS-history.md](../../RULE_CROSSINGS-history.md), the `@FR-S-Inline`
  rows of 2026-12-04.

## Phases

| phase | what | result |
|---|---|---|
| P1 (6c27632515) | the dense layout in `src/hash.rs` and `src/c/loft_hash.h`, the image writer and both readers, placement `HASH` 4 (2 and 3 read as this build's, an older inline table made dense on load) | `build_index` C 6.94 → 5.32 ms (3.62× → 2.80× Rust), `field_add_cell` −7 %, no routine slower, every hash the twin's |
| P2 (cb19e0b10d) | C's typed integer removal tombstones the bucket its walk found | C `hash_remove` −8.7 % (1.61× → 1.47× Rust); the other removal routes keep the digest walk (a typed interpreter removal would be a fused op) |
| P3 (5f658bb2c4, 77e9754247; suite `ba6c054`) | the crossing pass | no defect in the layout; two pre-existing iteration defects fixed (below) |
| P4a | price what the hand probe left out: text keys, a rebuild after removals | text keys over budget (re-hash alone +7 to +22 % fill): a table with a text key part keeps 8-byte buckets; a rebuild after removals −16 to −18 % churn, in insertion order |
| P4b + P4c | the 4-byte bucket in `src/hash.rs` and `src/c/loft_hash.h`, behind `LOFT_NO_HASH_NARROW`, and the image keeping it: placement `HASH` 5, `HASH_READS` 2–4, golden set `h5-i2-r1-t2` | `build_index` C 5.39 → 3.88 ms (−28 %), 100,000-entry lookups −13 %; C `hash_update` +3.5 % wide / +5.1 % narrow, over the 2 % bar ([keyed.md § What the narrow bucket bought](../../../../bench/portal/analysis/keyed.md)) |
| P4d | the crossing pass over P4 | no defect: P3's 31 cells under both widths, the 2^24 boundary on both backends (`probes/p4/`); one suite cell (loft-suite `pln238-p4`) |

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

## P4 — the narrow bucket

### What changes against P1's layout

| | P1 (today) | P4 |
|---|---|---|
| bucket | 8 bytes: insertion number (32 bits) + tag (32 bits, the digest's low half) | 4 bytes: tag byte (the digest's bits 24–31) above the insertion number (24 bits) |
| bucket array, 100,000 entries | 2 MiB (past this box's 1.25 MiB L2) | 1 MiB |
| a wrong bucket | rejected by the tag, all but never wrongly | rejected by the tag but for 1 in 256, which then compares the key |
| rebuild | re-files each bucket by its stored tag: no key is read | re-hashes each live key from its entry, read in insertion order |
| which tables | every inline table | an inline table, at its first rebuild, whose key parts are all fixed-width (no text part) and which has at most 2^24 buckets; the rest keep P1's bucket |
| largest table | 2^31 entries | 2^24 buckets (2^23 entries); a table that must grow past it is rebuilt with 8-byte buckets, P1's layout, which every build keeps |
| empty / tombstone | `0` / `0xFFFFFFFF` | the same words; insertion number `0xFFFFFF` is never handed out, so a live bucket never reads as a tombstone |
| store image | placement `HASH` 4 | `HASH` 5; 2, 3 and 4 still read (additive) |

The entry area, the insertion numbering, the tombstones and the load limit are P1's unchanged.
The tag byte is bits 24–31 of the digest because the home bucket takes its low bits: at most
2^24 buckets, the two share no bit, so the buckets of one probe run do not carry nearly the same
tag — and bits 24–31 are the top byte of the 32-bit tag a wide bucket already keeps, so no path
needs more of the digest than it has today.  A table is made with wide buckets and takes narrow
ones at its first rebuild, the first point that has its keys.

### The price (hand probe, `probes/tagvar.py` N2, one pinned core)

| | today | P4 |
|---|---|---|
| `build_index` C, 100,000 entries | 5.61 ms (1.91× its Rust twin) | 4.07 ms (1.38×) |
| hit, 65,000–114,000 entries | 21–24 ns | 18–20 ns |
| miss, the same tables | 24–26 ns | 20–23 ns |
| fill, growing from empty | 36–43 ns | within ±2 % |
| any table under ~15,000 entries | | unchanged |

Every answer was the base's (`probes/build_index_check.loft`: each key reads back its own value,
no absent key is found).  Re-hashing in BUCKET order cost 6 ns per insert; insertion order
removed that.  The probe left out text keys and a rebuild after removals (P4a).

**Prediction for the built form** (written before P4b, checked at its end): `build_index` C at
most 4.4 ms on this box; lookups on a 100,000-entry table at least 10 % faster; no hash routine
of the portal more than 2 % slower; tables under 15,000 entries within noise.

### Phases

- **P4a — the two unpriced cases (XS) — DONE.**  `text_probe.loft` with `tagvar.py RT` (today's
  bucket, the rebuild re-hashing each text key: the re-hash alone, before any narrow gain): fill
  +7 / +13 / +22 % at 8,100 / 65,000 / 114,000 entries, lookups unchanged — over budget, so a
  table with a text key part keeps 8-byte buckets.  `churn_probe.loft` (a table held at n while
  keys are removed and added, every rebuild finding tombstones): N2 −16 to −19 %, N3 (the live
  entries read in insertion order after one pass over the buckets) −16 to −18 % — one in-order
  loop serves every rebuild.  Every check matched its hand value on every unit.
  The design, as written before it ran:  `tagvar.py` extended to a text key and to a rebuild
  after removals (the live insertion numbers found by one pass over the buckets, the keys then
  read in insertion order).  It fails if either costs more than 5 % against today; a text-key
  rebuild over budget would keep text-keyed tables at 8 bytes, a layout choice per table.
- **P4b + P4c — both runtimes and the image (M).**  The 4-byte bucket behind a header flag
  (`hash::NARROW`) in `src/hash.rs` and `src/c/loft_hash.h`, with the rebuild reading keys and
  `LOFT_NO_HASH_NARROW` keeping rebuilt tables at 8 bytes; placement `HASH` 5, both gates reading
  `2`–`4` as written.  **Merged against the plan as written:** P4b was to save a narrow table as
  an 8-byte one, but an image is the store's bytes, so that meant a widening pass on save that
  P4c would delete — and a `HASH` 4 build reads a narrow header as 8-byte buckets, so the token
  had to move the moment a narrow table could be saved.  Red on its own: the Col-Inline suite
  cells under both values of the switch, `LOFT_KEYED_VERIFY` (the typed walks against the
  general one), the image round trip across backends, the golden sets `h4` (read as written)
  and `h5` (written now), and a matrix cell that fails when the tag byte is dropped.
- **P4d — the crossing pass.**  P3's cells under the new switch, plus the 2^24 boundary (a table
  rebuilt into 8-byte buckets as it grows past it) and text keys.

### Documentation

- `formal/collections.md` `(Col-Inline)`, `(Col-Layouts)` (a fourth layout, its switch);
  `formal/structures.md` `(S-Inline)` (the bucket's two fields) — d2d9f35082;
- `DATABASE_INDEXES.md` (the hash layouts), `BOTH_BACKEND_RUNTIME_SWITCHES.md`
  (`LOFT_NO_HASH_NARROW`) — d2d9f35082;
- `bench/portal/analysis/keyed.md` (the narrow-tag row moves from "What is left" to what P4
  bought), `CHANGELOG.md` (a smaller, faster large hash) — 8d06f7af1c;
- the switch-ab workflow's switch list, `RULE_CROSSINGS-history.md` — the P4d commit.

## See also

- [`probes/`](probes/): `densevar.py` and `loadvar.py` write the patched units of the design
  probe; `load_probe.loft` measures fill, hit, miss and remove per load; `build_index.loft` and
  `build_index.rs` are the routine and its twin.  To rerun one, emit the unit with
  `LOFT_RELEASE_PASS_PROBE=1 loft --emit-c <unit.c> <prog.loft>`, patch it with
  `densevar.py <unit.c> <out.c>`, and build with `cc -std=c11 -O3 … -lm -ldl -pthread`.
  `tagvar.py W|N|N2` writes P4's variants the same way (W: today's bucket with the tight
  lookup loop alone; N: the 4-byte bucket; N2: N re-hashing in insertion order), and
  `build_index_check.loft` reads `build_index`'s table back key by key.
- [PERFORMANCE.md § Finding what made a routine slower](../../PERFORMANCE.md).
