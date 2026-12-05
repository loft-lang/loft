# C18 step 5c — a recursive `τ?` slot is a link word (handoff)

Handoff for the next session.  Branch `tuxedo-performance` (worktree `~/.cache/perf-rel/rw`),
head 0661d99459 on `origin/main` 02a0a66b3a.  Push with `git push origin HEAD:tuxedo-performance`;
never commit on `main`, open no PR (the merger takes this onto `tuxedo-work` once settled —
tell the session named `merger`, `bridge:session_015fP1u2cFLvMRd9zXGHH6Wd`).

## Goal

Get the `21_tree` routines back to 2026.12.0 speed without giving up any @C182 guarantee.

Since #2770 a recursive struct's `τ?` field links a 24-byte `__nullable<τ>` wrapper record
(a tag byte, then the node) instead of the 16-byte node (`Data::linked_tag_enabled`, off with
`LOFT_NO_LINKED_TAG=1`).  The wrapper costs 11–24 % on `tree_delete`, `list_ops`, `tree_insert`,
`tree_query`, `build_rec` (ship lane, `bench/portal/ab.py` against 2026.12.0).  With
`LOFT_NO_LINKED_TAG=1` every one is at or under the release.  The cost is the WRAPPER (minting
it, writing its tag, +30 % instructions / +8 % cycles), not the tag reads: a hand form that keeps
the wrapper but skips the tag reads gained only 1–3 %.

## The design

@C182 (rewritten in b9c834b161) now states only guarantees: a writable `-> &τ?` fills and
empties its slot through a call, a link and a function value alike; every place of one `τ?`
takes the same reads and writes; nothing is carried at run time.  The layout may store the slot
any way that keeps that.  Step 5c stores it as a **link word**:

