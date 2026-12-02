<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — a friction-free surface

This document answers *where the line runs between what the programmer writes and what the
compiler carries*: Goal F's definition, the presumption that the program is right, the
friction test, the natural form as the optimised one, the output and engine surfaces it
also governs, and its Check.  It is the full text behind Goal F in [GOALS.md § The
goals](GOALS.md#the-goals).

---

## Goal F — Friction-free surface (the language serves the programmer, not the compiler)

**Definition.** No syntax, annotation, or blocking error exists just to feed the
*compiler's* analysis. The programmer writes what expresses intent. The compiler's
internal needs — lifetime tracking, confinement proof, slot assignment — are the
**implementation's** problem and stay invisible. When the compiler cannot prove
what it wants, it **takes the cost itself** (a missed optimisation, a copy, a postponed
feature); it does **not** hand the programmer a form to fill in. Warnings are the
one allowed channel: they describe the consequences of the programmer's *own*
choices, and they are **free to ignore**.

**Why — the Rust grievance, stated plainly.** Rust bought safety by pushing its
analysis onto the syntax: `'a` lifetimes, `move`, turbofish, `Pin` — ceremony that
serves the borrow checker, not the author. Once that syntax ships, it cannot be
removed; Rust's long-running ergonomics effort shows how hard that is to undo. loft
refuses the first step: **rather miss a feature than add friction.** This is paid
for by [Goal E](GOALS_MEMORY.md)'s bet — **the compiler proves its own store placement over the IR**
([STORE_RECORDS.md](STORE_RECORDS.md)), rather than asking the user for a static
proof. No user-side proof means **no proof obligations to put on the syntax**. E
removes the machinery from the *model*; F removes it from the *syntax* — the same coin.

**The program is presumed right.** Code is the programmer's expression of intent, so loft
assumes it is correct and makes it work.  A refusal is justified only when the construct cannot be
implemented SOUNDLY — never because the implementation finds it inconvenient, and never because an
internal representation made an exception easier.  Three decisions are this rule applied: a link to a
stored tuple works like a link to a struct, because the rule that refused it rested only on how
tuples were stored (`(B-Ref-Lvalue)` holds for every place); a type the program defines wins over a standard-library type of the
same name wherever it is written (@C101); and a type a `pub fn` hands out is usable by its
caller without extra ceremony, while nothing else leaves its file without `pub` (@PLN187).  Before
shipping a refusal, ask *can this be implemented soundly?* — if it can, the refusal is the defect.

**The friction test.** For any syntax or error, ask: *does this serve the
programmer or the compiler?*
- a type on a signature (documents intent), a warning about an unused value (the
  programmer's choice, ignorable) — serves the programmer: **keep**;
- a lifetime annotation, a `move`, a "restructure it so I can prove it" error —
  serves the compiler: **refuse** — infer it, default it, or drop the feature.

**The natural form is the canonical form — and so the optimised one (owner).**
F has a performance half.  The programmer is not assumed to know the store model
inside — that a record returned from a call lives in a hidden buffer, that a first
bind copies, that a field assigned from a local copies again — so the most natural
spelling of a program (*build a record, return it, put it in a field*) is the
CANONICAL spelling, and the compiler owes it the efficient code: it determines the
temporaries itself and removes them.  A consumer that rewrites its parser around the
store model to make fewer objects has been handed a form to fill in, which is the
friction F forbids wearing a performance hat.  The drawing library's `parse` row is
the measurement (@PLN164): thirteen lines of the natural style cost a dozen store
lifecycles and four deep copies per line, none asked for by the program.
**This is not a licence to optimise every path under the sun.**  The test is put to
each spelling FIRST — *is this natural to write, the form a programmer reaches for
without knowing the store model?* — and the compiler's effort goes to the spellings
that pass it.  A contrived spelling keeps the correct, slower code it has and is
DEFERRED with its case written down, which is the ordinary state of most cases at
any moment and never a defect; the natural ones are few and are where the whole of
the gain sits.  The cost side of the same principle — the plain spelling is the fast
one — is [GOALS_PERFORMANCE.md § Legible
cost](GOALS_PERFORMANCE.md#legible-cost--you-keep-the-performance-critical-decisions).

**Missing a feature is the preferred side — and is not the same as friction.**
Refusing an operation the language **cannot do safely** (the unsound-capture error
in `parallel{}` → "use `for par`") is *missing a feature*, not pushing work onto
the user. It says "this isn't available yet, here is the supported path" — never
"annotate X so I can allow it." The line is exact: an error that **bounds the
language** is fine; an error that **bounds the user into serving the compiler** is
the friction F forbids.

**Grounding.** F's deeper reason is the [Purpose](GOALS_PURPOSE.md#purpose--what-loft-is-for) — *do
the hard plumbing so it is fun to pick up*. That makes friction **fatal, not
cosmetic**: a Goal-F violation means the plumbing isn't finished, so whoever picked
it up gets a *fight* instead of fun, and leaves. The crawler dogfood made this
literal — its "survival guide" of store-lifetime workarounds (C1/C3/C4/C18 →
[loft#248](https://github.com/loft-lang/loft/issues/248)) *is* the plumbing not yet
done.

**Check.** No feature design ever reaches "…and the user must write X so the
compiler can Y." When it does, the *feature* is wrong, not the user — infer X,
default it, or cut it. The store-confinement analysis is the worked model: zero
user-facing surface, and a **silent fallback** to a higher watermark when it cannot
prove confinement — the programmer never learns the analysis exists.

**F extends to the OUTPUT, not just the syntax (user-stated).** Friction
is also every line a tool prints that the reader did not need. So the same test governs
what a command SAYS: silence when nothing needs acting on, no plan numbers or
not-yet-implemented apologies aimed at users, the full explanation reserved for the
moment something is actually wrong, and no ceremony. A tool that reports its own good
health teaches people to skip the line where it eventually reports the opposite.  See
[GOALS_PURPOSE.md § The destination is BORING](GOALS_PURPOSE.md#the-destination-is-boring--a-tool-you-notice-only-when-it-is-missing).

**F beyond the compiler — the engine takes the fastest path (user-stated core
value).** The same test governs the whole lavition surface, not just
syntax: *we do not bother the developer with details where they don't help/aid
them* — and no developer wants slow network traffic, so speed is never a knob.
The engine-host transport stack is the worked model (@PLN18 05a): the kernel
negotiates UDP per client *inside* the WS handshake (an `X-Loft-UDP` response
header — no loft code on either side touches it), `sync_send` rides the fastest
path that client supports, web pages stay on WS from the very same call, and a
silent keepalive timeout falls the path back — meaning-code never branches on
transport. The bulk channel (05c) applies it one level deeper:
broadcast vs unicast vs WS is **measured per seat** and picked automatically.
The pattern generalizes: defaults = the fastest correct path; what surfaces is
read-only introspection (`udp_bound`), never a switch the developer must set to
get speed.

**Relation.** F is **orthogonal** to the useful → safe → predictable axis: it limits
the user-friction cost of delivering any of A–E. It is closest to E (both keep
hidden machinery from leaking out), but E guards the **memory model** while F guards
the **whole syntax** — and, per the paragraph above, the engine surface too.  The dates
of the owner's rulings above: [GOALS-history.md](GOALS-history.md).

## See also

- [API_SURFACE.md](API_SURFACE.md) — Goals F + B at the named-API level: the language,
  the stdlib and the libraries checked for duplicate, confusable, undocumented and footgun
  functions.
- [DIAGNOSTICS.md](DIAGNOSTICS.md) § Diagnostic tiers — a warning gates only when ignoring
  it can produce a wrong result.
