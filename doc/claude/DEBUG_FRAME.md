
// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

# Debugging Strategy: what a paused frame shows

What `loft debug`'s `:vars` lists for a paused frame, and how it renders each local
(`State::render_frame_local`).  Part of the debugging guide: [DEBUG.md](DEBUG.md) §
Interactive debugging.

---

## The two markers

A paused frame lists every local in **lexical scope** at that line.  A local in scope whose
value the frame does not hold is still listed, with the reason instead of a value:

| shown | means | what to do |
|---|---|---|
| `step = <unset>` | in scope, but its assignment has not run yet on this path | break one line later |
| `i = <reused by step>` | in scope, but its stack slot now belongs to `step` | break one line earlier |

The second is not a bug: the slot allocator is **scope-blind**, so two locals in
one scope share a slot whenever their live ranges do not overlap (in
`for i in 0..4 { step = i * 10; total = total + step; }`, `i` and `step` are the
same four bytes). Once `step` has been written, `i`'s value no longer exists
anywhere in the frame — so the debugger names that rather than printing the slot's
contents under `i`'s name. Reading such a local explains itself, and editing it is
refused. Compiler temps (`__work_N`, `i#index`) are hidden; `:vars all` shows them.

## How a value is rendered

A rendered value is a literal the debugger can read back: an expression evaluated at the
frame is seeded from these literals, so each must re-parse as the type it came from.

- **A local of a generic type** shows its instance beside a literal naming the template —
  `g: Grid<integer> = Grid{cells:[1,2],w:1}` — because `Grid<integer>{…}` is no expression
  the parser reads; the seed carries the same annotation.  A frame inside a generic function
  is named by the function (`peek`), not by its instance's key.
- **A `float` or `single` always has a decimal point** (`2.0`, `2.0f`): a bare `2` would
  re-parse as an `integer` when the frame is seeded.  A captured value is rendered the same
  way (`render_capture`).
- **A `null` is shown only where the view can prove one.**  A `τ?` local reads at its base
  type's offset and width (`@FR-L-Null`), and its absence is tested against the null
  sentinel of that type, read off the one table every reader uses
  ([DATABASE.md](DATABASE.md) § A scalar's null sentinel has one table).  A narrow local a `&` reaches
  holds the field encoding, so its absence is the kind's own code, not `i64::MIN`
  (`@FR-L-Narrow-Linked`).  A `boolean` shows `null` for its third state.  Every other kind
  is left to its own renderer — a heap handle's zero, a text's empty handle — which is a
  lower bound on purpose: printing a real value as `null` is the one wrong answer a debugger
  must not give.
- **A keyed collection** (`hash`, `sorted`, `index`, `spatial`, `trie`) shows `null` when it
  is absent (`DbRef::is_null`).  A populated one shows its type, spelled as the author wrote
  it (`<hash<P[a]>>`, not the schema key `hash<P,["a"]>`): its contents are not rendered,
  because its schema type is minted under two names by two paths and `Stores::name` resolves
  it from only one of them — an open design question.  An iterator or a function value also
  shows its type.
