<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 C11 — one text rendering, and a type's own wins everywhere

**Owner's ruling (2026-11-30):** "we clearly need one default definition but a programmer might
introduce their own on a class and when that happens that one should clearly win."

## The invariant

A value of type `T` becomes text in exactly one way: by `T`'s own `operator to_text` when it has
one, and by the default rendering `(F-Render)` when it has none — at EVERY depth.  The format
hole, `x as text`, a generic's `"{x}"` (a library's included), a vector's element, a struct's
field, a variant's field and a tuple member all ask the same question.  `Printable` is satisfied
by exactly the types that answer it.

## Measured (both backends, `probes/c11-one-rendering/`)

| Where an `M` with `operator to_text` becomes text | Today |
|---|---|
| `"{m}"`, `m as text`, a generic's `"{x}"`, a library generic, a tuple member `{t.0}` | the override (`M1`) |
| a vector element `"{v}"`, a struct field `"{w}"`, a variant's field, a vector in a library generic | the DEFAULT (`{a:1}`) |

| `p<T: Printable>(x)` with | Today |
|---|---|
| integer, vector, struct, vector of structs, enum | prints |
| a function value | passes the bound, then "Cannot format type fn(integer) -> integer" |
| a generator, a hash | refused, "missing to_text" — the formatter, not a `to_text`, decides |

Two definitions, then: the top level asks for the override, the nested walk
(`OpFormatDatabase`, a schema walk in each runtime) never does; and the bound and the
formatter disagree at a function value.

## Display and data — the owner's second ruling (2026-11-30)

"We have to be aware of the duality of our print statements.  It is to inform the user of data
(that clearly needs the nice to_text definition) but it can also be used as a serializer of our
data and there we cannot trust the per type to_text to read back again for de-serialization."
— so the override wins in DISPLAY (`"{x}"`, `x as text`, display specs) at every depth, and DATA
(`:j`) is the built-in rendering at every depth, never the override, the only form promised to
read back.  @C177, `formal/formatting.md` `(F-Mode)`.  Measured before: `{m:j}` wrote `M1` (the
display text), and only the built-in forms parse back.  No published library relied on `:j`
reaching its `to_text` (`time`'s `DateTime` handles named display specs only).

## Design

- **One renderer with a hook, not a second renderer.**  The schema walk stays the default
  rendering; where it reaches a field, an element or a variant's field whose type has its own
  `operator to_text`, it calls that with the EMPTY spec (the hole's spec shapes the rendering
  as a whole) and writes its text.  The
  interpreter calls it through `State::reenter_ret`; the C runtime through a per-type table
  the emitted program fills.  A compiler-derived rendering in loft was the alternative and is
  refused: it would be a second implementation of `(F-Render)` that has to match the runtime
  byte for byte.
- **The bound and the formatter are one predicate:** `Printable` holds where the type has an
  `operator to_text` or `(F-Render)` renders it.  A function value satisfies neither, so the
  bound refuses it; a generator and a hash are refused naming what cannot be rendered, not a
  missing `to_text`.
- **Rules:** `(F-Render)` gains the override at every depth; `(G-Sat-Print)` names the one
  predicate.

## Built (2026-11-30)

- **Interpreter**: the walk (`database/format.rs`) leaves a marker for each value of an
  overridden type in a DISPLAY render; `State::format_db` calls each override through
  `call_back` and fills the markers.  The table is `Data::render_overrides`, read once.
- **C**: `loft_show{tp}` of an overridden type calls the override when `!(fmt & 2)`; the
  override is reachable wherever a record is formatted (`opt::names::reachable_functions`), its
  prototype precedes the renders, and the native value-record rewrite leaves its parameter a
  reference, as it does a dispatch arm's (`opt::value_records`) — the one signature the render's
  call makes.  Checked under `--native`, `--tests --native` and `--ship`.
- **Parser**: `:j` / `:#j` / `:json` skip the override at the top level too
  (`Parser::spec_is_data`, `append_data`).
- **The bound**: a function value is refused naming why; a generator handle is `Printable`, as
  it renders its kind (loft#1585); a hash's refusal says it has no rendering.
- Suite: `formatting/F-Mode/`, `interfaces/G-Sat-Print/the-bound-admits-…`, each failing on
  5e6c8404b0; `F-FaultSafe`'s vector-with-null cell now expects the override (`[T1,null]`).
- A width on a type with an override (`{m:5}`): **not open — `(F-Spec)` answers it, and the
  build matches it** (re-measured 2026-12-09 on `main` at `3a1ff6f65`, both backends, cells
  `w1`–`w4`).  A `to_text(self)` owns no spec: a width, an alignment and a fill pad its text
  (`[M1   ]`, `[   M1]`, `[**M1***]`), a radix and a zero pad are refused naming the part.  A
  `to_text(self, spec)` owns the rest: the front pads what it returns and the rest reaches it
  (`{n:>14long}` is `to_text(n, "long")` right-aligned in 14; `{n:05}` hands it `"05"`);
  `j` is the data form, and a width pads that too.  The line that called it open (that it did
  not parse) no longer holds; `o10` already expected the padding.

Cells to write first: each row above at depth 0, 1 and 2 (a vector of structs holding an
`M`), a spec (`{v:j}`), an override answering a text with quotes or braces, a recursive type
whose override renders its children, an override in a library type used by a program, and the
three refusals.

## Consequence for PR #2720

`attic/scripts/a-narrower-pattern-is-the-more-specific-generic.loft`: `g([1, 2])` against
`g<T>(vector<T>)` and `g<T: Printable>(T)` is ambiguous under `(G-Select)` — `Printable` is not
every type, so neither admits strictly fewer types.  The refusal is right; the cell's `g` case
moves to the refusals, and the narrower-pattern ranking stays held by its `f` overloads.
