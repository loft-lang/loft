<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# P6 — presence and narrowing: the extra crossings

**Status: analysis, 2026-12-16, on `tuxedo-loft2` at `15f252548` (a release build in a cloud
session, with that tree's `default/`).  28 cells on four configurations; 19 right.  The nine
that are not are one defect, silent: a proof outlives a write that reaches its name by ANOTHER
name (P6-E1).  One question of a message (P6-E2) and one sentence of a rule (P6-E3).  Nothing
in loft was changed.**  **P6-E1, P6-E2 and P6-E3 are fixed.**

The pass itself is `p6-presence-narrowing.md` on `tuxedo-loft2` (95 cells, eight defects
fixed in `83050f4d12`).  This file crosses what that batch left: the routes a write can take
to a proven name, narrowing against the value-or-place rule
([value-or-place.md](value-or-place.md)), and two of its three "not crossed" lines (a
generator, a `par` worker).  It was written on `laptop-superinstructions`; the cells are in
[probes/p6-extra/](probes/p6-extra/).

## What ran

`LOFT=<binary> probes/p6-presence-narrowing/run_p6.sh probes/p6-extra/<group>` (the runner is
`tuxedo-loft2`'s): the interpreter with the store checks on, `--native`, `--native --ship`, the
static store checker, and the count of narrowing warnings against each cell's `WARNS`.  Every
`EXPECT` and `WARNS` was written before the run, from `(N-Guard)`.

| Group | Cells | What it crosses | Result |
|---|---:|---|---|
| `route/` | 14 | a write that reaches the proven name by another name: a link bound before or after the guard, a link written in a loop, a link handed to a callee, a guard on the link with the write by the name, two `&` parameters handed one variable; a `text?`, a record, a divisor; four controls | 5 right; 9 are P6-E1 |
| `vp/` | 9 | `x = x ?? 0` and `if x == null { x = 0; }` on a parameter (VP-R1), each cure the refusal names, the guard form, an assignment that proves a `&τ?`, a loop variable guarded and its element written | 9 right as written; P6-E2 is what two of them show |
| `later/` | 5 | a generator's parameter proven across a `yield`, a generator with a `&` parameter, a proven name as a `par` context argument, the `par` body writing it | 5 right; P6-E3 |

The answers are the same on the three run configurations, and the store checker is silent on
all 28.  The values never move: in the nine cells a null (or a zero) flows on as itself, and
only the warning is missing.

## P6-E1 — a proof outlives a write through another name

`(N-Guard)`: the proof ends *"at any write to the name"*.  `p6-presence-narrowing.md` found
five ways a write was missed and fixed them; each is a write the compiler can see under the
NAME the proof was made for.  A link is a second name for the same place, and a write through
it ends nothing.

| Cell | The program, after `x = get(true)` | Rule | Answers |
|---|---|---|---|
| `e00` | `if x == null { return; } x = null; f(x)` | warns | warns — the control |
| `e02` | `if x == null { return; } l = &x; l = null; f(x)` | warns | **no warning**, `f` is handed null |
| `e03` | `l = &x; if x == null { return; } l = null; f(x)` | warns | **no warning** |
| `e04` | the same, the write through `l` at the end of a loop body that reads `x` | warns | **no warning** |
| `e05` | `l = &x; …; clear(l); f(x)`, `clear` writing null through its `&` parameter | warns | **no warning** |
| `e06` | `l = &x; if l == null { return; } x = null; f(l)` — the guard on the link | warns | **no warning** |
| `e08` | `two(x, x)`: a guard on `a: &integer?`, a write through `b: &integer?` | warns | **no warning** |
| `e10` | `e03` with a `text?` | warns | **no warning** |
| `e11` | `e03` with a record `R?`: a function typed `R` is handed null and answers `r == null` as `true` | warns | **no warning** |
| `e12` | `d = 2; l = &d; if d == 0 { return; } l = 0; q: integer = 10 / d` — the divisor fact | warns | **no warning** |
| `e13` | the same with `d = 0` written directly | warns | warns — the control |

`e01` and `e07` (a guard, no write) give no warning, as they should; `e09` (a field, never
proven) warns with or without the link.

**What it is.**  A program whose types say non-null holds null, and nothing says so — the
same harm as P6-D1 to P6-D5, by a route their cure does not reach.  It needs no unusual code:
`e08` is one variable handed twice, `e05` is P6-D1's own cell with the link handed in place of
the name.

**The cause, read and measured.**  `end_proofs_of(v)` (`src/parser/condition_facts.rs`) puts
out the proofs whose variable is `v`.  A write through `l` is a write of the variable `l`; the
proof was recorded under `x`.  Nothing maps one to the other, in either direction (`e06`).
The five fact stacks share the function, so every fact has the gap (`e12`).

**The size of the cure is a design question, not a patch.**  The compiler already knows what
a link is bound to — the bind records it (`w["v"]` in the variable table), and `(B-Disturb)`
and C13 walk exactly that relation.  A proof wants the same relation: a write through a name
ends the proofs of every name that may be the same place.  For two `&` parameters (`e08`)
that is `(F-ParamHeap)`'s "may be one store".  The narrow cure (end the proofs of a link's
target at a write through the link) leaves `e06` and `e08`.

**The same blind spot as P13-D1** ([p13-cannot-claims.md](p13-cannot-claims.md) § Routes round
a refusal): there a walk's admission, a refusal and a warning each ask "does the body write
this vector?" and none follows a link; here the proofs ask "is this name written?" and do not
either.  Two passes found it independently in one evening, which says the question "which
names are this place?" has no single owner that the checks read.

Not run: a link to a link; a link made by a `-> &T` call; a `match` capture or an `is`
capture as the second name; the variant and index facts by a link; `#width 32`.

### The fix

A write ends the proofs of every name that may be the place (`end_proofs_of`, the one
chokepoint all five fact stacks share).  The names are the connected component of the
function's `&` binds — every bind is kept as an edge at `record_amp_link`, where
`Variable::amp_linked_by` keeps one per target — and, for a `&` parameter, every other `&`
parameter whose declared type can be the same place (`Function::same_place_names`).  A local
link handed on as it is to a `&` parameter ends its proofs at the argument (`process_call_args`):
its type already matched, so no conversion asked.  `LOFT_NO_PLACE_PROOF_END` switches it off.

The nine cells give the rule's answer on the three configurations.  `e04`'s `WARNS` was 1 and
is 2: the read in the loop's second round and the read after the loop both see null, and the
same program with the write by the name warns twice.  The "not run" list, run as `e14`–`e18`:
a link to a link written (`e14`) and guarded (`e15`) warn; two `&` parameters of different
types (`e16`) and a `&` parameter beside a local (`e17`) do not; the divisor fact across two `&`
parameters (`e18`) warns where `10 / 0` hands a function typed `integer` null.  Every corpus
file (4162) gives the same warnings with the switch on and off.  Not run still: a link made by
a `-> &T` call, a `match` or `is` capture as the second name.  Guard:
`loft-suite/rules/types/N-Guard/a-write-by-any-name-of-the-place-ends-the-proof.loft`.

## P6-E2 — the refusal of `x = x ?? 0` names a cure that changes the program

Other languages default a nullable parameter by assigning it: `x = x ?? 0` at the top of the
function.  VP-R1 refuses the assignment, and the message names two cures:

> `x` is a parameter and is not assigned: give the new value a name of its own (`next = …`),
> or declare `x: &integer?` to replace the caller's value

| Cell | What is written | Answers |
|---|---|---|
| `p01`, `p06` | `x = x ?? 0`; `if x == null { x = 0; }` | refused, as ruled |
| `p02` | the first cure, `y = x ?? 0; y + 1` | `1`, no warning |
| `p05` | a guard that leaves, `if x == null { return 1; } x + 1` | `1`, no warning |
| `p03` | the second cure, `x: &integer?`, called with a variable that holds null | `1 0` — **the caller's variable is 0 after the call** |
| `p04` | the second cure, called as the idiom is, `pad(null)` | refused: a `&` parameter takes no literal |

For this shape the second cure is wrong twice: it writes the default into the caller's
variable, which the idiom never meant, and it refuses the call the default exists for.  Both
are what `&` means; the message is right in general and misleads here.  A question for the
builder, with no meaning in it: where the assigned value is `x ?? …` (or the assignment sits
under `if x == null`), name the new name alone.

`p07`: an assignment of a non-null value does prove a `&integer?` (`x = 0; x + 1` gives no
warning).  `p08`, `p09`: a loop variable over `vector<integer?>` is proven by a guard, and it
keeps the value it was given when its element is written by index, so that proof holds.

## P6-E3 — a `par` body that writes a context argument

`g04`, `g05`: a proven name handed to a worker as a context argument typed `integer` gives no
warning, and the same without the guard gives one.  `g06`: the loop body writes the proven
name to null; every worker still read 5, and there is no warning.  That is right by
`(C-Par)`: the workers all run before the body.

It is not what `(C-Det)` says.  `(C-Det)` calls the `par` loop *"observably equal to the
sequential `for a in src { b := worker(a) ; body }`"* for a pure worker.  In the sequential
loop the second round's worker reads what the first round's body wrote; `g06` answers
`6 7 8` where the sequential form answers `6`, null, null.  The equality needs one more
condition: the body writes no context argument.  The rule's text, not the build, is what
wants the change — or the write is refused, which is the owner's to say.

**The alternatives, each premise measured** (`probes/p6-extra/e3/`, both backends):

- `p1`: with 5000 elements and N = 1 or 4, every worker read the value from before the loop
  while the body changed it each round — (C-Par)'s answer is defined, not a race.
- `p2`: a body that appends to `src` through a link: `par` gives 3 rounds, the sequential
  loop 7 — (C-Par) takes `src` whole first.  A second break of (C-Det).
- `p3`: a context argument is evaluated once (`tick()` called once, the sequential loop calls
  it three times).  A third.
- `p4`: the cure of a refusal, a copy before the loop (`k0 = k`), answers `6 7 8`.
- No library or consumer has a `par` loop; of the 267 in `tests/`, `default/`, `lib/` and the
  suite, none has a body that writes a context argument or `src` by name (a text scan, which
  fires on `g06`; a write through a link it does not see).

| | What changes | g06 | Cost |
|---|---|---|---|
| A | (C-Det)'s text: equal to the sequential loop only where the body writes nothing the workers read (a context argument, `src`) and the context arguments are evaluated once | `6 7 8`, as now | none; the difference stays silent |
| B | refuse a `par` body that writes a context argument or `src`, by any name of the place (`same_place_names`); (C-Det) then holds for every pure worker, its text naming the single evaluation of the context | refused; cure `k0 = k` | 0 of 267 loops; a compile check |
| C | the workers read what the body wrote | `6`, null, null | each worker waits for the body before it: no parallel phase, so not `par` |

`g01`: a generator's own parameter keeps its proof across a `yield`.  `g02`: the one way a
consumer could write a proven name between two steps, a `&` parameter, is refused for a
generator, so that crossing is closed by the refusal.

## For the builder stream

1. **P6-E1** — done (§ The fix).
2. **P6-E2** — done: a write that fills a default (`x = x ?? 0`, or `x` written where a test
   proved it null) names one cure, `next = x ?? …` (`binder_assign.rs` `fills_a_default`);
   guard `loft-suite/rules/calls/F-ParamNoAssign/a-default-filled-into-a-parameter-takes-a-name-of-its-own.loft`.
3. **P6-E3** — owner, 2026-12-17: B.  `(C-ParInput)` refuses a `par` body that writes the
   source or a context argument, by any name of the place, or calls a closure while the workers
   read a closure-written cell (`refuse_par_body_writing_worker_input`, `LOFT_NO_PAR_INPUT_WRITE`);
   `g06`, `p1`, `p2` are refused, nothing else in the corpus is.  Guards under
   `loft-suite/rules/concurrency/C-ParInput/`.
4. P6's remaining "not crossed" line, `--width 32` and the browser, was not run here either.
