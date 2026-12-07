<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P2–P4 — joins, mixed locals, callees: the steps

Design for P2 (R2), P3 (R1) and P4 (R3, D4's A1) of [README.md](README.md).  Each `file:line
fn` was read on this tree: the line is the decider's, the function the one enclosing it.
"(unverified)" marks a claim no read settled.  Nothing here is built.

## The step gate (every step)

A step passes when all four hold, on the interpreter and the C backend (`--native`):

1. **Census** — P0's emitted-decider census over the corpus: the step's group falls, no other rises.
2. **Emission diff** — `scripts/introspect_diff.sh <old> <new>`, and with `--c`: DIFFERENT only
   in programs with the step's shapes, each read; every other function IDENTICAL (README § The
   plain path carries nothing).
3. **Run** — old and new binary over the suite (`make suite ARGS="--mode both-c"`) and the
   corpus: identical output; `LOFT_STRICT_STORES=1`, `LOFT_POISON=1` and the leak gate clean;
   `scripts/own_sweep.py` CLEAN.
4. **Falsify** — `make falsify GUARD=<cell> REF=<commit>`, `<commit>` a throwaway build with the
   placement moved one arm or one statement wrong: the cell must FAIL there.

The source floor (`scripts/runtime_lifetime.py --against origin/main`) is read per phase.

## The one technique: a transfer nulls its source

Every decider here asks at run time *is the store this name holds the one that was handed
on?*  The static answer is the invariant's second clause: a transfer is a move that nulls its
source.  The path that hands a store on nulls the source, or the release is placed only on the
paths that did not; the release frees what its name holds.  A free of the sentinel is the null
test RUNTIME_LIFETIME.md allows: a no-op in `loft_free_ref` (`src/c/loft_rt.h:2349`,
`store_nr == 0xFFFF`), and the interpreter already resets a freed slot to the sentinel so a
re-entry's free is one (`src/state/codegen.rs:2848` `generate_set_inner`).  Two forms:

- **Per-arm placement** — the join written out per arm (`sink_return_branch`,
  `src/scopes/free_vars.rs:1702`; `Scopes::sink_set_into_arms`, `src/scopes/arm_lift.rs:151`),
  each arm releasing, hook then free, the sources it did not deliver: loft#1515's hook rewrite
  (`move_join_hooks_into_arms`, `src/scopes/returns.rs:232`) extended to the free.
- **Move by null** — where the join cannot be written out, the delivering arm nulls its source
  after the value is taken, and the common release frees null on that path.

## P2 — joins distributed into their arms (R2: M2-C, M3-G4)

**Goal:** every return site and join arm releases, hooks and copies for the source it
delivers, so no release asks which arm ran.

### Current code

| Group | Site | What it decides |
|---|---|---|
| G4 | `src/scopes/free_vars.rs:732` `Scopes::free_vars` | at a return whose `ret_var` is a record, EVERY record free of the sweep becomes `OpFreeRefIfDistinct(w, ret_var)` — not only the sources of the join |
| G4 | `free_vars.rs:801` `free_vars` (loft#2295) | the same, against the hoisted `__ret_N`, in the join leg |
| G4 | `free_vars.rs:831` `free_vars` | each `null_arm_record_sources` entry freed unless it is `__ret_N` |
| G4 | `src/scopes/get_free_vars.rs:1032` `get_free_vars` | a literal's buffer whose adopting local is a return source |
| M2-C | `free_vars.rs:775`/`:822` `free_vars` | the hook of each join source, guarded by `OpDistinctStore(src, __ret_N)` |
| M2-C | `free_vars.rs:1865` `hooks_follow_returned_frees` | the hook ahead of every G4 free, guarded the same way |
| M2-C | `get_free_vars.rs:890`, `:945` `get_free_vars` | the hook and free of a lifted `??` result, guarded against each witness and against `lift_extra_witnesses` (loft#2648) |
| M2-C | `src/parser/control.rs:10315` `unless_source_is_buffer`; `:12689` `materialize_vector_return_into` | the return copy skipped when the joined source IS the buffer (loft#2673, loft#2694) |
| M2-C | `free_vars.rs:840` `free_vars` | the promoted buffer's entry witness — left to P4 S3 (it is `(O-Buffer)`, R3) |

Static facts already there: `collect_return_sources` (`returns.rs:168`) names a return's
sources; `return_has_null_arm` (`returns.rs:677`); `join_arm_hand_offs` (`returns.rs:443`)
classifies each arm as Whole / Member / Nothing; `Own::Join` (`src/use_analysis.rs:1935`) marks
a value whose arms split.

### Progress

| Step | State | Commit | Evidence |
|---|---|---|---|
| S1 | DONE | `77580ebc00` | `probes/p2/j1–j10`, every cell right on both backends at `d073ae48fd` |
| S2 | BUILT, gated | `0c974d0226`, `77580ebc00` | run gate clean over the 52 changed corpus files; falsified; census below |
| S3 | BUILT, cut, gated | `fb321ae956` | probes and cells right on both backends; falsified; the S2+S3 run gate is clean over 225 files (52 corpus, 173 suite cells); reach in the corpus: 1 decider |
| S4 | BUILT, gated | `ff1d4a2d08`, `ad2cd57ae4` | `a ?? b` over a local subject takes S3's placement (`f() ?? b` does not, S4's record); the run gate is clean over the 15 files S4 changes (3 corpus, 12 suite cells); the release placement is the code S3's falsifier went red on; the alias check is inert (S4's record) |
| S5 | BUILT, gated | `e946ac8677` | a `??` tail whose subject is the buffer copies its default arm in place; the corpus emission is identical (no program has the shape), 2 suite cells change, run gate clean; falsified on the 2673 cell |
| S6 | measured, built, red, reverted | `025a7c63fd`, reverted `8cb68634b6` | the residue is keyed `??` lifts that own on one arm and view on the other — P3's mixed local (S6's record) |
| S3/S4 widened | BUILT, gated | `04bffb4717` | a literal record arm, and a sweep that names a source only as the witness of a guard on a local of another alias class, take the per-arm releases; run gate clean over 112 files (19 corpus, 93 suite); IR M3 −23 over the joined tree |
| S7 | moved to P4's end | — | its condition (the census at zero for P2's groups) cannot hold inside P2: what is left is P3's and P4's (S7's record) |

Census, S2 against `d073ae48fd` (`runtime_lifetime.py --emitted --c`): IR M3 1682 → 1074,
C M3 2377 → 1338, bytecode M2 1734 → 1127 and M3 2454 → 1846; IR M2 and C M2 −1 each; no
other group moves except C M13 +1 (S2's record).  S3 on top: IR M3 1074 → 1073, C M3
1338 → 1337 (S3's record says why so few).  S4 on top: IR M3 1073 → 1057, C M3 1337 → 1321,
bytecode M2 1126 → 1112; IR and C M2 +2 in one file (S4's record).

### Steps

**S1 — probe the join matrix (XS).** `probes/p2/`, one join shape per cell, hand-computed
output, store and hook counts: `if c {a} else {b}` over owned locals; `if c {S{..}} else
{null}`; `a ?? b`; `alt(x) ?? x`; `if c {src.h} else {L}`; each in a loop pass; a keyed and a
`-> vector` join; `palt(p) ?? p` onto the buffer.  Per cell, today's census line and the sites
that fired; and how many of `:732`/`:801`'s conversions guard a local outside the return's
alias set (`return_sources` and their deps).  Red: a cell the build answers wrong is a shipped
defect, fixed or filed first.

*Record (2026-12-05).*  Ten cells, `probes/p2/j1–j10`: two owned locals (j1), a literal or
`null` (j2), `a ?? b` (j3), `alt(x) ?? x` (j4), a member against a local (j5), a `-> vector`
join (j6), three nested arms kept across a loop (j7), an early `return` of a join inside a loop
(j8), a named local adopting an arm's fresh record (j9, the `par` t4 shape) and `best = cand`
onto the buffer (j10, the 150-i306 shape).  Each prints its hooks; every cell matches its
hand-computed sequence on the interpreter (`LOFT_STRICT_STORES=1 LOFT_POISON=1`) and on
`--native` (leak check), so no shipped defect was found.  j5 as first written, with a hook on
the member's type, is refused at compile time (`copy-of-droppable`), so the cell carries no
hook.  Reach of the wholesale conversion: in j1, j3, j4 and j7 it guards a `__disp_N`, the
displaced snapshot of a rebind, which is null at the return and never a return source.

**S2 — narrow G4's wholesale conversion to the alias set (S).** `:732` and `:801` convert only a
free of a local in `return_sources`, a dep of one, or a local the parser renamed onto the return
buffer (`is_promoted_ret_buffer`, `free_vars.rs:58`); every other record free at a return goes
back to a plain `OpFreeRef`.  `hooks_follow_returned_frees` follows (it only guards hooks of
converted frees).  Byte-identical: every function whose return frees only alias-set locals.
Compare: the gate; the diff is a conditional free turning plain, nothing else.  Red: a use
after free under `LOFT_POISON` in the cells that motivated `:732` (the 150-i306 `choose` shape,
the `par` t4 catch) — if one goes red, the alias set misses a route and S2 stops there.

*Record (2026-12-05).*  Built as an IR pass on the closed program rather than in the scope
pass: the scope pass's temps (`__lift_N`, `__disp_N`) are minted while it runs, so a return
sees no complete body there.  `opt::alias_guards` (`src/opt/alias_guards.rs`, run in
`compile::close_program` after `prebuild_guards`) partitions each function's locals into
may-share-a-store classes, flow-insensitively: a `Set` joins its target with every name its
value may evaluate to; a call naming two or more store holders joins them (except a release, a
store comparison and a record's content copy); a local joins its type's deps; all arguments
and captured locals form one class.  A guard `OpFreeRefIfDistinct(w, r)`, and a hook under
`OpDistinctStore(w, r)` that itself tests `w` for a store, is lowered to its distinct answer
when `w` and `r` are in different classes and `w` is a store-holding local that is not an
argument, captured, or `skip_free`.  It covers every guard of that form, not only the
return's.  Open question 2 is answered by it: no renamed-buffer set is needed, since every route
to the returned store is a class edge.  Switches: `LOFT_NO_ALIAS_GUARDS=1`,
`LOFT_ALIAS_GUARDS=report` (BOTH_BACKEND_SWITCHES.md § Lowering: store guards with one
answer).

- First version: the emission changed in 53 of 638 corpus files.  The run gate (old against new
  binary, interpreter under STRICT and POISON, native with the leak check) went red on one,
  `tests/scripts/2021-a-returned-branch-arm-…`: a use after free.  The pass read a block's
  value as its last operator, and a scope-exit free can follow the value
  (`{ …; __ref_p2_1; OpFreeRef(__lift_1) }`).  Every operator of a block is now read.  After
  the fix, 52 of 638 files change and the gate is clean over all 52 on both backends.
- Falsified: a build that lowers every guard regardless of the partition fails j1, j3, j7, j9,
  j10 and the 150-i306 cell with a use after free under `LOFT_STRICT_STORES`.
- The decided guards are mostly against a temp that holds no store at the return (a
  `__ref_N` buffer the caller never filled, a `__disp_N`) and between a local and a
  `__retbuf` that the return copies into.
- C M13 +1 in one file (`a-value-read-and-dropped-is-built-outside-the-store.loft`): with every
  free at a return now plain, the C writer emits the return's cleanup inline instead of a
  `goto` to the shared one, so the existing work-text park is written once more on the same
  path.  No new mechanism; P4 S8 removes the park.
- `hooks_follow_returned_frees` and the scope-pass conversion stay as they are: the pass
  lowers what they emit.  Retiring them is S7's.

**S3 — per-arm release for a sinkable return join (M).** Where `sink_return_branch` accepts
the join (arms a variable, a call, a null, nested `if`s), the join leg (`free_vars.rs:750–878`)
binds per arm and places in each arm the hook and free of every `null_arm_record_sources`
member it does not deliver; `:822`'s guarded hook and `:831`'s free for them are not emitted.
A Member arm releases the record whole after its copy, as `inject_per_arm` does for the hook.
Byte-identical: every non-join return and every join the sink declines.  Compare: the gate, S1's
cells first.  Red: a leak on an arm that skips a source, a double free on the delivering arm.

*Record (2026-12-05).*  The design's "binds per arm" is wrong: with `__ret_N` bound once per
arm, the second bind is a reassignment, and a reassignment copies (`@FR-B-Copy`, P2-R1).  The
copy was returned and the source leaked (j1, j3, j7 under STRICT).  Built instead: the join
stays one value bound once, and each arm's releases go into the arm block ahead of the value
it yields:

```text
__ret_1 = if c { hook(b); OpFreeRef(b); a }
          else { hook(a); if OpDistinctStore(a, __rbw_a) OpFreeRef(a); b };
```

`Scopes::join_released_per_arm` (`free_vars.rs`) takes this form only where nothing can make it
wrong; every other join keeps the guarded leg.  The conditions:
- every arm's value is a source local or `null`, as the last operator of a block (a call may
  answer a source's store);
- every source is a record of this frame or the promoted return buffer, which keeps its entry
  witness (P4 S3's);
- no source or arm local views another source;
- the sweep that follows names no source (loft#2194: a sweep witnessed by the buffer read it
  after its release had reset it);
- no witnessed source, no rebound parameter, no view-guarded buffer, and no
  `OpFreeRefOrHandUp` return.

`LOFT_NO_ARM_RELEASE=1` keeps the guarded leg everywhere.  In j1 and j7 the deciders that remain
are the entry witness alone.

- Falsified: a build that releases the delivered source instead of the others fails j1 with a
  double release and j7 with six stores never freed.
- Not reached: j3's `a ?? b` lowers to `if OpConvBoolFromRef(a) a else b`, bare variables
  with no block to take a statement.  A bare arm needs a block of its own, with a scope (S4).
- Gated: base against S2+S3 over every file whose emission changes (52 corpus files, 173 suite
  cells), interpreter under STRICT and POISON and native with the leak check: no output differs.
  The 8 interpreter and 7 native failures in that set fail the same way on base.
- Reach: one decider in the corpus (IR M3 1074 → 1073).  A return join in real programs is
  rarely two locals: its arms are calls or `??` subjects, or its sweep names a source.  What
  S3 declines is what remains of G4, so S4–S6 carry P2's weight; each first counts the joins
  it reaches, from the census, before it is built.

**S4 — `??` chains and value blocks (S).** Extend `sink_return_branch`'s `sinkable` to the
`ncc` block (`free_vars.rs:1707`, today refused) so `return a ?? b` and `return alt(x) ?? x`
take S3's placement: the present arm delivers the subject, the default arm the default.
Compare and red as S3; cells `a ?? b`, `alt(x) ?? x`, a three-link chain.

*Record (2026-12-05).*  `ncc` was refused only because the sink BINDS inside the arms; S3's
form only adds statements ahead of an arm's value, so the `??` block is walked like any value
block (`join_arm_values`, `release_in_arms` in `free_vars.rs`).  `a ?? b` over a local subject
lowers to `if OpConvBoolFromRef(a) a else b`, bare arms with no block; a bare arm takes its
releases as `Insert([releases…, arm])` in the `if`'s arm slot.  loft#1476's
`free_record_in_omitting_arms` gives a bare arm the same form, and both writers read it.  j3 and
j13 fall to the entry witness alone:

```text
__ret_1 = if OpConvBoolFromRef(a) { hook(b); OpFreeRef(b); a }
          else { hook(a); if OpDistinctStore(a, __rbw_a) OpFreeRef(a); b };
```

- **Sources apart, for S3 and S4 alike.**  A source bound from a call that may answer another
  source (`a = id(b)`, `__ncc_1 = alt(x)` beside `x`) could hold that source's store, and the
  arm handing it up would release the other.  Every pair of sources must now be in different
  classes of S2's partition (`opt::alias_guards::partition`, read over the body as the parser
  left it and the return being rewritten).  A source the parser body does not name is a temp of
  the scope pass, whose writes that body does not show, and is refused.  `alt(x) ?? x` (j4)
  declines on this condition.
- **Not falsifiable today.**  No program reaches two sources that share a store: a bind of a
  borrowing call copies (`a = id(b)` emits `CopyRefOrNull` into `a`'s own store, P2-R1), and a
  borrowing `??` subject is copied into the buffer, which leaves the join with one source (j11,
  j12).  A build without the check answers every cell right.  The check stays as the stated
  invariant; it is recorded inert, not falsified.
- **M2 +2, in `2561-a-record-copied-out-of-a-view-…`** (`arm_local`, `arm_call`): the buffer's
  entry witness is now written in each arm that does not hand the buffer up, where it was once
  after the join.  On each run the frame tests less: one test on a null arm, none on the
  delivering arm, where it made two.  The entry witness is P4 S3's.
- **`f() ?? b` is not reached (j14).**  The sweep after the join holds the guard on `f`'s call
  buffer, `OpFreeRefIfDistinct(__ref_1, __ncc_1)`, with the subject as its witness, and `f` may
  answer its buffer, so `__ref_1` and `__ncc_1` share a class.  Releasing the subject ahead of
  that guard is not provably harmless, so the join keeps its guarded leg.  `buffer_guards` (P1
  S5) removes that guard only later, on the final IR, once the buffer proves never filled.  The
  call's buffer is G1's question, P4 S1's summary.
- Reach: IR M3 −16 over S3.  What remains of G4 is joins whose arms are calls, or whose sweep
  names a source (j14's shape among them).  S5–S6 take the calls, from the parser side.

**S5 — the return copy per arm (S).** `unless_source_is_buffer` (`control.rs:10312`) and
`materialize_vector_return_into` (`control.rs:12656`) copy into the buffer unless the source
is the buffer.  Where the join is at the return, the parser writes the copy into the arms that
do not deliver the buffer and none into the arm that does (`(F-Ret)`, the arm is the path).
Where the source is a LOCAL bound from a join earlier (`x = if k == 0 {mk(32)} else {x}; x`),
the question is the local's, not the join's: it stays to P3 S5.  Compare: the gate; cells
loft#2673 and loft#2694.  Red: a zeroed record or `[]` (the copy reading a cleared buffer).

*Record (2026-12-05).*  Reach first: across the corpus and the suite (2,525 programs) the
return copy's store test against a hoisted join (`OpDistinctStore(___ret_join_N, buffer)`)
appears 8 times, in 2 programs, both cells written for it (2673, 2671).  The shape is
`palt(p) ?? p` returned: the `??` temp is renamed onto the buffer in pass 1, so the join's
present arm IS the buffer, and loft#1368's hoist (`___ret_join_N`, a borrowing branch bound
whole) copied the join into the buffer under a test of which arm ran.

Built at that hoist (`block_result`, `control.rs`): a `??` tail whose present arm is the
promoted buffer has its default arm copied into the buffer where it stands
(`materialize_return_into` with `ret_buffer_tested_absent` set, so the copy takes no self-copy
test — the buffer has just tested absent there), and both arms then answer the buffer, so the
hoist is not taken:

```text
__ret_1 = { __ncc_1 = palt(p); if OpConvBoolFromRef(__ncc_1) __ncc_1
            else if OpRefIsNull(p) null else { OpDatabase(__ncc_1); OpCopyRecord(p, __ncc_1); __ncc_1 } };
```

`materialize_return_into` also leaves a leaf that IS the buffer alone (`@FR-F-Ret`, loft#2673:
copying the buffer into itself cleared it first).  `LOFT_NO_NCC_ARM_COPY=1` binds the join
whole again.

- A first cut excluded the buffer from `is_borrowing_branch`'s count, so the hoist was not
  taken — and then nothing copied the default arm: the delivery read a `??` that yields the
  buffer and handed `p` up raw, the loft#1368 aliasing.  The copy belongs where the hoist is
  declined.
- Falsified: a build that skips both the arm copy and the hoist fails the 2673 cell.  j16
  (`palt(p) ?? p` written through) stays green under it, because the caller's bind copies.
- 2673's deciders 47 → 31; the corpus census does not move (no corpus program has the shape).

**S6 — bind-site joins of a lifted `??` (S).** `get_free_vars.rs:890`/`:945`: a `??` whose
result a local binds and whose arms are locals or temps.  Sink the bind into the arms
(`sink_set_into_arms`); the arm that delivers a temp moves it (the temp is nulled behind the
bind, the precedent `lift_delivered_move`, `src/scopes/scan_set.rs:2598`); the arm that
delivers a named local the bind copies (P2-R1) or moves when the local is dead after.  The local
then owns on every arm and its free is plain.  Compare: the gate; cells loft#2648, loft#2737.
Red: a double hook (loft#2737's shape) or a leak of the default.

*Record (2026-12-05).*  Reach first.  Lifts freed against a witness, over the 2,525 programs:
602 sites in 143 files, by witness — a call's buffer `__ref_N` 376 (G1, P4), a named local 139,
`__ret_N`/`__retbuf` 70, the rest 17.  Of the named-local ones, 56 lifts hold a `??`.  The
canonical bind `x = mk() ?? d` already has no store test (the default arm hands `d` over under
a path flag, `__hoff_d`, loft#1515); records and owned vectors already take the parser's view
model (`parse_ncc`, @PLN102 and loft#1506): the `??` temp owns, the consumer borrows.  What
remains is the KEYED kinds (hash, sorted, index, spatial, trie), which `parse_ncc` marks
never-free on purpose: a bind's `OpReplaceKeyed` takes the store and frees its source.  A
keyed `??` handed to a call (`ch(maybe(c) ?? d)`, cells 2643 and `Col-Group`) leaves the lift
owning on the present arm and viewing `d` on the default arm, released by
`OpFreeRefIfDistinct(lift, d)`.

Built and reverted: at `lift_set`, a lifted keyed `??` whose subject call was handed no store
gave the subject temp the lift's scope, cleared its never-free mark and dropped the lift's
witness, so the subject's plain release freed the call's store or null.  k2 and 2643 went
clean, guarded lifts 3 → 0 and 7 → 3.  The gate went red on two suite cells, each a double
free, falsifying the premise that a lift only reads:

- `N-Coal/a-spatial-or-trie-call-result-outlives-its-coalesce`: the lift is handed to a bind
  (`a = spatial() ?? d`), which frees what the subject now frees too.
- `L-CapHeap/a-lambda-reads-its-captures-inside-a-comprehension-…`: another leg still frees the
  lift under its own guard.

What consumes a lift is decided after `lift_set`, so the lift cannot make the subject the owner
there.  A local that owns on one arm and views on the other is P3's subject (one ownership per
local, S5's classifier), and the keyed `??` lift is one such local: it moves to P3, with
probes k1–k3 and the two red cells.  Corpus reach was nil (`IDENTICAL 638/638`); the census
did not move.

**S7 — retire the guards (XS).** Once the census reads zero, delete `hooks_follow_returned_frees`
(and `LOFT_NO_RETURNED_HOOK_GUARD`) and `free_vars.rs:822`'s guard.  Byte-identical over the
corpus (dead code).  Red: any DIFFERENT file — the census missed a shape.

*Record (2026-12-05) — P2 closes; S7 runs at P4's end.*  Measured with a logged decline per return
join over all 3,784 programs (374 with a join, 1,028 join legs): 61 took the per-arm placement
before the widening.  The declines, by cause:
- an arm that is not a local or `null` (543): ~340 literal record arms, now taken (S3/S4
  widened, falsified on j2); 180 user calls, P4's (a call's answer is G1/G3); 21 projections, a
  view's, P3's;
- the sweep names a source (249): every one as a guard's WITNESS (601 `OpFreeRefIfDistinct(w,
  src)`, 79 `if OpDistinctStore(w, src)`), now taken where `w` is of another alias class.  That
  class condition is inert today: no lowering produces a witness sharing a source's store (the
  block-bound local of loft#2194 is handed over by a path flag and guarded against `__ret_N`;
  probe `e2-a-source-adopted-from-a-block-bound-local.loft`); kept as the stated invariant;
- a source that is not the frame's own record (117), a bare arm (32), a rebound parameter, a
  view-guarded buffer, a witnessed source or a hand-up return (23): P3's, P4's and P5's.

The widening adds IR M2 +15 and C M2 +12: the buffer's entry witness written in each arm that
does not hand the buffer up (P4 S3's; each run tests less).  What remains of P2's groups (M2-C,
M3-G4) is the other phases' to remove, so S7 — deleting the guard machinery once the census reads
zero — moves to the end of P4, the last phase whose shapes it waits on.

## P3 — one ownership per local (R1: M2-B, M3-G5's own half, the `__own_` witness)

**Goal:** each local either owns on every assignment or views on every assignment, decided once
per local at compile time; no release asks whether a local still names a temp's or a witness's
store.

### Current code

| Group | Site | What it decides |
|---|---|---|
| M2-B | `src/scopes/scan_set.rs:2239`, `:2274`, `:2290` `Scopes::scan_set` | at a rebind, whether the local names a hoisted lift's store (`lift_viewers`): let go, or free |
| M2-B | `scan_set.rs:2309` `scan_set` | the displaced free declined where the local names a view temporary's store (`view_temps`, loft#1323) |
| M2-B | `src/scopes/drops.rs:85` `lift_viewer_guard` | every release leg of the sweep, the same lift test |
| M2-B | `get_free_vars.rs:922` `get_free_vars` | scope-end twin of `:2309` |
| M2-B | `get_free_vars.rs:1065` `get_free_vars` | a value-branch local's arm buffers, freed where it names none |
| M2-B | `src/scopes/tuple_members.rs:208` `claimant_disarms` | a tuple member's claimant disarmed by identity |
| M2-B | `scan_set.rs:3071` `kept_displaced_free`; `:3339` `disarm_at_release` | a kept local's displaced snapshot; a work-ref disarm |
| witness | `src/scopes/witness.rs:315` `owner_witness_locals`; `scan_set.rs:2609`, `:2649`, `:2672` `scan_set`; `free_vars.rs:853` | `(O-Witness)`, `doc/claude/formal/ownership.md:448`: the `__own_<name>` slot, released by `OpDistinctStore(w, v)` at a view assignment |
| G5 | `src/state/codegen.rs:2844` `generate_set_inner` (projection half); `:3600` `free_stashed`; `:6565` `set_var` (a `&` install); C twin `src/c/body.rs:6998`, `:7013` `loft_free_displaced` | a rebind's displaced store freed unless it is the container's / the new store |
| G5 | `src/parser/objects.rs:8165` `parse_object_inner`; `get_free_vars.rs:1445` (loft#2145 `view_rebound`); `src/scopes/args.rs:1060` `keep_viewed_displaced` | the same question at a construction, a `&` callee's write-back, a call bracket |

The machinery P3 builds on: `collect_views_to_materialise` (`src/scopes/view_walk.rs:426`), the
P2-R1 `ViewWalk` that decides per ASSIGNMENT whether a bind's copy is elided
([p2-r1-bind-copies.md](../236-feature-crossings/p2-r1-bind-copies.md)).  The witness exists
because that decision is per assignment: one assignment owns, another's copy was elided.

### The per-local rule, and its risk

README's rule: a local whose assignments mix owning and viewing always owns — its view
assignments copy.  The risk is D2's tree result one level down: a descent (`x = mk_tree(); while
x.child != null { x = x.child }`) copies the remaining subtree at every step, quadratic, where
the witness keeps a view.  S1 measures it first.  If it holds, the fallback keeps the slot and
drops the test: `__own_` becomes the local's static OWNER — written at each owning assignment
(its previous store freed plainly once the value is computed, `(O-Detach)`), untouched at a view
assignment, freed plainly at scope end.  A store then lives until the next owning assignment:
more memory held, nothing observable.  Open question 1.

### Steps

**S1 — probe the per-local rule (XS).** Cells in `probes/p3/`, hand-computed, each with store
count: the walker (`cur: Node? = a; while cur != null { cur = cur.next }`, loft#1336); the
descent above at 1,000 and 2,000 nodes; mint then projection in a loop; `for … { x = alt(x) ??
x }` (loft#2699); a captured mixed local with an owner slot (loft#2131); a value-branch bind
rebound (`B-Copy/a-value-branch-bind-rebound…`).  For each: the copies the "always owns" rule
adds (`OpCopyRecord` count in `loft introspect`) and the run time on the tester laptop with
`--ship` at both sizes.  Prediction: the descent's time grows by about 4x per doubling under
"always owns", about 2x under the owner slot.  Red: the walker or descent cell answering
differently under either lowering.

**S2 — a witnessed mint releases plainly (XS).** `scan_set.rs:2609`, `WitnessSet::Mint` and
`MintReading`: the code's own comment says every copy into a witnessed local lands in a fresh
store, so the guard "declines nothing here".  Emit `release_witness` unguarded on those two
kinds.  Byte-identical: every function with no witnessed local.  Compare: the gate.  Red: a
double free in the `O-Witness` cells (the comment is wrong somewhere) — falsified by a build
that also drops the guard for `WitnessSet::Other`, which must go red.

*Record (2026-12-05) — S2 built* (tuxedo-pr2770-next 0e45e01ebc): `WitnessSet::Mint` and
`MintReading` release the witness plainly — opt-in under `LOFT_WITNESS_PLAIN_MINT=1`: PR #2770's
records ratchet read 15 findings in `a-view-taken-through-a-local-that-copies-on-a-later-pass-…`
(runs clean on both backends either way) — the guard is what tells the store records the
witness and the new value are distinct stores, so their half is owed before it runs by default.
*S2's premise holds; its findings are the records' (2026-12-05, measured):* with S2 on, the
records report 32 findings in 11 functions of four programs (2333, 2523, 2687 and
`a-view-taken-through-a-local-that-copies-on-a-later-pass-materialises`), every one "a copy made
at line N … freed".  All four pass on both backends under `LOFT_STRICT_STORES`, `LOFT_POISON` and
the native leak check.  Read at `in_loop` line 46: `prog = callee` lowers to `OpBindOrCopy` with
`callee` as both source and witness, so it takes the copy arm every pass — a mint, as the
classifier says; `__own_prog` still names the previous pass's copy, and the plain free releases
exactly that.  The records keep `__own_prog` aliased to `prog` across `prog`'s rebind to a fresh
copy, so they see the free end `prog`'s new store.  S2's records half is therefore: a rebind that
copies breaks the witness's alias (`store_records`), after which S2 runs by default — 377 fewer
IR identity tests (`__own_` witnesses 792 → 415 over the corpus).
*Built (2026-12-05):* the records read every copy the writers make after resetting the slot as
a fresh store (`reset_copies_fresh`: the join arms, a witnessed local's var copy, a call copy not
re-initialised in place) — the records report nothing over the 3060-program corpus with S2 on
by default, and the 32 findings return under `LOFT_RECORDS_NO_RESET_COPY_FRESH=1`.  The
falsifier that releases plainly on `WitnessSet::Other` too is CAUGHT by the records (2689: 7
findings, 2699: 13) and fails 2699 at run time.  O-Witness, B-Copy, O-Owner, B-View, O-Detach
and L-CapOwn pass on both backends (644 runs).  (An earlier reading here took
`prog`'s deps on `ps` for a view bind; the deps are the union over every bind of `prog`, and the
line-46 bind always copies.)  The
O-Witness cells pass on both backends (68 runs); the falsifier that also drops the guard on
`WitnessSet::Other` goes red on 2689 and 2699, both backends.  Over 600 `tests/scripts`
programs only witnessed functions change; elsewhere only the absolute bytecode addresses after
them move.

**S3 — a temp's store moves into the local (S).** Where a bind leaves the local naming a hoisted
lift's store (`lift_viewers`), the lift is nulled behind the bind — the move
`lift_delivered_move` already makes for a promoted buffer (`scan_set.rs:2598`) — so the local
owns it; the guards at `scan_set.rs:2239`, `:2274`, `:2290` and `drops.rs:85` become the plain
displaced free and the lift's plain exit free (of null on that path).  A projection of the
lift (`own = mk(n).bounds`) is not a move: the bind copies (P2-R1), or stays a view with a dep
on the lift and frees nothing.  Byte-identical: every function with an empty `lift_viewers`.
Compare: the gate; cells loft#2475, loft#2477, loft#2552.  Red: a store freed by both the lift
and the local, or by neither.

*Record (2026-12-05) — S3 built for the whole-store case* (tuxedo-pr2770-next).  A census of
`note_lift_viewers` over `tests/scripts` and the suite: 157 sites in 51 programs — 51 arm
lifts, 10 projections (`own = mk(n).bounds`), and 96 binds, of which 21 hand the local a
`?? return` arm's `_ncr_N` temp WHOLE and the rest an arm's projection or a slot read.  S3
moves the whole-store case: the temp is reset behind the bind (`Scopes::moved_temps`,
`OpInitRefSentinel`), so the local owns on every path and releases plainly
(`LOFT_NO_NCR_ARM_MOVE=1` keeps the view).  Taken only where every tail of the branch is such
a temp — an arm handing another local (`else { x }`) makes the local a view there, which is
S5's mixed local (2552's `local` lost a hook without this) — and never for a captured local,
which keeps its own let-go at the build (2756's `in_a_loop` freed twice without this).  The
2550 cell moves six times; a build that drops the reset frees a store twice on both
backends.  H-FreeTwice, H-Drop, F-Return, F-Ret, O-Witness and L-CapOwn pass on both
backends (436 runs); 2550 and 2552 read CLEAN under `own_sweep --cell`; over 600
`tests/scripts` programs only functions holding an `_ncr_` temp change.  The projection
binds go with S5.

**S4 — view temporaries the same way (S).** `view_temps` (`scan_set.rs:2309`,
`get_free_vars.rs:922`): the backing a bind of the local viewed (`__vdb_N`, a call buffer) is
moved into the local at that bind.  Then `kept_displaced_free` (`:3071`), `claimant_disarms`
(`tuple_members.rs:208`) and `disarm_at_release` (`:3339`), one per sub-step, each with its
cell (loft#1323, loft#2680, the tuple claimant cell).  Red: as S3.

*Record (2026-12-05) — S4 measured, folded into S5.*  A census of `view_temps` over
`tests/scripts` and the suite (every function the scope pass sees, the standard library's
included): 24,531 view temporaries — 24,418 VECTOR locals (20,286 viewing a literal's backing
`__vdb_N`, 4,132 a call buffer), of which 1,807 are rebound; 14 RECORD locals viewing a call
buffer, one rebound.  A vector lives inside its backing's record, so the backing cannot move
"into the local": the guard at a vector local's rebind asks whether `v` still names the backing
on that path, which is S5's per-site classification (A2), not a move.  S4 as written reaches
the one rebound record local; its guards go with S5's sub-step (a), and `kept_displaced_free`,
`claimant_disarms` and `disarm_at_release` with (b).

*P3 re-cut (2026-12-05), from the attribution in [inventory.md § Attribution by
witness](inventory.md#attribution-by-witness).*  P3 owns 30 % of the IR deciders left (1991 of
6699): the lift witnesses 738, the `__own_` witnesses 792 (415 with S2), the view temporaries
410, the `_ncr_` temps 51.  Its order from here: S2's records half, then S2 by default
(XS, −377, built); **S5 per site over the lift witnesses and the view temporaries first** (they are
twice the `__own_` residue), the `__own_` residue after; S6 as written.  P4 owns 62 % and is
ranked ahead of P3's S5 (README § Phases).

**S5 — the per-local decision replaces the witness (M).** `owner_witness_locals`
(`witness.rs:315`) becomes the classifier — all-owning, all-viewing, mixed (S1's lowering).
Sub-steps: (a) the witness ops (`scan_set.rs:2609`, `:2649`, `:2672`; `free_vars.rs:853`);
(b) the displaced frees whose witness is a projection's container — `generate_set_inner`
(`codegen.rs:2844`, the buffer half is P4 S3), `free_stashed` (`:3600`), `set_var` (`:6565`) —
with the C writer's `loft_free_displaced` (`c/body.rs:6998`, `:7013`) in the same sub-step;
(c) `objects.rs:8165`, `get_free_vars.rs:1445`, `args.rs:1060`.  Byte-identical: every local
with no witness and no G5 site.  Compare: the gate; every `O-Witness` suite cell,
`L-CapHeap/a-projection-bound-into-a-captured-local-…`.  Red: a walker reading a freed node, a
leak per pass, a captured local's slot holding the wrong store.

**S6 — the slot and the rule (S).** Under "always owns", `__own_<name>` is removed (the stored
variable field, with the program-cache format version bumped, ownership.md:496); under the
owner-slot fallback it stays, renamed for what it is.  `(O-Witness)` is restated with no
identity test, its cells re-asserted.  Byte-identical: the corpus, against S5's binary.

## P4 — callee summaries, conventions, and the reuse caches (R3, D4 A1)

**Goal:** what a callee does with its arguments and buffer is a compile-time summary, and the
caller's use of the result (D2) picks a lowering — and a compiled body — that needs no test.

### Current code

| Group | Sites | What it decides at run time |
|---|---|---|
| G1 — did the callee fill my buffer? | `get_free_vars.rs:970` (`paired_witness`), `:1057` (`witness_buffer`) `get_free_vars`; `:1481` `pair_literal_buffers`; `scan_set.rs:3081` `kept_displaced_free`; `free_vars.rs:1080` (`return <call>`); `codegen.rs:2844`, `:3600` (buffer half, `OpFreeRefUnlessEntry`); `src/host_store.rs:215`, `:223` `literal_clause`; `src/parser/members.rs:359` `write_back_call`; `src/return_field.rs:515` `apply`; `src/host_result.rs:576` `undo_view_returns` | free the buffer unless the result is it |
| G2 — did the callee rebind its parameter? | `src/parser/expressions.rs:5276` `rebind_local_heap_param`, `:5367` `rebind_param_through_link`; `objects.rs:7726` `parse_object_inner`; `src/parser/vectors.rs:9496` `vector_db_init`; `src/parser/work_buffer.rs:494` `promote_one`; `get_free_vars.rs:1421`, `:694`; `free_vars.rs:876`; `codegen.rs:4246` `release_caller_hidden_arg` | free the parameter unless it is the entry store (`(F-ParamRebind)`) |
| G3 — did the call answer its argument? | `get_free_vars.rs:913`; `scan_set.rs:1464`, `:2142` `scan_set` (`lift_join_witness`, `Own::Join`) | free the bound result unless it is the argument |
| M2-D | `members.rs:359`; `src/parser/match_fields.rs:1498` `subrule_run`; `vectors.rs:8257` `new_record`; `drops.rs:219` `vector_call_rebind`; `args.rs:951` `scan_args` (`amp_writeback`) | the same three questions at a write-back, a rule match, an element, a vector rebind, a link argument |
| M5 (callee half) | `src/scopes/closure_keep.rs:831` `fnref_call_rebind` | `f = keep(f)`: did `keep` hand back the same closure (`OpFnRefDetachShared`) |
| M8 | `src/native.rs:1602` `n_protect_store_frees`; `src/c/loft_rt.h:4114` `loft_protect`, read by `loft_free_displaced`; emitted at `expressions.rs:9473` (`parse_assign_op_inner`), `args.rs:926` (`amp_foreign`), `args.rs:1050`, `codegen.rs:4319` `gen_set_first_ref_call_copy` | a per-store count that declines a free while a `const` argument is protected |
| M11 | `src/state/mod.rs:736` `fnref_bufs`, `:2011` `hand_up_returned`, `:2071` `release_fnref_bufs`; `loft_rt.h:4222–4293` `loft_fnref_*`; `free_vars.rs:765` `OpFreeRefOrHandUp` | which frame owns a store a call through a function value returned |
| D4 | `loft_rt.h:2276` `loft_slice_give` (scanned inside `loft_free_ref`, `:2355`), `:3539` `loft_slice_take`, `:4144`/`:4165` `loft_park_take`/`put`; `src/c/loft_text.h:70` `loft_tp_give`, `:267`/`:279` `loft_wpark_*`; emitters `c/body.rs:1546`/`:1552`/`:1586` (work-text park), `:5757`/`:5774` (fn-ref park), `:11470` (slice carrier) | reuse of released memory, by a table |

The summary to extend: `Parser::callee_buffer_exits` (`expressions.rs:3826`; callers `:3781`,
`src/parser/contract.rs:44`) — whether every exit answers the buffer, whether one answers a
foreign store; chain calls recursed with a cycle guard.  The tree shape has a partial static
form with deciders of its own: `@FR-R-HostStore` (`host_store.rs`, `host_result.rs`, @PLN219)
hands `t.left = insert_rec(t.left, k)` a buffer in `t`'s store, then frees by identity
(`literal_clause`) and releases by record identity (`OpReleaseRecIfDistinct`).  P4 S4 replaces it.

### The lowerings (D2, the use decides)

| Use at the call | Callee body | Caller | Tests left |
|---|---|---|---|
| read (`find(t,k).v`) | as today | frees its buffer unconditionally after the read | none |
| bound, the summary says every exit answers the buffer | as today | adopts the buffer | none (P1 for the known cases) |
| stored back / bound with the argument dead after | **move body**: parameter `i` owned; each exit that does not answer it frees it (P2's per-exit placement); fresh results minted owned, no buffer | moves the place into the call (place nulled), stores the result | none |
| bound with the argument live after | **copy body**: the exit that answers parameter `i` copies it into the buffer | adopts the buffer | none |

A callee gets one body per use that occurs; the census counts them (README § D2).

### Steps

**S1 — the summary, with its first consumer: G3 for decided callees (S).** Extend
`callee_buffer_exits` into a per-(callee, parameter) summary: `answers` ∈ {always the buffer,
always fresh, always parameter `i`, mixed}, `rebinds(i)` ∈ {never, always, on some path},
`writes(i)`, `stores(i)` (kept elsewhere), computed on the callee's final IR with the existing
cycle guard (a cycle reads "mixed").  Its first consumer, so the step can go red: a bind of a
call whose callee answers "always fresh" or "always parameter `i`" takes the plain adopt or the
plain borrow instead of the `lift_join_witness` leg (`scan_set.rs:1464`, `:2142`,
`get_free_vars.rs:913`).  Byte-identical: every call to a mixed callee.  Compare: the gate; the
summary also printed beside `callee_buffer_exits` by `loft introspect` for every callee, and the
two read against each other where both answer.  Red: a use after free in the loft#1257 and
loft#2648 cells when "always parameter" is wrong, a leak when "always fresh" is wrong.

*S1 measured (2026-12-05), before building:* the call-buffer group's largest shape is the
answer's free `OpFreeRefIfDistinct(v, __ref_N)` (1706 sites over `tests/scripts` and the suite,
read by a census run where `opt::buffer_guards` runs; the guard over an always-null buffer is
already gone, P1 S5).  By what binds `v` (one bind at 1520 of them):

| `v` is bound from | sites | the question S1 must answer |
|---|---|---|
| a call handed `__ref_N` as its buffer | 745 | does the callee answer its buffer on every exit? Deps: none 409, the hidden buffer only 323, `buffer_exits` already `Some(false)` 13 |
| a call returning a parameter (`either(a, b)`), the buffer reached through an argument | 606 | "always parameter `i`", and is argument `i` the buffer's store |
| a construction into the reuse buffer (`_comp_1 = {…; __ref_p2_1}`, minted only while null) | 147 | none: `v` names the buffer, the guard never frees |
| no `Set` but its null: minted in place (`cv = null; OpDatabase(cv, …)`) | 90 | none where the witness is the function's own return-buffer parameter: a store `v` minted is never the caller's, the guard always frees |
| two or more binds | 186 | mixed; kept |

`buffer_exits` is not the summary S1 needs: it answers "mixed" for every callee that MINTS into
its buffer parameter (it decides placement, where a mint over a place is wrong), and that is
nearly all of the 745.  The fact S1 needs is the reuse one: a callee whose every exit answers
the store it minted into its buffer parameter answers the CALLER'S store whenever the caller's
buffer is live at the call (`OpDatabase` on a live store re-initialises it in place, both
backends), so over a pooled buffer (`scopes/buffers.rs`, allocated once and refilled) the
guard never frees and is dropped; over a buffer that may be null on some run it stays.  That
is a hypothesis, falsified first on `164-adopt-buffer-reuse` r15/r16/r19/r20 (P1 S2's double
frees) before the rewrite is built.  The 147 and 90 rows need no summary and go first: an XS
step over facts the IR states — once the census counts every way a local is bound, not only
its `Set`s: the 90 row was first read as "null only", and its locals are minted by
`OpDatabase(v)`; a raw `OpPutRef(v, …)` and a callee's `&` write are the other spellings to
count before any guard is dropped.

*The XS step, built (2026-12-05).*  `opt::buffer_guards` decides two more guards
(`LOFT_NO_ANSWER_GUARDS=1` keeps them; `tests/answer_guards.rs`).  **The answer is the buffer:**
`v = {…; buf}` then `OpFreeRefIfDistinct(v, buf)` in the same statement list, neither slot
written between, goes — 64 sites over `tests/scripts` and the suite.  **The minted pair:** a local
whose slot only ever receives nulls and its own mints, guarded against a witness of the same kind
or a by-value parameter never rebound, is the plain free — 838 sites, 6 of them the standard
library's.  The 90 row was a narrow view of this class: its widest shapes are a call buffer, a
vector backing or a reuse buffer guarded against the function's own return buffer (159, 136,
122).  "Written" counts every spelling (`writes_slot`: a `Set`, a mint, an init, a free, a clear,
an append, `OpPut*`, `OpCreateStack`, a `&` argument, a call through a function value).  A guard
that goes is REMOVED from its statement list: replaced by `null` it was the value of
`{v = …; OpEqInt(…); guard}` on the C backend (`E-Eq/a-value-struct-with-methods-…` answered
false), and the always-null rule now removes too.  Over the 205 suite files and 56 scripts the
two rules reach: both backends green on and off, `own_sweep` 522 runs CLEAN.  Not reached: a
local whose `&` is passed between the bind and the guard (`899-unbound-file-read-temp`), and
every function that calls through a function value.

*S1, the reuse summary, built (2026-12-06).*  The hypothesis held: `opt::buffer_guards`
removes the guard over `v = f(…, b)` when `b` is made live just before the call (the pooled
`if b null { OpDatabase(b) } else { OpClear(b) }`, the mint arm an `Insert`) and `f` answers
its buffer on every exit (`answers_live_buffer`; `LOFT_NO_LIVE_BUFFER_GUARDS=1` keeps them).
The summary accepts an exit that is the buffer, a local all of whose binds answer it, a block
or branch whose every tail answers it, the field-0 view of such a value, or a call handing the
buffer on to a callee with the same summary (recursive, a cycle reads no).  It rejects a callee
that mints into its buffer without the null guard (a mint over a live store would be a second
store), writes the slot any other way, or frees it outside the rebound-parameter release
`if OpDistinctStore(buf, w) { … }` against its entry witness `w = OpRefAlias(buf)`, which never
runs over a live buffer.  A rebind of the buffer to a value that answers it is accepted.
138 guards over the 3061-program corpus.  The guard script is
`tests/scripts/239-a-call-over-a-live-buffer-answers-it.loft` (IR pins in
`tests/answer_guards.rs`).  Gate: the emission diff differs only in removed guards and their
consequences (IR 54 of 640 programs, C 138 of 3798: the guard, the temporary-arena reset its
statement carried, a bind read only by the guard, layout); the suite on both backends, as off.
Kept, by reason (`LOFT_LIVE_BUFFER_MISSES=1`): the buffer is not live at the call 247 (a buffer
that may be null keeps its guard), an unguarded mint 62, an exit that answers another store 26,
a rebind to another store 24, other 3.  The 606 row (a call returning a parameter) is next.

**S2 — a rebound parameter not handed out (S).** The common case of G2: a parameter rebound in
the body and not returned on any exit.  The rebind writes the fresh store to a parameter owner
slot (its previous store freed plainly — null on the first rebind), the parameter views it, and
the exit frees the owner slot plainly; `get_free_vars.rs:1421` and the rebind-site frees
(`expressions.rs:5276`, `:5367`, `objects.rs:7726`, `vectors.rs:9496`, `work_buffer.rs:494`),
one site per sub-step.  A parameter that an exit returns keeps today's code until S5.
Byte-identical: every function with no rebound parameter.  Compare: the gate; cells loft#1295,
loft#1871, the `F-ParamRebind` rule cells.  Red: forty-calls-forty-leaks (loft#1295's shape) or
a freed caller store.

*S2, a rebound parameter's store owned by its entry witness, built (2026-12-06).*
`opt::param_rebind` takes a by-value heap parameter `c` with its entry witness `w`
(`OpPutRef(w, c)` at entry) when every rebind of `c` gives it a store of the callee's own — a
mint, a record or vector literal, or a call that answers a fresh buffer of the callee's
(`answers_live_buffer`) — and `c` is read nowhere after a release that is not a rebind (the
tail jump of `@FR-R-TailSelf` reads a parameter after its exit guard).  The entry put goes,
`w` is saved after each rebind (`OpPutRef(w, c)`, moved on past every statement that neither
names `w` nor leaves the list, so the C writer still reads a mint, its inits and its pushes as
one run; never past a value block's value), and every guard `OpFreeRefIfDistinct(c, w)` is
`OpFreeRef(w)`: the caller's store is never in `w`.
`LOFT_NO_PARAM_REBIND_OWNER=1` keeps the guards; `LOFT_PARAM_REBIND=report|misses` lists the
decisions.  The witness was `skip_free`; the pass clears that, or the interpreter's codegen
dropped the free and leaked.  Three C rewrites matched the old witness shape and are taught the
new one: a work buffer's empty init (`empty_slot::buffer_init`, which `@FR-R-Apart`'s inline
buffer and the length locals read) admits the witness's free and save; a put into a local's
frame slot grows no store (`opt::writes::blocks_header_hoist`, which `@FR-R-RecPtr` and the
headers ask — alone, with S2 off, it adds pins in 13 programs, all clean under strict stores,
poison and both leak checks); and the witness of a dead buffer of a transient twin is dead too
(`dead_witnesses`).  181 parameters over the 3061-program corpus.  Kept, by reason: the witness
is used otherwise 18 (a returned parameter: S5), a rebind to a store the caller may hold 11, no
rebind 7, read after its release 6, written otherwise 1.  The freshness check is
conservative where the rebind is a bind: a bind copies (`@C181`), so `c = d` and
`c = pick(c, d, t)` give `c` a fresh store at run time — the falsify run with the check off
answers right on both backends — and the 11 are S2b.  The guard script is
`tests/scripts/239-a-rebound-parameter-owns-its-store.loft` (IR pins in
`tests/answer_guards.rs`).  Gate (S2 off against on, one binary): census M3 −792 IR, −792
bytecode, −772 C, M2 −792 bytecode, nothing up; the emission diff is the guard turned into the
plain free and the save moved, and nothing else, in 129 of 3822 programs (IR, bytecode and C);
the suite on both backends as off (strict stores and poison: the two `@STORE_LIMIT` cells, as
off).

**S2b — the rebinds S2 keeps as "a store the caller may hold" (S).**  S2 leaves a run-time
guard on 11 parameters over the corpus whose rebind it cannot show fresh from the IR.  By
source shape:

| shape | functions (corpus file) | the way to take it |
|---|---|---|
| a bind of another parameter, `t = o` | `rebind`, `rb` (the record-address cells) | a bind copies (`@C181`): the copy is a store of the callee's own; S2's verdict reads the bind as fresh where the copy is certain |
| a call that may answer an argument, `p = step(p, 5)` | `rebind_param` (`a-rebind-is-taken-only-by-an-owned-local`) | the same, if the bind copies a call's borrowed answer; else it waits for S5's return conventions |
| a call into a fresh record, `p = mk(p.a + 1)` | `rebound_from_call`, `rebound_in_a_loop` (1312) | read why `fresh_rebind` declines (the buffer argument or the callee's summary) and admit it |
| an enum variant or hash literal, `s = Q { … }`, `_h = [ … ]` | `body_writes`, `param_rebuilt`, `pe`, `ph` | the literal's mint shape, which `rebind_at` does not match yet |
| null, `p = null` | `clear` (153-p4) | a rebind to null makes no store: the save is null and the guard is the plain free |
| a generic instance | `i_1S_n_setg` | read its IR first |

The reason each declines is a claim until read from its IR (`LOFT_PARAM_REBIND=misses`), one
shape per sub-step.  Byte-identical: every parameter S2 already takes.  Compare: the gate;
S2's guard script gains one case per shape, its kept k1/k2 among them.  Red: a freed caller
store (strict stores and poison on the 1312 and record-address cells), or a leak of the
copy.  Done when `misses` lists no "a store the caller may hold".

*S2b built (2026-12-06).*  `fresh_rebind` reads four more values as fresh, each built after
`OpInitRefSentinel(c)` has emptied the slot: `null` (no store; for a keyed or vector local one
minted into the empty slot, `gen_keyed_null`); another variable where `bind_lowering::re_bind`
answers the copy (`ReArm::VarCopy`, the one decision both backends emit, `OpBindOrCopy` with the
source as its own witness and `loft_bind_copy`, so a fresh store or null: `@C181`), which takes
`t = o` and every call whose answer is bound through a temporary (`p = step(p, 5)`,
`p = mk(…)`, `pick`); and a construction block whose result is a local only ever minted into
(an enum variant's literal).  The hash literal is the `null` case followed by the inserts.
The generic instance was the copy.  `misses` lists no "a store the caller may hold" over the
corpus; what stays is the witness used otherwise 29 (S5), no rebind 8, read after its release
6, written otherwise 3.  The guard script gains r11 (a call handed the parameter), r12 `null`,
r13 a variant literal and r14 a hash literal, and its k1/k2 are rewritten now; k3 (a returned
parameter) is the kept case.  Gate (S2 against S2b, one binary with a temporary switch): census
M3 −78 IR, −78 bytecode, −78 C, M2 −78 bytecode, nothing up; the emission diff in 18 of 3822
programs is only the guard turned plain free and the save moved (and an unused struct
declaration in 1312's C).

**S3 — read use: the caller frees its buffer unconditionally (S).** Where the call's result is
only read (no bind, no store, no return), every G1 leg that frees the buffer unless it is the
result becomes a plain free after the read; the buffer halves of `codegen.rs:2844`/`:3600` and
the promoted buffer's entry witness (`free_vars.rs:840`) for such calls.  One site per sub-step,
in the table's order.  Byte-identical: every call whose result is bound or stored.  Red: a read
of a freed buffer when the read is not the last use (the use classifier is wrong).

*S3 built (2026-12-06), as the read use's guard read by the buffer's state.*  A call whose
answer is only read is lifted into a temporary (`__lift_N`, `__ncc_N`, `__ref_p2_N`) inside the
statement that reads it — an assert's condition, a format string, an inline container — while
its pooled buffer is made live in an ENCLOSING list, so S1's same-list rule kept the guard
(`not live`: 322 of 497 kept guards, 157 of them read-use temporaries).  The guard has only the
two answers S1 names: over a live buffer from a callee answering it on every exit the answer
IS the buffer (the guard goes); over a buffer still null at the call the callee minted a store
of its own (the guard is the plain free).  `opt::buffer_guards` now decides each guard, not
each call: the answer bound by the last earlier statement of the guard's list that writes
either slot, the call reached only through positions that statement always evaluates
(`binding_call`), and the buffer's state read back through every enclosing list (`state_at`:
a loop on the way that writes the buffer anywhere makes it unknown); the mint-if-absent `if
OpRefIsNull(b) { OpDatabase(b) } else null` counts as live.  `LOFT_NO_BUFFER_AT_CALL=1` keeps
S1's reach.  The null half is not built: the plain free over a buffer null at the call is
P1 S5's always-null rule, and the widened walk finds one guard (`a-hook-runs-once-on-every-
path-out-of-a-scope`, `in_match`) that rule misses, too few for a rule beside it — the guard
stays and frees right.  The plan's sites `codegen.rs:2844`/`:3600` and `free_vars.rs:840` are
bind sites a read never reaches; they stay with S5.  The guard script is
`tests/scripts/239-a-read-of-a-call-over-a-live-buffer-frees-nothing.loft` (IR pins in
`tests/answer_guards.rs`; k2 is the null buffer, which a build reading null as live leaks).
Gate (S3 off against on, one binary): census over the 39 of 3061 programs whose emission
changes, IR M3 −94, bytecode M3 −94 and M2 −22 (the guard's own slot reset), C M3 −188, nothing
up; every IR change is a removed guard, every C change the guard, the temporary-arena reset its
statement carried, a bind read only by the guard, a null test on a `??` value the guard no
longer ended, or layout (part splits, release-run tables); the 39 programs on both backends
under strict stores, poison and both leak checks, off and on: all exit 0, the same output.
Kept now (`LOFT_LIVE_BUFFER_MISSES=1`): an unguarded mint 190, an exit answering another store
100, a rebound buffer 93, not live 53.

**S4 — the move body, stored-back use first (M).** The variant machinery: a definition compiled
once per use kind that occurs, named apart, emitted by both writers.  The machinery (adopted 2026-12-06) is a registry
shared with @PLN236 C13's by-index form, its modes chosen for all of a call's parameters at once
([p4-variant-registry.md](p4-variant-registry.md)).  First consumer:
`t.left = insert_rec(t.left, k)` and `t = rebalance(t)` — the caller nulls the place, calls the
move body, stores the result.  Then `write_back_call` (`members.rs:359`), `vector_call_rebind`
(`drops.rs:219`), `fnref_call_rebind` (`closure_keep.rs:831`, M5's `f = keep(f)`), and
`@FR-R-HostStore`'s rewrites (`host_store.rs`, `host_result.rs`), each its own sub-step.  The move is
`(F-ParamHeap)` implemented, not a rule beside it (question 3): it is taken only where no other
name reaches the argument's store during the call, and `@FR-R-HostStore` is restated as it
(question 6).  Compare:
the gate, plus `probes/d2-tree/bench.loft` on the tester laptop with `--ship`, hashes equal per
size: `build_rec` against `tree_insert`, the floor (README § D2); and
`probes/p4/q3-sibling-store-back.loft` answering `50 20 2`, falsified by a build that moves
without the sibling check.  Red: a leak of the moved
subtree on an exit that answers a fresh node, or a node freed while the tree still links it;
falsified by a build that frees the moved parameter on the exit that answers it.

*Record (2026-12-07) — S4a, the local stored back, built* (tuxedo-performance).  `t = f(t)` names
`f@mv<mask>` (`src/variants.rs`; `Assumption::Moved`, the mask read back from the name by
`Definition::moved_params`, as `@st<mask>` is, so it survives the program cache).  The
variant binds the parameter at entry to an owned local (`_mv_N = OpRefAlias(p)`) and reads
that local where the body read the parameter, so the scope pass frees it on every exit that
does not answer it without a new rule; its return no longer names the parameter.  The
caller's bind displaces nothing (`bind_lowering::moves_in`).  The rewrite runs first in
`scopes::check`, on the parser's final bodies, closed under the variants' own calls.
Taken only where (`LOFT_MOVED_VARIANT=report` names each decline): the local owns its store
(deps empty or only itself), is handed once at a by-value record parameter, no other argument
reaches its store, the call's buffer is never made live in the caller, and the callee answers
the parameter only whole — not a view of it, not in an arm of a value `if` (the join
temporary's bind copies an owned local), never rebinding it (`(F-ParamRebind)` keeps an entry
store forever), and on at least one exit (an always-fresh answer gains nothing).
`@FR-R-Rebind` has the first claim: where the local's own record can be the buffer, the write
is in place and costs no store.  Its other conditions are read on the settled IR only, so
`variants::decide` leaves it every non-null local handed to a callee that fills an unpromoted
`__retbuf` (a variant made there and then not called was dead code the census counted: M2/M3
rose by 13 in the first build).  What S4a takes is therefore the nullable local
(`t: Tree? = insert_rec(t, k)`) and callees with no such buffer.  Guard
`tests/scripts/239-a-local-stored-back-moves-its-store-into-the-callee.loft` (m1–m5 moved,
r1–r3 in place, k1–k8 declined, v1), IR and byte-code pins in `tests/answer_guards.rs`.  m4: an
early `return p` in a callee with a call buffer reaches the exit through a return temporary,
which in a moved variant takes the local's store (`bind_return_temp`), never a record copy that
leaves it unreleased (the C writer copied, the interpreter moved only by an unset use count);
m5: `_mv_N` carries the parameter's use count, so a copy of it in the callee is no move.  The
store records read the move too (STORE_RECORDS.md, the "moved in" origin), receipt
`tests/falsified/239-a-local-stored-back-moves-its-store-into-the-callee.patch` (the caller
still releasing the displaced store).  Switch: `LOFT_NO_MOVED_VARIANT=1`.

*Record (2026-12-07) — S4b, the field store-back's release, built* (tuxedo-performance).  The
sentinel question first: a write-back host is never a stack record, but it is null at run time
where its type is nullable — a write to a field of null does nothing, the callee's buffer is
null and it mints its own store, which the `if OpDistinctStore(r, h) OpFreeRefIfDistinct(r,
__ref_N)` after the adopt releases.  So that release goes (`host_store::answer_in_host`) where
the host is not null at the call — by its type, or by a leading `if h == null { return … }`
after which nothing writes `h` (`guarded_after`; this covers a moved variant's `_mv_N` as well
as a parameter) — and the callee never writes the argument's slot (a rebound argument answers a
store of the callee's own).  Guard
`tests/scripts/239-a-field-stored-back-in-a-non-null-host-keeps-no-store-test.loft` (s1, s2
removed; k1–k5 kept: a null host in a loop, a late guard, a rebound host, a host handed
through, a rebinding callee), pin in `tests/answer_guards.rs`, receipt
`tests/falsified/239-a-field-stored-back-in-a-non-null-host-keeps-no-store-test.patch` (every
host taken as non-null: the null host's minted store leaks).  Switch:
`LOFT_NO_HOST_STORE_STATIC=1`.  q3 answers `50 20 2` on both backends.
*S4a + S4b gate (2026-12-07, one binary, `LOFT_NO_MOVED_VARIANT=1 LOFT_NO_HOST_STORE_STATIC=1`
off):* the emitted census falls in every group but one — byte code M2 8002 → 7996, M8 1810 →
1804, M11 1094 → 1080; C M2 6916 → 6906, M3 3961 → 3955, M2-w 19856 → 19806; IR M2 5844 → 5839,
M3 3357 → 3356 — and byte code M2-J rises by 1 in the guard's `dup`, whose every call is moved:
the original's body is still emitted beside the variant's.  `records_lifetime_ratchet` passes
over the corpus and the suite; the checker reports each guard's defect with its cure off
(`own_sweep` CAUGHT).  `probes/d2-tree/bench.loft --ship`: hashes equal per size, `build_rec`
149.5 ns per node at 2000 against 153.2 off (noise), `tree_insert` 61.9: `insert_rec`'s root
store-back is moved and its field write-backs keep no store test, so what is left between the two
is the recursion, not a decider.
*Record (2026-12-07) — `vector_call_rebind`, built: the producers own the value.*  The move
does not reach it.  Its deciders ask which of the caller's buffers names the displaced value's
store, not what the callee answered: `copy-of-droppable` refuses a droppable vector's `return
w`, so the answer is always fresh.  The probe that released the displaced value's elements and
left its store to the buffer failed on two axes.  A loop re-running a call that does not read
`v` hands the callee the very buffer `v` names (#1596 `g6`, `g7`).  A value that came from a
literal is released by its backing too (#1582 `g2`).  The fact the deciders stood in for is
which producer holds the value, and that is made static instead: `@FR-O-Owner`, one producer
names the value and every other holds the sentinel (`backings::producer_owned_vectors`,
`Scopes::producer_owned_rebind`).  A call rebind takes the site's buffer aside before the call,
points it at the new value by a raw slot write (`OpPutRef`: a `Set` of an owning reference
releases its old store first on the interpreter), and releases the taken value and every other
buffer through its own cascade; a literal rebind releases the buffers as it does the backings;
a buffer's exit hook runs over the buffer.  The parser stops rotating a droppable vector's
buffers.  `LOFT_NO_PRODUCER_OWNED=1` keeps the identity form.  It fixes two defects main has on
both backends: a literal before a loop that runs no pass dropped its elements twice, and a local
scoped in a loop body never dropped or freed its first value from pass two on.  Guard:
`tests/scripts/239-a-droppable-vector-rebind-releases-its-producers-by-name.loft` (s1, g8, z0,
c1–c10); IR pin `a_droppable_vector_rebind_asks_no_store_identity`; the #1596 and #1582 cells
and the matrix on both backends under strict stores, poison and both leak checks; the records
ratchet passes.  The checker reads the double drop only with `LOFT_RECORDS_HOOK_TWICE=1` and
misses the loop-body leak (STORE_RECORDS.md § Open work).
*Record (2026-12-07) — `fnref_call_rebind`, built.*  A fn-ref rebind asked one question at
run time, in both its forms (`closure_keep_rebind`'s `__fkeep` and `fnref_call_rebind`'s
`OpFnRefDetachShared`): is the new value the closure it displaced?  Over the corpus no site hands
the local to its own call; every right-hand side is a function constant, a call handed nothing
that holds a closure, a field copy or a closure build.  Two static facts now answer it.  A
function constant, null, or a call none of whose arguments is the local or of a type that can
carry a fn-ref answers another closure, and the displaced one is released plainly
(`Scopes::rhs_is_another_closure`, `LOFT_NO_FRESH_FNREF_REBIND=1` keeps the test).  A call
handed the local, `f = keep(f)`, takes the moved body: `variants` now moves a fn-ref parameter
too, bound at entry to an owned fn-ref local that the scope pass frees on the exits that do not
answer it, and the caller releases nothing.  Unlike a record, a fn-ref moves when no exit
answers it, and a call through a fn-ref is not read as a write of a parameter no closure of
the callee captured.  The frame's other holders and its closure records are still compared at
run time; they are P5's (`(L-CapKeep)`).  Guard
`tests/scripts/239-a-fn-ref-stored-back-releases-what-it-displaced-once.loft` (k1–k7), IR pin
`a_fn_ref_stored_back_asks_no_store_identity`.  Found on the way, on main: a callee whose
returned closure captures its fn-ref parameter does not name the parameter in its return, so
`f = wrapc(f)` frees the closure the new one reads (`(L-CapOwn)` says the result borrows the
argument; loft#2831).  Such a callee is refused the move and keeps the run-time test until that
is fixed.
*Design (2026-12-07) — `host_result`, the last S4 sub-step.*  Reach: 2 programs, both the
clause's own guard cells (`R-HostStore/a-result-built-in-its-hosts-store-…`, `…/a-call-inside-an-
answered-literal-…`); `simplify` carries 3 `OpStoreBufOnly` and 9 `OpReleaseRecIfDistinct`.  The
clause rests on one run-time bit, the buffer's `STORE_BUF_BIT`, read in four places: `OpDatabase`
claims in the host's store when it is set, `OpStoreBufOnly` passes the buffer on only with it,
`OpAdoptChildRec` adopts by number only when the value is in the field's store (else copies),
and `OpReleaseRecIfDistinct` chooses nothing / a record / the whole store.  The static form is
D2's one body per use, keyed on the buffer's KIND:
- two bodies per admitted function: the ENTRY body (the caller's buffer is null or a record:
  `OpStoreBufOnly(b)` is null, so the first result of a path makes its own store) and the
  STORE body (the buffer names the host's store: `OpStoreBufOnly(b)` is `b`, every `OpDatabase`
  claims there).  A self-call handed `OpStoreBuf(a)` names the STORE body where `a` is
  non-null and the ENTRY body where it is null: a null test at the call, as `OpStoreBuf` itself
  makes today (`keys::store_buf` answers null for a null host);
- per path, the first result `r` dominating a release or an adoption decides the store: every
  later result and literal of the path is in `r`'s store whenever `r` is non-null, and is never
  `r`'s record (each call and literal claims a new one).  So `OpReleaseRecIfDistinct(x, ans)`
  becomes a null test and a record release where `x` and `ans` both follow `r`, a null test and
  a whole-store free where `x` is `r` itself in the ENTRY body and `ans` is not in its store,
  and nothing where `x` is null on every path (the two releases after the match: the node arms
  null `a` at the adoption, the `Num` arm never binds it);
- `OpAdoptChildRec(field, x)` of a result that follows the node's own first result is the
  by-number adoption with no store test; the copy arm stays only where the path's facts do not
  place `x` in the node's store.
Compare: the two cells' values, hooks and store counts on both backends under strict stores and
poison, the census (M3's `OpReleaseRecIfDistinct` rows to zero), the `R-HostStore` perf rows
(one store per recursion kept).  Red: a record released in a store the answer still reads, or a
store freed whole under a live answer.  Open: `host_result`, to build to this design.  The moved variant takes
record parameters only, and a callee whose every call is moved still emits its original body.

**S5 — bound use: the move body when the argument is dead after, the copy body when it is live
(M).** The rest of G1 and G3 (`get_free_vars.rs:970`, `:1057`, `pair_literal_buffers`,
`free_vars.rs:1080`, `scan_set.rs:3081`, `return_field.rs:515`), the rebound parameter that an
exit returns (`get_free_vars.rs:694`, `free_vars.rs:876`, `codegen.rs:4246`), `subrule_run`
(`match_fields.rs:1498`), `new_record` (`vectors.rs:8257`).  Liveness is the scope pass's last
use (`src/scopes/last_use.rs`).  Compare: the gate; the census counts bodies per callee.  Red:
the bound result reading the caller's argument after it was freed, or a copy missing so a write
through the result reaches the argument (P2-R1's r07–r09 cells).

**S6 — `&` arguments own their place; the protect count goes (S).** Question 5's (L): a
whole-value write through a `&` parameter replaces the place's contents, in the place's own
store, so a sibling parameter given the same place sees it and nothing is displaced while a
name can see it.  Where `StoreFacts::distinct` (`src/opt/push_window.rs:151`) proves no other
name shares the place, the write may swap stores instead (unobservable).  A `const text` that
may share a `&text` place reads through the place.  A sibling naming a part the write removes
is refused (`(B-Ref-Reshape)`, extended from the direct `&vector` case to an element of a
field, cell q3c).  A plain parameter forwarded to `&` (`(F-ParamRebind)`, loft#1287) is decided
at the call site, which knows it does not own the binding: a fresh place or the swap body that
leaves the entry store alone.  The meaning change (the record cells q1, q2, q5, q8, q9, q10,
q13, q15) carries `freeze:broken` and a CHANGELOG line, after P0's census counts the programs
that reach the shape.  The call-copy bracket
(`expressions.rs:9473`, `codegen.rs:4319`) goes with S5: the free-source bit only where the
callee never answers that argument.  `amp_writeback` (`args.rs:951`) by `rebinds(i)` (unverified
for a link into a vector element).  Then the protect count goes: `n_protect_store_frees`,
`loft_protect`, `loft_free_protected`.  Compare: the gate; the q5 cells (`probes/p4q5/`, every (L) value); cells P290, loft#2145,
`B-Ref-Write/a-whole-value-written-through-a-link-parameter-…`, G-Mono's `addi([], 4)`.  Red: a
`const` argument read after its store was freed.

**S7 — function values answer their buffer by type (S).** A function value's code pointer names
a body whose every exit answers an owned value in the caller's buffer (the copy body, made for
any definition taken as a value).  A call through a value then adopts its buffer plainly:
`OpFreeRefOrHandUp` (`free_vars.rs:765`), `OpFreeRefUnlessEntry`'s fn-ref use, `fnref_bufs`,
`hand_up_returned`, `release_fnref_bufs` and `loft_fnref_*` go.  Cost: a copy at an exit of a
closure that returns its own captured state (`return_borrows_closure`, `free_vars.rs:71`).
Compare: the gate; the loft#1186 and @PLN150 cells.  Red: a store a call through a value
returned owned by nobody, or freed by two frames.

**S8 — the reuse caches, one per sub-step (S each), under D4's gate
([d4-reuse-caches.md](d4-reuse-caches.md)).** (a) fn-ref buffer park (`c/body.rs:5757`/`:5774`)
→ a caller-owned buffer handed down (S7's convention), hoisted out of the caller's loop;
(b) work-text park (`c/body.rs:1546`/`:1552`/`:1586`) → the `&text` work buffer handed down;
(c) slice carrier pool (`c/body.rs:11470`, the scan in `loft_free_ref`) → a carrier per call
site in the caller's frame, hoisted; (d) text pool (`loft_tp_give`) last, only if (b) covers it.
A cache goes only when its static form is at or below its time on the tester laptop (`--ship`;
pluginabi `check_request` −19.5 %, zttext `flow_layout_full` −16 %).  Compare: the gate, and a
cell per reuse shape (loop pass, handed-down buffer, recursion, `par` worker), each FAILING on a
build whose reuse point is one statement early.

**S9 — P2's S7, moved here (XS).**  Once the census reads zero for M2-C and M3-G4, delete
`hooks_follow_returned_frees` (and `LOFT_NO_RETURNED_HOOK_GUARD`) and the join leg's guarded hook
and free (`free_vars.rs`, the `null_arm_record_sources` loop).  Byte-identical over the corpus.
Red: any DIFFERENT file — a shape still needs the guard.

**S10 — the write-back deciders accepted for one PR (M).**  The owner let five sites through
the PR of 2026-12-05 as temporary (RUNTIME_LIFETIME.md § Accepted until their phase removes
them); P4 removes them with the rule they already fall under — a result stored back into its
argument's place passes that argument by move, and a `&` argument's place always owns its store:
- `src/host_store.rs` (R-MoveC, C18 5b): the `OpDistinctStore(answer, host)` around a tagged
  write-back's move — the callee summary says whether the answer is the host's store.
- `src/parser/nullable_slots.rs` (`linked_tag_set`): the distinct test and `OpFreeRefIfDistinct`
  of a written-back record against its buffer — the same fact, at the write.
- `src/scopes/args.rs` (`&` write-back, @PLN236 P2-R1): the `OpDistinctStore(v, w)` before a link
  handed to a `&` parameter is copied back — the place owns its store, so the copy-back is
  decided by the parameter's convention.
- `src/c/loft_keyed.h`, the two `!loft_free_protected(cx, src)` frees of a re-point over a linked
  tagged field — M8: the caller's bracket says statically whether a `const` argument holds the
  source's store.
*Cells:* the C18 5b and P2-R1 cells with their values unchanged.  *Red if wrong:* a leak or
re-free under strict stores; `runtime_lifetime.py --against` shows the five sites gone.

## Order

P2 S1–S6, P3 S1–S6, P4 S1–S10 (S2b after S2), each in the order above; P3 S5 waits on P3 S1 and question 1.
P4 S4 has the speed target (the tree), P4 S8 the speed gate.  A defect a step finds names its
`scripts/slot_matrix.py` reach, as the bug policy asks.

## Open questions

1. P3's mixed local: "always owns" is quadratic on the descent if S1's prediction holds; the
   owner slot has no test and holds a store to the next owning assignment.  Which is the rule?
   ANSWERED (2026-12-04, an implementation choice): A2, the owner slot classified per site —
   [p3-mixed-locals.md](p3-mixed-locals.md).  S1's "always owns" measurement is moot; its
   probes (`probes/p3/m1`–`m5`) are A2's cells.
2. P2 S2 assumes a local outside a return's alias set is never the returned store; `:732` names
   one aliased into the buffer (`best = cand`).  Is the renamed-buffer set that whole route?
   ANSWERED by S2 (2026-12-05): no set is needed — `opt::alias_guards` partitions every route a
   store's identity travels by, `best = cand` among them (j10).
3. The move body changes `(F-ParamHeap)` ("a parameter's store is the caller's") for one
   parameter of one body: a restatement of the rule, or a second rule beside it?
   ANSWERED (owner, 2026-12-05): neither — `(F-ParamHeap)` stays as it is, and the move is an
   implementation of it, taken only where no program can tell: no other name reaches the
   argument's store during the call (not passed twice, no overlapping sibling argument as
   `(B-Ref-Reshape)` measures overlap, not reached through a link or a capture).  Where one
   does, the call shares as today.  A second rule would give one call two meanings by how its
   result is used; changing `(F-ParamHeap)` would change `sib(g.x, g.x)`'s answer and buys
   nothing the implementation does not.  Probe `probes/p4/q3-sibling-store-back.loft`
   (`50 20 2` on both backends) is S4's first red cell.
4. Mixed callees get two or three bodies.  What code-size growth, measured by P0's census, is
   acceptable before a callee is refused a body and takes the copy body for every bound use?
5. One place passed to a `&` parameter the callee replaces and to a sibling parameter: what
   does the sibling read?  A MEANING question; today records, vectors and text each answer
   differently, and text reads freed memory.  Analysis and cells:
   [p4-q5-shared-arguments.md](p4-q5-shared-arguments.md).  ANSWERED (owner, 2026-12-04): (L),
   one place, every write seen; S6 is written to it.
6. `@FR-R-HostStore` (@PLN219) is a shipped rule with its own deciders.  P4 S4 replaces its
   mechanism; does the rule text survive as the store-back lowering, or retire?
   ANSWERED with question 3 (owner, 2026-12-05): it survives, restated as the store-back
   move with question 3's no-other-name condition; its deciders go.
7. A function value's copy body (P4 S7) costs a copy where a closure returns captured state.
   Is that acceptable, or does such a closure's type say "borrows" and the call site copy?
8. The text pool (`loft_tp_give`) reuses by size, not by a value's owner.  Is it an allocator
   internal for § Allowed, or does it go with the other three caches?
