<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 236 — Feature crossings: probe how the recent additions integrate, and fix what we find

[loft-lang/plans#236](https://github.com/loft-lang/plans/issues/236) · a standing verification plan

## Status

| Stage | Status |
|---|---|
| P0 — Does the method find what the standing walks miss? | ✅ yes — of @PLN231's 30 pass defects the slot matrix reached 0 and the walk had queued 6 and built 0 ([p0-premise.md](p0-premise.md)) |
| P1 — The inventory: families, their rules, their idioms | ✅ 11 families, 50 rules, 35 of them naming two or fewer neighbours; `exit`, `contains` and library auto-loading have no rule ([p1-inventory.md](p1-inventory.md)) |
| P1c — The catalogue pass: every `@F` issue our families touch, its claims against the language | ✅ ~190 claims checked; docs and 12 catalogue issues fixed; defects D1–D7 fixed; C6–C8 and F8 settled.  Waits on merges only: @F53's depth sentence (D4 on main), and @F26's `{x:j}` and keyed `Printable` claims (C18, F6) ([p1c-catalogue.md](p1c-catalogue.md)) |
| The families of the whole language — every rule assigned once, each family's examination so far | 🟡 20 surface families, none locked; the rings ruled G (owner, 2026-12-09; [families.md](families.md)): the base is 1–16 and 18 — generators are in it, since ring-1 iteration is defined as a generator (`(I-Cursor)`, cell `families-rings/r01`) — and `par` and stored data, written by no project, are ring 2; the services ruled E (owner, 2026-12-09) — every stdlib function is held to the base's rules at its edge; `as_text`, `as_number`, `as_long` and `env_variable` answer null in a non-null type (`(N-Domain)`, cells `services/s01`–`s08`, both backends; `"{env_variable(…)}/cfg"` gives `null/cfg`); under E, null or the default is a meaning choice, not the builder's: ruled N (owner, 2026-12-09: `τ?` for the four — the run-time already answers null, `s09`; the default would silently stop 313 `??` sites taking theirs); a nullable value in a format hole ruled W (owner, 2026-12-09) — the hole joins `(N-Store)`'s slots, the one way into text it did not reach (`println(t)` warns, `"{t}"` renders `null`; `s10`–`s13`), and 102 of the 106 nullable holes counted write data or generated code; printing a null on purpose ruled G (owner, 2026-12-09) — no new spelling, `n as text` renders `null` and `t ?? "-"` a word (`s14`–`s18`); `as text` on a `text?` ruled K (owner, 2026-12-09) — refused as every cast to the value's own type is (`(N-Cast)`), while from another type it renders (`s13`, `s19`); four silent defects the rules answer: `Col? as Col` and `P? as P` accepted, a non-null value holding null (`s20`, `s21`), `integer? as text?` loses the null (`s22`), `"a" + t` typed `text` though null (`s23`); capabilities ruled R2 (owner, 2026-12-09) — ring 2 by G's test (built, conditional, nothing in ring 1 rests on it, no project declares a `[sandbox]` policy); five routes to a gated function refused on both backends (`capabilities-routes/`), and a refusal through an operator names `t_1V_#plus`; the cost layer ruled C, nightly only (owner, 2026-12-09) — every both-backend switch off over the crossing cells in the nightly `switch-ab`, never in the PR gate; that job runs 33 of the 166 switches today, not FORMAT_APPEND, and has no plan cells in its corpus: 12 of 166 both-backend switches over 1,260 cells, one moves answers — `(R-FormatAppend)` makes `s += "<{v[i] ?? break}>"` keep the `<` (both backends, on by default; `cost-layer/f01`, C10 `break/k03`, `k13`, `k19`); the six that had no pass are queued as P14–P19, P17 and P15 ahead of P6 (owner, 2026-12-07): [p14-older-families.md](p14-older-families.md); what the passes say about a conclusive definition and 1.0, with the owner's position: [outlook.md](outlook.md); the one rule under eight of the rulings and the owner's direction on it (a variable's binding is part of its type; a parameter is never the target of `=`), with programs: [value-or-place.md](value-or-place.md); ruled in eleven points (owner, 2026-12-10), the steps to build it: [value-or-place-build.md](value-or-place-build.md) |
| P2–P12 — One crossing pass per family, zero open before the next | 🟡 P2 and P3 validated, their defects with the builder stream ([§ P2](#p2--the-validation-batches-what-they-found-and-what-was-ruled), [§ P3](#p3--the-validation-batch-what-it-found)); P3's probes finished (three batches) and re-run on the build on 2026-12-15, 9 of 426 not ok, each classified; P3's rulings are built, C13's loop and field-link steps last ([p3-field-links.md § Open, by class](p3-field-links.md#open-by-class-probe-run-2026-12-15-9-of-426-not-ok)); P4's analysis finished 2026-12-07 on `main` at `405faba78`: its batch run (81 cells, 78 right on every configuration), one ruling (P4-R1, owner, 2026-12-07: *a plain name rebinds, only `&` writes its place*) and eleven new findings for the builder stream, three of them silent wrong answers ([p4-record-update.md](p4-record-update.md)); P4 is now built on `tuxedo-loft2`, `main` once merged — every finding fixed or built, U3 and U4 written in place, the re-run 148 of 148 cells and the view matrix 84 of 84 on both backends, nothing open ([§ The re-run](p4-record-update.md#the-re-run-on-the-build)); P5's analysis finished 2026-12-07 on the same build: its batch run (98 cells, 78 right on the interpreter with the store checks on, every miss a recorded finding or a cell awaiting a ruling's build), two rulings (owner, 2026-12-07 — P5-R1: *a value struct is a value everywhere*, C19; P5-R2: *the declaration is a plain enum's order*, C21), one recommended rule (C20), one feature candidate, and eighteen findings for the builder stream, one a silent wrong answer; a second batch on the same build — every form of expression as an operator's operand (1,420 generated cells on each of five configurations) and 31 cells — found five more defects, four silent: a hole over a type's own `to_text` frees the store its subject lives in (P5-D7), eight forms run a place's index more than once and one tears an element write (P5-D6, P5-D9), a built left operand runs after the right (P5-D5); `loft fmt` breaks every `<=>` (P5-T1), and the value-struct cost was a wrong reading — the C is the same for both kinds (P5-N1) ([p5-user-operators.md](p5-user-operators.md#the-second-batch)); P5 is now built on `tuxedo-loft2`, `main` once merged — every ruling built (`@C198`, `@C204`, `@C205`, `@C206`, C26), every defect fixed, the re-run 159 of 159 cells on five configurations and as ruled at 32 bits, the third column crossed; the gap P5-G6 ruled and built (`@C207`), the three defects its matrix found fixed (P5-D12 to D14), and one gap filed for two rulings (P5-G7, loft#2917) ([§ The re-run](p5-user-operators.md#the-re-run-on-the-builds)); P0's three debts still open; P6 started 2026-12-16: C1 written as `(F-Exit)` (@C208), and on the way `loft test --native` runs an `@EXPECT_FAIL` test (it was skipped, so 16 suite cells and six scripts checked nothing natively); P6 finished the same day on `tuxedo-loft2`: 95 cells on four configurations, eight defects fixed (a proof outlived a write: a `&` hand-off, its own test, a loop body, an update's base; seven of them silent), `(N-Guard)` extended, its one deviation closed with loft#2924 ([p6-presence-narrowing.md](p6-presence-narrowing.md)); P7's analysis finished 2026-12-17 (198 cells, eight defects, one gap, one question ruled C, P7-R1); P7 built on `tuxedo-loft2` 2026-12-21: every defect and the gap fixed, the ruling built as `(M-Absent)` (@C210), the store checker made to see P7-D4, the two stale user-doc claims corrected, all 209 cells right on every configuration ([p7-match-completeness.md § Built](p7-match-completeness.md#built)); the owner ruled the choice inside C on 2026-12-21: an unmatched absent subject answers null; P8's analysis finished 2026-12-16 (28 cells, no defect, one note) and P8 built on `tuxedo-loft2` 2026-12-21: a second batch of 49 cells found three defects, all fixed — a local with `operator drop` hid the tail call (silently), and a value-struct or written text parameter's frame copy kept the call with a wrong reason — then the gap P8-G1 closed, the user docs and the warning corrected, and loft in loft carries it ([p8-recursion-depth.md](p8-recursion-depth.md)); P9–P12 not started |
| P17 — closures (run ahead, owner 2026-12-08) | 🟡 probed on `main` at `dc17c73ce`, two batches: a capture matrix (171 generated cells a configuration, five configurations alike), an ownership matrix (128) and 105 cells, 81 right.  A write to a captured name meant four things by kind; one ruling (P17-R1, owner, 2026-12-08: *a written capture is a link*; 119 of the 171 cells as ruled today).  Ten defects, seven silent — the largest: a closure that writes its capture runs in a parallel worker by five routes the compile-time check does not follow, and the compiled build loses updates; a lambda that answers a generic's `T` crashes ([p17-closures.md](p17-closures.md)) |
| P15 — expressions and evaluation order (owner: go, 2026-12-09) | ✅ built on `tuxedo-loft2` (D1–D7, C24-R1, G1–G3; the cells and receipts are in [p15-evaluation-order.md](p15-evaluation-order.md)), after an analysis on `main` at `3a1ff6f65`: a precedence matrix (338 cells, all right on four configurations), an operand-order matrix (359 cells, 348 right on the interpreter, 351 compiled) and 46 hand cells.  One question, ruled C24-R1: an operator's struct or vector operand is a value, not its store, six defects — a double free, two silently lost writes, and a read through a link that each backend gets wrong once — and three gaps ([p15-evaluation-order.md](p15-evaluation-order.md)) |
| P13 — Every "cannot" in the user docs is a failing-when-lifted cell | ⬜ not started |
| Feature & docs check — every claim about the family run as a probe, in every pass from P2 on | ⬜ starts with P2 ([§ Feature & docs check](#feature--docs-check--every-pass)) |
| Rules and features — evaluated in every pass from P2 on | 🟡 C1–C27 raised: C1 written (`(F-Exit)`); C2 and C3 wait on P10 and P11; C5 is done inside each pass; C22 ruled, not built for 52 of P17's 171 cells; C23's rulings are the builder stream's; Q28–Q30 raised 2026-12-18 as a subject of their own, three written rules that answer quietly — a default reading a field below it, an enum as a number, null below every value — Q28 and Q29 the owner's call, Q30 ruled C and built ([quiet-answers.md](quiet-answers.md)); every other candidate ruled or built ([§ Candidates](#candidates)) |

## Goal

Walk the language surface loft added in the 2026-11 and 2026-12 cycles and probe, after the
fact, whether each addition is fully part of the language: whether it works next to the other
features, in the idioms a programmer brings from other languages, and in every configuration a
program runs in.  Each defect a pass finds is fixed on both backends before the next pass
starts.

The method is [STABILITY_METHOD.md § The feature crossing pass](../../STABILITY_METHOD.md#the-feature-crossing-pass--the-walk-that-starts-outside-loft).
@PLN231 § W0 is the worked example: four passes over `-> &T`, `par` context arguments,
default interface bodies and the general `map`/`filter`/`reduce` found and fixed about thirty
defects, many of them store-lifetime faults the features' own tests had not reached.  This
plan runs the same pass over the additions that shipped before the pass became a closing
condition (`_LIFECYCLE.md § Before closing a plan that ships surface`).

**Thoroughness over pace (owner).**  This plan is a thorough examination of what loft has
built, not a walk to hurry along: each claim is run, each finding is followed to its cause, and
a pass ends when its family is understood, not when a checklist is ticked.  It is not a plan to
close soon.

The plan stays open while its passes keep finding defects.  It closes when every family has
had its pass with nothing left open and P13's ratchet stands at zero, or when the owner ends
it.

## In-plan policy

As in every investigation plan: a defect found here is FIXED here, on both backends, with a
suite cell under the rule it breaks and a `make falsify` receipt (CLAUDE.md § Bug-filing
policy).  A store-lifetime defect is fixed in the three places (STORE_RECORDS.md § Every new
defect).  A compiler defect is held against the slot matrix (ISSUE_TRACKING.md § Every defect
is held against the slot matrix).  Only a finding that needs the owner (a gap, a decision to
reopen) or a design of its own is filed, and then as an issue linked from its pass's row.

**A question for the owner is about MEANING (owner, 2026-12-03).**  *"I am interested in
semantic interpretations; how we optimize it should normally always be: fast when
possible."*  A candidate is raised as the owner's call only where its alternatives answer
differently for some program.  Where they answer alike, the fast one is the default: the
pass records the cost, the cell that shows the forms equal and the cell where they would
differ, and hands it to the builder as work, not as a decision
([PERFORMANCE.md § Meaning is decided](../../PERFORMANCE.md#meaning-is-decided-speed-is-the-default)).
C17 was such a case and is recorded that way.

**Fixes do not accumulate (owner).**  The plan locks each feature into the language, so its
fixes are ongoing work, not a backlog: a defect a probe finds is fixed in the same session,
before the next probe batch starts, and a pass does not move on with one open.  At most two
findings may wait at any time, each because it needs the owner or a design; a third stops the
probing until one of them closes.

**The analysis does not run ahead of the build (owner, 2026-12-07).**  *"We will miss cases in
probes when we do that."*  A cell that states an unbuilt ruling is a prediction: it cannot be run
right, and no crossing with the ruled behaviour can be probed at all.  So a pass starts only when
at most ONE earlier pass has rulings unbuilt on `main`; until then this stream re-runs the
finished passes' cells on each new `main` and probes what the build made reachable.  P4's,
P5's, P15's and P3's rulings are built on `tuxedo-loft2` and reach `main` with its merge (P3's
last, C13's loop and field-link steps; `c10h` stays refused by ruling, [p3-field-links.md § Open,
by class](p3-field-links.md#open-by-class-probe-run-2026-12-15-9-of-426-not-ok)).  One pass
still has rulings unbuilt: P17 (P17-R1, [p17-closures.md](p17-closures.md)); P3's probes were
re-run on the build on 2026-12-15 (9 of 426 not ok, each classified there) ([the order](p14-older-families.md#the-six-passes), [what waits](p5-user-operators.md#what-waits-on-the-build)).

## P0 — the premise (XS)

The method claims to find what the rule-led walk and the slot matrix would not.  Measure it
before building on it: for each defect @PLN231's W0a–W0d passes fixed (`@GH2707`–`@GH2711`
and the defects listed in W0b–W0d), record

- whether `rule_tags.py pairs` lists the rule pair the defect sits in (would the walk have
  queued it?), and whether `RULE_CROSSINGS-history.md` had a row for it;
- whether `scripts/slot_matrix.py` reaches it (the reach ledger, or a `cell` run of the
  reduction);
- which of the three sets reached it: an outside idiom, a neighbouring feature, or a
  configuration (`--ship`, `#width 32`, `--html`, strict stores).

**Can go red:** if most defects were already queued or reachable, the sentence in
STABILITY_METHOD.md that the pass finds what the other two miss is wrong, and is corrected
before P2.  The table also orders P2–P12: the set that found the most is crossed first in
every pass.

**Result** ([p0-premise.md](p0-premise.md)): the premise holds.  The slot matrix reached none
of the 30 defects (6 more need only rows).  The walk's queue held 6 of the 30 rule pairs and
had built none.  28 of the 30 were reached by crossing the feature with a neighbour, 3 by a
configuration and 1 by an outside idiom, so each pass builds its neighbour cells first.  A
new rule is invisible to the walk until its formal text names its neighbours, so each pass
also writes the compositions it verified into the formal text.

## P1 — the inventory (XS)

Confirm the families below against the CHANGELOG `New` sections of 2026-11 and 2026-12 and
the feature catalogue (`@F` issues closed in those cycles).  For each family, record its rules
(`rule_tags.py sites @FR-<rule>`) and the rows of `00-vs-rust.html`, OCAML_BAR.md and
LUA_BAR.md that touch it.  The surface @PLN231 already crossed is left out: `-> &T`, `par`
context arguments, default interface bodies, the general combinators, and the W6–W7 generics
and ergonomic lifts (crossed by @PLN231 W8a–W8d, with `W6`–`W8` `RULE_CROSSINGS` and slot-matrix rows recorded).

P0 left three debts from @PLN231's earlier `W0a`–`W0d` passes that P1 records and the first pass clears:

- @PLN231's `W0a`–`W0d` passes wrote no [RULE_CROSSINGS.md](../../RULE_CROSSINGS.md) rows: one row per
  pair in [p0-premise.md](p0-premise.md)'s table, with the graduated cell as its guard.
- The walk's queue still holds six uncrossed `@FR-B-RefType-Return` pairs: B-Ref-Alias,
  F-Ret, G-NoRefParam, O-Opaque, T-Ref-El, T-Ref-Rep.  Probed by P2's second batch:
  the first three hold, O-Opaque is P2-D6, the two tuple pairs are P2-G3
  ([§ P2](#p2--the-validation-batches-what-they-found-and-what-was-ruled)); their cells
  and RULE_CROSSINGS rows are still owed.
- The slot matrix's six `fits-rows` defects become rows (a generator source filler, a `&` link
  parameter, tuple and struct accumulators, a self-reading destination, a lambda filler), each
  checked to fail on a build with the defect (`make falsify`).

## P1c — the catalogue pass (XS–S)

One sweep over the feature catalogue before the first family pass, so P2–P12 start from
catalogue issues that say what the language does.  The pass below (§ Feature & docs check)
then keeps each family's issues true as it goes.  The shape is the review @PLN231's lifts
received: for each issue, the claim that is stale or missing, the measured behaviour, and the
update it needs.

For every issue below: read its title and whole body, run each claim (example, limitation,
"works with") as a probe on both backends with its answer written first, and record one row
— issue · stale or missing claim · measured · update.  Then edit the issue on GitHub,
`make features-fetch && make features-gen && make features-check`, and commit the shadow.  A
claim that needs a rule first goes to § Candidates; an addition with no issue gets one
(`kind:feature`, its runnable example first).

**Not ours to edit:** the issues @PLN231's lifts made stale (@F12, @F14, @F16, @F24, @F26,
@F30, @F33, @F107, @F111, @F113) are the `tuxedo-loft4` stream's.  Where one also covers our
families (@F12 record update and recursive fields, @F14 lists built in place, @F16 tail calls,
@F30 narrowing), P1c checks only our families' claims there, after loft4's edit has landed.

| Family | Catalogue issues to check |
|---|---|
| P2 recursive types | @F12, @F14 (loft4's first); Struct records' "a field may hold its own type" |
| P3 field links | @F21 References `&T` |
| P4 record update | @F12 (loft4's first) |
| P5 user operators | @F124, @F37 Operator set, @F26's operator interfaces (loft4's first) |
| P6 presence and narrowing | @F1 Nullable value semantics, @F2 `??` (incl. `?? return`), @F96 `x?`, @F38 Arithmetic safety, @F44 Logging & diagnostics (`assert`, `panic`; `exit`), @F30 (loft4's first) |
| P7 match completeness | @F29 Pattern matching, @F99 Sequence match patterns |
| P8 recursion depth | @F16 (loft4's first), @F53 Native-binary backend (`--ship` depth), @F88 Stack traces |
| P9 writes that do not land | @F126 A store's failure arm, @F100 Dead-code lint (lost writes) |
| P10 collections | @F7 `hash<T[keys]>` (`unordered`), @F6 `vector<T>` (`contains`) |
| P11 libraries and packaging | @F47 Library imports / module system (`#package`, bare names, a type that loads its library), @F128 Compiled libraries, @F127 Store upgrade |
| P12 the cycle's rewrites | none (speed only); a "faster" claim in an issue is checked against the portal |
| missing | an issue for each addition P1 found without one (recursive types, field links, record update, `x!`, tail calls, `unordered`, `contains`, `#package`, `exit`) — opened in its family's pass, not before its claims are measured |

## The families, in risk order

Store-lifetime surface first: that is where @PLN231's passes found most of their defects.  The six families of the older surface are P14–P19; of them P17 and P15 run ahead of P6 and the rest follow P12: [p14-older-families.md](p14-older-families.md).

| Pass | Family | What shipped | Rules (P1 completes) |
|---|---|---|---|
| P2 | Recursive types, built in place | a struct or enum holding its own type (`left: Tree?`); `l = Cons { v, next: l }` moves the old list; a `match` walk reads without copying; a tree-rewriting recursion keeps the parts it reuses | heap.md, `@FR-R-PushRec`, `@FR-R-SelfReplace`, `@FR-R-RecPtr` |
| P3 | Field links | a `&Tree?` parameter takes a field (`take_min(t.right)`), `slot = &slot.left` walks down, `n = &t.left` is handed on | binding.md (`B-Ref` family) |
| P4 | Record update | `d = Unit { hp: 0, ..u }` | `@FR-E-Record` |
| P5 | User operators | `<`, `<=`, `>`, `>=`; `+`, `-`, `*`; `/`, `%`, unary `-`; `as` via `operator to_<type>` | operators.md (`@FR-Op-*`, `@FR-Op-Conv`) |
| P6 | Presence and narrowing | `x!`; `assert(x != null, …)` narrows; `a && b` and the `else` of `a == null \|\| b == null` narrow; `?? exit(2)` / `?? panic(…)`; `exit(n)` | `@FR-E-And`, `@FR-E-Or`, `@FR-E-Assert`, `@FR-C-Never`, `@FR-E-Coalesce` |
| P7 | Match completeness | `[]` and `[x, ..rest]` complete a match; a scalar `match` with a hole says so | matching.md (`@FR-P-Whole`) |
| P8 | Recursion depth | a tail self-call runs to any depth; one that cannot be a jump stays a call and is warned; a recursion that cannot be a loop warns; `--ship` recurses to the machine's stack, a development build keeps its limit | `@FR-F-Rec`, `@FR-R-TailSelf`, `@FR-R-CTail` |
| P9 | Writes that do not land | `scores[7] = 70 else { … }`; the dropped-write report; the lost-write warning on a field written into a copy | binding.md, heap.md, DIAGNOSTICS.md |
| P10 | Collections | `for e in unordered(h)`; `v.contains(x)` | `@FR-Col-Unordered`, collections.md |
| P11 | Libraries and packaging | `#package`; a library's bare-name functions; naming a library's type loads it; a library compiled through C called from the interpreter; a store image under an older layout | `@FR-F-Package`, calls.md, PLACEMENT.md |
| P12 | The cycle's rewrites (correctness only) | index checks made once; bounded helper arithmetic; accessor loops run as a plain copy; box checks hoisted | rewrites.md — each crossed with its `LOFT_NO_*` switch on and off ([NATIVE_SWITCHES.md](../../NATIVE_SWITCHES.md)): the answers equal, and equal to the hand-computed value |

Each pass crosses its family with the three sets of the method: outside idioms, the other
families and the @PLN231 features (`-> &T`, `par`, generics, closures, combinators), and the
configurations (interpreter with store-safety on, `--native`, `--native --ship`, `#width 32`,
`--html` where it applies, through a library).  **Declaration order** is crossed in every
pass: each probe whose program declares a type, a variant, an interface or a function used
above its declaration also runs with that item moved above its first use, and both orders
must answer the same (candidate C4 below).

## Rules and features — evaluated in every pass

Every pass from P2 on ends with two questions, and its row in § Passes records both answers.

**Does the family need more formal rules?**  A rule is owed when the pass meets one of these:

1. **A probe's answer has no rule to hold it against** — nothing in `doc/claude/formal/`
   says what the program means.  The pass writes the rule before it calls the answer right or
   wrong (`design-protocol`: tabulate the candidate meanings over real uses).
2. **A fix had to choose** — its `Contract:` trailer reads `strained`.  The choice becomes a
   rule, or an extension of the rule that almost covered it.
3. **A verified composition is not written down** — the pass found how two rules combine and
   neither rule's text names the other.  It writes the sentence under the rule that governs
   (`rule_tags.py pairs --unstated`), which also puts the pair in the walk's queue.
4. **Two rules answer differently** for one program.  That is a conflict for the owner, filed
   with both readings.

A rule that only describes what the code already does, with no program that could tell it from
another reading, is not owed.  A new rule follows DESIGN_DECISIONS_RULES.md when it settles a
choice, and it is the owner's call when it changes a decision.

**Does the family need more features?**  A feature is a candidate when an outside idiom, or a
neighbour's form, has no natural loft spelling and the evidence says it is wanted: a workaround
in a consumer's or library's code, a gotcha in their loft notes, an issue, or an absence that
passes the three conditions of STABILITY_METHOD.md § The feature crossing pass.  Each candidate
is recorded with its layer (semantic, representation or cost), what it would cost, what it would
break, and the evidence.  **This plan builds no feature.**  It records the candidate and the
owner decides: a feature the owner takes becomes its own plan, which runs its own crossing pass
before it closes.  A candidate the evidence does not support is recorded as such, so the next
pass does not raise it again.

The reverse is recorded too: a refusal or a rule that a pass shows nothing needs, or a bar row
whose FAIL is stale.

## Feature & docs check — every pass

The catalogue and the user docs make claims about each feature, and nothing runs most of them:
a catalogue issue's FIRST ```` ```loft ```` fence becomes a test (`tests/docs/features/`), and
its limitations, its "works with …" and its "not yet" are prose.  @PLN231 found many of those
claims contradicting what its passes had just measured.  So every pass, before it closes,
reads every claim about its family and runs each one:

1. **Collect the claims.**  The family's `@F` issues in
   [`loft-lang/features`](https://github.com/loft-lang/features/issues) (title, body, every
   example and every limitation); the `LOFT_*.md` page the feature lives on and `LOFT.md`'s
   index line; `STDLIB.md`, `INTERFACES.md`, `CAVEATS.md` and `DIAGNOSTICS.md` where they name
   it; the `loft-write` skill (its traps, its known bugs, its error table); `tests/docs/*.loft`
   and `00-vs-rust.html` / `tests/comparisons/`; the bars' rows; the CHANGELOG entry that
   introduced it.
2. **Run each as a probe** in the pass's probe directory, both backends, with its expected
   answer written first: an example must print what the text says, a limitation must still be
   refused or wrong in the way the text says, a "works with X" must work with X.
3. **Classify** each claim: *holds* · *stale* (a limitation the language has lifted, an
   example that no longer compiles as written) · *wrong* (it never held, or holds only in one
   order, on one backend, under one width) · *missing* (the pass measured behaviour no doc
   states — a refusal, an interaction, an edge).
4. **Fix the doc in the same pass**, as a defect is fixed.  A catalogue issue is edited on
   GitHub, then `make features-fetch && make features-gen` regenerates its shadow — never edit
   `index/features.json`, `doc/features/` or `tests/docs/features/` by hand (`make
   features-check` fails on that).  A feature the pass shows has no catalogue issue gets one
   (`kind:feature`, its runnable example FIRST).  A limitation that still holds is cited to
   the cell that refuses it (P13's rule), so it fails the day it is lifted.
5. **Record** the count per class in the pass's row (§ Passes), and the claims fixed in the
   commit.  A doc a pass corrected is re-read by the next pass that touches the feature.

A claim the pass cannot settle — two docs disagree and no rule decides — is a rule candidate
(§ Rules and features), not a doc edit.

## Candidates

Seeded from P0 and P1; each pass adds its own.  `C` marks a rule candidate, `F` a feature candidate.
These ids are this plan's own, minted before `C<n>` was reserved for the decision register and
`F<n>` for the feature catalogue ([DESIGN_DECISIONS_RULES.md](../../DESIGN_DECISIONS_RULES.md)):
`C27` here names no register entry, and outside this plan it is written `@PLN236 C27`.  They stay as they are,
since commits and probes link them; a new candidate is `Q28`, `Q29`, … in the same table.

| ID | Pass | Candidate | Evidence | Status |
|---|---|---|---|---|
| C1 | P6 | Rule: what `exit(n)` and `?? exit(n)` mean — the exit code, the releases that run, the order against output | no rule names `exit` (P1); 19 probes on both backends, C, C++, Rust, Python and Java run beside them | **written** (owner took A, 2026-12-16): `(F-Exit)` in calls.md, @C208 — `exit` ends the program at the call, what was written is out, no program code (no `operator drop`) runs after it; guards `tests/exit_codes.rs` and `F-Exit/` |
| C2 | P10 | Rule: what `v.contains(x)` answers — the equality it uses, a nullable element, a `null` argument | no rule (P1) | to write in P10 |
| C3 | P11 | Rule: when naming a library's type, or calling its bare-name function, loads the library | no rule found (P1) | to write in P11 |
| C4 | all | Rule: **a program means the same whatever order its items are declared in** — types, variants, interfaces and functions alike.  `@C168` promises it for functions only, and the formal text cites it only in `(H-Drop)` | 11 lines of `slot_reach.tsv`; two of P0's 30 defects; 17 closed issues where an item declared below its user changed the answer, all fixed as defects (14 `contract:settled`, 3 `silent-wrong`): #1764, #1811, #2278, #2312, #2404, #2450, #2463, #2478, #2497, #2544, #2546, #2547, #2564, #2607, #2679, #2692, #2693 | **taken** (owner, 2026-11-30): `(F-Order)` in calls.md, @C168 amended.  Measured: 44 cells, 42 order-independent on both backends ([c4-declaration-order.md](c4-declaration-order.md)); `D-call-33` ([loft#2717](https://github.com/loft-lang/loft/issues/2717)) and two internal compiler errors of the same class fixed — every cell now order-independent |
| C5 | all | Rules: the compositions of the 16 family rules that name no neighbour | P1 | each pass, for the rules of its family |
| C6 | P5 | **Rule conflict — the owner's call.**  Does `x as text` mean `x.to_text()`?  `formal/operators.md` `(Op-Conv)` and `formal/interfaces.md` `(G-Sat-Print)` say yes; @F5 and @F124 say it is refused (*"write `"{x}"`"*), and both backends refuse it, in a generic too.  Either the rules win and the cast is built, or the refusal is a decision and the three formal sentences change | P1c: `docs-check/a2/p03a`, `p03b`; a generic `show<T>(x: T) -> text { x as text }` | **settled** (owner, 2026-11-30): `x as text` is the canonical shorthand for `"{x}"`.  Built as one lowering with the format hole (`Parser::format_as_text`, IR byte-identical); the nullness refusal skips it (a formatted text is never null).  Follow-up question from the owner: is `to_text` needed outside generics? (§ p1c-catalogue.md) |
| C7 | P6 | **Rule conflict — the owner's call.**  Under `--production` a failed `assert(x != null)` or `x!` does not stop the program, so a value typed non-null holds null after it.  `(N-Guard)` says assert is checked in every build and `(N-Present)` says `x!` halts; STDLIB.md says `--production` demotes both to a log entry.  Either production halts on them, or the rules name `--production` and narrowing does not hold there | P1c: `a3/p31_assert_production.loft`, `a3/p06_present_production.loft` | **settled** (owner, 2026-11-30): keep @C66 — the check can fail; testing stops, production reports and goes on.  The rules said more than the behaviour: `(N-Guard)`, `(N-Present)`, `(E-Assert)` and @C66 now say so, guarded by `production_mode_logs_and_continues_on_both_backends` (narrowing assert, `x!`) |
| C8 | P7 | **Rule wording — the owner's call.**  `(M-Total)`'s `total(V{f…}) = true iff every field sub-pattern is total` reads, at a nested field position, as if arms that together cover a nested enum count; the compiler counts a variant only through one total arm (sound, conservative; OCAML_BAR C6).  Either the formula says so, or nested coverage is built (a feature) | P1c: `a3/o_c6_*` | **settled** (owner, 2026-11-30): the rule says what the compiler does — at a field position a variant sub-pattern is never total (one-variant enum included), a struct sub-pattern is total iff its fields are, and coverage spread over arms is not counted; the formula as written would have admitted a match with a hole.  Suite: `M-Total/nested-variant-patterns-do-not-cover-their-variant-refused.loft`, `…/a-nested-pattern-beside-a-total-arm-covers-the-variant.loft`.  Nested coverage as a feature: F3 |
| C9 | P5 | **Retire the method spelling of every operator definition — measured first (owner).**  `x.to_text()` is a third way to say `x as text`; `(Op-Name)` keeps the method spelling for every operator.  Measured over the stdlib, the self-hosted compiler, the eight library repos, the dogfood programs, tests, suite and docs (370 `operator` definitions; real-code calls by name): **true duplicates** — `plus`, `minus`, `times`, `divided_by`, `remainder`, `negate`, `to_<t>`, `to_text` — have 8 calls in real code (4 `to_text` in the stdlib's `assert_eq`/`assert_ne`, 4 `minus`/`negate` in `time`'s own tests) and ~48 in tests and the suite.  **Not duplicates** — `compare` answers an `Ordering`, which no operator spelling gives (the stdlib's `Release` and `time` build lexicographic orders with `.compare(…).then(…)`, on `integer` too), and `next` takes ONE item (`req = srv.next()` in the `server` library's examples ×10, `Lines` in `lib/process`), which `for` cannot | survey in the session's `scratchpad/opm/` | **taken** (owner, 2026-11-30): named definitions, reached only through their form, in a namespace of their own; `a <=> b` for the `Ordering`; a plain method for taking one item.  § C9 below |
| C10 | P9 | **The shared cursor — the owner's paradigm.**  One cursor a loop walks and any function handed it takes parts of (`-abc`, `--file <name>`, a token stream, lines, bytes); every holder sees one position | 13 probes, both backends: works over coroutines end to end; `for` over a struct cursor walks a copy and answers wrong silently; no step form for a program's own cursor or in a generic; no lookahead; no source hands out a cursor ([c10-shared-cursor.md](c10-shared-cursor.md)) | **owner: go** (2026-11-30).  **All layers + C10 J..I built** (`tuxedo-loft4`, `iteration.md` `OPEN: 0`, [c10-iterator-issues.md](c10-iterator-issues.md)): L1 + L2 (`for` steps in place, `next(c)` / `c.next()`, `&iterator<T>`, `(I-Cursor)`), L3 (`peek(c)`, `c#last` / `x#last`, `(I-Peek)`), L4 + F + H + L6d (`x as iterator<T>` over vectors, slices, `rev`, ranges `(a..b)` / `(a..=b)` / `(a..)`, plain enums & variant ranges, text & text slices, `operator next`, and keyed collections), L6 + E + I (`iterator<T[#count, #index, #last, #break, #remove]>`, `it#index` / `it#next`, `it#remove`, `(I-Keep)`, `(I-Remove)`), L7 (`c#break`, `(I-Break)`), G (text-slice `#index` / `#next` in `t`, `(I-Text)`), and walk-mutation rules A/B/C/D/J (`(I-Position)`, `(R-WalkPlain)`, `(I-Replace)`, `(I-Item)`, `(I-Snapshot)`, `(G-Arg-Rebind)` — closing `D-iter-20`..`D-iter-24`, loft#2721–loft#2725) |
| C11 | P9 | **One text rendering; a type's own wins everywhere — the owner's ruling.**  A type's `operator to_text` wins at the top level (`"{m}"`, `as text`, a generic) and loses nested (a vector element, a struct field, a variant's field render the default); the `Printable` bound admits a function value the formatter cannot print | measured 2026-11-30, both backends ([c11-one-rendering.md](c11-one-rendering.md)) | **owner: the override wins everywhere** (2026-11-30).  **Built** (@C177, `(F-Mode)`): DISPLAY renders the override at every depth on both backends, DATA (`:j`) never; the bound admits what the formatter renders.  A width on an overridden type (`{m:5}`): not open — `(F-Spec)` answers it and the build matches (cells `w1`–`w4`, both backends) |
| C12 | P3 | **A link to an element across the growth of its container — the owner's call.**  Today an address, so growth is refused; with P3-R1 the one call that runs through the stored-back copy (`f(v[i], v)`, the callee grows `v` and replaces the element) is refused too.  Four alternatives, validated: refuse; the compiler writes the index form; a wider `&Rec`; a link that follows its element (declined in @PLN130) | the index form by hand is right on both backends in every case tried and costs nothing measurable (487 ms against 505 by address, a hundred million accesses); the refusal would add an error to a running call; existing code with the shape: tests and probes of the rule only | **answered by C13**: growth is a move the link follows; the index form (X2) is its compile-time half — [§ C12](#c12--a-link-to-an-element-across-growth-the-owners-call) |
| C13 | P3 | **A link follows its element — the owner's direction (2026-12-03).**  An insert, a removal or growth before the element a link names leaves the link on that element, as a walk's place already is `(I-Position)`; where the compiler proves the vector unaltered, the code is today's | the walk's table holds in 10 probes; a registered step costs 5.3 ns against 1.0 ns, and 54 of 2,607 walks in the self-hosted compiler are registered; the fix-up at the move is right by hand in 6 cells; every link that compiles today is already proved | **built** — growth (@C191), a callee's growth and moves (@C193), a walk's moves (@C190, step 4), inserts and removals in the bind's block, an arm or a loop under it, every move after the bind, and a link to a record, vector or text field or a text element; `c10h` stays refused by ruling ([p3-field-links.md](p3-field-links.md) K6) — [§ C13](#c13--a-link-follows-its-element-the-owners-direction) |
| C14 | P3 | **A link whose own element is removed — ruled (owner, 2026-12-03): the variable names the removed object.**  It can be observed and changed; the changes land nowhere unless it is added again before its scope ends.  The alternatives weighed: a halt, refusing the removal, an absent link | the ruling is the only column that breaks no program running today and it turns three lost writes right; its seven probes are right today on both backends, the store records silent; a halt would stop three programs that run | **ruled and built** with C13 step 5: the link names a kept copy the frame owns — [§ C14](#c14--a-link-whose-own-element-is-removed-ruled) |
| C15 | P3 | **Two `&` arguments, one inside the other — ruled (owner, 2026-12-03): refused when the callee writes the outer whole.**  `zap(t.left, t.left.left)` is accepted today; when the callee ends the outer, a write through the inner is dropped, lands on another node or crashes (P3-D4).  A callee the call cannot see is taken to write it | the callee's fact exists and is transitive; in one frame the rule answers every shape (7 probes); the ruling costs two shapes that run right today; no call in 5,037 files hands nested tree places, and none outside a test hands any | **ruled and built** (`@C184`, P3-D4) — [§ C15](#c15--two--arguments-one-inside-the-other-ruled) |
| C16 | P3 | **The step and the unlink on a list differ by one `&` — ruled: removal is a word, the spelling refused.**  `slot = &slot.next` walks, `slot = slot.next` removes; on a list the slip is silent and is the same loop as an intended program (a search walk one `&` short is "remove the leading run").  Four alternatives: the docs; an advice on two shapes; a warning on every unlink in a loop; removal gets its own word, `slot#remove` | four slips silent on both backends, each deleting nodes; 40 loops move a link in 5,037 files, all tests; the call form of an intended unlink is right in five shapes; `slot#remove` is free on a link | **ruled and built** (owner, 2026-12-07; `@C192`): `slot#remove` on a list link, and `slot = slot.next` through it refused everywhere — [§ C16](p3-field-links.md#c16--the-step-and-the-unlink-on-a-list-ruled-built) |
| C17 | P4 | **A record update whose base ends there — not a decision: the answers are the same, so the code is the fast one (owner, 2026-12-03).**  `T { f: e, ..base }` is a copy by rule.  Three idioms end their base at the update and pay the copy for nothing: the self-update (two copies), the reducer `s = step(s)` (one a step), the persistent insert (the tree at every insert — quadratic).  Six alternatives: by design; an advice; in place in a frame; in place across a call; shared nodes counted at run time; the update consumes its base | 12 use cases right on three configurations and 5 in-place forms by hand answering the same; 2,797 ms against 1 ms for 4,000 keys; 116 updates in 7,012 files, 14 in working code, 13 of them keeping their base; a hook type already moves its base | **work for the builder**: in place in a frame and across a call, wherever the compiler proves the base ends at the update and no named field writes it; the copy otherwise — [§ C17](#c17--a-record-update-whose-base-ends-there-the-fast-code-no-decision); **built**: in a frame (U3) and across a call (U4, `@FR-R-Rebind`) for every shape the rule admits; `s04` as written keeps its copy (within noise, `cost/t14`) and `s07` is outside the rule; U1's sentence is in the struct page |
| C18 | P3 | **One shape per place, no kind at run time — the owner's direction (2026-12-03).**  A link to a list or tree node is right from a field and wrong from every root, because a parameter tells a variable from a field by a tag read at run time, a local link has the kind fixed at compile time, and a record stored in line has neither.  Direction: fix the shape of the PLACE at compile time, by type, so a link has one kind and the tag goes | the tagged cell is read three times a loop turn in the emitted C; the head node written by hand is right in 500 of 500 matrix cells on both backends; 167 of the 171 failing root cells are at a place whose link holds no kind | **built** — steps 3 (@C183), 4 (@C185), 5, 5b and 5c, with the defects they close fixed: P3-D1, D2, D3, D5, D10, D12 and G1 (`k18`–`k32` on both backends) — [§ C18](#c18--one-shape-per-place-no-kind-at-run-time-the-owners-direction) |
| C19 | P5 | **What a value struct is at a call — ruled.**  It is a value where it is bound and a link where it is passed: a callee that writes a field of a plain value-struct parameter writes the caller's local, element or field, so `s = a + b` can change both operands, while a tuple and a text are values at a call.  The other channel is closed: `&` to a value-struct element or field writes a copy (P5-D2).  A: today's link (@F95, `tests/scripts/947`); B: a value, as a tuple is — the callee's write stays in the callee, `&` is the only link; C: the write refused | `value/v01`–`v06`, `design/a02`; three value-struct types in working code (`DateTime`, `Duration`, the self-hosted interpreter's `Pos`); of at least 178 functions that take one, 1 writes it (the cell pinning today's answer); `(R-ValueLocal)` is gated on the callee's write set because the parameter is a view | **ruled B (P5-R1, owner, 2026-12-07): a value struct is a value everywhere** — a plain struct, vector and collection parameter untouched.  `everywhere/`: 12 positions, 8 as ruled on `main` at `405faba78`; not yet: a written parameter, a written `self`, a second route during the call, a read-only capture.  It changes a documented surface on purpose and needs P5-D2 fixed first — [p5-user-operators.md § P5-R1](p5-user-operators.md#a-value-struct-at-a-call--ruled-p5-r1) |
| C20 | P5 | **An operator's operands are `const`** (`next` excepted).  On a plain struct an operator may write its operand and `s = a + b` changes `a`; no working operator does.  The operator that writes and answers its left operand is today's only linear accumulator (`path += p`: 4 ms against 158 for 16,000 on the interpreter), and `c = b + 1` then changes `b` | `design/a01`, `a03`–`a08`; `cost/t03`, `t04`; a scan of 714 operator bodies | **ruled A (P5-R3, owner, 2026-12-09), built in this order** (re-run after C24-R1: B then answers by the other operand; C admits a body that means two things): C17's form across a call widened to a literal holding the parameter whole and to a bind of it written and answered (no decision — the answers are the same), then the rule — [§ P5-Q2](p5-user-operators.md#an-operators-operands-p5-q2) |
| C21 | P5 | **A plain enum given its own `operator compare` has two orders — ruled; it changes one clause of F4.**  F4 (owner: allow the order on enums; not built on `main` at `405faba78`) recommended that *a program's own `operator compare` on its enum still wins*.  Measured: with the operator, `<`, `sort` and `min_of` follow it, and a `sorted`, an `index` and a walk follow the declaration — `(Op-Back)` against `(Op-EnumNum)`.  E1: the declaration is the order, the operator on a plain enum is refused; E2: the operator wins in keyed collections too (a call at every key comparison, and the walk still differs); E3: F4's clause as written | `design/b01`–`b09`, `cost/t05` | **ruled E1 (P5-R2, owner, 2026-12-07): the declaration is the order** — a plain enum meets `Ordered` by it and its own `operator compare` is refused; an enum with fields keeps its operator, a plain enum every other operator.  Built on `tuxedo-loft2` (`@C204`) — [§ P5-R2](p5-user-operators.md#a-plain-enums-order--ruled-p5-r2) |
| C22 | P17 | **What a captured name is — ruled.**  A write to a captured name meant four things by the kind of value, and the formal chapter, the user docs and the build gave three answers for a written scalar.  Three rules: one variable; taken at the build and a link when written; the chapter as written | `capture_matrix.py`: 16 kinds × 12 orders of reads and writes, 171 cells on each of five configurations; 105 cells | **ruled B (P17-R1, owner, 2026-12-08): a written capture is a link** — a name the closure only reads is taken at the build as an argument is; not built for a tuple, an enum with fields, a function value, an absent record, a rebound record and a captured parameter (52 of the 171 cells) — [p17-closures.md](p17-closures.md#what-a-captured-name-is--ruled-p17-r1) |
| C23 | owner | **A definition the compiler calls by its name.**  Three families are still a plain `fn` with a fixed name where five are `operator`: `OpDrop`, `OpCopy`, and `lit` with `hole_<kind>`.  The hook is callable by name; on a vector's elements every hook then runs twice and nothing says so.  Beside it, a program can write the compiler's own names: `OpAdd(1, 2)` answers, a variable `__work_1` prints the wrong value | [probes/c23-named-hooks/](probes/c23-named-hooks/): 63 cells on the interpreter and `--native`; the messages of the plan's 1,799 probe programs | **Ruled 2026-12-09 (C23-R1, C23-R2): no `operator` definition is called by name, and `main` is the only function name the language gives a meaning** (a program's `fn parallel_mine` has an argument rewritten today), so the hooks become `operator` definitions; open: the step of a cursor, a call by C10 — `#next` is taken (a text's byte offset and a file's position, 228 uses); ruled C23-R9 after a comparison with other languages (nine run, six read: `next` is the step in all that have one but C++ and Lua; none uses it for a position): the step `c#next`, the position `#after`, in two releases — the first refuses `#next` on a text and a `File`, so a text cursor's offset in a format string is refused instead of silently stepping.  Ruled (C23-R4): no spelling is the language's — `__` and `Op` are nothing special, what the language defines stays out of the namespace.  Ruled C23-R6: a program sees the stdlib's `pub` items only, as it does a library's, filtered where a written name is resolved (the compiler's 1,330 lookups untouched; guard built; ruled C23-R8: the self-hosted compiler's four calls use the `pub` surface).  Ruled C23-R7: what the compiler makes is not found by a name a program writes — the kind of a name in its Rust type, two tables (not entering it fails: the name is a compiler variable's identity across the two passes) (`#` is no barrier: `x#index = 2` is accepted, and `v[x#index]` then holds null in a plain `integer`; ruled C23-R5: a loop word is read, never written), so `_e` stops binding as a view where `e` copies  `test_…`: ruled C23-R10, a `#test` mark on the definition (the name then means nothing); found C23-D1, a program without `main` runs different functions on the two backends; `#index` on a `File` loop variable answers the File's offset, not `(I-Index)`'s position (`hash-words/h04`, both backends): ruled C23-R11: a File's last-read start is `f#offset`, so `#index` is the loop's alone, as `#next` became `#after` — [c23-named-hooks.md](c23-named-hooks.md), [c23-internal-names.md](c23-internal-names.md) |
| C24 | P15 | **A struct or vector operand of an operator: its contents, or its store?**  `(E-Left)` says an operand's value is its contents; an operator on a struct or vector is a function, whose parameters share the store (`(F-ParamHeap)`).  `v == w(v)` and a program's `p + w(p)` see the later write; a tuple, a literal, a format string and `v[w(v)]` do not | `alias/b05`–`b07`, `b12`–`b15`, the order matrix; main @ 3a1ff6f65 | **ruled C24-R1 (owner, 2026-12-09): A, an operator's operand is a value** — the copy only where a later operand can write it, decided at compile time, as text and the index form already get; B (an operator is a call) and C (refuse the statement) run beside it — [p15-evaluation-order.md](p15-evaluation-order.md#the-question--is-a-struct-or-vector-operand-its-contents-or-its-store) |
| C25 | P5 | **A number on the left (P5-F1).**  `v * 2.0` has a spelling, `2.0 * v` and `10.0 - v` none: `(Op-Left)` asks the left type and `(Op-Home)` refuses an operator on `float`.  A as now; B a built-in `self` where the other operand is a type of this source (the exception `(Op-Conv)` has); C commute; D ask the right operand | `design/c01`–`c05`, both backends; Rust, C++, Python, Ruby run (`langs/`), C#, Kotlin, Swift, Lua read; no consumer defines an operator | **ruled B (C25, owner, 2026-12-09)** — built (`@C206`, [p5-user-operators.md § The re-run](p5-user-operators.md#the-re-run-on-the-builds)); the lookup by pair exists (`c04`), nothing running changes, C# states B's rule word for word; building it is the builder's pacing: [p5-user-operators.md](p5-user-operators.md#a-number-on-the-left-p5-f1) |
| C26 | P5 | **A conversion at 32 bits (P5-D4).**  In a `#width 32` file `operator to_integer(self) -> integer` and `to_i64` are refused and `k as integer` finds no conversion; `to_integer` written `-> i64` and reached by `as i64` works, a 64-bit library's included: the build names a conversion for the 64-bit type it answers (`(Op-Conv)`), where `(W-Name)` reads `integer` as the file's i32.  B as built; B+ B and `as integer` converts then narrows, as `(W-Name)` says of a float; N the file's integer; I `i64` its own `to_` name | `width/w01`–`w07`, both backends; 1 numeric conversion defined anywhere (`time`, no `width32` claim) | **ruled B+ (C26, owner, 2026-12-09); built through `(I-Narrow)` (owner, 2026-12-11)** — one definition serves both widths, no working program changes; N breaks `w04`/`w05`, I gives one type two names — [§ A conversion at 32 bits](p5-user-operators.md#a-conversion-at-32-bits-p5-d4--ruled-c26-b) |
| C27 | owner | **A width a type reads.**  Raised beside C23, outside it: `{t:#}` already reaches a type's `operator to_text(self, spec)` as `"#"`, but a width never does — `{t:80}` hands it `""` and pads, a variable width arrives as the text `"w"`.  A as now; B the type owns the whole spec, width included (Python); C a third parameter `width: integer` with the padding kept (Rust, Go, Java).  A size is not a spec in any language: `"{len(t)} rows"` | `c27-format-width/f01`–`f10`, both backends; Rust, Go, Java, Python run | DONE (owner took C + E, 2026-12-16) — `to_text(self, spec, width)` receives the hole's width (digits or an integer variable, `0` for none) and the language still pads; a multi-line text pads as a block (`(F-Spec-Block)`, a table padded after moved only its first line); a type has one `operator to_text` (`(F-Spec-One)`, `f06`); a generic instance hands the spec on (`f05` fixed); `.P` cuts a text.  Suite cells under `F-Spec`, `F-Spec-Block`, `F-Spec-One` — [c27-format-width.md](c27-format-width.md) § Built |
| Q28 | quiet answers | **A default reads only what is written.**  `(F-Default-Field)` fills defaults in declaration order with `$` "the record as it stands", so `a: integer = $.b + 1` beside `b: integer = 2` is 1 with `b` below and 3 with `b` above or supplied; the unwritten field reads 0 (a present 0 in an `integer?`), empty, or a null inside a non-null `text` or enum.  The parameter's twin is refused (`(F-Default)`).  A as now; B a default reads a field above it or one with no default, anything else refused where declared; C defaults run in the order they read each other | `quiet-answers/d01`–`d04`, both backends; `default_census.py`: 10,686 structs, no program changes under B | **ruled B, built** (2026-12-22): through computed fields and a whole `$` too; cells under `F-Default-Field` ([quiet-answers.md § Q28](quiet-answers.md#q28--a-default-reads-a-field-its-own-default-has-not-filled)) |
| Q29 | quiet answers | **An enum is a number only where `as integer` says so.**  `(C-Var)`'s parenthesis makes a plain enum its variant number (from 1) at an integer argument, `k + 1`, `k < 3`, an annotated local, a field, `v[k]`, a range bound — while `k == 2`, a float slot and an inferred local refuse it; `names[k]` over a table of one row a variant reads the second row first and null last.  A as now; B `as integer` everywhere, the order between two values of one enum kept; C taken at a store, refused at an operator | `quiet-answers/e01`–`e06`, both backends; `q29_census_agg.py`: 495 sites in 5,226 programs, 478 an operator over one enum, 6 to change, all in three suite cells; B and C run behind a switch | **ruled B, built** (2026-12-22): every refusal names `as integer`; cells under `Op-EnumNum` ([quiet-answers.md § Q29](quiet-answers.md#q29--a-plain-enum-is-a-number-where-an-integer-is-expected)) |
| Q30 | quiet answers | **A missing value passes every "less than" test.**  `(E-NullArg)` orders null lowest, on purpose and alike for every ordered type: a person with no age is `< 18`, and `big + 1 < 3` and `7 / 0 < 3` are true, since `(E-Uncomp)` makes both null.  A as now; B an ordering with a null operand is false both ways; C A's meaning and a warning at an ordering operator with a `τ?` operand, as `(N-Store)` and ruling W warn | `quiet-answers/n01`, `n02`, both backends; `q30_census`: 192 of 26,914 orderings, 77 outside tests of null | **C, ruled 2026-12-22 and built**: `ordering-of-a-nullable`; cell `operational/E-NullArg/an-ordering-with-a-nullable-operand-warns`; the 30 in-tree sites discharged, the standard library's sorts through `null_first_less` ([quiet-answers.md § Q30](quiet-answers.md#q30--a-missing-value-passes-every-less-than-test)) |
| Q31 | quiet answers | **A lambda that calls the name it is assigned to.**  Refused while the name is unbound (P17-G2); bound once before, `fact = fn(n) { … fact(n - 1) }` calls the old value: `fact(5)` is 0 and `fib(10)` is 0, silently, on both backends, and the same line wraps a previous `log`.  A as now; B the name is the function being defined; C refuse the shape, bound or not | `quiet-answers/r01`–`r03`; 2,061 lambdas, none calls its own name | **ruled C, built** (2026-12-22): `(L-CapSelf)`; cells under `closures/L-CapSelf` ([quiet-answers.md § Q31](quiet-answers.md#q31--a-lambda-that-calls-the-name-it-is-assigned-to)) |
| Q32 | quiet answers | **A lambda assigned to a field that it calls.**  `(L-CapSelf)` refuses the shape for a local; on a field, `h.f = fn(n) { … h.f(n - 1) }` recurses (the record is shared, `(L-CapHeap)`), as in Python, and a wrapper written so recurses too.  A as now, B refuse it too, C read the field as at the build | `quiet-answers/s01`; 111 field lambdas, none calls its field | **ruled A, built** (2026-12-23): `(L-CapSelf)` says a field is no name; cell under `closures/L-CapSelf`; the holder leak beside it fixed (`(L-CapOwn)`, cell under `closures/L-CapOwn`) ([quiet-answers.md § Q32](quiet-answers.md#q32--a-lambda-assigned-to-a-field-that-it-calls)) |
| F1 | P2 | Classify OCAML_BAR A5: a generic recursive enum still needs `reference<Tree<T>>`, or `(T-Recursive)`'s out-of-line field now covers it | the bar row predates `T-Recursive` | **classified** (P2): it needs none; the bar's row is stale ([p2-recursive-types.md](p2-recursive-types.md)) |
| F2 | P7 | Classify OCAML_BAR C6 (exhaustiveness through nesting, PARTIAL): `(M-Total)` defines totality through nested field patterns, so the PARTIAL is a defect or a deviation rather than a missing feature | the bar row, `(M-Total)` | **classified**: a rule wording defect, settled with C8 (the compiler was sound) |
| F3 | P7 | Feature: nested exhaustiveness (OCaml's and Rust's pattern-matrix check) — accept arms that cover a variant together, and name the exact hole | measured 2026-11-30: of all the stdlib, self-hosted compiler, library and dogfood code, 4 matches nest a variant or literal sub-pattern, and none would drop its catch-all with nested coverage (2 nest a literal, 1 is a cursor match, 1 keeps `_` for other variants); no consumer note or issue asks for it | **not supported by evidence** — reopen on a consumer workaround or gotcha |
| F4 | C9 | Gap: a plain enum orders by `<` (declaration order) but has no `operator compare`, so it is not `Ordered`: `A <=> B`, `v.sort()`, `max_of` and a `<T: Ordered>` generic refuse it ([probes/enum-order/](probes/enum-order/)) | measured 2026-11-30, both backends: `<` `<=` `>` answer (`true false true`); `<=>`, `sort`, `max_of`, `lo<T: Ordered>` refused; an enum's own `operator compare` works and drives its `<` too; a struct-enum refuses `<`, naming the VARIANT in its cure (`other: Line`, meant `S`); a null enum compares below every value (`null < Blue` is `true`) | **owner: allow `<=>` on enums.**  Recommended: every plain enum gets the ordinal `compare` the order forms already use — `<=>`, `sort`, `max_of` and `Ordered` follow, a program's own `operator compare` on its enum still wins (**replaced by P5-R2, owner, 2026-12-07: the declaration is the order, and that operator is refused — C21**); a struct-enum stays explicit (an order across variants with fields is the program's), its cure naming the enum; the null comparison read against the rules first |
| F5 | C10 | Gap (owner's question): walking an enum's values.  `for c in Color` is refused ("Unknown in expression type Color"), `Color#variants` is a syntax error; a RANGE of variants walks them on the interpreter (`Red..=Blue`, `Red..Blue`, `rev(…)`, `#count` / `#first` right) and the C backend refuses it ("does not carry this program yet: an enum value expected, a Int found") — a backend disagreement (@C170) behind a feature no doc states; an open `Green..` and a struct-enum range fail with an unrelated operator message; reflection lists the variants as data (`type_of(Red).variants`) ([probes/enum-walk/](probes/enum-walk/)) | measured 2026-11-30 | **built (owner: go, 2026-11-30)** — `for c in Color` and every range of variants on both backends, `(I-Enum)`; fielded variants and a range across two enums refused.  Found and fixed: `i as Color` ran on the interpreter only (the cast was called with a surplus type operand the C backend refused), and an integer numbering no variant gave a value that printed `null` and was not null (SIGSEGV natively) — now `null`, `(Op-EnumNum)`.  Suite: `iteration/I-Enum/` (2), `operators/Op-EnumNum/`, each failing on 5e6c8404b0.  Owed at merge: @F13 / @F28 |
| F6 | P10 | Gap: `"{s}"` over a `sorted<T[k]>`, `index<T[k]>` or `hash<T[k]>` is refused ("Cannot format type sorted<B[key]>"), where a vector formats and `(Op-Conv)` / C6 say every value that is not a text formats.  Found by D7's matrix (`r4`, `u4`), with and without a library | measured 2026-12-03 on installed main 2026.11.20261130 and here, interpreter: the same refusal for a local, a returned value and an `index` | **fixed** (2026-12-03): all five keyed kinds render held anywhere, as their field form did, under every spec a vector takes, and satisfy `Printable` — `(F-Render)` gains the row, `(G-Sat-Print)` the kind.  Suite: `formatting/F-Render/a-keyed-collection-renders-as-the-list-of-its-records.loft`, `interfaces/G-Sat-Print/a-keyed-collection-is-printable.loft`, each failing on 9b4bfd893d; `the-bound-admits-what-the-formatter-renders` moves its hash from refused to rendered |
| F7 | D5 | Candidate (owner's question, 2026-12-02): carry a tuple with a text member by value, as a scalar tuple is.  A heap tuple return is boxed into a `__tuple<…>` record so it reuses the struct return's copy-out (`@FR-F-Ret`) | measured 2026-12-03 ([f7-tuple-by-value.md](f7-tuple-by-value.md)): ~450 lines and 15 decision sites exist only for the boxed return, 16 issues sat there (5 silent-wrong); `--ship` pays 32 ns a call against a struct's 2 ns because `@FR-R-Transient` declines tuples (two named declines), not because of the box; locals are sound by value (8 cases, both backends, no leak); the risk is the ownership handover at the return | (1) R-Transient for tuple returns **fixed** (projection 37 → 3 ns, destructure 32 → 9 ns on `--ship`; guards in f7-tuple-by-value.md); (2) by-value returns for every tuple — not an owner decision: the answers are the same under `(F-Ret)`, so the fast code is the builder's; the risk to watch is the ownership handover at the return |
| F8 | P6 | Gap: narrowing by ELIMINATION.  After `if s is Square \| Dot { return … }`, or in that `if`'s `else`, `s` can only be `Circle`, yet `s as Circle` warns `variant-cast-default`; @F30 says it does not.  (N-Guard) narrows a variant test to the set it NAMES, and `assume_condition` records a variant fact only where the test holds | measured 2026-12-03 on main 0526fcd0e2 and here, both backends: five forms, all warn ([probes/p1c-loft4/elimination/](probes/p1c-loft4/elimination/)) | **settled** (owner, 2026-12-03): keep (N-Guard) — a variant test narrows to the variants it names — and drop the @F30 clause, done.  Elimination would be sound only for a non-null subject (`null` passes `is Square \| Dot` too), and no program in the suite, the repo or the three games writes it (8 `is A \| B` tests, none a diverging guard); `if s is not Circle { return … }` is the same length and names the variant kept.  Revisit when a real program meets the warning this way |

## C9 — an operator definition is reached only through its form (M)

The owner's ruling: one spelling per operation, and a program keeps the names.  Today `operator
plus` on a type is keyed as the ordinary method `plus` (`Data::mangle_method`), so `a.plus(b)`
duplicates `a + b` and a program cannot define its own `fn plus` on a type that has the
operator — on `integer` for everyone, since the stdlib defines it there.  Compared with other
languages (Kotlin is loft's model; C# alone makes an operator uncallable; Python, Lua and D keep
operator names out of the user's namespace; C++20, Ruby and PHP spell the three-way comparison
`<=>`), the design keeps the readable named definitions @PLN182 chose and changes their key:

```loft
operator plus(self: Money, o: Money) -> Money { … }    // keyed `#plus`: a + b only
operator compare(self: Money, o: Money) -> Ordering { self.cents <=> o.cents }
fn plus(a: integer, b: integer) -> integer { a + b }   // allowed: `plus` is a name again
o = a <=> b;                                           // the Ordering, as a form
// a.plus(b) — error: `plus` is an `operator` definition and is not called by name — write `a + b`
```

Steps, each able to fail on its own:

1. **Probe (XS)** — ✅ **the premise holds** (2026-11-30, [probes/c9-step1/](probes/c9-step1/)).
   With `plus` keyed `#plus`, on both backends: `a + b`, `+=`, the stdlib's `sum` over `integer`
   and over a user type, a generic `<T: Addable>` at both, and a user interface's `operator plus`
   member all resolve (`p1.loft`: `V9 V12 6 V12 9 V5 7`); a program's own `fn plus(a: integer,
   b: integer)` and a plain `plus` method compile and run (`p2.loft`: `5 7`); `a.plus(a)` reaches
   no operator (`p3.loft`).  The lookups that had to move to the key: registration
   (`parse_function`, an interface's `operator` member), `Data::find_op_method`, the overload-set
   name in `operator_member`, and `Data::operator_member_with` (bound satisfaction); `bounds.rs`
   compares form names without the `#`.  The parser test subject: 1048 of 1054, the six failures
   all `x.to_text()` calls (step 4) or the `(Op-Mark)` message below; the operator and interface
   chapters: every failure a call by name (step 4) or the leak below.  The probe is
   `op-key-probe.patch` there (with the call-by-name refusal), reversed out of the tree.
2. **The key for every form** — ✅ built (2026-11-30, local commits on `tuxedo-loft2`).  Every
   form site asks `Data::op_key` (`#<form>`): `operators.rs` (binary, unary, `as`), `bounds.rs`
   (stubs, aliases — `is_operator_alias` compared `plus` with `#plus` and took the alias for a
   second requirement), `collections.rs` / `control.rs` (`next`), `objects.rs` /
   `generics.rs` / `monomorph.rs` (`to_text`, `Data::TO_TEXT_KEY`), `operator_member_with`
   (its `compare` test had to keep the written name).  A by-name call is refused naming the
   form (`Parser::operator_called_by_name`) at the method call, the free call and the bound,
   and then typed as the operator's call, so nothing cascades.  Diagnostics name the form:
   `display_name`, the call-argument messages, the bound messages, the stdlib-clash message.
   Every hint a plain method gave survives by a second lookup of the plain name
   (`find_plain_method`): `(Op-Mark)` for `+ - < for "{x}" as`, `(Op-Iface)`, and
   `(G-Sat-Print)`'s plain-`to_text` exclusion, which otherwise passed the type as
   structurally printable (a silent change of meaning the `Op-Iface` and `Op-Fold` cells
   caught).  Probes: all eleven forms on both backends, the names free beside the operators, an
   operator inherited through a superinterface (@PLN231 W8).
3. **`a <=> b`** — ✅ built.  One token in `lexer.rs` (`<=` extended by `>`), at comparison
   precedence, not chaining; `Parser::three_way_compare`: the program's member as `<` finds it,
   the stdlib's on a built-in type, the bound's stub in a generic.  Refusals name `<=>`, not
   `<` (`operator_compare` takes the written operator, which also fixed `a > b` naming `<`).
   The C runtime's and the self-hosted lexers (`loft_lex.h`, `selfhost/src/lex.loft`) number
   token kinds by position and do not have it yet: @PLN91 ports it; the stdlib does not use
   `<=>` until then.  Found: a plain enum orders by `<` but has no `compare`, so it is not
   `Ordered` and `A <=> B` is refused — older than C9, candidate F4.
4. **Users** — ✅ in this tree; the libraries in flight.  The stdlib (`Release`'s two
   `compare`s by `<`, `assert_eq`'s format holes), loft's tests (the bounded-method tuple and
   first-pass tests keep their subject through a plain interface member, `fn shown`), the
   suite (23 cells; the Op-Name cell that held an operator to be a method became two, every
   new cell failing on 5e6c8404b0 and passing after, both backends; pinned at `20be796`),
   `process` (`read_line`, the one take `operator next` makes), the sqldb fixtures (an
   advancing cursor is a plain `fn next`), and the docs and the skill.  Found on the way,
   fixed: `operator next` answering a non-null `boolean` was admitted and its `for` never
   ended — a two-state `boolean` has no null; the check refused only `void`.  A non-null
   `integer`, `text` or record still ends through its null sentinel (loft#1310, warned).  The published-library sweep: 55
   clean, `time` 0.4.2 a COMPILE-BREAK — loft-libs-game#46 (`time` 0.4.3, `<`/`>` in
   `compare`) and loft-libs-net#41 (`server` 0.8.1 `receive`, `game_protocol` 0.1.9), both
   with auto-merge armed, each compiling on the loft before and after.
5. **The record** — `(Op-Name)`, `(Op-Back)`, `(Op-Order)`, `(Op-Conv)`, `(Op-Shape)`'s
   check; @C176 (amends @PLN182 Q12), cited at its sites, a guard and the rule; CHANGELOG;
   @F124 / @F32 phase 1 (examples valid before and after, the "ordinary method" sentence
   gone).  `time` 0.4.3 is released and in the registry (2026-11-30, registry `461a271`): the
   published-lib sweep is clean, 56 of 56.  `server` 0.8.1 and `game_protocol` 0.1.9 are
   released too (registry `84de031`; both pass the sweep).  **Owed before the PR:** @F124 / @F32 / @F37 phase 2 (`<=>` and "reached only through its form"); the C
   runtime's and the self-hosted lexers' `<=>` (@PLN91); `freeze:broken` on the PR — a
   program that called an operator by name stops compiling.
   The suite's attic (nightly) migrated too: 5982 pass on both backends.  **Red on the
   merged tree before C9** (measured on 5e6c8404b0, a pristine build, not C9's): the attic's
   `a-narrower-pattern-is-the-more-specific-generic` (`g(vector<integer>)` now ambiguous
   between `g<T>(vector<T>)` and `g<T: Printable>(T)` — structural `Printable`, the @PLN231
   merge);
   `width32` (`src/c/loft_reflect.h` 16 → 19 fixed-width lines, the @PLN231 merge),
   `lsp_construct` (@F129's `op:!` key reached by no hover — this plan's P1c issue),
   `decode_structure` (`n_req_op` no longer a root), `n3_use_native` (51 → 46 compiled), six
   `native` sqldb tests ("the element type … is not a type in this program").
## C10 — the shared cursor (recommendation, the owner's call)

The paradigm: one cursor with a shared identity — a loop walks it, and any function handed it
takes one part, several, or descends into one (`-abc`, `--file <name>`, `--size 3 4`, a token
stream handed to a sub-parser, a file's header then its records, a length prefix then its
bytes); afterwards every holder sees the same position.  Measured: it works today over a
coroutine, end to end; the limits are a `for` that copies a struct cursor (a silent wrong
answer), no step form for a program's own cursor or inside a generic, no lookahead, and no
source that hands out a cursor.  The invariant recommended: **a cursor is a place, not a
value** — lifted in five steps, the first a measurement of who relies on the copy.  `next(x)`
for a program's own cursor rests on it (owner): it lands with that rule or not at all.  The loop
attributes follow: `#last` computed when read, a lazy peek on a cursor, and the cursor's own
`#count` / `#last` declared in its type (`iterator<T[#count, #last]>`); a cursor over a keyed
collection in a store is a view of the store and resumes by key.  It covers every iterable
structure, text included (owner): each source's unit, position and `#last` cost are measured.  Design,
evidence and the steps: [c10-shared-cursor.md](c10-shared-cursor.md); probes:
[probes/c10-shared-cursor/](probes/c10-shared-cursor/).

## C18 — one shape per place, no kind at run time (the owner's direction)

The principle is the owner's (2026-12-03): **a kind decided at run time blocks
optimisation**, so a link does not carry one.  What replaces it: every place a link can
name has ONE shape for its type, chosen at compile time, and a link is then one thing.
The measurements, the five alternatives and what each was probed with:
[p3-field-links.md § The first design note,
investigated](p3-field-links.md#the-first-design-note-investigated-where-a-link-keeps-the-kind-of-its-place).

| Step | What changes | Closes | Its guard — red today, green when built |
|---|---|---|---|
| 0 | the link matrix runs as a gate, beside the return matrix and the place matrix | — | `link_matrix.py`, 600 cells; `link_matrix_headnode.py`, 300 cells, green today and to stay so |
| 1 | refusals at once for the silent rows: a re-point of a link bound to a variable, a record stored in line handed to `&` through a function value, a variable handed over as `&Rec` and as a plain parameter in one call | P3-D1, P3-D2, P3-D12 answer wrong without a word until their step lands; a refusal is dropped later at no cost | `link-root/k17`, `alias/q16`, `q17`, `kind/r1`, `r2` |
| 2 | the write-then-step loop through a `&` parameter from a root | P3-D3, which lies in the path every later step uses | 4 matrix cells, `link-root/k28` |
| 3 | a VARIABLE of a recursive type whose link is taken, or that is handed to a `&T?` parameter, is given the field shape by the compiler | P3-D1, P3-G3, the refusal clause of `(B-OutOfLine)` (rule owed 3); the parameter's run-time tag becomes constant and is removed | the `var` rows of the link matrix: 5 cells, and the cells refused by rule today; **built 2026-12-05** as @C183 (`head_cells.rs`, `LOFT_NO_HEAD_CELL`): the `var.link` and `var.param` rows hold on both backends, a copied or captured local is refused at its bind (`kind/i4`, `i5`); the tag stays while a place return and a parameter's caller still set it |
| 4 | a whole write through `&Rec` is written INTO the record the link names — a variable's and a record's stored in line alike | P3-D5 and P3-D10 for a non-null record, P3-D12, P3-D2's double free; P3-R1 for these places | the non-null rows of `alias/q03`–`q08`; `element-link/x1`, `x5`, `x7`; `kind/r1`, `r2`; **built 2026-12-05** as @C185 (`Parser::param_written_into`, `LOFT_NO_PARAM_WRITE_INTO`): the probes run, `x7` is refused until K6, the link matrices clean on both backends, suite cells `F-ParamRef/a-whole-write-through-a-ref-parameter-lands-…` and `B-Ref-Reshape/an-element-handed-with-its-vector-…` |
| 5 | a holder's field whose type is recursive is stored out of line | the `holder` and `helem` rows, P2-D7's field cells (not its `vector<T?>` element cells, which no step names), P3-G2 for such a field | 149 matrix cells; **built 2026-12-04** for a nullable field (`LOFT_NO_HOLDER_OUT_OF_LINE`): the place matrix's holder row answers like its child row on both backends, suite 3812/3812 |
| 5b | the place of every `τ?` is a record whose tag says whether `τ` is there: a recursive struct's `τ?` field links a `__nullable<τ>` record, so field, element and link are one shape (@C182); elements stay in line | P2-D7's element and function-value cells, the struct-enum `E?` place | the place matrix's `elem`, `child`, `fnvalue` rows and a struct-enum row |
| 5c | **built**: a recursive `τ?` slot is a link word — the field's own four bytes and a `vector<τ?>` element alike (a vector of `child_rec<τ>` slots), no `__nullable<τ>` between it and `τ` (`Data::element_is_link_word`); the wrapper and `LOFT_NO_LINKED_TAG` are removed.  Against the wrapper build the `21_tree` routines run 6–39 % faster (ship lane, `ab.py`).  The slot-cell operators (`OpGetSlotRef`, `OpSetSlotRef`, `OpMoveSlotRef`, `OpDemoteRec`) take no tag rows and the runtime has no tagged-child arms: no program of the corpus makes a child record of a `__nullable<τ>` type | step 5b's 11–24 % on `21_tree` | the place matrix (270 cells), the recursive `B-RefType-Return` cell, `21_tree` A/B |
| 6 | a nullable record that is not recursive: the link is the tagged slot's address, and a linked variable takes the slot's shape | the rest of P3-D5 and P3-D10 (`x4`), P3-G1; rules owed 4 and 5 need no exception | `link-root/k18`–`k32`, `element-link/x4` |

**Assumed, not measured** — each to be probed by the builder before its step: that the
tag has no second use that keeps it (the absent exit of a `-> &T?` return shares the
bit); what writing a large record into place costs against a handle swap (step 4); that
a variable's shape can depend on whether it is linked without showing in a plain copy or
a closure's capture (step 3); step 6 has no hand-written form to probe at all.  Sizes
are the builder's.  C18 does not give the element link: that is C12.

**@C182 — the `?` of a writable place return (the owner, 2026-12-04).**  `-> &τ?` meant two
things: a slot that can be filled and emptied (`t.left`), and a place that may not exist
(`s.enemies[i]`, `b.by_hash[k]`).  A function value of the one type could hold either, so a
fill or a `null` through it had no answer short of a kind read at run time, which the owner
rules out.  Decided: a writable `-> &τ?` names only places that hold a `τ?` (or `null`); a
place of a `τ` that may be missing is a `-> &τ`; a `-> const &τ?` may name either, since
nothing writes through it (the published `cbor.get` and `pluginabi`'s `pa_get` are such
lookups).  With step 5b the place of every `τ?` is a record whose tag says whether `τ` is there,
so every channel's fill and `null` is a write the compiler places.  Measured before deciding: of about 40
distinct `-> &τ?` in the tree, the suite and the probes, the writable lookups are one suite
cell (`B-RefType-Return/place-return-records`) and three plan probes; no library or consumer
has one; [binding.md `(B-RefType-Return)`](../../formal/binding.md).

### Step 5b — one place for every `τ?`: a record whose tag says whether `τ` is there

**Withdrawn first form.**  Moving a recursive `τ`'s `vector<τ?>` element out of line, so it
matched the field, was refused by the owner (2026-12-04): a vector becomes an array only for
`@C145`'s reason, a record that must keep a home of its own, and a presence flag is no such
reason.  Elements stay in line.

**The invariant.**  The place of a `τ?` is a record whose byte 0 says whether `τ` is there
(`0` = absent): `τ`'s own record when `τ` is a struct-enum (its tag), a `__nullable<τ>`
record otherwise (its tag, `τ` at offset 8).  That record sits where the `τ?` sits: in line in
its host or its vector, or behind a link when `τ` is on a size cycle.  A link of `0` is absent
too; taking a writable place of one first gives it a record marked absent.  So a fill is a
copy into the record with its tag set, a `null` clears the tag and what the payload owns, and
both are the same code for a field, an element and a link, decided by `τ` alone.

**What changes.**  Only a `τ?` field of a STRUCT `τ` on a size cycle (`left: Tree?`): its link
names a `__nullable<τ>` record instead of a `τ` record.  Everything else already has this
shape: a `vector<τ?>` element is a `__nullable<τ>` in line, a non-recursive `S?` field is one
in line (`@FR-L-Null-Tag`), a struct-enum carries its absence in its own tag.

| Site | Today | After |
|---|---|---|
| the field's type (`synth_nullable_struct_fields`) | skipped: `Optional(Tree)`, link to `Tree` | `__nullable<Tree>`, out of line: `field_is_out_of_line` answers for a `__nullable<τ>` field as for `τ?` |
| a read `t.left` | `OpRefFromChildRec(slot)` | the tagged read over it: `tag(child) != 0 ? child.8 : null` (a tag read of a null link answers 0) |
| a write `t.left = x` / `= null` | `OpSetChildRec(slot, x)` / frees, link 0 | `OpSetChildRec(slot, Some(x))` / unchanged |
| a literal `Tree { left: x }` | `OpChildRecInPlace(slot, kt)` built as `Tree` | built as `Some`, `x` at offset 8 |
| a place: `-> &Tree?`, `&t.left`, a `&Tree?` argument | the link slot (`SLOT_FIELD_BIT` at a parameter) | the child record, given one marked absent when the link is 0: the tagged slot, as a non-recursive `S?` already is |
| a struct-enum `E?` place, field or element | refused, or the write lost | `E`'s own record; `null` clears its tag |
| the database walkers, `--native` | `ChildRec(Tree)` | `ChildRec(__nullable<Tree>)`: the content's own routine, as a struct-enum link already uses |

**Two nulls in a link** — `0` and a record marked absent — read alike by construction: the read
is the tag test, and a tag read of a null link answers 0.  A `null` written through a PLACE
keeps the record (the caller may hold the place); one written to the field frees it.  Its
memory comes back with the host.  Costs accepted (owner): eight more bytes per present child,
one more step per read, an absent record per place taken of an empty link.

**Probes before building**, each to falsify a claim: (1) the rewritten field is out of line and
its host has a finite size, on every `fill_all` round; (2) the read, write and literal of
`left: Tree?` keep every answer of the suite's recursive cells on both backends, with no leak;
(3) the place matrix's `elem`, `child` and `fnvalue` rows and a struct-enum row answer alike.
A `&Tree?` parameter's slot cell (`SLOT_FIELD_BIT`, step 3) is still live afterwards: a
sentinel on `OpSlotTag` fires, under the linked tag, in the five suite programs that hand a
field to a `&Tree?` parameter or return such a parameter as a `-> &Tree?` place
(`F-ParamRef`, `B-RefType-Return/2709-*`).  It retires with C18 step 6, when the parameter
holds the slot itself.

**Built (2026-12-05, `tuxedo-loft2`, `LOFT_NO_LINKED_TAG=1` restores the link to `τ`).**  Each
site that met the wrapper had to learn it; every one is a reader of the wrapped read:

| Site | What it does with a linked tagged child |
|---|---|
| slot cells (`OpGetSlotRef` / `OpSetSlotRef` / `OpMoveSlotRef`) | take the wrapper's row and payload position, `u16::MAX` for a plain link |
| a whole write (`Parser::linked_tag_set`) | borrows its source (`write_back_borrow`), copies a named tagged value whole, stashes a tag read as a view |
| a link re-point (`cur = &cur.next`) | reads through the tag (`link_repoint_through_tag`) |
| a reference store (`linked_payload_of`) | names the payload, never the wrapper |
| a generic instance (`lower_open_field`) | reads an instance's tagged field through its tag, as the template typed it |
| the scope pass | `borrow_base` walks `OpRefFromChildRec`; a tag read rooted at a temp is a view of what the temp reads (`places.rs`); a write into the child is an overwrite (`disturbance.rs`) |
| parse and render, both backends | a chain of tagged children is a loop, as a chain of plain links is (`@FR-F-Render-Child`) |
| H5 | a lazy struct instance's `__nullable<τ>` is a legal pass-2 append |

Under the tagged layout `t = h.next` is a copy, as `@FR-B-Copy` says; the plain link wrote
through it (`u = h.next; u.next = …` reached `h`), a deviation that now lives only behind the
switch.  The suite cell that relied on it spells the link (`loft-suite` `c4d8604`).

**The struct-enum place (2026-12-05).**  A struct-enum `E?` slot is `E`'s own record, its
absence the tag word at offset 0, so each place form hands that record over and the reader asks
the word:

| Form | What it does | Switch that restores the old answer |
|---|---|---|
| a link `r = &h.e`, a link to a `vector<E?>` element, a `&E?` parameter | a read asks the word (`Parser::var_holds_enum_slot`); `r = null` clears it; a source that may be absent clears or copies | `LOFT_NO_LINK_ENUM_SLOT` |
| a writable `-> &E?` | hands back the slot, never `nullref` (`Parser::enum_slot_form`, decided from the signature, so a function value agrees); the caller names the call once and asks the word (`Parser::named_slot_call`); a dense `E` exit stays refused, a `null` exit names no place | `LOFT_NO_ENUM_SLOT_RETURN` |
| a call written into an `E?` slot through a source that may be absent | owns its name, so the frame frees the record | `LOFT_NO_MAYBE_SOURCE_OWNS` |

The place matrix carries the rows `enum` and `eelem` (270 cells, all ok on both backends).
A dense `E` field already takes `h.s = null`, which clears its tag (`(N-Store)`), so a branch
exit over a dense and a nullable field writes what the direct write does.

## C12 — a link to an element across growth (the owner's call)

`e = &v[1]; v += [x]; e.n = 20` is refused, and so is the callee that grows the vector
and writes a field of the element it was handed; the callee that grows it and REPLACES
the element runs today, through the stored-back copy that P3-R1 removes.  What a
programmer means, read off 47 programs: growth cannot change which element an index or a
key picks, so nothing happened to the element
([the use cases](p3-element-links.md#a-link-to-an-element--what-the-programmer-means-and-what-can-be-built)).

| | Alternative | Validated | Where it stops |
|---|---|---|---|
| X1 | refuse, and with P3-R1 refuse the call that runs today | existing code with the shape is tests and probes of the rule only (48 calls in 23 of 6,021 programs) | adds an error to a running call, where COMPATIBILITY.md asks first for a rewrite to correct function; the index kept by hand is silently wrong after a removal and after a callee re-binds its container (`element-link/s6`); the refusal does not reach a function value (P3-D13) |
| X2 | the compiler writes the index form: in a frame the saved index, across a call a second form of the callee taking the container and the index | by hand it is right on both backends for a field write, a read-back, a thousand appends, a nested path, a keyed element, a second callee (`s1`–`s5`, `c1b`, `c8b`); by index 487 ms, by address 505 ms, a `&Rec` parameter 660 ms for a hundred million accesses at the ship tier | no second form for a callee the call cannot see, no index for an element named by a place return: refused there.  Not measured: the code a second form adds, a keyed lookup at each use |
| X3 | every `&Rec` is the container's place and an offset | no hand-written form; the `&Rec` parameter is already the slowest access | every link pays |
| X4 | the link follows its element, as a walk's place does `(I-Position)` | the walk's table exists on `tuxedo-loft2` and holds in 10 probes; a registered step costs 5.3 ns against 1.0 ns; the fix-up by hand is right in 6 cells (`follow/`) | a removal of the linked element itself has no answer for a `&Rec`; a use pays the table where the compiler cannot see the move |

**Recommended: X2**, with the refusal kept where no index exists or the callee is not
known.  It is chosen at the call site at compile time, only a growth under a live
element link pays, and P3-R1 then breaks no running program.  A removal, an insert, a
sort and a re-key stay refused in X1–X3.  The full table:
[p3-element-links.md § The decision, its alternatives
validated](p3-element-links.md#the-decision-its-alternatives-validated-2026-12-03).

**X4, asked for by the owner afterwards, measured, and taken as the direction (C13).**  The code is small: every
operation that moves a vector's elements already reports to the walk table, which has an
entry for one tracked element.  An INSERT follows at compile time by a fix-up at the move
(no table, no removed case) and belongs with X2.  A REMOVAL trades the compile-time
refusal for a run-time halt when the linked element is the one removed, and a use behind
a call the compiler cannot see pays a table read.  The nearly free step is the loop: a
walk that moves its own vector is registered already, so its variable and `e#index` can
read the place it follows (P3-D15).  Where the compiler proves the vector unaltered the
code stays today's: for walks that proof holds for 2,553 of 2,607 in the self-hosted
compiler, and for a link every program that compiles today is already proved.  The parts, the timings and the order recommended:
[p3-element-links.md § A link that follows its
element](p3-element-links.md#a-link-that-follows-its-element--how-hard-measured-2026-12-03).

## C13 — a link follows its element (the owner's direction)

The direction is the owner's (2026-12-03): a link into a vector behaves as an iterator
does — an insert or a removal before its element does not change which record it names —
and **where the vector is proved unaltered, the code is today's code**.  The language
has this for a walk on `tuxedo-loft2` (`(I-Position)`, the walk table, `(R-WalkPlain)`
for the proof); C13 gives it to a link.  The measurements:
[p3-element-links.md § A link that follows its
element](p3-element-links.md#a-link-that-follows-its-element--how-hard-measured-2026-12-03).

| Step | What changes | Closes | Its guard — red today, green when built |
|---|---|---|---|
| 0 | the walk probes run as a gate; `(I-Position)` reaches `main` with its table (the gathering stream's) | — | `follow/w1`–`w9`, `c1`, green on `tuxedo-loft2` and to stay so |
| 1 | growth and an insert under a link in its own frame: the link is its container and an index, and the compiler emits the fix-up at the move.  Nothing at a use | the refusal of `e = &v[1]; v += [x]; e.n = 20`; C12 in a frame | **appends built (@C191, P3-D38):** `element-link/c1a`, `c8a`, `s9` run, a loop's appends included; **an add by literal key built (2026-12-07):** `c10c` runs, an add under the link's own key stays refused; **an insert by position in the bind's block built (@C191, 2026-12-15):** `element-link/c6a` runs, and in an arm under the bind too; an insert in a loop under the bind, one whose element reads the link, and a move after it stay refused; by hand `follow/h1`, `element-link/s1`–`s3` |
| 2 | across a call: a second form of the callee that takes the container and the index, chosen at the call site | C12 across a call; P3-R1 then breaks no running program | **built (@C193):** `alias/q22`, `q24`, `element-link/c2a`–`c2h`, `c11c`, `s5`, `x7` run, and a link open across a call that only appends follows it (`f5`, `f6`); a callee's insert in its own block is followed in the form (2026-12-15); a callee's removal, an insert it cannot follow, a new container value (`s6`, now refused by `(B-Disturb)` with its own message) and a key the compiler cannot compare (`c10h`) stay refused |
| 3 | a call through a function value inside a link's window counts as a move, as it does for a walk | P3-D13 for an element | **a value holding one named function (@C193):** `f1`, `s7` run by that function's form; a lambda with captures, a parameter or a local given two stay refused (`f2`–`f4`).  **Inside a callee too (@C193):** a callee's call through a function value is read as the frame's — one known function or a closure answers with its facts and is followed, any other is refused naming the hand-over; it was read as harmless, a silent wrong answer on `main` (a lost write, or a write into the next element) |
| 4 | the loop variable and `e#index` read the place the walk follows; `(I-Item)` copies at the removal of that element only | P3-D15, and the writes `(I-Item)` loses today | **built for the moves in the body:** `follow/u8`, `v1` (the write lands), `v2`, `k1`–`k7`, the `loopvar/` matrix; a move after a removal in one step keeps the copy; **a callee's removal built (2026-12-16):** `follow/u3` runs — a call to a callee that removes once, outside a loop, from the walked vector it is handed goes to the callee's walk-followed form, which moves the index, the cursor and the keep beside its removal (P3-D39); a callee that removes twice or in a loop keeps the copy; `u1` runs by proof (@C190, P3-D37) |
| 5 | a removal under a local link, and under a `&Rec` parameter | the last refusal a move causes | **built in the link's block (@C191):** `follow/l1`, `element-link/c3a`–`c5a`, the `linkremove/` matrix; **a removal or an insert in an arm or a block under the bind's built (2026-12-15):** `linkremove/l06` runs, one in a loop under the bind stays refused; **a removal or an insert under a link to a record field of an element built (2026-12-15)**, the link keeping a copy of the field where its element goes; one to a vector field stays refused; **a callee's removal built (2026-12-15):** a removal in the callee's own block or an arm under it is followed in its by-index form, `follow/u5` runs; a walk's position across a callee that removes is step 4's (`u3`) |

Every step is compile-time and none reads a table (owner, 2026-12-06): a link or a loop
variable costs a compare at the move it follows and nothing at a use, and what the compiler
cannot see is refused (a link) or copied as today (a loop variable).  The lowering, its hand
forms and where it stops: [p3-element-links.md § A removal followed at compile
time](p3-element-links.md#a-removal-followed-at-compile-time-2026-12-06).  The second form
of a callee is a mode of the variant registry @PLN239 P4 S4 builds
([p4-variant-registry.md](../239-runtime-lifetime-removal/p4-variant-registry.md)).
**Assumed, not measured** — for the builder to probe before its step: the code a second
form adds; a keyed element's lookup at each use; that a link's proof is the walk's
analysis with a shorter window.  A reorder stays refused or halted, as `(I-Position)` says
of a walk.

## C14 — a link whose own element is removed (ruled)

The one move a following link cannot follow.  The index of a removal is a run-time
value, so the compiler cannot tell a removal before the element from the removal of the
element.  Eight use cases, each run today, against four alternatives each written by
hand ([the table](p3-element-links.md#the-next-decision-a-link-whose-own-element-is-removed-2026-12-03)):

| | Alternative | Validated | Where it stops |
|---|---|---|---|
| G1 | a halt at the next use | by hand (`follow/g1`); a use costs nothing | halts three programs that run today — the element removes itself and is read (`u2`), is moved to the front (`u4`), the vector is cleared (`u7`) — and a call that may remove any element becomes a crash that depends on the data (`u3`) |
| G2 | the link keeps the value: `(I-Item)`'s rule, at the removal of that one element in place of any disturbance | right by hand in three cells on both backends (`g2`), across a call with one callee (`g2_param_given_either`); no use case halts or loses its value; three writes lost today turn right (`u1`, `u3`, `u8`) | a write after the removal reaches the kept value, silently; the link has two states — nothing at a use when the address is re-aimed at the move, 0.3 ns when tested at each use (`t3`).  The re-aimed form has no hand-written probe in a frame |
| G3 | refuse a removal that can be the linked element; inserts and growth follow | no run time, one state | the loop cannot be refused where it runs today, so it keeps the copy and its lost writes: `u1`, `u3`, `u8` stay wrong |
| G4 | the link becomes absent | right by hand in three cells (`g4`) | takes the value away from `u2`, `u4` and `u7`, which run today; a guard at every use after any removal |

**Ruled (owner, 2026-12-03): G2** — *"the variable points to the removed object.  So it
can still be observed and even changed.  But those changes will not land anywhere
unless it is added again to the underlying structure before it ran out of scope."*
The guards, `follow/k1`–`k7`: all are right today on both backends, since `(I-Item)`
already keeps the value, and C13's step 4 must keep them so when it narrows the copy to
this one case.  A change made after the adding-again does not land: an insert copies
(`k3`).

The three sub-points are settled by the owner's measure (2026-12-03): the simplest rule
that reads as logical.  **Where several views of one piece of data can be kept correct
they are, and the plan does not go all the way** — following every case of which change
is visible through which name is arduous and is not its aim.  Two names of one element
are one element while it is in the vector; after its removal they may each keep their
own value, as the code does today (`k7`), or stay one where that costs no machinery, and
a program relies on neither.  The `view-copied` advice goes; `e#index` keeps the
position the element was removed at
([the text](p3-element-links.md#the-next-decision-a-link-whose-own-element-is-removed-2026-12-03)).

**In the stability contract (owner, 2026-12-03): the choice is covered, the delivery is
best effort.**  [COMPATIBILITY.md § What is
covered](../../COMPATIBILITY.md#what-is-covered--language-errors-and-libs-and-the-data-underneath)
states the three points a program may rely on — a name stands for the data, it follows
its element, and a removed element's name keeps it — and that an answer falling short
of them is not frozen: bringing it closer is never a regression.  Without that sentence
the contract's own line on bug fixes would freeze today's answers, the lost writes of
`follow/u1`, `u3` and `u8` among them, since each is the same on every run and backend.
Owed by the builder with the first step of C13: the decision's `@C` tag and its guard
under `tests/`.

## C15 — two `&` arguments, one inside the other (ruled)

`zap(t.left, t.left.left)`: a callee is handed a place and a place inside it.  When it
ends the outer, a write through the inner is dropped, lands on the node that moved up,
or crashes (P3-D4; `nested/a04`, `a09`, `a11`–`a13`).  In ONE frame the rule already
answers every shape as wanted, by liveness: field writes through both run, the inner
used first and the outer ended last runs, the outer ended and the inner written after
is refused (`nested/b*`, `c*`).  The hole is one step — a whole write through a `&`
parameter is not an end of the places inside its argument
([the use cases](p3-field-links.md#the-next-decision-two--arguments-one-inside-the-other-2026-12-03)).

| | Alternative | Validated | Where it stops |
|---|---|---|---|
| N1 | refuse by the shape of the arguments, the same place twice excepted | needs nothing from the callee; the same through a function value; no real code has the shape (below) | refuses four shapes that run right today (`a01`, `a03`, `a06`, `a07`); differs from the vector twin, which accepts a pair the callee does not disturb |
| N2 | refuse when the callee writes the outer whole anywhere | the fact exists and is transitive (`a15`, `a16`) | refuses `a07` — the inner used first, the outer ended last — which runs right and which the frame accepts (`b07`) |
| N3 | the frame's rule through the call: refused exactly when the callee's body would be refused had it bound the inner link itself | every use case answers as the frame does: the four right ones run, `a04`, `a11`, `a12`, `a13` are refused | a fact for each ordered pair of `&` parameters; a callee the call cannot see has none, so the pair is refused there, and `a10` (right today) stops — rule owed 7 |
| N4 | C14's meaning for a node: the ended subtree lives on as a removed object | a node is stored out of line, so the link's address stays good; the answers tabled | **not validated** — no hand-written form; across a call it needs a second form of the callee or run time; it drops the refusal the frame gives today, which cannot be added back |

**Ruled (owner, 2026-12-03): N2.**  The call is refused when the callee writes the outer
whole, anywhere in its body or in what it calls, and a callee the call cannot see is
taken to do so.  The owner's measure for a question at this depth: the rule has to read
as logical, no more — so a refinement of this kind is settled by the simplest such rule
and is not brought as a decision.  The cost: `a07` and `a10` run right today and are
refused; no code outside the probes has either shape.  The census: in 5,037 files, 68
functions take two or more `&` parameters and are called 1,185 times; 22 sites hand the
same place twice and 6 a vector beside its element, all of them tests; none hands
nested tree places.  P3-D14 and P3-D16 are holes in the same refusal.

## C17 — a record update whose base ends there (the fast code; no decision)

`d = Unit { hp: 0, ..u }` is `d = u; d.hp = 0;`: a copy, then the named fields.  That is
the meaning wanted where the base lives on — a variant of a template, a snapshot — and it
is how the form is used in working code today.  It is also the spelling of the three
idioms a programmer from OCaml, Elm or Rust writes first, and in each the base ends at the
update, so the copy buys nothing
([the measurements](p4-record-update.md#the-reading)):

| Idiom | Pays today | By hand, in place |
|---|---|---|
| `u = Unit { hp: u.hp + 1, ..u }` | two copies of the record | a field write |
| `s = step(s)`, where `step` answers `State { .., ..s }` | a copy a step | a `&State` parameter |
| `t = ins(t, k)`, where `ins` answers `Tree { left: ins(t.left, k), ..t }` | the tree at every insert: 2,797 ms for 4,000 keys | a `&Tree?` slot: 1 ms |

Every answer is right; nothing says what it costs.

| | Alternative | Validated | Where it stops |
|---|---|---|---|
| U1 | by design: the docs say the cost and name the in-place spelling; tier E of the OCaml bar closes as "no, by design" | today's behaviour; the by-index form shares versions (`cost/e12`, `t12`) | the three idioms stay as they are, silently |
| U2 | an advice where the target is the base | the site is syntactic; silent on the 14 updates in working code | what it can prove, the compiler can do (U3) |
| U3 | in a frame: where the target is the base, the fields are computed and written into it; no copy | by hand, the same answers (`h01`, `h02`, `h08`); a view and a link read the same; a hook type comes out right (`d01`–`d03`) | not across a call |
| U4 | across a call: a function whose every result is an update of one parameter has a second form taking the caller's record, used where the result is stored back into the argument | by hand, the same answers (`h04`, `h05`); 0 and 1 ms against 16 and 2,797 | a second form of a callee, which C13 asks for too; a kept old version is a copy as today |
| U5 | shared nodes counted at run time, OCaml's answer | not validated; by hand the by-index form gives sharing with no count | run time on every node |
| U6 | the update consumes its base, Rust's meaning — and loft's already for a type with a hook (`d04`) | — | refuses 5 of the 12 use cases and 13 of the 14 updates in working code |

**Ruled (owner, 2026-12-03): U3 and U4** — *"Do the alternatives have equal semantics?  If
so I want performant code."*  U1 to U4 give one answer for every program; they differ in
time, and in a hook count that is wrong today (P4-D1).  U5 gives the same answers at a
run-time price and U6 gives other answers, so both are out.  The rule: **an update whose
base ends at the update is written in place; where the compiler cannot prove that, the
code is today's copy.**  The proof has two parts, and each has a cell:

| The update is written in place when | Else | Its cell |
|---|---|---|
| the base ends there: the target of the statement is the base (U3), or the function's result is stored back into the argument it was built from (U4) | the copy | `cost/u06`, `u07`, `u09`, `u10`, `u12` keep their answers |
| no named field's expression WRITES the base — the base is read before the fields run, so such a write is not in the result today and would be in an in-place one | the copy | `cost/x01` |
| the target OWNS its record or is a `&` name.  A view — a loop variable, a capture, a parameter — rebinds under a whole write, so written in place the update changes a record the copy leaves alone; the build does that today | the copy — **ruled, P4-R1 (owner, 2026-12-07): a plain name rebinds, only `&` writes its place** | `view/view_matrix.py`: 84 cells, 84 as ruled on the build |
| a named field that reads a child or a struct field of the base takes it OUT as a value before any slot is written: moved where its own slot is named too, copied otherwise — never a view of a slot the update writes | — it is what "computed" means; the full literal's in-place build holds such views and answers wrong (P4-D2) | `literal/` (26 cells), `inplace/i01`, `t01` |

The named fields are computed before any is written, so a field that reads the base reads
the old record (`cost/u08`) and one that leaves early leaves nothing half written
(`cost/x03`); a view, a link and a closure holding the base read the same either way
(`cost/u02`, `u11`, `x02`).  U3 is built for a local, an element and a field, the named
fields staged where they read the base; U4 is `@FR-R-Rebind`'s, for a callee that answers
its parameter or an update of it, a branch of those, a composition and a persistent tree
insert — of the seven hand-written shapes (`inplace/s01`–`s07`) all but two, which keep
their copy: `s04` as written and `s07`, an update of one of two parameters.  A bind's elided
copy (`@C181`) beside an in-place update of its source is the crossing to run first: `pair/`.
U1's sentence is in the docs: the struct page says where an update copies and where it is written in place, and names `&` for a record a function changes.  What was assumed and not
measured, the crossing batch, the defects met on the way (P4-D1 to P4-D30) and what is not
crossed: [p4-record-update.md](p4-record-update.md).

## P2 — the validation batches: what they found and what was ruled

A validation stream ran P2's probes in two batches without changing loft
([p2-recursive-types.md](p2-recursive-types.md), probes in
[probes/p2-recursive/](probes/p2-recursive/)); measured on `tuxedo-loft2` at `b455543ba` and
`a441a9105` and on `main` at `0526fcd0e`, which answer every row below alike.
Recursive types held against every neighbour crossed, to 200,000 nodes, in a library, under
`par`, at `#width 32` and in a browser.  What the batches left for this plan, in the order
it is owed (P2-L1 after P2-R1, owner 2026-12-03):

| ID | Kind | What | Evidence | Owed |
|---|---|---|---|---|
| P2-R1 | **Ruling (owner, 2026-12-03)** | **A bind semantically copies; the compiler optimises the copy away where it cannot be observed.  `&` is the link.**  It covers every `=` bind — a projection (`c = o.inner`, `e = v[0]`) and a place return (`e = first(s)`, which supersedes @PLN232 Q2's record half).  A loop variable, a match capture, a parameter and a closure's capture are not binds and are unchanged | the three-line swap swaps scalars, locals and nullable children and silently does not swap non-null record fields or vector elements; a bind's meaning turns on a `?` declared elsewhere and on what is written below it | the rule: `(B-View)` / `(H-View)` become an optimisation, `(B-Copy)` the meaning; `(I-Item)` and `(P-Cap-View)` restated to stand without `(B-View)`; a `@C` entry; a `freeze:broken` change with its CHANGELOG entry.  Its reach, measured: 152 of 1,850 projection binds in `selfhost/` are written through later, and none there is spelled `&` |
| P2-L1 | Defect (lint) | `never-read` counts a field write into a local as a READ of it: `c = U { hp: 1 }; c.hp = 2;` is dead code with no report, where the scalar twin reports `dead-assignment` and `never-read` | 8 probes (`lost-write/d*`) | **after P2-R1** (owner, 2026-12-03): until a bind copies, `c = w.units[0]; c.hp = 7` writes into `w`, so the lint cannot report it; once it copies, the write does nothing and must be reported.  A parameter's field write reaches the caller — a use, never reported.  Measured first ([`lost-write/m_matrix.loft`](probes/p2-recursive/lost-write/m_matrix.loft), 23 cells): `lost-write` already reports a copy written and dropped (nested, element, twice, in a loop) and misses four — a struct literal (its construction reads as a use), `c.hp += 1` (the read feeding its own write), `c.v += [5]` on a call's answer (an append counts only into a marked copy), and `c = boss(w)` (`ownership_of` holds a call's record answer borrowed from its argument, where `(F-Ret)` copies) |
| P2-D1 | Defect (store lifetime) | a recursion that rebuilds every node, every `match` arm building a variant with no catch-all, leaks each child call's store; both backends; `LOFT_NO_HOST_RESULT=1` cures it; the store records report it | 18-cell matrix (`rebuild-leak/`) | ✅ **fixed**: a call inside an answered literal is placed in the literal's own store (`host_result::place`, `LOFT_NO_HOST_NODE_STORE`); suite `R-HostStore/a-call-inside-an-answered-literal-is-built-in-the-literals-store`, the records CAUGHT with the cure off; the 18 cells clean on interp/native/ship and the records; slot matrix: needs-axis (`slot_reach.tsv`) |
| P2-D2 | Defect (`silent-wrong`) | a `-> S?` function that answers a VIEW of its argument through a call in its tail answers a record of defaults for a miss; any record kind, recursive or not, with or without recursion (return matrix RM-1, which widened the first boundary); both backends | 11-cell matrix (`nullable-return/`), 8 cells of the return matrix | ✅ **fixed**: a return copy whose source is a call's answer — a bare call, a block ending in one or in its work ref, a `??` join — reads it once and tests it (`Parser::bind_return_source`, `bind_call_block_source`, `LOFT_NO_RET_CALL_TEST`); suite `N-Road/a-record-copied-from-a-calls-answer-is-absent-where-the-answer-is`; the 11 cells and RM-1's 8 hold on both backends |
| P2-D3 | Defect (`silent-wrong`) | `f(…) == null` on the call in place is false for an enum-with-fields result that is null when bound; both backends (RM-2) | 4 cells, `return-matrix/h1` | ✅ **fixed with P2-D2**: the cause was the callee — its `if`-arm and `??` forms copied a null into a record whose tag is 0, which the bound test reads as null and the call in place did not; the copy is tested now.  RM-2's 4 cells hold |
| P2-D4 | Defect (store lifetime) | `f(…).field ?? d` on the call in place frees a store twice when the record holds a text and a vector; both backends; the store records report it (RM-3) | 22 cells, `return-matrix/h2`, `h5` | ✅ **fixed**: the `??` subject temp took a PROJECTION of a call's answer (`pick(5).d`) for an owned vector because its deps name only the call's buffer, and freed it after the lift released the record; a projection is a view (`Parser::subject_is_a_projection`, `LOFT_NO_NCC_PROJECTION_VIEW`); suite `H-FreeTwice/a-vector-field-of-a-calls-answer-read-through-coalesce-is-freed-once`, own_sweep CAUGHT with the cure off; RM-3's 22 cells hold |
| P2-D5 | Defect (store lifetime) | a fresh `vector<integer>?` through `??` leaks, and its recursive form frees a store twice on the interpreter where the C backend answers right (RM-4) | 3 cells, `return-matrix/h3`, `h6` | ✅ **fixed**, the cause in the CALLEE: a `-> vector<T>?` whose tail is `null` was the one vector return that did not deliver its early `return [lit]` into the buffer, and published no buffer dep — so a caller declared above it (the pass-1 signature) and one below lowered the call two ways, and one forwarding its buffer answered a store nobody freed.  It now delivers (`LOFT_NO_NULL_TAIL_DELIVERY`), and `x = f() ?? return null; x` hands the call the buffer itself (`Parser::defining_call`, `LOFT_NO_NCR_COLLAPSE`); suite `O-Buffer/a-nullable-vector-answered-by-an-early-return-is-delivered-into-the-buffer`, the checker CAUGHT/STATIC with each cure off.  **The return matrix reads 314 of 314** on both backends |
| P2-D6 | Defect (`silent-wrong`, corruption) | a place return that names an OUT-OF-LINE child, called through a function value (`f = rkid; f(t).key`), reads the slot as the record: `12884901901` for `6`, a field write outside the child, a whole write into a store assertion; both backends and the browser; the direct call holds | 6 cells of the place matrix, `place-fnvalue/` (19 probes) | **fixed for read and write, 2026-12-04**: a function value of an out-of-line place return — by name, `fn name`, a lambda, a capturing lambda — calls a twin that takes the step itself (`Parser::fn_value_def`, `LOFT_NO_PLACE_VALUE_TWIN`), chosen at compile time where the value is taken, so every function value of one type returns the record and no kind is carried at run time (C18).  `place-fnvalue/`: 20 of 20 on both backends; the place matrix's `fnvalue` rows hold for read, field write, whole write and an absent read.  Suite `binding/B-RefType-Return/a-place-return-through-a-function-value-names-the-child`.  **Decided — @C182 (the owner, 2026-12-04):** a FILL or `null` through a function value had no answer, because `-> &τ?` covered a nullable slot and a place that may be missing (`at(s, i) -> &Enemy? { s.enemies[i] }`); now the `?` of a writable `-> &τ?` is what the place holds, a lookup is a `-> &τ`, and a call through a `fn(…) -> &τ?` value decides the slot form from its type (`Parser::fnref_slot_return`).  Built for a record off every size cycle: fill and `null` by name and through a function value hold on both backends (suite `B-RefType-Return/a-writable-place-return-fills-and-empties-its-slot`).  The recursive `Tree`'s function-value fill and `null` (6 matrix cells) hold since step 5b (suite `B-RefType-Return/a-writable-place-return-of-a-recursive-record-fills-and-empties-its-slot`) |
| P2-D7 | Defect (`silent-wrong`; P3's family) | a whole write through a link or a place into a TAGGED `S?` slot (a nullable record field, a `vector<S?>` element) is dropped: `pin(p) = I { a: 7 }` leaves an absent field absent, `pin(p) = null` leaves a present one, `r = &p.inner; r = …` is lost in every state; both backends; `(B-Ref-Uniform)` rules it works | 18 cells of the place matrix, `place-tagged/` (18 probes) | **partly fixed — C18 step 5**: a nullable field of a recursive type is out of line wherever it sits, so the holder row answers like the child row on every channel but the function value (D6): 9 cells.  Then **the link channel, every slot**: a local link of a tagged slot (`r = &p.inner`, `r = &v[i]`) held the slot and read through its tag, but a record written through it re-typed the link to the record's pointer type (`(B-Ref-Write)` says a write through a link leaves it bound as it was) and copied the record where the slot was meant; fixed in `parse_assign_op_inner` and `towards_set` (`LOFT_NO_TAGGED_LINK_WRITE`), suite `binding/B-Ref-Uniform/a-link-to-a-nullable-slot-fills-and-empties-it`.  Then **@C182, the call by name and the function value, for a record off every size cycle**: a writable `-> &S?` hands back its tagged slot, decided from the SIGNATURE between the passes (`Parser::tagged_slot_form`, `LOFT_NO_SLOT_PLACE_RETURN`), so `pin(p) = I { … }` and `= null` hold by name and through a function value on both backends, a branch over a field and an element (refused before) runs, and an exit that may be missing is refused (`LOFT_NO_SLOT_EXIT_CHECK`).  A first try that decided from the EXITS was withdrawn: they are known only in the second pass, after the callers above the function were lowered.  The recursive `Tree`'s `vector<Tree?>` element (`place` and `placelink` rows of `elem`, 4 cells) and its function values (6 cells) hold since step 5b: the place matrix answers 198 of 198 on both backends.  Left: a `&S?` parameter handed back is refused until step 6 (D-bind-29).  Suite `layout/L-OutOfLine/a-holders-field-of-a-recursive-type-is-a-child-wherever-it-sits` |
| P2-G2 | Gap (operators) | a user operator is not chosen when its LEFT operand is a variant-typed local (`a = Num { v: 2 }; a + b` is refused), where the method call `(Op-Left)` defines it by is chosen; sixteen other consumers take the same local | `operator-variant/` (9), `variant-type/` (16) | ✅ **fixed**: a variant on the left with no operator of its own is read as its enum where the operator is looked up (`Parser::op_left_enum`, the binary and the unary resolver; `LOFT_NO_VARIANT_OPERATOR`); all 9 and all 16 probes hold on both backends.  `(Op-Left)` says it in one sentence; suite `Op-Left/a-variant-on-the-left-takes-its-enums-operator` (falsified by the switch) and its refusal twin for another enum's variant |
| P2-G3 | Gap (tuples) | `-> &(…)` is refused for a struct's tuple field, an element of a vector parameter and a `&(…)` parameter, where `q = &h.p` links the same field and the suite's `p.items[0]` form returns one | `place-tuple/` (8) | ✅ **fixed — admitted, as `(B-RefType-Return)` and `(T-Ref-Rep)` already said**: a `-> &(…)` is declared the `__tuple<…>` record whatever its members (`Parser::place_tuple_return`; an all-scalar one was a stack tuple, which names no place), and in such a function a struct's tuple field is read with its address (`Parser::returns_tuple_place`); `LOFT_NO_TUPLE_PLACE_RETURN`.  All 8 probes hold on both backends; a local and a by-value parameter keep their own refusals.  Suite `B-RefType-Return/a-tuple-place-return-names-the-record-whatever-its-members` |
| P2-G1 | Gap (generics family) | a generic enum's variant literal does not name its type argument for an un-annotated local (`o = Yes { v: 5 }; has(o)` is refused), where a generic struct literal does | 6 probes (`b02*`) | ✅ **fixed — `(G-Type)` already said which is meant**: a literal binds each variable from the field values that name it, and a variant satisfies its enum (`(C-Var)`), so `resolve_type_var` binds an open `Opt<T>` through a variant's enum (`LOFT_NO_VARIANT_TYPE_BIND`); all 6 probes hold on both backends.  A variant that names no `T` (`has(No)`) is refused naming `T`, where it said *Unknown definition n_has*; and a bare variant as a field of the outermost inferred literal (`Node { left: Leaf, value: 1, right: Leaf }`, OCAML_BAR A5 as written) binds nothing in the read that learns `T`, where it was refused before that read reached `value` — so A5's PASS, stale until now, holds on both backends.  Suite `G-Type/a-generic-enums-variant-literal-names-its-type-argument` and its refusal twin.  **Classifies F1**: a generic recursive enum needs no `reference<…>` and no annotation |
| P2-W1 | Rule wording | `(B-View)` says the author is told when a binding materialises; the advice appears only once the view is written through | `a06`, `a06d` | settled by P2-R1: with the bind a copy there is nothing to announce |

**Three design notes the defects point at** (for the owner; none is built here):

- **Every way of returning is written per kind of result** (corrected after reading the emitted
  code; the first reading, *"a missing record has no single representation at a function
  boundary"*, was too clean).  A buffered function hands back one of three things by path — a
  null reference, the parameter itself, or the caller's buffer — and P2-D2's path fills the
  buffer from the inner call's answer and returns the buffer without asking whether that answer
  was null (`OpCopyRecord(__lift, __retbuf); return __retbuf`).  `(N-Road)` already says a
  whole-record copy tests its source, so P2-D2 is one site of 22 of that block kind deviating
  from a rule that exists.  loft#2483, #2486, #2490 and #2499 do NOT share its mechanism (a
  text's null, a returned view's lifetime, a small record's conversion, a dropped arm); what
  they share is the CROSSING — a way of returning meeting a kind of result, each pair written
  on its own.  Measured: 124 places construct a return, the return buffer is named 598 times
  in 79 files of the compiler and in 56 files of the C writer and the self-hosted port.
  **Proposed, in rising cost:**
  1. **A generated return matrix** — BUILT: `scripts/return_matrix.py`, 314 cells, the
     answer from a model, both backends and the store records
     ([return-matrix.md](return-matrix.md)).  Its first run, on `main` and on `tuxedo-loft2`
     alike: 36 cells not ok in four groups, P2-D2 to P2-D5 above.  Building it added two
     axes the proposal lacked — where a hit's value comes from, and whether the caller binds
     the answer — and every group turns on one of them.  Not wired into a gate: its
     `gate` command and `scripts/return_matrix.baseline` are there for the gathering stream.
  2. **A static check on the emitted IR** (days, outside the compiler, the shape of the
     store-records checker): in a function with a nullable buffered result, a `return` of the
     buffer follows a fill whose source is tested or proven present.  It makes an omission
     loud at every such site, present and future.
  3. **One delivery routine for every return** (1–2 weeks, plus its mirror in the self-hosted
     port, proven by byte-identical emitted code) — only if step 1 keeps finding defects at
     different sites.
  **Not proposed:** carrying absence in the buffer itself.  It touches every one of the 598
  mentions, the image format on both implementations and the view-return optimisation, and
  would have prevented one of the four issues above.
- **A rewrite that moves a store's owner is checked by its own proof, and by nothing else
  on the way to a build.**  P2-D1 read off the emitted code
  ([p2-recursive-types.md § Defect 1](p2-recursive-types.md)): the result clause of
  `(R-HostStore)` runs inside the scope pass after the frees are placed, removes the one
  holder of a child's store on the premise that the field adopted the record by number, and
  leaves the frees as they were.  Whether the premise holds is a fact of the buffer a caller
  passed, which the clause's admission test does not read.  The rule one level up is already
  written and already built: after every rewrite, each store has one owner on every path,
  and the store records check exactly that, statically — over the 18 cells they report
  every function of the leaking form, one a clean run does not reach among them, and no
  other.  What is missing is where they run: `own_sweep.py` on
  the suite's cells, on demand, where no gate names it and no cell had this shape.
  **Proposed, for the builder's stream:** (1) the records run on every function a rewrite
  that names a free operator changed, in the debug build and the test runner, a `RED` there
  an internal error — the cost of that on the suite is not measured here; (2) such a
  rewrite's admission states the ownership premise it rests on in the trace
  (`LOFT_TRACE_HOST_STORE` says `admitted`, not why the adopt is by number), which
  REWRITE_REASONS.md already asks of a rule that gave grief; (3) the crossing pass feeds the
  records every probe it runs, as `run_probes.sh` now can.  Two rewrites run after the frees
  are placed (`host_store`, `host_result`); eight modules outside the scope pass name a free
  operator, and only these two were read.

- **What a place names is a property of each exit of a function, is recorded once per
  function, and is absent from the function's type.**  An out-of-line child's place is the
  SLOT (`(B-RefType-Return)`: *"`f(a)` names the slot itself so a whole write populates an
  absent field"*); a tagged in-line `S?`'s place is the PAYLOAD beside its tag
  (`(L-Null-Tag)`); a local `S?` is a pointer (`(L-Null)`).  Five channels carry a place — a
  `&` parameter, a local link, a place return, that return through a function value, and a
  link of it.  The place matrix
  ([p2-recursive-types.md § The place matrix](p2-recursive-types.md#the-place-matrix--defects-5-and-6))
  runs the 4 × 5 × 6 cells: 102 of 126 hold, and the 24 that do not are the cells where the
  channel holds an address that cannot say "absent" (P2-D7: a payload address has no tag to
  set or clear) or holds the slot with nothing to say it is one (P2-D6: the caller of a
  direct call reads the kind off the callee's definition, `src/parser/calls.rs:1516`, which
  a function value does not have).  Two functions of ONE type passed to one parameter answer
  `8` and `8589934600`, and one function with an exit of each kind loses a fill through both.
  The two channels right in every cell hold no address: the slot's own spelling, and the `&`
  parameter, which writes back through that spelling after the call.
  The rules already settle the meaning, twice.  `(B-Ref-Uniform)`: a link is written as its
  source is, *"a nullable slot … as its dense twin"*.  `(L-OutOfLine)`: *"the field's type
  stays `Tree?`; only the bytes differ"* — so the kind may not enter the type, which rules
  out curing P2-D6 the way `(O-Opaque)` handles the parameter index (two function types).
  What is left is that the place VALUE carries its kind, per exit.
  **Proposed, in rising cost:** (1) the place matrix as a gate beside the return matrix — it
  is generated, needs no model (each cell's answer is the control row's) and runs in a
  minute on the interpreter; its slot axis still lacks a nullable enum-with-fields slot, a
  keyed element, a tuple member and a mixed-exit function; (2) one rule sentence in
  `(B-RefType-Return)`: a place of record type names the slot when the slot can be absent,
  whatever its layout — the out-of-line clause, widened to the tagged slot; (3) the build,
  for the builder's stream to size: the cell a slot-place call already returns
  (`SLOT_FIELD_BIT`, `src/keys.rs:1399`) tells a child slot from the parameter itself at run
  time, and would need a third kind for a tagged slot, used by every call of a `&S?` result
  whether or not the callee is known.  **Assumed, not measured:** that this cell can carry
  the tagged kind; how many sites read a place's address directly; the cost of the tag on a
  call that today returns a bare address.

Not crossed yet in P2: the extensions listed in
[p2-recursive-types.md § What the two batches did not cross](p2-recursive-types.md#what-the-two-batches-did-not-cross),
and P0's rows in RULE_CROSSINGS.md and the slot matrix, which follow the fixes.

## P3 — the validation batch: what it found

The same stream ran P3 without changing loft ([p3-field-links.md](p3-field-links.md), probes
in [probes/p3-field-links/](probes/p3-field-links/)); measured on `tuxedo-loft2` at
`a441a9105` and on `main` at `0526fcd0e`, which answer alike but for P3-D7's neighbour and
one checker verdict.  **Field links hold wherever the cursor stands on a child field** —
the docs' `take_min`, insert, remove, rotate, splice, the rule's own sentences, record
update, operators, `match`, `par`, closures, a generator, a library, `#width 32`, a
browser, and 200 of 200 matrix cells — **and break at every root a walk starts from**: a
variable, a holder's field, a keyed element's field, 171 of 400 cells.

**A second batch** ran the list the first did not cross
([p3-field-links-history.md § The second batch](p3-field-links-history.md#the-second-batch-the-list-the-first-did-not-cross-2026-12-03)):
three more start places (300 cells, 139 not ok, both backends alike), a two-child node and
a `#width 32` file (the same 171 cells each, on both backends), `par`, a generator, an `index` collection,
an enum's variants, and the hand probes on `main`'s three configurations.  It raised no
new design question; it found one defect (P3-D17) and showed four recorded classes
reaching further (P3-X1).

**A third batch** closed the list
([p3-field-links-history.md § The third batch](p3-field-links-history.md#the-third-batch-a-library-a-browser-and-what-par-workers-share-2026-12-03)):
the matrix through a library and in a browser (the same cells as in one file), and a link
under `par` into what the workers share (25 programs).  No new design question; two
defects that are not in the link itself (P3-D18, P3-D19) and one more reach of C18
(P3-X2).  Nothing of this family's list is left to cross.

| ID | Kind | What | Evidence | Owed |
|---|---|---|---|---|
| P3-R1 | **Ruling (owner, 2026-12-03)** | **A write through a `&` parameter lands when the callee makes it, whatever place the argument names.**  The stored-back copy of P3-D5 is a defect, not a second meaning | six of nine argument kinds are live today; the copy loses an update (`alias/q08`) and stores into the wrong element after a removal (`q23`) | the sentence in `(F-ParamRef)` and a `@C` entry; the build of P3-D5; **a `freeze:broken` change**: a call that hands over an element with its vector, where the callee grows the vector and replaces the element, runs today and is refused under it (`q22`).  Reach: 51 call sites in 7 suite cells of 2,776 programs read, none in `lib/` or `tests/`; consumers and published libraries not measured ([the ruling](p3-field-links.md#the-owners-ruling-on-d5-and-what-it-reaches-2026-12-03)).  The break is avoidable under P3-C1; ✅ **built (K5, @C185, 2026-12-05)**: a write through `&` lands when the callee makes it; `q22` `q23` refused as the ruling says |
| P3-R2 | **Ruling (owner, 2026-12-03)** | **A link follows its element, and one whose element is removed names the removed object**: observable, changeable, its changes landing nowhere unless it is added again before its scope ends.  Where the vector is proved unaltered the code is today's | `follow/`: 10 walk probes, 8 use cases, 7 probes of the ruling; 54 of 2,607 walks registered in the self-hosted compiler | C13 (the build order), C14 (the sub-rulings) |
| P3-C1 | **Candidate — answered by P3-R2 (owner, 2026-12-03); carried as C12** | **A link to an element names the element its index or key picks, and an event ends it only when it can change which element that is**: growth at the end and a keyed add disturb nothing; a removal, an insert, a sort and a re-key stay refused.  Today the link is an address, so growth is refused for an allocator fact — and after the same growth a callee may replace the element and may not write one field of it | `element-link/`, 47 programs: ten events under the three meanings (address, position, identity); the index kept by hand answers right in every configuration | answered: P3-R2 goes further than this candidate — the link follows its element through growth, an insert and a removal (C13, C14), so growth disturbs nothing and P3-R1 breaks no running program; the build is the fourth kind of the link value of the first design note ([the use cases](p3-element-links.md#a-link-to-an-element--what-the-programmer-means-and-what-can-be-built)) |
| P3-D1 | Defect (`silent-wrong`) | re-pointing a local link that was bound to a VARIABLE writes the variable: `cur = &head; cur = &cur.next;` leaves `head` without its first node | 5 matrix cells, `link-root/k17` | ✅ **fixed by C18 step 3** (@C183): the variable lives in a head node; suite `B-OutOfLine/a-link-that-starts-at-a-local-walks-like-one-from-a-field`; two cells that asserted the old write corrected (`B-Ref-Write/a-link-to-a-borrowed-place…`, `F-ParamRebind/a-whole-write-through-a-link-to-a-plain-parameter…`) |
| P3-D2 | Defect (`silent-wrong`, store lifetime) | a `&Record` parameter called through a function value or a lambda and given a record stored in line reads it absent and loses every write; with a non-null field it frees a store twice; recursion is not needed | 80 matrix cells, `alias/q15`–`q17` | the compiler; P2-D6's channel meeting P2-D7's slot.  ✅ **for a non-null record, fixed (2026-12-05) by C18 step 4**: a call through a function value hands the place, and the callee writes into it (`q16`) |
| P3-D3 | Defect (`silent-wrong`, store lifetime) | a loop of write-then-step through a `&` parameter, started at a variable or a holder's field, writes the first node twice; six elements read a freed store; the store records are silent | 4 matrix cells, `link-root/k23`–`k28` | ✅ **fixed (2026-12-05)**: the write's construction buffer is cleared behind a slot write that took its record (`Data::slot_write_buffer`, both backends), an empty tagged field gets its record when a re-point takes its place, and a call through a function value or a lambda stores its temp-linked arguments back as a direct call does (`Parser::wrap_arg_write_backs`) — the matrix's `fnvalue`/`lambda` fill rows and the `vector<L?>` element rows with them.  `link-root/k23`–`k28` answer; `link_matrix.py` 600/0, `link_matrix_more.py starts` 300/0 on both backends.  Suite `B-Ref-Uniform/a-list-cursor-handed-on-through-any-caller-fills-the-place-it-names` |
| P3-D4 | Defect (`silent-wrong`, a soundness hole) | two `&` arguments naming nested places are admitted (`zap(t.left, t.left.left)`); a whole write through the outer ends the inner, whose write then lands in the next node built; the vector twin is refused | `soundness/r08`–`r08k` (7 probes) | ✅ **fixed (2026-12-05) by C15's ruling, @C184**: a call is refused where the callee writes the outer parameter whole, in its body or in what it calls, and through a function value (`src/scopes/nested_ref_args.rs`, `LOFT_NO_NESTED_REF_ARGS`); `nested/a04` `a07` `a09`–`a13` refused, `a01` `a03` `a06` `a08` run.  Two link LOCALS handed as the pair (`mid(d, c)`, `d` inside `c`) are still lowered through the stored-back copy (K5) and answer wrong until it goes.  Suite `F-ParamRef/two-ref-arguments-one-inside-the-other-are-refused-where-the-callee-writes-the-outer-whole` and its control |
| P3-D5 | Defect (`silent-wrong`, by P3-R1) | a `&Record` parameter given a record stored in line — a nullable or non-null record field, a record element — is a temporary stored back at return: stale both ways inside the callee, and a write the callee makes through the holder is undone (`old 5` for `new 5`); a variable, a scalar, text or vector field and a child field are live | `alias/q01`–`q26` | the compiler: a record stored in line is handed to `&` as its place — for a nullable one the slot, which is P2-D7's construction.  ✅ **for a non-null record, fixed (2026-12-05) by C18 step 4**: a whole write through a `&Rec` parameter is copied INTO the record its link names (`Parser::param_written_into`, `towards_set`; `LOFT_NO_PARAM_WRITE_INTO`), so the caller hands the place and stores nothing back (`q06` `q07` `q08` `q16`); `q22` `q23` are refused as the ruling says, and so are `element-link/c2a` `c2c` `s6` `x7` until a link to an element follows its element (K6).  The call-site guards a swap needed — the store protection of loft#2195 and the link write-back — are armed only where the callee or what it hands the parameter to still swaps (`Scopes::call_may_displace`).  A template's `&T` writes into the place per instance (P3-D29); ✅ **closed with K5 (@C185)**: the nullable place too — an empty `&R?` is given a record first; `alias/q01`–`q26` run or are refused as P3-R1 says |
| P3-D6 | Defect (store lifetime) | a link of a place return, re-pointed and written whole, frees a store twice; the store records report it | 13 matrix cells | fixed: a link bound to a place return views its argument, so the owner witness no longer takes it as a mint (`scopes::witness::returns_place`); the tuple-member twin of X1 the same way, a projection off `t.1` naming `t` as its base (`borrow_base_guarded`); guarded by `loft-suite/rules/binding/B-Ref-Uniform/a-list-cursor-from-a-place-return-or-a-tuple-member-walks-like-one-from-a-child.loft` |
| P3-D7 | Defect (store lifetime) | a `&S?` parameter given a variable that a closure in the same call reads: a freed store read, or freed twice; a closure nulling an ancestor of a live link runs silently on `main` and is refused on `tuxedo-loft2` | `alias/q14`, `soundness/r06` | ✅ **closed (2026-12-07)**: both refused at compile time on both backends — `q14` by `(L-CapHeap)` (@C185), `r06` as the call that writes an ancestor of a live link (@C184), its message now the field write it is rather than a vector's removal |
| P3-D8 | Defect (store lifetime, generics) | a whole write through a `&Node<T>?` parameter of a generic function frees a store twice, and its re-point is refused; the store records report it on `main` and not on `tuxedo-loft2` | `generic/g1`–`g4` | ✅ **fixed (2026-12-05)**: a `&Node<T>?` parameter's step into its own child is marked in the template (`Parser::TV_SLOT_FIELD`) and lowered per instance to the field the concrete twin tags, and every work ref an instance's rewrite mints is declared at its top as the twin declares its own; `g1`–`g4` answer on both backends.  Any other `&` to a field of an open instance is refused, naming the step that works.  Suites `G-Mono/a-generic-list-cursor-walks-and-writes-like-its-concrete-twin`, `G-Mono/a-generic-link-to-anything-but-its-own-child-is-refused`.  Open beside it: a refused `&` of an open recursive field leaves the local's type unknown, so two follow-on errors trail the refusal |
| P3-D9 | Defect (`silent-wrong`, a backend disagreement) | a small record a callee only reads is passed as its fields: `fn f(x: &integer, c: C) -> integer { x = 5; c.n }` answers 1 on the interpreter and under `--ship`, 5 under `--native` | `alias/q12` | `(F-ParamHeap)`: the three configurations agree.  ✅ **fixed 2026-12-05**: a whole write through a `&` parameter is a write of the place the caller handed over — to the value-record pass (`body_writes`' `through`, mapped to the caller's argument at each call), to the scalar and header hoists, and to `may_write_store` (`LOFT_NO_REF_PARAM_WRITES`); suite cell `F-ParamHeap/a-write-through-a-ref-parameter-is-seen-…`.  The rewrite census declines at 21 sites of the benches, each a loop or callee whose `&` write it could not see |
| P3-D10 | Defect (`silent-wrong`) | the stored-back copy of P3-D5 evaluates the argument's place a second time: `rep(v[nxt(k)])` runs `nxt` twice and replaces the wrong element; an `L?` field runs it five times and loses the write; a callee that changes the record the index is read from moves the write | `element-link/x1`, `x4`, `x5`, `x7` | goes with P3-D5's cure; a store-back kept anywhere keeps the index value.  ✅ **fixed with P3-D5 (2026-12-05)**: nothing is stored back, so the place is evaluated once (`x1`, `x5`); `x7` is refused with P3-D5's element rows |
| P3-D11 | Defect (`silent-wrong`, corruption) | a whole write through a local link to a keyed element writes the key field: the element is reachable by neither key and a `sorted` is out of order; the same write on the place keeps the key | `element-link/c10j`, `c10o` | ✅ **closed by @C186** (P3-D32): `c10j` `c10o` and the `index` twin `i10j` run on both backends |
| P3-D12 | Defect (`silent-wrong`, store lifetime) | a whole write through `&Rec` to a VARIABLE swaps the variable's handle: a plain parameter of the same variable reads the old record (`both(r, r)` answers `two:2`), a closure reading it reads a freed one or frees a store twice | `kind/r1`, `r2` | `(F-ParamHeap)` or `(B-Ref-Reshape)`'s refusal; goes with the write-into of the first design note.  ✅ **fixed with P3-D5 (2026-12-05)**: the write lands in the variable's record, which the plain parameter and the closure read (`TWO:20 TWO:20`).  Two suite cells that pinned the swap were corrected (`B-Ref-Alias/2195-…`, `B-Ref-Alias/one-place-named-…`) |
| P3-D13 | Defect (`silent-wrong`; a crash) | a function value, a lambda or a function parameter hides the callee's disturbance from `(B-Ref-Reshape)`: the pair `g(v[1], v)` is accepted where the call by name is refused — the write is lost after a growth, lands on another element after a removal, and with `&Rec` reads a corrupt reference | `element-link/f1`–`f4`, `s7` | ✅ **fixed (2026-12-06, @C187)**: `(B-Ref-Reshape)`'s call half reads a call through a function value — a value that holds one function answers as it (captures included, with the element's liveness), one that may hold any is taken to grow or remove from every argument that reaches a collection or a record field, for an element read or a `&` link it is handed; `(O-Opaque)` carries the sentence (rule owed 7).  Guards `binding/B-Ref-Reshape/an-element-handed-with-its-container-through-a-function-value-is-refused`, `…/a-function-value-that-cannot-disturb-the-container-runs` |
| P3-D14 | Defect (a crash) | an ancestor of a live link into a tree ends, and the link's next use is a WHOLE write: not refused, a corrupt reference — in the frame, in a callee by name, through a function value.  A field write or a read as the next use is refused | `element-link/f7`–`f10` | ✅ **fixed (2026-12-05)**: a link kept through its slot temp names what the slot names (`ViewWalk::inherit_linked_view`), and its re-read of the slot after a whole write is a use, not a bind (`ViewWalk::link_relink`, `LOFT_NO_LINK_RELINK_USE`).  On the way, a link THREE or more fields below the written one was never refused, and read the released record (a `nullable_slot_read` block named no place): the projection walk reads through it now (`LOFT_NO_SLOT_READ_PLACE`); `soundness/r09` closes with it.  Suite `B-OutOfLine/a-link-any-depth-below-a-field-written-whole-is-refused` and its control |
| P3-D15 | Defect (silent) | after a move in the body of a walk, `v[e#index]` names the element that followed `e`: `(I-Index)`'s own consequence fails, while the walk's place follows and the loop variable is copied with an advice.  `tuxedo-loft2` only | `follow/v2`, `v1`, `w1` | ✅ **fixed (2026-12-06)** at compile time (C13 step 4, in frame): `Parser::follow_moves_before_the_element` writes the fix-up beside each insert and removal it sees on the walked vector — `x#index` one off where the move lies before `x`; the element's own removal leaves the index (C14).  No use reads the walk table (a first build that did was withdrawn).  The moves are found by the walk's own place resolution, so a source built from a literal or held in a field counts (the first matcher keyed on a variable missed both).  The @C190 proof keeps `ix < k` across `ix -= 1` (`Prover::lowers`), or a `while` under a proving `if` lost its proof.  Matrix `d15` 39 cells, three backends; suite `iteration/I-Index/a-walks-index-follows-a-move-before-its-element` (32), `…-linked-element` (2), two cells in `I-Item/a-removal-proved-after…`.  A callee's move: P3-D39 |
| P3-D39 | Defect (silent) | a move made INSIDE a callee handed the walked vector (`drop_first(v)` in the body) left `x#index` the position `x` was read at, so `v[x#index]` named the element after `x`, and the loop variable was a copy whose writes were lost (matrix `d15/e11`) | `follow/u3`, `h4` | ✅ **built (2026-12-16)** for a callee that removes once, outside a loop, from the vector it is handed and does nothing else to it: the call goes to the callee's walk-followed form (`<callee>@wf<p>`, @PLN239 P4 step 4), which takes the index, the cursor and the keep by `&` and moves them beside its removal; the loop variable is read again after the call (`LOFT_NO_WALK_CALL_FOLLOW`).  Guard: the section `a-walk-follows-a-removal-its-callee-makes` of `I-Position/a-walk-follows-a-removal-through-a-function-value-that-may-hold-any-function`.  Any other move inside a callee keeps the copy (`(I-Index)`) |
| P3-D16 | Defect (`silent-wrong`; the checker sees it) | a nullable root variable set to NULL under a link to its field is not refused, where a new record is: a read through the link answers an arbitrary number, a write goes to a released record.  Both builds | `nested/r01`–`r03` | ✅ **fixed (2026-12-05)**: `t = null` on a local that OWNS its record ends a link into it as a new record does (`ViewWalk::null_released`, `LOFT_NO_NULL_REASSIGN`); a cursor that only views owns nothing and its own `null` ends nothing.  Suite `B-Disturb/a-nullable-local-written-null-ends-a-link-into-it` |
| P3-D17 | Defect (a crash: a store freed twice; the records are silent) | a whole write through a `&` enum parameter that gives the place a variant with fields where it held one without, or the reverse: a root variable both ways, a holder's field when the fields go.  The enum list that starts as `Nil` and is appended through `&Ls` is the common case | `uncrossed/e01`–`e06`, `v02a`, `v02c`; both builds, both backends | ✅ **fixed (2026-12-05)**: the literal's construction buffer owns nothing after the bind or the write that took its store — a once-bound struct-enum local a `&` links takes its literal by move (`literal_moves_in`), and a struct or struct-enum literal written whole through a `&` link resets its buffer behind the write (`pair_adopted_literal_buffers`); a tuple keeps its buffer, being written member by member.  Static, no new run-time test; `LOFT_NO_LINKED_LITERAL_MOVE=1` is the switch.  `uncrossed/e01`–`e05`, `v02a`–`v02f` answer; own_sweep CLEAN with the cure, CAUGHT without.  Suite `F-ParamRef/an-enum-written-whole-through-a-ref-parameter-releases-each-store-once` |
| P3-X1 | Reach (second batch) | four recorded classes reach further: the in-line record of C18 is also a variant's field and a `vector<L?>` element (126 cells); D6 is also a link rooted in a tuple member (13 cells, fixed with D6); D1 is silent on an enum root, with no refusal (`uncrossed/v01b`); D11 reaches an `index` (`uncrossed/i10j`) | `link_matrix_more.py starts`, 300 cells, both backends alike | ✅ **closed (2026-12-07)**: `link_matrix_more.py starts` 300/300 on both backends; D6's tuple member with D6; D11's `index` by @C186; the enum root (`v01b`) runs: a struct-enum local whose link steps into a variant's child lives in a head node (@C183), and an `is` test proves its subject present (`(N-Guard)`), so `&c.e` binds under it (`enumroot/` 19 probes); `v01a`, a holder's dense field stored in line, is refused naming the cure (declare it `τ?`), as its struct twin is |
| P3-D18 | Defect (a refusal the rule does not give; libraries) | a literal of a library's `pub` record, written into an optional slot from outside the library, is refused once the library has a `pub` field of that optional type: *"`__nullable<P>` is not `pub` in `mlib`"* — a name the programmer never wrote.  The slot may be the program's OWN struct's field, a `vector<P?>` element, a variant's field; a value through a variable is taken | `library/optional/o01`–`o08` (five refused, three mark the boundary); both builds, both import spellings, a file and a package | the visibility check: `(F-Visible)` says the literal is built.  No core library has such a field today; the other published libraries not read; ✅ **fixed** (re-measured 2026-12-07): `library/optional/o01`–`o08` give their answers on both backends |
| P3-D19 | Defect (`silent-wrong` on the C backend: a data race the language rules out) | under `par`, a write through a `&T?` slot parameter of a helper — the field link of this family — given the loop element's child is not refused: the interpreter stops in its run-time guard, `--native` and `--ship` let the workers write and release the parent's records.  Every other `&` shape, and the same write in the worker's body, is refused | `uncrossed/p11`, `p12`, `p15`, `p22`–`p25`; the boundary `p26`–`p28`; both builds; the store records silent | ✅ **fixed (2026-12-05)**: the worker-write analysis follows a slot cell (`cell = OpSlotTag(a.next)`, handed on as `OpCreateStack(cell)`) to the field it names, as it follows a `&` link (`par_writes::collect_refvar_links`); `p11`–`p13`, `p15`, `p22`–`p28` are refused at compile time.  Suite `C-Det/a-par-worker-handing-a-child-slot-to-a-writing-helper-is-refused`.  Open beside it: `p07`, a worker that only reads through `&nx(a)`, is refused because taking the place of an empty tagged child writes its absent mark |
| P3-X2 | Reach (third batch) | C18's refusal is missed through a place return: a link to `nx(h)` naming an in-line `L?` field, then stepped, frees a store twice or reads a corrupt reference; and eight matrix cells of C18 are refused with D18's message when the types come from a library | `uncrossed/r01`–`r03`; `link_matrix_cfg.py lib`; the store records report `r01`, `r02` | ✅ **closed by C18** (@C185): `r01`–`r03` run on both backends with clean records; `link_matrix_cfg.py lib` 600/600 on both |
| P3-G1 | Gap (refusal) | nothing BELOW a nullable record field stored in line can be linked or handed to `&` — `cur = &b.root.right`, `inc(x.a.n)` — where a non-null field, a child and a view bound first are taken | 32 matrix cells, `link-root/k18`–`k32` | ✅ **fixed by C18**: `k18`–`k32` run on both backends |
| P3-G2 | Gap (refusal) | a keyed element's field is not accepted by a `&` parameter, where a local link binds it | 25 matrix cells | ✅ **fixed**: `link_matrix.py`'s `helem` start (an `L?` field of a keyed element) runs 100/100 on both backends |
| P3-G3 | Gap (a rule to revisit) | `(B-OutOfLine)` refuses a whole write through a local link that went from a variable to a field; the `&` parameter makes that write | `link-root/k05`, `k15`, `k16`, `a02v` | ✅ **closed by C18 step 3** (@C183): the write lands for a local (`k16`, `kind/i3`); the clause now refuses only a local that keeps its frame slot (a parameter, a copied or captured local) |
| P3-L1 | Lint and docs | `walk-or-write` is silent on a list by design (no sibling is dropped), so `while slot.next != null { slot = slot.next; }` empties one silently; F21, LOFT_DECLARATIONS.md and `00-vs-rust.html` promise the warning without the exception | `lint/w1`–`w3` | LOFT_DECLARATIONS.md and `00-vs-rust.html` state the list exception, as DIAGNOSTICS.md does (2026-12-07; `w2` `w3` expect the unlink's answer); ✅ **closed (2026-12-07)**: the F21 issue says it too, and its shadow is regenerated |
| P3-D20 | Defect (`silent-wrong`; the `vector<S?>` of a linked `S`) | a stored `reference<P>` into a `P` held INLINE in a vector's element — a `vector<P?>` element (its `__nullable<P>` holds `P`), an embedded `W { p: P }`, a variant's `A { p: P }`, a recursive `vector<Tree?>` — reads the element's old place once the vector moves (`null`, or the old bytes), and a clear does not end it; both backends, main @ c8527ba0e5.  `Stores::finish` linked `P` but not the types holding it, so their vectors stayed in line (stride 24) | 14 cells, the session's `c145/` probes | **fixed** (2026-12-05): a type holding a linked one inline is linked too, to a fixpoint (`Stores::link_inline_holders`, `LOFT_NO_INLINE_HOLDER_LINK`); `(H-LongRef)` and @C145 say so.  The element stays the tagged record 5b placed, now out of line for @C145's reason.  Suite `heap/H-LongRef/a-linked-type-held-inline-moves-out-with-its-holder` |
| P3-D21 | Defect (`silent-wrong`; met fixing P3-D20) | a slice pattern over a vector of a LINKED struct took the four-byte record id for the record: `[Pt { x, y: 2 }, ..]` never matched, `[_, Pt { x, .. }, _]` bound `51539607561`, a struct-enum element matched no arm; both backends, main @ c8527ba0e5.  P3-D20's fix carried it to `vector<P?>` (the suite's `P-Point` cell) | 14 cells | **fixed** (2026-12-05): `read_slice_elem` derefs a linked element through `OpVectorRef`, asking `Parser::element_is_linked`, the test `element_store_size` already made; `(H-Stride)` names the slice pattern.  Suite `heap/H-Stride/a-slice-pattern-reads-a-linked-element-through-its-record-id` |
| P3-C2 | Decision (the owner's call) | a stored `reference<P>` into a `P?` slot's payload keeps reading it after the slot is set to `null` — scalars as they were, a `text` null — and a refill shows through; a holder's field `P?` the same.  No rule answers it: `(L-Null-Tag)` routes every reader through the tag, `(H-Removed)` names removals only | `c7`, `c7t` probes; main @ c8527ba0e5 | **fixed** (2026-12-05, [loft#2762](https://github.com/loft-lang/loft/issues/2762), the owner chose reading null): a referenced `P`'s payload is a record of its own (`Data::payload_has_home`), which every null channel ends (`(H-Removed)`, `(L-Null-Tag)`).  Suite `heap/H-Removed/a-null-written-into-a-nullable-slot-ends-the-record-a-reference-names`, `binding/B-OutOfLine/a-call-handed-a-holder-and-the-payload-it-nulls-is-refused` |
| P3-D22 | Defect (met fixing P3-C2) | the clear of a vector that is its store's whole root made the store again without its tombstones, so a stored reference into an element's heap read the old record: `v.clear()` of a `vector<Q>` whose `Q` holds the referenced `P`s; both backends, main @ c8527ba0e5 | `c8q` probe | **fixed** (2026-12-05): `Stores::clear_vector_release` keeps `Store::kept_positions` across the reset, as `OpDatabase` does |
| P3-D23 | Defect (met fixing P3-C2) | a tuple local's `P?` member written null and then filled again freed its record twice: the null dropped the member's pairing, so the fill was a plain put whose construction kept its claim; both backends, main @ c8527ba0e5 | `w7` probe | **fixed** (2026-12-05): `Scopes::member_write` keeps the pairing across a null.  Suite `heap/H-FreeTwice/a-tuple-member-written-null-then-refilled-is-freed-once` |
| P3-D24 | Regression (P3-D20's fix) | a `vector<(P, integer)>` of a referenced `P` crashed the interpreter (SIGSEGV) and was refused by the C backend: the `__tuple<…>` was linked, and its element reads took the record id for the tuple | `tl` probe; tuxedo-loft2 @ bdba6df01d | **fixed** (2026-12-05): a tuple stays inline (`Stores::link_inline_holders`).  The growth hazard it leaves is P3-D25 |
| P3-D25 | Defect | Defect (`silent-wrong`) | a stored reference into a tuple member of a vector element names a position, not a record: after `v.remove(0)` it reads the element that moved into the place (`R { r: v[1].0 }`; also a loop variable's member, a vector held in a field, a callee storing a member of its tuple parameter).  The filed repro (`tg`, appends only) answered right by luck | `tg` probe | ✅ **fixed (2026-12-06)** by refusal: `Parser::refuse_reference_into_a_tuple_element` refuses the reference where it is written (`(H-LongRef)` gained the clause, Contract: strained) — linking the tuple (the row's first idea) is what P3-D24 had to undo.  Matrix `d25` 10 cells, both backends; the forms that keep their record run.  Suite `heap/H-LongRef/a-stored-reference-into-a-tuple-element-of-a-vector-is-refused`, `…/a-reference-into-a-struct-element-or-a-tuple-local-keeps-its-record` |
| P3-D26 | Defect | a stored reference to a local `P?` reads freed memory after the local is set to null or reassigned; `(H-RefHome)` keeps no such record; both backends, main @ c8527ba0e5 | `w9` probe | fixed: the local is reassigned in place, and its null clears each reference the compiler proves still names it, refusing where it cannot tell — no run-time test (`Parser::referenced_record_write`, `Walk::resolve_nulls`); guarded by `loft-suite/rules/heap/H-RefHome/a-reassigned-home-local-writes-in-place-and-its-null-clears-the-references.loft` and its refusal twin |
| P3-D28 | Defect | a stored reference to a tuple local's `P?` member reads freed memory after the member is set to null or replaced (`t.0 = null`, `t.0 = P { … }`); both backends, main @ c8527ba0e5 | `w8`, `w8r` probes | ✅ **fixed (2026-12-06)** by refusal: a tuple local's member owns its record and has no in-place lowering, so a whole write of one a stored reference may name — made before the write, or either in a loop — is refused (`Parser::refuse_referenced_member_write`; `(H-RefHome)` gained the sentence, Contract: strained).  The checker missed it twice over: the graphs lost a value block written into a slot (`OpSetDbRef`'s value never reached `shapes_arg`) and never read through a slot (`h.r.n`); both fixed, with `OpEvacuate` modelled so the wider read stays clean.  `own_sweep.py` scores a refusal cell's switched run compiled only.  Suite `heap/H-RefHome/a-whole-write-of-a-tuple-member-a-stored-reference-names-is-refused` (`@catches: LOFT_NO_MEMBER_HOME_REFUSAL`, CAUGHT), `…/a-tuple-member-written-before-its-reference-is-made-is-kept` |
| P3-D27 | Defect (`silent-wrong`) | `h.t.0 = null` on a stored tuple field's `P?` member leaves the member present; both backends, main @ c8527ba0e5 | `st2` probe | ✅ **fixed (2026-12-06)**: wider than filed — every whole write into a tuple member's tagged slot reached through a place (a field, an element, a field of a field, a parameter's field) went into the slot's READ, so a `null` and any value into an absent member were lost; a value over a present one landed.  The place arrives as the tag's pick, and `Parser::tagged_slot_of_pick` hands `towards_set` the slot, written as a field's `S?` slot is (`(L-Null-Tag)`, Contract: settled).  Suite `layout/L-Null-Tag/a-whole-write-into-a-tuple-members-slot-through-a-place-goes-through-its-tag`, `…-referenced-tuple-members-slot-writes-its-record` |
| P3-D29 | Defect (met building C18 step 4) | a template's `&T` parameter (`slot: &B.Item`) is lowered once for every instance, so an instance whose `T` is a record keeps the handle swap of P3-D5 and P3-D12: the write is not seen through a second path, and the caller's protection and write-back stay armed for it | `interfaces/G-Companion/companion-types-in-generic-parameters-and-hints` (`take_and_replace`) | the monomorph lowers the whole write per instance, as a template's field write is (`TV_FIELD_SET`).  ✅ **fixed 2026-12-05**: the template keeps its own lowering beside the value (`TV_PARAM_SET`) and an instance whose `T` is a record writes into the place (`Parser::lower_instance_param_write`) |
| P3-D30 | Defect (`silent-wrong`, store lifetime; met on K6) | a whole write through a link to a LOCAL record from a record read in another place — a vector element, an in-line optional field, a hash, sorted or index element, a `??` over one — installed that record instead of copying it: the local named the element, a write through the link changed the collection, and the local's end released the element under its owner (a double free on both backends; `p = &l; p = v[0]`) | `k6rp/D_*`, `F_*` scratch matrix (18 cells, both backends) | fixed: `amp_rhs_is_place` names every in-line or element read (`@FR-B-Ref-Write`); an out-of-line child stays the chain step it is.  Guard `binding/B-Ref-Write/a-whole-write-through-a-link-to-a-local-copies-a-record-read-from-any-place` |
| P3-D31 | Defect (`silent-wrong`, store lifetime; met on K6) | `p = &l; p = &h[k]` — a record link to a variable re-pointed to an element of a keyed collection — was taken as the whole write of P3-D30 (a keyed lookup is no place read), while a re-point to a field or a vector element was refused as a retype | `k6rp/A_hash`, `A_sort`, `A_idx` | fixed: refused (`record-link-kind`, `(B-Ref-Repoint)`'s record kind).  Guard `binding/B-Ref-Repoint/a-record-link-to-a-variable-re-pointed-to-a-keyed-element-is-refused` |
| P3-D32 | Defect (`silent-wrong`; K6's `c10j` `c10o` `i10j`) | a whole write through a link to a keyed element wrote the new record's key fields: the collection held a record no key found, under either key; handed to a `&` parameter the callee writes whole, the same | `element-link/c10j`, `c10o`, `uncrossed/i10j`; `k6key/` scratch (local and field collections, hash, sorted, a two-key index) | fixed: the write keeps the key it sits under (`Parser::keyed_link_write`, `(Col-Assign)`), and the hand-off to a whole-writing callee is refused (`keyed_link_refusal`).  Guards `collections/Col-Assign/a-whole-write-through-a-link-to-a-keyed-element-keeps-its-key`, `…/a-link-to-a-keyed-element-handed-to-a-callee-that-writes-it-whole-is-refused` |
| P3-D33 | Defect (`silent-wrong`; found on the way, by `c04`) | a whole write of a subject from a capture TWO child records inside it — a capture taken out of a capture, or one a nested sub-pattern binds (`Neg { e: Neg { e: inner } }`) — copied the record the write had just released: the subject read `null`.  In a frame on `main` too; through a `&` parameter since @C185 wrote into the place | `c04`; the matrix of eighteen forms in the cell | ✅ **fixed (2026-12-06)**: a capture is a view the author named, so a read rooted at one resolves on to the subject's place, and a guard's capture binds open as views for the arm (`@FR-P-Cap-View`; `scopes::places`, `ViewWalk::resolve_view_root`, `ViewWalk::open_guard_captures`; `LOFT_NO_NESTED_CAPTURE_VIEW`).  Suite `P-Cap-View/a-capture-nested-in-a-capture-is-a-view-of-the-subjects-place`.  The store records do not see it (MISS with the cure off): a record released inside a store that lives on is below what they track, the gap the view-copy cells in `tests/catches_records.baseline` share |
| P3-D34 | Defect (`silent-wrong`; found on the way, by `follow/w9`) | a function value was read as the one function its literal binds name when another bind named none: `g = noop; if c { g = p }` was `noop` to the scope pass, so a walk took `g(v)` to remove nothing and its loop variable read the next element (`a c c d`); the walk's own analysis read `g = flip` (a function bound by name arrives as its definition number) as no function at all, and read the function values of the function it rewrites off a body it had taken out, so `g = flip; g(v)` inside a walk over `v` reordered at run time (a halt) where `flip(v)` is refused | `follow/w9`; the matrix in `I-Position/a-walk-follows-a-removal-through-a-function-value-that-may-hold-any-function` | ✅ **fixed (2026-12-06, @C187)**: a bind that names no function makes the local unknown (`scopes::phase::collect_fnref_targets`), the walk's collector answers a called local only where every bind names a function and reads `g = flip` (`walk_replace::collect_fnref_targets`), and the walk's call effects read the snapshot's targets (`collect_call_effects`).  `w9` is refused at compile time; a value that may hold any function keeps the halt.  Suite `I-Position/a-walk-follows-a-removal-through-a-function-value-that-may-hold-any-function`, `…/a-reorder-under-a-visible-walk-is-refused` (a local holding one function), `…/a-reorder-under-a-running-walk-halts` (a local bound from a function and a parameter) |
| P3-D35 | Over-refusal (found by `follow/n1`, `element-link/c11a`) | a growth was taken to move every place below its container, so a `&` link into a collection an element HOLDS — `e = &c.teams[1].parts[1]` beside `c.teams += …`, in the frame, through a callee, or handed to one beside `c` — was refused, where the collection keeps its record (layout.md `(L-Ref)`) and the write lands | `follow/n1`, `element-link/c11a`, `soundness/r02` (a link to an out-of-line child: a read and a field write run, a whole or `null` write stays refused); the matrix in the two `B-Disturb` cells below | ✅ **fixed (2026-12-06, @C189)**: a growth ends the places one element read below its container and none deeper; a place grown at two depths ends those between (`ContainerAt::deepest`), the walk takes it as its `reach`, and the call half spares an argument read further below (`arg_element_depth`).  Switch `LOFT_NO_GROWTH_REACH=1`.  Suite `binding/B-Disturb/a-growth-leaves-a-place-inside-a-collection-an-element-holds` (runs) and `…/a-growth-ends-the-places-one-element-read-below-its-container` (the refusals that stay) |
| P3-D36 | Defect (a crash, run time; found by `uncrossed/p12`, `p15`) | a `par` worker writing through a `&` link to its input's out-of-line child — a field write, a helper by name or through a function value, a link bound to a place return — was not refused: since the link word (C18 5c) such a link is bound as the child record (`OpRefFromChildRec`) into a local typed as the record, and `par_writes::collect_refvar_links` read only a `&` local or a slot cell (P3-D19), so the write reached the read-only parent store and the run panicked | `uncrossed/p12`, `p15` | ✅ **fixed (2026-12-06)**: `collect_refvar_links` takes an `OpRefFromChildRec` bind as the link it is.  Suite `concurrency/C-Det/a-par-worker-writing-through-a-link-to-a-child-is-refused` |
| P3-D37 | Lost write (C14, G2; `follow/u1`) | a loop variable was copied at ANY removal from its vector (`(I-Item)`), so removing the later duplicates of the current element and then marking it lost the mark in every round, with an advice — where the removal provably lies after the current element and moves nothing of it | `follow/u1` | ✅ **built (2026-12-06, @C190)** for the part the compiler can prove: a removal `v.remove(k)` reached only where `x#index < k` held (a loop head, an `if`, `&&` read), neither written since, leaves the loop variable a view (`scopes::index_proof`).  `u3` and `u8` need the run-time position and stay with C13 step 4.  Switch `LOFT_NO_INDEX_PROOF=1`.  Suite `iteration/I-Item/a-removal-proved-after-the-current-element-leaves-the-loop-variable-a-view` |
| P3-D38 | Refusal lifted (C13 step 1, P3-R2; `element-link/c1a`, `c8a`) | an append under a `&` link to an element in the link's own frame was refused (`(B-Ref-Reshape)`): an append changes no position, so the link's own projection names its element again after it | `element-link/c1a`, `c8a` | ✅ **built (2026-12-06, @C191)**: `scopes::link_reaim` binds the link again after each append the view walk can follow (inline, in order, the statement not naming the link, no other event since; an `if`'s arms must agree, a loop body's bind stays in the body).  An integer index written after the bind is read from a copy taken at the bind (`s9`); a loop's appends are followed in its body, which is walked again while a link it shakes stays shaken.  An insert, a removal, an index the compiler does not evaluate again and a callee's growth stay refused.  Switch `LOFT_NO_LINK_REAIM=1`.  Suite `binding/B-Ref-Reshape/a-link-follows-its-element-across-an-append-in-its-frame`; four refusal cells now write the index after the bind to keep their refusal |

**Two design notes** (for the owner; none is built here), in full in
[p3-field-links.md § Design notes](p3-field-links.md#design-notes):

- **A cursor has one meaning and three implementations, and the layout of the place picks.**
  A child field's link holds the slot; a variable's holds the variable; a record stored in
  line has no link at all — a `&` parameter gets a temporary stored back at return, a local
  link gets the payload's address.  `(B-OutOfLine)` says the layout is not observable, and
  it is in five ways: what `&` can name (G1, G2), when a write lands (D5), whether a
  function value carries the link (D2), whether a link can walk away from where it was
  bound (D1, G3), and a loop's second turn (D3).  The refusal clause of `(B-OutOfLine)` is
  the rule conceding it: the `&` parameter lands the write the clause calls impossible.
  This is the third note of P2's set arriving from the other side — a place's KIND is
  missing from the link, as it is from the place return.  Proposed: the link matrix as a
  gate (600 cells, 1 min 44 s on the interpreter); the four rule sentences of § Rules owed;
  then a link value that carries its kind at run time, and an in-line record handed to `&`
  by its address.  **Investigated** ([five
  alternatives](p3-field-links.md#the-first-design-note-investigated-where-a-link-keeps-the-kind-of-its-place)):
  a parameter carries the kind at run time and a local link has it fixed at compile time,
  which accounts for 167 of the 171 failing root cells.  A run-time kind for every link was
  recommended and is withdrawn on the owner's objection — the emitted C reads the tagged
  cell three times a loop turn.  **Recommended instead: give the PLACE one shape per type
  at compile time** — a linked variable of a recursive type takes the field shape (the
  head node written by hand is right in 500 of 500 cells on both backends), a holder's field of such a type
  is stored out of line, a whole write through `&Rec` is written into the record — so a
  link has one kind and the parameter's tag can go.  It does not give P3-C1's element link.
- **The step and the unlink differ by one `&`, and no lint can guard a list.**  A limit of
  the spelling the owner chose over Rust's types, to be stated where the feature is taught.
  **Ruled and built**: removal is the word `l#remove`, the spelling refused — C16, `@C192`.

Rules owed: seven — the first ruled (P3-R1); the second ruled (C15); the third, fourth and fifth dissolve under C18; the sixth is C13's text for `(B-Disturb)`, with C14 for its last event; the seventh is `(O-Opaque)`'s sentence for a disturbance (P3-D13).  Features wanted: none.

## P13 — "cannot" claims expire (XS–S)

@PLN231 W1d made every refusal in VS_RUST.md cite an `@EXPECT_ERROR` cell.  Extend that to
the user docs: a lint that lists each sentence in `LOFT.md`, the `LOFT_*.md` pages, `STDLIB.md`
and `CAVEATS.md` that says loft cannot or does not do something, and requires a cited cell
that turns red when the restriction is lifted.  The count of uncited claims becomes a ratchet
that only goes down (`doc_lint.py` or `rule_tags.py fences` hosts it; P13 picks the one with
the closer shape).

Each uncited claim is evaluated as the passes evaluate a probe (§ Rules and features): a claim
that a rule states becomes a refusal cell; a claim no rule states needs the rule first; a
claim that is stale goes, and the feature it denied is recorded as shipped.

**A first probe** ([p13-cannot-claims.md](p13-cannot-claims.md)): 278 claim lines in the ten
user docs, 28 run, 22 hold and 6 are stale; one defect by a route round a refusal (P13-D1: an
append through a link is not given by the walk); the lint and the ratchet are not built.  P6's
extra crossings, the same blind spot in the proofs: [p6-extra-crossings.md](p6-extra-crossings.md).  P7's analysis: [p7-match-completeness.md](p7-match-completeness.md).  P8's: [p8-recursion-depth.md](p8-recursion-depth.md).

## Passes

One row per finished pass.  A pass is finished when nothing it found is left open.

| Pass | Probes | Found | Fixed in | Cells graduated | RULE_CROSSINGS rows | Claims checked: holds / stale / wrong / missing | Rules written | Features recorded |
|---|---|---|---|---|---|---|---|---|
| P4 record update | an 81-cell batch; the re-run 148 of 148 cells and the view matrix 84 of 84, both backends | 46 rows: 30 defects, 3 gaps, 3 refusals no rule stated, 1 ruling (P4-R1), the rest notes and bars | `tuxedo-loft2` | 14 suite cells | 0 | not counted ([p4-record-update.md § What exists](p4-record-update.md#what-exists)) | `(F-ParamRebind)`, `(F-Render)`, `(I-RangeFrom)`, `(Slice-Value)`; U3, U4 (`@FR-R-Rebind`); @C194 | — |
| P6 presence and narrowing | a 95-cell batch on four configurations, all right; on main 20 of 80 wrong | 8 defects (P6-D1–D8), 1 deviation (loft#2924), all fixed | `tuxedo-loft2` | 7 suite cells, 1 Rust test | 0 | F1, F2, F38, F96, F129, `LOFT_CONTROL.md`, the loft-write skill, `STDLIB_RUNTIME.md`: hold; `LOFT_OPERATORS.md`'s proof sentence: stale, rewritten | `(N-Guard)` extended: where a proof ends, a lambda's names, a capture; `(F-Exit)` (@C208, C1) | none raised |
| P15 expressions and evaluation order | the precedence matrix 338 cells, the order matrix 359, 42 hand cells, on four configurations | 7 defects (D1–D7), 3 gaps (G1–G3), one question ruled (C24-R1) | `tuxedo-loft2` | in [p15-evaluation-order.md](p15-evaluation-order.md) | 0 | `LOFT_OPERATORS.md` and `grammar.md`'s precedence: hold; the unary paragraph's reason: wrong (G1); @F27, @F31, @F37: hold | `(E-Left)`, `(F-ParamHeap)` | — |

## Documentation

- [ ] [STABILITY_METHOD.md](../../STABILITY_METHOD.md) § The feature crossing pass — corrected by P0's measurement if its premise does not hold.
- [ ] [RULE_CROSSINGS.md](../../RULE_CROSSINGS.md) — one row per rule pair each pass exercised (in its history companion).
- [ ] The user docs (`LOFT_*.md`, `STDLIB.md`, `CAVEATS.md`) — each limitation a pass finds lifted or stale is corrected; each remaining one cites its cell (P13).
- [ ] The feature catalogue — every family's `@F` issues re-read and corrected by its pass (§ Feature & docs check), a missing one opened, the shadow regenerated (`make features-fetch && make features-gen`).
- [ ] The `loft-write` skill — a known bug or workaround a pass fixes is struck.
- [ ] CHANGELOG.md — the user-visible fixes, under Bug fixes.
- [ ] `doc/claude/formal/` — every rule a pass writes or extends (§ Candidates), with its `OPEN:` line, and the composition sentences.
- [ ] DESIGN_DECISIONS_SYNTAX.md `@C168` — extended to every item if the owner takes C4.
- [ ] The bars (OCAML_BAR.md, LUA_BAR.md) — a row a pass shows stale is re-measured.
- [ ] Each feature candidate the owner takes — its own plan issue, linked from § Candidates.

## See also

[@PLN231](../231-against-rust/README.md) (the worked example) ·
[STABILITY_METHOD.md](../../STABILITY_METHOD.md) · [RULE_CROSSINGS.md](../../RULE_CROSSINGS.md) ·
[SLOT_MATRIX.md](../../SLOT_MATRIX.md) · [DEBUG_PROBES.md](../../DEBUG_PROBES.md) ·
[bars/](../../bars/README.md)
