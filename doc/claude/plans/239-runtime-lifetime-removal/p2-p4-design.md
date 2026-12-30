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
are the entry witness alone.  The port is `scope_free_vars::join_released_per_arm`: of the 55 suite cells
the switch changes, the final IR agrees with Rust's on 22, and on the rest the difference is
the same with the switch on and off on both sides (other rewrites the port lacks).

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
`tests/scripts` programs only functions holding an `_ncr_` temp change.  The port moves it in `scope_scan_set::scan_set`; its final IR agrees with Rust's on the three cells the switch changes (2550, 2552, 2756).  The projection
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

*Record (2026-12-11) — S5 started on the lift witnesses.*  The attribution re-measured at
ae23e867c4 over `tests/scripts` and the suite (2926 programs, 7426 IR deciders): 294 name a
`__lift_N`. 175 of them are `OpFreeRefIfDistinct(__lift_N, <call buffer or parameter>)`, a
lift freed unless the call answered its argument, which is P4's callee question. 46 are
keyed-view `__kvb_` guards. 57 are P3's own: `OpDistinctStore(<binding>, __lift_N)`, a
binding's frees declining where it names a lift. The first cut (part of
`Scopes::lift_moves_into`, `LOFT_NO_LIFT_VIEW_MOVE=1` restores the view) moves an arm lift's copy into
its multi-assigned binding, the way S3 moves a `?? return` chain temp. It applies only where
the binding is a record that no witness, capture or dep list holds: a borrower (`x = alt(p) ??
p` views its `??` temps) releases nothing, and moving into it leaked in 6 cells. It reaches one
program (the 2475 cell, −9 deciders); the full suite (2220 cells × 2) and loft-in-loft pass on
it. The port is `scope_scan_set::lift_moves_into`; 2475's final IR agrees with Rust's on the move, with the switch on and off. The other 48 guards fall into three classes, each its own sub-step: witnessed bindings
(O-Witness 2372, 2689, 2691), borrowers (2698), and a binding that views a call's lift on one
bind (`scan_set.rs` `call_view_root`; H-Free 2477, B-View 2489).

*Record (2026-12-11) — the witness's view site; A2 corrected.*  A2's sentence "a view of
ANOTHER store leaves the slot as it is, and the slot's store goes at the next owning assignment
or the scope's end" breaks `(H-Drop)`: a reassignment that displaces the record runs its hook at
that statement, and `(O-Witness)` releases the witness there.  Built as written (keep the slot at
every `WitnessSet::Other` site), it moved the hooks of 5 suite cells later (O-Witness 1510, H-Move
1628, H-Drop 2743, B-Copy's parameter-copy cell, N-Shape's mixed local) and leaked in O-Latest 2132;
reverted.  So A2 at a view site is: release PLAINLY where the new value is provably outside the
witness's store, KEEP where it is provably inside, and keep the test otherwise.  A census of
the `Other` sites over the corpus (354): a projection rooted at another local 124, a block
(`??` chains) 123, null 56, a projection of the local itself 14, the rest 37.  Only null is
outside without a flow fact; it is built (`is_null_rebind`, `LOFT_NO_WITNESS_NULL_PLAIN=1`
guards it again): −52 owner-witness deciders (377 → 325) in 17 programs.  The projection
classes need the flow fact "the witness holds the container `v` names on every path here"
(true after a mint, kept by a projection of `v`, false after any other view) and, for a root
other than `v`, that the root does not view into the witness's store — reaching definitions
(`use_analysis::function_defs`), not the dep list, which records only the last parse.

*Record (2026-12-11) — the self-projection view site.*  `(O-Witness)` keeps an invariant at every
witness op: the witness is the sentinel, or the local names a place in the witness's store.  A
projection of the local itself (`cur = cur.next`) stays in its container's store
(`use_analysis::is_projection_op`), so the identity test there answers "same" unless the
projection answered null: a null test of the local replaces it (`LOFT_NO_WITNESS_SELF_PROJECTION=1`
restores the test). −5 deciders in 4 programs. The match is `projection_container_var`, the one
projection walk; a first build on `use_analysis::projection_root` also took `OpGetDbRef`, a stored
reference that may name another store, where the premise fails (it reached 14 sites, and no suite
cell told them apart). Hook-order probes (a walker stepping onto null, a view of another local's
projection) print the same order on and off, on both backends. The probes found #2890 (a drop
cascade skips a member of the record's own type).

