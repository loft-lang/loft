<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — predictable memory

This document answers *what "the source is the truth" means for loft's memory, and the bar
it sets against Rust*: Goal E's definition, why it differs from soundness, the exceptionless
rule the programmer sees, and the Check that keeps it.  It is the full text behind Goal E in
[GOALS.md § The goals](GOALS.md#the-goals).

---

## Goal E — Predictable memory (the programmer's model *is* the truth)

**Definition.** The runtime's memory behaviour matches the **plain reading of the
source**: a value's heap memory is freed when its **scope** ends, with **no
exceptions the programmer has to learn**. The model is small enough to hold fully
in your head — write a vector inside a block, and it is freed at the end of that
block, full stop.

This is **different from [Goal A](GOALS_SOUNDNESS.md#goal-a--soundness-no-silent-corruption).**
A program can be perfectly *sound* (no
corruption) and still hold far more memory than the source suggests, because the
runtime quietly keeps it alive. Goal A asks "is it safe?"; Goal E asks "**can the
programmer predict it?**"

**Why it's a goal, and the bar it sets.** The appeal of this kind of control is
that the memory model is small, the source is the truth, and when something goes
wrong the fault is the programmer's — knowable and fixable. Rust buys safety with a
static analysis the programmer must reason about, so debugging often becomes "what
did the compiler decide?". loft makes a different bet: **the compiler places frees at
compile time and verifies its own placement over the IR before the program runs**
([STORE_RECORDS.md](STORE_RECORDS.md)), backed by runtime store guards, with zero
proof obligations handed to the programmer. That lets the *rule* be the whole model.
The aim, stated plainly:

> **On the single axis of safe AND predictable (the programmer stays in control),
> surpass Rust** — not at performance, concurrency, or ecosystem, but here,
> because Rust cannot separate safety from its hidden machinery and loft can.

What makes or breaks it: the **rule the programmer sees stays exceptionless** — "a
value dies when its scope dies". All the cleverness — last-use analysis, reference
handling, deciding slot vs heap — lives **only in the implementation, out of
sight**. The moment the *rule* grows an "except when captured / iterated /
reassigned…" that the programmer must memorise, loft has rebuilt Rust's hidden
complexity in a new form. When loft's behaviour surprises the plain reading of the
source, that is a **loft bug** — never "harmless", never worked around in docs.

A divergence between the stated model and reality is fixed by **removing** hidden
machinery, not by adding cleverness — the law [GOALS_METHOD.md § The method mirrors the
goals](GOALS_METHOD.md#the-method-mirrors-the-goals) turns on loft's own reasoning.

**Check.**
- The compile-time store-records checker (`cargo test --release --test ownership_oracle`,
  [STORE_RECORDS.md](STORE_RECORDS.md)) reports zero leaks, double frees, or
  post-free reads across the corpus, derived independently of `deps` and `skip_free`.
- `LOFT_STORE_GUARD=1` is **silent across the corpus** — no block-scoped vector
  store is freed later than the block it belongs to
  ([plans/2-vector-store-watermark/fix-design-store-lifetime.md](plans/2-vector-store-watermark/fix-design-store-lifetime.md)),
  and `#[cfg(debug_assertions)]` enforces `reclaim_guard` in the debug-assertions sweep.

Healthy when the compile-time oracle and the runtime guard both hold corpus-wide *and
keep holding* as new code lands.  How the reference count was removed and compile-time
store verification arrived: [GOALS-history.md](GOALS-history.md).

## See also

- [plans/2-vector-store-watermark/fix-design-store-lifetime.md](plans/2-vector-store-watermark/fix-design-store-lifetime.md)
  — the predictable-memory fix design and the `LOFT_STORE_GUARD` detector (free a vector
  store at its scope, decoupled from the slot).
- [OWNERSHIP_MODEL.md](OWNERSHIP_MODEL.md) / [LIFETIME.md](LIFETIME.md) — the ownership
  model and the store lifetimes that implement the rule.
- [GOALS_PERFORMANCE.md § Legible cost](GOALS_PERFORMANCE.md#legible-cost--you-keep-the-performance-critical-decisions)
  — the layout/cost sibling: *where* a value lives and what it costs.
