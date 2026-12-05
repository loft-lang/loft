<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 D3 — who owns what a generator holds

**Approved by the owner (2026-12-04): A1, the static owner.**

Cause R5 ([inventory.md](inventory.md)).  A generator's body runs after its call returns, so
its frame holds the caller's heap arguments (`(G-Arg-Share)`, `(G-Arg-Rebind)`) and the
iterator handles it is given (`(G-Hold)`) for as long as it lives.  Today both are COUNTS: every
generator call registers a hold on each heap argument (`hold_for_frame`, M9), a frame with
several holders is freed by the last (`OpCoroutineRetain`, M10), and a store whose caller let go
waits, orphaned, for the frame.  The rules state the count as the meaning: "released when both
the frame and the caller's scope are done with it", "the frame is released with the last".
Every generator call with a heap argument pays it, the simplest included.

## The programs

Measured today on both backends ([probes/d3/](probes/d3/)); the candidates' columns are
hand-computed from their rules.

| Program | Shape | Today | A1 static owner | A2 frame always owns (move) | A3 frame copies its arguments | A4 borrow only, refuse the rest |
|---|---|---|---|---|---|---|
| g1 | `for x in gen(v)` over a local, same scope | 6 | 6 — the frame borrows, released before `v`; nothing counted | 6, but `v` is unusable after the loop | 6, a copy of `v` per call | 6 |
| g6 | the caller appends to `v` after the call | 8 (seen) | 8 | **refused** (`v` moved) | **3** (not seen) | 8 |
| g2 | the caller rebinds `v` while the iterator lives | 6 1 | 6 1 — the old value waits in the caller until the iterator ends | 6 1 | 6 1 | **refused** |
| g3 | an iterator over a local, returned in a struct | 33 | 33 — the local moves into the frame where it escapes | 33 | 33 | **refused** |
| g4 | one handle, two holders in one scope (`w = wrap(h)`, both advanced) | 1 20 3 40 | 1 20 3 40 — `w` released before `h` | **refused** (`h` moved) | **1 10 2 20** (a forked frame) | 1 20 3 40 |
| g5 | a callee stores its handle parameter in an outer struct; the inner local is still advanced | a1 b2 | a1 b2 — the outer holder owns, the local is a view | **refused** | **a1 b1** | **refused** |

## The candidates

- **A0, today** — right answers, by counting holders at run time on every generator call with a
  heap argument and every handle handed on.
- **A1, the static owner** (proposed) — the plan's rule (§ The plain path, D1, D2) applied to
  frames: among the holders of a store or a frame, the one the compiler can prove lives longest
  owns it, and the others borrow.  Confined (g1, g4, g6): released in scope order, nothing
  counted.  A holder that escapes (g3) takes what it borrows by move at the escape.  A rebind
  while borrowed (g2) keeps the old value in the caller until the borrower ends.  A handle
  stored in a longer-lived holder (g5) is owned there; the local becomes a view.  Only holders
  whose ends are known per run fall to D1's values rule — for a handle, a copy of the frame.
- **A2, the frame always owns its arguments** — static, but the caller loses its own value at
  every call: g6, g4 and g5 are refused, and g1's `v` is gone after the loop.
- **A3, the frame copies its arguments** — static, but it costs a copy of every heap argument on
  every call (the simple case pays most), hides the caller's later writes (g6) and forks
  handles (g4, g5).
- **A4, borrow only, refuse what would outlive** — static and free, but refuses returning an
  iterator over a local (g3) and the other escapes: against Goal F.

**A1** keeps every measured answer, removes the counts from the simple case, and refuses
nothing.  What it needs: the escape classification of P1c applied to iterator handles and
generator frames, and a callee summary saying a callee stores a handle parameter in another
holder (g5), the sibling of `(L-Escape)`'s "callee keeps its parameter".

What is not measured: how often holders with per-run ends occur — P0's census counts them.  It
does not carry over to closure copies: a closure copy is a value (D1, uniform), so two copies
own their states whatever the order of their ends; "the longest owns, the others borrow" is the
rule for a generator HANDLE, which `(G-Hold)` defines as a handle to one frame.
