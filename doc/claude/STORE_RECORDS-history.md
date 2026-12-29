<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# STORE_RECORDS-history.md — the record of [STORE_RECORDS.md](STORE_RECORDS.md)

## The rustc writer's own lowerings, moved on 2026-11-24

The rustc writer (`--native-rust`) retired with `@C170`.  These passages described lowerings
only it applied, and the switches that restored each; the records read IR and never saw them.

On rustc `--native`, a call arm inside `output_set`'s `_old_<name>` stash leaves the displaced
store to that stash (`Output::old_stash_var`); `LOFT_NATIVE_INNER_DISPLACED_FREE=1` frees it in
the arm too.  The records read IR, which both spellings share, so they cannot see this one.
Nor the next two, also rustc `--native` only: a call bind that aliases a borrowed view into a
never-free local (`adopt` is `true`) leaves `call_bind_owns` false, so a runtime-Join local's
owned-store tracker does not take the caller's store as its own
(`LOFT_NATIVE_VIEW_ALIAS_OWNS=1` does); and a guarded free of such a local
(`OpFreeRefIfDistinct`) lets its tracker go of the store it releases
(`LOFT_NATIVE_GUARDED_FREE_KEEPS_TRACKER=1` keeps it) — each switch re-frees a sub-rule run's
answer (P-Rule `borrowed`, `mixed_run`).

The rustc writer read `re_bind` for whether a reassignment frees what it displaces
(`LOFT_NATIVE_OWN_DISPLACED_FREE=1` gives it back its own test); its trace names its exits
(`rs-call-bind`, `rs-var-copy`, `rs-value-record`, `rs-tail` for the plain bind).  A reassignment `re_bind` binds plainly takes the rustc writer's plain bind too, not its
runtime copy-or-adopt (`call_bind_taken`; `LOFT_NATIVE_OWN_CALL_BIND=1` gives the arm back): an
owner witness then takes the answer as its own where it is no other argument's store
(`call_bind_declined`), and the plain bind's `_old_` stash stands down where the witness's
`_disp_` stash already releases the displaced store (`old_stash_var`).  A reassignment from
another variable's record copies only where `re_bind` copies it (R2c), the owner witness asking
the same (`var_copy_taken`; `LOFT_NATIVE_OWN_VAR_COPY=1`).

The rustc writer's census
(`--writer native`) is a report and has no table.

## Open work closed on 2026-12-15

*A record linked into its holder through a helper* (cell `H-RefHome/2859-a-record-linked-
through-a-helper-lives-as-long-as-its-holder`, cure switch `LOFT_NO_HELPER_LINKS=1`).  The cell
read **MISS** (uaf): the records followed a reference the frame writes into a holder, not one a
callee writes into its result or a `&` argument.  Closed by the link summary (`Carries::links`)
and the `&` argument rooting; with the switch the cell reads CAUGHT, and it carries `@catches:`.

*A closure handed to a generator that yields its parameter* (loft#2909, cure switch
`LOFT_NO_YIELD_FN_REFUSE=1`).  The parameter shape of `G-Own/2909-a-fn-value-holding-a-kept-
closure-is-not-yielded` read **MISS** (uaf): an advance answered a fresh store, and no summary
said that a yield hands over what a parameter names.  Closed by the yield summary
(`Carries::yields`), read at each advance.

## Open work closed on 2026-12-11

*A closure record a callee built, released by the caller* (cell
`L-CapOwn/2873-a-closure-in-an-enum-payload-is-released-with-its-variant`).  The cell read
**MISS** (leak) on the build before the cure: a callee's summary named the store it answered,
never what that store's records held, so the caller had no record of the capture the enum's
drop skipped.  Closed by the answer-holds summary (STORE_RECORDS.md § The checks, beside the
closure factories) and the cure switch `LOFT_NO_VARIANT_RELEASES_MEMBERS`, with which the cell
reads CAUGHT; the cell carries `@catches:` for it.

## Phases built, moved on 2026-12-22

1. **Records beside the checker.**  Built, as an observer (`src/store_records.rs`): `LOFT_STORE_TABLE=<fn>`
   prints them, `LOFT_OWN_ORACLE=check-records` reports their findings, `own_sweep.py --oracle check-records` counts them.
2. **The lowering decided once.**  Built for the store effect: `bind_lowering` decides every
   assignment's arm and displaced free, the bytecode writer and the records read only that,
   and the C writer is held to it by the census gate above.  Not built: the decision as a node
   of the IR, which phase 5 needs before a writer can stop asking `bind_lowering` per site.

## Many independent choices in one function

Eight choices between templates inside a loop took 225 s on a dev build, each alone half a second,
and `catches_records.py` read the time limit as CRASH.  Counting the merges of `widen` by hash
instead of building them gave 175 s: the walk over 256 graphs is the cost, not the merge.
