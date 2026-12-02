<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# STABILITY_METHOD.md — find dual invariants, move algorithms to their data, then de-duplicate

The working method for turning a grown codebase into a stable one.  It is
[GOALS_MEMORY.md](GOALS_MEMORY.md) Goal E ("one home per fact", robustness by subtraction)
expressed as a **procedure with three separated passes**.  The separation is
the point: each pass produces a complete artifact before the next starts, so
the survey is never invalidated by the repairs, and the repairs are never
improvised without the survey.

The method exists because of a measured failure class.  Six bugs fixed on
2026-06-10/11 (#313, #314, #316, #318, #322, #323, #328) shared one anatomy:
**a single fact was implemented in two or more places, and the places
disagreed** — a flag and a layout answering "is this field split?"
differently per parse order (#313); five sites each deciding "who frees this
store" (#316/#323); a cache manifest claiming to cover inputs the parser
loaded behind its back (#322); the parse erasing pointer-ness that the docs
and the layout still asserted (#328).  None of these were typos or logic
slips — each was a *structural* defect: the invariant had no single home, so
the copies drifted.

## The trigger — a condition-thicket means the structure, not the logic, is wrong

Dual-home drift is one shape.  The other arrives over time on a structure that
was *fine when it was designed*.  A data structure is right for the features it
was built to carry — not in the absolute.  As later features and fixes pile on,
the implementations behind it accrete tests and branches: *"four tests on an `if`
to get into a branch with another `if`."*  That condition-thicket is the signal —
not a logic slip, not a coding-skill gap — that the structure has crossed an
inflection point and is now the burden.

This is the field's oldest principle, not a loft one.  Brooks: *"show me your
tables, and I won't usually need your flowcharts; they'll be obvious."*  Pike's
Rule 5: *"data dominates — if you've chosen the right data structures, the
algorithms will almost always be self-evident."*  Torvalds names the smell exactly:
good code *"rewrites it so that a special case goes away and becomes the normal
case"* — the condition-thicket IS his special-case-that-should-not-exist.  What
those quotes omit, and what this section adds, is the corrective: even their authors
refactor their core structures *constantly* — you do not get the structure right
once and keep it.  So the working skill is not "pick the perfect structure" (you
can't, see below); it is recognizing *when* the one you have has become the burden.

The mechanism is the same drift in a different dress: the algorithm needs a fact
the structure does not carry, so every site **re-derives** it — order-dependently,
with special cases — and the re-derivations diverge exactly like dual homes do.
loft's vector element-nullability is the worked case: *"is this element nullable?"*
lives nowhere — it is emergent from whether the element resolved to
`Enum(__nullable<S>)` or `Reference(S)`, decided at **parse time** (so it depends
on definition order), and the `not null` opt-out is *lost* once it collapses to the
dense form.  The fact is then re-derived across ~188 sites; a forward-referenced
element (`enum E { V { f: vector<S> } }` with `struct S` defined after `E`)
silently misses the rewrite and corrupts discriminant reads on both backends.  No
single edit was wrong; the accumulation is.

The recognition is itself a skill — separate from logic or fluency, and learnable.
Its most useful form is *felt*: when you are **stuck or thrashing** on a complex
topic — the change keeps wanting more tests, it feels harder or longer than it
should for what it does — that difficulty is itself the signal.  Like the rest of
this method it is a **sight discipline, not a willpower one** (the engineering-rigor
framing): being stuck means *suspect the structure*, not redouble the effort or add
care.  Concretely: **when a fix wants to add one more condition / branch /
special-case to re-derive a fact, especially a fact already re-derived elsewhere —
stop.**  That edit is condition #189; the correct move is to evolve the structure so it *carries* the
fact (here: an explicit element-nullable bit, with `__nullable<S>` synthesized by a
single lowering pass once all types are known), and let every site just read it.
Structures decay into burdens over a feature's life — budget for the evolution
instead of paying interest on the thicket.  Then run the three passes below to move
the now-named fact into its home.

And this is **not avoidable** — that is the point, not a caveat.  You cannot design
the perfect structure upfront: *which* facts it must carry is fixed by use cases and
bugs that do not exist until the code is built and exercised.  A structure decaying
into a burden is therefore the expected trajectory of a *living* one — not a logic
fault, not a foresight gap, not a sign someone designed it badly.  So the
professional move is neither chasing a perfect upfront design (impossible) nor
silently patching the thicket forever (paying interest) — it is to **understand it
is happening and signal it**: the moment a fix wants condition #189, record the
thicket as a pass-1 finding ([STABILITY_SWEEP.md](STABILITY_SWEEP.md)) naming the
fact the structure fails to carry, so the evolution is decided *deliberately* — with
the use-case-and-bug knowledge that exists now and did not before — instead of
quietly becoming condition #190.  The signal is the deliverable; the refactor
follows from it.

## Pass 1 — the sweep (find and document; do not fix)

Walk the whole body of code with one question: **which facts are asserted in
more than one way?**  The tell-tale shapes:

- a **flag and a derived structure** that answer the same question (a
  `*_d_nr` marker vs the registered layout);
- a **parse-time decision re-derived at codegen time** (or at cache-load
  time, or on the native backend);
- **two encodings for one value** (a null sentinel and a zero default);
- **one field carrying several meanings** (a deps list that is liveness here,
  ownership there, a type marker elsewhere);
- a **document asserting semantics the code does not implement** (the spec is
  a home too).

For every find, write a catalog entry (the live catalog:
[STABILITY_SWEEP.md](STABILITY_SWEEP.md)) containing four things:

1. **The invariant, in one sentence** — the fact itself, stated so a reader
   can check any site against it ("a struct field's layout is whatever
   `fill_database` registered — nothing else may answer layout questions").
2. **Every home** — each place the code (or a doc) asserts, caches, or
   re-derives the fact today, with `file:line`.
3. **The natural home** — which *data structure* the invariant belongs to.
   This names where the algorithm will eventually live (pass 2), and is the
   one judgment call in the entry: the home is the structure whose lifetime
   and mutation already match the fact's (layout facts live with the layout;
   ownership facts live with the store allocator; encoding facts live with
   the type that is encoded).
4. **The probe and its verdict** — a minimal program that makes the homes
   disagree, run on both backends.  A probe that breaks becomes a GitHub
   issue plus an `#[ignore = "stability-sweep: #NNN"]` test; a probe that
   holds is recorded as "probed, held" — coverage is a result too.

**No fixing during the sweep.**  A mid-sweep fix re-shuffles the ground being
surveyed: it moves homes, invalidates recorded line numbers, and — worse —
spends the fresh diagnostic context on one instance instead of the class.
The discipline mirrors the matrix-first debugging rule: the urge to fix is
the signal the survey is not finished.

## Between the passes — fix the known bugs first

**Fix as many open bugs as possible BEFORE the pass-2 rewrite (user,
2026-06-11).**  Each fix sharpens the contract between the routines the
relocation will touch: a routine whose edge cases are correct documents its
own obligations, while a buggy one leaves the mover guessing which
behaviours are contract and which are accident.  The sweep's findings list
is therefore also the fixing queue — work it down (ordinary bug-fix rigor,
one issue at a time) until what remains is exactly the structural moves
pass 2 exists for.

## Pass 2 — move each algorithm to its data structure

For each catalog entry, relocate the deciding logic INTO the natural home
named by the entry: the data structure whose state the invariant describes.
After the move, every former site *asks* the home instead of *re-deriving*
the answer.

This is the structural fix, and it is different from "deduplicate the code":
two textually different sites cannot be merged while each owns part of the
decision, but both collapse trivially once a method on the right structure
answers the question.  Worked precedents:

- `Parser::fn_ref_field_is_split` (#313) — read/write shape stopped
  consulting a parse-order-mutable flag and started asking the registered
  layout: the layout is the structure whose state IS the answer.
- `free_named`'s cascade (#323) — capture lifetime moved into the store
  allocator's free path; the scope analysis now only decides *not to emit*
  a free, never *who owns*.

A move is complete when the old sites contain **no remaining copy of the
decision** — only calls.  Each move is an ordinary change with the ordinary
gates (probes from pass 1 re-run as its verification matrix; both backends).

**When to run pass 2 (user, 2026-06-11): in a quiet stretch — when there is
not much rewrite activity in flight.**  Relocations cut across the same
files feature branches touch, so running them concurrently multiplies merge
conflicts and re-introduces drift while homes are mid-move.  The catalog is
deliberately durable for this: it waits, fully specified, until a low-churn
window (typically right after a release ships, before the next dogfood wave
starts), and each entry names everything needed to execute the move cold.

## Pass 3 — remove the duplications

Only now delete: the flags nobody reads, the re-derivations that became
calls, the second encodings, the dead guards that compensated for drift
between homes.  Deletion is last because pass 2 made it *safe* — each
removal is of something demonstrably unused (the usage-sentinel test from
the engineering-rigor skill applies: route the suspect through a loud
chokepoint, run the suite, delete on silence after a positive control).

The pass-3 deliverable is negative diff with the pass-1 probes still green.
Goal E's check applies verbatim: the robust version is the shorter one.

## Why three passes and not one

Fixing during the hunt optimises locally: each fix is reasonable, but the
catalog ends up describing a tree that no longer exists, the natural homes
get chosen one-at-a-time without seeing the whole family, and duplications
get "fixed" by patching both copies (which *preserves* the dual home).  The
separation forces the three different judgments to each happen with full
information: *what exists* (pass 1), *where it belongs* (pass 2), *what can
go* (pass 3).

## The precondition — the consolidation is only as safe as the test corpus it answers to

Pass 2 replaces many sites that each re-derive a fact with ONE analysis the sites
read.  That replacement is safe **only when a body of working examples already
exists that a *wrong* version of the new analysis would visibly fail against** —
otherwise the unified analysis is as brittle as the scar tissue it replaces, just
with fewer lines and more confidence (and confident-and-wrong hides longer, so it
is worse).  The go/no-go before generalizing is therefore not "do I understand the
fact?" — a clean story is always available — but *"is there a corpus where a wrong
me fails?"*  If the corpus cannot falsify a wrong version, the consolidation is
premature, regardless of how clear the invariant looks.

The corpus is not separate work — it is what the instance-era *produced*.  Each
symptom-fix in the bug history (#316/#323's five free-sites; the over-free class's
~16) shipped with a regression test, and **those tests are the durable
specification, decoupled from the implementation that motivated them**: a test pins
a *behaviour* (leak-free + value-correct + both backends), not a code path.  So the
unified analysis is correct precisely because it must satisfy every accumulated pin
at once.  Two consequences for pass 3 (remove the duplications):

- **Delete the fix, keep its test.**  The scattered code is disposable; its test is
  the constraint.  Removing a test with the code it guarded silently reopens the hole.
- **The generalization is only as sound as the corpus's ground truth.**  A pin
  validated by a weak test — agreement-between-two-binaries, or leak-only that misses
  value corruption (cluster V: interp-clean + leak-free still hid native corruption) —
  is a blind spot a brittle analysis passes while feeling safe.  Audit inherited pins
  for value AND length AND leak on BOTH backends before trusting them as spec.

This is why the order cannot be reversed: the heap model's specification had to be
*discovered* one failing case at a time, and the tests are where the discovery got
recorded.  @PLN85's join-aware ownership analysis (`src/use_analysis.rs` — built
inert, validated against an 87-cell boundary matrix *plus* the accumulated per-fix
regression suite, then landed gated off-by-default) is the worked example; see
[plans/85-store-lifetime-retirement/ownership-analysis-gaps.md](plans/85-store-lifetime-retirement/ownership-analysis-gaps.md).

## When the fix WIDENS what flows, sweeping the class is a precondition

The consolidation above replaces many sites with one.  The narrower cousin — one shared
helper is wrong, and the sites that call it inherit the defect — has a trap the precondition
section does not cover: **a fix that turns a rare input into a common one arms every sibling
you did not fix.**

Worked example (2026-08-25, `Function::depend`).  Nine sites looped over a dependency list
calling a setter that REPLACES rather than appends, so every list silently collapsed to its
last element.  Six were the filed defect.  Fixing those six is precisely what makes lists of
length > 1 reachable — and the other three sat downstream, ready to collapse the newly
multi-element lists the fix had just made possible.  Sweeping the class was therefore a
precondition for the six-site fix being safe, not a tidy-up afterwards.  *"I will get the
others later"* is a regression scheduled for later.

Two habits make that sweep reliable:

* **Screen by the SETTER, not by the iterated expression.**  Grepping the obvious shape
  (`for … in ….depend()`) found the six known sites and read as complete.  Screening instead
  for *the replacing setter called anywhere inside a loop* found nine — including a
  save/restore pair whose SAVE side looped correctly over the whole list while its RESTORE
  side collapsed, an asymmetry that had been visible within its own six lines for as long as
  it had existed.
* **Prove the screen is not vacuous before believing its zero.**  Run it against
  `git archive HEAD` and check it reproduces the count you already know by hand — here 9 on
  the pre-fix tree, 0 after.  A screen that cannot find the bug you have already found is not
  evidence that no others exist.  Same discipline as `make profile-corpus`.

**A second instance, and it inverts the intuition** (2026-08-25, the `*Nullable` swap).  The
same family had TWO duplicated lists: a swap table, duplicated *deliberately* with a comment
saying why (*"kept inline… so the dispatch table stays grep-discoverable from both swap
sites"*), and a wrapper-getter list that nothing defended.  **The defended duplicate stayed in
sync across all three copies; the undefended one drifted** — one copy was extended past the
integer wrappers and another kept the four it was born with.  So the lesson is not "never
duplicate": it is that a duplicate kept on purpose still needs something other than memory
keeping it honest.  The copy is now one function, and the remaining pair has a gate
(`doc_hygiene::the_nullable_swap_tables_do_not_drift`) that pays for the discoverability trade.

**And it drifted on a channel nobody was checking.**  Every cell of that matrix answers the
same VALUE either way — the defended read yields `null` whether or not the swap applied — so a
value-based probe of the exact 2×2 comes back clean and reads as a pass.  The difference is on
the REPORT channel: a defended site that still logs.  Before building a matrix, name the
channel each cell is scored on, and check the one the mechanism actually acts on; see
[DEBUG.md](DEBUG.md) on captured-but-uncompared channels.

And **bound the blast radius with a property, not with confidence**.  The fix above changes
*which* deps a value carries but never *whether* it carries any, so every decision reading
`depend().is_empty()` — at least three of them, each measured load-bearing — provably cannot
move.  A one-line invariant of that kind is worth more to a reviewer than a green suite,
because it says what the change *cannot* do rather than what happened not to break.

## The rule-led walk — the standing practice

The three passes above start from a **condition thicket**: you notice a structure has decayed
and you go clean it. That works, and it needs someone to notice. The rule-led walk starts from
the **formal rules** instead, which makes it a queue rather than an observation — and a queue
deep enough that finding the next piece of work is never the bottleneck.

**Which is it — a walk or a campaign?** `make campaign-review` answers that on four measured
gates rather than by feel (@PLN155 arc A, and [BUG_REVIEW.md](BUG_REVIEW.md) § The pass): a
class passing all four earns a plan, one to three earn a walk, and gate 2 alone earns a queue
entry. Two readings are worth knowing before you reach for it. A class whose keystone has
landed but has not been scored yet reads `MEASURING` and is held back whatever else it
passes. And a class whose walks landed days ago cannot be scored either — the report says
`unjudged (thin window)` instead of a verdict, because a two-bug difference in a hundred-bug
window separates nothing.

**Why the rules are the right index.** Code moves; a rule does not. `formal/`'s rules are the
thing two implementations are both claiming to implement, so they are the only stable place to
ask *"is this the same question?"*. That is what `@FR-` tags are for, and what makes the
duplication question askable at all rather than a matter of taste.

**The size of the queue, so nobody plans it as a sprint.** `scripts/rule_tags.py` reports the
position:

```bash
make rule-coverage        # or: python3 scripts/rule_tags.py coverage
```

It reports two tiers against the **contract-1 floors — 70 % of rules carrying a code
annotation, 40 % an active guard** — and, more usefully than a percentage, how many rules short
of each the tree is. Those are the owner's informed MINIMUMS for the `CONTRACT_VERSION` 0 → 1
freeze, not targets to stop at, and the work goes on past them
([COMPATIBILITY.md § The road to contract 1](COMPATIBILITY.md)). The practice has to survive
being picked up and put down — which is why the freeze list also carries a LIGHTER pass that
reads each remaining rule once for suspicion rather than walking it.

**Depth, once presence is done.** `coverage` counts a rule NAMED by a test, and says so; with
the language suite beside the tree nearly every rule has one. The question left is whether the
cells would FAIL were the rule broken, and how much of what the rule promises they reach:

```bash
make rule-depth                      # or: python3 scripts/rule_depth.py; ARGS="--rule B-Copy" for one
```

Per guarded rule it reads the cells that cite it and whether they run on both backends, the
defects they name (a cell written from a defect has failed once; one written from the rule's
text never has), a falsification receipt (`@falsified-at`, a `tests/falsified` control, a
rewrite-census admission, a `LOFT_NO_*` A/B — the one column that says a test would fail),
the reach over the composition axes the rule's chapter quantifies over
(`scripts/rule_axes.tsv`, the by-hand input; `scripts/matrix_axes.py` measures the cells),
with an axis every cell pins at ONE value named (the pinned-axis shape `matrix_axes.py`'s
vocabulary was built from) — and the enforcing
sites in `src/`, the targets of a site-mutation pass the report does not run. Rules are
ordered by the defects behind them, the walk's own yield order. A report of reach, never a
gate, and a floor: ROUTE and ESCAPE are not composition axes and stay a by-hand read.

**A rewrite rule's walk asks where it is DECIDED.**  For a rewrite (`@FR-R-…`) the question its
sites share is not what a program computes but which phase applies it, and `(R-Phase)` answers
ONE — normally the IR, with each writer only spelling the decision.  `rule_tags.py sites
@FR-R-<rule>` shows where a rule lives; a writer site that does more than spell is a second
home (a clause for a form the front does not take, a writer recognising another phase's
output, a decision every consumer recomputes), the duplication the walk exists to remove, and
`formal/rewrites.md` registers each one as a deviation of `(R-Phase)`.  @PLN211's arc C′ is
that walk for the rules @PLN211 moved.

**Where two rules meet.** A third of the defect-born cells cite two rules or more, and the
questions that reached the owner by hand were mostly of that kind: each rule clear alone, the
text silent on which applies where both do. A COMPOSITION is stated as prose under the rule
that governs — one sentence naming the other rule with a `when`, `where`, `instead`, `exactly
as` or `governs` beside it, and the cell that fails when the order is wrong citing both — never
as a pair notation, which would grow as the square of the rules and index nothing the two
names do not. `python3 scripts/rule_tags.py pairs --unstated` lists the pairs the text names
without saying which applies, and the pairs a defect-born cell cites together that no rule's
entry names at all, the ones that have already failed first.  A pair already crossed and found
to hold, or fixed, is recorded in [RULE_CROSSINGS.md](RULE_CROSSINGS.md)'s ledger and left out
of both lists, so a walk starts where the last one stopped; record a row once the crossing's
probes are graduated into a cell.

⚠ **"A queue measured in years" was this doc's own projection, and it was wrong.** Measured
2026-09-17 off `git grep "@FR-" <rev> -- src`: citation went from none to most of the corpus
inside about five weeks, running several times the afternoon-per-rule estimate. Two things keep
that from being a victory lap. The rate is **bursty and decelerating** — campaigns land in
lumps, and the daily gain has been falling as the high-value rules were taken first, which is
the ordering working as intended. And **citing is not converting**: BUG_REVIEW.md's own
`2026-08` row records a walk that raised the citation count and moved no bug class, so
rules-per-day measures reach and never verification. Re-measure the rate rather than quoting a
horizon from this paragraph — that is what the last one cost.

⚠ **No position figure is written here, on purpose.** This block carried
`257 · 78 · 203 / 179 (70 %) / 23` for a year while every one of the five had moved — citation
sites by **7×** — and the same stale figure was restated in three other homes, all wrong
together. A measured share is stale the moment it is committed, and it does not read as stale:
it reads as a measured queue. **The floor does not rot; the position does, so the position lives
in the tool and only the floor lives in prose.**

⚠ **And read it as work LEFT, never readiness — because the queue is ordered.** The walk takes
the most-changed, most-used and most-error-prone rules first, so the rules that already carry a
representation are not a random share of the language: they are the share where the defects
were, and what remains is the low-yield tail. A bare fraction prices every rule the same and so
quietly asserts the remainder carries equal risk per rule. Quote the ordering beside any
figure, or do not quote the figure.

⚠ **The guard tier is a proxy and says so.** It counts a rule NAMED by a test, which is weaker
than a test that would FAIL without it. Treat a rule's move from annotated to guarded as
evidence someone looked, not as proof the rule is defended. A **rewrite** rule is guarded by
the rewrite census instead (`bench/portal/rewrite_census.tsv`, `make rewrite-census`): a row
says a bench program admits the rewrite, and the gate fails when the rule fires at fewer sites
than its baseline, which is the stronger claim — the census counts as a guard, on its own line
of the report, and a rewrite rule with no admission on any program is unexercised, not guarded.
What the census cannot say is how much of what a rule is written for the rule REACHES: that is
the decline census (`make decline-census`), the same programs with each rule's refusals counted
beside its admissions and ranked by reason — a report, read when choosing the next arc, and a
reach figure only for the rules that report their declines.

### The loop

1. **Pick a rule, not a site.** `make rule-worklist` orders the rules no test names by the
   defects a walk is expected to find — the chapter's yield so far times how exposed the rule
   is — so the queue is computed, never written down.  Rank also by `rule_tags.py dups` (most
   scattered first) or by which rule sits under a class the bug review says is rising. Both
   were true of `@FR-L-Null`: 13 sites across 8 files, and 14 of that cycle's 27 bugs named
   null.
2. **Split the rule into the QUESTIONS its sites actually ask.** A rule with a dozen citations
   is rarely one question. `@FR-L-Null`'s thirteen were two — *"is this the same storage?"*
   (the peel) and *"what value means absent in it?"* (the sentinel). Merging those would have
   been the early-abstraction failure; the split is the first product of the walk, and
   recording it is what stops the next reader re-deriving it.
   ⚠ **The split can run INSIDE a shared helper, not only across sites.** A predicate every
   site calls may itself be answering two questions, and then widening it is the wrong move —
   it breaks the callers it currently serves. `data::is_dbref` answers *"does this occupy a
   DbRef slot?"* (LAYOUT) for seventeen of its eighteen callers, where a `Type::Tuple`
   correctly answers **no**; the eighteenth asked *"can this binding reach a store?"*
   (BORROW), where a tuple answers **yes** through its elements. The cure was a sibling
   predicate, not a ninth variant on the list. So before adding to a list, read what each
   caller DOES with the answer.

3. **Per question, find the ROOT — the one home.** Usually it already exists and the callers do
   not ask it. `vectors::is_collection` was already the declared home for *"which collections
   are store-backed?"*, and the broken site spelled its own `matches!(should, Type::Vector(…))`
   instead.
4. **Verify the RELATED cases with the root.** This is the step that yields. Once the root is
   known, its siblings are cells you can enumerate rather than guess: the other collection
   kinds, the other positions (local / field / argument / return), the other spellings of one
   notion, the READ twin of a write. A root you cannot enumerate siblings for is a root you have
   not found yet.

   **The other RULES are siblings too.**  A rule's entry that names another rule promises a
   composition, and a guard of each alone says nothing about the two together.
   `make rule-pairs` (`rule_tags.py pairs`) lists the pairs the formal text names where both
   rules are guarded and no one guard file names both — read from the rules, so it names
   pairings nobody thought to test.  It is the same naming proxy the guard tier is: a row is a
   composition to build and hand-compute, and the cell that answers it cites both rules.

   **Order them shallowest first** — a cell a programmer reaches without knowing the language
   has edges, before one reached by composing four features nobody would naturally combine. A
   shallow cell that fails is the finding; a deep cell that fails is a note. ⚠ That is an
   ORDERING, not a licence to refuse: whether a shape must work is settled by the rule you are
   walking, and **a rule that gives a clear picture of what to implement is implemented right
   away, at any depth** — refusing there would be a deviation, not a decision.

   The ranking is not a new judgement to make: it is what the **`wa:` labels already measure**,
   because a contrived cell has the simple thing to fall back on by construction (`wa:clean`)
   while a casual user who hit a wall on an obvious shape has nowhere simpler to go
   (`wa:none`, *"blocks whoever hits it"*). Read `wa:none` as decisive; `wa:clean` only runs one
   way and is weak evidence. That is also why a VERIFIED workaround belongs in every issue —
   it is the ranking datum, not a courtesy.
   [GOALS_USEFUL_NOT_STABLE.md § Not every unwalked cell is worth the same](GOALS_USEFUL_NOT_STABLE.md#not-every-unwalked-cell-is-worth-the-same--rank-by-how-contrived-it-is).
5. **The defects live in the disagreements.** Where two sites answer the same question
   differently, one of them is wrong, and the wrong one has usually been wrong quietly.
6. **Guard on the channel the defect actually moved.** It is frequently not the value channel —
   a nullable keyed local produced correct answers and a bogus `OpFreeRef`, visible only as
   `BUG (#306)` on stderr. Name the channel in the guard's `@falsified-at` line so the next
   reader knows what would fail.
7. **Cite last.** The citation is the receipt for work done, never the work.

### What makes it hold up over years

- **A negative result is a product.** `@FR-L-Null`'s sentinel half turned out to be genuinely
  consolidated — two tables keyed differently (`Type` variant vs content-type number) whose
  doc *claimed* they agree. Tested: 9 types × 3 routes, 27 cells, all agreeing. That claim is
  now measured, and no one has to re-derive it. A walk that finds nothing has still converted a
  claim into a fact.
- **Do NOT file the de-duplication itself.** The fix a walk exists to make — one home adopted,
  a hand-spelled list retired, and whatever that list's disagreement was causing — is the WORK,
  not a report about the work. Filing it floods the tracker with items whose only reader is the
  person already fixing them, and buries the issues that need someone else. The two streams
  split on exactly this line: this one walks rules and de-duplicates, the sibling checkout keeps
  the issue list short and lands fixes as PRs, so an issue is a HANDOFF and costs someone's
  attention. If nobody but you will act on it, it is a commit message, not an issue.

  ⚠ **But the boundary runs the other way too, and getting it wrong starves them.** A walk
  surfaces far more than it fixes, and everything it surfaces that needs a DIFFERENT pair of
  hands is that stream's supply. File those generously and file them well — a walk typically
  produces several per defect it cures. The line is not *"did I find it?"* but:

  > **Would fixing this be part of the same commit as the de-duplication?**
  > Yes → it is the work; it goes in the commit message. No → it is an issue.

  Three shapes come out of that, and today's walk produced one of each: the **de-duplication
  itself** (a `Vector`-only list retired onto `vectors::is_collection`, plus the bogus free its
  disagreement was causing) is the commit; a **separate root the walk merely revealed** (a
  nullable `index<T[k]>?` failing layout, loft#1125 — A/B'd as pre-existing, its own
  investigation, its own fix) is an issue; and a **de-duplication blocked on another defect**
  (the `⇐` channel's return position, loft#1122, which could not land until the `__retbuf`
  divergence behind it did) is an issue too, saying plainly what blocks it.

  An unmerged branch is not itself a reason to file: the other checkout cherry-picks from here
  when it needs a fix, so work in flight is reachable without a merge.
- **Findings that are not this defect get FILED, not folded in.** The `@FR-L-Null` walk turned
  up a nullable `index<T[k]>?` that fails layout outright (loft#1125) and a latent unpeeled arm
  in the generic `FromNull` loop. Neither belongs in the fix; both belong on the record. Folding
  them in is how a one-afternoon walk becomes a three-day rewrite that nothing can review.
- **A/B every causal claim against a reverted build.** *"My change caused this"* and *"this was
  already broken"* look identical from one run. loft#1125 was called pre-existing only after the
  hunk was reverted and the errors came back byte-identical.
- **A rule's own CHECKER can have a classifier hole, and it reports that as compliance.**
  `scripts/o_proxy_check.py` gates @FR-O-Proxy's obligation and reported the set clean while
  a site freed on the proxy with no override — because it classified by whether the test was
  NEGATED, and `if !…is_empty() { continue; }` puts the conclusion on the fall-through. A
  clean gate is a claim about the classifier as much as about the code, so verify BOTH
  directions on each syntactic form it claims to cover: remove a known-good guard and confirm
  it fires. Fixing the classifier also needs its own control — the first widening ("the rest
  of the function") produced a false positive on a loop that only pushes to a list, and the
  right region is what the keyword actually exits.

- **Do not optimise the citation count.** `76 → 255` over unchanged duplication would read as
  progress while nothing had changed. The count is a position marker, not a target; what moves
  is the number of questions with one home. `doc_hygiene::every_rule_citation_resolves` keeps
  the marker honest by failing on a citation that names no rule, but it cannot tell an earned
  citation from a sprinkled one — only the reviewer can.

### What a walk owes at its end — the signal, not the verdict

A walk that finds four defects in one area has NOT established that the area is rotten. Two
situations produce the identical count and look the same from inside the walk:

- a **sore spot** — machinery so fragile it keeps manufacturing bugs, where the answer may be to
  cut the shape rather than repair it (§ Stability trumps features);
- a **maturing asset** — a feature being exercised properly for the first time, converging, and
  about to become one of the language's strengths.

Telling those apart needs the project's history and its direction, which is a judgement from
outside the walk; it is why the PR stream is owner-controlled ([CLAUDE.md](../../CLAUDE.md)
§ Branch policy). **So report the evidence and do not editorialise the verdict** — a walk that
concludes *"this subsystem is a mess"* has spent its credibility on the one call it is least
equipped to make.

What IS the walk's to report, because it is measurable from inside:

- **Convergence or divergence.** Did each fix close a class — the remaining siblings verified
  clean — or did each one reveal two more? A walk whose route table shrinks as it goes is
  converging; one whose findings branch is not. State which, with the counts.
- **Whether the defects share a root.** Four faults from one unpeeled `Optional` is a different
  fact from four independent faults that happen to be adjacent, and only the first is evidence
  about the machinery.
- **Whether the rules covered the cells.** A shape the rules settle and the code got wrong is a
  deviation being closed. A shape the rules cannot express is a gap in the definition, and that
  is a design question rather than a quality one.

### When a filed issue names which route is broken, re-derive it from the layout

An issue reporting *"route A is wrong, routes B and C are correct"* has already done a
comparison, and a comparison over routes elects the MAJORITY, not the truth. Two routes agreeing
is exactly as weak as two backends agreeing ([[agreement-is-not-correctness]]) whenever both
share the mistake — and a write and a read that make the SAME offset error always do, because
the write's error is what the read's error is compensating for.

The oracle is the declared layout, not the programs. In loft that is one command:

```
LOFT_DUMP_TYPES=1 loft --interpret p.loft      # every type, its size, and every field's offset
```

loft#1134 was filed as *"one field high through a `for` loop; correct as a local and correct by
index"*. The dump said `__tuple<integer,S?>` holds `_1:__nullable<S>[8]` and
`__nullable<S>::Some` holds `enum:byte[0], payload:S[8]` — so the payload is at 16, the loop was
the ONLY reader that went there, and the write and the indexed read were a matched pair of
mistakes. Fixing what the report named would have broken the one correct route.

Reading the layout first also **re-scopes** the defect, which is the larger half. Once the dump
says a discriminant sits at offset 8, the question stops being *"which field does it answer
with?"* and becomes *"what happens to the byte the tag should be in?"* — and the cell that asks
it is a PRESENT value whose first field is zero. That cell was not in the filed matrix, it is
not suggested by any route comparison, and it is the one that showed presence had become a data
byte: `S { a: 0, … }` read absent, and a `float` first member read absent for every value whose
low byte was zero. Same defect, two orders of magnitude more program surface.

Corollary for the fix: when the write is corrected first, **expect passing cells to fail**. A
cell that was right by cancellation goes wrong the moment one half is repaired, and that is the
second site announcing itself rather than a regression to back out. Fix the write, re-run the
whole route table, and treat every newly-red cell as a reader to visit.

### Why this is not the same as the screens

`ir_walker_audit.py`, `matrix_axes.py` and the rest rank SITES: they answer *"who might have
forgotten a variant?"* over the whole tree. They are worth running and they found real defects,
but their yield per unit of effort is low, and BUG_REVIEW.md's `2026-08` (3rd) cycle measured
how low against a two-checkout control. The rule-led walk is bounded by a rule instead of by the
tree, comes with its own oracle (the rule states what must be true), and ends with something to
enforce. Reach for a screen when a rule walk has named a class and you want its full extent;
do not reach for one as the way in.

## The slot matrix — the walk that is generated

The rule-led walk above is written by hand: someone picks a rule, builds its cells and
computes each answer.  The slot matrix is the same idea turned into a generator, for the one
question that can be asked of every construct alike: *is each operand evaluated once, in
order, to the right result, without a leak, whatever FORM of expression it is?*

A construct tested with a plain variable in an operand position is evaluated once by
construction.  The same construct with a call, a lookup or a `?? default` there is another
lowering, and when that lowering mentions the operand twice the program still answers
right: only a counter inside the operand shows it.  So `scripts/slot_matrix.py` keeps the
operand positions of the syntax ("slots"), the forms of expression that go into them
("fillers"), and runs the product on the interpreter and the C backend — 6,061 cells in a little
over a minute, from five tables of a few hundred lines.

**What it gives that a hand-written walk does not.**

- *It is complete over its tables.*  A filler added once runs in every slot of its type; a
  slot added once takes every filler.  Nobody chooses which crossing to build.
- *It cannot forget new syntax.*  The lexicon is read from the lexer and the parser, and a
  lexeme with no slot row and no reason fails `doc_hygiene`.
- *It gates.*  `tests/slot_matrix.rs` holds every cell against a baseline that may only
  shrink, so a change that breaks an evaluation fails its own PR.
- *It walks back in time.*  `slot_matrix.py walk --old <binary>` runs the cells on an older
  compiler: what failed then and passes now is what it would have caught, and what passed
  then and fails now is a regression.

**What it does not replace.**  It compares a statement with the same statement whose
operand is bound to a local first, so it sees a defect only where the FORM of the operand
changes the answer.  A defect that is wrong for every form — most of the "bind a view,
disturb its source, read it" class — needs an expected value written by hand, which is a
suite cell under its rule.  And each slot's plain statement is anchored to a hand-computed
expectation (`scripts/syntax_expect.tsv`), which is only as good as the reading of the rules
behind it.

**How it is kept honest.**  Every compiler defect, found by any means, is held against it
when it is filed or fixed: reached, reached with new rows that must fail on the build with
the defect, or a line in the reach ledger naming the axis the tool lacks
([ISSUE_TRACKING.md § Every defect is held against the slot
matrix](ISSUE_TRACKING.md#every-defect-is-held-against-the-slot-matrix)).  The ledger
decides the next axis to build.

**When to run what.**  The gate runs with every test run: every cell interpreted, a sample
compiled.  `slot_matrix.py gate --full` compiles them all.  `slot_matrix.py cell` and `expr`
try one statement or one expression at the moment a shape looks suspicious; `explain` lays
one failing cell open, with the IR of the cell beside the IR of its twin.  The wider axes —
a loop and a branch around the statement, parameters in place of locals, fillers inside
fillers — are minutes, not seconds, and are for a change to a lowering and for the night.
The registers, the commands, the gate and the open work: [SLOT_MATRIX.md](SLOT_MATRIX.md).

## The feature crossing pass — the walk that starts outside loft

The rule-led walk crosses one rule with another, and the slot matrix crosses an operand
position with a form of expression.  Both start from what loft already names: its rules and
its lexicon.  The crossing pass starts from OUTSIDE loft: it takes one feature and asks how
it behaves next to everything a programmer would put beside it, including things no rule
names yet.  So it finds three kinds of result where the other two find one: a defect, a
rule the code does not follow, and a form nothing states at all.

**The three sets a pass crosses the feature with.**

1. **Idioms from outside.**  The catalogues of how other languages write the same thing:
   `00-vs-rust.html` and `tests/comparisons/*.loft`, [OCAML_BAR.md](bars/OCAML_BAR.md),
   [LUA_BAR.md](bars/LUA_BAR.md), and the forms the consumers and the published libraries
   actually write.  An idiom is translated into loft in its most natural spelling, not the
   spelling the feature's own tests use.
2. **The neighbouring features and their rules.**  Every other recent addition and every
   rule whose sites the feature's code touches (`rule_tags.py sites @FR-<rule>`).  The
   feature's return value as an argument, its result in a loop, inside a closure, a
   generic, a `par` worker, a struct field, a nullable, a tuple, a match arm.  And the same
   program with its items declared in the other order: an item used above its declaration
   has changed the answer in many closed defects, and `@C168` says it must not.
3. **Every configuration a program runs in.**  Each probe runs on all of these, and a
   probe that answers differently in any of them is a finding:

   | Configuration | How |
   |---|---|
   | the interpreter, store-safety on | `LOFT_STRICT_STORES=1 LOFT_POISON=1 loft --interpret`, plus the leak check (`LOFT_LEAK_CHECK=1` under `--tests`) |
   | the C backend | `loft --native` (`LOFT_NATIVE_LEAK_CHECK=1` under `--tests`) |
   | the shipped build | `loft --native --ship` (`-O3`; NATIVE.md § Optimisation tiers) |
   | narrow integers | `#width 32` / `--width 32` ([LIBRARY_WIDTH32.md](LIBRARY_WIDTH32.md)) |
   | the browser | `loft --html`, when the feature touches `par`, threads, I/O or the page |
   | across a library | the feature used from a library a program `use`s, compiled and interpreted |

**Each probe has a value written down beforehand.**  As in the rule-led walk, each cell gets
its expected answer computed by hand before it runs.  Two backends agreeing does not count as
a pass, and every probe directory holds a control cell that must fail
(`scripts/probe-matrix <dir> --backend both`).

**What a finding is, and what happens to it.**  Each finding is classified by the layer it
lives in, which decides who acts:

| Finding | Meaning | Action |
|---|---|---|
| **defect** | a rule states the answer and the code gives another, or crashes, leaks, refuses | fix on both backends now, with a suite cell under the rule |
| **deviation** | a rule allows the program and the code refuses it | the rule wins: lift the refusal, or record the deviation with its issue |
| **gap** | no rule says what the program means | the owner's call, and only with evidence that it is wanted (below) |
| **cost** | the answer is right and the C does more work than the meaning needs | an `R-` rewrite's work ([PERFORMANCE.md](PERFORMANCE.md)), only for a natural spelling ([GOALS_SURFACE.md](GOALS_SURFACE.md)) |

**Zero open before the next pass.**  Every defect and deviation a pass finds is fixed before
the next pass starts, and before the next feature ships.  The pass ends with its probes
graduated to suite cells under their rules, and one row in
[RULE_CROSSINGS.md](RULE_CROSSINGS.md) per rule pair it exercised, so the next walker sees
which axes were crossed.  It also states each composition it verified in the formal text,
under the rule that governs (`rule_tags.py pairs --unstated` says how).  The walk queues only
pairs the formal text relates, and a new rule's entry names few neighbours, so until the pass
writes those sentences the walk cannot see the new rule's crossings at all.

**A gap counts as wanted only with evidence.**  The consumers are written against loft as it
is, so a form loft refuses or punishes never appears in their code.  The absence of a form
says *nobody wants it* only when all three hold:

1. the form compiles and runs — for a refused form, look for its workaround instead: the
   inline index where an accessor would be, a gotcha in a consumer's loft notes, an issue;
2. nothing steered writers away from it — the `loft-write` skill, the docs, a diagnostic;
3. it was never written and removed later — `git log -G '<form>'` over the consumers and
   the libraries.

**The claims about the feature are crossed too.**  The feature catalogue and the user docs
say what the feature does, what it works with and what it cannot do, and only the first example
of a catalogue issue runs as a test.  A pass reads every claim about its feature — the `@F`
issue, the `LOFT_*.md` page, `STDLIB.md`, `CAVEATS.md`, the `loft-write` skill, the comparison
pages and the bars — runs each as a probe with its expected answer written first, and fixes
every one that is stale, wrong or missing in the same pass (a catalogue issue on GitHub, then
`make features-fetch && make features-gen`).  A doc that contradicts the measured behaviour
teaches users and agents the wrong program, which costs as much as the defect it hides.

**Every "cannot" is a test that fails when it stops being true.**  A sentence in a doc that
says loft cannot do something (a comparison page, `LOFT.md`, `STDLIB.md`, `CAVEATS.md`)
cites an `@EXPECT_ERROR` cell that turns red the day the restriction is lifted.  Without
one, the sentence turns false without anyone noticing, and it keeps teaching users and agents
a workaround nothing needs.

**When it runs.**  A plan that ships new surface runs one crossing pass before it closes
([plans/_LIFECYCLE.md § Before closing a plan that ships surface](plans/_LIFECYCLE.md#before-closing-a-plan-that-ships-surface--the-crossing-pass)).
The surface that shipped before that rule is walked after the fact by
[@PLN236](https://github.com/loft-lang/plans/issues/236), which also measures how much the
pass finds that the rule-led walk and the slot matrix would not.  The worked example is
[@PLN231](plans/231-against-rust/README.md) § W0, the four passes over `-> &T`, `par` context
arguments, default interface bodies and the general `map`/`filter`/`reduce`.

---

## The weekly read — `make stability-read`

The meters of [STABILITY_ROADMAP.md § The owner's directive](STABILITY_ROADMAP.md) are each
a query, and a read of them assembled by hand is where the misreads come from: a guard
tier counted over fewer inputs looks the same as one counted over all of them, and a
series rebuilt in prose each time it is wanted is rebuilt differently each time.
`scripts/stability_read.py` asks every source the same way for every ISO week and writes
one row per week to `index/stability_weekly.tsv` (`--record`): the tracker (filed,
`silent-wrong`, `sev:high`, consumer-hit, the `contract:strained` share of the week's judged
closes and how many consecutive weeks it has read zero, the median hours from filing to
close, `silent-wrong` open on main at the week's end), the consumers' own commit counts
beside the consumer-hit count (a dormant consumer reads as a stable language, and only
the commit count tells the two apart), the register at the week's last commit (rules
defined, the rewrite family and its growth that week, annotated, guarded by a test or the
rewrite census), the deviation registers and the open entries whose tracking reference is
dead or missing (`deviations_stale`, the `rule_tags.py registers --issues` check read every
week instead of by hand), the script tests added here beside the suite's cells added and the
scripts nothing in the repository names (`scripts/scripts_named.py`, the backlog to move), the
design decisions, the consumer gate's
scheduled nights green, the release gate's age, and the portal's median and release cut
per host.  The series file is the trend; the script's docstring is the column key.

**Who runs it, and who reads it (owner).**  The read is not a cadence of the
owner's: the gathering stream — the one that joins the work branches and builds the pull
requests, not a feature stream — runs `make stability-read ARGS="--record"` with each
gather, at least once a week, and the row lands in `index/stability_weekly.tsv` with the
join.  The owner's half-month pass and the release pass READ the series: its last rows and
the summary line are the position, so a pass triggered by observation starts from the
numbers rather than recomputing them.  A week with no row is itself a finding of the next
pass.  The read MEASURES nothing: its portal column reads the rows committed under
`bench/portal/results/` and prints each row's date, so a stale measurement shows as its age.
A measurement needs a quiet box, which the gathering stream's does not have, so the
performance stream (the laptop) records the row — `make perf-check ARGS="--record"` on the
judged lanes — and the gathering stream asks for one whenever the read shows the laptop row
older than a week.  **A change of instrument is written on its week** in
`index/stability_notes.tsv`, which the read carries as the row's `note` column: a stream moving
from a sample to the whole corpus, a gate added, a consumer going quiet.  The filed count steps
on such a week by instrument and not by the language — the self-host streams' move to
whole-corpus runs filed the defects their samples had deferred in one week — and a December
read that does not see the note reads it as the language getting worse.  A
report, never a gate: it reads the tracker through `gh api` when signed in and the public
endpoint when not, and the tracker labels as they are NOW, so a past week's `open_sw_main`
is an approximation from the filing and closing stamps.

## Relation to the rest of the method stack

- [GOALS_MEMORY.md](GOALS_MEMORY.md) Goal E — the destination this method walks toward;
  § "Stability trumps features" governs what to do when a sweep finding is
  better closed by rejection than by consolidation (→ @C74/@C75 precedents).
- The **engineering-rigor skill** — supplies the per-finding instruments
  (boundary matrix, usage sentinel, falsification probes).
- [DESIGN_PROTOCOL.md](DESIGN_PROTOCOL.md) — pass 2's moves are designs;
  load-bearing ones get the protocol (name the invariant, count re-assertion
  sites — the catalog already did both — then probe to falsify).
- [STABILITY_SWEEP.md](STABILITY_SWEEP.md) — the live pass-1 catalog and
  work list.
- [CODEGEN_METHOD.md](CODEGEN_METHOD.md) / [OWNERSHIP_MODEL.md](OWNERSHIP_MODEL.md)
  — the same "facts live in the structure, not re-derived per-site" principle
  for the compiler.  The *trigger* section above is its temporal form: a
  structure that was fine decays into a burden as features pile re-derivation
  onto it — recognizing that inflection point (the condition-thicket) and
  paying for the evolution is a net win, because it retires the bug *class*,
  not one instance.

---

## Where the method points next

[STABILITY_HOTSPOTS.md](STABILITY_HOTSPOTS.md) (2026-06-11) applies this
method's lens to *designs* instead of routines: the eight structures the
bug history says will keep manufacturing bugs (H1 analysis-dependent
arity is the headline), each with sized mitigation work and a landing
order.  Treat it as the input queue for the next pass-2-style quiet
window.
