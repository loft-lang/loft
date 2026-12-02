<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — soundness and stability

This document answers *what "stable" means for loft and how soundness is kept*: the north
star (correct now and across toolchain changes), the rule that stability trumps features,
and Goal A with its Check.  It is the full text behind [GOALS.md § North
star](GOALS.md#north-star), [§ Stability trumps features](GOALS.md#stability-trumps-features)
and Goal A in [GOALS.md § The goals](GOALS.md#the-goals).

---

## North star

**loft is stable when it is correct now AND stays correct as the world changes
underneath it** — new compiler toolchains (the rustc that builds loft, the C compilers
that build its programs), new platforms, new ways consumers
write code. The failure mode we guard against is **latent undefined behaviour
(UB)**: a bug that passes every test on today's toolchain, then shows up as silent
data corruption after a compiler upgrade or on a stricter platform. "Passes today"
is not "stable."

## Stability trumps features

**The rule.** A feature must be needed enough to cover what it costs — and the
cost is counted in the currency that matters here: brittle constructions, bug
surface, and implementation complexity. When the value does not cover the cost,
we **limit the feature**: forbid the expensive shape at compile time with an
error that names the supported path, and keep the cheap shape. Features serve
stability, never the reverse. This is a default to keep in mind, not a hard
line — each cut is recorded in
[DESIGN_DECISIONS.md](DESIGN_DECISIONS.md) precisely so it stays cheap to
reevaluate when a real consumer brings new evidence of need.

**How to apply it.** When a bug investigation reveals that a language shape only
works through fragile machinery — an ownership story with no defined owner, a
parse-order-sensitive decision, a repair per case — ask first: *what programmer
need pays for this?* Consult the dogfood consumers. If every real program is
content with a simpler shape, cut the expensive shape instead of repairing it.
The rejection must hand the user the supported path ([Goal F](GOALS_SURFACE.md) draws
the exact line: an error that **bounds the language** is fine; an error that makes the
user **serve the compiler** is not). [Goal E](GOALS_MEMORY.md)'s subtraction principle
is the same move on the implementation side — remove the mechanism rather than guard it.

**Worked example.** [#314](https://github.com/loft-lang/loft/issues/314): a
scalar captured by several closures, one of them mutating it, only worked
through shared heap cells with "first death wins" ownership — refcounting-shaped
complexity with no counter behind it. No consumer needed the shape (the kernel
program that surfaced it preferred a struct, which also makes the sharing
visible in the source). Decision: reject the multi-closure shape at compile
time; the single-closure accumulator — one record, one owner, sound — stays.

**Check.** Every limited feature has a [DESIGN_DECISIONS.md](DESIGN_DECISIONS.md)
entry naming the cost it avoided and the supported alternative, and its
rejection diagnostic is pinned by a test.

## Goal A — Soundness (no silent corruption)

**Definition.** loft never produces wrong or corrupt results from undefined
behaviour, and stays that way across toolchain upgrades. This is a *continuous*
property: it is met by a sanitizer that keeps running and keeps catching new UB,
not by one clean run.  Goal A is the sanitizer engine's goal
([GOALS_METHOD.md § The three engines](GOALS_METHOD.md#the-three-engines-all-required-none-finds-the-others-bugs)).

**Check.**
- `ci.yml`'s per-PR `guard` and `asan` jobs are green on `main` (and on the PR
  under review).
- `cargo test --features stack_align_guard` fires zero times across the whole
  corpus (every test binary, not just `issues`).
- The nightly `miri.yml` gate is green.

Healthy when all three hold *and keep holding* as new code lands.

## See also

- [plans/finished/53-sanitizer-ci-lever/](plans/finished/53-sanitizer-ci-lever/README.md)
  — the sanitizer lever and the stack-alignment work.
- [plans/53-program-level-fuzzing/](plans/53-program-level-fuzzing/README.md)
  — program-level fuzzing feeds both the UB sweep and the cross-backend differential
  ([Goal D](GOALS_PARITY.md)).
- [plans/54-sanitizer-coverage-expansion/](plans/54-sanitizer-coverage-expansion/README.md)
  — remaining sanitizer-coverage items.
- [GOALS_DOGFOOD.md § The two floors](GOALS_DOGFOOD.md#the-two-floors--what-the-game-work-stands-on)
  — the soundness floor the game work stands on.
