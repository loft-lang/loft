<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 C10 — the shared cursor

The paradigm, where loft stands on it (measured on both backends at `bb97bbe82d`), the
limitations to lift, and the recommendation.  The design that finishes it — every source a cursor, and what
a write on a running walk does — is [c10-full-iterator.md](c10-full-iterator.md).  Probes: [probes/c10-shared-cursor/](probes/c10-shared-cursor/),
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
3. **L4 — every iterable source hands out a cursor**, as `x as iterator<T>` (§ Every
   iterable source, text included).  One conversion over every `for` source answering an
   `iterator<T>`, lazy `filter` / `map` over a cursor; text cursors for characters, lines
   and words; `File.lines` streaming beside the vector it answers now.  The smallest first
   step is a stdlib generic over a vector — `s7` is its whole body.
4. **L3 — lookahead**, `peek(x)`: a one-item slot in the coroutine's frame, or a stdlib
   wrapper around any cursor (which needs 1 and 2).  Chosen after 1–2, by which reads `s6`
   best.
5. **L5** follows from 1: once every cursor is a place, the handle-backed and the
   field-backed agree.
6. **L6 — the loop attributes** (below): `#last` where the end is known (alone, now); `#last`
   on a cursor, with 4's peek slot; the cursor's own `#count` and `#last`, declared in its
   type (`iterator<T[#count, #last]>`), after 1.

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
  right only if it lives IN the cursor, because every holder steps it: an attribute of the
  CURSOR, `it#count`, not of a loop variable.  **Opt-in (owner), declared in the cursor's
  type** — § The cursor's own attributes.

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

## The cursor's own attributes — `iterator<T[#count, #last]>`

A cursor is handed from function to function, so what it keeps must be in its TYPE: a
callee that reports a position, or asks whether anything follows, has to know its cursor
can answer — and the cost has to show where the cursor is made.  The notation mirrors the
keyed collections, whose spec follows the element type in brackets (`index<P[k]>`,
`hash<T[field]>`): **the bracket after a cursor's element type lists the attributes it
keeps.**

```grammar
it = arguments() as iterator<text[#count, #last]>;   // made: keeps a count, can look ahead
fn take_size(it: iterator<text[#count]>) -> Size {   // needs only the count
  w = next(it) ?? panic("argument {it#count}: --size needs a width");
  …
}
for a in it {
  if a#last && a.starts_with("-") { … }              // the loop's `#last` is the cursor's
}
```

- **`it#count`** — the items taken from this cursor so far, by any holder.  One integer in the
  cursor, one increment per step.
- **`it#last`** — the cursor has no next item: a peek into L3's slot, or the end itself where
  the source knows it (a vector, a range, a keyed collection).  In a loop over the cursor,
  `x#last` is `it#last`, read when the body reads it.
- **Subsumption:** a cursor that keeps more passes where one that keeps less is asked for
  (`[#count, #last]` into `[#count]` into `iterator<text>`); never the other way, because a
  count cannot be made up afterwards.  The refusal names the declaration to add where the
  cursor is made.
- **The loop's own `x#count` and `x#first` stay what they are** — the loop's passes, free on
  every loop (`s16`); the two counts differ exactly when a handler takes parts.
- Measured: the spelling is free — `iterator<text[#count, #last]>` is a syntax error today
  (`s24`).

## A cursor over a keyed collection in a store

An `index<P[k]>` (or `sorted`, `hash`) held in a stored struct — a database's table, a
game's entities by name — is the source where a cursor matters most: a walk that a handler
continues, a page of results resumed later, two walks merged.  Measured (`s19`–`s25`):

- a loop over it answers `#count` and `#first`, and walks a key range (`db.idx["b".."d"]`);
  `#index` is refused (its value is an internal record number) — `s19`, `s20`;
- adding to it during a loop is refused at compile time, `#remove` works — `s21`, `s22`;
- a generator over it is a working cursor today — `s25`; `db.idx as iterator<P>` is free — `s23`.

