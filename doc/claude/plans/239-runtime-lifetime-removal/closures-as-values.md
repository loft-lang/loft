<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 D1 — closure values are values

**Approved by the owner (2026-12-04): uniform values.**  A copy of a closure owns the state its
record owns, for every closure — the answer never depends on whether the compiler can order its
holders' ends.  Sharing is spelled `&`.  The compiler skips a copy wherever that is safe and no
program could tell (a closure that is only called is never copied; a copy whose source is dead
after it is a move), and P5 proves the simple cases untouched with an empty emission diff over
every function whose closures are all confined or single-holder.

Cause R4 ([inventory.md](inventory.md)): a closure record, the names that hold it, and the
stores it captured are shared between holders whose lifetimes are known only per run, so
today a count (M1), identity and liveness tests (M2-A, M4, M5) and the take-over (M6) pick
the release.  No static placement exists while that sharing is the meaning: a holder that
outlives the shared state's owner on SOME runs is a per-run fact (`(L-CapKeep)` says so in
its own text).  Lifetime extension does not cure it either: deferring a displaced store to the
end of every holder that might share it grows memory without bound when the displacement is
in a loop.  So the cure is a change of meaning, and it is the owner's call.

## The rule proposed

The ownership model records already follow, applied to closure values (P2-R1, @C181: *a bind
copies; the compiler removes the copy where it cannot be observed; `&` is the link*):

- **V1 — one owner.**  Every store has exactly one owning name at every program point, decided
  by the compiler.  A transfer is a MOVE that leaves its source null; a release frees what the
  owning name holds.  The test of a name for null before its own release is the value's
  presence, not bookkeeping.
- **V2 — a copy owns its state.**  A closure bound to another name, copied out of a field, or
  stored in a vector or tuple is a COPY of the value: it copies the stores the record owns and
  borrows what it borrows.  Where the source is dead after the bind, the copy is a move.
- **V3 — sharing is with a living frame.**  A closure borrows a captured variable of a frame
  that statically outlives it.  Where it escapes that frame (a return, an outer local, a
  field, an element, a link), it takes the variable: by move at the variable's last use, by
  copy otherwise.  A factory's captured PARAMETER is the same with the argument's owner in the
  caller.
- **`&` is the link.**  Shared mutable closure state is spelled with `&`, as it is for records.

The formal text this changes: `(L-CapKeep)` (the per-run last name), `(L-CapRebind)`,
`(L-CapHeap)`'s sharing past an escape, `(L-CapOwn)`'s take-over clause and @C180.

## What it answers, against today

Every cell is hand-computed; "today" is what the guard cells assert or the probes printed.

