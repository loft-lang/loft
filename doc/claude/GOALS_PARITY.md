<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — cross-platform and cross-backend parity

This document answers *what "identical everywhere" means for loft and how it is checked*:
Goal D across operating systems, processor widths and backends, and why the two backends
are the one re-derivation loft keeps on purpose, guarded by a differential sweep.  It is
the full text behind Goal D in [GOALS.md § The goals](GOALS.md#the-goals).

---

## Goal D — Cross-platform + cross-backend parity

**Definition.** loft behaves identically on **ubuntu / macOS-ARM / windows**, on
**64-bit and 32-bit processors**, and across its backends: the **interpreter**, the
**C backend** (`--native`, the compiled standard — every CI test's `--native` runs
it) and **wasm** (`--native-wasm`, `--html`, built through the same C). No result
depends on the platform, the width or the backend. macOS-ARM matters most here: it requires aligned memory reads, so an
unaligned read is a real fault there. A `#width 32` program answers the same on
every backend and every processor ([WIDTH32.md](WIDTH32.md), formal/types.md § The
32-bit regime). The backends are separate implementations of the same language.

**Check.**
- The 3-OS CI matrix (`ci.yml`) is green on `main`.
- A differential run executes one shared set of programs on interpret / native /
  wasm and checks for **identical output and diagnostics** — zero differences.
  Per-backend green is *not* enough; the backends must agree on the same input.
- The 32-bit C sweeps (`scripts/c_sweep.py --m32`, `--riscv32`) agree with the
  interpreter: run by hand until they become nightly jobs
  ([@PLN204](https://github.com/loft-lang/plans/issues/204) S8).

## The two backends — the re-derivation the arc must stop at step 3

The biggest re-derivation in the whole project (the pattern [GOALS_METHOD.md § Don't
tolerate re-derivation
patterns](GOALS_METHOD.md#dont-tolerate-re-derivation-patterns--engineer-the-class-away)
engineers away) is the **interpreter vs the native
backend**: two implementations that each derive "what this program means" from the same
IR. Its silent-failure symptom is exactly Goal D
backend divergence — interp says one thing, `--native` another, no error. The pattern is
*fractal*: #272 was a tiny re-derivation **inside** native (collect vs emit, pre-eval
identity from a counter) that surfaced as a full parity break (`inline=true` vs `false`).
The small disagreement *was* the large one — fixing the sub-derivation restored parity.

The **native-library work** (`@PLN11` "Data as a store" + store-backed IR; the @C71
shared-store dispatch in [NATIVE.md § N9](NATIVE.md#n9--native-library-shared-store-dispatch-c71))
is this same arc applied to the substrate, not a one-off fix:

- **Reify** — data and the IR *become a store*, one substrate both backends index into,
  instead of each holding its own representation.
- **Cut over** — a native library and its interpreted caller share **one** store, not two
  copies kept in sync. The N9 open item *"binary schema, no source re-parse"* is the same
  move: re-parsing source to recover a library's types is a second derivation of the
  schema; the binary schema is the reified single truth both sides read.

But here the arc **cannot reach step 4 at the top level**: the two backends are
deliberately separate implementations (the interpreter for instant startup/debug, the
C backend for `--native`, `--native-wasm`/`--html`, Android, and ESP32 — Goal D, `@C170`), so
"make native read the interpreter's execution" is impossible *by design*. This is exactly
the case the arc's fallback covers — *when you cannot delete the second derivation, make
its violation loud.* That is what the **differential backend sweep** is (Goal D's Check:
"identical output and diagnostics — zero differences"): the standing detector for the one
re-derivation we are forced to keep. So the native-library work and this principle are one
effort from two directions — **every piece of shared state reified into one truth (one
store, one schema, one IR, one node-identity) is one fewer place the backends can silently
disagree**, shrinking the irreducible remainder down to just the execution strategy, small
enough that the differential sweep can actually guard it.

## See also

- [plans/53-program-level-fuzzing/](plans/53-program-level-fuzzing/README.md) —
  program-level fuzzing feeds the cross-backend differential.
- [C_BACKEND.md](C_BACKEND.md) — the C backend and `c_sweep.py`.
