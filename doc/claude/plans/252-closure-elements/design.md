<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 252 — the design, as small safe steps

The companion of [README.md](README.md): what each step changes, where, why it cannot break a
program that compiles today, and what reads red when it is done wrong.  The steps are
ordered so that every one lands behind the switch of S1 until S10 flips the default; until
then nothing a program sees changes, and each step's guard runs with the switch on.  The
switch is scaffolding: S13 removes it, S14 brings the struct field onto the same table, so the feature is refused today, on by a bisect switch
only while the crossing pass runs, and ordinary functionality with no flag at the end.

- [The one sentence per fact](#the-one-sentence-per-fact)
- [The steps](#the-steps)
- [The fan-out lists](#the-fan-out-lists)
- [What stays refused](#what-stays-refused)

## The one sentence per fact

The facts the feature introduces, each with ONE home every path consults (README § The
design; [plans/README.md § The composition axes](../README.md)):

| fact | home | today |
|---|---|---|
| which lambdas a fn type may hold as an element | `Data::elem_lambdas(fn_type_key) -> &[u32]` (new), filled in pass 1 | nothing: the shape is refused |
| whether a fn type's element is 4 or 8 bytes | `Parser::get_type` (`src/parser/vectors.rs:10787`), the one site that maps `Type::Function` to a store type for an element | always `database.int(0, false)` |
| the store part of an 8-byte element | `Parts::FnRec(table)` (new, `src/database/mod.rs:219`), a sibling of `ChildRec(u16)` (264) | — |
| a closure record's type from a function id | the `FnRec` table, read as `Parts::Enum`'s `values[tag]` is (`src/database/allocation.rs:641`) | `assigned_lambda_d_nr`, one lambda per field (`src/typedef.rs:1593`) |
| how a closure is written into an 8-byte slot | `emit_fn_ref_field_write` (`src/parser/closures.rs:109`), generalised from a field to a slot | field only |
| how an 8-byte slot is read for a call | `read_fn_ref_split` (`src/parser/members.rs:831`) | field only; an element reads through `get_val`'s 4-byte arm |
| what a `par` worker may hold | the refusal `par_vec_of_capturing_fns_t4` guards (`tests/threading_chars.rs:872`) | every capturing element |

## The steps

Each step: **change**, **safe because**, **red when**.  Sizes are effort letters.  A step
lands with its loft-in-loft twin (S9 names them) or not at all, and the twin comes FIRST
(owner, 2026-12-24): each step is written in `selfhost/` and `lib/loft_*` and checked on its
cells with `selfhost/bench/lil_check.py`, then the Rust follows in the same work.

### S0 — the probe matrix, no code (XS)

**Change.**  `probes/` beside this file: one `.loft` per cell of README § Composition matrix,
header `// EXPECT: <last stdout line>` or `// EXPECT: error: <text>`, run with the P3 runner
(`doc/claude/plans/236-feature-crossings/probes/p3-field-links/run_probes.sh probes/`), which
also reads the static store checker's verdict.  Store counts by
`LOFT_ALLOC_SITES=1 loft --interpret <cell>`.
**Safe because** nothing is built.  **Red when** a cell today answers anything but the one
refusal (`refuse_capturing_closure_in_collection`, `src/parser/vectors.rs:8483`): that cell is
a defect to file first, not a cell of this plan.

### S1 — the opt-in switch and the pass-1 table (S)

**Change.**  `LOFT_CLOSURE_ELEMENTS=1` (opt-in, both backends, parse time; registered in
`doc/claude/BOTH_BACKEND_SWITCHES.md`; read through `crate::env_once!` as the switches at
`src/parser/vectors.rs:3851` are).  With it set, the two refusal callers skip the refusal:
the literal (`src/parser/collections.rs:2614`, `elem_capturing_lambda ||
fn_ref_source_captures`) and the element assignment (`src/parser/vectors.rs:8285`).  In BOTH
passes those sites record `(fn type key, lambda d_nr)` into `Data::elem_lambdas`, keyed by
the fn type's signature text (`Type::source_name`), the way `set_field_check` records
`assigned_lambda_d_nr` in pass 1 so `typedef.rs` can lay the field out.  A local or a call
as the source records nothing and stays refused (§ What stays refused).
**Safe because** with the switch off nothing changes; with it on the program compiles to the
OLD 4-byte element and is WRONG at run time (the closure half is dropped), which is why the
switch is opt-in and every S1–S9 guard sets it.  **Red when** a `tests/closure_matrix.rs`
cell with the switch on does not list the B1 lambdas in the table (`LOFT_LOG=static` prints
`Data::elem_lambdas` beside the definitions), or a cell with it off stops being refused.

### S2 — the store part, no producer (S)

**Change.**  `Parts::FnRec(Vec<(u32, u16)>)` in `src/database/mod.rs:219`: function id to
closure-record type, 8 bytes, alignment 4.  Constructor `Stores::fn_rec(table)` beside
`child_rec` (`src/database/types.rs:1867`) and `enumerate` (2486); its name
`fnrec<…>` beside `childrec<>` (2977); `LayoutNode::FnRec` beside `ChildRec`
(`src/database/descriptor.rs:213`); the three type-walks that take a `ChildRec`'s content
take each table entry's: `tree_moves_whole` (`allocation.rs:1360`), `type_has_tree` (6121),
`type_is_compactable` (6312); `types.rs:2852` (`refs.push`) and `3910`.
**Safe because** no program registers one yet.  **Red when** `tests/layout_golden.rs`
changes (it must not), or a unit test registering `fn_rec` with two entries reads a size
other than 8 or an alignment other than 4.

### S3 — the element width (S)

**Change.**  `Parser::get_type` (`src/parser/vectors.rs:10787`): for a `Type::Function`
whose `elem_lambdas` is non-empty, answer `database.fn_rec(table)` with each lambda's
`closure_record().known_type()` (filled by `fill_database` as `typedef.rs:1620` fills a
field's), else `database.int(0, false)` as today.  Every one of the fifteen
`database.vector(…)` sites in `src/parser/` reaches an element type through `get_type` or
a known type, so this is the one edit; the DATABASE.md gotcha (§ Narrow vector content) is
checked by grepping them once.
**Safe because** the table is empty for every program that compiles today, so every layout
is unchanged; `tests/layout_golden.rs` says so.  **Red when** under the switch a B1 program's
`layout_golden` row for `vector<fn(integer) -> integer>` is not `fnrec` of 8 bytes with two
entries, or any row of a program without the switch moves.

### S4 — the literal, built in place, interpreter (M)

**Change.**  The literal's element path for a fn type (`src/parser/collections.rs`, the
`fn_number_write(at, 0, code)` lowering the loft-in-loft twin names at
`selfhost/src/el_ex_literal.loft:2050`): when the element part is `FnRec`, the append pushes
an 8-byte slot and the element is written by `emit_fn_ref_field_write`
(`src/parser/closures.rs:109`) with the slot as its host: `ref_code` the element's reference
(`Value::Var(elm)`), `pos_val` 0, and the in-place build at `pos + 4` through
`OpChildRec(field, kt)` (`Stores::new_child_rec`, `src/database/structures.rs:1967`).  The
writer's two field-only reads, `fn_ref_field_is_split(d_nr, f_nr)` (`members.rs:817`) and
`data.def(d_nr).attributes()`, move behind a `ClosureSlot { host, pos, split, kt }` the field
and the element both build, so the writer has one body.  A non-capturing lambda in the same
literal writes its id and leaves the child word 0, which the cascade already reads as
absence (`allocation.rs:621`, `cur != 0`).
**Safe because** only an `FnRec` element reaches the new branch, and only under the switch.
**Red when** B1 under the switch on `--interpret` does not print 33, or
`LOFT_ALLOC_SITES=1` shows more than ONE store for the vector and its two closures, or a
literal mixing a capturing and a non-capturing lambda crashes at the non-capturing call.

### S5 — the read and the call through an element, interpreter (S)

**Change.**  `get_val`'s fn-ref arm for an element whose part is `FnRec` takes the split
read `read_fn_ref_split` (`src/parser/members.rs:831`: `OpGetInt4` at `pos`,
`OpRefFromChildRec(OpGetField(pos + 4))`), which fills the 20-byte stack slot
`fn_call_ref_to` reads (`src/state/mod.rs:1376`, bytes 8..20 the closure's `DbRef`).  The
loop variable of `for f in steps` is such a read (`PROBLEMS.md` @P343 is the precedent for
this path mis-dispatching).  `fn_call_ref_to` itself does not change.
**Safe because** a 4-byte element keeps its arm.  **Red when** the call axis cells
(called, called twice, called through the loop variable, called through a copy of the
element into a local) answer wrong, or `introspect` of a field call and an element call
differ in more than the slot read.

### S6 — the cascade: walk, copy, free, interpreter (M)

**Change.**  A `Parts::FnRec` arm beside each `Parts::ChildRec` arm of
`src/database/allocation.rs` (the list below): read the function id at `pos`, look its type
up in the table (an id not in the table is a `ChildRec` whose content is unknown: refuse
with the id, never guess), then do what the `ChildRec` arm does at `pos + 4`.  The store
records (`doc/claude/STORE_RECORDS.md`) gain the element record's creation (S4), its uses
(S5) and its ends (overwrite, removal, the vector's release); the static checker
(`src/ownership_cfg.rs`, `src/scope_check.rs`) reads them.
**Safe because** no `FnRec` part exists without the switch.  **Red when** a life-axis cell
leaks under `LOFT_STRICT_STORES=1`, the vector copy does not answer from both copies with
`LOFT_POISON=1`, overwriting an element does not release the old record (store records show
it; `scripts/own_sweep.py --cell <cell>` reads CAUGHT with the cure off), or a function id
outside the table reaches the walk silently.

### S7 — the element assignment and the append (S)

**Change.**  `fn_ref_slot_set` (`src/parser/vectors.rs:8262`, the four-byte writer with the
refusal at 8285) takes the `ClosureSlot` writer of S4 when the part is `FnRec`, with the
displaced record released as a field's is (`FN_FIELD_REPLACE`, `fn_field_displaces`,
`src/parser/closures.rs:150`).  `v += [|x| {…}]` is the literal path of S4 appended.
**Safe because** the 4-byte slot keeps `OpSetInt4`.  **Red when** B2 of the OCaml bar,
written as `hash<Handler[name]>` with capturing lambdas assigned to its fn field, or
`steps[0] = |x| { x + k }` over an existing element, answers wrong or leaks the displaced
record.

### S8 — the C backend (M)

**Change.**  A type-descriptor kind `LOFT_T_FNREC` beside `LOFT_T_CHILD`
(`src/c/loft_rt.h:4729`), the table emitted as a static array per type by
`src/c/mod.rs:1658` (the `{ LOFT_T_CHILD, size, c, 0, 0, 0 }` row); each C walk that has a
`LOFT_T_CHILD` case takes the `FNREC` case as "read the id, look up, then `CHILD` at +4":
`loft_rt.h:4970`, `5142`, `loft_image.h:187`, `228`, `285`, `405`, `1181`, `2188`,
`loft_io.h:909`; the generator's `ChildRec` sites take a sibling: `src/c/mod.rs:1457`,
`1509`, `1552`, `7040`, `src/c/eq.rs:42`, `185`, `src/c/parse.rs:61`, `93`, `269`,
`src/c/show.rs:44`, `61`, `123`, `303`, `404`, `src/c/deliver.rs:162`.  The ops S4 and S5
emit already have C bodies (`OpChildRec`, `OpRefFromChildRec` in `src/c/body.rs:13484`;
`loft_new_child_rec`, `loft_ref_from_child_rec` in `src/c/loft_keyed.h:1104`, `1141`).
**Safe because** the C unit of a program without an `FnRec` type is byte-identical before
and after (the `cgen_survey.py --check` baseline says so).  **Red when** any S4–S7 cell
differs between `--interpret` and `--native`, or `selfhost/bench/cgen_survey.py --check`
reports a changed unit for a program this plan does not touch.

### S9 — the loft-in-loft twins (M)

**Change.**  Not a step after the others but the first half of each: every step above is
written here first and in Rust second, so this list is where S1–S8 and S11–S14 begin. `lib/loft_ir` gains `PtFnRec` beside `PtChildRec`
(`ir.loft:485`; `ptypes.loft:54`, `128`, `296` with a `P_FNREC` beside `P_CHILD = 16` at
17; `eq.loft:51`, `263`; `show.loft:60`, `186`, `492`; `types.loft:119`, `309`, `530`);
`lib/loft_cgen` the descriptor row (`cgen_parse.loft:317`) and the ops (`cgen_ref.loft:1383`);
`lib/loft_vm` the child-record ops' table lookup; the front end's twins of S1, S4 and S7 at
`selfhost/src/el_ex_literal.loft:2050` and `el_ex_object.loft:1012`
(`CAPTURING_IN_COLLECTION`, `fn_ref_source_captures`).
**Safe because** each twin lands with its Rust step, written first, and both are compared on
the same cells.
**Red when** `python3 selfhost/bench/lil_check.py <cell>` does not read `agree` and `pass`
for both halves on every cell of S0, or `selfhost/bench/loft_in_loft.fails.tsv` grows.

### S10 — the default flips (S)

**Change.**  The switch becomes `LOFT_NO_CLOSURE_ELEMENTS=1` (the bisect form, default on,
kept only until S13); the refusal's one home (`vectors.rs:8483`) keeps only the local and call sources, with the
field's cure text (`FN_FIELD_CURE`, `closures.rs:20`) adapted to the element;
`tests/parse_errors.rs:3035` (`gh247_*`) asserts the narrowed refusal;
`tests/threading_chars.rs:872` asserts that a WRITING closure under `par` is still refused
and a reading one runs; `tests/layout_golden.rs` is re-blessed with the `fnrec` rows
(`LOFT_BLESS_LAYOUT=1`), each row read before blessing; `make surface-gen` if S4 added an
op.  `@C116` is reopened and rewritten, `@C75`'s collection clause struck
(`doc/claude/DESIGN_DECISIONS_OWNERSHIP.md:55`), with the records in `-history.md`.
**Safe because** every cell is green on both backends and in loft-in-loft before the flip.
**Red when** `make ci`'s PR gate or the language suite shows a program that compiled before
and does not now (the only such program is one that depended on the refusal's text).

### S11 — a factory's closure placed in the collection (M)

**Change.**  `(R-Place)` (`formal/rewrites.md`; `src/scopes/placed_facts.rs:90`,
`leak_check.rs:544`) learns the element slot as a destination: a call whose result is a
closure appended to or assigned into an `FnRec` element gets `OpPlaceRecord(host, tp)` in the
collection's store, and the call-source refusal of S1 is lifted for that shape only.  The
rewrite logs its reason (`REWRITE_REASONS.md`; `make reason-census ARGS=--owed` first).
**Safe because** a call source not placed stays refused.  **Red when** `steps += [mk(3)]`
shows two stores under `LOFT_ALLOC_SITES=1`, or the reason log does not name the element.

### S12 — every other holder in a collection (M)

**Change.**  The general case of README § The design, point 0, applied to each holder that
can be a collection's element or part of one.  One mechanism: S6's walk already releases an
`FnRec` element's child record, so a record that CONTAINS such slots needs only its own
cascade to reach them.
- A **struct row** (`vector<Stepper>`, `hash<Row[key]>`, `sorted`, every keyed collection):
  the element cascade runs `cascade_fn_fields` (`src/parser/definitions.rs:11291`) for each
  element as a struct variable's release does; `@C75`'s collection clause is removed.
- A **tuple element** (`vector<(text, fn)>`): the tuple builder's `OpChildRecInPlace` path
  (`src/parser/fields.rs:3275`) writes the member into the element's record; the defect of
  README § The other holders (a capturing member answers `null`, loft#2959) is fixed BEFORE
  this, as S0's rule says, since it is a wrong answer today and not a refusal.
- An **enum variant** with a fn field as an element: the variant's payload walk
  (`allocation.rs:641`) reaches the slot; nothing to add once the struct row works.
- **Width 32** (`@PLN214`): the id stays 4 bytes and the child word 4; nothing changes.
**Safe because** no record layout changes: only the cascade and the refusals.  **Red when**
a holder cell releases a capture twice or never (`LOFT_STRICT_STORES=1`, the store records),
or `LOFT_ALLOC_SITES=1` shows a second store for any row.

### S13 — the flags removed (XS)

**Change.**  Once the crossing pass (README P8) is green: `LOFT_NO_CLOSURE_ELEMENTS` and
every test of it go; the line in `doc/claude/BOTH_BACKEND_SWITCHES.md` goes; the parser
sites of S1, S4 and S7 lose their switch branch so one code path remains; the refusal keeps
only the local and call sources (§ What stays refused) and its text names no switch.  A
capturing closure in a collection is then ordinary functionality, as a closure in a struct
field is today: no flag, no option, nothing to read in `--help`.
**Safe because** the switch's on-path is what S10 made the default and S0–S12 proved; the
off-path it deletes is the refusal, which the crossing pass ran once more as the switch's
own cell.  **Red when** `grep -rn CLOSURE_ELEMENTS src/ lib/ selfhost/ tests/ doc/` finds
anything but this plan's record, or a cell of S0 changes its answer after the deletion.

### S14 — the struct field joins the table (S)

**Change.**  The field's own type source goes: `assigned_lambda_d_nr` (`src/parser/
closures.rs:842`, `1097`; `collections.rs:2571`), the pass-1 half of `fn_ref_field_is_split`
(`src/parser/members.rs:817`) and the `<attr>__closure_rec` registration at
`src/typedef.rs:1593–1625` read the same `Data::elem_lambdas` table S1 fills, keyed by the
field's fn type, and the field's child part becomes `Parts::FnRec` as the element's is.  One
holder, one layout, one writer (S4), one reader (S5), one walk (S6).
**Safe because** the field answers right today for several shapes, so the table only names
what the record already is.  **Red when** any field cell of `tests/closure_matrix.rs`,
`tests/mut_closure_matrix.rs` or `tests/closure_cell_ownership.rs` changes its answer, or
`introspect` of a field write and an element write differ in more than the host.

## The fan-out lists

The `Parts::ChildRec` arms each step adds a sibling to, so none is missed:

- `src/database/allocation.rs`: 273, 621 (the owned-child walk), 722, 1360, 1605, 4339
  (`copy_claims`), 4471, 4569 (`remove_claims`), 4814, 5375, 6121, 6240, 6312.
- `src/database/types.rs`: 979, 1861–1877 (the constructor), 2852, 2977, 3910;
  `structures.rs`: 1873, 1893, 1967, 3901, 3909, 4700, 4717; `descriptor.rs`: 213, 422.
- `src/c/`: the list in S8.
- `lib/loft_ir`, `lib/loft_cgen`, `lib/loft_vm`, `selfhost/src`: the list in S9.

A sibling added to one list and not another is what `tests/layout_descriptor.rs` and the
C `--check` baseline catch; the lists are here so the grep has a count to match.

## What stays refused

- **A local holding a closure** (`f = |x| {…}; steps += [f]`), with the cure: write the
  lambda at the element, or let a call answer it.  Its record has a home; a move is a copy.
- **A call's closure before S11**, and after S11 any call `(R-Place)` cannot place (two
  destinations, a path that keeps it elsewhere).
- **A writing closure under `par`**: the worker's read-only store refuses the write today
  and keeps refusing it.
- **A function id outside the table** reaching the walk: refused by name, never read as a
  record of a guessed type.
