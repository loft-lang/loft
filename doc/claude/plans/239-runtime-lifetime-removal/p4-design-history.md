<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# P4 — finished steps

The steps of [p4-design.md](p4-design.md) that are done, moved here as they close.

## S10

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
*Done (2026-12-24):* four sites were already gone; the `&` write-back armed in no program since
@C185 (4382 programs, emission identical with it off) and left with its `__vrb_` snapshot, both
backends and the port; the B-Ref-Write cell now catches `LOFT_NO_PARAM_WRITE_INTO` (loft-suite 31873872).

## S9

*Measured (2026-12-24, at 061283d36e):* `LOFT_NO_RETURNED_HOOK_GUARD=1` changes 38 programs' IR, 11
programs' C, and breaks one (`H-Drop/2552-…`'s `handed`, both backends): every record local's free
at a record return was guarded.  *Built:* `StoreFlow` (`scopes/store_flow.rs`; none where a function
calls itself) keeps plain the free of a local no store reaches from the value returned, at all three
legs: census IR M3 −49, M2 −3, none rising; a sentinel held all 823 pairs (its control fired).
Guard off then changes 33 of 4382 programs' IR, 14 C, and `handed` still breaks: what is left are
join sources (`j7`'s three-way return, `handed`'s join-bound `r`) the per-arm leg declines.
*Built:* order — a return sees only the binds before it or in a loop around it (`at_return`; the
k-th return scanned is the walk's k-th when the values are equal: 215 501 matched, 0 not).  IR M3
−35, M2 −3 more, none rising; a sentinel at each return of the final IR found no free a
flow-insensitive run did not, and its control (no binds seen) 754.  Ignoring loops changes 3
programs, none failing: the frees it flips are over-approximations (a call's copy, not its operand).
*Residue (at 3723556f24):* guard off changes 33 programs, 66 guarded hooks.  Why the per-arm leg
(`join_released_per_arm`) declines each: 28 a materialised arm, left to `return_field` whether or
not it can take the exit; 17 the sweep after the arms names a source (`j*_m`); 8 an arm that is a
call; 2 a source viewing another (`handed`); 11 reach no join leg (6 closure records, 4 bind-site
guards in 2552's loops, 1 other).  *Built:* the leg defers to `return_field` only where its source
test admits the exit (`return_field::may_take`, the half of `admit` the scope pass can ask); the
materialised arm then releases per arm.  72 programs change; `return_field` admits the same 18
exits; census IR M3 −172, M2 −4 (18 functions +1: the buffer's entry-witness test now sits in each
null arm, one runs per path), bc M2 −171, M3 −172; guarded hooks 66 → 44, the buffer group 31 → 9.
Left: 23 user locals (`j*_m`, the sweep names a source), the closure records, 2552's bind sites.
*Built (L8):* the 17 `j*_m` sites declined on a sweep guard `OpFreeRefIfDistinct(__ref_1, a)` —
the buffer handed to the call `a` was bound from — whose witness shares an alias class with the
source `a`: released first in an arm, `a` would read as distinct and the buffer be freed twice
(loft#2194).  The guarded leg runs the sweep before the releases, so the per-arm leg now runs
such a guard at the head of each arm, ahead of the releases; it names no `__ret_N`, so nothing
after the decision re-keys it.  It declines where an op the sweep keeps ahead of the guard reads
the guard's witness (`once_bound` in O-Buffer's adopter cell: `(__ref_p2_1, x)` ahead of
`(x, __ncc_1)`), which would read it released.  `LOFT_NO_ARM_SWEEP_AHEAD=1` declines every
shared-witness guard.  38 programs change; census IR M2 −22, M3 −41, bc M2 −36, M3 −41;
guarded hooks 44 → 21 (user locals 23 → 2, call buffers 9 → 7).  Left: the closure records,
2552's bind sites, the call-buffer group.
