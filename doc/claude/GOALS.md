<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS.md — what loft is for, and the goals that serve it

loft is not the goal. loft is the **foundation**: the lowest layer of plumbing.
The real goal is the **libraries and tools built on top of it** — lavition (the
engine), the hex-world library, the editor, the games. loft exists so those can
be built, picked up, and enjoyed.

This page is the short statement: the aim, the seven goals (A–G) with the Check that
measures each, and the priorities between them.  Each part is explained in full in its own
document ([§ The subject documents](#the-subject-documents)).  A Check stays the same over
time; its result does not — run it to see where you stand today.

## What loft is for

One drive runs through every layer: **do the hard plumbing yourself, deeply, so someone
else can just pick it up and have fun.**  loft is built from the **game maker's** side of the
screen: memory, types, errors and lifetimes are carried by the language, out of sight, so
the person making the game thinks about the game.  loft handles memory, types and the store;
the hex-world library handles the world; the editor handles authoring; the server handles
networking.  The destination is lavition's identity: *the engine where the hard parts are
already done.*

- **A semantically clean view; any trickery inside** — the leading guideline.  The programmer
  sees one clean meaning for every construct, and loft weeds out the strange corner cases that
  most programmers would not know about, and should not have to.  Beneath that meaning the
  compiler and the runtime may do any trickery — share where the meaning copies, keep a view,
  place a value elsewhere, reuse a buffer — as long as no program can observe it.  An
  optimisation a programmer could observe is a change of meaning, and is not made.
- **A thing is done when picking it up is fun** — not when it is feature-complete.
- **Adoption is a result, not a steering input.**  Every decision is made on two things
  only: staying true to the idea, and depth.
- **Software that does not fail for software reasons.**  loft carries the correctness load
  itself instead of handing it to the programmer, and asks for load only at the right
  moment — never at run time, never in the common path (a well-built library needs zero
  `as`).  Reliability comes by construction, not by testing.
- **The destination is boring** — a tool noticed only in its absence.  Its tools say
  nothing when nothing needs acting on, never make our roadmap the user's problem, explain
  at the moment of failure, and carry no ceremony.
- **Fixable end to end.**  Every layer of the distribution is open and fixable in-house, the
  default is fix, not file, and readable libraries hand that fixability to the teams that
  use them.
- **A language, with the least syntax.**  The value, its layout, its stored form and its
  serialization are one representation, so data survives a live edit of its types.  A
  feature earns new syntax only when it cannot fall out of the core.  Three designs are why
  the language exists — the `for` loop as a select statement, PEG in the matcher, the
  flexible iterator — and a change that makes one harder to write is weighed against that.

## No gun to shoot yourself in the foot with

- **No switch, library function or construct makes a program markedly slower somewhere
  else.**  A feature's cost is paid where it is used, or decided per value by the data's
  own flow — never by whether the program contains it anywhere (`@C178`).
- **The plain spelling is the fast one.**  The programmer learns no optimisation idioms; a
  spelling slower than a less obvious equivalent is a defect of the compiler or the stdlib,
  fixed there.  The tricks are loft's to do: any optimisation is fair game as long as it is
  safe — it never changes what a program answers and never trades soundness for speed.
- **The code describes what the programmer wants; how it is done is loft's.**  A rule states
  what a program answers, read from its text, never a mechanism: "copy", "share", "inline" or
  "box" is an implementation, free to change per site as long as no program can tell.  A
  rule phrased as a storage choice is restated as a meaning before it is decided.
- **A programmer can see what the program does.**  Which function a call reaches, what type
  a value has and where a value is released are read from what is written: the declarations
  and the text at the site.  A rule a reader can apply only by working through the
  compiler's own steps is unsound in this sense, even when every program it admits answers
  right, because the programmer cannot tell what runs.  Such a rule is simplified, and the
  first cure is to REFUSE the close case, not to rank it: two
  definitions too alike to tell apart at a call are an error where they are declared.
  The reason for such a refusal is the programmer, never the compiler: a case is refused
  because whoever meets it in a program cannot tell what it does, not because it is hard to
  build or to debug.  A refusal argued from the compiler's cost is Goal F's "error that
  exists to feed the compiler", and is not made.
  Nothing near C++'s templates enters the language — no definition chosen by substitution,
  by ranking candidates on facts the compiler inferred, or by which candidate fails to
  compile (the owner's veto).  A design that touches which definition is reached, how a
  type is found or what the compiler infers is held to this with diligence: it states the
  one sentence a programmer uses to predict the answer, and shows a program for every
  input that sentence reads.
- **Performance-critical decisions stay the programmer's.**  Allocation topology stays
  visible and in the programmer's hands; the bookkeeping that is not performance-critical
  is automated deterministically, and robustness is the compiler's work, not a run-time
  tax.
- **No run-time machinery papers over a lifetime question.**  Who owns and who frees a value
  is decided by the compiler — never by a reference count, a garbage collector, a thread
  local or a per-run test that picks the release.  Such machinery costs every program that
  reaches it, blocks optimisations, hides the defects in the lifetime code that a static
  decision would surface, and invites the next one.  Swapping one for another is not a
  removal.  The register of the ones still in the tree, and the audit every PR runs:
  [RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md).

## The plain language is enough for a game or a script

loft has forms that say how a value is held or handed over: `&`, `const`, `reference<T>`, `array<T>` and the
like.  **A programmer of the logic of a game or of a small script never has to write one** (owner).  With plain
`vector` and plain parameters the program is right and fast; the compiler works out the rest.

Those forms are for who writes a library, and for a program that has grown so large that the borders between
its files matter, as in loft's own compiler.  There the compiler cannot see everything, and the form says what
it cannot see.

What follows for every design:

- a rule may ask for such a form only at a border the compiler cannot look across: a `pub` item, another file,
  a library.  Inside one file it is worked out;
- a diagnostic that sends a programmer to such a form is wrong where the plain program could have been
  compiled right;
- a library chooses these forms for its users, so that the program that uses it stays plain.

## The goals

Each goal is a promise and a **Check** — something to run or observe — so progress is
measured, not claimed.  The bar covers loft (the foundation) *and* the libraries on top (the
real end): each library, on every target, good enough to be fun
([LIBRARY_CHECKLIST.md](LIBRARY_CHECKLIST.md)).

| | Goal | Promise | Checked by | In full |
|---|---|---|---|---|
| **A** | Soundness | no wrong or corrupt result from undefined behaviour, now and across toolchain upgrades | the per-PR `guard`/`asan` jobs, `stack_align_guard` silent corpus-wide, the nightly Miri gate | [GOALS_SOUNDNESS.md](GOALS_SOUNDNESS.md#goal-a--soundness-no-silent-corruption) |
| **B** | Release & legibility | it ships on a cadence, a new user starts from the docs alone, and the libraries stay readable as the teaching corpus | a release tag with its CHANGELOG entry; `loft install` end to end; install → first program → `use` a library on a clean machine | [GOALS_RELEASE.md](GOALS_RELEASE.md) |
| **C** | Capability | real consumers keep building and running | the consumer build matrix, read as `N/total` — a falling fraction is the alarm | [GOALS_DOGFOOD.md](GOALS_DOGFOOD.md) |
| **D** | Parity | identical on every OS, processor width and backend | the 3-OS CI matrix; a differential run with zero differences in output and diagnostics; the 32-bit C sweeps | [GOALS_PARITY.md](GOALS_PARITY.md) |
| **E** | Predictable memory | a value's heap memory is freed when its scope ends, with no exceptions to learn — *surpass Rust here* | the store-records checker clean corpus-wide; `LOFT_STORE_GUARD=1` silent | [GOALS_MEMORY.md](GOALS_MEMORY.md) |
| **F** | Friction-free | no syntax, annotation or blocking error exists to feed the compiler; the program is presumed right | no feature design reaches "the user must write X so the compiler can Y" | [GOALS_SURFACE.md](GOALS_SURFACE.md) |
| **G** | Performance | every public routine within a stated bar of its industry reference twin, the twin never shipped | `M-perf-pass` each release; `formal/performance.md`'s deviation count shrinking | [GOALS_PERFORMANCE.md](GOALS_PERFORMANCE.md#goal-g--performance-every-routine-pulls-its-weight) |

All seven point at one destination: **boring**.  Soundness, parity and predictable memory
remove the surprises; friction-free removes the ceremony.  A release whose headline is
*fewer things you have to think about* is the one that moved furthest.

## North star

**loft is stable when it is correct now AND stays correct as the world changes underneath
it** — new compiler toolchains, new platforms, new ways consumers write code.  The failure
mode guarded against is **latent undefined behaviour**: a bug that passes every test today,
then shows up as silent data corruption after a compiler upgrade or on a stricter platform.
"Passes today" is not "stable."  In full: [GOALS_SOUNDNESS.md](GOALS_SOUNDNESS.md#north-star).

## Stability trumps features

A feature must be needed enough to cover what it costs — brittle constructions, bug surface,
implementation complexity.  When it does not, **limit the feature**: forbid the expensive
shape at compile time with an error that names the supported path, and keep the cheap shape.
Each cut is recorded in [DESIGN_DECISIONS.md](DESIGN_DECISIONS.md), with its rejection
diagnostic pinned by a test, so it stays cheap to reevaluate.  How to apply it and the worked
example: [GOALS_SOUNDNESS.md](GOALS_SOUNDNESS.md#stability-trumps-features).

## How the goals are worked

Three engines, all required, none finding the others' bugs: **dogfood** (is loft useful?),
the **sanitizer** (is loft safe?) and the **rule-led walk** (does loft do what its rules
say?).  The stated model must match reality, in the runtime and in our own reasoning: a
divergence is a bug, fixed by **removing** hidden machinery, not by adding cleverness.  Bugs
are cleared before the model is trusted, and a re-derivation pattern is engineered away as a
class — observe, reify, prove coverage, cut over — never patched one site at a time.  In full:
[GOALS_METHOD.md](GOALS_METHOD.md).

## The two floors

The dogfood loop sets the agenda, standing on two floors, each with a bar tied to what a game
needs: the **soundness floor** (the sanitizer gate green and covering the surfaces the games
use) and the **structure floor** (the libraries a game depends on extracted, installable and
version-stable through the registry).  Above them sits the per-library quality bar.  In full:
[GOALS_DOGFOOD.md](GOALS_DOGFOOD.md#the-two-floors--what-the-game-work-stands-on).

## How the goals relate

```
       useful ───────────► safe ───────────► predictable
   C (capability)      A (soundness)      E (predictable memory)
   B (release)         D (parity)             the programmer's model
        │                                     is the truth
        └── sets the agenda, standing on the soundness floor (A)
            and the structure floor (B)

   F (friction-free surface) ── orthogonal: the user-friction cost
        of delivering any of A–E must stay near zero
   G (performance) ── orthogonal: each routine within the bar of its
        industry reference twin, without costing B's readable libraries
```

Dogfood makes loft *worth using*. The sanitizer makes it *safe to keep using*. Goal
E makes it *predictable to reason about* — safe is not enough if the programmer
cannot hold the memory model in their head. A (*no corruption*) and E (*no
surprise*) are different properties: Rust achieves the first but not the second, and
separating them is where loft aims to surpass it. Goal F sits across all of them:
each of A–E must be delivered **without billing the programmer** in syntax or proof
obligations.

## The subject documents

- [GOALS_PURPOSE.md](GOALS_PURPOSE.md) — what loft is for: the drive, the deeper aim
  (mental load, the right moment, reliability without the cage), the boring destination,
  fixable end to end.
- [GOALS_LANGUAGE.md](GOALS_LANGUAGE.md) — why a language and not a bolted-on store (live
  migration), minimum syntax for maximum value, the three designs.
- [GOALS_PERFORMANCE.md](GOALS_PERFORMANCE.md) — legible cost, no gun to shoot yourself in
  the foot with, the plain spelling as the fast one, Goal G.
- [GOALS_SOUNDNESS.md](GOALS_SOUNDNESS.md) — the north star, stability trumps features, Goal A.
- [GOALS_RELEASE.md](GOALS_RELEASE.md) — Goal B.
- [GOALS_DOGFOOD.md](GOALS_DOGFOOD.md) — Goal C and the two floors.
- [GOALS_USEFUL_NOT_STABLE.md](GOALS_USEFUL_NOT_STABLE.md) — why dogfood cannot measure
  stability, and how to rank the unwalked cells.
- [GOALS_PARITY.md](GOALS_PARITY.md) — Goal D and the two backends.
- [GOALS_MEMORY.md](GOALS_MEMORY.md) — Goal E.
- [GOALS_SURFACE.md](GOALS_SURFACE.md) — Goal F.
- [GOALS_METHOD.md](GOALS_METHOD.md) — the three engines, the method mirrors the goals, bugs
  hide things, engineering re-derivation away.
- [GOALS_STACK.md](GOALS_STACK.md) — the stack above loft: which project states which part
  of the goals, in which file, and what is said in more than one place.
- [LAVITION_GOALS.md](LAVITION_GOALS.md) — the goals of the stack above loft, as variants
  of A–G, each with its Check.
- [GOALS-history.md](GOALS-history.md) — dated readings, the owner's dated rulings, and where
  each section of this page went.
