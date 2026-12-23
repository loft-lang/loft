<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 252 — Closures as collection elements, the record built where the element lives

Tracked as [loft-lang/plans#252](https://github.com/loft-lang/plans/issues/252) (`@PLN252`).

## Status

**Open — design ready, nothing built.**  Today a `vector<fn(…)>` and every keyed collection
over a fn type refuse a capturing closure at the literal and at an element assignment
(`@C116`, `Parser::refuse_capturing_closure_in_collection`), and a struct carrying a closure
is refused as an element the same way (`@C75`'s collection clause, loft#318).  A struct FIELD
holds a capturing closure as a 4-byte function id beside a 4-byte child record co-located in
the host's store, built in place by `OpChildRec`; measured at `main @ 4f8ea80fb`, a struct
with such a field is one store.  This plan gives a collection element that layout.  It waits
on the build of P17-R1 (`@PLN236`, *a written capture is a link*): an element closure that
writes a capture links to the frame's variable exactly as a field's does, so the rule it
rests on must be built first.  The owner's condition (2026-12-22): **no capture data moves**
at creation, at a call, on growth or on sort; the one copy is the one `(B-Copy)` already
means by copying a vector.

## Goal

A capturing lambda written at a collection element, or answered by a call whose result lands
there, lives in the collection's store beside the element and is released with it, on both
backends and in loft-in-loft, with the element's layout and every copy and release stated in
`formal/layout.md` and `formal/closures.md`.

## Effort + design

- **Effort:** M (Rust) + M (the loft-in-loft twins: `lib/loft_ir`, `lib/loft_cgen`,
  `lib/loft_vm`, `selfhost/src/el_ex_*.loft`)
- **Design:** ✓ below, and step by step with code references in [design.md](design.md) (S0–S14; the sub-arcs map onto them: P0 = S0, P1 = S1–S3, P2 = S4–S5, P3 = S6, P4 = S5, P5 = S11, P6 = S12, P6b = S14, P7 = S9, the flip of the default S10 closes P2–P4, P9 = S13)
- **Last touched:** 2026-12-22

## The design, in the words a programmer predicts it with

0. **The general case: every fn-typed slot in a record is one holder.**  A struct field, a
   tuple member, an enum variant's field, a collection element and a field of a collection's
   row are the same thing: four bytes of function id, and where the program writes a
   capturing lambda at that slot, the closure record beside it in the record's own store,
   typed by the id.  Which holder a closure sits in never changes what it may capture, how it
   is called, or when its captures are released: the record lives and dies with the record
   that holds the slot.  Points 1–5 are this sentence applied to the collection element, the
   one holder that lacks it today; § The other holders lists the rest and what each gets.
1. **A collection element of a fn type is the struct field's layout**: the function id,
   and beside it the child record of the closure's captures, in the collection's own store
   (`formal/layout.md` L-Ref: *"4 bytes where it never does, 8 where it does"*, decided per
   fn TYPE for the whole program as `fn_ref_field_is_split` decides per field).
2. **The record is built where the element lives.**  A lambda written at a literal element
   or at an element assignment is built in place by the path `emit_fn_ref_field_write`
   takes for a field (`src/parser/closures.rs:109`): `OpChildRec` on the element's slot, the
   captures written straight into it, no frame record, no copy.  A call answering a closure
   into an element gets its return buffer claimed in the collection's store, `(R-Place)`
   (`formal/rewrites.md`).  A LOCAL already holding a closure is refused with the cure, as
   the field refuses it today (*"a closure held in a variable cannot be stored in a struct
   field"*): its record already has a home, and a move across stores is a copy.
3. **The child's type is chosen by the function id**, as a struct-enum's payload type is
   chosen by its discriminant in the owned-child walk (`src/database/allocation.rs`, the
   `Parts::Enum` arm reads the tag and picks `values[tag]`): a `Parts` entry for a fn type
   carries the table of lambdas that type ever holds in a collection, each with its closure
   record's type (`Data::def(lambda).closure_record()`).  The compiler knows the table; the
   run time reads it.
4. **What moves, and what does not:** a growing vector relocates its 8-byte elements and
   nothing else, the records being children of the store named by a stable record id; a sort
   moves the 8-byte elements; a call reads 8 bytes into the 20-byte stack slot (function id
   and the child's `DbRef`, as a field read does); removing or overwriting an element releases
   its record in place; a copy of the vector deep-copies elements and records, which is
   `(B-Copy)` for every vector of records already.  A captured HEAP value stays its own
   store, shared through the `DbRef` in the record, which is `(L-CapHeap)` and not layout.
5. **`par` over a collection whose closures write a capture stays refused**
   (`tests/threading_chars.rs::par_vec_of_capturing_fns_t4` turns from a refusal guard into
   a guard of that narrower refusal); `==` on two fn elements compares the function id and
   the records structurally, one sentence added beside `(L-Apply)`.

## The other holders

Every place a closure can live is the same shape: a 4-byte function id, and where the
program puts a capturing lambda there, the closure record co-located at the id's side,
typed from the id.  The vector element of this plan is the one holder that lacks it; the
rest hold it already in a narrower form or get it from the same steps
([design.md](design.md)).  Probed on both backends (`probes/holders/`):

| holder | today | after this plan |
|---|---|---|
| struct field | works; one `__closure_rec` child per field; lambdas of DIFFERENT capture shapes across instances and on reassignment answer right under strict stores | unchanged for the program; S4's one writer serves field and element, so the per-field `assigned_lambda_d_nr` can give way to the same table (a later XS) |
| tuple member | works (`OpChildRecInPlace`) | unchanged |
| enum variant field | works, called as `.step(…)` on the matched value; a pattern binding of it is refused (`@FR-L-FieldCall`) | unchanged |
| generic struct `Box<T>`, `T` a fn type | works | unchanged; `vector<T>` with `T` a fn type takes S3's width at instantiation |
| `vector<fn>` | refused (`@C116`) | THIS plan, S0–S13 |
| `vector<Struct>` with a capturing fn field, `hash<Row[key]>`, `sorted`, every keyed collection of such rows | refused (`@C75`'s collection clause); non-capturing rows work | S12: the row's child records live in the collection's store and S6's walk releases them; one step for all, since every collection names its content type through the same `database.vector(content)` family |
| `vector<(text, fn)>`, a tuple element holding a capturing lambda | **answers `null`, no diagnostic, both backends, on main** (loft#2959) (`probes/holders/v1_vector_of_tuple_fn.loft`); the non-capturing tuple answers right | a defect to file and fix first (S0's rule), then the S12 cascade covers the tuple's child records as a struct's |
| a closure under `par` | a writing one refused | unchanged |

## Composition matrix — Stage A

The axes this touches, each a `/tmp` probe on `--interpret` before P1, then graduated:

| axis | cells |
|---|---|
| collection kind | `vector`, a struct field holding one, `hash<Row[k]>` with a fn field in `Row`, `sorted`, a nested `vector<vector<fn…>>` |
| source of the closure | inline at a literal element, at `v[i] =`, at `v += [...]`, a call's result, a local (refused), a parameter (refused where the field refuses it) |
| capture kind | none, a scalar read, a scalar written (P17-R1: a link), a text, a struct, a vector, a fn-ref, two captures, a capture of a `&` parameter |
| the element's life | built, called, called twice, overwritten, removed, the vector copied then both called, the vector returned from the builder, dropped with the vector, moved into a struct field |
| width | a fn type with no capturing closure anywhere (4 bytes, unchanged layout), the same type capturing in one collection (8 bytes everywhere) |
| backend | `--interpret`, `--native`, loft-in-loft both halves |

Every cell asserts the value, the vector's length and no leak, hand-computed.

## Sub-arcs

| Item | Source | Verify | Status |
|---|---|---|---|
| **P0** — the probe matrix | this file § Composition matrix | every cell refused today with the one message; the matrix file exists before P1 | Open |
| **P1** — the `Parts` table and the element width | § The design 1, 3; `src/database/mod.rs:219` (`Parts`), `src/typedef.rs:1593` (the fn field's split registration), the fifteen `database.vector(…)` sites in `src/parser/` and `fill_database` | `layout_golden.rs`: a fn type capturing nowhere keeps 4 bytes; one capturing in a collection is 8 everywhere, the table listing each lambda's record type; `make surface-gen` clean | Open |
| **P2** — the inline lambda, built in place | § The design 2; `src/parser/closures.rs:109` generalised from a field position to an element slot; the two refusal callers `src/parser/collections.rs:2620` and `src/parser/vectors.rs:8285` | B1 and B2 of `doc/claude/bars/OCAML_BAR.md` pass as written, both backends; `LOFT_ALLOC_SITES=1` shows ONE store for the vector and its closures; the local-source cell still refused with its cure | Open |
| **P3** — the cascade: walk, copy, free | § The design 3, 4; `src/database/allocation.rs` `for_each_owned_child` (334), `copy_claims` (4239), `remove_claims` (4630); the C runtime's record walk (`src/c/mod.rs:1450`, `src/c/eq.rs:185`) | the life axis: overwrite and removal release the record (store records show it, `scripts/own_sweep.py` reads CAUGHT with the cure off), the vector copy answers from both copies, no leak under `LOFT_STRICT_STORES` | Open |
| **P4** — the call through an element | `src/state/mod.rs:1376` (`fn_call_ref_to`, the 20-byte slot), the C twin | the call axis on both backends; `introspect` of a field call and an element call differ only in the slot read | Open |
| **P5** — a factory's closure placed | `(R-Place)` in `formal/rewrites.md`; `src/scopes/` place returns | `steps += [mk(3)]` builds in the vector's store (one store, `LOFT_ALLOC_SITES=1`); the reason log of `R-Place` names the element destination (`make reason-census`) | Open |
| **P6** — every other holder in a collection (loft#318) | [design.md](design.md) S12: `@C75`'s collection clause; `cascade_fn_fields` (`src/parser/definitions.rs:11291`); the tuple element (`src/parser/fields.rs:3275`) | a `vector<Stepper>` with capturing fields, a `hash<Row[key]>` of such rows, a `vector<(text, fn)>` with a capturing member, an enum variant with one as an element: each answers right, releases once, one store each, both backends | Open |
| **P6b** — the struct field joins the table | [design.md](design.md) S14: `assigned_lambda_d_nr`, `fn_ref_field_is_split` (`src/parser/members.rs:817`), `src/typedef.rs:1593` | every field cell of `tests/closure_matrix.rs` unchanged; `introspect` of a field write and an element write differ only in the host | Open |
| **P7** — loft-in-loft twins | `selfhost/src/el_ex_object.loft:1012` (`CAPTURING_IN_COLLECTION`, `fn_ref_source_captures`), `el_ex_literal.loft:2056`, `lib/loft_ir/src/own.loft`, `lib/loft_cgen/src/cgen_deliver.loft` | `selfhost/bench/lil_check.py` on every new cell: both halves `agree` and `pass`; `loft_in_loft.fails.tsv` does not grow | Open |
| **P8** — the crossing pass | [STABILITY_METHOD.md § The feature crossing pass](../../STABILITY_METHOD.md) | `probes/` under this plan's directory once it has one: handler tables from Lua and OCaml idioms, an element closure inside a generator, under `par` (refused), in a library's `[c]` unit | Open |
| **P9** — the flags removed | [design.md](design.md) S13 | `grep -rn CLOSURE_ELEMENTS` finds only this plan; every S0 cell unchanged; the feature has no switch and the refusal no mention of one | Open |
| **P10** — documentation | § Documentation | every line marked with its commit | Open |

Each phase lands on both backends in one change, or not at all (`@C170`), and with its P7
twin, or not at all (CLAUDE.md § Every change is also made in loft-in-loft).

## Phase ordering

1. P0 first and alone: the matrix is the spec, and its cells today all read one refusal.
2. P1 then P2: the table without a producer is dead code, so P1's guard is the layout
   golden and P2 is the first green cell.  P3 and P4 follow in either order; P2's cells
   that call or drop an element are what P3 and P4 turn green.
3. P5 and P6 are independent of each other and both need P3; P6b needs P6 and is the
   last step before the flags go, so the field is never the one holder on an older layout.
4. P7 runs beside every phase, never after: a cell is committed only with its twin.
5. P8 before P9: the crossing pass runs with the bisect switch still there, as its own
   cell; P9 then removes the switch, and P10 writes the sentences P8 found.  The feature is
   refused until S10, switchable only between S10 and S13, and plain after.

## Open design questions

- **Does the field keep its one-lambda bookkeeping?**  Today `assigned_lambda_d_nr` names
  ONE lambda per field and the field still answers right for several shapes, so the record
  is typed by what was written, not by the attribute.  S14 puts the field on the table
  the element uses; until it lands the two holders have two type sources, which the design's
  one-home table says they should not.  Decided when S12's cells pass: unify, or record why
  the field's source is the same fact under another name.

1. **The local source.**  Ship with the refusal (the field's), and let `(R-Place)` later
   learn that a local used once as an element may be built in the collection's store from
   the start.  Decided here as the default; a consumer asking reopens it.
2. **The table's scope.**  Per fn type program-wide is the predictable sentence; a
   library's fn type crossing its boundary carries the table in its ABI, which `@PLN216`'s
   placement rules must see.  P1 states the boundary case or refuses it by name.
3. **`==` on fn elements**: id and record, structurally, or refused?  The default above is
   structural, matching `(H5)` of the OCaml bar for every other value.

## Cross-arc dependencies

- **`@PLN236` P17-R1** — a written capture is a link: 52 cells unbuilt at 2026-12-22;
  this plan's "scalar written" cells assume the built rule.
- **`@PLN221` slot matrix** — the element positions gain a filler (a capturing lambda) and
  the vector-of-fn slots; the rows are checked to FAIL on the build before P2.
- **`@PLN216` placement** — question 2 above.

## Documentation

- ✓ `doc/claude/formal/layout.md` L-Ref carries the general sentence (and `D-layout-13` the tuple deviation, loft#2959): a fn-typed slot in ANY
  record is 4 bytes, 8 where a capturing lambda is written at it, the record beside the id in
  the holder's store and typed by the id; the per-holder lines (field, tuple, element) cite
  it instead of stating it again.

- `doc/claude/DESIGN_DECISIONS*.md`: `@C116` reopened and rewritten to the new rule, the
  collection clause of `@C75` struck, each with the record in `-history.md`.
- `doc/claude/formal/closures.md` `(L-Escape)`: the collection sentence replaced; the `==`
  sentence beside `(L-Apply)`; `formal/layout.md` L-Ref: the element's 8-byte form and the
  table; `formal/rewrites.md` `(R-Place)`: the element destination named.
- `doc/claude/STORE_RECORDS.md`: the element record's creation, uses and ends; the static
  checker's new edge.
- `doc/claude/bars/OCAML_BAR.md` B1, B2 (and § Spellings) re-measured; `LUA_BAR.md` LC2;
  `doc/claude/SUBJECTS.md` the closures row.
- User docs: `LOFT.md`'s closures page, `tests/docs/26-closures.loft` (the paragraph that
  states the refusal), `cargo run --bin gendoc`; `DIAGNOSTICS.md`: the refusal's code
  narrowed to the local source; `WARNING_FIXES.md`.
- `CHANGELOG.md` (New); the `@F22` catalogue issue, then `make features-fetch && make
  features-gen`; the `loft-write` skill's closures section.
- `index/target_surface.json` if P1 adds an op (`make surface-gen`); `SLOT_MATRIX.md`'s
  reach ledger lines for loft#2957-adjacent rows this touches.

## See also

- [design.md](design.md) — the steps, each with its change, why it is safe and what reads red.
- `doc/claude/formal/closures.md`, `formal/layout.md`, `formal/rewrites.md` `(R-Place)`,
  `formal/heap.md` `(H-NewRec)`.
- `doc/claude/plans/236-feature-crossings/p17-closures.md` (P17-R1, the capture matrix).
- `doc/claude/bars/OCAML_BAR.md` § Tier B — the rows this plan turns.
- [loft-lang/plans#252](https://github.com/loft-lang/plans/issues/252); the refusal's
  source issue loft#247 and loft#1358 (`@C116`), loft#318 (structs as elements).
