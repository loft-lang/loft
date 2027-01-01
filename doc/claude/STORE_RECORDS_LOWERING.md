<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# STORE_RECORDS_LOWERING.md — how an assignment is lowered

The records read what an assignment does to stores from one decision, `bind_lowering`, and a census holds
the C writer to it.  This page is that half of [STORE_RECORDS.md](STORE_RECORDS.md).

## What the IR does not say yet: how an assignment is lowered

An IR `Set(v, value)` does not say what happens to stores.  The code generator decides it:
`gen_set_first_at_tos` and the reassignment path in `src/state/codegen.rs` choose among about
30 named lowerings (`LOFT_TRACE_BIND` prints the one each assignment takes): bind `v` to the
value, deep-copy the value into a fresh store of `v`'s own and free the source, adopt the
store a callee minted, move, and more.  The choice reads the facts the records must not
trust (`deps`, `return_adopts_fresh_store`), and the C backend (`src/c/`) repeats it in its
own code.

So the IR is not yet a full description of a function's stores, and a record built from it
alone mis-reads every assignment whose lowering copies.  Measured: `x = f(e)` where `f`
answers its argument on some paths reads as "`x` views `e`'s store" in the IR, while the
emitted code copies into a fresh store, so the records report a double free that never
happens.

The store abstraction therefore has two halves: the records, and **the lowering choice moved
into the IR** — each assignment says, in the IR, whether it binds, copies, adopts or moves,
decided once and read by all three code generators and by the records.  Until then the
records can only read the choice the interpreter's code generator made.

