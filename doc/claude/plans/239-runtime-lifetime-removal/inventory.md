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
