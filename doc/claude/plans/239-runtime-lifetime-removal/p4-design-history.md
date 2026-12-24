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