*Record (2026-12-11) — the parameter-projection view site.*  The witness holds only a store a mint
of the local made in this frame (`(O-Witness)`); a projection of a declared parameter (`s = c[5]`)
lands in the store the parameter names, which the caller made before the frame ran. So the two
differ, and a null projection names no store: the witness releases plainly
(`LOFT_NO_WITNESS_PARAM_PROJECTION=1` restores the test). A hidden parameter (`__retbuf`,
`__ref_*`) is excluded: the frame may place its own values in that store. −41 deciders in 10
programs; probes (a field, an element on one arm in a loop, a recursive call whose parameter is
the caller's minted local, an absent element) print the same hook order on and off, on both
backends.

*Record (2026-12-11) — the local-projection view site.*  A projection of another local `o`
(`x = o.f`) lands in `o`'s store; the witness's store is a fresh mint of `x`, so `o` names it only
if a value of `x` flowed into `o`. `scan_set::derived_locals` computes, once per witnessed local,
the locals that may: a flow-insensitive fixpoint over the body the scan was handed, where a `Set`
or `TuplePut` whose value reads a member adds its target, and a call or iteration that reads one
adds every variable it names (a `&` write, an append, a field store). A function with a closure or
a fn-value call answers nothing. A root outside that set releases plainly
(`LOFT_NO_WITNESS_LOCAL_PROJECTION=1` restores the test). −40 deciders in 17 programs. Probes:
an independent local (cut), a view `o = x` then `x = o.next` (kept), a loop that feeds `x` back
into `o`, and a container `x` was appended to (kept) — values hand-computed, hook order the same
on and off, both backends. Census after it: 143 block sites (`??` chains and arms), 56 projections
whose container no variable names (a stored reference, `OpGetDbRef`, among them) and 19 `if`
values stay; the blocks and the `if`s choose their store at run time.

*Record (2026-12-11) — the lift leaf guards.*  A lifted `??` join is freed under guards: the
hook and `OpFreeRefIfDistinct(lift, jw)` run only where the lift names none of the join witness,
its view temporaries and its extra witnesses. `scan::lift_store_leaves` reads, at `lift_set`, which
variable's store each leaf of the lift's value is (a variable; a projection's container; a `??`
temp through its in-block assignment), keeping it only where nothing rebinds those variables
before the lift ends (assigned once, or written only inside this value and the prologue's null
reservation). Where every leaf is a guard, each guard declines on every run, so
`get_free_vars` emits nothing (`LOFT_NO_LIFT_LEAF_GUARDS=1` emits them). It removes the keyed-view
`?? []` class whole: −92 deciders (46 guards and the 46 frees inside them) in 8 programs, the
`lift` class 285 → 193. The rest of that class is `OpFreeRefIfDistinct(__lift_N, <call
argument>)`, P4's callee question.

*Record (2026-12-11) — the lift view move.*  A binding whose value arm ends in a projection of a
lifted call (`d = if c { mk(5).x } else { fresh(6) }`) viewed the lift on that path: its hook and
free ran only where it named no lift (`OpDistinctStore(d, __lift_N)`), and a rebind first nulled it
where it did.  The lift now MOVES into the binding (reset behind the bind, as S3's chain temp and
step 1's arm copy), so the binding owns on every path and a rebind's displaced free or the scope
end releases it. The premise is that the binding NAMES the lift's store, so only a lift an arm's
tail ends in moves: the first cut moved every hoist the value borrows from, and the store checker
reported `np(mk(0))`'s Bag as leaked on the path the suite never runs (cell 1350) — the call
answers a store of its own. Not for a hooked type (the binding's release runs its own type's
hook), nor a witnessed, captured or borrowing binding. −18 deciders (the H-Free lift-view cells,
2477 −12), `lift` 193 → 175. `LOFT_NO_LIFT_VIEW_MOVE=1`. The port carries the move and the
`moved_temps` reset; S3's and step 1's moves are not in the port yet.

*Record (2026-12-11) — a never-free viewer lets go of nothing.*  Before a rebind of a lift viewer
the scope pass nulled the binding where it named the lift (`if OpDistinctStore(x, __lift_N) null
else x = null`), so the code generator's displaced free would find the sentinel. A never-free
binding — every owner-witnessed local, and a view — takes no displaced free at all: `re_bind`'s
`owned_ref` needs `proxy_says_owned`, which a `skip_free` local fails, and the bind trace reads
`b2=none owned_ref=0 witnessed=1` at each such rebind (cell 2691). So the nulling guarded nothing
and the Set overwrote the binding; the let-go branch beside it already asked the same owner
question. −9 deciders in 7 programs (census 7169 → 7160, `lift` 167).
`LOFT_NO_LIFT_VIEW_NULL_SKIP=1`.

*Record (2026-12-11) — the late let-go cut.*  The rest of the rebind nullings sit on locals
whose deps or `skip_free` the scope pass cannot read as final: a later Set may strip the deps
(B-View's materialise) and `param_rebind` may clear `skip_free`, so a scope-time answer could
drop a let-go ahead of a rebind that does free. The question moved to the closed program
(`opt::viewer_let_go`, after every rewrite, before `lift_reuse`): a let-go goes when the Set
right after it gets `re_bind`'s `DisplacedFree::None`, arm R3 or R2c (R2c resets the slot before
it copies), no exchange, no move into the callee, no S1 substitution, and the local no
argument — the answer both writers and the store records read. Sabotaging the `re_bind` test
(every let-go removed) fails the deferred-copy B-Copy cell with a double free, and the store
checker reads it CAUGHT. −12 deciders in 5 programs (census 7160 → 7148, `lift` 155): 2698 −5,
the B-Copy re-bind cell −3, 1752 −2, the value-branch cell −1, 2372 −1. What is left of the
`lift` OpDistinctStore class (21 sites in 9 programs) is let-goes ahead of a rebind this test
does not clear and the scope-end form `if OpDistinctStore(v, l) OpFreeRef(v)`. `LOFT_NO_VIEWER_LET_GO_CUT=1`; the
port carries the pass (`ir_viewer_let_go`).

*Record (2026-12-11) — a witness that holds nothing releases nothing.*  The `own` class was
239 deciders, and 198 of them are the rebind test `if OpDistinctStore(__own_x, x) { release
__own_x }`. On many paths the witness is the null sentinel there: set so by the prologue or by
an earlier release, and written by nothing since (`c14` of the B-Copy 1612 cell: the arm that
binds `b` from a `??` chain never set `__own_b`). The release then does nothing: its hook is
guarded by the witness's presence, the free of a sentinel frees nothing, and the witness is set
to what it holds. `opt::witness_null` computes the fact forward over the closed program. A `Set`
of the sentinel makes it. Any other slot write ends it (`slots_written_here`, every spelling); a
free leaves it. An `if` keeps what both arms keep, and a loop ends it for every witness its body
writes. A release, guarded or not, of a witness known null is removed. One write is outside the
IR: the C writer's deferred copy sets `__own_x` at a copy point after a whole-local bind `x =
y`. So such a bind ends the fact for the rest of the path. No corpus program reaches that
clause (the census is the same without it), and it stays as the guard of a write the IR does
not show. Ignoring the fact fails 90 cells of O-Witness, B-Copy and H-Drop. −162 deciders in 49
programs (census 7148 → 6986, `own` 239 → 77). The suite passes on both backends;
O-Witness, B-Copy, B-View, O-Override, H-FreeTwice, H-Free, H-Drop, O-Complete, H-Move,
O-Detach and B-Ref pass under poison and strict stores; `own_sweep` is CLEAN on the ownership,
binding, heap and calls chapters. The port carries the pass (`ir_witness_null`): the passes
gate gives the same agreement over the 49 programs with the pass on and off.
`LOFT_NO_WITNESS_NULL=1`.

The writers add store tests the IR does not show: over the corpus the bytecode holds 11614
(6492 `DistinctStore`, 5122 `FreeRefIfDistinct`) against the IR's 6986.  The excess is the
displaced free at a rebind, taken before the bind and folded into a witness test
(`DisplacedFree::Pre`, the witness a projection's container or the call's buffer).  815 of them
test a slot the instruction before had just reset to the sentinel.  The commonest shape is a
hoisted lift or a call temporary bound once: `__lift_1 = null` in the prologue, then
`__lift_1 = json_parse(…)`.  `re_bind` now asks `bound_once_locals`, memoised per function
beside `view_binds`.  A local whose slot receives one non-null `Set`, outside every loop, and
no other write but a reference's null bind or a free, holds its declaration's null at that
`Set`.  So the free ahead of it frees nothing, and the answer is `DisplacedFree::None` for the
bytecode writer, the C writer's `displacing_rebind` and the store records alike.  A tail
self-call is a loop by then (`opt::tail_self`).  The first cut took every null bind to leave the
slot null.  But `first_arm` mints an empty store for a vector's, a keyed collection's and a
tuple's null bind (`___fwd_1: vector<text> = null` emits `Database`), the free released it, and
12 cells leaked on both backends.  Only the `RefNull` arm leaves the sentinel now.  That defect
is the sabotage control: `own_sweep --cell` reads it CAUGHT on the two cells tried.  −1446
bytecode store tests (11614 → 10168) in 705 functions of 309 programs; the IR census stays 6986.
The suite passes on both backends.  Poison and strict stores over the whole suite fail the same
two `@STORE_LIMIT` cells (O-NoDiverge 1328, O-Proxy 1320) with the cut on and off.  `own_sweep`
is CLEAN on the ownership, binding, heap and calls chapters.  The port: `binds::bound_once`,
asked by `re_bind_of` and by the bytecode writer `lower::set_again`, which decides its free on
its own.  `writes_slot_here` moved from `ir_buffer_guards` into `binds`, so the library and the
selfhost passes share one rule.  lil_check over the 20 programs that changed most passes the
same 14 (the other 6 in the ratchet) with the cut on and off.  The bytecode writer in loft
(`bgen_survey.py`) writes the same 9425 of 9542 functions byte for byte with the cut on and off.
Its control: the port's cut alone switched off makes `n_jk`, `n_either` and three more of the
O-Owner returned-vector cell differ.  The survey must run with `LOFT_NO_CACHE=1` to compare a
switch, because the warm image cache does not key on one.  `LOFT_NO_BOUND_ONCE=1`.

Next, the free that goes first keeps a witness: the projection's container or the call's
hidden buffer, against a displaced store that IS the witness's (a buffer the call answers, a
container re-minted in place).  That needs the bind to have run before in this frame.  Where
the witness is a compiler temporary whose store leaves its slot in one place only (any use but
as the slot an operator mints, clears, writes, frees or tests: `bind_lowering::sole_uses`,
memoised per function in DefsMemo's 5th slot), and that place is this bind outside every loop,
the test always answers distinct, so `re_bind` drops the witness and the free is plain.  The C
writer frees after the value with its own tests and is unchanged.  Attribution first: a
temporary tag per emission site in the bytecode writer counted 2198 store tests over the
corpus, 1147 of them this free (401 behind `__vdb`, 293 behind `__ref`); after the cut 1573
(the free 632, the entry-witness form 113 → 3).  Bytecode store tests 10195 → 9742; the IR
census stays 7009.  The suite passes on both backends; poison and strict fail only the two
`@STORE_LIMIT` cells; `own_sweep` is CLEAN on ownership, binding, heap and calls.  Sabotage
control: accepting a bind inside a loop fails 14 cells (R-HandOver, O-Latest, O-Complete,
R-ValueRecord …), and `own_sweep --cell` reads the R-HandOver one CAUGHT, the O-Latest tail-call
one MISS (a use after free the checker does not model for a tail call's buffer).  The port:
`binds::sole_witness`, asked by `re_bind_of` and by `lower::set_again`.  The loft bytecode
writer writes the same 9467 of 9578 functions with the cut on and off; with the port's cut
alone off 9293, so the port is what keeps them equal.  lil_check over the 20 programs that changed
most passes the same 12 (8 known failing) with the cut on and off.  `LOFT_NO_SOLE_WITNESS=1`.

Next, the stashed free.  Tagging it with the stash's reasons counted 1187 (an earlier tag sat
inside one branch of `free_stashed` and read 607).  Its largest classes: a nullable local's plain
bind of a call with a hidden buffer (296), and a plain bind whose value reads `v` (256).  An
example of the second shows a free that is dead for a reason no stash fact names: `OpFreeRef
(__ref_1); __ref_1 = n_mk(…, __ref_1)`, a call's hidden buffer freed and reset right before it is
rebound, so the stash always holds the sentinel.  The fact is the general form of bound-once:
at the bind the slot holds no live store on any path, the last write on each being a reference's
null bind or a plain `OpFreeRef` of it (`bind_lowering::released_binds`, a forward walk over the
structured body; an `if` keeps what both arms keep, a loop starts without each slot its body
writes a store into, a conditional free changes nothing; memoised per function in DefsMemo's 6th
slot).  Applied to a free that goes first and to a stash at a plain bind (R3), where the free
decides nothing else: a copy arm reads the stash for its fresh-store and reset choices.  Bytecode
store tests 9742 → 9529, stashed frees 1187 → 796; the IR census stays 7009.  The suite passes on
both backends; poison and strict fail only the two `@STORE_LIMIT` cells; `own_sweep` is CLEAN on
ownership, binding, heap, calls and closures.  Sabotage control: no kill at a loop's head fails 46
cells, and `own_sweep --cell` reads R-Rebind's persistent-tree insert and R-TailSelf's tuple tail
CAUGHT.  The port: `binds::released_at`, asked by `re_bind_of` (now a wrapper over the arm choice,
as the Rust cut follows `re_arm`) and by `lower::set_again` after its arm.  The loft bytecode
writer writes the same 9467 functions with the cut on and off; with the port's cut alone off 9319.
lil_check over the 20 programs that changed most passes the same 18 (2 known failing) with the
cut on and off.  `LOFT_NO_RELEASED_BIND=1`.

Next, the copy arms' stashed free, the largest class left after that cut (R2c 130 of 796).  R2c
resets the slot and copies with `OpBindOrCopy(src, src)`: the source is its own witness, so the
value is copied into a store minted while the stashed one is still held, or the local is left
null.  R2d mints with `OpDatabase` and copies with `OpCopyRefOrNull`.  Neither frees its source,
so the new value never names the stashed store and the identity test always answers distinct:
with no entry or buffer witness the free is plain (`Codegen::free_stashed_after_copy`).  This is
the bytecode writer's own choice; `re_bind` and the store records are unchanged, and the C writer
copies through its own lowering, which this does not claim lands fresh.  Bytecode store tests
9529 → 9318; the IR census stays 7009.  The suite passes on both backends; poison and strict fail
only the two `@STORE_LIMIT` cells; `own_sweep` is CLEAN on ownership, binding, heap, calls and
closures.  Sabotage control: the plain free on every stashed free fails 33 cells (the R-Rebind
callee-answers-its-parameter cells among them).  `own_sweep` reads that sabotage MISS, as it must:
the checker models `re_bind`'s answer, which a writer-only change does not touch.  The port: the
bytecode writer in loft is `loft_bgen`'s `bgen_set::rebind` (`free_stashed_after_copy`), not
`lower::set_again`; the cuts before this one reached it through `binds::re_bind_of`.  With
`bgen_set` ported the loft writer writes the same 9467 functions with the cut on and off; with
only the Rust writer cutting, 9419.  `lower::set_again` takes the same choice.  lil_check over
the 20 programs that changed most passes the same 16 (4 known failing) with the cut on and off.
`LOFT_NO_FRESH_STASH_FREE=1`.

On main d80d3f343c with suite pin 4beded58 the corpus counts 7044 IR and 9374 bytecode store
tests.  The stash classes left: 602, of which 528 at a plain bind (R3).  Next the nullable
local stashed only for its null (`stash_for_null_only`): the value reads neither the local nor a
view of it and may not alias it, so it cannot name the stash, and with no owner, entry or
buffer witness that could hold it the free after the bind is plain (`ReBind::stash_distinct`,
read by the bytecode writer at R3).  Bytecode store tests 9374 → 9305 (the 69 of that class with
no buffer witness; those with one reach the bind from a loop or another use).  The suite passes on
both backends; poison and strict fail only the two `@STORE_LIMIT` cells; `own_sweep` is CLEAN on
ownership, binding, heap, calls, closures and rewrites.  Sabotage control: dropping the reads,
view and alias conditions fails 39 cells (41 under poison).  The checker models the cut: the
records end every store a plain free's stash names, and the shapes free the old node where the
value can be that store, that is where it reads the local or the records ended a store it
names.  A loop's mints at one site share one node, so a fresh literal there would otherwise read
as freeing itself.  With that, the sabotage is CAUGHT in 30 runs and MISSES none; the
records alone missed `x = w(x)`, whose callee answers its parameter while the records model
the answer as a store of its own.  The port: `binds::stash_distinct`, asked by `bgen_set`'s R3
branch.  The loft writer writes the same 9615 functions with the cut on and off, 9570 with only
the port cutting.  lil_check over the 20 programs that changed most passes the same 15 (5 known
failing) with the cut on and off.  `LOFT_NO_STASH_DISTINCT=1`.  A value with no call buffer
is distinct only when its own delivered temp is this bind's alone (`stash_carrier`,
`LOFT_NO_STASH_DISTINCT_TAIL=1`): a loop's `x = if c { P { … } } else { null }` adopts the
record arm's frame buffer each pass, so stash and value were one store and the plain free
released the record just bound.  The guard is `tests/later_call_return_buffer.rs`
(`a_loop_exit_ahead_of_an_adopting_literal_rebind_frees_once`), which the suite run does not
include: run it after any change to the stash decision.

Then the rebinds whose value reads the local.  Tagged by the oracle's answer and `s1`, the plain
ones split into S1 calls the oracle reads as `Owned` (78, and 73 with an entry witness), minted
values with a buffer witness (51), `Unknown` (23), and joins and borrows of `v`, which may name its
store.  Two cuts, both in `re_bind`:
- A minted value (`Own::Owned`, no S1) cannot be the stash, even though it reads `v`:
  `stash_distinct` takes it (`LOFT_NO_STASH_DISTINCT_MINT=1`), 9305 → 9291.  Sabotage
  (any oracle answer) fails one cell: `acc = f(acc, x)` through a function value, which the
  oracle reads as `Unknown` and which answers its parameter.  `own_sweep` misses it, because
  the records model a function-value call's answer as unknown.
- An S1 call hands `v` as the return buffer.  Where the callee answers that buffer on every exit
  and writes its slot only by `OpDatabase(buffer, …)` (`use_analysis::answers_its_buffer`), the
  answer is `v`'s own store, re-initialised in place, or one minted into its null.  The stashed
  free then always finds the same store or a null, so `re_bind` answers no free at all
  (`LOFT_NO_S1_STASH=1`), 9291 → 9225.  A probe matrix of seven callee shapes runs right on both
  backends with leak, strict and poison checks: a literal tail in a 1000-pass loop, an early
  literal return, a callee answering a parameter on one path, a nullable answer, a nested fresh
  answer, and a null local.  Sabotage (exits not checked) fails 4 cells on both backends
  (leaks and a use after free in `O-Buffer`, `O-Move`).  `own_sweep` catches one and misses the
  leak of `rec`'s chain: the records track which stores a value may name, and the answer may
  still name the old store, so the leak is not certain.  The guard there is the run's leak
  check.
Suite on both backends, poison and strict (only the two `@STORE_LIMIT` cells), and `own_sweep`
on six chapters are clean.  The port: `binds::answers_its_buffer` and `s1_buffer_call` in
`re_bind_of`, and `stash_distinct` takes the oracle's `Owned`.  The loft writer writes the same
9615 functions with both cuts on and off, 9533 with only the port cutting.  lil_check over the
20 programs that changed most passes the same 18 (2 known failing) with both cuts on and off.

*Record (2026-12-12) — the reach holds only what carries a store.*  `derived_locals` joined
every variable a call that reads a member names, a format buffer `__work_N: &text` among them,
so a text written from `x` and `o` made `o` part of `x`'s reach.  Only a variable that can hold
a store's identity joins now (`alias_partition::type_holds_store`, a `&` place read as what it
points at; port: `scope_alias_partition::carries_store`).  −3 tests, all in one R-InPlaceLiteral
cell.  The reach was unguarded: a build where no local joins (15a7a63ac5) passed every suite
cell, poison and strict included, because most locals derived from `x` hold copies (`y = x.sub`
appends into a fresh vector, a call's borrow lands in the caller's buffer).  Two shapes do view
`x`'s store, a record bound to a projection (`p = x.sub[1]`) and a loop variable over `x`'s
vector; the O-Witness cell `a-witnessed-local-rebound-below-its-own-store-keeps-that-store`
rebinds `x` below each, then makes a record that takes any store the rebind freed.  It fails
that build on both backends, and the static checker reports `x` read after its store ended.

*Record (2026-12-12) — what the remaining owner-witness tests are.*  The census now counts all
four test ops (`OpDistinctStore`, `OpFreeRefIfDistinct`, `OpFreeRefUnlessEntry`,
`OpFreeRefOrHandUp`): IR 7044, bytecode 9458 at 5a7fd7684e.  80 IR tests are `if
OpDistinctStore(__own_x, x)`.  An env-gated probe at the witness site (128 guarded releases in
their 40 programs, before `opt::witness_null` drops the dead ones) sorts them by the rebind's
value: a `??` chain block 56, where the store is chosen at run time; a literal built in a hoisted
`__ref_` buffer 23, which the buffer pool may hand to more than one site, so "the witness never
holds it" needs the pool's assignment; a stored reference (`OpGetDbRef`) 19, which may name
another store; a projection whose root the reach analysis keeps 30.  Reading the statement
before each test misattributed R-InPlaceLiteral's three: the test follows `r = TyOpt { inner:
r }` (a hoisted literal), not the projection above it.  At run time, the cuts of this step remove
up to 95 % of the tests the most-reduced suite programs execute, but those are 0.1–1.4 % of
their ops, below the noise of a 15 ms run; a loop of the two cut shapes (3 M passes) runs 5.7 %
fewer ops and 3.5 % faster on the interpreter, about 2 % on C.  The bench programs hold 181
tests, about one of them cut.  Most of what is left in loops is a call rebind through a
hoisted buffer (`d = mk(i)`: pass one frees the old store, later passes reuse the buffer's), which
only a lowering that hands `d` itself as the buffer would remove.

*Design (2026-12-14) — a call rebind hands the local as the buffer.*  `d = mk(i)` where `d`
already holds a store lowers to `FreeRefIfDistinct(d, __ref_N); d = n_mk(i, __ref_N)`.  It is
the largest class of bytecode store tests: 536 sites in 196 corpus programs are a user local
beside the call's `__ref_N`, and 536 more a lift temp.  The caller's `__ref_N` stays null (the
callee fills its own copy of the reference), so the test answers "distinct" on every run: each
rebind frees `d`'s store and the callee mints a new one.

The first premise was that later passes already rewrite `d`'s store in place, so handing `d`
as the buffer changes only the first pass.  A store census falsified it (probes `lr/g1`,
`lr/g2`): today the record count stays flat, and with `d` handed as the buffer it grows by one
record per pass for a record with a `text`, a vector or a nested collection.  A callee given a
live buffer skips `OpDatabase` and rewrites the fields in place, and every text or element it
writes is a new record in the store.  So the lowering hands `d` as the buffer AND releases what
`d`'s record owns first, as the buffer pool does on reuse (`@FR-R-Reuse`, `OpClear`,
`@FR-H-ClearRelease`'s record clause):

    if OpRefIsNull(d) null else OpClear(d, tp);  d = n_mk(i, d)

Invariant: the rebind already releases `d`'s store on every run, so no value reads `d`'s old
store after it — a view of it held across the rebind was copied at its own bind (`@FR-B-View`;
`c_census`' `t = x.w.p` is copied at line 389), and the hook of a record with one ran on its
`__disp_N` copy (`@FR-H-Drop`).  Clearing the record in place releases a subset of what the free
released and hands the store back, so where the free was sound the clear is.  `re_bind` reads
the result as the S1 shape (`s1_substituted`, no free first), and the callee answering its
buffer on every exit (`answers_its_buffer`) leaves no stashed free.  The buffer pool's own doc
names the same widening ("guarding that free against the buffer is the widening that lifts
this condition"); it is not taken there because the pool keeps `__ref_N` as the buffer and the
result a view of it, which needs every free of the local guarded, while handing the local
itself needs none.  An `opt` pass on the closed program (every fact `re_bind` reads is final;
the scope pass's `__ref_` name tests have run), ahead of `viewer_let_go`, which reads the
answer this changes.  Failure paths, each with what keeps it:

1. The call reads `d`'s store (`d = g(d)`, `d = g(d.sub)`, an argument viewing `d`): the
   callee would clear the record it reads.  `re_bind` takes the stash, not `Pre`, for a value
   that reads `d` or a view of it, a new record or a nullable `d`.
2. The callee answers another store on some exit: `d`'s store is the callee's argument, which
   it never frees, so it would leak.  Asked: `answers_its_buffer`.
3. `__ref_N` serves another site, or the pool minted it: asked, the call is its one use.  Its
   null-init and the ops that only release a store or compare its identity (the pool's
   `free_ops`) do not count: an unpooled buffer stays null in the caller, so they read a null
   whether or not the call is handed `__ref_N`.
4. `d` holds a view (witnessed, mixed): writing in place overwrites another owner's record.
   Such a local is never-free, so `re_bind` gives it no `Pre`.
5. A view of `d`'s store, or a drop hook: copied or run before the rebind, as above.
6. `d` is null at the call on some path: no clear, and the callee mints into a null buffer.
7. A callee with more than one hidden argument: only `hidden_return_buffer_attr` is
   substituted.

`LOFT_NO_REBIND_AS_BUFFER=1` keeps the hoisted buffer.

Built so.  The corpus's bytecode `FreeRefIfDistinct` sites go 4134 -> 3908; the user-local class
the census named goes 606 -> 517, because most of its sites are not a rebind's free: a
scope-end guarded free, a bind that already carries no test (`released_at`, `bound_once`), or a
stash.  `LOFT_TRACE_REBIND_BUFFER=1` tallies the gates over the 196 programs: 150 handed, 115
already free of a test, 110 stashed, 83 a buffer with another use, 41 a callee that does not
answer its buffer.  Suite green in all four modes (strict: the two `@STORE_LIMIT` cells), and
the record census flat for texts, vectors, nested vectors, a view held across and two sites.

*Record (2026-12-14) — one callee summary.*  The rebinds the pass declined were mostly callees
that "did not answer their buffer", and the commonest was the plain NRVO shape `g = Cv { … };
…; g`: the parser renames the result local onto the buffer, so the body names it through `g`,
a variable of its own, while `answers_its_buffer` took the attribute's INDEX as the variable
and looked for the original `__retbuf`.  It was also a weaker copy of the reuse summary P4 S1
built (`buffer_guards::answers_live_buffer`), which finds the buffer by the attribute's name,
follows an exit through a local or a chain call, and admits a mint without the null guard only
where no generator frame holds the store (`@FR-G-Arg-Rebind`; the copy admitted every such
mint).  Now `answers_its_buffer` is that summary behind its own switch, and the port's verdict
moved from `ir_buffer_guards` into `binds`, with `remint_keeps_store`, which the port lacked.
Bytecode `FreeRefIfDistinct` 3908 -> 3884.  A pass that dropped `OpFreeRefIfDistinct(r, w)`
after a pooled buffer's mint (`r ∈ {null, w}`, path-wise) was tried and removed: it is
`buffer_guards`' live-buffer rule a second time, and it found 10 releases that rule keeps,
where the pool's mint is hoisted ahead of a comprehension loop around the call.  The fixture
`tests/scripts/239-a-callee-whose-result-local-is-renamed-onto-its-buffer-answers-it.loft`
and its IR pin in `tests/answer_guards.rs` guard the summary.

*Record (2026-12-14) — a nullable local is handed too.*  With the summary whole, the declines
split by `re_bind`'s facts (`LOFT_TRACE_REBIND_BUFFER` names them): 72 rebinds had no free at
all (a first bind under another name), 51 a stash because the value reads the local, 44 a stash
for the local's null alone.  The last group is sound to hand: nothing else asks for the stash,
and the handed bind's clear is guarded by the null, so a null `d` takes a mint and a live one
is refilled.  The corpus's `FreeRefUnlessEntry` sites go 337 -> 303, each traded for a null
test and a clear.  Guard: the suite cell
`rules/heap/H-ClearRelease/a-nullable-local-rebound-from-a-call-in-a-loop-is-refilled-and-keeps-no-old-record.loft`;
`LOFT_NO_REBIND_NULLABLE_AS_BUFFER=1` keeps the buffer.  The admission asks `re_bind`'s own
verdict (`ReBind::stash_for_null_only`), never the fields it is made of: rebuilt from them it
missed `reads_view`, so `c = v_if(c ?? d, …)`, which reads `c` through the join's lift, was
handed `c` and the clear emptied the record the lift named (the self-hosted front end's
`cursor_arm`).  Guard: `O-Buffer/a-rebind-whose-call-reads-the-local-through-a-coalesce-is-not-handed-it`.

*Record (2026-12-16) — the 72 declines with no free hold no test.*  Re-measured at a060f27adb
(the same 196 programs): still 72.  The pass meets each as a second `Set` of its local, but the
first is the prologue's null reservation (`t = build(5)` in 164's `c11`), so `re_bind` answers
`DisplacedFree::None` and the hoisted `__ref_N` is a null slot the local adopts.  66 of them
carry no store test on the buffer at all; the 6 that do (1954, 239's `k2`, `remove`, `in_match`)
test it at another rebind of the same local.  Handing the local saves a slot and its null init,
not a test, so the pass leaves them.  The corpus's IR deciders by witness at the same commit
(8903, operands parsed whole): call buffers 2944, closures 2423, `__fkeep_` 1536, `__ret` 545,
`__kept_` 376, `__vdb_` 319 (227 of them a closure's captured store), user locals 200, `__lift_`
196, `__rbw_` 194, `__own_` 55.  Of the 196 lift frees one follows a bind of its operand to a
projection of the lift (h9's `via_bound_field`, in the attic); the rest free at a scope's end.

**S6 — the slot and the rule (S).** Under "always owns", `__own_<name>` is removed (the stored
variable field, with the program-cache format version bumped, ownership.md:496); under the
owner-slot fallback it stays, renamed for what it is.  `(O-Witness)` is restated with no
identity test, its cells re-asserted.  Byte-identical: the corpus, against S5's binary.

*Design (2026-12-12) — the residue holds.*  S6's byte-identical restatement assumes S5 left
no witness test, and 77 remain where the rebind's store is chosen at run time (a `??` chain, a
stored reference, a literal in a pooled buffer, a projection of a local in the reach).  A2's own
text answers them: a view of another store leaves the slot as it is, and its store goes at the
next owning assignment or the scope's end.  Holding is never earlier than today's test, so it
cannot free a store a value still lies in; it can only free later, and two readers observe
later:

- a drop hook runs when its record is displaced (`@FR-H-Drop`), so a hooked type keeps the test;
- a captured local hands its witness to the closure record at the build, and the loft#2699
  hand-over and `MintUnless` repoint the witness right after the release: those keep it too.

A returned local was a third suspect (its return skips the witness's release) and is not one:
its return copies a view into the caller's buffer and releases the witness at the exit, and a
mint before the return released what the witness held.  Four return shapes (a hold on one path,
in a loop, a mint after the hold, an early return) answer the hand-computed values and are
clean under strict stores with and without that exclusion, so it was removed.

Every other reader already treats the slot as possibly a view (the C writer's
`fresh_unless_owned` and `call-copy` arms), and the deferred copy writes the witness only right
after a whole-local bind, whose release emptied it.  The cost is memory: at most one store per
witnessed local, held until its next mint, null rebind or plain release, or the scope's end.
`LOFT_NO_WITNESS_HOLD=1` keeps the test.  Red: a leak (a captured shape the exclusions miss), a
hook running late, or a double free where a later release assumed the sentinel.

### Defects found on the way

The defects P3's probes and the sequence gate found, each fixed with its switch and guard:
[p3-found-defects.md](p3-found-defects.md).

## P4 — callee summaries, conventions, and the reuse caches (R3, D4 A1)

P4 has its own doc: [p4-design.md](p4-design.md).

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
