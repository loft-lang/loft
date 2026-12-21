<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->
# @PLN236 — history

The record behind [README.md](README.md): re-runs and states the README no longer holds.

## The pass order as it stood on 2026-12-09

P4's
and P5's rulings are built on `tuxedo-loft2` and reach `main` with its merge, so the next pass may start — P15, ahead of P6; P17 ran ahead of the rule at the owner's word on 2026-12-08 (owner, 2026-12-07; [the order](p14-older-families.md#the-six-passes), [what waits](p5-user-operators.md#what-waits-on-the-build)).

**Re-run on main `87befa600` (#2862), 2026-12-09:** the 1,632 plan cells on the interpreter,
the old build against the new, change in 8: the three `cost/t01`, `t02`, `t06` no longer time
out, four of P17-D7's cells answer (`generic/t05`, `t06`, `t08`, `t11`), `t09` moves from a
segfault to a panic.  Nothing else moves: the P5-R1 cells (`value/v01`–`v05`, `everywhere/e02`,
`e03`, `e09`, `design/a02`) answer as before, and P17's capture matrix reads 119 of 171 as
ruled on both builds, although #2862's message names P5-R1 and P17-R1.  So P3 (C13–C15), P5
(P5-R1, R2, R3, C25, C26) and P17 still have rulings unbuilt, and P15 still waits.  Not
re-run: `--native` beyond the changed cells and P17-D7's.
