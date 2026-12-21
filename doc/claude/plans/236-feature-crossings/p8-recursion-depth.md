<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# P8 — recursion depth

**Status: built on `tuxedo-loft2`, 2026-12-21.**  The analysis (2026-12-16, on `15f252548`):
28 cells on four configurations, 23 right everywhere, 4 that differ between a development
build and `--ship` exactly as documented, 1 note (P8-N1), no defect.  The second batch
(2026-12-21, group `n`, 49 cells) ran the analysis's "not run" list and the neighbours of what
it found: three defects (P8-D1 to D3) and a gap (P8-G1), all fixed; P8-N1 and the
stale claim corrected in the user docs and the warning's text.  Every cell is right on the
interpreter with the store checks on, `--native`, `--native --ship` and the static store
checker.  Loft in loft carries the same change (`4c3c27d39f`, the [port
map](../91-self-host/handoff-2026-12-21-p8-recursion-depth.md)): both self-hosted halves pass
the 23 cells it reaches and the three suite cells, which are in `loft-suite`
`rules/rewrites/R-TailSelf/`.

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
the docs and the warning's text, not a defect.  Corrected: LOFT_DATA.md and CAVEATS.md give both
`--ship` stops, and the warning says *"which a development build stops at 10 000 frames"*.

## The second batch: what the analysis did not run

| Group | Cells | What it crosses | Result |
|---|---:|---|---|
| results | `n01`–`n05`, `n25` | a record, a vector, a vector parameter handed back, a tuple of scalars, a tuple holding a text, a tuple holding a tuple | right; the last is warned, as the rule says |
| where it runs | `n06`–`n10`, `n13`–`n16` | a generator whose body jumps 100 000 deep or recurses 5 000 and 50 000 deep; a `par` worker that jumps or recurses 8 000 deep; `#width 32`; a library's function, generic and generic text instance | right; `n08` stops at the development build's limit and answers on `--ship`, as documented |
| `operator drop` | `n11`, `n12`, `n17`–`n24` | a hooked local (a struct, an enum, a member's cascade, a vector of hooked elements) released by the jump, in a void body, behind `return f(…)`, with a text, record and generic result | P8-D1, fixed |
| copies the frame holds | `n26`–`n49` | a value-struct parameter passed on, written, beside a hooked local, handed a fresh value, returned, generic, `V?`, swapped with another; a text parameter appended to on every round or some, in a void body, returned (as an `if` arm, behind `return`, beside an unwritten text, beside a hooked local); a tuple parameter | P8-D2, D3 and G1, fixed |

The overflow report of a deep halt is the same on both backends: it names the function and its
line, shows the chain, and says what to write instead (CAVEATS.md § Recursion depth).

## P8-D1 — a local with `operator drop` hid the tail call

The scope pass releases a local whose type has a drop hook with a guarded call to the hook (or
its cascade) after the result is written.  The tail finder read only frees, clears and closure
drops as releases, so it saw no tail call: the parser had admitted the frame and warned
nothing, the pass left the call, and 100 000 rounds stopped at 10 000 frames — a call left
SILENTLY, which `(R-TailSelf)` forbids.  The finder now also asks
`op_sets::is_release_statement`, the reading the C writer and the store records share
(`0f802a5d4c`); the hooks run once a round, in round order (`n11`: `3,2,1,0`).  The class —
a lowered shape that hides a tail call the parser admitted — is now an internal error: the
parser records what it admits (`Data::tail_self_admitted`) and the pass asserts it finds it
(`6ff97b1614`).  A census over 7 982 programs (the suite, the test scripts, the libraries,
`selfhost/`, the examples) found no other.

## P8-D2 and D3 — a parameter the frame holds a copy of

A value-struct parameter, and a text parameter the body writes, are the frame's own copies
(`__tp_<name>`, seeded at entry, the body's uses renamed to it).  A tail call hands the copy
on, which the finder did not read as the parameter itself, so the call stayed a call — for a
value struct even when the body never writes it (D2: the copy is dropped only where no call can
write a store, and a recursion counts as one) — and the warning gave a wrong reason (D3: *"can
only be passed through as itself"*, *"pass the parameter itself"*, of a call that did).  The
claim of the analysis that *"a parameter the body rebinds"* is stale was half right: `-=` on an
integer jumped, `+=` on a text did not.  Now a copy handed on as itself by every tail call is
seeded once before the loop, left as it is by the jump and released by the return
(`tail_frame::held_copy`, `opt::tail_self`).  A copy the jump cannot hand on is warned with its
own reason: a tuple's, which brings its own backings (`n35`), one handed to another parameter
(`n38`, a swap of copies: the jump makes no move of a copy).  `n39`–`n44` cross the
held copy with `return f(…)`, a value-struct `self` handed on by a method, a nullable record
result, a text written in a loop before the tail call, two value structs one of them written,
and a written text beside an unwritten one.

## P8-G1 — a written text parameter that is also the result

`fn f(n: integer, s: text) -> text { if n == 0 { return s; } s += "q"; f(n - 1, s) }` (`n33`)
stayed a call, warned.  The parser promotes the copy onto the hidden `&text` result buffer, and
the scope pass delivers the call's result in two steps at the top of the body (`__ret_N =
f(…); copy = __ret_N`, then the temporary's release), a shape the tail finder read only inside
a block.  Now `tail_frame::delivery` reads it there too (the first step is the delivery, the
call in value position), the jump leaves out the release of that temporary (on the jump's path
it holds nothing), and the `&text` copy is held.  `n45`–`n49` cross it with an `if` arm, `return
f(…)`, an unwritten text beside it, a write on some rounds only and a hooked local.

## Not run

`--html`; the catalogue claims of @F16, @F53 and @F88.
