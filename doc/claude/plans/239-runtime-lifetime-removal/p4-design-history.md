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
