<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 P7 — what a copy of a linked record means

**Approved by the owner (2026-12-04): A′** — a copy rebases the links whose targets lie inside
the copied value and keeps the links to records outside it, proved safe at compile time; only a
link that would outlive its target is refused (k3, as today).  k4's answer changes (`2 20`).

D5 makes a `reference<T>` a link from a store to a place inside that same store.  A COPY of a
record or a structure that holds such links (P2-R1: a bind copies) puts the copy in a store of
its own, so each link must either land inside the copy or leave its store — which D5 forbids.

## The programs

Measured today on both backends ([probes/p7/](probes/p7/)); the candidates are hand-computed.

| Program | Shape | Today | A rebase inside the copy, refuse a link that would leave it | B copy follows the links | C the copied link becomes null | D today: a copy keeps links into its source |
|---|---|---|---|---|---|---|
| k1 | elements of one vector link each other | 2 | 2 | 2 | 2 | 2 |
| k2 | an element copied out and changed (`x = ns[0]; x.v = 10`), then `ns[1].v = 20` | 10 20 1 | **refused**: the copy would carry `next` out of `ns`'s store; the message names `&ns[0]` (change it in place) and a copy of the whole vector | 10 2 1: `ns[1]` copied too, and whatever it links, transitively | **10 null 1**: the link silently lost | 10 20 1, a link across stores |
| k3 | the copied element returned, outliving the vector | refused | refused | the copy and what it links | a node with a null link | refused |
| k4 | the whole vector copied (`ms = ns`), then `ns[1].v = 20` | **20 20** | **2 20**: the copy's links name the copy's own records | 2 20 | 2 20 | 20 20: the copy changes when its source does |

## The candidates

- **A, rebase inside the copy, refuse a link that would leave it** (first proposal, replaced by A′ below) — a copy is a
  value: a link whose target lies inside what is copied is rewritten to name the copy's own
  record, and a copy that would carry a link out of its store is refused where it is written.
  Copying a whole collection or a whole store therefore just works (k4); copying one element
  that links to a sibling (k2) is refused, with the in-place spelling named.
- **B, a copy follows its links** — copies every record reachable through links, so a copy of one
  graph node can copy the whole graph: an unbounded cost hidden in a plain `=`.
- **C, the copied link becomes null** — silently changes what the copy reads.
- **D, today** — a copy shares its links with its source: half a value (k4), and a link across
  stores, which D5 refuses.

A gives every copy one meaning — a value whose links stay inside it — refuses only the shape
D5 already rules out, and needs no run-time decision: which fields are links, and whether their
targets lie inside the copied value, is known per type and per copy site.  The rewrite of the
links is part of the copy itself, a loop over the copied records' link fields, not a lifetime
decision.

Because every link then stays inside its own store, a link no longer needs its store number:
it can be stored as a position inside the store (8 bytes where today's takes 12) — an
implementation option for P7, unobservable either way.

What is not measured: how many copies of a record that holds a link remain after P2-R1's
elision — P7 S1 counts them before the refusal is built.

## k2 in detail (owner: "I am normally not in the habit of refusing code that could be valid")

k2 is valid code.  `x = ns[0]; x.v = 10` makes a changed copy of node 0, and the programmer
means `x.next` to be "the node after node 0" — the same `ns[1]` the original links to.  That link
leaves `x`'s store, and it is safe exactly as long as `ns`'s store outlives `x`.  The boundary,
measured on both backends:

| Program | Shape | Today | Deciders emitted |
|---|---|---|---|
| k2 | copy and vector in one scope | 10 20 1 | 0 |
| k2b | the copy declared OUTSIDE the block that holds the vector | 10 2 | — |
| k2c | the copy stored into a box declared outside that block | 1 2 | — |
| k3 | the copy returned, outliving the vector | refused at compile time | — |

k2b and k2c run because a vector local's store belongs to the whole function (its backing is
minted at the function's head), so it outlives both holders.  The only shape that would dangle
is a copy that outlives the store its link points into — k3 — and that is already refused.

**A′ — a link outside the copy keeps naming its record, proved safe at compile time** (now
proposed, replacing A's refusal): a copy copies the value; a link whose target lies inside the
copied value follows the copy (k4: `2 20`); a link to a record outside it keeps naming that same
record (k2: `10 20 1`, as today).  The compiler proves the target's store outlives the holder —
the same static check that refuses k3 today — so nothing is decided at run time and nothing new
is refused.  This widens D5's wording: a link names a place in its own store, or in a store the
compiler proves outlives it.
