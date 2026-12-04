<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN238 — dense inline hash tables

Issue: [loft-lang/plans#238](https://github.com/loft-lang/plans/issues/238).

## Status

ACTIVE — P1 and P2 are built and validated; P3 is open.  P2 measured C `hash_remove` −8.7 %
against the build before P1 (P1 alone −1.4 %), 1.61× → 1.47× Rust.  P1 measured
`build_index` 6.94 → 5.32 ms compiled (3.62× → 2.80× Rust), `field_add_cell` −7 %, and no
routine slower, every hash the twin's ([keyed.md § What the dense inline table
bought](../../../../bench/portal/analysis/keyed.md)).  The probes
and the scripts that make them are in [`probes/`](probes/).

## Goal

An inline hash table (`(Col-Inline)`) keeps its entries in a dense area in insertion order,
and each bucket names its entry by the insertion number it already stores.  An empty bucket
then costs its 8-byte slot and no entry space.  This holds on both backends, in memory and
in a store image.

- **Effort:** M overall (P1 M, P2 S, P3 S)
- **Design:** ~ — the layout is probed; the open questions below are the rest

## Why — the evidence

`gridmesh::build_index` fills a `hash<CellRef[ck]>` of 100,000 entries (`CellRef` is two
`integer` fields, a 16-byte entry).  It runs as many instructions as its Rust twin but is
1.4× (inlined) to 2.5× (out of line) slower.  The difference is memory:

| | loft today | Rust (hashbrown) |
|---|---|---|
| table | 262,144 buckets × (8 B bucket + 16 B entry) = 6.0 MB | ~2.1 MB |
| L2 misses per insert | 0.71 | 0.03 |
| L3 misses per insert | 0.16 | 0.00 |

The core's L2 is 2 MB, so Rust's table fits and loft's does not.  While loft's table still
fits (30,000 entries, 1.9 MB), loft is 1.8× faster than Rust.  The table is 38 % full, so
most of the 6 MB is the entry space of empty buckets: today an entry sits at its bucket's
position (`ent0 + at × stride`).

**A higher load limit is not the cure** (`is_full` in `src/hash.rs` rebuilds at half full).
Each limit at its fullest point, absent-key lookups in ns:

| load limit | miss (in cache) | miss after removing half | keyed `hash_find` | `build_index` |
|---|---|---|---|---|
| 0.5 (today) | 20 | 23 | — | — |
| 0.75 | 29 | 44 | +42 % | +18 % |
| 7/8 | 46 | 90 | +37 % | −19 % |

A miss walks to the first empty bucket, through every tombstone a removal left, so a fuller
table costs every lookup-heavy routine to help one fill-heavy one.  The `is_full` comment
gives "no fingerprint to reject on" as the reason; the table now carries a 32-bit tag, and
the walk length is the reason that still holds.

**Gap filling is not the cure either.**  `calc::calculate_positions` fills holes inside a
record, but the waste is the empty buckets, not holes in a slot: `CellRef` has none, and an
interleaved bucket-plus-entry slot stays 24 bytes.  Interleaving would also make a miss walk
read 24 bytes per bucket instead of 8.

### The dense probe

`probes/densevar.py` patches an emitted unit:
- an entry lives at `seq − 1`, where `seq` is the insertion number the bucket's first word
  already holds (`LOFT_AR_NEXT_FLD` counts it);
- the entries area is half the bucket count, which the 0.5 limit guarantees is enough;
- a rebuild with no removal since the last one moves the entry block in one copy and
  re-files only the buckets;
- a rebuild after removals compacts the entries and renumbers them in insertion order;
- a removal finds its bucket by walking the key's hash sequence.

Medians of three runs, interleaved on one core, against today's layout:

| routine | today | dense |
|---|---|---|
| `build_index` table | 6.0 MB | 4.0 MB |
| `build_index`, out of line | 7.44 ms | 5.70 ms |
| `build_index`, inlined | 4.01–4.22 ms | 3.36–3.53 ms (Rust 2.96–3.00) |
| gridmesh `build_index` | 7.44 ms | 6.01 ms (−19 %) |
| gridmesh `field_add_cell` | 5.75 ms | 5.27 ms (−8 %) |
| keyed `hash_fill` | 208 µs | 193 µs (−7 %) |
| hit at 98,000–114,000 entries | 42–44 ns | 24 ns |
| absent-key lookup, every size, before and after removals | 18–31 ns | the same |
| fill, every size | 34–49 ns | 32–43 ns |
| removal, 8,100–14,300 entries | 29–30 ns | 31–33 ns |
| gridmesh `collect_dirty_inputs` | 2.94 ms | 3.15 ms (+7 %) |

Every other keyed and gridmesh row is within ±3 %.
- **Removal** pays one extra SipHash in the probe; P2 removes it.
- **`collect_dirty_inputs`** runs equal instructions with fewer misses (L2 misses 40 → 14
  samples) but 12 % more cycles: code placement, not the layout.

## Composition matrix — Stage A

The axes the layout touches, each crossed on both backends before P1 closes:

