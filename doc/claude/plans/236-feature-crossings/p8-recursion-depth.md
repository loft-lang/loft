<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# P8 — recursion depth

**Status: analysis, 2026-12-16, on `tuxedo-loft2` at `15f252548` (a release build in a cloud
session, with that tree's `default/`).  28 cells on four configurations: 23 right everywhere,
4 that differ between a development build and `--ship` exactly as documented, 1 note (P8-N1).
No defect.  Nothing in loft was changed.**

The pass is defined in [README.md § The families](README.md#the-families-in-risk-order): a tail
self-call runs to any depth; one that cannot be a jump stays a call and says so; `--ship`
recurses to the machine's stack, a development build keeps its limit.  Rules: `(F-Rec)`,
`(R-TailSelf)`.  Cells: [probes/p8-recursion-depth/](probes/p8-recursion-depth/), run with
`LOFT=<binary> probes/p3-field-links/run_probes.sh probes/p8-recursion-depth`.  Every `EXPECT`
was worked out before the run.

| Group | Cells | What it crosses | Result |
|---|---:|---|---|
| `d` — depth | 7 | a jump as an `if` arm's value, a `return`'s value, a void body's last statement, 100 000 deep; a self-call as an operand, bound before it is returned, and two functions calling each other, inside and past the limit | 4 right; `d05`, `d06`, `d07` stop at 10 000 frames on the interpreter and `--native` and answer on `--ship`, as documented |
| `j` — the jump and its neighbours | 16 | two parameters swapped; an argument reading a parameter another replaces; a 100 000-node list walked by `l.next` (P2) and by a pattern capture (P7); a local in a store released each round; a default left out; named arguments out of order; a method on `self`; a `&` parameter; a tail call inside a `for`; `?? return f(…)` (P6); a generic; `-=` on a parameter; a reading and a writing closure (P17); a parameter proven present and rebound absent | 16 right |
| `c` — what stays a call | 5 | a fresh text, a local vector, two texts swapped, a body holding a closure; shallow and deep | 3 right; `c02` as documented; `c05` is P8-N1 |

## What holds

The jump is a call in everything a program can see.  Its arguments are read before any
parameter is rebound (`j01`: an odd count of swaps answers `21`; `j02`: `fib(50)`).  A default
left out at the tail call is rebound to the default, not kept from the round before (`j06`).
Named arguments bind by name (`j07`).  A local held in a store is released each round after the
arguments have read it: 100 000 rounds of a 100-element vector end with the store checks clean
(`j05`).  A `&` parameter and a method's `self` pass through as themselves (`j08`, `j09`).

The recursive types hold at depth: a list of 100 000 nodes is built by prepending, walked by a
jump on `l.next` (`j03`) and, as an enum, by a jump whose argument is a pattern capture
(`j04`), and released at the end, on every configuration.

A parameter proven present and then rebound to an absent value by the jump is tested again by
the next round's guard (`j16`): no proof crosses the jump.  The class of P13-D1, P6-E1 and
P7-D4 — a write that reaches a place by another name — has no route here: a link is not made
of a parameter (VP-R7), and a `&` parameter is handed on only as itself.

What cannot be a jump is warned once, with its reason, and stays a call: an argument that
makes a fresh text (`c01`), one that names a local (`c03`), two text parameters handed to each
other (`c04`), a body that holds a closure (`j14`, `j15`).  Each answers at a depth inside the
limit.

## P8-N1 — how deep `--ship` goes depends on what a frame owns

| A frame that | `--ship` reaches | Then |
|---|---|---|
| owns no store (`1 + up(n - 1)`) | 2 000 000 frames and more | at 20 000 000: *"the program crashed: a segmentation fault … A compiled program ends this way when a recursion goes deeper than its stack holds"*, and the line that names the interpreter's limit |
| owns a store (a closure built each round, `c05`) | 60 000 frames | at 100 000: *"store table exhausted: 65535 stores live at once"*, then *"the program crashed: an abort"* |

Both stops are diagnosed, and the second limit is written in LIFETIME.md.  The user-facing
texts name neither: LOFT_DATA.md and `warning[tail-call-not-jumped]` both say an ordinary call
*"stops at 10 000 frames"*, which is the development build's limit only.  On `--ship` a
recursion whose frames own a store stops at 65 535 of them, long before the stack.  A note for
the docs and the warning's text, not a defect.

## A claim that has gone stale

LOFT_DATA.md lists *"a parameter the body rebinds"* among what keeps a tail call from being a
jump.  A parameter is no longer the target of `=` (VP-R1), and one written by `-=` jumps
(`j13`: 100 000 deep, no warning).  The clause describes a program that no longer compiles;
it belongs with [p13-cannot-claims.md](p13-cannot-claims.md)'s stale list.

## Not run

`#width 32`, `--html`, through a library; a generator or a `par` worker that recurses; a
tail call whose result is a record, a vector or a tuple (the result kinds `(R-TailSelf)`
names beyond a scalar and a text); `operator drop` on a local released by the jump; the
catalogue claims of @F16, @F53 and @F88; the stack-trace text of a deep halt.
