<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — how the goals are worked

This document answers *how loft finds what stands between it and its goals*: the three
engines that find different classes of bug, the law that the stated model must match
reality (turned on loft's own reasoning as well as its runtime), why bugs must be cleared
before the model can be trusted, and the four-step arc that engineers a re-derivation
pattern away.  It is the full text behind [GOALS.md § How the goals are
worked](GOALS.md#how-the-goals-are-worked).

---

## The three engines (all required; none finds the others' bugs)

- **Dogfood — "is loft useful?"** Build real programs in loft (the branch-review
  viewer, the tracker indexer, `lib/markdown`, the games moros/dryopea). Learn
  what the language is missing, fix it, and ship the result. This finds the bugs
  users hit *today*: missing features, awkward ergonomics, feature-interaction
  bugs, design inconsistencies. (See CLAUDE.md § Dogfood loop.)
- **Sanitizer — "is loft safe?"** Use tools to detect UB — Miri, the homegrown
  `stack_align_guard`, and fuzzing — covering bad alignment, use-after-free,
  uninitialised reads, aliasing, and leaks, whether or not the output looks
  correct today. This finds the correct-today, corrupt-tomorrow bugs that
  dogfooding cannot see.
- **The rule-led walk — "does loft do what its rules say?"** Take the formal rules
  ([formal/](formal/README.md)) one at a time, then two at a time where they meet,
  and build probe cells whose answers are computed by hand from the rules, on the
  interpreter and the C backend ([STABILITY_METHOD.md § The rule-led
  walk](STABILITY_METHOD.md#the-rule-led-walk--the-standing-practice)).  This finds
  the wrong answer nothing reports: a program that runs clean, agrees on both
  backends, and is still wrong by the rules — which no consumer notices and no
  sanitizer flags.

These feed the goals: **A** (soundness) is the sanitizer engine; **C**
(capability) and **B** (release) are the dogfood engine; the rule-led walk serves
**A** and **E** (the rules are the stated model); **D** (parity) uses
sanitizer-style differential testing but serves all three.  What the dogfood engine
cannot measure — stability over the paths no consumer walked — is
[GOALS_USEFUL_NOT_STABLE.md](GOALS_USEFUL_NOT_STABLE.md).

## The method mirrors the goals

[Goal E](GOALS_MEMORY.md)'s law — *the stated model must match reality; a divergence is a bug, fixed
by **removing** hidden machinery, not by adding cleverness* — is also how loft is
**built**, not only what it ships. The same law, one level up, governs our own
reasoning:

- an investigation's stated thesis must match its contents — don't slip an
  unrelated bug's fix into it (that makes the record disagree with what it claims
  to be);
- a bug verdict must match the bug's **verified** shape — don't claim "zero blast
  radius" over code you haven't probed. An unchecked confidence does the same
  thing the old reference count did: it lays a clean story over a reality you
  didn't check.

The edge-probe-first habit and the sibling-bug scope hygiene
([plans/README.md § Edge-probe](plans/README.md#edge-probe-before-fixing--the-lightweight-default-for-lofts-complex-variant-bugs))
are this same rule turned on our own claims. A team that tolerates hidden machinery
in its own reasoning cannot credibly ship a language whose whole promise is
no-hidden-machinery.

One related heuristic: when you hit the same wall again and again, the cause is
usually not your current attempt but an **old conservative mechanism** that was
correct before you had today's information and has outlived the gap it covered (the
store reference count is the model case). The move is to find that old assumption
and **narrow it with what you now know**, not to pile cleverness on top.

## Bugs hide things — clear them before trusting the model

A bug is not just a broken spot. It **hides everything downstream of it**, and —
worse — it can make broken things look fine. Examples are routine:

- a `parallel {}` block that silently did nothing on `--native` made test-80 and
  test-81 *pass* — "the asserts held" hid that native ran no arm at all;
- a read-only-store crash hides what a heap mutation would actually do;
- an over-retained store under the old reference count *never crashes*, so a wrong
  free site looks correct.

So clearing bugs is a **precondition** for verifying Goal E, not a separate task:
you cannot confirm "the model is the truth" through a bug that hides what the
runtime really does. This is why the standing detectors (the sanitizer for A,
`LOFT_STORE_GUARD` for E, a differential backend sweep for D) earn their place:
they turn hidden behaviour into a visible signal, so the model becomes checkable.

## Don't tolerate re-derivation patterns — engineer the class away

Some bugs are not a broken spot but a **broken pattern**: shared state that several
routines each work out *independently*, instead of reading it from one place. When two
of those routines disagree, the result is wrong — yet no single routine is at fault, so
the failure is **silent**. It slips past [Goal A](GOALS_SOUNDNESS.md#goal-a--soundness-no-silent-corruption),
and it often shows up only as a **backend disagreement** — interpret says one thing,
`--native` another ([Goal D](GOALS_PARITY.md#goal-d--cross-platform--cross-backend-parity)). That
hidden, re-derived state is the same shape of machinery
[Goal E](GOALS_MEMORY.md#goal-e--predictable-memory-the-programmers-model-is-the-truth) removes from the
memory model: a counter or convention that quietly decides an outcome the source never
names.

Three examples from loft's own internals:

- **variable slots** — slot numbers were once worked out per pass; two passes could
  land on different numbers and collide.
- **the store reference count** — a hidden counter, not the scope, decided when a value
  died (removed in plan-57; see [GOALS-history.md](GOALS-history.md)).
- **native pre-evaluation identity** — the collect walk and the emit walk each
  re-derived a hoisted sub-expression's name from a codegen counter, and disagreed when
  the counter drifted (the `PreEvalSet` work; see
  [COMPILER.md § Synthesised-identity stability](COMPILER_PARSER.md#synthesised-identity-stability--the-counter-coupling-hazard)).

When we find a pattern like this we do **not** tolerate it. Tolerating wears four
respectable disguises, and we refuse all of them: **patch one site** (the siblings stay
broken); **add a workaround or a guard** (a new rule someone must maintain — itself fresh
friction, against [Goal F](GOALS_SURFACE.md#goal-f--friction-free-surface-the-language-serves-the-programmer-not-the-compiler));
**file it for later** (you re-pay to re-derive the scope you understand right now); or
**add an assertion and move on** (both derivations stay alive, so it returns).

We engineer the **class** away, on the same four-step arc the slot and reference-count
work used:

1. **Observe** the brittleness — name the state being re-derived, and the silent failure
   it causes.
2. **Reify** it — give the state one explicit home (the slot table; `PreEvalSet`), so the
   implicit thing becomes a value you can hold and inspect.
3. **Prove coverage** — check that *every* routine can be served from that one home,
   **without changing behaviour yet**. This is a gate, not a courtesy: cutting over before
   coverage is proven breaks the one consumer that cannot yet read from it. A standing
   detector that reports the remaining gaps (`LOFT_STORE_GUARD` for memory; the pre-eval
   drift report for identity) is how this stays measurable.
4. **Cut over** — the routines *read* the one home, and the second derivation is
   **deleted**. The class is gone only when nothing re-derives the state, because then
   there is nothing left to disagree.

The definition of done is step 4: until the second derivation is deleted, the bug can
come back. Making the hidden state **visible** (steps 1–2) is diagnosis; making it the
**only** state (step 4) is the cure — the constructive form of Goal E's law that a
divergence is fixed by *removing* hidden machinery, not by adding cleverness.

The largest instance — the interpreter and the C backend, two deliberate implementations
where the arc must stop at step 3 and a differential sweep makes the remaining
re-derivation loud — is [GOALS_PARITY.md § The two
backends](GOALS_PARITY.md#the-two-backends--the-re-derivation-the-arc-must-stop-at-step-3).
