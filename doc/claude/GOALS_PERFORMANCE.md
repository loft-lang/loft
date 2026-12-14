<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — legible cost and performance

This document answers *who decides what a program costs, and how fast loft must be*: the
performance-critical decisions loft keeps in the programmer's hands, the bookkeeping it
automates deterministically, the rule that no feature slows a program somewhere else, the
plain spelling as the fast one, and Goal G's measured bar against industry reference
twins.  It is the full text behind [GOALS.md § No gun to shoot yourself in the foot
with](GOALS.md#no-gun-to-shoot-yourself-in-the-foot-with) and Goal G in [GOALS.md § The
goals](GOALS.md#the-goals).

---

## Legible cost — you keep the performance-critical decisions

There is a second failure that "does not fail for software reasons" has to cover, and it
is the one that generated loft: code that is **correct at low scale and fatal at
production**. A construction runs fine on a developer's small dataset, then breaks the
day real load arrives — an N+1 access pattern, an unbounded cache, a GC that never paused
until the allocation rate was real. The code was not wrong; it was wrong *at a scale the
source did not reveal*, because the language hid the decisions that determine cost. The
worst case is **interleaved on-the-fly allocation** — objects scattered across the heap as
they are created, invisible until the working set outgrows cache, and *unactionable* even
once diagnosed, because a managed language gives no lever to dictate placement.

So loft draws a line by **performance-criticality**: a performance-critical decision is
never abstracted away — **allocation topology (group related data into one allocation,
split unrelated data into another) stays visible and in the programmer's hands** — while
the bookkeeping that is *not* performance-critical is automated, but **deterministically**
(freeing at scope/owner death, not a tracing collector; a copy by a legible rule, not a
silent deep copy). What loft refuses is *hidden, nondeterministic* machinery — a tracing
GC, a surprise reallocation. This is the layout/cost sibling of **[Goal E](GOALS_MEMORY.md)**:
E makes *when*
a value dies match the source; this makes *where* it lives, and *what it costs*, the
programmer's to see and set. The mechanism is [OWNERSHIP_MODEL.md § the control
story](OWNERSHIP_MODEL.md#why-this-shape--the-control-story-makers-call); the realized
speed of it is a `--native` concern (the interpreter's dispatch overhead masks locality),
so loft lets you *express* the right layout and `--native` turns that into machine
cost.

The same line holds for **safety**: robustness is the compiler's work, not a tax on the
shipped program.  Where a defect can be closed by a fact the compiler has (a binding that is
rebound or not, a store that is one call site's or not), it is closed there, at compile time,
and the generated code carries no check for it.  A run-time check is the last resort, for a
question no static fact can answer; and a check that already exists to buy an optimisation (a
store compare that saves an allocation per loop pass) is kept for that saving, never widened
into a correctness guard that every program then pays for.

## No gun to shoot yourself in the foot with

loft hands the programmer **no gun to shoot themselves in the foot with**: no switch, no
library function and no construct makes a program markedly slower somewhere else.  A line far
from the hot code must not change that code's speed — loading a settings file, one `#lock`,
an unrelated import.  What a feature costs is paid where it is used (a loader pays for checking
what it loads) or decided per value by the data's own flow, never by whether the program
contains it anywhere (`@C178`).

For the same reason, while loft's surface never imposes NASA/JPL Rule 3's strict ban on
post-initialisation allocation, the engine and shipped libraries target the near-NASA steady
state inside hot routines: start working stores and buffers with a sensible default capacity,
reuse them across runs of the algorithm, and claim more memory only on the rare occasion a
workload crosses its high-water mark — keeping latency flat and preventing mid-loop buffer
relocations ([PERFORMANCE.md § Reuse allocations from a sensible
default](PERFORMANCE.md#reuse-allocations-from-a-sensible-default-grow-only-at-a-new-high-water-mark)).

## The plain spelling is the fast one

Nor does loft ask the programmer to learn optimisation idioms: the plain spelling is the fast
one.  `s += part` in a loop builds the text in place, where Python taught a generation to
collect parts in a list and `join` them, and C to manage the buffer by hand.  A spelling that
is slower than a less obvious equivalent is a defect of the compiler or the stdlib, fixed
there — never a pattern for the programmer to memorise.

That puts the tricks on loft's side, not out of bounds.  The compiler and the stdlib will do
almost anything to make a program fast — rewrite a construct, specialise a routine, change a
representation — as long as the optimisation is **safe**: it never changes what a program
answers, and it never trades soundness for speed.  The programmer writes the plain spelling;
loft carries the cleverness, out of sight, the same way it carries memory and lifetimes.  The
natural-form half of this rule — which spellings earn the compiler's effort — is
[GOALS_SURFACE.md § Goal
F](GOALS_SURFACE.md#goal-f--friction-free-surface-the-language-serves-the-programmer-not-the-compiler).

## Goal G — Performance (every routine pulls its weight)

**Definition.** loft is a **fast implementation**, measured — not against its own
previous release, which compares to nothing outside the project, but against
**reference implementations in industry-standard languages** (pure Rust; C#
admissible).  Every public routine of the stdlib and of a shipped library keeps its
native time within a stated per-class bar of its reference twin, on a fixed workload
whose lanes are proven output-hash-equal before any comparison is admitted.  The
contract is [formal/performance.md](formal/performance.md) (`Perf-Like` /
`Perf-Weight` / `Perf-Twin` / `Perf-Cure`); the model harness is the drawing
library's `bench/`, and @PLN158 generalizes it.

**Scope.** This is a *within-the-bar* goal, and it amends nothing in Goal E's axis
statement: loft does not claim to surpass Rust at performance — it claims not to fall
behind the industry by more than the stated bar, per routine, measured per release.
And the CURE discipline is what keeps G from eating [B](GOALS_RELEASE.md): the twin
measures and never ships, so getting fast never costs the libraries their readability.

**Check.**
- `make release-checklist` → `M-perf-pass` read on the cycle (the per-library
  `bench/compare.py` tables, hashes agreeing, ratios within the bar).
- `python3 scripts/rule_tags.py check` green with `formal/performance.md`'s
  deviation count shrinking — each `D-perf-n` names a routine class below the bar.
- `make profile` attribution on any flagged routine: a loft hot loop matching its
  reference's is an ENGINE deviation (like D-perf-1), never a library rewrite.

**Relation.** G is the measured half of [§ Legible
cost](#legible-cost--you-keep-the-performance-critical-decisions): that section keeps
performance-critical *decisions* in the programmer's hands; G keeps the *implementation
underneath* those decisions competitive, so a maker who did everything right is not
slow anyway.

## See also

- [PERFORMANCE.md](PERFORMANCE.md) — the performance work and its measurements.
- [NATIVE.md](NATIVE.md) § Optimisation tiers — the semantics build versus what ships.
- the `loft-optimize` skill — making a program faster without making an answer wrong.
