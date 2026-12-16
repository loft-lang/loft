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

## The second batch: the list the first did not cross (2026-12-03)

Run on the same two builds.  **No new design question; one new defect (D17), and four
recorded classes reach further than their rows say.**

**The link matrix on three more start places** (`link_matrix_more.py starts`, 300 cells,
139 not ok, the interpreter and the C backend alike in every cell).  Not ok per 25 cells:

| start | link | param | fnvalue | lambda |
|---|---|---|---|---|
| `variant` — `wr.head`, an `L?` field of an enum variant held in a local | 18 refused, 1 runaway, 3 wrong | 1 wrong | 20 wrong | 20 wrong |
| `velemq` — `vs[0]`, an element of a `vector<L?>` | 18 refused, 1 runaway, 1 crash, 2 wrong | 1 wrong | 20 wrong | 20 wrong |
| `tuple` — `t.1.next`, a child field of a record that is a tuple member | 13 store faults | 0 | 0 | 0 |

The first two are `holder`'s row: a record stored in line, in two more places, so C18's
third shape has four homes and not two (a holder's field, a keyed element's field, a
variant's field, a `vector<L?>` element).  The third is `place`'s row (D6): the answer is
right and a store is then freed twice, after a re-point and a whole write.  A link to a
tuple member that is itself an `L?` is refused, with a message of its own.

**The matrix on a node with a second child** (`tree`, 600 cells) and **in a `#width 32`
file** (`w32`, 600 cells), on the interpreter and on the C backend: the same 171 cells as
the list, in all four runs.  On the two-child node every cell that is right keeps the
second child of each node the walk leaves and drops it with a node it removes.  The two
backends differ only in HOW four cells of one class fail — the whole write at depth 0
through a link to an in-line record (C18), `replace` and `unlink` from a holder's field and
from a keyed element's field:

| Run | `replace` | `unlink` |
|---|---|---|
| two-child node, interpreter | runs out of memory | a panic in the store |
| two-child node, C backend | runs out of memory | runs out of memory from the holder, a segmentation fault from the keyed element |
| 32-bit file, interpreter | the list unchanged (`1,2,3`) | a panic in the store |
| 32-bit file, C backend | a segmentation fault | a wrong list (`2,` for `2,3`) |

One defect with five faces, so a fix is checked on both backends and at both widths.

**By hand** (`uncrossed/`, 33 programs, three configurations and the store records):

| What | Probes | Result |
|---|---|---|
| `par`: a worker builds a tree from a root of its own through a `&` parameter, walks a local link, links elements of a vector and a hash | `p01`–`p03` | right on all three |
| a generator holding a `&` parameter across `yield` | `g01` | refused by rule, whatever place it is given, with the cure in the message; the store-back of D5 has no return to miss |
| an element link into an `index` collection | `i10a`–`i10n` | as the hash answers, cell for cell, with two differences: growth under a link is refused for an index where the hash admits it (`i10c`, `i10h`), and D11 reaches it (`i10j`: reachable by neither key) |
| a variant's child, walked by a local link and written whole | `v01a`–`v01d` | from a ROOT variable the write lands on the variable — D1, with no refusal where the struct twin has one (`v01b`: `0` for `--0`, silent); from a holder's field it is refused with a message that names the link as its own holder (`v01a`), where the `&` parameter runs (`c04b`, `v01d`) — G3's neighbour; a field write at the end of the walk is right (`v01c`) |
| a recursive enum as a list: append and remove through a `&` parameter | `v02a`–`v02f`, `v03` | right, but for the list that starts empty in a root variable: D17 |
| a whole write through a `&` enum parameter | `e01`–`e06` | D17 |
| the element-link and `uncrossed` series as `#width 32` files (interpreter) | 107 programs | each verdict as in the 64-bit file, but for two timing probes the 32-bit file refuses: a value that may be absent, stored into a non-null integer, is a warning at 64 bits and an error at 32 (`v[i].n = v[i].n + r` with an index not proved in range) — outside this family, for the presence pass |
| the hand probes on `main`, its three configurations | 253 programs | 172 right on all three, 73 not right and alike on all three, 8 differing in HOW: `alias/q12` is D9's answer disagreement, and seven are one recorded defect each, a panic on the interpreter and a wrong answer or a fault on the C backend (`q14`, `k28`, `a12`, `r01`, `r02`, `f7`, `s7`); no class the first batch did not have |

## The third batch: a library, a browser, and what `par` workers share (2026-12-03)

The three lines the second batch left.  **No new design question; two new defects (D18,
D19), neither in the link itself, and one more reach of C18.**

**The matrix through a library** (`link_matrix_cfg.py lib`): every type, `show`, `mk`, the
walker and the place return are `pub` items of a library file, the program imports them
with `use mlib::*`; a link walker and a lambda stay in the program.  The same cells as in
one file — 171 of 600, and 139 of 300 on the three start places of the second batch.
Eight cells change HOW they fail: a literal written whole through a link at depth 0 into
an in-line slot (`insert`, `replace` from a holder's field, a keyed element's field, a
variant's field and a `vector<L?>` element) is refused with D18's message where the
one-file form runs out of memory, crashes or answers wrong; the `fill` and `fill2` cells
of the same four starts, refused in one file for another reason, give D18's message too.
The interpreter and the C backend are alike in every cell, of both matrices.

**The matrix in a browser** (`link_matrix_cfg.py html`: each cell built with `--html` and
its page loaded in headless Chromium by `html_run.js`): the same 171 of 600 cells, each
failing as on the interpreter — 61 refused, 91 wrong answers, 19 that stop.  The three
start places of the second batch: the same 139 of 300, one cell changing how it fails (`velemq.link.0.replace`, a
crash on the interpreter and a wrong answer in the browser).

**A link under `par` into what the workers share** (`uncrossed/p04`–`p28`, 25 programs,
three configurations and the store records): the loop element and the context arguments
are the parent's, read-only by rule.  Eighteen are right — every read through a link, every
refusal of a write in the worker's body, a copy written.  Seven are D19.  In a browser
and as `#width 32` files each of the 25 answers the same; in the browser the seven run and
write the parent's data, as on the C backend.

**C18 through a place return** (`uncrossed/r01`–`r03`): a link bound to a place return
that names an IN-LINE `L?` field, then stepped, is not refused where the direct link
(`cur = &h.head; cur = &cur.next`) is: a store freed twice from a local holder, a corrupt
reference from a parameter, on all three configurations; the store records report both.
Without the step it reads right.  It is C18's refusal missed on one more road, and D6's
neighbour (there the field is a child and the fault needs a whole write).  The same in a
browser and at 32 bits.
