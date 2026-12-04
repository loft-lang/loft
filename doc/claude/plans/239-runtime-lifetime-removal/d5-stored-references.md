<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN239 D5 — who releases a record a `reference<T>` field names

**Approved by the owner (2026-12-04): the type is reduced to its safe limit, and widened by P7's
A′ the same day** — a `reference<T>` names a place in its own store, or in a store the compiler
proves outlives it; a write the compiler cannot prove is refused where it is written.  No valid
program is refused: the only refusal is a link that would outlive its target, refused today too
([p7-copies-of-linked-records.md](p7-copies-of-linked-records.md)).  The candidates below (C1–C5)
were the analysis before that rule.

Cause R6 ([inventory.md](inventory.md)), register row M2 group E.  `(H-RefHome)`: a record a
stored reference names lives as long as its holder's store — it is moved out to an enclosing
block, built in the holder's store, or copied there before its own home ends, each decided
per write site at compile time (`scopes::stored_reference_homes`).  `(H-RefSet)`: assigning to
the field re-points it.  So one field can name a record PLACED in its holder's store (the
holder must release it) at one site and a record LINKED from elsewhere (it must not) at
another.  A drop cascade is one function per type, so today it tests at run time whether the
record lies in the holder's own store: `if OpDistinctStore(self.r, self) skip else release`.

Population: 92 in-repo test and suite programs and 2 files in `lib/`; no published library and
no consumer declares a `reference<T>` field.

## The programs

Measured today on both backends ([probes/d5/](probes/d5/)); the candidates are hand-computed.

| Program | Shape | Today | C1 per-field verdict, mixed refused | C2 the type decides: `N?` owns, `reference<N>` only links | C4 never release through a reference | **C5 an owner slot beside the field** |
|---|---|---|---|---|---|---|
| r1 | a literal written into the field of a local holder | `d1` at the function's end (home moved out) | same | same | same | same |
| r2 | the field links a longer-lived local | `d2` with its owner | same | same | same | same |
| r3, r4 | a literal and a link in one program, or one field re-pointed from a literal to a link | both hooks once, each at its home's end | same (no site places) | same | same | same |
| r5 | two lists sharing a tail through `next` | 9 9 | same | same | same | same |
| r6 | a holder returned out of its function, its field written a literal (placed in the holder's store) | `d6` at the holder's end | same (every site places) | **refused**: no home outlives the holder but the holder; the message names `r: N?` | **`d6` never runs; the record's vector leaks** | `d6` at the holder's end |
| r7 | r6's holder beside one whose field links an outer record — the same field placed and linked | `d70` at its holder's end, `d7` with its owner | **refused** (mixed) | **refused**, as r6 | **`d70` never runs; leak** | `d70`, `d7`, as today |

## The candidates

- **C0, today** — the per-type cascade tests the record's store on every release of every
  holder type with a reference field.
- **C1, a verdict per field** — gather the write sites' verdicts per field: placed everywhere →
  release unconditionally; linked everywhere → never; mixed → refused.  Static, but refuses r7,
  which runs correctly today: against Goal F.
- **C2, the type decides** — `r: N?` (an out-of-line owned field, `(L-OutOfLine)`) owns its
  record; `reference<N>` never owns and only links.  A literal written into a reference field
  needs a home the compiler can name outside the holder, so r6 and r7 are refused and rewritten
  with `N?` — and r7's linking site then copies instead of linking.  Static, but a change of the
  language's meaning for a case that runs correctly.
- **C4, never release through a reference** (the plan's first draft of D5: "released with its
  holder's store") — wrong: the store's bytes go, but the placed record's hook never runs and
  what it owns leaks (r6, r7).
- **C5, an owner slot beside the field** (proposed) — each `reference<T>` field gets a hidden
  owner slot, `r__own`, the shape `@C180`'s captures already use.  A write site the compiler
  decides PLACES the record sets both the field and its owner slot; a site that LINKS sets only
  the field.  The cascade releases what the owner slot holds — the test of a value for null
  before its own release, nothing else.  A placing site that finds the slot already filled
  releases the record it displaces there, as any owning write does.  Re-pointing the field
  (`(H-RefSet)`) never touches the owner slot, so a placed record still lives as long as its
  holder.

**C5** keeps every measured answer, refuses nothing, and leaves no run-time decision: which
sites place is already decided at compile time, and the owner slot carries that decision to
the release.  Its cost is 12 bytes per `reference<T>` field in each holder, in a population
that today is only the repository's own tests.  P7 probes the case C5 must still settle before
it is built: a record placed in one holder's store that another holder's field links to, whose
home `(H-RefHome)` must keep alive past the placing holder.

## Where `reference<T>` is needed (owner's question)

Its unique use is a LINK: a stored pointer to a record some other owner keeps.  Nothing else in
the language expresses it — a `T?` child is owned and copies on write.

- **One record in two places** — a shared tail, a graph edge, a back-pointer, a cycle
  (`LOFT.md` § Recursive types: "for one node in two places, use a link").
- **Views of a collection's records** — `sorted(h)`, `unordered(h)`, the spatial, trie and index
  ranges answer `vector<reference<T>>`: the collection owns, the vector lists without copying.

What D5's run-time test serves is the other thing: a FRESH record written into a reference field,
which makes the reference its owner (`(H-RefHome)`'s place and copy-out verdicts).  That is a
`T?` field's job.  Measured over every program that declares a reference field (92: tests and
suite; a temporary verdict count in `stored_reference_homes`, since removed): **85 use
references only as links** (or have a literal's home moved out to an enclosing block, which is
static); **7 place or copy a record into a holder**, and all 7 are the guard cells of that
machinery itself (`H-RefHome`, 2612, 2621, two binding cells).  No library or consumer is among
them.

So C2 — `reference<T>` only links, `T?` owns — removes the run-time test, the place and
copy-out machinery and the `OpEvacuate` copy at a home's end, and changes 7 programs of the
repository's own, each rewritten with a `T?` field.  C5 keeps the owning-through-a-link use at
12 bytes per field.  The owner decides between them.

## The owner's rule: a link from a store to a place inside that same store

A `reference<T>` links a store to a place inside the SAME store — a record, a field, an element.
It is not a general variable concept that crosses stores.  Under that rule a link and its target
live and die with one store, so nothing decides a lifetime: `(H-RefHome)`'s moved-out homes,
placement, copy-out and `OpEvacuate`, its refusal list, and the cascade's run-time test all go;
the cascade never releases through a link.  Inside the store, ownership is the structure's: an
owned field (`T?`) or a collection owns a record, and links point between them.

**Measured** (every write of a stored reference in the 92 programs that declare one, a temporary
probe in `Stores::set_db_ref`, closure records left out, since removed):

| | programs |
|---|---|
| a link written across stores | 54 |
| links written only inside one store (records of one collection: a `Bag`, a `vector<Tree>`) | 4 |
| no stored-reference write reached | 34 |

Cross-store links are the common case today because every local record value mints a store of
its own: `a.next = b` between two locals always crosses.  Under the rule a linked structure keeps
its nodes in one store — the elements of a collection, linked by place (an arena), or owned
children — and a link between two stores is refused where it is written, with a message naming
those spellings.  The standard library's views — `sorted(h)`, `unordered(h)`, the spatial, trie
and index ranges, which answer a fresh `vector<reference<T>>` in a store of its own — cross the
boundary too: they become views or iterators over the collection, or their result lives in the
collection's store (to decide in P7).  Reach: the 54 programs and 15 calls of those views, all in
this repository; no library or consumer declares a reference field or calls a view.
