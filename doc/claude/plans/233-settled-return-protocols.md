<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 233 — Settled return protocols: no pass-1 borrow survives into pass 2

## Status

**FINISHED 2026-11-30** ([@PLN233](https://github.com/loft-lang/plans/issues/233), from
loft#2660).  The direction was the owner's (loft#2660): *settle the analysis in pass 2, not
pass 1*.  Pass 2 starts from clean dependency lists and repeats until no caller read a return
its callee then changed, which cures loft#2660's program with its callee declared above or
below.  Phase 4 found no repair the settlement made dead.  Phase 5, the self-hosted front
end's half, moved to @PLN91: [1a-parser.md § Open](91-self-host/1a-parser.md#open).

Where it lives now: the rule is `(O-Borrow-Final)` in
[formal/ownership.md](../formal/ownership.md); the code is `Parser::settle_returns` and
`begin_final_body` (`src/parser/passes.rs`) and `Function::strip_carried_deps`
(`src/variables/mod.rs`); the switches `LOFT_NO_PASS2_REPEAT` and `LOFT_RETURN_DRIFT` are in
[DEBUG_STORES.md](../DEBUG_STORES.md); the census is `scripts/return_drift.py`; the guards are
loft-suite `ownership/O-Borrow-Final/2660-…` and `2660b-…`.  The rest of this file is the
closure record.

## Goal

Every function's return protocol (which store its result lives in: a borrow of parameter *i*,
or its own return buffer) is ONE fact, settled before any caller's final pass reads it, and no
variable carries a dependency from pass 1 into pass 2.

## The invariant

> **A caller's final pass reads its callees' FINAL return protocols, and a variable's
> dependencies are the ones its final pass computed — nothing older.**

**The class today.**  loft parses every program twice.  Pass 1 types a call against the callee's
return as known at that moment.  A recursive call is typed before its own function's return is
known, and a call to a function declared below has only its pass-1 shape.  Pass 2 knows more.
`f`'s return can change from "borrows `n`" (`Deps [0]`) to "its own buffer" (`Deps [1]`) when
`materialize_view_return` copies a view at the tail.  But `Function::append`
(`src/variables/mod.rs`) unions each variable's pass-1 dependencies into pass 2, so a caller
typed against the old answer keeps a borrow of a store it actually owns.  The variable reads
as a view, and its store is never freed (loft#2660, a leak on both backends).

**Measured on main @ 9e84211ef**, 2,557 corpus programs (the firewall02 stream, on loft#2660):

| What | Count |
|---|---|
| functions whose `returned().depend()` differs between the passes | 471 names in 216 programs |
| … the harmful direction (pass 1 records a borrow that pass 2 drops) | 77 instances, 62 names, 43 programs |
| … which are recursion | a minority: most are `[0]` → `[1]`/`[2]` (the hidden return buffer) |
| programs that change when every pass-1 dependency is cleared at pass 2's start | 26 of 2,553 |
| … real regressions among them (double free, failed assert, leak) | about 18 |

The 18 are why the union exists: pass 2 still leans on pass-1 dependencies for match and tuple
pattern captures, and for views a later disturbance materialises.  Callers repair the drift
shape by shape today: `loft-suite rules/ownership/O-Witness/1466-a-call-result-takes-the-callees-pass-two-borrow-list.loft`
is one repair, and `change_var_type`'s `adopt_fnref_ret` is another (a fn-ref slot adopts a
refined return dependency).  loft#2660 is a shape nobody repaired yet.  A rule that collects
per-shape repairs while its defect list re-cuts is the sign to stop patching (DESIGN_PROTOCOL.md
§ When the patches point the other way), so this plan replaces the union, not the shapes.

## Phases

| Item | What | Verify (goes red if done wrong) | Effort |
|---|---|---|---|
| **0** | The census as a tool: per program, each function whose return dependency differs between the passes, and the harmful-direction count, as a ratchet (`index/`), with `LOFT_LOG` naming the function and both answers | it reproduces the measured counts on main 9e84211ef (77 / 62 / 43, 471 / 216), and loft#2660's `f` is in its list | S |
| **1** | The cells: loft#2660's program; one cell per harmful-direction SHAPE class the census finds (recursion in a match arm, a callee declared below its caller, …); the ~18 programs the clear-everything experiment broke, re-measured and kept as cells (each correct today, a guard for phase 3) | every cell is green today except loft#2660's shape cells, marked expected-to-fail; each fails for the named reason | S |
| **0** status | **Done** (62c8870930): `LOFT_RETURN_DRIFT`, `scripts/return_drift.py`, baseline 229 harmful instances / 195 names / 98 programs over 3502 programs (this census counts every function where a stale borrow COULD survive) | — | — |
| **1** status | **Measured 2026-11-27** (`LOFT_NO_PASS1_DEPS=1` strips the pass-1 dependency lists at each function's pass-2 start, `Function::strip_carried_deps`): loft#2660's program is cured, and 25 suite cells fail on both backends (49 of 3352 runs) — the set phase 3 must make pass with the switch on: `binding/B-Copy/1752-a-coalesce-over-a-whole-local-copies.loft`, `binding/B-Copy/a-re-bind-of-a-whole-local-copies-in-every-spelling.loft`, `binding/B-Disturb/a-view-is-copied-only-where-it-is-live-across-a-disturbance.loft`, `binding/B-View/1184-a-view-assigned-back-onto-its-own-source.loft`, `calls/F-Block/a-match-at-a-tail-answers-its-arm-not-a-temporarys-free.loft`, `closures/L-CapHeap/1085b-a-nullable-local-frees-what-it-displaces.loft`, `dispatch/Disp-Match-Equiv/a-set-with-a-resolving-member-and-its-match-agree-on-every-tuple.loft`, `heap/H-CopySelf/a-value-delivered-onto-or-from-inside-its-own-place-keeps-its-value.loft`, `heap/H-Free/an-early-return-frees-a-literal-once-its-adopter-is-rebound-later.loft`, `matching/P-Alt/a-tuple-element-lists-alternatives.loft`, `matching/P-Cap/a-capture-and-a-plain-struct-stand-at-every-pattern-position.loft`, `matching/P-Guard/a-guard-is-asked-of-each-listed-pattern.loft`, `matching/P-Multi/a-tuple-or-pattern-arm-links-its-bindings.loft`, `matching/P-Point/a-struct-point-pattern-reads-any-declaration-order-and-a-null-field.loft`, `ownership/O-Borrow/2338-a-view-through-a-match-capture-outlives-the-match.loft`, `ownership/O-Detach/2397-a-literal-reads-its-field-under-another-name.loft`, `ownership/O-Proxy/an-is-payload-binding-borrows-its-subject-like-its-match-twin.loft`, `ownership/O-Witness/1510-a-mixed-own-view-locals-record-hooks-once.loft`, `ownership/O-Witness/a-mixed-local-viewing-a-hash-element-releases-through-its-witness.loft`, `ownership/O-Witness/a-mixed-local-viewing-an-index-element-releases-through-its-witness.loft`, `ownership/O-Witness/a-mixed-local-viewing-a-sorted-element-releases-through-its-witness.loft`, `ownership/O-Witness/a-mixed-local-viewing-a-spatial-element-releases-through-its-witness.loft`, `types/C-Var/a-tuple-member-is-typed-by-its-declaration-a-variant-one-included.loft`, `types/N-Shape/1493-a-branch-arm-yielding-a-locals-field-delivers-a-copy.loft`, `types/N-Shape/a-record-local-reassigned-after-a-literal-build-releases-what-it-displaces.loft` | — | — |
| **2a** status | **Probed 2026-11-27** (`LOFT_PASS2_REPEAT=1`): a repeated pass 2 cures loft#2660's leak (7, no store left), but the premise FAILS as built — the repeat raises 373 false `dead-assignment` warnings across the stdlib (the variable tables carried from the passes before confuse the lints) and on C one return changed again.  So the repeat needs phase 3's clean tables, and the diagnostics of the FINAL pass only: phase 2 waits on 3, or takes both together. | — | — |
| **3** status | **Built 2026-11-27**: `strip_carried_deps` runs on every pass 2 (no switch).  Three shapes leaned on the carried lists, each now pass 2's own: (1) a temp re-minted at pass 1's site keeps pass 1's TYPE, so `unique` / `match_subject` adopt pass 2's deps at the same shape (`adopt_remint_deps`: the match-subject borrows, 11 cells); (2) a LATER bind that makes a local a view is a lookahead, kept apart as `pass1_deps` and asked by `viewed_in_pass_one` at the literal-in-place site (13 cells); (3) a pass-1-only inline-ref temp took a preamble init after a tail match (`reads_var` skips a temp the body names nowhere; N-Shape 1493 on C); (4) a `par` worker's return deps are its ATTRIBUTE indices and the result binding read them as frame variables (`[0]` named whatever variable 0 was), so `par_result_borrows` maps them onto the element's vector and the extra arguments (tests/scripts/1044's pass-through worker, a double free under poison).  Beside (4), loft#2670 (on main, not this plan's): a whole bind of a par element or result did not copy (`lower_whole_binds`).  The store records follow a `par` row of an element-answering worker, so (4)'s double free reads CAUGHT with its cure off.  The suite: 3356 of 3356 on both backends; the full gate green.  Guard: `ownership/O-Borrow-Final/2660-a-callers-borrow-list-is-the-final-passs.loft` (red on main, both backends).  What stays: `probe_below` — loft#2660's program with `f` declared BELOW `probe` — still leaks one store; phase 2's cell. | — | — |
| **2** status | **Built, the default, 2026-11-30** (opt out: `LOFT_NO_PASS2_REPEAT=1`).  `Parser::settle_returns`: pass 2 repeats while a function whose protocol changed is called from a body the parse reached BEFORE it (`body_order` — not definition numbers: a call to a function declared below mints its definition at the call), at most `PASS2_REPEAT_BOUND` (6) times, each run rewinding the diagnostics to pass 2's mark; `Function::append` clears the dead-store tracking (2a's 373 false warnings).  The first build (2026-11-28) did not settle; three causes, each a repeat reading what the run before left: (1) a RECURSIVE body read its own return from the run before, so it lowered against another assumption each run — loft#2660's `f` declared below flipped `[1]` → `[1, 0]` → `[1]` with period 2, no fixed point, so 2a's monotone hypothesis is false for recursion and iterating callees first cannot settle it either; (2) `after_pass2` ran between runs, and its text-return promotion grows a signature in place (`___tret_N`), so the next parse read a promoted signature (the three F-Ret / F-Render 1270 / M-Match cells, an H5 assert); (3) the variable tables (`strip_carried_deps` kept pass 2's lists as pass 1's lookahead) and the attributes (`ref_return`'s buffer rename) carried over (the I-Map combinators cell, a double free).  The cure is one invariant: a repeat is pass 2 again with only the callees' returns settled — `begin_final_body`, the one place a function's or a lambda's pass-2 body begins, records each body as pass 2 begins it (`BodyStart`: return, attributes, variable table) and a repeat starts it from there; the repeats are parses alone and `close_pass2` runs once, over the final one.  Measured: the suite 3514 of 3514 on both backends; the census (3589 programs) — pass 2 repeats in 28, at most once, 0 `unsettled`; `introspect_diff.sh` off vs on differs in 7 programs (C: 6), all among the 28, and in each only callers of a changed return; those 7 clean on both backends under `LOFT_POISON` and the leak check; compile cost of the corpus +0.9% user time.  Guard: `ownership/O-Borrow-Final/2660b-a-caller-above-its-callee-reads-the-callees-settled-return.loft` (red on main 9b4bfd893d, 5 `Node`s leaked, both backends).  The rule text: `(O-Borrow-Final)` in formal/ownership.md. | — | — |
| **4** status | **Measured 2026-11-30: nothing to retire.**  Each named repair switched off in one build (env-gated probes, since removed) and diffed against the build with it on (`introspect_diff.sh`, IR and C, 3598 programs), its cells run uncached on both backends under `LOFT_POISON` and the leak check.  `adopt_fnref_ret` (`change_var_type`): 29 programs differ (C: 10), and `O-Latest/1324` frees a store twice on both backends without it — live: the strip empties a fn-ref's own list but keeps the deps inside its return type, and `is_equal` collapses them within one pass, which a settled return does not change.  loft#1466's clear (`expressions.rs`, a call assignment rebuilds the binding's list): 8 programs differ (C: 4); its own cell `O-Witness/1466` passes without it (the pass-1 guess it removed is gone with phase 3), but `H-Move/1628` drops a displaced record one rebind late on both backends — the clear now keeps what the pass's EARLIER assignments contributed out of the list (`@FR-O-Latest`, `(O-Witness)`); its comment says so.  Out of scope, not a stale-return repair: `stale_monomorphs` (loft#1023, a generic instance rebuilt from its template's pass-2 body). | — | — |
| **2a** | Probe Q1's premise: run pass 2 a second time on loft#2660's program and one census program, and read whether the second pass reaches the settled returns with nothing else changed | the probe's IR equals pass 2's for every function whose callees did not change; the census reads 0 harmful for the probed programs | XS |
| **2** | Settle the returns (Q1's mechanism): pass 2 is repeated while a function's return protocol changed between two passes, bounded, with the bound's reason stated (phase 2a measures whether the sequence is monotone — the hypothesis is that a return only gains a buffer or loses a borrow; a cycle that does not settle is reported, never looped) | the census ratchet reads 0 harmful; `introspect_diff.sh` (both writers) differs ONLY on the census programs; `ownership_drop_gate` on both backends; the drop/poison/stack sweeps; compile time of the corpus measured before and after | M |
| **3** | Stop the union: `Function::append` no longer carries variable dependencies; each of the ~18 shapes computes its own in pass 2 (pattern captures, materialised views) — one shape per step, its cell the gate | phase 1's 18 cells green at each step; loft#2660's cells green; `own_sweep.py` reads CAUGHT on each cell with the cure switched off (the store-records rule: compiler, records and checker together) | M–MH |
| **4** | Retire the per-shape repairs the settlement makes dead (`adopt_fnref_ret`, 1466's site, the others the census names): each removed only when its cell still passes and the emission is byte-identical without it | per repair: its cell green, `introspect_diff.sh` IDENTICAL | S |
| **5** | The self-hosted front end follows (`selfhost/src/scope.loft`, `el_*`): the same settled protocol and no carried dependencies | gate E agrees on phase 1's cells; no agreeing program lost; the scope survey's agree count does not fall | S–M |
| **5** status | **Moved to @PLN91, 2026-11-30** ([1a-parser.md § Open](91-self-host/1a-parser.md#open), "Settled returns").  Phase 3's half is already ported (`el_vars` `strip_carried_deps` / `pass1_deps`, `viewed_in_pass_one`, `par_result_borrows`, the match-subject adopt); phase 2's settling is what the item carries. | — | — |

Each phase keeps the old answer beside the new one where it can (the census, the byte-identical
emission diff), so a phase that changes more than its census predicts goes red before it lands.

## Design questions

1. **How pass 2 reads settled returns.**  The returns are only known after pass 2's body
   analysis (`materialize_view_return`, `ref_return`), so `between_passes` alone cannot settle
   them.  Three mechanisms:
   - **Repeat pass 2 until the returns are stable** (recommended).  `parse_file` already re-runs
     from `data.reset()`, so a third pass is the existing code path.  It runs only for a program
     whose census is non-empty (43 of 2,557 today), so the other programs cost nothing.  Its
     premise, that a repeated pass 2 is idempotent where nothing changed, is phase 2a's probe.
     The cost is compile time on those programs, measured in phase 2 (the owner's rule: shipped
     code speed first, build cost measured).
   - **Callees first over the call graph**, iterating each recursive cycle to a fixed point.
     It is the exact form of the direction, but pass 2 is a whole-file parse in source order
     today; per-function ordering would restructure the parser.  It takes over only if 2a's
     probe falsifies the repeat.
   - **Re-run only the callers of a changed function.**  It is the cheapest at run time, but the
     parser cannot re-parse one function body on its own, so it has the same restructuring cost.
2. **The rule's home.**  Recommended: a rule in `formal/ownership.md` beside `(O-Move)`: *"a
   function's return protocol is one fact; every call reads its final value, and a variable's
   dependencies are those of its final pass"*.  It is cited at `between_passes`, at the repeat,
   at `Function::append`, and at each phase-3 shape site; its first guard is loft#2660's cell.

## Cross-arc dependencies

- loft#2660 closes with phase 3, and its cell flips there.
- The self-host port (@PLN91) owns phase 5: [1a-parser.md § Open](91-self-host/1a-parser.md#open).
- @PLN232 (`-> &T` returns, shipped — `@FR-B-RefType-Return` in
  [formal/binding.md](../formal/binding.md)) reads `returned().depend()` to check that a return
  names one parameter (its Q4), so settling `returned()` removes a class of stale `Deps` its check
  would otherwise read.
- The store-records checker (`STORE_RECORDS.md`, @PLN228): each phase-3 shape updates the
  records and must read CAUGHT with its cure off.

## Pass 3: each change it makes is a pass-2 defect

**The owner's ruling (2026-11-30).**  Pass 1 builds the program's basics.  It cannot fill in
every type, because a type or function is often declared later in the code.  Pass 2 has all the
information and must get everything right; anything a further parse would change is a defect
in pass 2.  So pass 3 is a debugging aid, off by default (`LOFT_PASS2_REPEAT=1`, bound 1), and
with it off `LOFT_RETURN_DRIFT=1` reports a program in which a caller read a return pass 2 then
changed.  The census counts those programs (`scripts/return_drift.py`, `repeated-programs` in
`index/return_drift.tsv`, a ratchet that may only fall).

**The defect, one class.**  Pass 2 lowers bodies in source order.  A caller lowered above its
callee reads the callee's PASS-1 return protocol, and pass 2 then changes that protocol when it
lowers the callee.  The caller's own lowering (which store it frees, which value it copies, which
diagnostic it raises) rests on the stale answer.  Pass 3 lowers the caller again against the
settled protocol, and that difference is what it reports.

**Measured 2026-11-30** on f946a7c444 (`LOFT_RETURN_DRIFT=1`, every corpus program): pass 3
changes 133 return protocols in 31 of 3607 programs, plus 117 in the self-hosted C generator
(`selfhost/front/cgen.loft`).  Every program settles after the one pass 3.  Without pass 3, one
suite cell fails: `O-Borrow-Final/2660b-…` leaks 5 `Node`s on both backends.  On PR #2720, the
`cgen_decode_view` diagnostic only pass 3 raises is one of these callers: the diagnostic is
true, and pass 2 missed it.

**Why pass 1 answered differently**, by the changed function (`[]` = no dependency, `[n]` = a
borrow of attribute n, a buffer attribute when the function has one):

| Cause | Functions | Example, as traced (`LOFT_STATE_TRACE=1`) |
|---|---|---|
| It calls a function declared BELOW it | 26 | `gc(n) { match n { NdSpan { inner } => id_below(inner), _ => n } }`: pass 1 reads `id_below`'s return before it exists, so the arm has no dependency and the join reads as a borrow of `n` (`["n"]`); pass 2 reads `id_below` as a borrow of `inner`, a local viewing `n`, and copies into `__retbuf` (`[1]`) |
| It is RECURSIVE | 5 | `f(n) { match n { NdSpan { inner } => f(inner), _ => n } }` (2660b): the same as above with `f` reading itself.  Under today's delivery rules it has NO fixed point: reading `[0]` gives `[1]` and reading `[1]` gives `[0]` (a fresh arm joined with an argument is a borrow) |
| A shape pass 1 lowers differently, though all it needs is declared above | 43 | `pick_vec1022(vb, take) { if take { vb.ps } else { [P1022 { x: 9 }] } }`: pass 1 builds the vector literal without its backing store (`__vdb_1` is minted on pass 2 only), so the `else` arm reads as a borrow and the return is `["vb"]`; pass 2 mints it and returns `__retbuf` |
| A lambda, or a function the census found no source for | 59 | not yet traced one by one |

**What closes each.**  The first two rows read a return nobody had settled, and only a call
that passes a reference other than a parameter can make the passes disagree (a borrow of a
parameter is the same borrow on both, `Parser::close_late_borrows`).  A return site whose value pass 1 read through such a
call copies into the buffer on both passes (`note_unsettled_call`, `ret_site_reads`, the
`MergeAttr` leg of `classify_ret_promotion`; `LOFT_NO_UNSETTLED_COPY=1` turns it off): a copy
is sound whatever the callee answers, and pass 2 keeps the protocol pass 1 handed to callers
lowered above.  Only the site counts, not the body: a tree written back by recursion (`t.left =
insert(t.left, k); t`) returns its parameter and keeps its borrow, where a copy per level would
copy the whole tree.  The third row is a pass-1 defect that pass 1 can fix: it has every type
it needs and lowers the shape differently.  Each fix is measured by the
census: the row's count falls, and a program whose functions pass 3 no longer changes leaves the
list.

**Closed so far** (each measured by diffing the emitted IR with pass 3 off and on):

- A return read through a call nobody settled — the function itself, or one declared below
  (a name with no definition whose call pass 1 left untyped; a method such as `len(v)` is
  none) — copies into the buffer on both passes, when the call is handed a reference that is
  not a parameter.
- A closure factory publishes its callee-frame note on pass 1 as a placeholder
  (`Deps::callee_frame_seen`), and a caller reads the note in that one form: a caller reads only
  whether the fn-ref owns a closure record, never the callee's frame number.

Two cures were built and removed, because they changed answers (the curated cargo set, which
the language suite does not run): copying where a vector-returning function's return site holds
a vector pass 1 left unbacked (`return [lit]; … a`), which nested a copy inside the copy a vector
return site already makes and appended the buffer to itself (`[4,5,6,4,5,6]`); and counting a
parameter passed in another position (`twin(n, b, a)`), which turned `pick`'s borrow into a
copy.  Neither changed an answer between the passes, only the IR.  The census counts 28
programs that read a protocol pass 2 then changes (`index/return_drift.tsv`); the 7 whose code
pass 3 changes are those two classes, and no answer differs in any of them.  **Open**: the
self-hosted C generator (`selfhost/front/cgen.loft`).  There pass 3 still changes code, and a
move between "fresh" and "its own buffer" does change a caller: `proven_params` places its
`__ref_2` for `flags = candidate_params(b, d)` differently.  Its four remaining stale reads
include two text returns.

**Validating pass 2 beyond the return protocols.**  `scripts/pass3_check.py` forces pass 3 on
every program (`LOFT_PASS2_REPEAT=always`) and compares, inside one process, each function's end
state from the state trace (its return and every variable's type and dependencies, for the
functions both passes lowered) and the diagnostics.  Positive control: 2660b with
`LOFT_NO_UNSETTLED_COPY=1` names `probe`'s `recv`.  Over the corpus it finds what the protocol
census cannot see: end states differ in 40 programs and diagnostics in 75, and no protocol
differs.  The classes, each still to fix:

Most of the first findings were pass 3 reading what pass 2 left in per-parse tables, not pass-2
defects: `text_link_kinds` (every first bind read as a second of the other kind, reversing the
`text-link-kind` error), `amp_vector_locals` (the earlier `v = [..]` lost its backing) and
`complexity` (charged twice).  Each is now cleared in `reparse_main` with the other per-parse
tables; each is written on pass 2 only, so the clear changes nothing before pass 2.  So are
pass 2's progress tables (`referenced_assigned`, `demote_declined`, `positionless_loops`,
`field_read_counts`), pass 2's scope records (`bound_in_block`, pass 1's lookahead entries
kept) and the `&` link partners (`amp_vector_link_partners`).  Corpus after them: pass 3 adds no
diagnostic and changes no protocol, and end states differ in 2 programs, neither in code:

- `heal` (F-Order structs-below) — fixed: pass 2 abandoned a first construction of
  `Unit { hp: 99, ..u }` on meeting its `..u`, because pass 1 skips a literal of a type it cannot
  name yet and so never recorded it as an update (`update_literals`).  Pass 1's skip now records
  a spread that starts an entry of the literal (not a range's `..`), and the construction shape
  check accepts `Name { ..base }`, which did not parse for a type declared below.
- 2702: the protection of a plain parameter handed to a `&` callee declared below is the same
  ops on both passes; pass 2 adds it after the body as the late-callee witness `__prb_x`, pass 3
  during the body as `__ref_1`, because by then the callee is known.  Not a defect.

**The self-hosted C generator** (`pass3_check.py --lib selfhost/src --lib selfhost/crt/src
--mem 8 --timeout 900 selfhost/front/cgen.loft`): pass 3 changes the code of 5 of its 3252
functions.  None of the five was a pass-2 defect: pass 3 began each body with
the variable table, return and attributes pass 2 began it with, but with pass 2's BODY where pass
2 had read pass 1's, and `parse_code` reads that body as its lookahead (`(N-Index)`'s length
locals: `k = len(mine); mine[k - 1]` trusted or not).  `BodyStart` now restores the body too,
and pass 3 changes the code of none of the 3252.  The six "borrow-set" callers the stale-read
report names are no use-after-free: the frees are placed from the final protocols (traced with
`LOFT_TRACE_DB=1` on a reduction, `pick(x: Cx) -> Cx { x }` above `struct Cx`).  Pass 1 cannot
type a parameter whose type is declared in a file it reaches later (`x=unknown(4844)`), so such
a return reads as fresh on pass 1 and as a borrow on pass 2; no code changes with it.  A diagnostic pass 3 DROPS is counted apart as a replay gap: pass 3 does not
create again what pass 2 created once (`instantiate_template` returns an existing instance before
its bound check), so it is no pass-2 defect.

Pass 3 is itself not a perfect replay: a definition pass 2 creates is lowered once, and per-parser
tables pass 2 fills stay filled.  So a difference is a lead to read, not yet a verdict.

## Documentation

- `formal/ownership.md`: the rule (Q2); `OPEN:` and the D-own entry for loft#2660's class.
  **Done** — `(O-Borrow-Final)`, its list clause in 96e2c8203e and its call clause in
  fc21830238; no deviation entry was opened, so `OPEN: 0` stands.
- `COMPILER.md` / `INTERNALS.md`: the passes, and when pass 2 repeats.  **Done** — COMPILER.md's
  pipeline in fc21830238; INTERNALS.md does not describe the passes, so it has nothing to say.
- `STORE_RECORDS.md`: what a call's summary reads once returns are settled.  **Done** — § Return
  summary, in the closing commit.
- `OWNERSHIP_MODEL.md`: the pass-1 union retired.  **Nothing to change** — it never described
  the union.
- `CHANGELOG.md`: Bug fixes (the leak class).  **Done** — phase 3's entry, completed for a
  callee declared below in fc21830238.
- The `loft-codegen` skill: "a return protocol is settled; do not repair a caller for a stale
  one" in § Zeroth.  **Done** — in the closing commit.

## See also

- loft#2660 (the diagnosis and the corpus measurements), loft#1466, loft#1181 (`adopt_fnref_ret`).
- [formal/ownership.md](../formal/ownership.md) `(O-Move)`, `(O-Borrow)`;
  [STORE_RECORDS.md](../STORE_RECORDS.md); [DESIGN_PROTOCOL.md](../DESIGN_PROTOCOL.md).
- [@PLN233](https://github.com/loft-lang/plans/issues/233); [@PLN232](232-place-returns.md).