The C writer already reads `bind_lowering` for these choices.  Whether a bind copies a
projection is read alone (F4 at a first bind, R2d at a rebind).  The others each have a switch
that gives the writer back its own test: whether a rebind copies a call's answer into the variable's own
store (only where `re_bind` copies or joins; `LOFT_C_OWN_CALL_COPY=1`), another
variable's record (only where `re_bind` copies it, R2c; `LOFT_C_OWN_VAR_COPY=1`), whether a
rebind joins at run time (also a kept local, where `re_bind` joins it, R1; `LOFT_C_OWN_JOIN=1`), a vector local's first null-init mint (`LOFT_C_OWN_VECTOR_NULL=1`),
a tuple member's first bind (`LOFT_C_OWN_TUPLE_MEMBER_BIND=1`), and whether a reassignment frees
the store it displaces at all (`re_bind`'s `DisplacedFree`; `LOFT_C_OWN_DISPLACED_FREE=1` frees a
compiler temporary's null reset again, a second free the writer's same-store guard makes a
no-op).  A store only the C program makes is one the records never see, so under
`LOFT_OWN_ORACLE=check-records` the Rust C writer reports a rebind it copies where `re_bind`
decides no copy as `store-diverge` (`@FR-O-NoDiverge`); `own_sweep.py --native` reads it.  It
also reports, as `store-leak` (`@FR-O-Owner`), a rebind copied out of the store its own variable
holds (`x = k.sub[0]` with `k` an element of `x`, or an arm's temporary that the branch's next
pass reads a part of) that does not release that store after the copy
(`LOFT_C_ALIASED_PRIOR_KEEP=1`), and, as `store-refree` (`@FR-H-FreeTwice`), a rebind through a
function value that releases what it displaces where `re_bind` releases nothing: a temporary that
holds the PLACE a `-> &T` function answered owns no store (`LOFT_C_PLACE_CALL_FREES=1`).  Where the two disagreed and the rules side with the C writer, the decision itself
moved: a rebind from a call whose answer is the store it minted in its buffer adopts that store
at every bind, as the first bind and C do (`@FR-O-Move`); `LOFT_NO_REBIND_ADOPTS_MINTED=1` copies
it into the local's own store again (the interpreter's arm R2b).  And a heap-enum local bound
from a call that answers fresh on one path and a view of an argument on another is joined at
run time as a record local is (F9a / R1, `OpBindOrCopy`); `LOFT_NO_ENUM_JOIN=1` deep-copies it at
every bind.  That join takes no protect bracket, so no bracket stands between a wrong
signature and the caller's store: a function's return is the join of every return site (`@FR-F-Ret`), and a mid-body
`return` never narrows the published deps while the rest of the body is read — the prune of a
stale parameter dep waits for the tail, or for the end of a body whose returns are all mid-body.
Narrowed at the site, a recursive call parsed after an early fresh `return` read "fresh", and its
append released the argument's store (`LOFT_MID_RETURN_PRUNE=1` prunes at the site again).  A renamed return buffer with an entry witness rebound from a closure call takes
the call's answer through the runtime copy-or-adopt (`@FR-O-Unknown`, R2a) as any local does, as
the C writer always did (`LOFT_NO_BUFFER_OPAQUE_CALL=1` binds it plain).  A rebound argument with
no entry witness frees nothing before the bind, as the C writer never did: a by-value parameter
is detached in the IR first, and a renamed return buffer holds the store its caller handed it,
which that free released under the caller (`LOFT_ARG_DISPLACED_FREE=1` emits it again; the
records report the free as a `store-wrong-end`).  The C writer's joined rebind (`join_stmt`) holds the
same line: a renamed return buffer frees what it displaces only with its entry witness, and
never the store the caller handed (loft#2686); `LOFT_NO_C_JOIN_ENTRY_GUARD=1` frees it bare <!-- doc-lint: ok -->
again, which the lowering census names `join-arg-bare`, an arm the interpreter never takes.  A nullable local, whose
displaced free waits until after the bind, joins too when
the value is a call that does not read it, with its slot reset first so the copy arm mints a
store of its own; `LOFT_NO_STASHED_JOIN=1` copies it.  A copied call result's source-free
spares the stores the reference arguments hold AFTER the call (`@FR-O-Move`), a store-number
compare in both writers: a callee that re-points a `&` argument and answers its old
store hands that store to the copy, and one that answers the new store hands over a store the
argument still holds.  `re_bind` itself frees nothing a
keyed local displaces when its null init minted nothing and every value it is bound to is a null
or a borrow (`__kvb_N = b.0`): it never holds a store (`LOFT_KEYED_VIEW_DISPLACED_FREE=1`).  A writer row's `lowering=` asks
`bind_lowering` over the IR the writer reads; the bytecode writer changes some variables' deps
while it generates, so its own row can answer differently for the same assignment — the census
pairs against that row, never the `lowering=` field.  `scripts/bind_census.py` pairs every assignment's lowering on the interpreter and
on one writer (`--writer c|native`) and lists the arms the two decide differently.  Every row
names its source line, so the census pairs by site; an interpreter row carries the facts its
lowering read and a C row the arm `bind_lowering` decides beside its own (`lowering=R1/b2=stash
join`).

A block that hands over a local it bound itself — a discharge read in place, `{ t = f(b); if
!t { panic } t }` — is bound plainly on every writer (`bind_lowering::block_hands_over_its_own`,
`@FR-O-Move`): the local's own bind already joined, copied or adopted the call's answer, so a
second join at the outer bind had a copy arm that could not run.  `LOFT_DISCHARGE_BLOCK_JOIN=1`
joins it again on the interpreter.

### The lowering census is a gate

`make bind-census` runs the census over the language suite with `--check`: it fails when the C
writer lowers an assignment with a store effect other than the interpreter's, or meets an
interpreter arm it has no entry for.  The judgment is two tables in `scripts/bind_census.py`:

- `C_EXPECTED` — the C arm each interpreter arm becomes when both decide alike.  Three facts
  ride on the interpreter arm's name, each the one shared answer both writers read: the
  displaced free (`b2=`), whether a null init mints (`mint=`, `vector_null_mints` and
  `lazy_buffer_mints_at`), and whether a call copy releases its source (`srcfree=`,
  `call_return_frees_source`).
- `C_REPRESENTATION` — the C arms that choose how a value is HELD (a value record, a scalar
  kept across a chain, a rewritten bind, a write through a link) and are met under any
  interpreter arm.  The census cannot see inside these: that each takes its store effect from
  `bind_lowering` is checked by the C sweep and the store sweeps, not here.

Both sides keep every generator one (`LOFT_NO_GEN_INLINE=1`): a C build runs the body of a generator
call as the loop of its `for`, a test run on the interpreter steps the generator, and the rows would
be of two programs.  Both sides build the program whole (`LOFT_PER_FILE=0`).  A program built file by file is open, so
the C writer leaves out the whole-program rewrites (`(R-ValueRecord)` on a signature, a callee's
copy variant) the interpreter applies, and the census would compare two different programs.

A new arm on either side is added to the table it belongs in, with the rule that settles it.
The C is written, never compiled: the rows are printed while it is written, so the census sets
`LOFT_CC=true`.  The nightly `Lowering census` job runs the whole suite; `tests/bind_census.rs` holds one
program on every PR and proves the check can fail.
