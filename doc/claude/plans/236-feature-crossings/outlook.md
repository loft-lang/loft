<!-- Copyright (c) 2026 Jurjen Stellingwerff -->
<!-- SPDX-License-Identifier: LGPL-3.0-or-later -->

# The outlook — a conclusive definition, a stable implementation, and 1.0

What the passes of @PLN236 say, on 2026-12-07, about the owner's question: *we are still
finding sore spots, some of them known before — can we get to a conclusive language
definition soon?*  A recommendation of this stream, with the owner's position on 1.0.
It rests on passes P2–P5 of the plan's seventeen, measured on `main` at `405faba78`, so it is an
estimate and says below what would prove it wrong.

- [The owner's position](#the-owners-position)
- [What the passes measured](#what-the-passes-measured)
- [The definition converges](#the-definition-converges)
- [The implementation repeats itself](#the-implementation-repeats-itself)
- [The recommendation](#the-recommendation)
- [What the end of this plan covers](#what-the-end-of-this-plan-covers)
- [What would prove this wrong](#what-would-prove-this-wrong)

## The owner's position

Owner, 2026-12-07:

- **1.0 is not called before the analysis of this plan is finished.**  That is a floor
  ("at least"), not the condition: the condition stays the one of
  [STABILITY_ROADMAP.md § The owner's directive](../../STABILITY_ROADMAP.md) — the locked
  families cover what the owner holds to be the base language.
- **loft is usable now.**  That is proved by the code written in it, and no pass is
  needed to say so.
- **1.0 ends no fixing.**  Defects are fixed after it as before it.

## What the passes measured

Counted from the passes' own tables ([README § P2](README.md#p2--the-validation-batches-what-they-found-and-what-was-ruled),
[§ P3](README.md#p3--the-validation-batch-what-it-found),
[p4-record-update.md](p4-record-update.md), [p5-user-operators.md](p5-user-operators.md),
[p17-closures.md](p17-closures.md)).

| Pass | Questions of meaning the owner settled | Defects found | Of these, a wrong answer nothing reports |
|---|---|---|---|
| P2 recursive types | 1 — P2-R1 | 8 | — |
| P3 links to a field and an element | 5 — P3-R1, C13, C14, C15, C18 | 35 | 2 marked so |
| P4 record update | 1 — P4-R1 | 5 | 3 |
| P5 user operators | 2 — P5-R1, P5-R2 | 10 | 5 |
| P17 closures | 1 — P17-R1 | 10 | 7 |

Before the passes, the catalogue pass settled seven more (C4, C6–C11).  C16
(removal from a list is its own word) was ruled and built on 2026-12-07.  Open as a
recommendation, not ruled: C20 (an operator's operands are `const`).

## The definition converges

**A pass asks the owner one or two questions, and each is settled in a sentence.**  P3 is
the exception, and its five are one subject: what a link is.  Every other finding of the
four passes is a defect where the formal text already gave the answer — `(E-Left)`,
`(E-Once)`, `(Op-Eq)`, `(Op-Left)` — or a message, a gap or a cost.  The rules are close
to complete where the passes looked; what is behind is the compiler.

**The definition is ahead of the compiler, and that is the limit on its pace.**  On
2026-12-08, with P4-R1 built, seven of these rulings are not: C13, C14, C15, C18, P5-R1,
P5-R2, P17-R1.  A ruling that is
not built hides the cases behind it — the reason for the pacing rule
([README § In-plan policy](README.md#in-plan-policy)) — so the definition cannot be
finished by asking faster.

## The implementation repeats itself

The sore spots that were known before are the same rule failing at one more site:

- **Left before right.**  P5-D5 — an operand that builds its record where it stands runs
  after a later call — is the rule of `calls-history.md` D-call-30, closed by
  `Scopes::keep_operand_order`, which leaves a heap value where it stands.  `calls.md`
  reads `OPEN: 0`.
- **A place is evaluated once.**  `is_repeatable_place` asks a projection's base and
  never its index.  It has nine callers; eight forms run an index two or three times
  (P5-D6, P5-D9), and one of them writes an element's fields and its tag into two
  elements.
- **Many cells, few causes.**  Of the operand matrix's 1,420 cells 180 are wrong, from
  four causes ([p5 § The second batch](p5-user-operators.md#the-second-batch)).
- **What a function value does.**  Five checks each find out for themselves whether a
  closure captures and whether it writes; a closure that writes its capture reaches a
  parallel worker by five routes the worker's check does not follow, and the compiled
  build loses updates ([p17 § One fact](p17-closures.md#one-fact-asked-in-five-places)).

The pattern is in [DESIGN_PROTOCOL.md](../../DESIGN_PROTOCOL.md)'s terms: a rule that
several sites must each restate, where leaving it out is silent.  A fix at the reported
site closes the report and leaves the rule open at the others, and the register line
over it reads zero.  The same four passes show the cost of that on this stream's side:
a cell written by hand keeps the neighbouring axes constant, so the generated crossings
found what the hand-written ones had passed over.

## The recommendation

1. **Keep two states apart for a pass: its MEANING settled, and its family LOCKED.**
   Meaning is settled when no question of the pass is left with the owner; from then on a
   finding in that surface is a defect against the text and reopens nothing.  Locked
   keeps the directive's sense — the crossing set crossed with nothing open — and
   needs the builds.  A conclusive definition is the first state for every family of the
   base; it can be reached well before the second.
2. **The builder closes rules, not reports.**  For a rule broken at a second site, the
   fix is the one place every site goes through — operand order, a place evaluated once —
   with the generated crossing of that rule as its guard, so that a tenth caller
   cannot leave it out silently.
3. **The crossing is generated wherever a rule names positions.**  `scripts/slot_matrix.py`
   takes no cell for a program's own operator, function or type (`decl:` in its outside
   table); P4's view matrix and P5's operand matrix are that crossing for two families.
4. **No date.**  How fast the two states arrive depends on the builder stream's pace,
   which this stream has not measured.

## What the end of this plan covers

The floor the owner set is the end of this plan's analysis.  The plan was cut from the
additions of the last two cycles, so its end is not the end of the language:

- **P6–P12, P14–P19 and P13 remain**, each waiting on the builds before it (the pacing
  rule); P17 and P15 run first (owner, 2026-12-07).
- **Six of the twenty surface families had no pass in this plan**: types and
  conversion, tuples, closures, expressions, generators and stored data.  The owner
  added them the same day as P14–P19
  ([p14-older-families.md](p14-older-families.md)), so the end of this plan's analysis
  now includes them.  The question of meaning that was waiting in closures — what a
  captured name is — is ruled (P17-R1, [p17-closures.md](p17-closures.md)).
- **Every pass so far crossed a feature, not a family**, so no family is locked.

The list of families that make the base is still the owner's and is not written; with
P14–P19 no family of the proposed base is left without a pass done or queued.

## What would prove this wrong

- **The definition does not converge** if a later pass needs many rulings on unrelated
  subjects, or a ruling reopens an earlier one.  Neither has happened in P2–P5.
- **The causes are not few** if the builder, closing the four causes of the operand
  matrix at one place each, finds the remaining cells need a cause each.
- **The estimate does not carry** to the older families: they have had the rule-led walk
  and no crossing.  P17 is the first of the six measured — one ruling, as the passes
  before it, and two faults no earlier pass met (a worker, a generic) — and the other
  five are not.
