<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# Runtime lifetime deciders — history

The record companion of [RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md): rows that left the
register, and the examples the working doc no longer carries.

## The `&` link write-back (removed 2026-12-24)

Accepted for one PR (@PLN236 P2-R1, loft#2145) until @PLN239 P4 S10: after a call that may swap
a record `&` link handed to a `&` parameter, `src/scopes/args.rs` tested
`OpDistinctStore(link, snapshot)` and, where the link named another store, copied that record
into the place the snapshot named and pointed the link back.  The snapshot (`__vrb_<name>`)
was taken after the local's one bind by the scope pass (`view_rebind_locals`), and the local
released at scope exit only a store distinct from it.

@C185 writes a whole value through a `&` parameter INTO the place, so a link handed to one is
never re-pointed and no local met the admission any more.  Measured at 061283d36e over the
corpus and the language suite (4382 programs): emission with `LOFT_NO_LINK_ARG_WRITE_BACK=1`
was identical to emission without it, and no program minted a `__vrb_` snapshot, including
the loft#2145 cell the write-back was made for.  The write-back, the snapshot, its scope-exit
release, the gate `call_may_displace` and the switch left together; the loft-in-loft port
carried the snapshot and its release, which left with them.

## M1 — the closure-copy share count (removed 2026-12-11)

A fn-ref read out of a struct field and kept (`g = h.f`, a returned `h.f`) was a copy of its
closure record (`OpCopyClosure`, loft#2273), and the copy shared every store the record
owned.  Which of the two records let go last was a run-time fact, so each copy added one
share to each owned store (`src/database/closure_share.rs`, `closure_shares` in
`loft_store.h`) and a release took one back instead of freeing.  It did not make its own case
right: a callee that replaced the field while the caller held a copy still leaked one store,
and nothing reported it.

`@FR-L-FieldCall` (loft#2872) refuses every kept read of a field that can hold a closure, so
no program reaches the copy: a census of every `.loft` program in the tree and the language
suite on the build before the removal found no `OpCopyClosure`, while the two suite cells the
refusal retired emitted it 19 and 2 times on the build before the refusal.  The operator, the
share count on both runtimes, the C writer's lowering, the store-records arm and the
loft-in-loft port's copy left together.
