<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->
# Port spec — @PLN236 P7: match completeness

For the porter, on `agents-work`.  The Rust change is on `tuxedo-loft2`, on top of the
2026-12-21 join (`origin/tuxedo-join-1221`): `git diff origin/tuxedo-join-1221 <P7 tip> -- src/`
is the authority, and the commit names its tip.  It came out of `@PLN236` P7
([p7-match-completeness.md § Built](../236-feature-crossings/p7-match-completeness.md#built)).
The rules: `formal/matching.md` `(M-Absent)` (@C210) and `(M-Bool)`; `formal/binding.md`
`(B-Disturb)`, the sentence on a variant's payload; `formal/coroutines.md` `(G-Arg-Share)`, its
last sentence; `(M-Fixed)` and `(B-Ref-Write)` as written.

**Acceptance:** every cell of the P7 probe set, on the port:
`LOFT=<lil runner> doc/claude/plans/236-feature-crossings/probes/p3-field-links/run_probes.sh
doc/claude/plans/236-feature-crossings/probes/p7-match-completeness` and the same over its
`q1/`, `absent/`, `present/` and `lib/` subdirectories — 209 cells, every `EXPECT` hand-computed.
A cell that was wrong before carries the old answer on a `// WAS` line: that line is what a port
without the change gives.

## 1 — an absent subject matches `null` and `_` only (P7-R1, D1, D2, D8)

- Rust `match_expr.rs`: whether the subject is nullable is read BEFORE `peel_link()` strips
  the `?` (`subject_type.link_nullable()`), and handed to the scalar and the slice lowering.
  A `null` arm sets `null_pattern_arm`.  On a nullable subject every plain-struct arm is
  guarded by the presence test (the negation of the `null` arm's own test), so it never takes
  an absent record, and it is no wildcard there.  The widening that makes a complete enum match
  answer `τ?` also fires when the subject is nullable and no `null` arm, `_` or recovered
  catch-all is written (`absent_unmatched`), so `(N-Store)` reports where that null lands.
- Rust `match_fields.rs` (`parse_scalar_match`, a new `subject_nullable` parameter): a `null`
  arm on a `boolean` tests `== null`, not `!` (which took `false`).  The `(M-Bool)` fallback
  (the last of a `true` and a `false` arm taken as the else) for a non-null `boolean`, or for a
  `boolean?` that also has a `null` arm (unguarded, like the other two).
- Rust `match_sequences.rs` (`parse_vector_match`, a new `subject_nullable` parameter): on a
  nullable subject the presence test is put in front of every slice arm's condition and its
  alternatives'.  `absent_taken` is "not nullable, or an unguarded `null` arm"; the match is
  exhaustive when there is a wildcard or the lengths are total and the absent value is taken.
  The refusal fires only when it is neither exhaustive nor length-total; a length-total match
  that does not take the absent value answers `τ?`.
- Rust `store_check.rs` (`null_cure`, `nstore_unwrap_report_as`): when the match records an
  `absent_unmatched` (the parser's `absent_subject_matches`, the position of its subject), the
  `(N-Store)` warning where its null lands names the subject's cure — *"the match's subject
  may be absent and no arm takes it: add a `null` arm or `_`, or write `!` after the subject
  …"* — not a branch's.  The match is found by the line of the first place written inside the
  stored value (`first_place`), or the report's own position for a function's tail.
- Port: `el_ex_match.loft` and `el_ex_pattern.loft`, where the port lowers the same three kinds;
  the warning's wording wherever the port gives `(N-Store)` its cure.

## 2 — the slice cover, wherever the slice arms stand (P7-D5)

Rust `control.rs` `slice_arms_cover_every_length`: the last arm need no longer be part of the
cover; a guarded arm or a `null` arm after the slice arms is at most unreachable.

## 3 — a generic slice element at the instance's stride (P7-D3, `(G-Mono)`)

Rust `match_captures.rs`: a new `type_var_elem_stride(elm_tp)` answers `type_var_stride` for an
open tuple, or a `Reference`/`Enum` type variable that is a placeholder or an open instance;
`read_slice_elem` returns the bare element read when it answers, so monomorph rewrites the
stride and wraps it (`wrap_vector_get_val`).  `match_sequences.rs` uses the same answer for
`elm_size`.

## 4 — a decimal literal pattern at 32 bits (P7-D7, `(W-Lit)`)

Rust `match_fields.rs` `pattern_decimal(negate)`: a plain decimal is a `single` under
`#width 32` and a `float` otherwise; a `d` suffix is a `float`, an `f` suffix a `single`.  The
scalar literal pattern and a tuple element's literal both use it.

## 5 — `true` and `false` as slice elements (P7-G1)

Rust `match_captures.rs` `peek_is_slice_literal` also accepts `true` and `false`.

## 6 — `(M-Fixed)` by a closure's capture and a stack link (P7-E1)

Rust `control.rs` `check_match_guards`: for each function value a guard calls through
(`CallRef`), the captures every lambda assigned to it writes (`closure_written_captures`) count
as written by the guard; `reaches_root` follows `same_place_names`.  New helpers
`fn_values_called`, `values_assigned`, `collect_assigned`.
Rust `variables/mod.rs` `Function::append` now carries `amp_link_edges` from the parse table to
the definition table; without it the edges recorded on pass 2 were gone by the check.

## 7 — a capture keeps what it bound (P7-D4, the scope pass)

Rust `scopes/view_walk.rs`, all in the view walk:

- `variant_views`: the views whose value reads a field of a struct-enum (`reads_variant_payload`:
  `OpGetField` on a struct-enum local, or on a struct-enum field of a record).
- `through_whole_links`, asked at the top of `shake_places_keyed` (every shake passes it): a
  place named through a `&` link to a WHOLE local (an open entry `(l, target, ANY_FIELD)` at
  depth 0, a non-argument `RefVar`) is also the target's place, for every cause, a
  reassignment included.  `LOFT_NO_WHOLE_LINK_EVENT=1` turns it off.
- `end_variant_views(place, span, at, via)`, after the inline overwrite loop
  (`overwritten_records`) and after a callee's `Overwritten` hit (`disturb_via_calls`): the
  variant views at the overwritten record's own depth, inside it (a field past the record's
  start within `span`, any field for a whole variable, a view whose field is unknown read as
  inside, one of another literal index spared), are shaken as `Reassigned`.
- `yield_hands_arguments_over`, in `disturb_callees` after the callees' writes: at a statement
  holding a `yield`, the variant views rooted at an argument are shaken at their own depth.
- `LOFT_NO_VARIANT_VIEW_END=1` turns the last two off.

## 8 — the records' graphs read a link's write-back (P7-D4, the checker)

Rust `store_records.rs` (`Run::link_written`), `store_records/eval.rs` (`link_write` records
the link, its target and whether it released; the `Set` arm hands it to the graphs after
`shapes_bind`), `store_records/shapes.rs` `shapes_link_write`: the target names what the link
was bound to, and its old store is freed where the graph knows it is not the value's.
`LOFT_RECORDS_SHAPES_NO_LINK_WRITE=1` turns it off.  With `LOFT_NO_WHOLE_LINK_EVENT=1`,
`scripts/own_sweep.py --cell` reads CAUGHT for `f08`, `f13`, `k04`, `k05`.

## 9 — a `[]` argument to a `vector<τ>?` parameter (`@FR-L-Null`)

- Rust `method_calls.rs` (`seeds_vector_hint`): reads `expected.base()`, as `is_collection`
  and `is_keyed` do, so a `vector<τ>?` parameter gives a `[]` argument its element type.
  Matched bare, the literal stayed the value-less placeholder: an internal compiler error on
  the interpreter, `the construct Null` on the C backend.
- Port: wherever the port decides whether an argument's parameter type seeds a literal's
  element type.  Guard: loft-suite
  `rules/layout/L-Null/an-empty-literal-handed-to-a-nullable-vector-parameter-is-an-empty-vector.loft`.

## 10 — the language-suite cells, which land with the port

Ten cells under `doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/`,
one directory per rule, each falsified against main `eb6c43efab` on both backends and passing
this tree's Rust build: `M-Absent` (2), `L-Null`, `B-Disturb` (2), `G-Arg-Share`, `M-Fixed`,
`G-Mono`, `W-Lit`, `P-Point`.  A test lands only when both self-hosted halves pass it
(TESTING.md § Self-hosted test runner gate), so each moves to `loft-suite/rules/<chapter>/<rule>/`
in the change that ports what it checks: `python3 selfhost/bench/lil_check.py --loft
target/debug/loft <cell>` both `agree` and `pass` first.  Until then `@C210` is kept by
`tests/match_absent.rs`.

## 11 — the citation registers

`scripts/port_citations.py check` reports five registers this branch's Rust citations leave
uncarried: `match_captures.rs` (`@FR-G-Mono`, `@PLN165`), `match_fields.rs` (`@C210`,
`@FR-M-Absent`, `@FR-M-Bool`, `@FR-W-Lit`), `scopes/view_walk.rs` (`@C185`, `@FR-G-Arg-Share`),
`store_records.rs` (`@FR-B-Ref-Write`) and `variables/mod.rs` (`@FR-M-Fixed`).  Carry,
register or delete them as the port answers.
