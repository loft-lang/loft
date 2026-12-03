<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — capability via dogfood, and the floors under it

This document answers *how loft keeps gaining what real programs need, and what the game
work stands on*: Goal C and its consumer build matrix, why that matrix measures useful and
not stable, and the two floors (soundness and structure) with the per-library quality bar
above them.  It is the full text behind Goal C in [GOALS.md § The goals](GOALS.md#the-goals)
and [GOALS.md § The two floors](GOALS.md#the-two-floors).

---

## Goal C — Capability via dogfood

**Definition.** loft keeps gaining the features and ergonomics that real programs
need, and the main consumer programs keep building and running.

**Check** — the consumer build matrix; each row is a command, scored `N/total`:
- the branch-review viewer builds and runs on HEAD;
- the tracker indexer (`make index`) succeeds;
- the `lib/markdown` suite passes;
- the games moros / dryopea build and run against current loft;
- the last release's CHANGELOG has a consumer-driven harvest section.

Never "finished"; it reads as a fraction, and a falling fraction is the alarm.

## Useful is not stable — the gap dogfood cannot measure

Goal C's fraction measures *useful*, not *stable*: a consumer exercises only the paths its author walked.  The argument, and how to rank the unwalked cells by how contrived they are, is in [GOALS_USEFUL_NOT_STABLE.md](GOALS_USEFUL_NOT_STABLE.md).

## The two floors — what the game work stands on

The dogfood loop sets the agenda (CLAUDE.md § Dogfood loop): the games and the consumer
libraries are built while the two floors under them are raised, and a gap a consumer finds
is fixed in the language.  It resumes project by project: a consumer first validates its
state against the C backend, then, where it can, its performance there.  The floors are the two bars a game rests on, each with an explicit
bar tied to what a game actually needs, not "all of A" or "all of B", so neither grows
without end:

- **Soundness floor — cleared when:** the sanitizer gate is green on `main` **and**
  the Miri/ASan set covers the surfaces the games use (eval stack, store
  claim/copy/resize, vectors, fn-refs, text). *Not* "every Goal-A coverage leg
  shipped."
  **Where it stands:** the floor's own Check (the nightly sanitizer gate) and [STABILITY_ROADMAP.md](STABILITY_ROADMAP.md).  Dated readings: [GOALS-history.md](GOALS-history.md).
- **Structure floor — cleared when:** the libraries a game depends on (graphics,
  game_client / game_protocol, server) are extracted, installable, and
  version-stable through the registry. *Not* "the whole package toolchain
  polished."
  **Where it stands:** the registry's nightly `registry-validation` gate — every package leg green means `installable` is a working artifact, not just resolve + fetch.  Dated readings: [GOALS-history.md](GOALS-history.md).

Once both floors read true, the work above them is raising each library to the
**per-library quality bar** (cross-target parity + `verified`,
[LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md)) — a Goal-C-and-up concern, not a
foundation floor.  Until the soundness floor reads true, A stays the foundation work
*because* C and D asked for it.

The seven goals are **foundation goals**: loft must be sound (A), shipped and
clear (B), capable (C), portable (D), predictable (E), friction-free (F), and fast
enough to pull its weight (G). A
crack in the foundation becomes a crack in everything above it. The same bar holds
for the libraries on top — and they are the real end. The shift up is now underway:
the libraries are **extracted, versioned, and installable** through the
[`loft-lang/registry`](https://github.com/loft-lang/registry) (Goal B's structure
floor),
so the foundation has largely finished its job. What the libraries do **not** all
meet yet is the next bar up — **per-library quality**: each one, on every target,
good enough to be fun ([LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md): cross-target
parity + the registry `verified` mark). That quality bar — not extraction — is the
work moving up.

## See also

- [CLAUDE.md](../../CLAUDE.md) § Dogfood loop — the loop Goal C measures.
- [ROADMAP.md](ROADMAP.md) / [PLANNING.md](PLANNING.md) — the feature backlog feeding Goal C.
- [lib_plans/12-library-extraction/](lib_plans/12-library-extraction/README.md) — the
  package-ecosystem extraction behind the structure floor.