What a cursor adds over the loop, and what it needs:

- **The notation**: `db.idx as iterator<P>`, and a range, `db.idx["b".."d"] as iterator<P>`;
  with its attributes, `as iterator<P[#count, #last]>`.  `#last` is free here: the B-tree
  knows whether a next key exists.
- **Its lifetime**: the cursor points into the store, so it is a VIEW of `db` (`(B-View)`): it
  carries a dependency on `db` as a projection does, and the store-lifetime rules and the
  store-records checker treat it so.  A cursor outliving its store is refused like any view.
- **Writes while it lives.**  The loop's refusal (`s21`) is syntactic and sees one body; a
  cursor is handed to functions, so no syntactic check can see every write.  Recommended:
  **a cursor over a keyed collection resumes by KEY** — it remembers the last key it gave, and
  its next step is the first key after it.  Keys inserted after that point are seen, removed
  ones are not, and nothing is ever invalid.  Fast in the common case: it keeps a hint of its
  B-tree position outside the store, checks it with one key compare before each step, and seeks
  by key only where the record or its key changed (@PLN241 finishing.md § F7, measured).
  The alternative, a cursor that halts on its next step once the collection changed (Java's
  concurrent-modification error), turns a write a handler made into a crash far from it.
- **`it#remove`** — removes the item last taken, as `x#remove` does in a loop: a later step.

The lifts this adds: **L6a** `#last` on the sources with a known end (alone, now); **L6b**
`#last` on a cursor, with L3's peek slot; **L6c** the cursor attributes in the type,
`iterator<T[#count, #last]>`, after L1; **L6d** cursors over keyed collections in a store:
the conversion, the view's dependency, resume-by-key.

## Every iterable source, text included (owner)

The cursor is not a vector feature: **every structure `for` can walk converts to a cursor**,
`x as iterator<T>` (with its kept attributes, `iterator<T[#count, #last]>`), and the cursor
steps the same items in the same order as the loop.  Measured over each source today
(`s26`–`s39`, both backends: what a loop yields, its `#count`, and `#index` where it has one):

| Source | Its items, in this order | Position (`it#count`; `#index` where it has one) | `it#last` | Gap |
|---|---|---|---|---|
| `vector<T>`, a slice `v[a..b]` | the elements | `#index` is the position in `v`, a slice's included (`8:0:1 9:1:2`) | free: the end | none |
| a range `a..b`, `a..=b` | the integers | `#count` | free | none |
| an open range `a..` | the integers, endless | `#count` | always false | a cursor over it never ends: `next` never answers null |
| `text` | characters (codepoints) | `#count` counts characters, `#index` is the BYTE offset (`a:0:0 é:1:1 €:2:3 b:3:6`) | free: the byte end | a text cursor must answer both — the characters taken, and the byte position a scanner slices with (`t[start..it#index]`); a cursor over other units (lines, words, `split` pieces) streams where `split` and `File.lines()` build a whole vector today |
| `hash`, `sorted`, `index`, `trie` | records in key order (@C151) | `#count`; `#index` refused (a record number) | free: the tree's end | resume-by-key under writes (§ A cursor over a keyed collection); a key range `idx[a..b]` |
| `spatial` | records in Morton order | `#count` | free | the same as the keyed collections |
| a filtered loop `for x in v if c` | the elements that match | `#count` counts matches, `#index` their position in `v` (`2:0:1 3:1:2 4:2:3`) | a scan ahead (the `#last` table) | a filter has no cursor form: lazy adapters over a cursor — `filter`, `map` — answering a cursor, where `map` / `filter` build a vector today |
| a generator `iterator<T>` | what it yields | `#count` | a peek (L3) | already a cursor |
| a type with `operator next` | what `next` answers | `#count` | a peek (L3) | L1: `for` copies it |
| a file's lines, a process's lines | lines | `#count` (a line number) | a peek | `File.lines()` reads the whole file; `process`'s `Lines` streams |
| a nullable source `vector<T>?` | — | — | — | refused, as the loop is (no implicit unwrap); discharge first |
| `for f in x#fields` | the fields, unrolled at compile time | `#count`, `#first` | — | NOT a cursor source: each field is a block of its own type, nothing steps at run time |

