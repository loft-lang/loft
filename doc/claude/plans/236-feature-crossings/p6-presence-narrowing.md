<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->
# P6 — presence and narrowing: where a proof ends

`x!`, `assert` narrowing, `&&`/`||` narrowing, `?? exit/panic` and `exit(n)`, crossed with
the variable kinds, the writes that end a proof, `??`'s fallbacks and the domain facts the
same tests feed.  Run on `tuxedo-loft2`, fixed in loft `83050f4d12`, cells in suite
`56391e48`.  `C1` (what `exit` means, `@C208`), `C7` and `F8` (both ruled) were this pass's
before the batch; see the plan's [§ Open items](README.md).

- [The reading](#the-reading)
- [The crossing batch](#the-crossing-batch) — 95 cells, 93 right on every configuration; the other two are the deviation
- [What the batch found](#what-the-batch-found) — eight defects, fixed; one deviation waits on a design
- [The docs check](#the-docs-check)
- [The rules and features questions](#the-rules-and-features-questions)
- [Not crossed](#not-crossed)

## The reading

`(N-Guard)`: a test whose failing side cannot continue proves its fact for the rest of the
block, and the proof ends at the block's `}` and at any write to the name.  The same tests
feed four other facts — a divisor not zero, a math operand's sign, a variant, an index in
bounds — and each ends where `v` is written.  So the batch asks two questions of every
form: does the proof reach every read it should, and does it end at every write it must?
The second has more ways to be wrong than the rule's one sentence named.  A write can be a
hand-off to a `&` parameter, sit in the test itself, come later in a loop body that runs
again, sit in an update's base that is reduced first, or be in a closure called later.

The channel is `(N-Store)`'s warning: a nullable stored into a non-null slot is warned.  A
proof that holds gives no warning; a proof that must end gives one.  The values do not move —
a null flows on as null either way — so a proof that outlives its write is silent.  The
program's type says non-null where the value is null, and nothing says so.

## The crossing batch

`probes/p6-presence-narrowing/run_p6.sh <group>` runs a group on four configurations: the
interpreter with the store checks on (`LOFT_STRICT_STORES=1 LOFT_POISON=1`), `--native`,
`--native --ship`, and the static store checker (`LOFT_OWN_ORACLE=check-records`).  It
counts the narrowing warnings against each cell's `WARNS`.  Every `EXPECT` is hand-computed.
`LOFT=<binary>` picks the build.

| Group | Cells | What it crosses | Result |
|---|---|---|---|
| `forms/` | 19 | each form that proves: a guard ending in `return`, `exit`, `panic`, `continue`, `break`; the then side; `assert`; `&&`'s and `||`'s right operand; an `\|\|` guard of two and three tests and its else; a match arm's guard; a truthy test; `is` on a nullable struct-enum; the proof read in a nested block, a loop, a closure | 18 right; `a19` (a closure built after the guard) is `D-Guard-Capture` |
| `kinds/` | 11 | what is proven: a `text?`, a record, a plain enum, a vector, a `&τ?` parameter, a `T?` in a generic; what a test does not prove: a field, an element, a call, a tuple member; a guard on a capture inside a closure | 10 right; `b10` is `D-Guard-Capture` |
| `sound/` | 24 | each write that must end a proof: an assignment, a nullable call, a `&` hand-off (a call, a closure, a closure handed on), a write in the test (`&&`, `\|\|`), a loop body writing after its read (`for`, `while`, an inner loop, a guard before the loop), a write in a branch, a match arm's body; a guard in a branch or a loop body proves nothing after it; a lambda's own names; a generic instance; an update's base and its field values (E-Record) | 24 right |
| `present/` | 8 | `x!` on a local, a field, an element chain, a reference, a bare enum; an absent one halts naming the expression; `!=` and prefix `!` beside it | 8 right |
| `coal/` | 7 | `?? exit`, `?? return`, `?? panic`, `?? break`, `?? continue` narrow the bound name; `?? exit` inline as an argument; a `?? panic` taken | 7 right |
| `domain/` | 11 | the same writes against the other facts: a divisor (a `&` write, a loop, its own test), an index (its index written, its vector written, a loop), a sign (a loop), a branch's divisor proof; one control each | 11 right |
| `docs/` | 15 | each claim of F1, F2, F38, F96 and F129 the feature pages' examples do not run (§ The docs check) | 15 right |

95 cells: 93 right, and the two capture cells give one false warning each.  The answers
are the same on the interpreter with the store checks, `--native` and `--native --ship`.
The static store checker is silent on all 95.  On origin/main at `eb6c43efab`, 20 of the
first 80 answer wrong, the defects below.

## What the batch found

Each is fixed in loft `83050f4d12`.  Nineteen of the twenty cells are silent on main: a
proof outlived its write, so a read typed non-null held null, with no warning.

| Id | Defect on main | Cells | Cure |
|---|---|---|---|
| P6-D1 | a hand-off to a `&` parameter does not end the proof | `c03`, `g01` | `end_proofs_of` at the three hand-off arms of `convert.rs` and a fn value's hand-on |
| P6-D2 | a write inside the test itself does not end it | `c08`, `c09` | `end_proofs_written_in(test)` at `assume_condition`, the guard clause and `assert` |
| P6-D3 | a write later in a loop body does not end, at the head, a proof made before the loop | `c06`, `c07`, `c14`, `c22`, `g02`, `g07`, `g09` | pass 1 records each loop body's writes by the keyword's position; pass 2 ends those proofs at the head |
| P6-D4 | a write REMOVED the entry, which shifted the stack under a branch's mark: the branch's own proof outlived it | `c17`, `g11` | a write tombstones in place, in all five fact stacks |
| P6-D5 | a write of an index, or of the vector it indexes, does not end the index proof | `g05`, `g06` | the same `end_proofs_of`: an index pair dies with either name |
| P6-D6 | an outer proof reaches a lambda's own parameter by var number | `c18`, `c19` | a lambda body starts with no facts |
| P6-D7 | an update's base is read under the field values' facts, though it is reduced first: a guarded base is refused when a field value writes it, and a base's write does not end the field values' proofs | `c23` (a false refusal), `c24` | the base is parsed under the facts where the literal opens; its writes recorded on pass 1 for pass 2 |
| P6-D8 | a guarded `&τ?` parameter still reads `τ?`: a false warning | `b05` | a proven `&τ?` reads `&τ` |

Seven `tests/parse_errors.rs` tests read a nullable after a write the proof had outlived.
They now read the value it holds (`*_follows_the_element`).

The guards: five cells in suite `rules/types/N-Guard/`, each a warning guard
(`@falsify-entry: tests`) falsified against main.  P6-D8 is guarded by
`tests/narrowing_reference_param.rs`: its defect is a warning that must NOT fire, which no
suite channel sees, so the test counts the notices on both backends.  The slot matrix does
not reach these (`scripts/slot_reach.tsv`, `PLN236-P6-proof-ends`): it varies no guard and
no write before the operand it evaluates.

**Waits on a design — `D-Guard-Capture` (loft#2924).**  A proof does not reach a closure's
capture, whether the guard comes before the closure is built (`a19`) or sits inside the
body on the capture (`b10`).  A capture is a placeholder var on pass 1 and a closure-record
field on pass 2, so a proof keyed by the enclosing function's var names neither.  It is
conservative — one false warning, the value right; `v!` inside the closure is the
workaround.  The rule says the proof should hold: a capture is the value at the build
(`(L-CapScalar)`), until the body writes it.

The port (loft in loft) owes all eight: the spec is
[91-self-host/handoff-2026-12-16-n-guard-proof-ends.md](../91-self-host/handoff-2026-12-16-n-guard-proof-ends.md),
taken by the porter.

## The docs check

Each claim about the family was run (`docs/`, and the forms the other groups cross):

- **F1** Nullable values: `null + 5` is null; `b == null` and `b == false` tell a null
  `boolean?` from false and `!b` is true for both; a `u8?` that reaches 255 reads absent —
  hold.  A CONSTANT 255 into a `u8?` is refused at compile time, naming the range; the page
  speaks of a value that becomes the sentinel, so it holds.
- **F2** `??`: chaining, `?? return`, `?? break`, `?? continue`, `?? exit(2)` and
  `?? panic` narrow after them, a `?? panic` taken halts with its message, a float infinity
  passes through `??` — hold.
- **F38** arithmetic safety: an integer `/ 0` and `% 0` are null, printed directly or stored
  first, and stay null through `+` and `*`; `1.0 / 0.0` and `1.0e308 * 10.0` are inf;
  `0.0 / 0.0` and `x % 0.0` are null — hold.
- **F96** `x?`: an absent record discharges to its fields' zeros, a declared default wins, a
  bare-enum field with no choice is refused naming the field, `a.b?` binds tightest — hold.
- **F129** `x!`: on an element, a local, a chain `v[i]!.f`; the halt names the expression
  (`rows[i] is null`); `x !` with a space does not compile; it reaches a record with a
  bare-enum field — hold.
- `LOFT_OPERATORS.md` § A null test that leaves: the proof "lasts until the block ends or
  the name is assigned again" — **stale**.  It missed the `&` hand-off, the loop body and the
  closure; rewritten.
- `LOFT_CONTROL.md` § `is not` … early-exit guard narrowing, the loft-write skill's
  "`if v == null { return …; }` narrows", `STDLIB_RUNTIME.md`'s `exit` — hold (`forms/`,
  `coal/`).

## The rules and features questions

**More formal rules?**  Yes, one extension, written: `(N-Guard)`'s "any write to `v`" now
names the hand-off, the test, the loop body and the update's base, and a lambda's names
(question 2: the fix's trailer reads `strained`).  The two compositions the batch verified
are written under `(N-Guard)`: with `(E-Record)` (the base reads the proofs where the
literal opens) and with `(L-CapScalar)`/`(L-CapHeap)` (a capture holds the proof made at
the build — the deviation above).  No answer lacked a rule, and no two rules disagreed.

**More features?**  None raised.  Every form crossed has its loft spelling, and the one
idiom that fails — narrowing a capture — is a deviation of a rule, not a missing feature.
The consumers were not searched for narrowing workarounds.

## Not crossed

- `--width 32` and the browser: narrowing is a compile-time fact, so neither changes what
  is proven; not run.
- A generator (`yield`) body reading an outer proof: a generator's body is a function of
  its own, like a lambda, and was not probed.
- `par` workers reading a proven name.
