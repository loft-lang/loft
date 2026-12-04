<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — release and legibility

This document answers *what it means for loft to ship and be legible*: a release on a
regular cadence, a starting path a new user can follow from the docs alone, a repo any
agent can continue, and libraries readable enough to be the teaching corpus.  It is the
full text behind Goal B in [GOALS.md § The goals](GOALS.md#the-goals).

---

## Goal B — Release & legibility

**Definition.** loft actually **ships** on a regular cadence, and its value is
**clear the moment you meet it** — installable, with a clean starting path — so the
people who would value it *can* find and recognise it. A language that never
reaches a stable release, or that only its authors can run, never gives those
people the chance. Adoption itself is a *result, not a goal* (see
[GOALS_PURPOSE.md](GOALS_PURPOSE.md#purpose--what-loft-is-for)); this
goal is met by the starting path *existing*, not by a user count. The same legibility
governs *developing* loft: everything needed to work on it lives in the repo — the
source, the docs, and the executable skills — so any coding agent can continue it, and
the project has no single point of failure. See [BUS_FACTOR.md](BUS_FACTOR.md).
And it governs the **libraries' own source**: they double as loft's teaching corpus —
an open-source project heads-on, where every part of a library stays as readable as
possible, so a game team can understand it, fix it, and ship — the fixability
[GOALS_PURPOSE.md § Fixable end to end](GOALS_PURPOSE.md#fixable-end-to-end--the-open-source-lesson)
promises, made transferable.  What this refuses by name is the "fast pass" pattern (readable code shadowed
by an optimized twin nobody can follow): a slow routine is fixed in the engine or in its
own loft algorithm, and a native rewrite is a recorded per-routine edge case
([formal/performance.md](formal/performance.md) `(Perf-Cure)`).

**Check.**
- A release tag exists within the project's release cadence (`git tag` → latest),
  each with a CHANGELOG.md entry.
- `loft install <name>` resolves and fetches a published library, end to end,
  against the registry.
- On a clean machine, a new user can install loft, run a first program, and `use`
  a library — from the docs alone, with no extra guide.

**A reading, not a target.** Whether anyone outside the project publishes a library
is *observed, not chased*. It tells you the value is landing; it is not a number to
optimise. Removing it as a steering input keeps the work pure (true to the idea,
plus depth — see [GOALS_PURPOSE.md](GOALS_PURPOSE.md)).

## See also

- [GOALS_DOGFOOD.md § The two floors](GOALS_DOGFOOD.md#the-two-floors--what-the-game-work-stands-on)
  — the structure floor: the libraries a game depends on, installable through the registry.
- [lib_plans/12-library-extraction/](lib_plans/12-library-extraction/README.md) — the
  package-ecosystem extraction behind the structure floor.
- [PKG_REGISTRY.md](PKG_REGISTRY.md) / [REGISTRY_SUBMIT.md](REGISTRY_SUBMIT.md) — the
  registry on-ramp.
- [API_SURFACE.md](API_SURFACE.md) — Goals B + F at the named-API level: the language,
  the stdlib and the libraries checked for duplicate, confusable, undocumented and footgun
  functions ([LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md) is the per-library bar).
