<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P3 — defects the step's probes found

P3's probes and the slot-sequence gate found these defects while P3 S5 and S6 were built.  Each
was fixed at its chokepoint, with a switch that brings it back and a guard cell; the step's
design is in [p2-p4-design.md § P3](p2-p4-design.md#p3--one-ownership-per-local-r1-m2-b-m3-g5s-own-half-the-__own_-witness).

## Found by the hold's probes (2026-12-12) — a choice of named locals, and a moved store

Three defects of one mismatch, all on main before this step except the last, which this
branch's owner-typed locals exposed:

- **The witness read a choice before its arms were lifted.**  `x = alt(n) ?? d` gives the
  arm `d` a copy in a `__lift_N` (`Scopes::arm_bind`), so once lowered `x` views compiler
  temps on every path.  The witness scan runs before that lift, saw `Var(d)`, and the oracle
  called the bind an owned copy: `x` was never mixed.  A view-typed `x` then leaked the store
  it held before; an owner-typed `x` (a later mint makes it one) released the choice's store
  beside the temp that holds it.  `witness::held_after_arm_lift` reads such a choice as a
  view (`LOFT_NO_WITNESS_ARM_LIFT`).
- **A witnessed local aliased the arm.**  `arm_bind` skipped the lift for a witnessed
  binding, and nothing else copies into one, so `x.k = …` wrote `d.k` (silent; main crashed
  on the same shapes first).  A witnessed binding now lifts on every assignment, except where
  the copy carries a drop hook: that is a move (`@FR-H-Move`), `d` is not read again, and the
  hook must run at `x`'s displacement (`LOFT_NO_WITNESSED_ARM_LIFT`).
- **A bound move left the witness holding the moved store.**  `y = keep(x)` with `x` not
  read again moves `x`'s store into the call; the let-go nulled `x` and its buffer but not
  `__own_x`, which released `y`'s record at `x`'s next mint.  The let-go now resets the
  witness too, unreleased (`LOFT_NO_LET_GO_WITNESS`).

Guards: `O-Witness/a-local-bound-from-a-choice-naming-another-local-has-one-owner` (the
leak, the double frees, the move) and `B-Copy/a-choice-arm-naming-a-local-copies-into-a-
witnessed-binding` (the alias); the slot matrix's sequence axis reaches the shape through
its new `co.y` row (`alt_<t>(p) ?? y`).  The static checker reports the first and third
with the cure off; the second is a value defect it does not model.

## Found by the `??` loop families (2026-12-12) — a bound owned join is a move

`x = rk(i) ?? R { … }` binds a fresh value, so `@FR-H-Move` makes `x` its owner; the parser
typed `x` as a view of the `??`'s temps instead, and only loft#2737's return leg read it as an
owner.  On main both backends leaked at a rebind, lost a hook where a renamed return buffer was
rebuilt over the record, ran a hook twice in a non-renamed loop, and freed a record a capturing
closure still read (heap-history.md D-heap-53).  The bind now moves the join
(`Parser::bind_moves_owned_join`, `Function::is_join_moved`, image flag `join_moved`): the
scope pass resets the subject temp and the default's holders behind the bind, the witness reads
a mint, the `owned_refs` record keeps the owner, and the literal-buffer pairing skips the moved
work-ref (`LOFT_NO_OWNED_JOIN_BIND`).  A moved temp holds no store at any exit, so the exit
sweep releases nothing for it (`Scopes::moved_join_vars`): without that, each kept a guarded
drop hook, and the ten functions the move reached rose from 143/234 deciders (IR/bytecode) to
more; with it they fall to 119/205.  A local an earlier bind left viewing a parameter keeps that
view through the move (`Parser::earlier_views`), so it stays a witnessed mixed local and is never
renamed onto the return buffer — renamed, its first bind's record was freed twice.  A moved
join answers a store of its own on every path, so it is no view to copy
(`bind_lowering::binds_a_moved_join`, asked inside `answers_a_view_to_copy` by both writers):
copied into a fresh store while the temps were reset, `m = lft(m) ?? N { … }` in a loop left
the store the copy read with no owner.  The port
carries every clause, loft#2698's temp-held view and loft#2737's owned-join chain (the flag on
`??`, the rebind clearing, the return leg), which it had lacked, with it.  Guard:
`H-Move/a-local-bound-to-an-owned-coalesce-owns-it-past-a-rebind`.

