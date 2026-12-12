<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 — the value or the place: the build

**Status: steps written (seventeen); steps 0, 1 and 2 built on both generators; steps 3–12 not started.**  The rulings are in
[value-or-place.md](value-or-place.md) (owner, 2026-12-10); this file turns them into steps
for the builder stream.  The sites below were located by a read of `tuxedo-loft2` at
`a3d38b08` and are pointers, not a verified diff: each step starts by opening them.

- [What is built](#what-is-built)
- [How every step is done](#how-every-step-is-done)
- [The steps](#the-steps)
- [Order](#order)
- [Documentation](#documentation)
- [Not in these steps](#not-in-these-steps)

## What is built

One rule and what follows from it, as ruled:

| Id | The sentence | Point |
|---|---|---|
| VP-R1 | A variable's type is its value type and how it is bound; neither changes in a function.  A parameter, a loop variable and a pattern capture are never the target of `=`, whatever their type; `⊕=` and a part write stay | the rule, 2 |
| VP-R2 | `⊕=` through a shared name writes the operator's answer into the place the name stands for | 1 |
| VP-R3 | That write keeps the key fields of the place; through a name that stands for nothing it is no step | 7, `(H-WriteNull)` |
| VP-R4 | A loop variable whose collection the body disturbs while it is in use is bound read only: a write through it is refused.  The same for a write after its own element was removed | 3 |
| VP-R5 | The argument handed to a `const` parameter is its contents at the call; inside the body the name shares | 5 |
| VP-R6 | A text is a value on every binder | 6 |
| VP-R7 | `&` is the syntax that allows to override the original.  A link is made of a local, of a part, or of a link — not of a plain parameter, a loop variable or a capture: not by a bind, an argument, a link receiver or a place return | 8, 11 |
| VP-R8 | A `&` parameter is not re-pointed | the other uses |
| VP-R9 | A closure may write of a captured name what the body may | 9 |
| VP-R11 | `&` is a permission the signature gives.  Where the program would mean the same without it, that is said once, as an aid; it is never refused | 12 |
| VP-R10 | `-> const &T` is withdrawn; a `&` at a store into a `reference<T>` field is refused | the other uses |

No link form for a loop variable is added (point 10).

## How every step is done

- **The matrix first.**  A step's cells are the probes named in its row, in
  [probes/value-or-place/](probes/value-or-place/); each carries today's answer in its
  `// TODAY:` line.  Before the edit, write the answer the ruling gives beside it and add
  the cells the step's own axes still lack (`scripts/matrix_axes.py`).  After it, the
  probes graduate to suite cells under the rule they guard, each falsified
  (`make falsify`).
- **Both generators.**  Every step lands in the Rust compiler and in `selfhost/` in the
  same commit series, checked with `selfhost/bench/lil_check.py` on its cells; the
  selfhost counterpart is named in each row.
- **A refusal names a spelling that compiles.**  Each new message is checked by running
  the cure it names.
- **Meaning, not mechanism.**  A rule's text and a message say what the program
  expresses and what is refused, never how a value is passed, copied or reached
  ([value-or-place.md § What `&` expresses](value-or-place.md#what--expresses)).  The
  sites in the steps below name the mechanism because that is what a builder edits; none
  of their words goes into a rule or a diagnostic.  The messages VP-M2 lists are reworded
  by the step that touches each.
- **A switch.**  Each step that changes an answer or adds a refusal has a `LOFT_NO_*`
  switch as its first bisect step ([NATIVE_SWITCHES.md](../../NATIVE_SWITCHES.md),
  [BOTH_BACKEND_SWITCHES.md](../../BOTH_BACKEND_SWITCHES.md)).
- **The contract.**  Every step from 2 on refuses a program that compiles today or
  changes what one answers: `freeze:broken` on the PR that lands it, and a
  `Contract: strained` trailer.

## The steps

`Verify` is the comparison that goes red if the step is done wrong.

| Step | What | Sites (Rust; selfhost) | Verify | Size |
|---|---|---|---|---|
| **0 — the census by the compiler** | A diagnostic, off by default (`LOFT_VP_CENSUS=1`), at every site a later step refuses or changes: `=` on a parameter, a loop variable, a capture; a link made of one; a re-pointed `&` parameter; a write through a disturbed loop variable; `-> const &T`; `&` at a reference store; a `&` the program would mean the same without.  No answer changes.  Run over this repository, the suite, the libraries and the consumers (read only) | the sites of steps 3, 4, 6, 9, 10 | the count per kind against `param_census.py` and P4's `loopvar_census.py`, whose rows are upper bounds: every site the scripts opened and called real is reported, and every report is a site a reader confirms.  **Built:** `src/vp_census.rs` names the kinds and the step each serves; every report carries file, line and column; the closure kinds (`closure-assign`, `closure-compound`, `closure-write`) are judged at the lambda's exit on pass 1, where a write to a boxed scalar capture still comes through the assignment.  Checked on this directory's cells: each kind fires where its cell says.  `census_run.sh` (one program), `census_pkg.sh` (a package, on a copy made by `census_copy.sh`), `census_count.py` (sites and programs per kind, real code and tests apart).  **Run** over the corpus, `dryopea` and `tile-world-game` included: the counts per kind are [value-or-place.md § Every kind, by the census in the compiler](value-or-place.md#every-kind-by-the-census-in-the-compiler-step-0).  The self-host prints the same lines (`selfhost/src/vp_census.loft`, `el_vp_census.loft`): 88 of Rust's 97 on the probe cells, the rest named in the same section.  A census run reads no program cache, so a repeat run reports again.  Left: crawler's tools (run with crawler's own `--lib`); `loft-libs-graphics/graphics`, which stops on a `copy-of-droppable` refusal loft owes (same section) | S |
| **1 — the two spellings a refusal must name** | `walls = other + [w]` on a `&vector` parameter; `route += more` on a `&Path` with the program's `plus` (P5-G3) | `parser/vectors.rs::parse_append_vector` (the concatenation refusal); `parser/compare.rs::call_op_as` (*No matching operator*), `parser/operators.rs::compute_op_code`; `el_ex_place.loft::compound` | `e04`'s last helper with `&`: caller `[4,4,4,4,7,8]`; `e05` with `route: &Path`: `path 2`; `e02` with `&`: `[2,3]`.  **Built:** all three answer so on both backends.  A concatenation into a `&vector` that does not start with it is a value of its own (`amp_concat_is_a_value`), a `&vector` joins on the left of `+` and is a `+=` source (`(Op-Left)`, loft#2892).  On the way, loft#2891 (silent): a concatenation built into its destination read an operand naming that destination half-built (`v += v + [7]` gave `[1,2,7]`, `walls = [9] + walls` gave `[9,9]`); such operands are copied out first.  Self-host: the same answers (`el_ex_vector::vector_concat`, `el_ex_place` `+=`), and a `+` chain bound to the renamed return buffer is built into it as Rust builds it, which leaked a store before.  Cells: `B-Ref-Write/a-whole-write-of-a-concatenation-through-a-vector-link-replaces-the-callers-vector`, `E-Asgn-Compound/a-compound-append-of-a-concatenation-that-reads-its-destination-appends-the-value-it-had`, `Op-Left/a-vector-link-joins-as-the-vector-it-names` | S |
| **2 — the compound write into the place** (VP-R2, VP-R3) | `⊕=` with a program operator through a parameter, a loop variable, a capture and a keyed place writes the answer into the place, key fields kept; through an absent name it is no step.  The loop-variable cure of P5-D1 goes | `parser/operators.rs::compute_op_code` (:2197, `a = a.m(b)`); `parser/collections.rs::towards_set` (the P5-D1 branch, `keyed_link_write`); `database/search.rs::set_keyed`, `c/body/keyed.rs`; `el_ex_place.loft::compound` (:2966, :2976) | `e05`: `vector 2 \| path 2`; `b11`: `[[1,0],[2,0]] \| 2 2`; `f04` stays `11 11`; `k06`: `az 3 \| under a: a 3`; `n02`: `true true` and no store left; VP-D3, VP-D7, VP-D10 closed, each with `own_sweep.py --cell` reading CAUGHT with the cure off.  **Built:** all five answer so on both backends with no store left (`LOFT_STRICT_STORES=1`).  `src/parser/compound_place.rs`: through a shared name — a record parameter, a `&` parameter, a loop variable, a pattern capture, a struct-enum loop variable or capture — the answer is copied into the place (`compound_into_place`), under a presence test where the name may be absent; every record place keeps its key fields (`copy_keeping_keys`), the subscript and a link to a keyed element included.  `LOFT_NO_VP_COMPOUND_PLACE=1` restores the rebind, P5-D1's branch staying as that path.  `(Op-Compound)` restated.  An enum PARAMETER takes the write too (VP-Q1 ruled QR, point 13): a place typed as one variant handed to a struct-enum parameter its callee writes with `⊕=` is refused at the call (`refuse_variant_for_compound_param`, the parameters marked on the first pass); a literal or a call's answer is handed on.  A compound write through a shared name counts as a use, so `never-read` no longer fires on `p += q`.  Self-host: `el_ex_place.loft` (`compound_writes_place`, `compound_into_place`, `copy_keeping_keys`, the record place in `record_compound`, a record a lambda captures), IR equal to Rust's on the keyed shapes.  Cells: `Op-Compound/a-compound-write-through-a-shared-name-writes-the-place-it-stands-for`, `…-keeps-the-places-key-fields`, `…-through-an-absent-name-is-no-step`, `…/a-place-typed-as-one-variant-is-not-handed-to-an-enum-parameter-written-by-a-compound`; the self-host reports that refusal at the call where Rust points at the argument; the first and last carry `@catches: LOFT_NO_VP_COMPOUND_PLACE` and read CAUGHT.  P5-D1's cell is rewritten as `I-Item/a-compound-operator-on-a-loop-variable-writes-the-element`; L-FnAbsent's expected refusal of a concatenation into a `&vector` goes with step 1 | M |
| **3 — `=` on a parameter is refused** (VP-R1) | A plain and a `const` parameter of every type.  The message names both cures: a new name, or `&`.  The rebind lowering and its witness go; `(F-ParamRebind)` is withdrawn | `parser/expressions.rs::rebind_local_heap_param`, `parse_assign_op_inner`; `parser/objects.rs::parse_object_inner`, `ensure_rebind_witness`, `rebinds_its_view`; `opt/param_rebind.rs`; `scopes/param_handoff.rs::handoff_refusals` (VP-M1's message); `el_ex_assign.loft::assignment_inner`, `link_param_rebind`; `el_vars.loft`; `ir_param_rebind.loft`; `scope_param_handoff.loft` | `e02`, `e04` rows 2–5, `e06`, `c07`, `n03`'s first form: refused, and each cure answers as its cell says; `x = y` on a `&` parameter unchanged (`l13`); the three source sites below compile.  With the lowering gone, `introspect` of a corpus program that assigns no parameter is byte-identical before and after.  **Built:** the refusal, on both generators (`parser/param_assign.rs::refuse_param_assign`; the self-host's `el_diag.loft`): a plain parameter's message names a new name and `&`, a `const` one's the new name only, and the `const` guard defers to it so the site draws one message.  Cells `F-ParamNoAssign/…` (two).  On the way, loft#2896: a written walker that steps into its own record (`cur = cur_in; cur = cur.next`, the refusal's cure) leaked a store per step on C only, the C writer copying a rebind `bind_lowering` binds as a view; both C writers now copy only where `re_bind` decides it (`@FR-O-NoDiverge`, `LOFT_C_OWN_ELEMENT_COPY`).  **Built (the removal):** the rebind lowering is gone on both generators — `rebind_local_heap_param`, the literal's in-place detach, `rebinds_its_view`'s parameter clause, the self-host's struct, enum and null rebind arms — with its switches (`LOFT_NO_VP_PARAM_ASSIGN`, `LOFT_NO_DEFERRED_REBIND_FREE`, `LOFT_NO_HOIST_VALUE_DEPS`, `LOFT_NO_DETACH_VIEW_READS`, `LOFT_NO_NULL_VECTOR_PARAM_DETACH`, `LOFT_REBIND_FLAG_EARLY`), the `never-read` lint on a replaced parameter, the tests pinned under the switch (each rewritten to a local or dropped where its subject was the rebind) and fixtures `239-…`, `2774-…`.  A usage sentinel on every rebind site fired only in refused programs across the suite; `introspect_diff.sh` over the 3284-file corpus is byte-identical, C included.  The self-host's nullable vector leg moved from the parameter to a nullable local (`vec_copy_bind`), which Rust already admitted.  **Left:** the entry witness stays while a `&` link to a plain parameter still writes it whole (`rebind_param_through_link`, `opt/param_rebind.rs`) — step 8 refuses that link.  The refusal's `&` cure failed for a slice value (`v = o[1..3]` on `v: &vector<…>`: *cannot change type*), a defect older than this step: fixed on both generators (loft#2900, `F-ParamRef/a-slice-written-whole-through-a-vector-link-replaces-its-vector`) | M |
| **3a — the sources that assign a parameter** | 41 statements in 23 functions by the compiler's count, each given a local or a `&`: in the self-host `vector_return` (6), `concat_operand` (3), `finalize_place_return` (2), `free_vars` (2), `scan_set` (2), `followed_removal_node` (2), `keyed_for`, `keyed_literal`, `keyed_slice`, `link_argument`, `wrap_slot_place_call`, `rewrite`, `walker_call`, `assignment_inner`, `ir_stream.loft::fuse_list` (:697), `fresh_through` (:4036, VP-D2: `&vector`, the Rust original's `retain`), and with step 4 five captures (`type_of` twice, `link_argument`, `lower_refvar_return_leaves`, `unary`) and one loop variable (`literal`'s `k`).  The 57 suite cells, 17 tests and 13 doc programs that assign a parameter turn into cells that expect the refusal or take the cure.  `tile-world-game`'s eight scalar assignments and `dryopea`'s `cat_rotor` are reported to their streams, not edited | `tests/scripts/87-p2-reassign-locality.loft`, `2702-…`, `239-…`, `tests/fixtures/rebind-view-across-call.loft`, `tests/falsified/a-whole-write-to-a-plain-name-…`, `a-generic-record-parameter-…`, `a-returned-rebound-record-parameter-…`, `a-plain-parameter-handed-to-a-callee-…`, `a-rebind-whose-callee-…` | step 0's list for *parameter* is empty in this repository; a program built for VP-D2 (a set with a removal, then an add) fails before and passes after.  **Built:** the self-host sources, 17 test programs, 3 doc pages and 2 fixtures take the cure or the refusal; 34 Rust tests the refusal reached take the cure, run under the switch where the rebind lowering is their subject, or (pln87's) expect the refusal; the extractor takes an input its selection writes as `<name>_in` (`lsp::extract_function`).  **Reported to the consumers' streams** (the census, on copies; a text parameter or a tuple member adds none): `tile-world-game` `main` — `water.loft:266-267` (`drift`'s `q`, `r`), `gridroom.loft:458-462` (`one_hand`'s `x`, `y`, `z`, `dx`, `dy`), `gridroom.loft:715` (`push_on_ground`'s `h`), all integers; `dryopea` `origin/main` — `src/catalogue.loft:132` (`cat_rotor`'s `p: Part`).  Each takes a name of its own; CHANGELOG.md § 2027-01 names the change and its cures | S |
| **4 — `=` on a loop variable and a capture is refused** (VP-R1) | Every type.  The message names `v[x#index] = …` for a vector and a link by index or key for every kind (`x05`, `x06`).  `rebind_loop_var_apart` and the `dead-assignment` lint for it go | `parser/objects.rs::rebind_loop_var_apart`, `rebinds_its_view`; `parser/expressions.rs` (:6833); `parser/match_expr.rs::pattern_binding`; `variables/mod.rs::report_unread_loop_write`; `el_ex_bind.loft::rebind_loop_var_apart`, `el_ex_assign.loft::loop_rebind` | `view_matrix.py`: its 84 cells re-expected, the rebind cells reading *refused*; the 8 suite cells, 2 tests and 22 doc programs that assign a loop variable and the 7 cells and 3 doc programs that assign a capture, by the compiler's count; one package statement assigns a loop variable (the self-host's `literal`); `e01`, `b01`, `b03`, `b06`, `b10`, `r02` refused; `b02`, `b08`, `b09`, `x03`–`x06` unchanged; a whole capture at the arm root (a cell to add) | M |
| **5 — a text capture is a value** (VP-R6) | The write-through of an enum variant's text payload goes | `parser/match_expr.rs::record_text_payload_view`, `retarget_text_payload_writes`; `match_fields.rs::bind_match_field_capture`; `match_captures.rs::bind_single_is_captures`; selfhost: no counterpart was found — look first | `b05`: `a [1,2] \| a [1,2]`; `t02`: `a \| a`; `t01`, `t03` unchanged; a lint where the write is never read | S |
| **6 — a disturbed loop variable is read only** (VP-R4) | Where the view walk copies a loop variable out, a write through it is an error in place of `lost-write`; a write on the path after `v.remove(x#index)` too.  `(I-Item)`'s *write before the disturbance* sentence is restated (VP-D5) | `scopes/view_walk.rs` (`copy_bind_verdict`, `plain_bind`); `scopes/disturbance.rs::report_materialised_view`, `copy_is_observable`; `copy_manifest.rs`; `use_analysis.rs` (`lost-write`); `parser/expressions.rs::check_iter_safety`; `scope_check.loft`, `post_scope_lints.loft` | `d02`, `d03`, `d12`, `b07` refused, `d04` refused at its last write; `d05`, `d10` unchanged (a body that only reads, a variable not used after); the cures `d06`–`d09` unchanged; a removal proven behind the variable (@C190) and a move it follows (C13), cells to add, unchanged | M |
| **7 — a `const` argument is its contents** (VP-R5) | C24-R1's copy at every `const` parameter where a later argument can write the place; built with C24-R1, not after it | `scopes/args.rs::scan_args` (:873), `copy_written_text_operands`, `copy_written_vector_operands`, `writes_vector`; the selfhost scope pass's argument scan | `e03`: `1 901 1 true`; `c06` unchanged; `c01`–`c03` unchanged at `9`; `c05` unchanged; on a corpus program where no later argument writes, `introspect` byte-identical | S–M |
| **8 — the link is made of a local, a part or a link** (VP-R7) | Refused: `l = &p`, `set(p)` and `p.reset()` (a link receiver) where `p` is a plain parameter, a loop variable or a capture; a `-> &T` body that returns a plain parameter whole.  @C186's keyed refusal is unchanged | `parser/operators.rs::parse_amp_operand`; `parser/expressions.rs::parse_assign_op_inner` (:6615, :7301), `rebind_param_through_link`; `parser/call_args.rs::process_call_args` (:279, :342); `parser/fields.rs` (the receiver; no dedicated site was found); `parser/control.rs::check_place_return_value`; `el_ex_link.loft::settle_amp_link_sets`, `el_ex_call.loft` | `l01`–`l03`, `l06`–`l08`, `l14`, `s01` refused; `l09`–`l13`, `s02`, `s10`, `s14`, `w01` unchanged; `s09`, `s11` still refused, by the same sentence; VP-D8 unreachable | M |
| **9 — a `&` parameter is not re-pointed** (VP-R8); **a closure writes what the body may** (VP-R9) | `a = &b` on a `&` parameter refused; a local link re-points as before.  In a closure: `=` on a captured plain parameter, loop variable or capture refused, `⊕=` and a part write as in the body; a captured `&` scalar is written through; the scalar loop variable answers (VP-D9) | `parser/places.rs::check_bind_spelling`, `parser/expressions.rs::repoint_slot_param`, `scopes/view_walk.rs::link_set_repoints`; `parser/vectors.rs::reject_rebound_heap_parameter_captures` (its reason), `flip_scalars_to_box_types` (:3393); `parser/closures.rs` | `s07`, `s12`, `s13` refused, `s08`, `s14` unchanged; `l04` refused with the new reason, `l05` and `f05`'s second loop refused; `f01`–`f04`, `f06` unchanged; `f07`: `3 3`; `f09` answers on both backends; P17's `capture_matrix.py` re-run, its captured-parameter cells as ruled | M |
| **10 — two forms go** (VP-R10) | `-> const &T` and `-> &const T` refused, the message naming `-> T`.  Eight shipped functions are written so — `loft-libs-core/cbor` (2), `loft-libs-graphics/stage` (3), `loft-libs-plugins/pluginabi`, `dryopea` (2) — so the libraries are republished with `-> T` first (`s15`) and the form is refused a release later; a `&` at a store into a `reference<T>` field refused, the message naming the store without it | `parser/definitions.rs::parse_return_type` (:5775), `parser/call_args.rs` (:173, :240), `parser/control.rs` (:4104, the hint that offers it); `parser/operators.rs::parse_primary` (:2586), `parser/objects.rs::parse_object_field` | `s04`, `s05` refused and `-> T` answers `1 1`; `s06` refused with `&`, `111 12` without; step 0's list for both kinds empty here | S |
| **10a — a `&` nothing uses is said, not refused** (VP-R11) | The refusal *"has & but is never modified"* goes.  One diagnostic wherever the program would mean the same without the `&` — only read, only parts written, only appended to — worded as meaning: *`p` is never replaced here, and `&` allows a caller's variable to be*.  Not said of an implementation of an interface method or of a function used as a function value of a `&` type, which do not mean the same without it.  Its tier is `warning` (owner): it gates wherever `LOFT_DENY_WARNINGS=1` is set, so in every library's checks and in this repository's | the site of *"has & but is never modified"* (not located: grep the message); `slow-reference-parameter`'s emit site; their selfhost counterparts in `post_scope_lints.loft` | `a01` compiles and is told; `a02` and `a03` are told in the same words; `a04`, and a scalar or a text written through `&` (a cell to add), are not told; `a05` compiles and is not told, `a06` still refused; `LOFT_DENY_WARNINGS=1 loft --check` fails on `a01`–`a03`; `f06` is not told — a closure that replaces a `&` parameter whole is the parameter's whole write, and today's `slow-reference-parameter` misses it and tells the author to drop a `&` without which the program is refused (found by step 0's census, `amp-same:parts` beside `closure-assign:linkparam`); this repository, `lib/` and `selfhost/` are clean of it before the step lands (step 0 counts them) | S |
| **10b — the `&` parameters of this repository are made true** | Before 10a gates: every `&` parameter in `lib/`, `selfhost/`, `default/` and the tests that the program would mean the same without loses its `&`, or the function is given the replace it was declared for.  A first count needs no new code: `slow-reference-parameter` is said today of the parts-only case, so a check run over those sources is a lower bound (the read-only case is refused already, the append-only one is not said yet); step 0's count is the whole | every `fn` with a `&` parameter — 363 in `lib/` and `selfhost/` by a `grep`.  Measured: the advice is said of 33 parameters today (31 in `el_walk_places`, `el_walk_replace`, `el_walk_position` and `el_diag`, 2 in `loft_testkit`), and at most 74 more `&` collections are only appended to | the lower bound and step 0's count recorded here; after the step, `LOFT_DENY_WARNINGS=1` over `lib/`, `selfhost/` and the suite is green with 10a on; each removed `&` leaves its callers' answers as they were (the function's own tests, `lil_check.py` on the programs it touches) | S–M |
| **10c — the advices are re-read against the tier** | DIAGNOSTICS.md's tier test gains its second half: a diagnostic gates where ignoring it can give a wrong result, or where the code tells its reader something the program does not mean.  Every `advice` code is read against that sentence and moved to `warning` where it holds; each move is its own commit, with the sources of this repository cleaned first | DIAGNOSTICS.md's code index (every row of tier `advice`); `Diagnostics::add_at_coded` and each code's emit site; `tests/e1_code_set.rs` | a table in DIAGNOSTICS.md: each advice code, the sentence it is judged by, kept or moved; for each moved code a cell that passes plainly and fails under `LOFT_DENY_WARNINGS=1`; `lib/`, `selfhost/` and the suite green with it on | M |
| **11 — the rule texts** | `(F-ParamRebind)`, `(I-Item)`'s last clause, `(P-Cap-View)`'s last sentence and @C194 withdrawn; `(Op-Compound)` restated; the shared binding beside `&τ` in binding.md and types.md; `(I-Item)`'s disturbance clause; `(F-ParamHeap)` and `(E-Left)` for VP-R5; `(B-Ref-Intro)`, `(B-Ref-Repoint)`, `(B-RefType-Return)`, `(B-Ref-StoredRef)`, `(B-Ref-AnnotationOnly)` for VP-R7, R8, R10; `(L-CapWrite)` for VP-R9.  Each VP-R gets its `@C` id (`./scripts/idx next-decision`), its entry and a falsified guard | `doc/claude/formal/` (calls, binding, iteration, operational, closures, collections); `DESIGN_DECISIONS_*.md` | `scripts/rule_tags.py check` and `coverage`; `make decisions` owes nothing for the new ids; `make rule-coverage` | M |
| **12 — the crossing pass** | The plan's own method on the built rule: idioms from outside loft that assign a parameter or a loop variable, the neighbouring rules, every configuration | `probes/value-or-place/` | no cell open; recorded in value-or-place.md's status | S–M |

## Order

`0` first: it sizes every later step and is the only one with no answer to get wrong.
`1` before `3`, and `2` before `3` and `4`: a refusal must have a spelling to name, and
`⊕=` must mean VP-R2 before `=` is refused, or a program that moves from `p = p + q` to
`p += q` changes its answer twice.  `3`, `4` and `8` are one arc and are meant for one
release: with `=` refused and the link still admitted, `l01` and `l06` are the cut by
another door.  `5`, `6`, `7`, `9` and `10` are independent of each other.  `10b` before `10a` gates, so
that no library check goes red on the day the warning lands; `10c` after `10a`, which is
its first case.  `7` goes with
C24-R1's build.  `11` runs beside each step — a rule's text lands with the step that
makes it true — and `12` is last.

## Documentation

- [ ] `doc/claude/formal/` — step 11's list, each rule with the step that builds it.
- [ ] [LOFT.md](../../LOFT.md) and LOFT_DECLARATIONS.md — parameters (plain, `&`,
  `const`) with the rule's table; the `-> &T` section without `-> const &T`, its
  *contract warning* struck (VP-D6); the `reference<T>` store.
- [ ] LOFT_CONTROL.md § match — a text capture is a value (VP-D4); the loop variable
  section: no `=`, the two spellings that replace an element, the read-only variable.
- [ ] LOFT_LITERALS.md § Closures — what a closure may write of a captured name.
- [ ] [DIAGNOSTICS.md](../../DIAGNOSTICS.md) § Diagnostic tiers — the test gains its
  second half (owner): a diagnostic gates where ignoring it can give a wrong result, or
  where the code tells its reader something the program does not mean (step 10a), and
  the table of step 10c.
- [ ] [LIBRARY_AUTHORING.md](../../LIBRARY_AUTHORING.md) and LIBRARY_CHECKLIST.md — the
  tier sentence where they state it, and the `&` warning among what a library's check
  fails on; the published libraries' own `&` parameters, reported with step 0's list.
- [ ] [DIAGNOSTICS.md](../../DIAGNOSTICS.md) — each new refusal's code and switch;
  `view-copied` and `lost-write` where step 6 replaces them; `dead-assignment` for a loop
  variable gone.  [WARNING_FIXES.md](../../WARNING_FIXES.md) for the cures.
- [ ] `tests/docs/*.loft` and `tests/comparisons/*.loft` — every page that assigns a
  parameter or a loop variable, found by step 0.
- [ ] CHANGELOG.md — under *May need a change*: the refusals, each with its cure.
- [ ] [VS_RUST.md](../../VS_RUST.md) and the subjects page — parameters and `&`.
- [ ] The `loft-write` skill — the rule, the refusals and their cures; the known bugs
  struck that the steps close.
- [ ] [SLOT_MATRIX.md](../../SLOT_MATRIX.md) — the rows a refused form leaves and the rows
  VP-D1 to VP-D10 call for, or their lines in the reach ledger.
- [ ] @PLN239 — its reason R3 (*did the callee rebind its parameter?*) has no cases left
  after step 3; its inventory is re-measured.  value-or-place.md names `__rbw_` as the
  rebind witness; that name is the entry witness of a promoted return buffer, and the
  rebind witness is `ensure_rebind_witness`'s, so the count of 316 is taken again.
- [ ] The library docs and the consumers' handoffs — each site of step 0 outside this
  repository, reported to its stream with the cure.

## Not in these steps

- **The findings.**  VP-D1, VP-D3, VP-D7, VP-D8, VP-D10 and VP-M1 are on paths steps 2,
  3 and 8 remove, and close with them.  VP-D2 is step 3a, VP-D4 step 5, VP-D5 step 6,
  VP-D9 step 9, VP-D6 a line of the documentation.  None is filed: each is either a
  defect of unmerged work or closes inside its step.
- **P5-R1**, a value struct, and **C24-R1** itself are their own builds; step 7 rides
  the second.
- **A link form for a loop variable**, ruled out (point 10).
