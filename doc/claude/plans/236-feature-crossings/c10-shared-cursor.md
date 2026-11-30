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
3. **L4 — sources hand out cursors.**  One built-in over every `for` source (vector, text,
   keyed collection, range) answering an `iterator<T>`; text cursors for characters, lines
   and words; `File.lines` streaming beside the vector it answers now.  The smallest first
   step is a stdlib generic over a vector — `s7` is its whole body.
4. **L3 — lookahead**, `peek(x)`: a one-item slot in the coroutine's frame, or a stdlib
   wrapper around any cursor (which needs 1 and 2).  Chosen after 1–2, by which reads `s6`
   best.
5. **L5** follows from 1: once every cursor is a place, the handle-backed and the
   field-backed agree.

## What it touches

- C9's `receive` (`server`) and `read_line` (`process`): under 2 they are domain names, no
  longer the only way to step; the `server` and `game_protocol` releases wait for this call
  (`time` 0.4.3 does not).
- @F32 and LOFT_CONTROL.md's copy paragraph change with 1; that paragraph still says
  "`c.next()` starts from there", which C9 retired.
- `formal/iteration.md` gains the rule either way: today the copy is behaviour no rule states.
