<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 — the inventory: every run-time lifetime decider, by root cause

Read from the code at `tuxedo-work` 4244b5e752 (2026-12-04) by three read-only sweeps; the
"why run time" column comes from the code comments and `formal/` — each static replacement
is a HYPOTHESIS owed a falsifying cell (README § Phases).  Ids: M1–M7 are the register's rows
([RUNTIME_LIFETIME.md](../../RUNTIME_LIFETIME.md)); M8–M13 are the deciders the sweeps found
that the register did not list.

## The deciders the register missed

| Id | Decider | Where | Decides |
|---|---|---|---|
| M8 | Call-bracket free protection, a per-store count (`protect++/--`) | `n_protect_store_frees` (`src/native.rs:1602`), `loft_protect` (`src/c/loft_rt.h:4113`), emitted at `parser/expressions.rs:9473`, `scopes/args.rs:926`; read by `free_displaced`, `release_copy_source`, the keyed writes | whether a copy's source, a keyed write's source or a displaced store is freed while a `const` argument is protected |
| M9 | Generator argument holds, a count | `Store.frame_holds` / `orphaned` (`src/database/allocation.rs:1045`), `loft_hold_for_frame` | a free deferred to the last of caller scope and generator frame (`G-Arg-Rebind`) |
| M10 | Generator frame holds, a count | `CoroutineFrame.holds`, `OpCoroutineRetain`, `free_coroutine`, `loft_gen_free` | a frame and its heap locals freed by the last holder (`G-Hold`) |
| M11 | Fn-ref return hand-up, a table plus an allocation-serial test | `fnref_bufs` / `hand_up_returned` (`src/state/mod.rs:2011`), `loft_fnref_*` (`loft_rt.h:4222`), `OpFreeRefOrHandUp`, `OpFreeRefUnlessEntry` | which frame owns a store a call through a function value returned |
| M12 | Liveness skips that mask a defect | `drop_fn_ref` (`state/mod.rs:1608`), `loft_drop_closure` (`c/fnval.rs:332`), `free_coroutine`'s locals, the stale `fnref_bufs` skip | a cascade or free skipped because another path already released the store |
| M13 | Allocator parking | `loft_slice_give`, `loft_park_put` (C only) | park or pool instead of free, by a table lookup |

Siblings of M3 the census did not count: `OpFreeRefOrHandUp`, `OpFreeRefUnlessEntry`,
`OpReleaseRecIfDistinct`, and the frees the writers synthesise with no IR node
(`state/codegen.rs:2844/3600/4246/6565`, `c/body.rs:6998/7013`).

Not deciders: `OpDropEnter`/`OpDropLeave`, `LOFT_POISON`, `LOFT_STRICT_STORES`, a free of an
already-freed store (fails the run unless `LOFT_ALLOW_REFREE`), the fault-path unwind tables
(`database/lazy.rs:275`, `loft_release_stores_since` — candidates for § Allowed).

## The root causes

Every decider answers one of six questions the compiler does not settle today.

| Cause | The question decided at run time | Groups (sweep ids) | Rules that STATE the run-time decision |
|---|---|---|---|
| **R1 Mixed local** | does this local own its store, or view another's — after this assignment? | M2-B, M3-G5, the `O-Witness` `__own_` slot | `(O-Witness)` (one flow-insensitive dep list per local) |
| **R2 Join delivery** | which arm's source did this join or return deliver? | M2-C, M3-G4 | — (`F-Ret` defines the return as the join of its sites) |
| **R3 Opaque callee** | did the callee fill my buffer, answer its argument, rebind its parameter, re-point the link? | M3-G1/G2/G3, M2-D, M5 (`f = keep(f)`), M8, M11 | `(O-Buffer)` "no static bit can say", `(F-Ret)` loft#1884 |
| **R4 Shared closure state** | which name or record holding a closure, or a store it captured, lets go last? | M1, M5, M6, M2-A1/A2/F, M3-G6, M4 A–D | `(L-CapKeep)` "decided by store identity", `(L-CapRebind)`, `@C180` |
| **R5 Generator holds** | who is last: the caller's scope or the generator frame? | M9, M10 | `(G-Hold)`, `(G-Arg-Rebind)` |
| **R6 Stored reference home** | does this field's record lie in its holder's store? | M2-E | `(H-RefHome)` |

M4's groups and M12 are the guards that a release under R1–R4 still needs because a store
can be released on another path or name: they go with their cause.  M13 is an allocator
question, not an ownership one (README § Decisions, D4).

## Static facts that already exist

| Fact | Where | Used by | Can discharge |
|---|---|---|---|
| Every exit of a callee answers its buffer | `Parser::callee_buffer_exits` (`parser/expressions.rs:3827`) | R-Place admission only | R3 / M3-G1 for those callees |
| Two locals live in different stores | `StoreFacts::distinct` (`opt/push_window.rs:151`) | the C emitter only (`c/body.rs:882`) | every guard whose operands it proves apart, on both backends |
| A witness that is storeless, dead or transient | `c/body/value.rs:136`, `transient.rs:1563` | the C emitter only | the same guards in the interpreter |
| Per-value ownership `Own::{Owned, Borrowed, Join}` | `use_analysis::ownership_of` (`use_analysis.rs:5915`) | many | `Join` marks exactly what R2/R3 must distribute or make uniform |
| A bind copies, its copy elided where unobservable | P2-R1 `ViewWalk` (`scopes/view_walk.rs`), @C181 | binds | R1, if the elision is decided per LOCAL, not per assignment |
| One owner among coexisting records: the leaver, else the first | `(L-CapOne)`, `capture_adoption_owns_free` | adoption | R4 / M2-A2 applied per path |
| Per-arm hook placement | the #1515 rewrite (`scopes/drops.rs` `scope_end_hook`) | hooks | R2 |