Text decides two things for every source: **the unit is chosen by the element type** where a
source has more than one (`t as iterator<character>`; the lines of a file as
`f as iterator<text>`), and **the position a cursor keeps is the one its source can be
indexed with** — a vector's position, a text's byte offset — besides `it#count`, which counts
items for every source.

Found and fixed while measuring this: `f#count` / `f#first` in a `for f in x#fields` walk was an
internal compiler error on both backends ("Incorrect var f#count[65535]"), and inside an outer
loop it registered as THAT loop's counter.  The walk now numbers the fields it walks; no
formal rule stated `#count` / `#first`, so `(I-Count)` does
(`loft-suite/rules/iteration/I-Count/a-fields-walk-numbers-the-fields-it-walks.loft`).

## L1 measured — who relies on `for` walking a copy (2026-11-30)

`probes/c10-shared-cursor/l1_forcopy_scan.py` lists every `for x in v` over a variable of a type
with `operator next`, and every read of `v` after the loop in the same function, across loft's
tests, stdlib, self-hosted compiler and libraries, the suite with its attic, every `loft-libs-*`
repository and every consumer project.  27 such types; 46 loops; the reads after the loop:

- **three, and each exists to state the copy rule**: @F32's catalogue example ("c.n is still
  3"), the attic's `a-programs-own-iterator-works-like-a-built-in-one.loft`
  (`test_the_loop_walks_a_copy`), and LOFT_CONTROL.md's paragraph;
- every other hit a loop over a VECTOR whose name is also some cursor type's (the scan matches
  names, not types — read by hand, none is a cursor).

No consumer project defines an `operator next`; the handle-backed cursors (`server`, `process`)
share their stream through any copy already.  **The premise holds: `for` stepping the place
breaks no program, only the three statements of the rule it replaces.**

What the rule must say at its edges (the cells to write before building it):

- a `for` over a TEMPORARY cursor (`for x in Cd { n: 3 }`) steps a value nothing else holds —
  the same either way;
- a cursor in a field or an element (`for x in s.cur`, `v[0]`) is a place: the loop steps it
  there, as a handler holding `s` sees;
- a `const` cursor cannot be stepped in place: refused, naming the copy to write
  (`d = c; for x in d`) — never a silent copy;
- a cursor read after the loop (`s5`) is where the loop left it: past its last item, or where a
  `break` stopped it.

## Built — lifts 1 and 2 (2026-11-30)

`for x in c` over a cursor VARIABLE steps that variable (`Parser` bound it to a fresh
`__iter_obj`, a whole-value bind, which copies — a field or an element, being views, were
already stepped in place); `next(c)` and `c.next()` step a type with `operator next`, a bound's
stub in a generic, and a generator (`g.next()` reached "Unknown field" before); a value-`const`
cursor is refused naming the copy; `next` on no cursor says what it steps.  Rule `(I-Cursor)`,
`(Op-Name)` and @C176 amended.  Suite: `iteration/I-Cursor/` (2), the attic's copy test flipped.
`server`'s `receive` and `process`'s `read_line` stay, as domain names.

## L7 — `c#break`: a function ends the loop that walks its cursor (owner, 2026-11-30)

A function handed a loop's cursor may end that LOOP, not only its stream.  `x#break` names a loop
by its element variable, which a called function does not have; `c#break` names it by the
cursor, which both hold.  Decided (owner):

- **In the caller**, `c#break` is `x#break`: leave the loop that walks `c`.  **In a function
  handed `c`**, `c#break` returns from that function at once and marks `c`; right after the
  call returns, the loop walking `c` exits — the rest of its body is skipped, and the call's
  value is never read, so any function may break, not only a `void` one.  With no loop walking
  `c`, the mark ends the stream: the next `next(c)` answers null.
