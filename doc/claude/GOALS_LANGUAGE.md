<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# GOALS — why a language, and the shape it keeps

This document answers *why loft is a language at all, and what shape that language keeps*:
why the store could not be bolted onto an existing language, why the syntax stays minimal,
and which three designs loft exists to make easy.  It is the full text behind
[GOALS.md § What loft is for](GOALS.md#what-loft-is-for); the purpose those serve is
[GOALS_PURPOSE.md](GOALS_PURPOSE.md).

---

## Why a language, not a store bolted onto an existing one

A key reason loft is a *language* and not an in-memory data store added to Rust
or C++: **live data-structure migration**. A programmer edits a game's structs
and enums *while the game runs*, and the existing data survives the edit — the
current game stays alive, and as much of its state as possible is preserved.

That capability cannot be added later; it demands that **the value, its in-memory
layout, its stored form, and its serialization are one representation.** A store
bolted onto an existing language cannot give it — for a structural reason, not an
effort one:

- In Rust / C++ / C# a value's layout is the **compiled native layout** — fixed
  offsets and raw pointers frozen into the binary at compile time. The type
  system has no runtime-mutable notion of "the schema"; serialization is a
  *second*, separate representation (serde / reflection) that mirrors the type by
  hand and drifts from it. To migrate live data when a struct changes you must
  serialize out, **recompile** (you cannot redefine a running program's struct),
  and read back — and the recompile *kills the running game*, the very thing you
  were protecting.
- In loft the **schema is data** (`Stores.types` / `Parts`, mutable at runtime),
  the value **is** a self-describing record against that schema (`DbRef`,
  position-independent, name-keyed), and serialization is just reading the
  record. Changing a struct is changing schema *data*; the existing records
  migrate by being re-read through the new schema — name-keyed and lenient,
  **while the game runs**, because no compiled-in layout fights it.

The four things a bolt-on keeps separate — language types, runtime values, heap
layout, wire form — are **one** representation here, and that unification has to
be the foundation; it cannot be added on top. It is the same principle loft2
turns on the compiler's own data (the IR *becoming* store-resident), and it is
what makes lavition's rapid prototyping rapid: iterate the data structures
without losing the test game's state.

**What survives an edit** (the observable form — a name-keyed round-trip through
loft's native serialization):

| edit | survives? |
|---|---|
| add / remove / reorder a field | ✅ — missing→default, unknown→ignored, name-keyed |
| add / remove / reorder an enum variant | ✅ — a removed variant → **null sentinel**, never a wrong variant |
| widen a field's numeric type | ✅ — coercion |
| **rename** a field | ✅ in **two upgrades**: the new name is added and filled from the old while both exist (`name: text = $.label`), the old one dropped in a later release; a one-step rename is refused, never lost ([DATABASE.md § the store upgrade](DATABASE.md#a-changed-definition-the-store-upgrade)) |
| scalar ↔ struct / incompatible type | ⚠️ — defaults |

The principle that governs every extension: **leniency is the feature, not a
hazard** — it is what lets the schema change while old data reads. The only thing
forbidden is silent *wrong* data (a fail-soft that fabricates a plausible value);
silent *graceful* data (a default or a null) is exactly the preservation we want.

The one real gap is **rename**, and the planned mechanism is a **migration
setter** for the old field: a setter named for the *old* field (declaring its old
type, so the parser knows how to read the serialized value) whose body routes the
value to the renamed field — and which also generalizes to retype, split, or
computed migration.  Its *absence* is the signal: an incoming field with no
matching field **and** no setter raises a **warning** ([Goal F](GOALS_SURFACE.md) — the
consequence of the programmer's own rename, free to ignore), so a forgotten rename is never a
*silent* data drop.  loft has no setter concept today, so this is a small new
language feature — its own plan when picked up, out of scope here.

## Minimum syntax, maximum value

loft is, at heart, a **thought experiment: how much value can a *limited* syntax
deliver?** The small surface is not a constraint the language fights — it is the
point. Capability is meant to be **derived from a compact, learnable core** (the
store, the type system, reachability) rather than **added as more syntax**, so the
language a maker must hold in their head stays small while what they can express
keeps growing. This serves the maker-side purpose directly: every keyword the maker
does *not* have to learn is ceremony that never reaches them.

The tell that it is working is when a capability **falls out of the architecture**
instead of needing its own grammar:

- **Three visibility tiers from one keyword.** `pub` plus reachability already
  yields *private* / *sealed* (a value-exposed non-`pub` type — read, but not
  nameable or constructable: the factory pattern) / *public*, with no `sealed`
  keyword to learn.
- **Every keyed collection is a type, not a new syntax.** `hash<T[k]>`,
  `sorted<T[k]>`, `index<T[k]>`, `spatial<T[x,y]>` are one shape over the one store,
  and a spatial range query *reuses range syntax* — `xs[(0,0)..(10,10)]` — rather
  than inventing a query language.
- **The whole fallible-value story is `?` and `??`.** No exceptions, no
  `try`/`catch`; a computation yields a value or `null`, and `??` supplies the
  default at the point of use.
- **A tool as involved as the compatibility check needs no new surface.** A
  library's public API is *already* fully described by `pub` + the type graph, so
  `loft api-surface` derives the whole thing (@PLN102 C1) without adding a keyword.

The design rule this implies: **a feature earns new syntax only when it genuinely
cannot fall out of the core** — prefer deriving it from what is already there (fold
it in — [COMPATIBILITY.md](COMPATIBILITY.md) § Folding), and reach for new grammar
last, not first. The honest cost is **implicitness**: economy can trade an explicit
declaration for emergent behaviour (the sealed tier is *implied* by a signature, not
stated), so the discipline is to keep each derivation **legible** — economy in
service of a maker who can still predict what the code does, never cleverness for its
own sake.

## The three designs loft exists to make easy

Most of what loft gains is flair, and it is needed too.  Three designs are the reason the
language exists — the owner's ideas of what should be easy to program, and rare in other
languages:

1. **The `for` loop as a select statement** — a loop that filters, binds and answers in one
   construct (`for x in v if c`, a comprehension), with the loop's own facts read where they are
   asked: `x#index`, `x#count`, `x#first`, `x#last`, `x#remove`
   ([LOFT_CONTROL.md](LOFT_CONTROL.md)).
2. **PEG in the matcher** — `match` patterns that read like grammar notation, never regex, and
   never the only way to read data (@C89, @PLN35).
3. **The flexible iterator** — a cursor is a place every holder shares: a `for` and `next(c)`
   step it, a function handed it takes its parts (`-abc`, `--file <name>`), `c#break` from that
   function ends the caller's loop, and the cursor's type says what it keeps
   (`iterator<T[#count, #break]>`) — `formal/iteration.md` `(I-Cursor)`, `(I-Break)`,
   `(I-Keep)`.

A change that makes one of these harder to write is weighed against that, whatever it adds.