## Sites, per group

The full site lists (file:line, emitter vs reader, guards) are the three sweep reports,
summarised above; re-derive them with `scripts/runtime_lifetime.py --sites <M>` once P0 has
registered every pattern.  Group ids: M2 A1/A2/B/C/D/E/F and M5; M3 G1–G8 (G8 decides no
lifetime: a free-unless-null spelled with this op, `match_fields.rs:1416`, `opt/tail_self.rs:341`);
M4 A (cascade before a record's free), A' (detach shared names), B (captured-record
stand-down), C (owner handover), D (rebound captures in loops).

## What the corpus emits — the P0 baseline

`scripts/runtime_lifetime.py --emitted --c` over the corpus (3723 programs: `tests/scripts`,
`tests/docs`, `examples`, the language suite), with a dev binary built at `ebe06c1be1`, the
census at `bb23ba4fbe` (2026-12-04, 10.5 minutes at `--jobs 4`).  3108 programs emit rows; the
435 without introspection are refused programs.  The table is a record, not an input: every
later phase measures its two binaries fresh.  Total = sites emitted, reach = programs.

| Group | IR total / reach | bytecode total / reach | C total / reach | stdlib + C runtime |
|---|---|---|---|---|
| M2 `OpDistinctStore` | 6050 / 533 | 17494 / 1388 | 7064 / 514 | 3 bc, 16 c |
| M2-w, the C writer's own identity tests | — | — | 18738 / 1047 | 99 c |
| M3 `OpFreeRefIfDistinct` and siblings | 13370 / 1334 | 18377 / 1496 | 14529 / 1297 | 3 ir, 10 bc, 12 c |
| M3-G8, a free of a present value | 24 / 7 | — | — | — |
| M4 `OpStoreLive` | 1747 / 179 | 1747 / 179 | 1864 / 177 | 17 c |
| M5 `OpFnRefDetachShared` | 250 / 29 | 250 / 29 | 328 / 29 | — |
| M8 protect bracket | 128 / 31 | 1753 / 249 | 203 / 31 | — |
| M10 `OpCoroutineRetain` | 36 / 12 | 36 / 12 | 44 / 12 | 4 c |
| M11 hand-up | 1 / 1 | 975 / 225 | 2750 / 503 | 43 c |
| M13 parks and pools | — | — | 168244 / 2988 | 116 c |

M9 (generator argument holds) and M12 emit no op: they live in the runtime alone.  The C
column counts a split function's dispatcher beside its whole form (a census fault fixed in
P1c S4): it over-reads functions large enough to split, and a later phase re-measures both
binaries with the fixed census.

**Where the backends differ, read.**  The bytecode's extra M3 are the interpreter writer's
synthesized frees (`src/state/codegen.rs` `set_var`, `generate_set_inner`, …), its extra M2
the null-out half of each interpreter M3 free (`codegen.rs:4631`), its extra M11 the
`OpFreeRefUnlessEntry` the writer adds (`:2840`, `:3598`), and its extra M8 the deep-copy
bracket it adds (`:4319`, `gen_set_first_ref_call_copy`).  C counts after the writer's own
lowering: a short constant loop it unrolls emits a site per turn.  M2-w is a trend: it also
holds `@FR-R-Alias`'s versioned loop test, which decides no lifetime.

**Closures (the P1c and P5 denominator).**  1034 functions build 1454 closure records; those
functions emit 6217 deciders in the IR, 4.28 per build (M2 3679, M4 1561, M3 779, M5 188, M8 9,
M10 1).  113 of the functions emit none.

## Attribution by witness

Measured on `tuxedo-work` 069c16fff6 (main 02a0a66b3a plus the copy-walk fix), 2026-12-05: every
IR decider (`OpDistinctStore`, `OpFreeRefIfDistinct`, `OpReleaseRecIfDistinct`) over
`tests/scripts` and the language suite (3060 programs, 891 emit one), attributed to the phase
that removes it by its operands' names.  A record, not an input.

| Witness or operand | IR deciders | share | phase |
|---|---|---|---|
| a call's hidden buffer `__ref_` / `__rref_` | 3465 | 51.7 % | P4 (G1–G3, M2-D) |
| the return buffer `__ret*` | 353 | 5.3 % | P4 |
| a parameter's rebind witness `__rbw_` | 316 | 4.7 % | P4 S2 |
| the owner witness `__own_` | 792 (415 with P3 S2) | 11.8 % | P3 S2, S5 |
| the lift witness `__lift_` | 738 | 11.0 % | P3 S5 |
| a closure record `___clos` | 469 | 7.0 % | P5 |
| a view temporary `__vdb_` | 410 | 6.1 % | P3 S5 |
| user locals only | 105 | 1.6 % | read per site |
| an `_ncr_` temp | 51 | 0.8 % | P3 S3 |

**A decider the register missed: `OpBindOrCopy`.**  The `@PLN85` join bind adopts a call's
answer when it is fresh and copies it when it is in the witness's store, decided per run by a
store-number compare (`state/io.rs` `bind_or_copy`; the C writer spells it as a
`.store_nr ==` test, which M2-w counts).  The bytecode census did not count it: 1773 sites.
1401 of them push the SAME variable as source and witness: the whole-value copy of another
local (`ReArm::VarCopy`, arm R2c, and its first-bind twin), which uses the op for its null test
— a present source is copied, an absent one leaves null.  They decide no lifetime; a dedicated
"copy unless null" op would make the census read only the 373 real joins, which are P4's (a
callee summary says whether the answer is fresh).