*Found by the store records at the PR (2026-12-15).*  A subject the join's test reads as null
may still hold a store: a null element or field copied out of a container is returned as a
live record whose tag says null.  The default arm ran, the subject temp was reset behind the
bind, and that record had no owner: one leaked record per pass on both backends (a callee
answering `v[0]` of a `vector<Sh?>`).  The default arm of a moved join now releases its
subject first (`scopes::scan_set::release_moved_subject_on_default`, ported in
`scope_scan.loft`; `LOFT_NO_MOVED_JOIN_DEFAULT_FREE=1` leaves the arm as it was), a no-op for a
true null.  The records already report the leak with the release off.  Guard:
`H-Move/a-join-bind-whose-default-runs-releases-the-store-its-subject-answered`.

## Found by the sequence gate's baseline (2026-12-14) — three chokepoints

- **A loop's `??` rebind after a sibling loop's bind** (903dfe939e): `loop_coalesce_locals`
  read "bound before the loop" from the FIRST bind's depth; it keeps the shallowest
  (`LOFT_NO_COALESCE_SHALLOW_BIND`).  Guard `O-Witness/a-coalesce-rebind-in-a-loop-after-a-
  sibling-loops-bind-is-witnessed`.
- **A site inside a release guard** (fb38f2f51b): `lease::Pass::before` returned at a scaffold
  without visiting it, so a site inside read as unreached (= read) and the C writer took a
  deferred copy after the witness's exit release (`LOFT_NO_SCAFFOLD_SITE`).  The records cannot
  see the C writer's copy points: owed in STORE_RECORDS.md.  Guard `R-DeferredCopy/no-deferred-
  copy-is-taken-in-an-exit-release-after-the-local-is-dead`.
- **A vector first bound in a join and rebound from itself** (502b27398e): its pre-init at the
  `if` waited for a dep a later `??` gave it; a vector's null-init reads none
  (`LOFT_NO_VECTOR_PREINIT_ANY_DEP`).  Guard `B-Scope/a-vector-first-bound-in-a-join-and-
  rebound-from-itself-is-one-local`.  The port carries it, and with it two delivery legs it
  lacked for a parameter tail with early literal returns (`param_tail`, and the literal copied
  at its `return` when the first pass's result names a store).
- **A loop's arm lift at an early return** (e1f3ffbdb6): the lift a `??` default is copied
  into is homed outside the loop and made at its bind, so a `return` ahead of the bind in the
  body freed nothing of it; the loop's pre-pass makes it first (`LOFT_NO_LOOP_PRE_LIFT`).
- **An arm naming the local it rebinds** (5198de5239): after an ended binding of its name,
  `x = alt(x) ?? x` compared the unmapped arm with the split bound, copied `x` and dropped
  the record `x` still held (`@FR-H-Drop`, `LOFT_NO_SELF_REBIND_MAPPED`).
- **A local renamed at a mid-body `return` and bound from a `??`** (ef2cebae8a, `d8`, the
  third r-family seq line; `LOFT_NO_MIXED_MID_RETURN_UNRENAME`).  Guard `O-Witness/a-local-a-
  return-answers-before-a-coalesce-binds-it-is-copied-into-the-buffer`.  `if k { return x; } x = alt(x) ?? y` renames `x` onto the return buffer at the
  `return` on pass 1, before the `??` bind is parsed.  The bind types `x` as a view of the
  `??` temp, so no rebind frees what it displaces (a leak), and on a run where `x` takes the
  temp's store the exit frees it through both (twice; a read after free in a loop).  Matrix
  (tmp `m01`–`m11`, `n1`–`n6`): every `??` with a call subject and a local or self default,
  straight-line or in a loop, records and struct-enums, either bind order; a fresh default, a
  plain rebind, a value branch and a vector (never renamed at a mid-body return) are clean.
  The rule settles the cure: `O-Witness` witnesses a local whose binds mix ownership and puts
  every copy into it in a fresh store, never in place, and the renamed buffer is written in
  place.  So such a local is never the renamed buffer.  Pass 1 records each mid-body rename;
  once the body is whole, a renamed local bound from a `??` anywhere in it gives the buffer its
  name back, and pass 2 refuses that rename by (function, name), so the return copies the
  local into the buffer and the scope pass witnesses it (the shape the non-renamed loop case
  already takes).  No delivery is lost: pass 2 already copied such a tail into a fresh store.
  Built so: all 23 matrix programs are clean on both backends, values hand-checked.  The port
  reads the `??` bind off the syntax (its pass-1 IR binds the local from `NdNull`, not an
  `ncc` block), and its `MaterializeView` tail copies into the buffer that kept its name.
- Port gaps left, older than these: a vector `x = alt(x) ?? x` keeps `x` on null in the port
  (Rust binds the `??` value), and a tail `alt(x) ?? x` record return is not materialised.
  Both run alike; the final IR differs.