| Case (cell) | Shape | Today | V-model | Same? |
|---|---|---|---|---|
| C180 c1, B10 e1 | `g = mk(o.h)` / `mk(vs[0])` kept by `f = g` in a loop, owner not written after | r102, each hook once | escape at `f = g` moves the member (o's last use) | yes |
| C180 c8, element e6 | kept, then `o.h.n = 5` / `vs[0].n = 5` in the same pass | r105 (the write is seen) | owner written after the escape → copy at the escape → r102 | **no** |
| B15 / B17 / B18 | `f = mk(o); g = mk2(o)`, both kept past `o` | 7702; B17/B18 use after free | first escape copies (o used after), second moves | value yes; B17/B18 become sound |
| 2273 d3 | `g = h.f; h.f = other; g() g() h.f()` | 4 5 7 | copy elided to a move (h.f not read before overwrite) | yes |
| p5 q2 `d4` | `g = h.f; if c { h.f = other }; g() h.f()` | `4 7` / `4 5` (shared) | moved in the arm that overwrites; on the other path a copy that owns its vector | `c` true yes; **no** on `c` false: 4 4 |
| 2273 n1 | two copies of a factory closure with its own vector | 4 5 6 (shared) | each copy owns its vector | **no**: 4 4 5 |
| 2273 n2 | a copy per loop pass | 4,5,6, 7 | each pass's copy independent | **no**: 4,4,4, 4 |
| 2273 n4 | `g = get(h)`, then `h.f()` | 4 5 7 | independent | **no**: 4 4 6 |
| 2273 n7 | `g = h.f; k = g; g = get(h)` | 4 5 | `k = g` is a move, `get(h)` a copy | **no**: 4 4 |
| 2273 n3, c5, c6, f1–f5 | host ends or field overwritten, copy kept | as asserted | move or copy, same values | yes |
| 2273 k1–k4, 2286 `twice` | a copy over a variable the LIVING frame writes and reads | shared | borrow from the living frame | yes |
| attic 85 `t5_fire` | `c = k.cb` in a callee over the caller's variable | shared | borrow | yes |
| s2 vector element, s3 tuple member | a copy kept in a `vector<fn>` / returned tuple | corrupt / use after free (shipped) | the copy owns its state | sound |
| s7 generator, x1 callee replacement | holder the releasing frame cannot see | right only by the count / leaks | the copy owns its state | sound |
| loft#2928 (`probes` in the issue) | `pick = fwd; g = fn(q) { pick(q) * 2 }; pick = fwd2` | 12 41 6, then a double free (both backends); `fwd = mk(5)` rebound too reads a released closure | `pick = fwd` copies (fwd read after), so no two names hold one record; `pick = fwd2` while `g` holds the old value: P5 hand-computes it | sound; value open |
| loft#2929 | `a = if c { fwd } else { inner }; g = fn(q) { a(q) * 2 }; g2 = fn(q) { fwd(q) * 3 }` | 12 18 6: a record that stays borrows, one that leaves owns (`@FR-L-CapOne`, `borrow_branch_shared`), decided by the compiler.  Open: one name or one call that stands for a closure the frame owns and one it does not (D-clo-54) | each arm's bind is a copy `a` owns, so `g` and `g2` never adopt one store | yes, and sound |

Two kinds of program change their answer, both rare (the share-count census found 4 of 3,736
corpus programs that copy a closure owning state, and only the 2273 cell among them asserts a
divergent value):

1. **A write after the keep.**  A closure kept past its argument's owner no longer sees a
   write to that owner made after the keep (C180 c8, element e6: `r102` where `r105` today).
   With `&` the sharing stays.
2. **Copies of a closure with its own state diverge**, as copies of a record do (2273 n1, n2,
   n4, n7), and so does a copy whose source is replaced on some paths only, on the paths
   where the source lives (`probes/p5/q2-…` `d4(false)`).  With `&` they share.

Everything else keeps its answer, and the defects the run-time mechanisms leave (s2, s3, x1,
s7) become sound by construction.

## Open: hooks that run later than `(H-Drop)` says

The closures of a loop pass are released among themselves in reverse declaration order
(loft#3152).  Two places still differ from `(H-Drop)`, because a copied closure is released apart
from the frame's other locals.  V2 ends both: each name then owns its value and is released where
it was declared.

- **A plain local declared before a copied closure is released ahead of it**, in a loop and in a
  function: `p = D { n: 1 }; a = mk(2); b = a;` runs `D1 D2`, and the rule says `D2 D1`.  The
  release of `b` stands after the frame's own, which asks whether the record is still live
  (`closure_keep_pass_end`).
- **A pass left by `continue` or `break` does not release a copied closure.**  Its hooks run where
  the next pass binds the names again, or at the function's end.

## Alternatives considered

Six programs decide between the candidates; each is a row the 2273, 2747 or @PLN239 probe cells
already hold.  **today** is measured; **A1**'s answers are hand-computed from V1–V3; the others
are reasoned from their rule (marked where measured).

| Program | Today (run-time deciders) | A1 values (proposed) | A2 extend to the latest end | A3 borrow only, refuse the rest | A5 copy every capture |
|---|---|---|---|---|---|
| k1: a frame's counter captured, the closure copied, the frame reads the counter | 1 2 2 | 1 2 2 (borrows the living frame) | 1 2 2 | 1 2 2 | **1 1 1** — the frame's counter is never updated (measured: the reverted 2273 attempt) |
| n1: two copies of a factory closure that owns its vector | 4 5 6 | **4 4 5** (each copy owns a copy; `&` shares) | 4 5 6 | **refused** (two owners) | 4 4 5 |
| c8: a closure kept past its argument's owner, the owner written after the keep | r105 | **r102** (copy at the escape; `&` keeps r105) | r105 | **refused** (cannot move, cannot outlive) | r102 |
| B17: two closures over one owner, the second returned | use after free | 7001, sound | **unsound**: a returned holder has no end inside the frame | **refused** | 7001 |
| loop keep: `g = mk(o); if i == 1 { f = g }` | r102, a per-run test at each release | r102, a move at `f = g` | r102, but every pass's `o` lives to `f`'s end: **memory grows with the loop** | r102 | r102 |
| s2: a closure copy kept in a `vector<fn>` | corrupt (shipped) | sound | **unsound**: an element has no static end | **refused** | sound |

- **A0, today** — answers right only where a count, identity test or take-over runs on each
  release, and still corrupts s2, leaks x1, and faults B17.  Breaks the rule.
- **A2, extend the shared state to the latest end any holder can reach** — keeps today's
  answers in the frame, but has no end to extend to once a holder leaves the frame (B17, s2),
  and inside a loop it holds every pass's state until the outer holder ends.
- **A3, borrow-only closures with refusals** (Rust without `Rc`) — sound, no run-time cost, but
  refuses programs A1 implements soundly: against Goal F (the program is presumed right;
  refuse only what cannot be implemented soundly).
- **A5, copy every capture at the copy** — tried and reverted (DESIGN_PROTOCOL-history.md,
  loft#2273): it breaks the most common closure shape, a frame variable the closure updates.
- **Drop flags** (a per-path boolean on the stack, as Rust uses) — cover the loop keep, but n1,
  B17 and s2 still need shared state with a last holder: a count after all.  Breaks the rule.

**A1** is the only candidate with no run-time decider that refuses nothing and keeps the common
shape (k1) unchanged.  It changes the answer exactly where two holders with independent
lifetimes share state, which is where P2-R1 already chose copy semantics for records.  Its
cost — a copy at an escape whose source is used after it — is measured by P0's census before
P5 builds.