- The place of a recursive `τ?` is a 4-byte link word, 0 when absent: a field (`t.left`, a
  holder's `h.u`) and a `vector<τ?>` element alike.  Read = `OpRefFromChildRec(slot)`; fill =
  `OpChildRecInPlace(slot, kt)` then the fields; empty = `OpSetChildRec(slot, OpNullRefSentinel(), kt)`.
- A writable `-> &τ?` of a recursive struct hands back the slot, by name and through a function
  value; the caller takes the step.  Decided from the signature (`Parser::link_slot_kt`), never
  from the exits (exits are known only in pass 2, after earlier callers were lowered).
- `-> &τ` and `-> const &τ?` keep handing back the record (the `__pv_` twin, `fn_value_def`):
  those may name a place that is missing or a non-null inline record.
- A struct-enum `E?` and a non-recursive `S?` keep their tagged forms (`enum_slot_form`,
  `tagged_slot_form`).

## Done (both commits pushed)

| commit | what |
|---|---|
| b9c834b161 | @C182 states guarantees only; `formal/layout.md (L-OutOfLine)` records today's wrapper |
| 0661d99459 | under `LOFT_NO_LINKED_TAG=1`: `link_slot_kt` / `link_slot_call` / `step_from_link_slot` in `src/parser/place_values.rs`; no twin for a recursive writable `-> &τ?`; the fn-value call sites in `control.rs` (`try_fn_ref_call`, the zero-argument path) take the step; the two place predicates (`members.rs::out_of_line_place`, `expressions.rs::child_rec_place`) read `link_slot_call`.  `Parser::fn_slot_type` is `pub(crate)` |

All of it is gated on `!linked_tag_enabled()`, so the default build emits what it did.

Measured after 0661d99459 (debug binary):
- place matrix with the wrapper (default): 270/270 on both backends;
- without it: every `child` and `tagged` cell passes on both backends (24 fnvalue cells checked
  by hand on both); the interpreter run is 9 not ok, all `elem` (native run not read);
- bind copies hold without the wrapper (`u = t.left`, `w = h.u`, `e = h.vs[0]`, both backends),
  so `@FR-B-Copy` needs no extra work.

## Left — in order

### 1. `vector<τ?>` of a recursive `τ` stores link words (the big step; owner's pick pending)

Without the wrapper the element is still an in-line tagged `__nullable<τ>` (24 bytes), so its
place is a record, not a link word.  Failing now (`LOFT_NO_LINKED_TAG=1`, interpreter):
`elem_place_fill/nullwrite`, `elem_placelink_fill/nullwrite`, `elem_fnvalue_fill/nullwrite`, and
— an interim regression of 0661d99459, since a function value now expects a link word —
`elem_fnvalue_read/fieldwrite/wholewrite`.  The suite cell
`binding/B-RefType-Return/a-writable-place-return-of-a-recursive-record-fills-and-empties-its-slot`
fails its four element/fn-value tests the same way, and SIGSEGVs on native.

Two forms were weighed; the owner had not chosen when this was written — ask first:

- **(recommended) an array of links, 0 = absent.**  Reuse `Parts::Array` (elements by record
  number, @C145; read with `OpVectorRef`, the slot is `OpGetVector(v, 4, i)`).  Work: every
  `Parts::Array` walker admits a 0 entry (≈86 sites: `src/database/{allocation,types,structures,
  format,search,io,snapshot,upgrade,descriptor}.rs`, `src/c/{show,eq,deliver,mod,parse}.rs`,
  `src/c/loft_rt.h`); the parse-time element spelling stops rewriting `vector<τ?>` to
  `vector<__nullable<τ>>` for a recursive `τ` (`Parser::e2_nullable_elem` →
  `typedef::nullable_vector_elem`, `expressions.rs` ≈9994; and the forward-ref resolver
  `copy_unknown_fields`); element read/write/append/null/iterate/format emitted for it.  Note
  P3-D20 already turns `vector<τ?>` into an array of `__nullable<τ>` when `τ` is a stored
  reference's target (`Stores::link_inline_holders`).
- **tag + link element.**  Lay `__nullable<τ>` for a recursive `τ` as [tag, payload id] by
  letting `Data::payload_has_home` admit it (it excludes `on_size_cycle` today) and give the
  place as the id word.  Catch: the tag and the id must agree on every write, so the one-home
  pair `Parser::emit_nullable_slot_write` / `emit_nullable_slot_read` (and `read_through_tag`)
  must derive the tag from the id for such a payload; a redundant byte stays in every element.

Then, in either form: a writable `-> &τ?` exit that names an element returns the element's link
word, and `declare_tagged_place_returns` sets `returned_ref_ool = true` for every recursive
writable `-> &τ?` from its signature (today it comes from the exits: `control.rs` ≈3757,
`has_ool_leaf`).

Scope check: no library (`~/workspace/loft-libs-*`) or consumer (moros, dryopea, crawler) uses a
`vector<τ?>` of a recursive `τ`; six suite cells do (`rules/layout/L-Null-Which/2609-…`,
`rules/binding/B-RefType-Return/a-place-return-through-a-function-value-names-the-child`,
`…/a-writable-place-return-of-a-recursive-record-fills-and-empties-its-slot`,
`rules/binding/B-OutOfLine/a-view-into-an-inline-nullable-field-across-its-write`,
`rules/binding/B-Ref-Uniform/a-link-to-a-nullable-slot-fills-and-empties-it`,
`rules/heap/H-LongRef/a-linked-type-held-inline-moves-out-with-its-holder`).

### 2. Make the link word the default and remove the wrapper

Flip `linked_tag_enabled()` and delete the wrapper path rather than keep a second form (no
permanent dual implementation).  The wrapper's sites cite `@C182` (`grep -rn C182 src`, 64):
`nullable_slots.rs` (`linked_tag_*`, `linked_tag_move_or_build`), `typedef.rs` ≈980,
`use_analysis.rs`, `copy_view.rs`, `c/show.rs`, `host_store.rs`, `scopes/disturbance.rs`,
`api_surface.rs`, `control.rs` (`ensure_linked_in_returns`), `members.rs` (the tag-read peel in
`out_of_line_place`).  The `LOFT_NO_LINKED_TAG` switch goes with it.

### 3. Verify, both backends

- place matrix: `LOFT=<binary> python3 doc/claude/plans/236-feature-crossings/probes/p2-recursive/place-matrix/place_matrix.py run [--native] [-v]` — want 270/270 each;
- the six suite cells above plus `@FR-B-Copy @FR-B-View @FR-B-OutOfLine @FR-B-RefType-Return
  @FR-B-Ref-Uniform @FR-L-OutOfLine @FR-L-Null-Which @FR-H-LongRef`:
  `make suite ARGS="--mode both-c @FR-…"`.  The suite pin checkout is
  `~/workspace/loft/.git/worktrees/rw/loft-suite-pin` (`python3 scripts/suite_pin.py`);
  **never touch `~/.cache/perf-rel/loft-suite`** (someone's staged work);
- `./scripts/find_problems.sh --changed`, then one `scripts/ci-run.sh start`;
- the tree bench: emit the ship unit before and after
  (`LOFT_RELEASE_PASS_PROBE=1 target/release/loft --emit-c X.c --path <root>/ bench/21_tree/bench.loft`,
  `bench/portal/hand_price_c.sh X.c binX`) and
  `python3 bench/portal/ab.py binOld binNew --routine tree_delete,list_ops,tree_insert,tree_query,build_rec`;
  record with `scripts/perf_check.py --only 21 --record`.

### 4. Documentation

`formal/layout.md (L-OutOfLine)` (replace the wrapper sentence with the link word and the
array element), `BOTH_BACKEND_SWITCHES.md` (the `LOFT_NO_LINKED_TAG` entry goes),
`DESIGN_DECISIONS_WORKLIST.tsv` C182 line, this plan's README step table (add 5c), and the
`@falsified-at` line of the recursive B-RefType-Return cell (it names `LOFT_NO_LINKED_TAG=1`).

## Traps met

- `Type::base()` peels `Optional`: test `is_optional()` on the type itself first.
- Pass 1 has no layout: `out_of_line_kt` answers `u16::MAX` there; every new predicate returns
  `None` in `first_pass`.
- A pass trace or IR dump needs `LOFT_NO_CACHE=1`, or a warm cache prints nothing.
- `loft introspect prog.loft` shows the IR; `g = pl` printing a number above `n_pl`'s is the
  `__pv_` twin.