- **The loop checks after EVERY call in its body** — one compare against the request, paid
  only by loops over a cursor that keeps `#break`.
- **`#break` is a kept attribute of the cursor's type, optional like `#count` and `#last`:**
  `iterator<T[#count, #break]>`.  A cursor that does not keep it cannot be broken; passing one
  to a function that breaks it is refused at the call, naming the declaration to add where the
  cursor is made.
- **A cursor stored in a field** walks and steps as any cursor does, but `#break` is not allowed
  on it (`h.cur#break` refused): a stored cursor is not this lift's concern.

**Declared or inferred on a function — decided (owner): inferred inside a package, written on
`pub` functions.**  Whether a function breaks a cursor parameter is in its body (`c#break`, or a
call passing `c` on to a function that does) and is computed once per function and parameter,
carried through calls; the requirement surfaces at the call.  Two places cannot be inferred and
are written: a function VALUE or a call through an interface bound (the body is unknown where
it is called), and a `pub` function — otherwise a library function that starts breaking its
cursor silently changes what every caller must declare.

The cells to write first: `c#break` in the caller (as `x#break`), in a direct callee, two calls
deep, inside the callee's own loop over `c` (whose loop it leaves — the nearest), with no loop
walking `c` (the stream ends), on a field (refused), on a cursor without `#break` (refused at
the call), through a function value (needs the declared type), and a `break` request racing a
`return` value the caller would have used.

**Built** — `(I-Break)`, both backends, 31 probe cells (`probes/c10-shared-cursor/break/`) and
two suite cells (`iteration/I-Break/`), each failing on 5e6c8404b0:

- In the loop walking `c`, `c#break` is that loop's `break`.  A function that breaks a
  parameter `c` takes a hidden `__brk_c: &boolean`; its `c#break` sets it and returns (a value
  owed is the type's null).  A call handing it a cursor some loop walks passes a fresh flag and
  leaves that loop when it comes back set; the call's value is then never read.
- Inferred between the passes: a function handing its parameter `c` to one that breaks it,
  outside its own loop over `c`, breaks it too (any depth, either declaration order, recursion).
  Inside its own loop over `c` the break ends that loop.
- The check sits after the calls that can break, not after every call: only a call handed the
  cursor can break it, since a stored cursor cannot be broken.  Same answers, no cost elsewhere.
- Refused, each with its cure: a call that can break a cursor no loop around it walks (the
  plan's "the stream ends" was not built — a break nobody receives is a mistake, not a stop); a
  cursor kept in a field or element; a `pub` function that breaks, directly or by hand-on; a
  lambda; a breaking function taken as a value (a `CallRef` carries no flag).
- Waits for L6's notation: `#break` as a kept attribute of the cursor's type, and the written
  form a `pub` function, a lambda and a function value need.  Until then every cursor may be
  broken inside its package.

## L6 — the attributes in the type: the design being built (2026-11-30)

The owner's go: "continue with L6, the attributes and `#break` in the type".  Defaults taken,
each a line the owner can redirect:

1. **The attributes are part of the cursor's TYPE**: `iterator<T[#count, #last, #break]>`, a
   third field of `Type::Iterator`.  They are a compile-time fact — every run-time behaviour
   they select is an op the parser emits — so the IR image does not carry them.
2. **`#count` and `#last` are kept by the cursor**: a holder reads them only through a type that
   keeps them.  More passes where less is asked (`[#count, #last]` into `[#count]` into none),
   never the reverse: the refusal names the declaration to add where the cursor is made.
3. **A generator keeps its count in its frame**, always: one increment per step beside a resume
   that copies the frame, so the price is nothing next to the step.  `it#count` is the items
   taken from it by any holder since it was made.  Where a generator is made — its function's
   return type, a binding's declared type, `gen() as iterator<T[#count]>` — the type may say
   it keeps the count.
4. **`#break` is the PARAMETER's declaration**, not something a cursor keeps: `p:
   iterator<T[#break]>` says the function may end the loop walking `p`.  It gives the function
   its hidden flag from the signature, so a `pub` function, a lambda and a function value can
   break once they write it.  Inside a package it stays inferred.  A caller's cursor need not
   say `#break`: the loop around the call is what receives it, and nothing is kept.  So
   `#break` takes no part in rule 2.
5. **A struct cursor** (a type with `operator next`) has no place for a count or a written
   `#break`: it reaches them through L4's `c as iterator<T[…]>`.  Until then a `pub` function
   that breaks one stays refused.
6. **`x#last` on a loop with a known end** (L6a) — a vector, a slice, a range, a text, a keyed
   collection — is computed when read.  On a cursor it is `it#last`, a peek (L3).

Cells to write first (answers before the build): the notation in a binding, a parameter, a
return type, a function type and `as`; rendering in a message; each subsumption direction,
`#break` ignored by it; `it#count` read inside and after the loop, with a handler taking parts,
across a call, and refused without the attribute; `g#count` on a plain generator outside a
loop (today an internal compiler error); `#break` written on a `pub` function, a lambda and a
function value; `x#last` on each known-end source, in an empty loop, after a `break`.

**Built** — `(I-Keep)`, `(I-Break)` amended; both backends; probes `probes/c10-shared-cursor/l6/`
(27 cells, the hosted path included); suite `iteration/I-Keep/` (2), `iteration/I-Break/` (3),
each failing on 5e6c8404b0:

- The notation in a binding, a parameter, a return type, a function type and `as`, rendered in
  every message.  An unknown attribute is refused naming the three.
- `#break` written on a parameter: the flag comes from the signature, so a `pub` function, one
  handing it on, a lambda, a named function as a value and a function-typed parameter break; a
  function type agrees on `#break` exactly.  The C backend hands the flag through the function
  value's dispatcher.
- `it#count` on a generator: `OpCursorKeepCount` where it is made (the return type, a declared
  binding, `as`, a fresh argument), `OpCursorCount` to read.  The interpreter keeps the count in
  a table by handle with its holds (the frame is freed when the generator runs dry); the C
  runtime in the generator's slot, which lives until its last holder.  The hosted path (a
  library's compiled generator stepped by the interpreter) counts on the interpreter's side.
- Found and fixed: `g#count` on a generator outside a loop was an internal compiler error.
- Differs from the design text: `#last` in a cursor's TYPE is refused until a cursor can look
  ahead (L3) — a generator cannot tell whether another item follows without taking it.
- L6a built — `(I-Last)`: `x#last` is the loop's end test with its position stepped once more,
  read where it is asked, so a loop that never asks pays nothing.  A vector (a field's, a slice,
  reversed, of records), a literal, a range (`..`, `..=`, reversed) and a text (the next
  character's byte offset at its size).  Probes `probes/c10-shared-cursor/l6a/` (23 cells);
  suite `iteration/I-Last/` (2), each failing on 5e6c8404b0.  Refused, saying why: a filtered
  loop, a keyed collection (its walk takes the next element to find its end) and a cursor.
- L4 built — `x as iterator<T>` over a vector (a literal, a slice, records), a text (characters)
  and a type with `operator next` (stepped in place), each the stdlib generator that is that
  `for` (`default/05_coroutine.loft`), so the cursor steps the same items in the same order by
  construction; `#count` and `#break` come with the generator.  `Steps` (`type Item; operator
  next`) is the bound for a generic over a cursor.  Found and fixed on the way: a `for` over a
  bound cursor could not end (its null test needed a concrete type — now decided per instance,
  `NULL_PENDING`); a vector literal before `as` built into the assignment's variable (the
  loft#501 receiver rename now covers `as`).  A function declared `-> iterator<T>` is a
  generator, so it hands a cursor on with `yield from c`.  Refused: a keyed collection, a
  range (not a value outside `for`).  Probes `probes/c10-shared-cursor/l4/`; suite
  `iteration/I-Cursor/every-source-…` (2), failing on 5e6c8404b0.
- `#last` and cursors on a keyed collection: built in L6d (below).

## L3 — `peek(c)` and a cursor's `#last`: the design (2026-12-01)

**Invariant: a peeked item stays IN the cursor.**  Every holder shares one cursor, so the item
`peek(c)` looks at is the one the next step gives — whoever steps — and it is given once.
`peek` looks; the step takes.

- **A one-item stash per generator**, beside its frame on each runtime.  `peek(c)`: the stashed
  item if there is one; else step the generator once and stash what it gave — the end too, as a
  stashed end.  Every step (a `for`, `next`, any holder): a stashed item is taken without
  resuming the generator, and the stash empties.
- **`c#last`** is `peek(c) == null`, read where it is asked; in a loop over `c`, `x#last` is
  `c#last`.  The type may keep `#last` only where the cursor is made (`(I-Keep)`), as `#count`.
- **`#count` counts the take**, not the look.
- **Ownership:** the item `peek` answers is a VIEW of the stashed one — its holder releases
  nothing; the step that takes it hands it over as any step does.

Failure paths the cells hold:
1. an item freed twice — once as peek's answer, once taken (text on the C backend, a record a
   generator built);
2. a view gone stale — no resume may run between the look and the take (each runtime keeps a
   yielded text alive until the next resume, so the stash holds back exactly that resume);
3. a cursor released with an item stashed — the stash's item is released with it;
4. the end stashed — `peek` answers null, the next step answers null and the cursor is
   exhausted;
5. a hosted generator (a compiled library's, stepped by the interpreter) — the stash lives in
   the interpreter's table keyed by handle, as the count does;
6. `#count` and `#break` through a peek.

**Built** — `(I-Peek)`; `(I-Keep)` and `(I-Last)` amended; both backends, the hosted path
included; probes `probes/c10-shared-cursor/l3/`; suite `iteration/I-Peek/` (2), each failing on
5e6c8404b0.  `OpCursorPeek` steps as `OpCoroutineNext` does and keeps what the step gave: the
interpreter's stash is a table by handle (an interpreted frame fills it at its `yield`, a hosted
step at once), the C runtime's three fields in the generator slot.  Every step takes a stashed
item first.  `#last` is no longer refused in a cursor type; it keeps no state, so it takes no
part in the order (only `#count` does).

Found and fixed on the way:
- an untaken stashed record leaked when its cursor was released — the stash owns what the take
  would have (`(G-Own)`), and both runtimes now release it (failure path 3, caught by the leak
  gate);
- the look's temporary was named by a counter, and pass 1 makes none where it cannot see the
  cursor's type: one name got two types (`an integer expected, a View found` on the C backend)
  — it is named by its cursor now.

## L6d — a walk over a keyed collection resumes by key: the design (2026-12-01, owner: "go with resume-by-key in the walk's step")

**Invariant `(I-Resume)`: a walk over a `sorted` or an `index` resumes by KEY.**  The step after
the walk gave key `k` gives the least key above `k` (below it, walking `rev`) the collection
holds at that step, and the walk ends at the first key past its range's end.  A loop and a
cursor are the same walk, so this holds for `for x in c`, `for x in c[a..b]`, a partial-key
match, and the cursor `c as iterator<T>` (a generator that is that `for`).  Writes between two
steps — in the body, through a call, or by another holder of the cursor — are then defined:
keys inserted past the walk's place are seen, keys removed are not, nothing is visited twice,
and nothing is invalid.

A `hash`, a `spatial` and a `trie` keep the walk `(I-For)` gives them: an ordered snapshot of
their records, in which a record removed before the walk reaches it is not visited and one added
is not seen — they have no order structure to resume in.  (To check: a removed record's slot
taken by a later insert.)

### Measured before (main @ 0526fcd0e2, both backends answer alike)

| Walk, and the write between two steps | Gives | Due |
|---|---|---|
| `index`: the body removes the current record by key (`c[p.k] = null`) | `b` | `b d f h` |
| `sorted`: the body removes the current record | `b f h` | `b d f h` |
| `sorted`: the body removes an earlier record | `b d h` | `b d f h` |
| `sorted`: a call inserts 40 keys between `b` and `d` | `b c00 c01` | all 43 |
| `sorted`: a call inserts `a` (before the walk's place) | `b b d` | `b d f` |
| a generator over an `index`, its current record removed between `next`s | `b` | `b d f` |
| `index`, a call inserts 40 keys | all 43 | all 43 (the record walk, @C147) |
| `hash`: a call inserts | `b d f` | (snapshot) `b d f` |

The `index` walk already holds a RECORD and finds its slot again by the record's own key
(@C147, `btree::step_record`); it breaks only when that record is gone — its key is then read
from a freed record.  The `sorted` (and the `Ordered`, on=3) walk holds a POSITION, which every
insert or removal before it moves; and a bounded walk of either ends at a position or record
computed when it began.

### The construction

- **The walk keeps the last key it gave**, in locals the compiler adds beside its state, one per
  key field of the collection (`{x}#at0…`), assigned from the element after each step that gives
  one.  A bounded walk keeps its END bound the same way (`{x}#end0…`, the `till` bound walking
  forward, the `from` bound walking `rev`), evaluated once, before the first step.
- **`OpStepKey`** replaces `OpStep` for the three ordered kinds (on = 1 index, 2 sorted, 3
  ordered).  Its operands mirror `OpIterate`'s: `(state, data, on, arg, keys, n_at, at…, n_end,
  end…)`.  The FIRST step is today's (the walk's state says no item was given yet); it marks the
  state given.  Every later step:
  - **fast**: the place the walk stands on still holds the kept key → step from it (`sorted`: the
    element at the position compares equal; `index`: the hinted slot holds the record and the
    record's key compares equal — every read in a live node of the current tree);
  - **otherwise seek**: the first key strictly above the kept one (`vector::sorted_find(.., false,
    ..)`, `btree::find(.., false, ..)`), or the last strictly below walking `rev`;
  - **end**: the found key compared with the end bound — past it (or the tree's / vector's end)
    ends the walk.  A partial bound compares its prefix, as the range does.
- **`#remove`** stays `OpRemove`; on a resumed walk it only removes — the next step resumes by
  the kept key, which is right whatever the removal moved.
- **The cursor** `c as iterator<T>`: the generator `fn(c: <its type>) -> iterator<T> { for e in c
  { yield e; } }`, so it is that walk, with its `#count`, `#break`, `peek`.  Its lifetime: it
  holds `c` as a view of `c`'s store (`(B-View)`).
- **`x#last` on a keyed loop**: a step from here gives nothing — the same seek, without moving.

### Failure paths the cells hold

1. the record the walk stands on removed (in the body, through a call, through the cursor's other
   holder) → the next key, not the end;
2. an earlier record removed / a key inserted before the walk's place → no item skipped or repeated;
3. keys inserted past the place → seen, in order; many (a B+tree split, a sorted vector grown);
4. a bounded walk whose end record is removed, or a key inserted inside / past the end;
5. `rev`, a descending key, a text / float / tuple / narrow-integer key, a partial-key match;
6. `#remove` on a resumed walk, and a removal by key of the current record in the same pass;
7. the cursor: a holder writes between `next`s; the collection's holder released while the
   cursor lives (refused or kept alive, never a read of a freed store);
8. a nested walk over the same collection; `par` and a comprehension over a keyed collection;
9. cost: the kept key's copy and one compare per step — measured on the bench rows that walk a
   `sorted` / `index` before the walk is chosen for every loop.

Probes: `probes/c10-shared-cursor/l6d/` — `m_<kind>_<write>.loft`, a generator over the
collection written between two `next`s; `g5.loft`, a generator lambda over a `sorted`.

**Built (2026-12-01)** — `(I-Resume)`, `(I-Last)` amended; both backends, the self-hosted runner.
- `OpStepKey` (`state, data, on, arg, keys, n_at, at…, n_end, end…`) replaces `OpStep` for an
  index, a sorted and an ordered (a sorted over a linked type): the first step is `OpStep`'s and
  marks the state GIVEN; later steps stand on their place while it holds the kept key, else seek
  (`btree::step_by_key`, `sorted_find` / `ordered_find`; C `loft_bt_step_by_key`,
  `loft_seq_search`).  The kept key lives in locals named by the walk's source place
  (`x#at0@line:pos`), read off the loop variable after its null test; a range's end bound in
  `…#end0@…`, evaluated once.
- Every walk consumer resumes: `for`, a key range and a partial-key match (`resume_range`), a
  comprehension, `map`, `filter`, `reduce`, a format string's `for`, the predicate scaffold.
- A body and filter that cannot write a keyed collection — no call of a non-operator, no function
  value, no `yield`, only operators `reads_or_computes` lists — keep the positional `OpStep`.
  Measured why: resuming every walk cost a bare sorted walk +41% on the interpreter and 3.7x
  natively (a text key copies per step).
- `x#last` over a sorted or an index: `OpWalkLast`, the step's seek without moving the walk.
- Suite: `iteration/I-Resume/` (2), `iteration/I-Last/a-walk-over-a-sorted-or-an-index-knows-its-last`,
  each failing on 5e6c8404b0.  Found and fixed on the way: two loops of one name over keys of
  different types shared one kept-key local (the C backend refused `store_image_sound`'s reader).
- The conversion `c as iterator<T>` of a keyed collection: a generator lambda, `fn(c: <its
  type>) -> iterator<T> { for e in c { yield e; } }`, parsed from that source by a lexer of its
  own at the cast, its types handed to the type parser by name (`__cursor_source`,
  `__cursor_item`), and called with `c` (`Parser::keyed_cursor_cast`).  Made on the first pass at
  the same place as on the second, so a source the first pass cannot type yet (a struct declared
  below, `@FR-F-Order`) takes the lambda too, and the second pass uses it only for a keyed
  source.  A holder rebinding the collection's owner while the cursor lives leaves the cursor on
  the collection it was made over.  Suite: `I-Cursor/a-keyed-collection-is-a-cursor-that-resumes-
  by-key` (fails on 5e6c8404b0); the refusal cell now refuses a keyed cursor of another item.
- An append written in the body to the walked sorted or index compiles (owner: lift it);
  `check_iter_safety` keeps the refusal for a vector, a hash, a spatial and a trie.  Suite:
  `I-Resume/the-body-may-append-to-the-sorted-or-index-it-walks` (refused on b2518b0254).
- **Open — the loop variable of a keyed walk is never materialised** (`(B-View)`,
  `(H-Materialise)`; on main, both backends, no diagnostic).  A `sorted` walk's variable names
  a POSITION: after a removal or insert before it (`s[2] = null`, `s += [..]`, or a call doing
  either) it reads, and WRITES, another record (`p.v = "W"` lands in the inserted record).  An
  `index` or `hash` walk's variable reads null once its record is removed or replaced by key.
  Due: the value at the bind, writes after the disturbance reaching the copy only, the author
  told.  `for p0 in s { p = p0; … }` already answers so (a copy each round).  Why the view walk
  misses it: the variable is bound from the step block, which `view_place_in` does not read as
  a projection; and the copy must land AFTER the walk's null test, which the bind-site copy
  does not.  Matrix: kind × disturbance (remove/insert before, remove/replace current) × route
  (inline, call) × use after (read, write, none) × consumer (for, comprehension, lambda body).

## What it touches

- C9's `receive` (`server`) and `read_line` (`process`): under 2 they are domain names, no
  longer the only way to step; the `server` and `game_protocol` releases wait for this call
  (`time` 0.4.3 does not).
- @F32 and LOFT_CONTROL.md's copy paragraph change with 1; that paragraph still says
  "`c.next()` starts from there", which C9 retired.
- `formal/iteration.md` gains the rule either way: today the copy is behaviour no rule states.