| axis | values |
|---|---|
| entry stride | 8, 16, 48+ (a record with a vector field), a text key |
| removal pattern | none, half, churn (add/remove repeatedly at a steady size) |
| growth | from empty, from a `reserve`, a reserve smaller than the fill |
| live views | a scratch view across a growth (`loft_replace_in_scratches`) |
| demotion | a record the table did not stage (`(Col-Group)` sibling view) → tagged layout |
| load limit | 0.5, the `LOFT_NO_HALF_LOAD` 0.75 switch |
| image | written and read by the new build; an older (`HASH` 3) store read by it; the paged reader |
| order | iteration in key order, `copy_claims` in storage order |

## Phases

| phase | effort | what | goes red when |
|---|---|---|---|
| P1 | M | the dense layout in `src/hash.rs` and `src/c/loft_hash.h`, the image writer and both readers (`loft_image.h`, `loft_paged_load.h`, `src/paged_reader.rs`); the placement `HASH` token bumped, an older store's inline tables moved on load; `(Col-Inline)` reworded | a hash suite cell, a store round-trip test or a lane hash differs on either backend; a row misses the probe's number |
| P2 | S | removal handed its bucket by the lookup that found the entry | keyed `hash_remove` and the probe's small-table removals stay above today's cost |
| P3 | S | the crossing pass, probes in `probes/` | any matrix cell, or an outside idiom, answers differently on one backend |

P1's guards: the hash cells and the store suite on both backends; the golden set
`h4-i2-r1-t2` beside the `h3` sets (`golden-images-{whole,paged}.loft`); the token-3 image
`inline-removed-h3` read through a layout upgrade (`store_upgrade.rs`
`cell_an_older_inline_hash_upgrades`, falsified per backend); the placement pins in
`layout_golden.rs`.

P1 is one phase because the in-memory layout, the image writer and the readers share the
definition of where an entry lives: splitting them leaves a build that writes images it
cannot read.

## Open design questions

1. **Removal's bucket** — settled in P2: the lookup hands it over where one route does both.
   The census of removal routes:

   | route | knows the bucket | removal |
   |---|---|---|
   | C `h[k] = null`, one integer key (`loft_hash_remove_i64`, the handle form falls back to it) | its own walk | the bucket tombstoned where found (`loft_h_inline_tomb`) |
   | C `h[k] = null`, a compound or text key; a removal inside a walk; an insert displacing its key | no, handed a record | the key's digest walked again |
   | the interpreter, every route | no: lookup and removal are separate operations | the key's digest walked again |

   The interpreter's routes stay: a typed removal there would be a fused op.  A back-index
   per entry (4 bytes) is not built; the routes left pay one digest per removal.
2. **The entries area's size** — settled in P1: `hash::inline_capacity` (⌈count / 2⌉) is
   the one answer to "how many entries before a rebuild", and the sizing and the fullness
   check (`inline_full`) both call it.  `LOFT_NO_HALF_LOAD` keeps applying to arena tables
   only: an inline table at three quarters would need a larger entry area for a policy the
   measurements above reject.
3. **An older store** — settled in P1: converted on load.  A whole-image load and an upgrade
   make each older inline table dense (`inline_densify`, the C `loft_h_inline_densify`); a
   paged read reads it in place, telling the two apart by the header's `DENSE` bit.  Both
   gates read a `HASH` 2 or 3 part as this build's (`placement::read_as_own`,
   `loft_hash_read_as_own`).
4. **The bucket's tag width.**  With entries dense, the bucket array is the whole sparse
   part (2 MB at 262,144 buckets).  A narrower tag would shrink it further but rejects
   fewer wrong buckets.  Measure only after P1.

## Cross-arc dependencies

- [`@PLN210`](../210-c-worst-to-2x/README.md) — `build_index` is one of the worst C
  routines; this plan is its mechanism.
- `@C152` (hash layouts side by side), `@C105` (inline tables), `@C154` (an image carries
  the whole record).

## Documentation

- DONE (P1) `doc/claude/formal/collections.md` `(Col-Inline)`, `structures.md` `(S-Inline)`
  and `S-Hash`'s soundness clause.
- DONE (P1) `src/placement.rs` `HASH` / `HASH_READS` and their doc comment; `PLACEMENT.md`
  does not name the layout.
- DONE (P1) `src/hash.rs` `is_full`: the load limit's measured reason;
  `DATABASE_INDEXES.md` and `BOTH_BACKEND_RUNTIME_SWITCHES.md` (`LOFT_NO_HALF_LOAD` is
  interpreter-only and arena-only).
- DONE (P1) `bench/portal/analysis/keyed.md`: the load-limit and dense measurements.
- DONE (P1) `CHANGELOG.md`; `COMPATIBILITY.md` rule 4 already states what holds (older
  stores read, an older loft refuses a newer one).  The PR carries `freeze:broken`.

## See also

- [`probes/`](probes/):
  - `densevar.py` and `loadvar.py` write the patched units;
  - `load_probe.loft` measures fill, hit, miss and remove per load;
  - `build_index.loft` and `build_index.rs` are the routine and its twin.
- To rerun a probe, emit the unit with `LOFT_RELEASE_PASS_PROBE=1 loft --emit-c <unit.c>
  <prog.loft>`, patch it with `densevar.py <unit.c> <out.c>`, and build with
  `cc -std=c11 -O3 … -lm -ldl -pthread`.
- [PERFORMANCE.md § Finding what made a routine slower](../../PERFORMANCE.md).
