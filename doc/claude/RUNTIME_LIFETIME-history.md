<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# Runtime lifetime deciders — history

The record companion of [RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md): rows that left the
register, and the examples the working doc no longer carries.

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
