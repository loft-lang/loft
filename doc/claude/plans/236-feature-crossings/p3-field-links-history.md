<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# P3 field links — history

The record behind [p3-field-links.md](p3-field-links.md): what an earlier probe run left open,
and how each class closed.

## Open, by class, as of the run of 2026-12-05 — (probe run 2026-12-05, 71 of 358 not ok)

`LOFT=target/release/loft CFGS=interp probes/p3-field-links/run_probes.sh <dir>` over each
probe directory; the link matrices are clean (`link_matrix.py` 600, `link_matrix_headnode.py`
300, `link_matrix_more.py starts` 300 and `tree` 600, none failing).  Each class is closed
by a compile-time rule or a compile-time refusal, never a run-time test.  An expectation is
re-read against P3-R1, P3-R2, C13, C14, C18 and @C181 before it counts as a defect.

| class | what | probes |
|---|---|---|
| ~~K5~~ | a record stored in line handed to `&` (C18 steps 4 and 6; P3-D2) — **closed 2026-12-05** (@C185): a whole write through `&R`, `&R?`, `&E`, `&E?` writes into the place, an empty nullable place is given a record first, nothing is stored back, a template's `&T` decides it per instance; P3-D9's write through a `&` scalar is seen by the value-record and hoist passes.  `q06` `q07` `q08` `q12` `q16` `r1` `r2` `x1` `x5` run; `q22` `q23` are refused as P3-R1 says; `q14` (a local a closure captures, given a new record through `&L?`) is refused by `(L-CapHeap)`: which record the capture shares after the call is a run-time fact; `x7`, `c2a` `c2c` `s6` are refused until K6.  Step 6's tagged-slot shape for a linked variable is not built: what it would let run (P3-G1) stays a refusal | `alias/q14` |
| K6 | a link to an element follows its element (P3-R2).  **An append in the link's frame built (@C191, P3-D38):** `c1a` `c8a` `s9` run (an index written after the bind is read from a copy taken at the bind).  **An add by literal key in the link's frame built (@C191, 2026-12-07):** `c10c` runs.  **A callee's growth built (@C193, C13 step 2, 2026-12-07):** `c2a` `c2c` `c2d` `c2e` `c2g` `c2h` `c11c` `s5` `s7` `x7` `alias/q22` `q24` and `f1` `f5` `f6` run — the call names the callee's *by index* form (@PLN239 P4 step 3), and a link open across a call that only appends is bound again after it.  Still refused: `c10h` (a key computed at run time) and `s6` (the callee rebinds its container), both owner calls.  **Keyed links built (@C186, P3-D30–D32):** `c10j` `c10o` `i10j` run; **a growth's reach built (@C189, P3-D35):** `c11a` and `follow/n1` run — the outer vector's growth leaves the inner one's record; `c11c` grows the inner vector too and stays K6's; `c7a` is not K6 — a plain bind copies `(B-Copy)`, its answer is `two:2` with `lost-write`; `step/s6` is C16's.  **Function values built (@C187, P3-D13):** `f2`–`f4` are refused as their calls by name are | `element-link/c10h` `s6`; `follow/u3` (P3-D39) |
| ~~K7~~ | an ancestor of a live link written null (P3-D14, P3-D16) — **closed 2026-12-05**: @C184 for the call, the whole write as a use, a link at any depth, the null of an owning local | `element-link/f7`–`f10`; `nested/a04` `a07` `a09`–`a13` `r01` `r02`; `soundness/r08*` `r09` |
| ~~tag leak~~ | **closed 2026-12-07**: `c01` runs; `c02` ran but warned on `cur += …` under `cur != null` — a compound assignment read its place with the declared `τ?` where the guard proved `τ` (any nullable record local, not only a link); now read as the guard proved (`(N-Guard)`, `compound/`) | `c01`, `c02`; `compound/` |
| ~~par read~~ | **closed** (re-measured 2026-12-07): `p07` runs on both backends | `uncrossed/p07` |
| ~~enum root~~ | **closed 2026-12-07**: a struct-enum local whose link steps into a variant's child lives in a head node (@C183), and `c is Neg` proves `c` present (`(N-Guard)`), so `&c.e` binds — `v01b` runs; a holder's dense field stored in line, then a child, is refused naming the cure (`v01a`; declared `Expr?` it runs, `enumroot/e15`) | `uncrossed/v01a` `v01b`; `enumroot/` |
| ~~the rest~~ | **closed**: the unlink slip is C16 (built, @C192), the walk-or-write lint on a list with it, and a library's types run (re-measured 2026-12-07).  A reorder through a function value in a walk is refused at compile time where the value holds one function (P3-D34, `follow/w9` runs) | `step/s1` `s2` `s5` `s6`; `lint/w2` `w3`; `library/use_lib` |

Found on the way (K7): a link below a SIBLING of the written field is refused too
(`b = &t.left.left; t.left.right = null`), at depth two as before and now at every depth — the
place of a link through child records is its root and a summed offset, which cannot tell two
subtrees of one child apart.  A refusal the rules do not give, in the safe direction; the
control `B-OutOfLine/a-link-below-a-sibling-of-a-written-field-runs` keeps the root's own
siblings apart.

Beside the table: a refused generic `&` of an open recursive field (`c = &s.head` in a
generic function) is followed by four more errors about `c` (P3-D8).  A linked local that is
returned runs (`cur = &l; cur = &cur.next; cur.v = 9; l`), and the tuple rows P3-D25, P3-D27
and P3-D28 are fixed (README.md § P3 defects), re-measured 2026-12-07.

