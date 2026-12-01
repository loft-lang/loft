<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 P0 — does the crossing pass find what the standing walks miss?

The question: of the 30 defects @PLN231's crossing passes W0a–W0d fixed, how many would the
rule-led walk or the slot matrix have reached?  Answer: **the slot matrix reached none, and
the walk's queue held 6 of the 30 rule pairs but had built none of them.**  The premise holds.

## How it was measured

- **The walk's queue.**  `rule_tags.py pairs` queues the rule pairs the formal text NAMES (one
  rule's entry mentions the other).  The named pairs were dumped from the formal text as each
  feature shipped: `488fde84ec` for `-> &T` (W0a), `bdb6f04214` for the rest (the join that
  brought `@FR-G-Default`; `@FR-C-Shared` and the combinator rules were already there).  The
  pair dump is a patched copy of `rule_tags.py`, printing the `pairs` set before the guard
  filter.
- **Built by the walk.**  `RULE_CROSSINGS-history.md` has no row naming `@FR-B-RefType-Return`,
  `@FR-G-Default`, `@FR-C-Shared`, `@FR-C-Par`, `@FR-I-Map`, `@FR-I-Reduce` or `@FR-I-Filter`.
  @PLN231's passes wrote none either.
- **The slot matrix.**  For #2707–#2711, the verdicts in `scripts/slot_reach.tsv`.  For the
  25 unfiled defects, a reading of `syntax_slots.tsv`: no row declares a `-> &T` callee, an
  interface, `Self`, a generic, `#width 32` or a closure filler.  The `par`, `map`, `filter`
  and `reduce` rows take only a vector source and a named function.  These verdicts were
  read from the tables, not run.
- **The rule pair of each defect.**  For #2707–#2711 and the four graduated cells, the
  `@FR-` tags the guard cells cite.  For the rest, a reading of the fix.  The verdict does
  not depend on that reading: before the passes, the text named no neighbour at all for
  `@FR-I-Map` or `@FR-I-Reduce`, only `C-Nest` and `C-Par` for `@FR-C-Shared`, and four
  rules for `@FR-G-Default`.  Any pairing of those rules with a neighbour was outside the
  queue.

## The defects

Pass W0a: `-> &T`; W0b: default interface bodies; W0c: `par` context arguments; W0d: the
general combinators.  *Reached by* is what the probe varied to find the defect.

| Defect | Rule pair | In the walk's queue | Slot matrix | Reached by |
|---|---|---|---|---|
| #2707 whole `=`/`+=` on `-> &vector`/keyed | B-RefType-Return × E-Asgn-Compound | no | needs-axis | neighbour |
| #2708 reshape across a 2-hop chain | B-RefType-Return × B-Ref-Reshape | yes | outside | neighbour |
| #2709 `&Tree?` slot walker | B-RefType-Return × B-OutOfLine | yes | needs-axis | idiom (`00-vs-rust` § 15) |
| #2710 enum / dynamic dispatcher | B-RefType-Return × Disp-Exhaustive | no | outside | neighbour |
| #2711 non-struct `Self.Assoc` | B-RefType-Return × G-Companion | no | outside | neighbour |
| W0b `OpConvBoolFromRef` over-rewrite | G-Default × G-Mono | yes | needs-axis | neighbour |
| W0b unused `__retbuf` retirement | G-Default × F-Ret | no | needs-axis | neighbour |
| W0b `self: &Self` dot-call ranking | G-Default × B-RefType-Return | no | needs-axis | neighbour |
| W0b inner-block carrier / `store_text` | G-Default × B-RefType-Return | no | needs-axis | neighbour |
| W0b per-variant `&Variant` dispatchers | G-Default × Disp-Dynamic | no | needs-axis | neighbour |
| W0b late-declared return types | G-Default × G-Mono | yes | needs-axis | neighbour, declaration order |
| W0c `-> const &T` false Const-Foreign | C-Shared × Const-Foreign | no | needs-axis | neighbour |
| W0c lifted-temp double free | B-RefType-Return × B-Copy | yes | needs-axis | neighbour |
| W0c `par_writes` soundness | C-Shared × B-RefType-Return | no | needs-axis | neighbour |
| W0c `Parts::Array` element dispatch | C-Par × C-Shared | yes | needs-axis | neighbour |
| W0c destructured context arguments | C-Shared × T-Destr | no | needs-axis | neighbour |
| W0c closure checks inside tuples | C-Shared × L-Escape | no | needs-axis | neighbour |
| W0c parametric extras, `def_used` | C-Shared × G-Mono | no | needs-axis | neighbour |
| W0c narrow `par` rows, `CType::Int32` | C-Shared × I-Narrow | no | needs-axis | configuration (`#width 32`) |
| W0d `reduce` over `iterator<boolean>`/`<text>`/tuple | I-Reduce × G-Yield | no | fits-rows | neighbour |
| W0d free call on a `&` link parameter | I-Map × B-Ref-Read | no | fits-rows | neighbour |
| W0d keyed view leak on an untaken branch | I-Filter × O-Complete | no | needs-axis | configuration (leak check), neighbour |
| W0d late-declared callbacks, `reduce` inits | I-Map × (no rule) | no | needs-axis | neighbour, declaration order |
| W0d boxed tuple accumulators | I-Reduce × T-Cons | no | fits-rows | neighbour |
| W0d struct literal `init` re-free | I-Reduce × H-FreeTwice | no | fits-rows | configuration (strict stores), neighbour |
| W0d NRVO from a fresh call | I-Map × O-Buffer | no | needs-axis | neighbour |
| W0d generic vector binds, `__vdb_` deps | I-Map × G-Mono | no | needs-axis | neighbour |
| W0d self-reading destination | I-Map × I-Comp | no | fits-rows | neighbour |
| W0d `"fn filter"` inside a string | I-Filter × (no rule) | no | outside | neighbour |
| W0d `assign_target` in nested lambdas | I-Map × L-Apply | no | fits-rows | neighbour |

**Totals.**  Walk queue 6/30, walk built 0/30.  Slot matrix: fits-now 0, fits-rows 6,
needs-axis or outside 24.  Reached by a neighbour: 28; by a configuration: 3 (alone: 1); by an
idiom: 1.

## What it changes

1. **The premise holds.**  Of the three methods, only the crossing pass reached these
   defects.  STABILITY_METHOD.md § The feature crossing pass stands as written.
2. **Neighbours first.**  28 of 30 defects were reached by crossing the feature with
   another feature or rule.  So P2–P12 build their neighbour cells first, then run the
   configurations; the idiom set comes last.  The idiom count is probably low, because
   W0a's probes were written from `00-vs-rust` idioms but are attributed here by the axis
   they varied.
3. **A new rule is invisible to the walk until its text names its neighbours.**  The walk
   queues only pairs the text relates, and a new rule's entry names few (`@FR-I-Map`: none).
   So a pass also writes the compositions it verified into the formal text, under the rule
   that governs.  That puts the pair in the walk's queue, and a later change to either rule
   gets the pair re-checked.
4. **Two instruments owe work.**  The slot matrix owes its `fits-rows` six (a generator
   source filler, a `&` link parameter, tuple and struct accumulators, a self-reading
   destination, a lambda filler).  The walk's queue still holds six uncrossed
   `@FR-B-RefType-Return` pairs (B-Ref-Alias, F-Ret, G-NoRefParam, O-Opaque, T-Ref-El,
   T-Ref-Rep).  @PLN231 wrote no RULE_CROSSINGS rows, so its passes are invisible to the
   ledger.  P1 records all three.
