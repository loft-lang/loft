<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# OWNERSHIP_MODEL history

## The call-bracket protect count (removed by @PLN239 P4 S6e, 2026-12-09)

`Store::free_protect_depth` was a DEPTH, not a flag: one call bracket inside another may
protect the SAME store, and a boolean let the inner release drop the outer bracket's
protection — after which the outer copy's source-free would free the caller's own argument.
S6a–S6c answered every bracket statically and S6e removed the count from both runtimes.
