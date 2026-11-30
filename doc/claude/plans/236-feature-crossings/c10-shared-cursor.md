<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 C10 — the shared cursor

The paradigm, where loft stands on it (measured on both backends at `bb97bbe82d`), the
limitations to lift, and the recommendation.  Probes: [probes/c10-shared-cursor/](probes/c10-shared-cursor/),
each with the answer written first and, where it differs, the measured one.

## The paradigm

ONE cursor with a shared identity.  A loop walks it; any function handed it takes one part,
several parts, or descends into a part; afterwards every holder sees the same position.  It
is how a parser hands its token stream to a sub-parser, and it needs no table, no state
machine and no positions threaded by hand.

| Source | A consumer that takes parts |
|---|---|
| program arguments | `-abc` (a cluster of flags), `--file <name>` (one more), `--size 3 4` (two more), `-ofile` / `-o file` (the rest of the cluster, else the next), `--` (all the rest are positional) — `s1` |
| text | a scanner taking a run of digits, a quoted string with its escapes, a comment to the end of the line — `s6` |
| tokens | a recursive-descent parser handing the stream to the rule it chose; today positions are threaded by hand instead (`zttext::next_line(d, toks, from: integer, …)`, the self-hosted parser) |
| lines (a file, a process's output) | a header section, then records; a block taken until its end marker |
| records of a keyed collection, in key order | grouping consecutive keys; a merge walk over two sorted collections — `s8` |
| network streams | a request, then its WebSocket's frames; a frame announcing N payload frames |
| bytes | a length prefix, then that many bytes |
| ranges, generators | `s11`, `s7` |

## Where loft stands

| Works today | Probe |
|---|---|
| a coroutine is one stream under a bind: `g2 = g` and `g` step the same values (`1 2 3`) | `s10` |
| a cursor in a struct field, stepped by two functions in turn (`1 2 3`) | `s12` |
| a struct cursor handed to a function shares its position (field writes reach the caller), lookahead included (`-o=out pos=x`) | `s13` |
| the step form on a coroutine, `next(g)`, and the loop `x = next(g) ?? break` | `s3` |
| a program's free `fn next(a: integer)` beside the built-in — chosen by argument type | `s4` |
| any source through a hand-written generator: a generic one over a vector, text, a keyed collection, a range, records | `s6`–`s9`, `s11` |
| the argument parser above, end to end over a coroutine | `s1` |

The limitations:

- **L1 — `for` over a struct cursor walks a COPY, and answers wrong without a word.**  A handler
  given the cursor inside the loop steps the original, which the loop does not read: `--file
  in.txt rest` parses as `file=--file pos=in.txt pos=rest` (`s2`); after the loop the struct
  has not moved (`s5`).  It is the one outlier — a bound coroutine shares, a struct handed to
  a function shares, only `for`'s source is copied.  No formal rule states it: it is written in
  LOFT_CONTROL.md § custom iterators and @F32, justified by `(B-Copy)` ("as any bind of a
  struct copies").
- **L2 — a program's own cursor has no step form, and a generic has none at all.**  After C9
  `next(c)` is refused for a type with `operator next`, and the type must offer a method of
  its own (`receive`, `read_line`, `take`) — one operation, a spelling per type.  A consumer
  generic over its cursor (`fn take_n<T: Steps>(it: T, n: integer)`) cannot be written.
- **L3 — no lookahead on a coroutine.**  A take-while consumer must read the item that ends
  the run, and nothing gives it back: the digit scanner answers `a 123`, losing the `b`
  (`s6`).  A struct cursor can offer `peek` (`s13`), each written by hand.
- **L4 — every cursor starts with a hand-written generator.**  No source hands out a cursor:
  not a vector, a text (characters, lines, words), a keyed collection or a range;
  `File.lines()` reads the whole file into a vector, so a file's lines do not stream.
- **L5 — two kinds of cursor disagree about a copy.**  A cursor whose state is in its fields
  (`s2`) copies; one whose state is an OS handle — `process`'s `Lines`, `server`'s `Server`
  and `WebSocket`, whose `next` reads only `self.handle` — shares the stream through any copy.
  Read from the code, not measured.

## The recommendation

One invariant: **a cursor is a place, not a value.**  Stepping it — by `for`, by `next(x)`, by
any function holding it — advances that cursor, and every holder sees the same position.
Walking a copy stays possible, written out: `d = c; for x in d`.  Today sharing is the thing
that cannot be written for a struct, which is why the default should be the one that can't
be spelled otherwise.

**`next(x)` is justified only by this invariant (owner).**  On a coroutine it is coherent
already, because a coroutine is a place.  On a struct cursor that `for` copies it would make
the position depend on which spelling stepped it: one `next(c)` and then a `for` continue
from the step inside the loop and leave `c` where it was after it (`s5`: `4: 3 2 1`, then
`c.n=3`).  So the step form for a program's own cursor lands WITH lift 1, never before it,
and until then C9's refusal of `next(c)` stands.

The lifts, in order, each able to fail on its own:

1. **L1 and L2 together — L1 measured first.**  Count the `for` loops over a type with `operator next` in loft,
   the libraries and the consumer programs, and look for the program that falsifies the
   premise: one that reads its cursor after a `for` and expects it unmoved.  None → `for`
   steps the place, stated as a rule in `formal/iteration.md` (a contract change:
   `freeze:broken`).  Some → at least a warning where the body uses the cursor it walks, so
   `s2` is no longer silent — and then `next(x)` for a program's cursor is not added.
2. **L2, in the same change as 1 — `next(x)` is the form for everything `for` steps**: a coroutine (as today) and a
   type with `operator next`, and inside a generic through a bound that declares one
   (`interface Steps { operator next(self: Self) -> Self.Item? }`).  `x.next()` stays refused
   (@C176); `next` stays free for a program's functions of other argument types (`s4`).
3. **L4 — sources hand out cursors**, as `x as iterator<T>` (§ Loop attributes).  One
   conversion over every `for` source (vector, text, keyed collection, range) answering an
   `iterator<T>`; text cursors for characters, lines
   and words; `File.lines` streaming beside the vector it answers now.  The smallest first
   step is a stdlib generic over a vector — `s7` is its whole body.
4. **L3 — lookahead**, `peek(x)`: a one-item slot in the coroutine's frame, or a stdlib
   wrapper around any cursor (which needs 1 and 2).  Chosen after 1–2, by which reads `s6`
   best.
5. **L5** follows from 1: once every cursor is a place, the handle-backed and the
   field-backed agree.
6. **L6 — the loop attributes** (below): `#last` where the end is known (alone, now); `#last`
   on a cursor, with 4's peek slot; a position through an opt-in counted cursor, after 1.

## Loop attributes on a cursor — `#first`, `#count`, `#last`, a position

Measured (`s14`–`s18`, both backends):

- `#first` and `#count` work on a coroutine and on a struct cursor, and they are attributes of
  the LOOP: `#count` is the passes before this one (zero-based), `#first` the loop's first
  pass.  A cursor stepped before the loop makes its second item `#first` (`s17`), and an item a
  handler takes inside the loop is not counted (`s16`: `--f=a#0 b#1 c#2`).
- `#last` exists on no loop, a vector's included (`s18`).  The refusal used to offer it.

Two different questions hide in "the count", and the shared cursor needs both:

- **The loop pass** — `#count`, `#first`: what exists, free, right as it is.
- **The position in the stream** — the items taken from the cursor by anyone, a handler
  included: "argument 4: `--size` needs two numbers", a scanner's line and column.  It is
  right only if it lives IN the cursor, because every holder steps it.  **Opt-in (owner):** a
  counted cursor (a stdlib wrapper, `counted(c)`), one integer per cursor and one increment
  per step, paid only by the cursors that ask.  Read as `x#index`: `#index` already answers
  "where this item sits in its source" on a vector, and is refused on a cursor today because
  a cursor's items have no position; a counted cursor gives them one.  An uncounted cursor's
  refusal names the wrapper.

**`#last` — yes, everywhere, priced by its source:**

- **A vector, a range, a text, a keyed collection:** the end is known, so `#last` is free (a
  vector's is `#index == len(v) - 1`).  This part depends on nothing in C10 and can land on
  its own.
- **A cursor:** `#last` asks whether the cursor has a next item — a one-item lookahead.  In
  the shared paradigm the item looked at must stay IN the cursor (a peek slot, L3): a loop
  that kept it for itself would hide it from a handler, which would then take the item after
  it.  So `x#last` on a cursor is `peek(c) == null`, read when the body reads it — after a
  handler has taken its parts, so it answers for the stream as it is then.  **Opt-in by use:**
  a loop that never reads `#last` never peeks, and one that reads it peeks once per read.  The
  price, where read: the source runs one step early — a generator's side effects happen
  sooner, a network stream blocks for the next frame before the body can decide, an OS handle
  is read ahead.  That price is why it must not be paid by every loop over a cursor.

**`#last` on a normal loop is computed when it is read (owner)** — not kept up like `#count`,
so a loop that never reads it pays nothing:

| Loop | `x#last`, when read |
|---|---|
| a vector, a slice, a range | the position against the end: `#index == end - 1` |
| a keyed collection, a text's characters | the walk's own end, one comparison |
| a filtered loop, `for x in v if c` (it exists: `for x in [1, 2, 3, 4] if x > 1` prints `234`) | the last MATCHING element: `c` is evaluated ahead, on the rest, so its cost and any effect come early — the price that makes it read-only-when-asked |
| a cursor | `peek(c) == null`, with L3's slot (above) |

**The notation for a cursor over a vector — `v as iterator<T>`.**  A vector is walked by
`for`, but to step it, hand it to a parser or ask a stream position of it, a program needs a
cursor over it, and today writes a generator.  Recommended: the conversion, `as` — the
canonical conversion notation (C6) — to the cursor type: `it = args as iterator<text>`.  The
element type chooses the unit where a source has several: `t as iterator<character>`, a file's
lines as `f as iterator<text>` (streaming, where `File.lines()` reads the whole file),
`(0..n) as iterator<integer>`, `h as iterator<E>` for a keyed collection in key order.  A cursor
made from a source with a known end answers `#last` without a peek.  Measured: the spelling is
free (refused today, "Unknown cast from vector<text> to iterator<text>" — the message named
only `iterator` until this plan's fix), and the compiler already points there: assigning a
vector to an `iterator<text>` variable is refused with "…cast with 'as'".  The alternatives:
`v#cursor` (the `#` property notation, but a property is not a conversion, and text would
need one name per unit) and a stdlib function (`each(v)`: no notation, a name to learn).

The lifts this adds: **L6a** `#last` on the sources with a known end (alone, now); **L6b**
`#last` on a cursor, with L3's peek slot; **L6c** the counted cursor and its `#index`, after
L1.

## What it touches

- C9's `receive` (`server`) and `read_line` (`process`): under 2 they are domain names, no
  longer the only way to step; the `server` and `game_protocol` releases wait for this call
  (`time` 0.4.3 does not).
- @F32 and LOFT_CONTROL.md's copy paragraph change with 1; that paragraph still says
  "`c.next()` starts from there", which C9 retired.
- `formal/iteration.md` gains the rule either way: today the copy is behaviour no rule states.
