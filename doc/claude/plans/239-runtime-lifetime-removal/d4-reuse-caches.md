<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 D4 — the reuse caches in the C runtime

**Approved by the owner (2026-12-04): A1**, reuse placed by the compiler; no A3 interim step —
the caches stay as they are until P4 replaces each with a static form that matches its gain.

Register row M13.  Four places keep memory a store or text released and hand it to the next
use instead of freeing it.  The compiler places every take and give, so none of them decides
who OWNS a live value; each decides, at run time, whether released memory is reused.

| Cache | Rule | What it keeps | Run-time decision | Measured gain |
|---|---|---|---|---|
| Slice carrier pool | `@FR-R-SliceArg` | a few stores per context a slice handed to a `const` parameter is copied into | **every** `loft_free_ref` scans the pool once it is non-empty; an idle carrier is PINNED, so a stray free of it is ignored | pluginabi `check_request` −19.5 %, `req_state_b64` −3.4 % (gcc, ship) |
| Fn-ref buffer park | `@FR-R-FnRefBuffer` frame clause | a record store kept between calls of a function, one `static` slot per function | slot empty → reuse, full → free; recursion mints its own; `par` workers never park | with the rule's loop clause, zttext `flow_layout_full` −16 % (hand-priced) |
| Work-text park | `@FR-R-WorkPark` | a frame's work texts' room between its calls, one `static` slot per function | the same as the fn-ref park | in `flow_layout_full`'s 6.55 → 3.98 ms, together with other rewrites |
| Text buffer pool | `loft_tp_give` | released text room | reuse or free by size | not separately measured |

Sites: `loft_slice_take` / `loft_slice_give` (`src/c/loft_rt.h`), `loft_park_take` /
`loft_park_put` (`loft_rt.h`), `loft_wpark_take` / `loft_wpark_put` and `loft_tp_give`
(`src/c/loft_text.h`).  The register's M13 pattern finds only the first two: P0 adds the rest.

## What is wrong with them, by the rule's reasons

- **A cost in every program**: the slice pool's give-back is a scan inside the generic free, so
  once a program has used a carrier, every free of every store pays it.
- **A hidden bug**: a pinned idle carrier swallows a stray free — exactly a compiler defect the
  run should fail on (`@FR-H-FreeTwice`).
- **The parallel case**: the parks are statics only the main thread may touch, so a `par` worker
  runs the same code without them — its speed depends on which thread runs it.
- **Optimisation**: a parked store's life spans calls the compiler cannot see together, so it
  can never be placed on the stack or freed early.

## The alternatives

| | Alternative | Run-time decision left | Speed | Defects fixed |
|---|---|---|---|---|
| A0 | Keep them as allocator internals (§ Allowed) | all four | as measured | none |
| **A1** | **Static placement**: the reused buffer has an owner the compiler knows — a frame local hoisted out of the loop for reuse within a call (`(R-WorkBuffer)`'s shape), a buffer the caller owns and hands down for reuse across calls (D2's calling convention, P4) | none | to measure: the hoisted and handed-down forms against today's caches, before the caches go | all: no scan in the free, nothing pinned, the same on every thread |
| A2 | Remove them, rely on the store allocator | none | loses the measured gains (−19.5 %, −16 %) | all |
| A3 | Keep them, made static where it is cheap: the give-back emitted at the carrier's own free (no scan in the generic free), no pinning (a stray free fails), the parks per context (`par` workers too) | the slot's empty or full state | about as today | the scan, the masking, the thread asymmetry |

**Recommendation: A1, with A3 as the step on the way.**  A1 is the rule's answer: reuse is a
placement the compiler makes, so nothing remains to decide at run time and the buffer can
later be placed on the stack.  It rests on P4's calling convention (a caller-owned buffer
handed down), so it lands with P4 — and only after it matches today's measured gains on the
tester laptop; where it does not, the cache stays until it does.  A3 now takes out the three
defects that do not depend on P4: the scan in every free, the pinning that hides a stray free,
and the main-thread-only parks.

## The prediction and the gate (owner, at approval)

**Prediction: A1 is FASTER than the caches, not only equal.**  The reused buffer lives in a
local the C compiler can keep in a register, where the caches load and store a static slot on
every call, test whether it is empty, and (the slice pool) scan the pool inside every free.  The
local works the same on a `par` worker, which today runs without the parks, and the compiler
sees the buffer's whole life, so it can optimise around it.  P4 measures each cache's static form
against the cache on the tester laptop (`--ship`) and records the result here: each one is
expected at or below the cache's time.

**The gate: the reuse points must be decided correctly.**  A hoisted or handed-down buffer that
is reused while a value in it is still read is a silent wrong answer, so each static form is
checked before its cache goes: the old and new binary on the corpus and the suite on both
backends with identical output, `LOFT_STRICT_STORES` and the leak gate clean, the store-records
checker CLEAN, and a cell per reuse shape (a loop pass, a call handing its buffer down, a
recursive call, a `par` worker) that is shown to FAIL on a build whose reuse point is moved one
statement too early (`make falsify`).
