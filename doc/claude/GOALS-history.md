<!-- size-exempt: a record companion, read by anchor and grep (DOC_QUALITY § Maintainer docs 2) -->

<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS-history.md — dated readings and progress records

The timeline behind [GOALS.md](GOALS.md): dated readings of the two floors and progress notes.  The working doc states the bar and the Check; this file keeps what they read on the day.

## The dogfood pause, as GOALS.md stated it until 2026-11-06

GOALS.md § The two floors used to open: the dogfood loop "is **paused right now, on purpose**
— because the loop did its job and hit two walls": it kept surfacing instability (the
soundness floor, Goal A) and it fought the library/package structure (the structure floor,
Goal B's packaging half).  "Building a game on either un-cleared floor means building on a
base that can still shift under you.  So Goal C (the game work especially) waits on A and B —
*by choice, not neglect*", and each floor got an explicit resume bar so the pause could not
become permanent by drift.

By 2026-11-06 the loop was running again in practice — CLAUDE.md § Dogfood loop as the
working mode, the games and consumer libraries with their own agents, a Tanmatsu game demo in
progress — while the soundness floor's own gate (the nightly sanitizer run) was still red
(2026-11-01 to 2026-11-05).  The section now states the floors as the bars the game work
stands on.
On that day, by the owner's account, most consumer projects had validated their state against
the C backend and some their performance on it too; the Tanmatsu work was to lead the next
game-engine work.

## Two floors — the 2026-08-09 readings

### Soundness floor

  **Reading (2026-08-09): the gate is RED, and coverage is still narrower than the Checks
  state.** @PLN85 closed and every *tracked* store-lifetime bug is fixed, but three things
  keep this from reading MET.
  (i) **The nightly is failing now.** `miri.yml` on `main` was green 2026-08-05 through
  2026-08-08 and went red on 2026-08-09: the ASan interpreter leak gate fails on *both*
  ubuntu and macOS, and the debug-assertions sweep fails with it. This is the floor's own
  Check, so until it is green again the floor cannot clear. A fresh regression, not a
  standing state — the failing run swept `8350a2ab`; the current tip is not yet swept.
  (ii) **Coverage is narrower than the Checks above state**, though less so than it was.
  The `stack_align_guard` sweep runs 16 in-process test binaries — but that is 16 of 179,
  and `tests/data_structures.rs` runs wholly in-process yet is not among them, so a sweep
  described as covering "the corpus" does not. `LOFT_STORE_GUARD=1` (Goal E's Check) *is*
  wired now: `miri.yml`'s debug-assertions sweep sets it, and its enforced twin — the
  `reclaim_guard` `assert_eq!` in `scopes.rs` — hard-gates there through
  `cfg(debug_assertions)`. But it reaches 5 targets (`--lib --test issues --test wrap
  --test strings --test frame_vars`), and `[profile.dev.package.loft] debug-assertions =
  false` compiles the assert out of ordinary test builds, so most of the corpus never arms
  it. (iii) **The class is not yet retired by construction**: the fuzz/sanitizer corpora
  that must prove it are now standing (@PLN53 + @PLN54 both closed 2026-07-10), so the
  **one** remaining step is the Cluster C / H10 fold — land it and the silence becomes
  proof. Tracked in [STABILITY_ROADMAP.md](STABILITY_ROADMAP.md).

### Structure floor

  **Reading (2026-08-09): MET, and the caveat that used to qualify it is closed.**
  The [`loft-lang/registry`](https://github.com/loft-lang/registry) carries 34 signed
  (`index.json` + Ed25519 `.sig`), per-version-`sha256` packages with dependency resolution
  (`server` → `web >=0.1`; `hex_terrain` → `hex_grid`) — `graphics`, `game_protocol`, `server`,
  the hex-world stack, `web`, `crypto` (the zero-trust lib), assets, docs — each on its own
  semver track. `loft install <name>` resolves and fetches end to end, including transitive
  deps. Extraction + installability + version-stability read true.
  **`installable` now means a working artifact, not just resolve + fetch.** The nightly
  `registry-validation` gate passes every one of the 34 package legs, and has been green on
  `main` on most nights since 2026-07-31 (08-07, 08-08 and 08-09 consecutively). Both faults
  that used to hold it red are fixed: the workflow installs `libasound2-dev`, so `graphics`
  builds `--native` on a clean runner, and `hex_terrain` validates green against current
  loft. That closes the ecosystem rot this caveat recorded — including the @C86 H-Copy
  compatibility break, which is the exact failure the wide-release bar's **gate 5** exists
  to prevent.

### The pause

The structure floor's bar reads MET without a caveat, and the soundness floor is close
on substance but currently **red on its own gate**, so **the pause is at its end, not its
middle** — held open by a regression to clear, not by a body of work still to do.

## Goal E — reference counting removed, then compile-time store verification landed

**Progress — reference counting removed** (plan-57,
[`@PLN2`](https://github.com/loft-lang/plans/issues/2), closed 2026-06). The store
reference count is gone (`ref_count` / `inc_rc` / `dec_rc` / `OpIncRc` deleted;
`Store.pinned` for const/global). It is replaced by a single-ownership free at scope
end plus a closure-record cascade. This advances Goal E directly: **no hidden
counter decides when a value dies — the scope does**, which is the plain reading of
the source. The reference count was the clearest case of sound-looking machinery
that hid the real lifetime; removing it makes the lifetime visible.

**Shift — from "runtime discipline only" to compile-time store-records verification**
([`@PLN228`](https://github.com/loft-lang/plans/issues/228), 2026-11;
[STORE_RECORDS.md](STORE_RECORDS.md)). Goal E and Goal F originally contrasted Rust's
borrow checker against "safety from a runtime discipline instead of a static proof."
Once store frees were placed statically at scope end and last use, leaks, double frees,
and use-after-frees became compile-time properties of the IR, verified before a program
runs by `src/store_records/` (`tests/ownership_oracle.rs`) alongside the runtime guards.
What stayed unchanged is **who carries the proof**: the compiler verifies its own
placement over the IR with zero user-facing annotations.

## Dependency model — from bound Rust crates to `#c` and ANSI-C shims

Until [`@PLN225`](https://github.com/loft-lang/plans/issues/225) retired the `rustc`
native writer (2026-11), `GOALS.md` § *The deeper aim* described loft's dependency story
as inheriting the `cargo` / safe-Rust crate ecosystem in-language. Retiring the `rustc`
backend (`@C170`, `@PLN91`) shifted native library bindings strictly to `#c` declarations
and thin ANSI-C shims built by the C backend's own C compiler
([PACKAGES_C_BINDING.md](PACKAGES_C_BINDING.md), [THIRDPARTY.md](THIRDPARTY.md)).

## Owner rulings behind Goal F, with their dates

[GOALS_SURFACE.md](GOALS_SURFACE.md) states these rulings as rules; their dates were:

- *F beyond the compiler — the engine takes the fastest path* (user-stated core value,
  2026-06-10), with the engine-host transport stack (@PLN18 05a) as the worked model and
  the bulk channel (05c) parked at the time.
- *F extends to the OUTPUT, not just the syntax* (user-stated, 2026-07-31).
- *The natural form is the canonical form — and so the optimised one* (owner, 2026-09-15).
- *The plain spelling is the fast one*, and its clarification that the compiler and the
  stdlib do the tricks — any optimisation is fair game as long as it is safe (owner,
  2026-12-02; [GOALS_PERFORMANCE.md](GOALS_PERFORMANCE.md#the-plain-spelling-is-the-fast-one)).

Goal G's model harness, the drawing library's `bench/`, was first measured in loft#1426.

## Where GOALS.md's sections went — the split of 2026-12-02

On 2026-12-02 GOALS.md became a short statement and its explanations moved, by subject,
into their own documents.  A text reference of the form "GOALS.md § X" written before then
resolves here:

| GOALS.md § (before the split) | now in |
|---|---|
| Purpose — what loft is for; The deeper aim; The destination is BORING; Fixable end to end | [GOALS_PURPOSE.md](GOALS_PURPOSE.md) |
| Legible cost (with *no gun to shoot yourself in the foot with* and *the plain spelling is the fast one*); Goal G | [GOALS_PERFORMANCE.md](GOALS_PERFORMANCE.md) |
| Why a language, not a store bolted on; Minimum syntax, maximum value; The three designs | [GOALS_LANGUAGE.md](GOALS_LANGUAGE.md) |
| North star; Stability trumps features; Goal A | [GOALS_SOUNDNESS.md](GOALS_SOUNDNESS.md) (each also stated in brief in GOALS.md) |
| Goal B | [GOALS_RELEASE.md](GOALS_RELEASE.md) |
| Goal C; The two floors; the foundation-goals paragraph | [GOALS_DOGFOOD.md](GOALS_DOGFOOD.md) |
| Goal D; *The largest instance — the two backends* | [GOALS_PARITY.md](GOALS_PARITY.md) |
| Goal E | [GOALS_MEMORY.md](GOALS_MEMORY.md) |
| Goal F | [GOALS_SURFACE.md](GOALS_SURFACE.md) |
| The three engines; The method mirrors the goals; Bugs hide things; Don't tolerate re-derivation patterns | [GOALS_METHOD.md](GOALS_METHOD.md) |
| The goals at a glance; How the goals relate | GOALS.md itself |



---

## The stack's goals, as read across the projects on 2026-12-04

[GOALS_STACK.md](GOALS_STACK.md) was written on 2026-12-04, on the owner's order to document
in loft where each project states its part of the goals, "so we have clear links".  It was
read from these commits: crawler `7979d2d`, moros `f0b8b03`, hexbody `48f1991`, lavition `81b9492`,
tile-world-game `64f7df8` and loft-libs-world `e704cbe`.  Of crawler and moros the vision-level
documents and the openings of crawler's design documents were read, not their designs, plans
or code.

The owner's statements in its § What tile-world adds were made in conversation on that day,
about the work in tile-world-game: a simple tile set taken into a 3D world, and meshes
deduced from images.  On the same day the owner said that lavition "should eventually be its
own project but we are not there yet", and that "right now we are too scattered" — the two
facts behind the page's first open item as it stood that day: the stack's own statement lived
in crawler's VISION.md, a game's repository.

That item was closed the same day, on the owner's order to "do the loft half": loft holds
lavition's documents until lavition is a project of its own.  The seven stack-level sections
of crawler's VISION.md, at crawler `7979d2d`, were moved word for word into
[LAVITION_VISION.md](LAVITION_VISION.md).  crawler's copy was not cut, because the loft
stream does not write in crawler; that cut is the open item that replaced it.

The owner's sentence under *Goals, not the state of the work* was said that day too, in answer
to this stream's evaluation, which had held the goals against what tile-world-game and its
libraries had built.

[LAVITION_GOALS.md](LAVITION_GOALS.md) was written on 2026-12-04 by the loft stream, on the
owner's order: "Write the lavition goals as a variant on the loft goals, make them verifiable
like the loft ones."  Its quoted sentences are the owner's; the goals' names, the promises and
the Checks are the stream's wording and had not been ruled on by the owner when it was
committed.

The owner's first correction, the same day, was to the page's opening, which had said that
our own games are not the goal.  The owner: releasing games is wanted eventually and is not
their point now, and their proof is also for the outside world.  The statement under *Why
it is built, in the owner's words* was made in the same conversation.

On 2026-12-04 the owner asked whether the whole picture, loft and the libraries, is a
consistent story and reachable, and ordered the answer into the docs.  The readings behind
LAVITION_GOALS.md § What the goals stand on, taken that day and the day before:

- the link matrix of plan 236, on recursive records: in its second batch 139 of 300 cells
  were not right, the same on both backends, several answering wrong with no diagnostic
  ([plans/236-feature-crossings/README.md](plans/236-feature-crossings/README.md));
- tile-world-game's own tests on that day's loft, on the interpreter: 535 of 536 passed in
  61 files; the one failure was a network function not loaded in the scratch setup;
- one test file of `hex_edge`, on the branch `details-at-scale`, passed on the interpreter,
  on `--native`, and on both under `--width 32`.

The link matrix read again on 2026-12-07, on `main` at `405faba78` with a bind's copy
built: all 600 cells right on the interpreter and all 600 on the C backend, and its three
further passes (other start places, a tree, 32-bit integers) clean on the interpreter.
The same day the record update's crossing found two forms that still answer wrong without
a diagnostic, a full literal assigned to the record it reads among them
([plans/236-feature-crossings/p4-record-update.md](plans/236-feature-crossings/p4-record-update.md)).

The same answer found three sentences missing from the story, which the page then gained:
loft is the one tool left to learn; exact is the promise for what stands and determined the
promise for what moves; and the stack is itself more than a small team's work, so the
owner's review is the scarce step.  The first wording of Goal A had promised equality for
everything.

The links the page reports were counted that day as the number of Markdown files in each
project that cite the other: crawler cited loft's GOALS.md in 2 files and moros in 7; moros
cited loft's GOALS.md in 2 and crawler in 2; hexbody cited crawler in 13 and moros in 9, and
loft's GOALS.md in none; tile-world-game and loft-libs-world cited loft's GOALS.md in none;
no project cited `lavition/lavition`.
