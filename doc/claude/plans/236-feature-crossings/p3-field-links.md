<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 P3 — field links against their neighbours: the probe batch

A VALIDATION run, by a stream that changes nothing in loft: probes only, each with its answer
worked out from the formal rules before it ran.  The defects below wait for the builder
stream; nothing here is fixed and nothing is filed.

- **Measured on** `tuxedo-loft2` at `a441a9105` and on `main` at `0526fcd0e`, both built
  from source (2026-12-03).  The two answer every cell and probe alike except where a row
  says otherwise (one probe, one checker verdict).
- **Configurations**: the interpreter with `LOFT_STRICT_STORES=1 LOFT_POISON=1`, `--native`,
  `--native --ship`, and the store records (`LOFT_OWN_ORACLE=check-records`) for every hand
  probe; `#width 32` for the 33 idiom probes; `--html` in headless Chromium for eight; a
  library in both import forms.
- **Probes**: [probes/p3-field-links/](probes/p3-field-links/) — 278 programs in ten series
  and a library,
  run by `LOFT=<binary> probes/p3-field-links/run_probes.sh probes/p3-field-links/<series>`,
  and the generated link matrix, `link_matrix.py`, 600 cells.  A probe whose expectation
  is a refusal or a warning reads `ok` when that diagnostic is given.

The family, as the docs state it (F21 § Links into a tree, LOFT_DECLARATIONS.md
§ References, `00-vs-rust.html` § 15): a `&Tree?` parameter takes a FIELD and writes that
field (`take_min(t.right)`); `slot = &slot.left` steps down; `slot = slot.right` writes the
field the link stands on; a field link bound to a local (`n = &t.left`) is handed on the
same way.  The rules: `(B-OutOfLine)`'s link clauses, `(B-Ref-Repoint)`, `(B-Ref-Reshape)`,
`(B-Ref-Uniform)`, `(F-ParamRef)`.

## The reading, before the tables

**The family holds wherever the cursor stands on a CHILD field, and breaks at every ROOT.**
A child field (a `Tree?` inside a `Tree`, stored out of line) is a place with an address,
and a link to it is a link: 200 of 200 matrix cells, every idiom, every configuration.  A
root — a variable, a holder's field (`bag.root`, `list.head`), a keyed element's field —
is where every real walk STARTS, and each root has at least one broken channel: 171 of the
400 root cells.  The cause is not one defect.  A cursor has one meaning in the rules and
three implementations, chosen by the layout of the place it starts at, and
`(B-OutOfLine)`'s sentence *"the layout is not observable"* is false in five ways measured
below ([§ Design notes](#design-notes)).

## What was crossed and held

| Probes | Neighbour or idiom | Result |
|---|---|---|
| `a01` | `take_min`, verbatim from `00-vs-rust.html` § 15 | holds ×3, records clean |
| `a02`, `a02v`, `a03` | insert by walking from a holder's field and from a variable; remove with the two-children case (`slot.key = take_min(slot.right)`) | holds |
| `a04`, `a05`, `a11`, `a12`, `a12b` | a list: sorted insert, remove every match (an unlink inside a loop), reverse in place, splice in the middle and at the head | holds |
| `a09`, `a10` | a caller's link handed on; rotate at a slot | holds |
| `b01`–`b13` | the rule's own sentences: a whole write through a link, a write before and after a re-point, a callee's re-point leaves the caller's link, the call disturbs the field it hands over, a view of a moved child, the old value read twice | holds |
| `c01`, `c02` | P4 record update and P5 user operator through a link | holds |
| `c04`, `c04b` | a `match` capture written back; a link into an enum variant's child | holds |
| `c05`, `c05d` | recursive forwarding (`append(slot.next, v)`), 5,000 frames deep | holds; `tail-call-not-jumped` names the 10,000-frame limit |
| `c07`, `b13` | a child field of a vector element and of a hash element | holds |
| `d01` | a `&` parameter given a `-> &Tree?` place return | holds |
| `d02`, `d04`, `d05`, `d06`, `d07` | `par` workers each building a tree, a closure capture, a comprehension, a generator holding a link across `yield`, a method with a `&` self | holds |
| `o01` | declaration order: every item below its first use (C4) | holds |
| `library/` | insert, remove, take_min, a place return and a caller's link, the library found by `--lib` with `use slotlib::*` and beside the program with qualified names | holds ×3 |
| `soundness/r01`–`r05`, `r07`, `r09`, `r10`, `r08d`–`r08f`, `r08l` | a place that ends under a live link — an ancestor overwritten, nulled or reassigned, a vector grown, in this frame, in a callee, through a second link, across a loop back edge | refused, each with the link named |
| `soundness/s01`–`s04`, `n01`–`n04` | liveness (a dead link refuses nothing); a narrowing ends at a re-point and at a whole write | holds |
| all 33 idiom probes | `#width 32` | holds |
| `a03`, `a12`, `c05`, `d02`, `d06` | `--html` | holds |

## The link matrix

`link_matrix.py` generates one program per cell `<start>.<walker>.<depth>.<op>` and takes
the expected line from a Python list, never from a run.  The list at the start is `1,2,3`.

- **start**: `child` (`l.next`), `velem` (`vs[0].next`), `holder` (`h.head`, an `L?` field
  of another struct: stored in line with a tag, `sizeof` 32 against 24 for the non-null
  twin), `var` (`head: L?`), `helem` (`b.by["x"].head`), `place` (`nx(l)`, a `-> &L?`
  return);
- **walker**: a local `link`, a `&L?` `param`, the same function through a function value
  (`fnvalue`), a `lambda`;
- **depth**: 0, 1, 3 re-points (3 stands past the end);
- **op**: `read`, `fieldwrite`, `insert` (`cur = L { v: 9, next: cur }`), `replace`,
  `unlink` (`cur = cur.next`), `clear`, `walk`, `fill2` (write, step, write) and `fill`
  (the same as a loop).

600 cells, 171 not ok, **the same 171 on both builds and on both backends**, with the same
verdict in each.  Not ok per 25 cells:

| start | link | param | fnvalue | lambda |
|---|---|---|---|---|
| `child` | 0 | 0 | 0 | 0 |
| `velem` | 0 | 0 | 0 | 0 |
| `var` | 5 wrong | 1 wrong | 1 wrong | 1 wrong |
| `holder` | 18 refused, 3 runaway, 1 wrong | 1 wrong | 20 wrong | 20 wrong |
| `helem` | 18 refused, 2 runaway, 1 crash, 1 wrong | 25 refused | 20 wrong | 20 wrong |
| `place` | 13 store faults | 0 | 0 | 0 |

The five cells of `holder` and `helem` × `fnvalue`/`lambda` that read ok change nothing
(a walk, a read past the end), so no cell that does anything holds there.

## Defects

Each answers the same on both builds, on `--native` and `--native --ship`, unless it says
otherwise.

### D1 — re-pointing a local link that was bound to a variable writes the variable (silent)

```loft
head: L? = mk();                 // 1,2,3
cur = &head; cur = &cur.next;    // a step, no write
println(show(head));             // 2,3,.   — expected 1,2,3,.
```

`(B-Ref-Repoint)`: *"the old source is neither written nor released"*.  The step stores the
new place into the variable the link was bound to, so the list loses its head at every
step: three steps leave `head` absent.  `(B-OutOfLine)` refuses a WHOLE write through such
a link and says *"a field write through that link is not affected"*; the read, the field
write and the bare walk are the five wrong cells (`var.link.1.read`, `.1.fieldwrite`,
`.1.walk`, `.3.read`, `.3.walk`; `link-root/k17`).  In a browser the same.

### D2 — a `&Record` parameter through a function value or a lambda, given a record stored in line

`g = w; g(h.head)` and `g = fn(slot: &L?) { … }; g(h.head)`: the callee reads the field as
absent (`-1` for `1`) and every write is lost — 80 matrix cells.  It is not a property of
recursive types: `alias/q17` is the twin with no recursion (`struct Out { a: In? }`,
`g = set; g(o.a)` leaves `1 old` for `5 x`), and with the field non-null (`alias/q16`) the
call frees a store twice.  A scalar field through a function value holds (`q15`), and a
child field holds in all 100 cells.  This is P2-D6's channel — a call through a function
value has no callee definition to read the place's kind from — meeting P2-D7's slot.

### D3 — a write-then-step loop through a `&` parameter, started at a root

```loft
fn fill(slot: &L?, xs: vector<integer>) { for x in xs { slot = L { v: x }; slot = &slot.next; } }
h = List { n: 0 }; fill(h.head, [7, 8]);       // 8,8,.   — expected 7,8,.
```

The first node is written twice.  With six elements the interpreter reads a freed store
and the C backend frees one twice (`link-root/k28`); the store records report nothing.
The boundary (`link-root/k09`–`k11`, `k23`–`k28`, the matrix's `fill` and `fill2`
columns): the same statements in a straight line hold; the loop holds from a child field;
a loop that writes `L { v: x, next: slot }` holds (`a12b`); a loop of unlinks holds
(`a05`).  What fails is a fresh literal written at depth 0 into a variable or a holder's
field, then a step, across a loop's back edge.

### D4 — two `&` arguments naming nested places are admitted

```loft
fn zap(slot: &Tree?, other: &Tree?, host: Tree) -> integer {
  slot = null; host.right = Tree { key: 7, left: Tree { key: 8 } }; other.key = 5; host.right.key ?? -1 }
k = zap(t.left, t.left.left, t);     // 7 (- 1 ((- 5 -) 7 -))
```

`slot = null` releases the node `other` names; the write through `other` then lands in the
node built next (`8` became `5`), with strict stores and poison silent.  `(B-Ref-Reshape)`
*"keys on the aliasing relation, not on the token"* and refuses the same shape for a vector
(`r08l`: *"cannot pass both `h` and a reference into it"*), for a plain parameter beside a
`&` one (`r08e`, `r08f`) and for a caller's link beside a callee's write (`r08d`).  What it
does not see is a WHOLE write through one `&S?` parameter ending the place of another:

| Probe | Shape | Answer |
|---|---|---|
| `r08` | `zap(t.left, t.left.left)`: null the outer, write and read the inner | `-1`, the write dropped |
| `r08b` | the same, a node built in between | the write lands in the new node |
| `r08j` | the outer overwritten with a literal | the write lands in the literal's child |
| `r08k` | the inner a `&integer` naming a key below | the write dropped |
| `r08i` | the outer unlinked (`slot = slot.left`) | lands on the node that moved up |
| `r08g` | two of the caller's links, one inside the other | a store-bounds panic; on `main` the memory limit |
| `r08c` | the same slot twice | consistent: both name one place |

### D5 — a `&Record` parameter given a record stored in line is a copy, stored back at return

Not a crash and not always wrong, and the widest finding of the pass, so it is told as a
table; the owner ruled on it the same day (below).  A second path to the same place — the holder passed beside its field — shows
whether the parameter is the link `(B-Ref-Read)` says it is (*"yields the source's CURRENT
value (live)"*):

| Argument handed to the `&` parameter | Probe | Inside the callee | |
|---|---|---|---|
| a variable (a record, an `L?`) | `q13`, `q21` | live | |
| a scalar field, a scalar element | `q10`, `q11` | live | |
| a text field, a vector field | `q18`–`q20` | live | |
| a child field (out of line) | `q01`, `q02` | live | the rule: *"made when the callee makes it"* |
| a nullable record field stored in line | `q03`–`q05` | **stale both ways** | |
| a non-null record field | `q06` | **stale** | |
| a record element of a vector | `q07` | **stale** | |

For the last three the callee works on a temporary and the call site stores it back when
the call returns (`src/parser/calls.rs`, the block named `amp slot write-back`).  Three
things follow, each measured:

- the callee's write is not seen through the holder until the call returns
  (`q03`: `slot = L { v: 9 }; show(h.head)` answers `1,.`), and the holder's write is not
  seen through the parameter (`q05`);
- **a lost update** (`q08`): the callee writes one field through the holder and replaces
  the record through the parameter, and the store-back undoes the first write — `old 5`
  for `new 5`;
- a call that has no call site to store back from loses everything: D2.

A parameter that only writes fields is not copied (`q09`, and the compiler says the `&` is
not needed there), so the same function turns from a link into a copy when a whole write
is added to its body.

### The owner's ruling on D5, and what it reaches (2026-12-03)

**A write through a `&` parameter lands when the callee makes it, whatever place the
argument names** — *"the one the programmers expect"*.  The stored-back copy is therefore
a defect and not a second meaning, and the answers of the stale rows are the live ones:
`q03` `9,. 9,.`, `q04` `5,. 5,.`, `q05` `7 8,.`, `q06` and `q07` `5,. 5,.`, `q08` `new 5`.
What the ruling reaches, measured before it is built on:

- **The rule text.**  `(F-ParamRef)` gains the moment, and `(B-OutOfLine)`'s *"made when
  the callee makes it"* becomes an instance of it.  A choice the owner made is a `@C`
  entry with its guard; the `alias/` series is that guard, ready.
- **The compiler.**  A record stored in line is handed to `&` as its place.  For a
  nullable one the place is the SLOT, tag and payload: `x = null` through the parameter
  has to clear the tag, which is the construction P2-D7 needs for a local link.  D2 then
  needs no cure of its own — a call through a function value has nothing to store back.
- **Two calls that compile today are refused under it.**  The copy is also what lets a
  call hand over an element together with its vector when the callee disturbs the vector
  and replaces the element: the field-write twins are refused by `(B-Ref-Reshape)`
  (`q24`, `q25`: *"cannot pass both `v` and a reference into it"*), the whole-write forms
  are let through because a copy cannot dangle.

  | Probe | The callee | Today | Under the ruling |
  |---|---|---|---|
  | `q22` | grows the vector, then replaces what `x` names | `5 2` | refused, as `q24` is |
  | `q23` | removes element 0, then replaces what `x` names | the copy is stored into what is element 0 by then: `two` is destroyed, `[five, three]` | refused, as `q25` is |

  `q23` is a silent wrong answer the ruling removes.  `q22` is a program that runs today
  and will not: a `freeze:broken` change with its CHANGELOG entry, whose cure the refusal
  already names (*"Pass the INDEX instead"*).  **The break is avoidable**: `q22` is refused
  only while a link to an element is an address
  ([§ A link to an element](#a-link-to-an-element--what-the-programmer-means-and-what-can-be-built)).
- **Existing code.**  The store-back has two shapes in the emitted IR (the block named
  `amp slot write-back`; a lift copied in, handed over and copied back).  Over the suite's
  rules and the repository's `tests/`, `lib/` and `default/` — 3,235 programs, IR read
  for 2,776 — it stands at 51 call sites in 7 files, all of them suite cells that pin a
  link to a place (`B-Ref-Lvalue`, `F-ParamRef`, `F-Block`, `B-RefType-Return`), none in
  `lib/` or `tests/`.  **Not measured:** the consumer applications and the published
  libraries; whether any of the 51 looks at the place during the call, which is the only
  way its answer changes.
- **Unchanged:** a parameter whose callee only writes fields (it is live today, `q09`),
  and every argument kind of the live rows.

### D6 — a link of a place return, re-pointed and then written whole, frees a store twice

`cur = &nx(l); cur = &cur.next; cur = L { v: 9, next: cur };` answers right and then fails
*"a store was freed twice"* — 13 matrix cells (`place.link`), both backends.  The store
records report it (`RED n_main: store-re-free`), so the checker's half is paid.

### D7 — a `&S?` parameter given a variable that a closure in the same call reads

`f(head, fn() -> text { show(head) })` where `f` writes `slot` whole and then calls the
closure: the interpreter reads a freed store, the C backend frees one twice (`alias/q14`);
the store records report it.
The neighbour `soundness/r06` — a closure that nulls an ancestor of a live link — is
refused on `tuxedo-loft2` and runs silently on `main`.

### D8 — a generic function with a `&Node<T>?` parameter

`fn setv<T>(slot: &Node<T>?, x: T) { slot = Node { v: x }; }` frees a store twice
(`generic/g3`), and `slot = &slot.next` inside a generic function is refused as *"not
addressable"* (`generic/g4`).  The same type through a concrete function and through a
local link holds (`g1`, `g2`).  The store records report `g3` on `main`
(`RED i_7integer_n_setv: store-wrong-end`) and are silent on `tuxedo-loft2`: a checker
verdict lost between the two.

### D9 — a read-only record parameter is passed by value (a backend disagreement)

Found by `alias/q12`, outside the family proper:

```loft
fn f(x: &integer, c: C) -> integer { x = 5; c.n }
inside = f(c.n, c);          // interpreter 1, --native 5, --native --ship 1
```

The interpreter's signature for `f` is `c:(integer, integer)`: a small record the callee
only reads is handed over as its fields, read at the call.  `(F-ParamHeap)` says a plain
parameter aliases the caller's record, and the three configurations do not agree.

### D10 — the stored-back argument evaluates its place a second time (silent)

The copy of D5 is stored back by evaluating the argument's place expression AGAIN after
the call.  An index with an effect runs twice and the write lands on another element; an
index read from a record the callee changes does the same with no call in it.  Both
builds, the three configurations alike.

| Probe | The call | Rules | Got |
|---|---|---|---|
| `element-link/x1` | `rep(v[nxt(k)])`, `rep` replaces what it is handed | `one:1 TWO:20 three:3 k=1` | `one:1 two:2 TWO:20 k=2` |
| `x4` | `setn(hs[nxt(k)].head)`, an `L?` field | `1 9 3 k=1` | `1 2 3 k=5` — five evaluations, the write lost |
| `x5` | `rep(ws[nxt(k)].r)`, a record field | `one TWO three k=1` | `one two TWO k=2` |
| `x7` | `spawn(v[p.i], v, p)`, the callee sets `p.i = 2` | `one:1 TWO:20 three:3 four:4 i=2` | `one:1 two:2 TWO:20 four:4 i=2` |

Evaluated once, and right: a plain record parameter (`x2`), a scalar field given to
`&integer` (`x3`), a local link (`x6`).  The cure is D5's — with the place handed over
there is nothing to store back — and a store-back kept anywhere keeps the index VALUE.

### D11 — a whole write through a link to a keyed element writes its key (silent corruption)

```loft
e = &b.by["two"];
e = Rec { n: 20, t: "zzz" };      // hash<Rec[t]>
// the walk shows zzz:20; b.by["two"] and b.by["zzz"] both answer absent
```

`element-link/c10j`; on a `sorted` the walk is also out of order (`c10o`: `one three
aaa`).  The same write on the place keeps the element under its key (`c10m`: `two:20`),
a key FIELD write through the link is refused (`c10k`), and a whole write that keeps the
key is right (`c10n`).  `(B-Ref-Uniform)` gives `c10m`'s answer, and `(B-Disturb)` names
the event the link was let through: a re-key, after which the record is *"reachable by
no key"*.  Both builds, the three configurations alike.

### D13 — a function value hides the callee's disturbance from the refusal (silent; a crash)

`(B-Ref-Reshape)` refuses `f(v[i], v)` when `f` grows or removes from its container.
Called through a function value, a lambda or a function parameter the same pair is
accepted, on both backends and both builds:

| Probe | The call | By name | Through the value |
|---|---|---|---|
| `element-link/f1`, `f3`, `f4` | the callee appends a thousand and writes a field of the element | refused (`c2g`) | the write is lost: `two:2 1003` |
| `f2` | the callee removes element 0 and writes a field | refused (`c2j`) | the write lands on `three` |
| `s7` | the callee appends and REPLACES the element (`&Rec`) | `one:1 TWO:20 three:3 four:4` (`c2a`) | a corrupt reference on the interpreter, a segmentation fault on the C backend |

A local link live across a call through a KNOWN function value is refused (`f5`), so the
frame's clause follows the value and the pair's clause does not.  `(O-Opaque)` gives the
principle for a callee whose type cannot record — *"the caller assumes the return borrows
every heap argument it passed"*; the same sentence for a disturbance is owed, and it
makes `f4` a refusal.

### D14 — an ancestor ends under a link whose next use is a WHOLE write (a crash)

```loft
n = &t.left.left;
t.left = null;            // the place `n` names is gone
n = T { v: 9 };           // not refused: a corrupt reference
```

`element-link/f9` (in the frame), `f10` (`n = null`), `f8` (the ancestor ended by a
callee, by name) and `f7` (through a function value): a panic on the interpreter, an
abort on the C backend.  With a FIELD write or a read as the next use the same programs
are refused (`f11`, `soundness/r04`, `r05`), and a link to a vector element is refused
for a whole write too.  The link to a child field is two variables — the view `n` and
its field address `_slot_n_1` — and the whole write, which is a USE of the address,
reads as a new value for `n`.  `main` says so by accident: its advice names
`_slot_n_1` before it fails.

### D15 — `v[e#index]` names another element after a move in the body (silent)

`(I-Index)` says `x#index` is the position `x` was read at, *"so `v[x#index]` reads `x`"*.
`(I-Position)` lets the body move the elements of the vector it walks, and the walk
follows.  The index does not: after `v.remove(0)` in the body, `v[e#index].n = 20` writes
the element that FOLLOWED `e` (`follow/v2`: `two:2 three:20 four:4`), on both backends, and
nothing says so.  The loop variable beside it is covered — `(I-Item)` keeps its value in
a copy and an advice tells the author (`follow/v1`) — and the walk's own place is right
(`follow/w1`), so one loop holds three names for the element it stands on and they give
three answers.  Only on `tuxedo-loft2`: `main` has no `(I-Position)`.  The table already
holds the answer (`item_at`, which `it#remove` reads: `follow/c1`).

### D16 — a nullable root variable set to null under a link to its field (silent; the checker sees it)

```loft
t: Tree? = mk();
n = &t.left;
t = null;                  // not refused
println("{n.key ?? -1}");  // -2401053088876216593
```

Giving the variable a new RECORD under the link is refused (`nested/r03`: *"cannot give
`t` a new value while `n` references a place inside it"*); giving it `null` is not
(`nested/r01`, `r02`).  A read through the link answers an arbitrary number and a write
goes to a released record; strict stores and the store records report it (`RED=1`), the
C backend without them says nothing.  Both builds.  `(B-Disturb)`'s REASSIGNING names the
event; the refusal misses the null.

## A link to an element — what the programmer means, and what can be built

Asked by the owner of the call the ruling would start to refuse (`q22`: a callee handed
an element together with its vector, which grows the vector and replaces the element):
*what is logical for the programmer, and can it be made to work?*  A meaning has no
formal answer to recover, so it is read off the programs people write
([probes/p3-field-links/element-link/](probes/p3-field-links/element-link/), 47 programs,
each link form beside the index kept by hand).

A link to `v[1]` can mean three things: the **address** of the element's bytes (what a
link is today), the **position** — element 1 of `v`, whatever stands there — or the
**identity**: the record `two`, wherever it goes.  The link names `two`; then the event;
then a write through the link.

| The event | Meant | Address — today | Position | Identity |
|---|---|---|---|---|
| the vector grows at its end (`c1a`); in a loop (`c8a`) | `two` | refused | right (`c1b`, `c8b`) | right |
| a callee grows it, then REPLACES the element (`c2a`, a thousand appends `c2c`) | `two` | right — by the copy of D5 | right (`c2b`) | right |
| a callee grows it, then writes ONE FIELD (`c2d`, `c2e`; a plain parameter `c2g`, `c2h`) | `two` | refused | right | right |
| an outer vector of a nested path grows (`c11a`, in a callee `c11c`) | `two` | refused | right (`c11b`) | right |
| a key is added to a keyed collection (`c10c`, in a callee `c10h`) | `two` | refused | — | right (`c10d`) |
| another key, a constant, is removed (`c10a`) | `two` | right | — | right (`c10b`) |
| an element after it is removed (`c3a`) | `two` | refused | right (`c3b`) | right |
| an element before it is removed (`c4a`) | `two` | refused | **`three`** (`c4b`) | right |
| it is removed itself (`c5a`) | nothing | refused | **`three`** (`c5b`) | absent |
| an element is inserted before it (`c6a`) | `two` | refused | **`one`** (`c6b`) | right |

**The reading.**  Position and identity give the same answer for every growth, and part
at every event that renumbers; the address agrees with neither, and refuses the rows on
which every meaning agrees.  The refusals of the upper half have no reason a programmer
can state from the program: nothing happened to `two`.  Their reason is in
`(B-Disturb)`'s own words — *"a container that outgrows its allocation is copied into a
larger record and every element moves"* — an allocator fact, promoted to a language
event.  The rule's next sentence is right, and argues the other way once the link is not
an address: *"whether it reallocates is an allocator fact the author cannot see"*, so
growth must answer alike on both sides of the capacity — and the answer that needs no
allocator fact is that growth at the end disturbs no element link.  Two rows show the
present line is not one a programmer could draw: after the same growth the callee may
replace the whole element and may not write one field of it (`c2a` against `c2d`); and
the form the refusal recommends, the index kept by hand, is silently wrong on the three
rows where a refusal is the right answer.

**What is logical**: a link to an element names the element its selector picks — an
index in a vector, a key in a keyed collection — and an event disturbs it exactly when
it can change WHICH element the selector picks.  Growth at the end and a keyed add never
do.  A removal, an insert, a sort, a re-key, a reassignment and an overwrite of the
holder can, and stay refused as they are; `c3a` stays refused with them, since the
compiler cannot place a removal against the link.  A program that needs a link to
survive a removal has the keyed collection, where the key is the identity (`c10a`).  The
`for` loop's own refusal (`c9a`) is untouched: whether new elements are visited is a
question of meaning, not of layout.

**Can it be built.**  Measured:

- The position form answers right in every configuration and on both builds, written by
  hand: `c1b`, `c2b`, `c8b`, `c9b`, `c11b`, `c10d`.
- The compiler already tells the events apart for a callee and for a container field
  (*"`spawn` grows `all`"*, *"`drop0` removes from `all`"*, *"cannot grow `b`"*).  For a
  LOCAL vector an append and an insert are reported as a reassignment (*"cannot give `v`
  a new value"*, `c1a`, `c6a`, `c8a`): that classification is owed first.
- The stored-back copy of D5 IS a position link, built at the call boundary — it is why
  `c2a` runs, across a thousand appends (`c2c`).  It is the wrong build of the right
  idea: stale during the call (D5) and resolving the position by running the expression
  again (D10).  The construction is the saved index VALUE, resolved at each use.
- The rules already hold one view that survives a realloc because it names a slot and
  not an address (`(B-View-Depth)`: `a = vv[0]; vv[0] += [9]`).

**What it does to the ruling.**  P3-R1 stands either way.  With an element link held by
position its build breaks nothing: `q22` and `c2a` keep running and become live, `c2d`
starts running, `q23` and `c2i` are refused for the removal, and D10 goes with the
store-back.  With an element link left an address, `q22` is refused.

### The decision, its alternatives validated (2026-12-03)

The first sketch of the build was a link value carrying its kind at run time; the owner
ruled run-time kinds out (they block optimisation), so the alternatives are compile-time
ones.  An earlier plan met the neighbouring question: @PLN130 F9 considered a link
that FOLLOWS its element across a removal and the maker declined it (run-time arithmetic
for each link).  The owner asked for it again after this table was written, and the
language has since built exactly that for a walk: X4 is measured in
[the next section](#a-link-that-follows-its-element--how-hard-measured-2026-12-03).
In X1–X3 a removal stays refused.

| | A link to an element, and its container grows | Validated | Where it stops |
|---|---|---|---|
| X1 | **Refused**, as today for a field write and a local link — and, with P3-R1, for `q22` too.  The programmer keeps the index by hand | existing code that hands an element over beside its container: 48 calls in 23 of 6,021 programs, every one a test or probe of this rule; none in `lib/`, `default/` or the core libraries | it ADDS an error to a call that runs (`q22`, `c2a`), where COMPATIBILITY.md asks first for *"a rewrite to correct function, not an error"*.  The index by hand has two silent traps: a removal (`c4b`–`c6b`), and a callee that gives its container parameter a new value, after which the index picks from that (`s6`: `one:1 two:2 three:3`, where the link form answers `TWO:20`).  And the refusal does not reach a function value at all (D13) |
| X2 | **The compiler writes the index form.**  In a frame, a use of the link after the growth is the element at the index saved at the bind.  Across a call, the callee is compiled in a second form that takes the container and the index in place of the element, chosen at the call site where the pair is passed | the form written by hand is right on both backends in every case tried: a field write and a read-back after one append and after a thousand (`s1`, `s2`), a nested path with one index a level (`s3`), a keyed element by its key (`s4`), handed on to a second callee that grows again (`s5`), in a frame and in a loop (`c1b`, `c8b`).  Cost at the ship tier, a hundred million accesses (medians of six): by address 505 ms, by index in the callee 487 ms, by index in the frame 484 ms, a local link 483 ms, a `&Rec` parameter 660 ms — the index costs nothing measurable | a callee that is not known where the pair is passed (a function parameter) has no second form: refused there.  An element named by a place return has no index to keep (`s8`): refused, as today.  The second form holds the container under a name of its own (`s6`), and the index is the VALUE at the bind (`s9`, D10).  **Not measured:** the code a second form adds; a keyed element's lookup at each use |
| X3 | **A wider `&Rec` for every link**: the container's place and an offset | not buildable by hand.  A bound from the same timing: the `&Rec` parameter is already the slowest form, 660 ms against 505 | every `&Rec` pays, the ones that never meet a growth included |
| X4 | The link follows its element (identity), as a walk's place does `(I-Position)` | the mechanism exists and holds in 10 walk and cursor probes; a registered step costs 5.3 ns against 1.0 ns; the fix-up written by hand is right in 6 cells (`follow/`) | a removal of the linked element itself has no answer for a `&Rec`; a use pays where the compiler cannot see the move — the next section |

**Recommended: X2**, with X1's refusal where no index exists or the callee is unknown.
It is the rewrite the compatibility rule asks for before an error, it is decided at the
call site at compile time, only a call that grows a container under a live element link
pays for it, and the ruling then breaks no running program.  **The owner's call — not
ruled, not built.**

### A link that follows its element — how hard, measured (2026-12-03)

The owner's question: can a link into a vector behave like an iterator, so that an insert
or a removal before it leaves it on the same record?  Three things were measured
(`probes/p3-field-links/follow/`, 19 programs and a census, `tuxedo-loft2` at `a441a9105`).

**1. The language already does this for a walk — on `tuxedo-loft2`, not on `main`.**
`(I-Position)`: *"the walk's place is the ELEMENT it gave last, and it follows that
element while v changes, whoever changes it"*.  A removal or an insert before the place,
made in the body, in a function the body calls or through a function value, skips nothing
and repeats nothing (`w1`–`w7`); a cursor is the same walk, and `it#remove` after a
removal before it removes the item it gave last (`c1`); a reorder is refused where the
compiler sees the walk and halts the program where it does not (`w8`, `w9`).  On `main`
the same programs skip an element (`w1`: `one three four`), do not end (`w2`) or write the
wrong element.  The mechanism is a table of running walks in each context
(`src/walks.rs`): every operation that moves a vector's elements reports to it — insert,
remove, clear, keep-range, prepend, rotate, the record a growing vector moves to, a holder
that moves when an outer vector grows — and each entry holds the current index of the
element given last (`item_at`).  It has an entry kind for ONE tracked element already
(`begin_item`), which the cursor uses.

**2. Its price, and the language's own answer to the price.**  Ship tier, a hundred
million steps, medians of five (`t1`, `t2`): a plain walk 103 ms over integers and 103 ms
over records; the same walk registered (`LOFT_NO_WALK_PLAIN=1`) 534 ms and 545 ms — 5.3 ns
a step against 1.0 ns.  That is the owner's objection to a run-time answer, in a number.
The walk does not pay it by default: `(R-WalkPlain)` keeps the plain step wherever the
compiler proves that no move can reach the walk — no moving operation in the body or in a
function it calls, no call through a function value, no `yield`.  Run time is paid only
where compile time cannot answer — the owner's own condition: where the vector is proved
unaltered, the code is today's code.  How often the proof holds, counted with
`follow/walk_census.sh`: in the self-hosted compiler (276 files, 247,627 lines of loft)
**54 of 2,607** vector and slice walks are registered, 2.1 %; in the sources of the seven
core libraries 2 of 26.  For a LINK the proof has less to cover — the statements between
the bind and the last use, not a loop body — and the same code shows what is at stake:
it binds no local link at all and declares 213 `&` parameters, so the links that matter
are an element handed to a `&Rec` parameter.  Every one of them compiles today, which is
the proof: `(B-Ref-Reshape)` refuses the rest.  The proof's one hole is a call through a
function value, which the refusal does not see (D13) and the walk's rule does.

**3. The fix-up without a table.**  A link held as its container and an index (X2) follows
a move the compiler can see by arithmetic at the MOVE, not at the use: a removal at `j`
takes one off when `j < i`, an insert at `j` adds one when `j <= i`.  Written by hand it
is right on both backends in five cells — a removal before and after, an insert before,
at and after (`h1`) — and behind a function value when the mover hands the shift back
(`h2`).  An inner element does not move when an OUTER vector grows (`n1`), so a nested
link needs the fix-up only at its own level.

| Part | Exists | To build | Hard? |
|---|---|---|---|
| Every mover reports its move | yes, both backends, for the walk | nothing | no |
| One tracked element | yes (`begin_item`, `item_at`) | a link registers at its bind and ends at its last use; a frame's entries already end with the frame | small |
| Which links register | the analysis exists twice: `(B-Ref-Reshape)` finds a move under a live link, `(R-WalkPlain)` finds a move that can reach a walk | a link is registered exactly where it is REFUSED today, and stays an address everywhere else.  No program that compiles today changes or slows | small; and the walk's clause for a function value closes D13 for an element in the same step |
| A move the frame sees | the index form (X2) | the fix-up emitted at the move: one compare and one add, nothing at the use | small |
| A use of a registered link | — | the element at `item_at`: a table read for each use.  **Assumed** near the walk's 4 ns from the step timing; not measured for a link | the price |
| The linked element ITSELF is removed | the walk does not give it; the cursor's `item_at` is `-1` | a `&Rec` has no absent state, and the index of a removal is a run-time value, so the compiler cannot tell "before" from "at": every removal under a following link carries a test and a halt, or the link's type becomes `&Rec?` | **the design question** |
| A `&Rec` parameter | an address | a callee that moves elements needs the second form of X2; a kind chosen at run time is ruled out (C11) | as X2 |
| A reorder | refused or halted for a walk | the same rule, word for word | no |

So the code is small, because the hard half — every mover reporting, on both backends —
is built.  What it costs is a decision in two places.  An INSERT (and growth) has no
removed case: following it is the fix-up of part 3 where the frame sees the move, and
needs no table.  A REMOVAL trades today's compile-time refusal for a run-time halt on one
path (the linked element was the one removed), and a use behind a call the compiler
cannot see pays the table.

**The owner's direction (2026-12-03): a link follows its element, and where the vector
is proved unaltered the code is today's.**  Taken into the plan as C13
([README.md § C13](README.md#c13--a-link-follows-its-element-the-owners-direction)), in
this order: growth and inserts at compile time (X2 with the fix-up, the second form
across a call); then the loop, where a walk that moves its own vector is registered
already, so its variable and `e#index` read the place it follows (`v1`, D15) at no price
that walk does not already pay; then a removal under a local link (`l1`).  **Not
measured:** whether a cheaper registered step exists (the 5.3 ns is this table's step, a
call into the runtime with a bounds and a generation check, not a floor); why each of
the 54 walks is registered.

### The next decision: a link whose own element is removed (2026-12-03)

Following answers every move but one: the element the link names is itself the one
removed.  The compiler cannot rule the case out — the index of a removal is a run-time
value — so the meaning has to be chosen.  Eight use-case programs, each run today
(`follow/u1`–`u8`), and each alternative written by hand (`follow/g*`):

| Use case | Today | G1 halt | G2 keeps the value | G3 refuse the removal | G4 absent |
|---|---|---|---|---|---|
| `u1` remove the later duplicates, then mark the current element | marks lost (`a:1 b:2`, an advice) | right | right | refused | a guard at every use, then right |
| `u8` a write after ANOTHER element was removed | lost in every turn | right | right | refused | a guard, then right |
| `u3` a call that may remove any element, the current one too; then count the strike | every count lost | **halts** in the turn the element removes itself | right; the count on the removed one goes to the kept value | refused | a guard, then right |
| `u2` the element removes itself and is then read | right (`gone:two`) | **halts** | right | — (`e#remove`) | **nothing to read** |
| `u4` remove the current element and insert it at the front | right | **halts** | right | refused | **nothing to insert** |
| `u7` clear the vector, then read the variable | right (`last:two`) | **halts** | right | refused | **nothing to read** |
| `u5` a callee removes the element its `&Rec` names, then writes it | refused | halts | the write goes to the kept value | refused | a guard in the callee |
| `u6` a cursor's item removed by index, then `it#remove` | removes nothing | — | the same | — | the same |

**G1 — halt at the next use.**  By hand: `g1`.  The test is at the move, and a use costs
nothing.  It halts three programs that run today (`u2`, `u4`, `u7`) and turns `u3` into a
crash that depends on the data.

**G2 — the link keeps the value.**  `(I-Item)` and `(H-Materialise)` already say this of
the loop variable; G2 keeps the rule and narrows its moment from ANY disturbance to the
removal of that one element.  By hand it is right in three cells on both backends (`g2`:
removed before, itself, after), with the following half as a link bound again at the
move (`g2_link_reaimed_at_move`) and, across a call, one callee given the element or the
kept value by its caller (`g2_param_given_either`).  The only column that breaks no
program that runs today, and it turns the three lost writes right.  Where it stops: a
write after the removal reaches the kept value and not the vector, which is what removal
means but is silent; the link has two states.  Held as an address that is re-aimed at
the move, a use costs nothing; held as a test at each use it costs 0.3 ns (`t3`, ship
tier, a hundred million uses, medians of five: 172 ms plain, 199 ms tested).  One local
link cannot go from an element to a variable today (`g2_one_link_two_places`), so the
re-aimed form has no hand-written probe in a frame.

**G3 — refuse a removal that can be the linked element.**  Inserts and growth follow, a
removal stays refused (`l1`, `u5`).  No run time and no second state; but `u1`, `u3` and
`u8` are the programs the direction is for, and a loop cannot be refused where it runs
today, so the loop keeps `(I-Item)`'s copy and its lost writes.

**G4 — the link becomes absent.**  By hand: `g4`, right in three cells.  Explicit, and
a use is the programmer's own test.  It takes the value away from `u2`, `u4` and `u7`,
which run today, and asks for a guard at every use after any removal.

**Ruled (owner, 2026-12-03): G2.**  *"On the element itself the variable points to the
removed object.  So it can still be observed and even changed.  But those changes will
not land anywhere unless it is added again to the underlying structure before it ran
out of scope."*  Seven probes hold the ruling (`follow/k1`–`k7`), and six are right
today on both backends with the store records silent, because `(I-Item)` already keeps
the value: changed and added again, the change lands (`k1`, by calls `k4`, after
`e#remove` with the walk going on `k5`); changed and not added, the variable reads its
change and the vector has none of it (`k2`); a change made AFTER the adding does not
land, since an insert copies (`k3`); a thousand removed objects with a text field end
with their scope (`k6`).  They are the guards C13's step 4 must keep green when it
narrows the copy to this one case.

Three sub-rulings are left:

1. **One removed object, or one for each name?**  Before the removal `e` and
   `b = v[e#index]` are one element: a write through one is read through the other.
   Today the removal gives each its own copy (`k7`: `a three:30 b three:3`).  The
   ruling's words — *the* removed object — read as one, and a removal that splits two
   names is an aliasing change nothing in the program asked for.  **Recommended: one
   object**, owned by the frame of the link bound first.  **Assumed, not measured:**
   that the mover can re-aim every name of the element to it.
2. **The advice.**  `view-copied` fires today wherever a removal is reachable.  Under the
   ruling no write is lost unless the element is the one removed, so the advice has no
   site the compiler can find.  **Recommended: drop it**, and say in the docs what a
   write to a removed element is.
3. **`e#index` once the element is gone.**  A cursor's `it#index` is null before its
   first item; `e#index` is an `integer` today, and `v.remove(e#index)` is the common
   way the element goes (`u4`, `k1`).  **Recommended: it keeps the position the element
   was removed at**, which costs no change of type.

### The next decision: two `&` arguments, one inside the other (2026-12-03)

D4's question.  `zap(t.left, t.left.left)` hands a callee a place and a place inside it;
when the callee ends the outer, a write through the inner is dropped, lands on another
node, or crashes.  The rule has no sentence for the pair (rule owed 2).  Twenty-six
probes (`nested/`) and a census (`nested/pair_census.py`).

**What the frame already answers.**  With the outer written in the frame and the inner a
local link, `(B-Ref-Reshape)` gives the wanted answer in every shape tried — by liveness,
not by existence: field writes through both run (`b01`); the inner ended and the outer
written runs (`b06`); the inner used first and the outer ended last runs (`b07`, and with
two links `c07`); the outer ended and the inner written after is refused (`b04`, two
links `c04`, the outer replaced by its child `b13`).  The callee's side of it exists too
and is transitive: one link in the caller and the ancestor ended by a callee is refused,
two calls down as well (`a15`, `a16`).  The hole is one step: a WHOLE write through one
`&` parameter is not an end of the places inside the argument it was given.

| Use case | Today | N1 by shape | N2 the callee writes the outer whole | N3 the frame's rule through the call | N4 the ended node lives on |
|---|---|---|---|---|---|
| `a01` field writes through both; `a03` swap the payloads | right | **refused** | right | right | right |
| `a06` the inner ended, the outer field-written | right | **refused** | right | right | right |
| `a07` the inner used first, the outer ended last | right | **refused** | **refused** | right | right |
| `a04` the outer ended, the inner written after (D4); `a11` two calls down | the write dropped, silently | refused | refused | refused | the write goes to the removed node; `5` |
| `a13` the outer replaced by the inner's value, the inner written after | lands on the node that moved up, silently | refused | refused | refused | goes to the removed node; `3` |
| `a12` the outer the root variable | a panic; a crash or a silent answer on the C backend | refused | refused | refused | as `a04` |
| `a09` D4 through a function value | the write dropped, silently | refused | refused: no summary | refused: no summary | needs run time |
| `a10` field writes through a function value | right | **refused** | **refused**: no summary | **refused**: no summary | right |

**N1 — refuse by the shape of the arguments**, the same place twice excepted
(`(B-Ref-Alias)` says that is one place).  Needs nothing from the callee and answers a
function value alike.  It refuses four shapes that run right today, and differs from the
vector twin, which accepts a container beside its element when the callee does not
disturb it.

**N2 — refuse when the callee writes the outer whole, anywhere in its body.**  One fact a
parameter, and the fact exists (`a15`, `a16`).  It refuses `a07`, which runs right today
and which the frame accepts.

**N3 — the frame's rule seen through the call**: the call is refused exactly when the
callee's body would be refused had it bound the inner link itself.  One rule, not two;
every row answers as the frame does.  It needs a fact for each ordered PAIR of `&`
parameters, computed when the callee is compiled.  A callee the call cannot see has
none, and the pair is refused there — `a10` is the one shape that runs right today and
would stop.  That is rule owed 7.

**N4 — C14's meaning for a node**: the ended subtree lives on as a removed object until
the link's scope ends, and nothing is refused.  A node is stored out of line, so a link's
address stays good while the subtree is not released.  **Not validated**: there is no
move to write it by hand with, and across a call the callee releases inside, so it needs
a second form of the callee or run time.  It also drops the refusal the frame gives
today (`b04`), and COMPATIBILITY.md lets an error be dropped later and never added back.

**What exists in real code.**  5,037 `.loft` files — the self-hosted compiler, `lib/`,
`default/`, `tests/`, the core libraries, the suite: 68 functions with two or more `&`
parameters and 1,185 calls to them.  22 sites hand the same place twice, each a test of
`(B-Ref-Alias)`; 6 hand nested places, each a vector beside its element in the suite's
attic; none is a tree, and none is outside a test.  A `&` parameter that is only read is
an error (`a02`), so both of a nested pair are always written; the lift of a child into
its parent's place takes the child as a plain parameter and runs (`a02b`).

**Ruled (owner, 2026-12-03): N2** — a call that hands two `&` parameters one place
inside the other is refused when the callee writes the outer whole, anywhere in its
body or in what it calls; a callee the call cannot see is taken to do so.  The owner's
measure for a question at this depth: the rule has to read as logical, no more.  N2
costs two shapes that run right today and that no code outside these probes has (`a07`,
`a10`: their expectation is now the refusal).  D14 and D16 are holes in the same
refusal.  The guards: `nested/a04`, `a07`, `a09`–`a13` refused; `a01`, `a03`, `a06`,
`a08` to keep running.  Not built:
[README.md § C15](README.md#c15--two--arguments-one-inside-the-other-ruled).

## Gaps — refusals the rules do not give

| ID | Refused | Taken | Message |
|---|---|---|---|
| G1 | a link to anything BELOW a nullable record field stored in line: `cur = &b.root.right` (`k18`), two below (`k22`), `e = &x.a.n` (`k31`), `inc(x.a.n)` (`k29`), and the re-point `cur = &h.head; cur = &cur.next` (32 matrix cells) | the same paths through a non-null field (`k20`, `k30`), through a child (`k32`), through a view bound first (`k21`), and `set(b.root.right, 2)` with a `&Tree?` parameter (`k19`) | *"`&` requires an addressable operand … not a temporary"*, for a struct field |
| G2 | a keyed element's field handed to a `&` parameter: `w(b.by["x"].head)` (25 cells) | a local link to the same field at depth 0 | *"Cannot pass a literal or expression to a '&' parameter — assign to a variable first"* |
| G3 | by rule: a whole write through a local link bound to a variable and re-pointed into a field (`k16`).  The implementation refuses the same for a holder's field, calling it *"a variable"* (4 matrix cells, `holder.link.0.fill`) | the `&` parameter does exactly this from a variable and from a holder's field (`a02v`, `k05`, `k15`) | names the cure |
| G4 | `slot = &slot.next` in a generic function (D8) | the concrete function | *"addressable operand"* |

At depth 0 the local link to a holder's field is P2-D7's cell with worse symptoms than P2
measured: `cur = &h.head; cur = L { v: 9 }` allocates until the memory limit (5 cells,
`k06`), `cur = null` is dropped, and the keyed element's unlink crashes.

## The lint, the checker and the messages

- **`walk-or-write` cannot see a list.**  The lint fires on a walk that drops a SIBLING
  subtree (`lint/w1`).  A list node has no sibling, so the commonest slip on the commonest
  recursive shape is silent: `while slot.next != null { slot = slot.next; }` turns
  `0,1,2,3` into `0,3` through a parameter and through a local link (`w2`, `w3`).
  DIAGNOSTICS.md states the exception; the three user docs do not ([§ The docs
  check](#the-docs-check)).  No structural test separates the slip from the drain idiom
  (`while slot != null { slot = slot.next; n += 1; }`), which is a correct program.
- **The store records miss D3** (`k28` frees a store twice at run time; the checker reads
  clean) and D2's double free (`q16`), and lost D8 between builds.  They report D6 and D7.
- **Messages that name the wrong thing**: a tree's null write is described as a vector
  removal — *"a removal renumbers the remaining elements … Pass the INDEX instead"* (`r05`,
  `r06`, `r08e`, `r08f`); a child path is *"the element handed to parameter 1 … guard the
  index (`if i < len(v)`)"* (`k32`, `r08k`); a closure is `__lambda_main_0` (`r06`); a
  keyed collection's removal *"renumbers the remaining elements … Pass the INDEX
  instead"* (`element-link/c10g`, `c10i`); a local vector's append is *"cannot give `v`
  a new value … `e` names an element of the value `v` held before"* (`c1a`).
- **`view-copied` is advice where a write is lost.**  `e = v[1]; v += […]; e.n = 20`
  drops the write and says so as advice (`element-link/c7a`), and the advice is given
  only when a write follows the copy — the one case in which ignoring it gives a wrong
  result, which is the test DIAGNOSTICS.md § Diagnostic tiers sets for a `warning`.
- **`main` and `tuxedo-loft2` differ on a keyed removal**: `main` runs a removal under a
  live link or parameter (`c10g` right, `c10i` loses the write silently);
  `tuxedo-loft2` refuses both.

## The docs check

| Claim | Where | Probe | Class |
|---|---|---|---|
| a `&Tree?` parameter takes a field and writes it; `take_min(t.right)` | F21, LOFT_DECLARATIONS, `00-vs-rust` § 15 | `a01`, `a03` | holds |
| `slot = &slot.left` steps, `slot = slot.right` unlinks | the same three | `a01`–`a12` | holds |
| a field link bound to a local can be handed on the same way | F21 | `a09`, `library/` | holds from a child field; refused or wrong from a root (D1, G1, G3) — *missing* |
| in a loop, a walk without the `&` warns (`walk-or-write`) | F21, LOFT_DECLARATIONS, `00-vs-rust` | `lint/w1`–`w3` | **wrong** for a list; DIAGNOSTICS.md is right |
| `b = &c` re-points and leaves the old source untouched | LOFT_DECLARATIONS | `b02`, `k17` | holds for a field; **wrong** for a variable (D1) |
| the operand of `&` is a variable, a struct field, a vector element or a `-> &T` call; `v[i]` and `s.field` pass directly to a `&` parameter | LOFT_DECLARATIONS, the `loft-write` skill | `k18`, `k29`, `k31`, `helem.param` | **wrong** below a nullable record field and for a keyed element's field (G1, G2) |
| an `S?` field stored in line answers as a child does; the layout is not observable | `(B-OutOfLine)` | the matrix, `alias/` | **wrong** in five ways ([§ Design notes](#design-notes)) |
| a whole write through a `&` parameter is made when the callee makes it | `(B-OutOfLine)` | `q01`–`q08` | holds for a child; *missing* for every other place, where the implementation has two answers (D5) |
| *missing:* the 10,000-frame limit of the recursive form; that a `&` parameter is not live for a record stored in line; that two `&` arguments may not nest | | `c05d`, `q03`, `r08` | missing |

No doc was edited: the catalogue issue and the user docs are the builder's to change with
the fixes.

## Design notes

**1. A cursor has one meaning and three implementations, and the layout picks.**  The
rules give one sentence: a `&S?` names a place, reads see the place, a whole write is the
place's write, a re-point moves the link and touches nothing.  Measured, the place is one
of three things:

| The place | What the link holds | Where it is right |
|---|---|---|
| a child field, out of line | the slot | everywhere: 200 of 200 cells |
| a variable | the variable's slot | a `&` parameter, directly called; a local link until its first re-point (D1) |
| a record stored in line | a `&` parameter: a temporary, stored back at return.  A local link: the payload's address, past the tag | a direct call that nobody observes from a second path |

and the five ways the layout shows through are: what `&` can name at all (G1, G2); when a
write lands (D5); whether a function value can carry the link (D2); whether a link can
walk away from where it was bound (D1, G3); and a loop's second turn (D3).
`(B-OutOfLine)`'s refusal clause — a link bound to a variable and then to a field *"has no
one place such a write could land in"* — is the rule conceding the second row: the `&`
parameter lands that very write (`a02v`, `k15`), so the place exists; what does not exist
is a local link that remembers which kind of place it stands on.  A user meets this as two
spellings of one cursor with different powers: the parameter that works from a root and
the local link that does not, with a rule that says they are the same.

This continues P2's third note (a place's kind is recorded per function and absent from
the place), and P3 adds the measurements that make it more than a function-value defect:
the kind is also missing from a LOCAL link, and the in-line record has no link form at
all.  **Proposed, in rising cost** (none built here):

1. **The link matrix as a gate**, beside the return matrix and the place matrix.  It is
   generated, its answers come from a list model, and the interpreter runs its 600 cells
   in 1 min 44 s on the debug build.
2. **Four rule sentences**, each a choice the owner makes before anything is built
   ([§ Rules owed](#rules-owed)).
3. **The build**, for the builder's stream to size: a link's value carries the kind of
   place it names — variable slot, child slot, tagged in-line slot, and an ELEMENT as
   its container's place and an index ([§ A link to an
   element](#a-link-to-an-element--what-the-programmer-means-and-what-can-be-built)) — at run time, so a
   re-point may change it and a function value needs no definition to read it from; and an
   in-line record handed to a `&` parameter is handed as its address in the holder's store
   and not as a temporary.  **Assumed, not measured:** that the cell a slot-place call
   returns today (`SLOT_FIELD_BIT`, `src/keys.rs`) can carry a third kind; why the
   store-back temporary was chosen (a whole write builds its record in a store of its own,
   and an in-line field has none — read from the comment at the call site, not from the
   history); what the tag costs a call that passes a bare address today.

**2. The step and the unlink differ by one character, and nothing can guard the list.**
`slot = &slot.next` walks; `slot = slot.next` removes a node.  Rust tells them apart by
type; loft chose the `&` at the bind and a lint.  The lint's test — a sibling subtree is
dropped — is exact for a tree and empty for a list, and no test on a list separates the
slip from the drain.  That is a limit of the chosen spelling, not a defect of the lint.
What is owed is the docs: three of them promise the warning without the exception.

## The first design note, investigated: where a link keeps the kind of its place

Rules owed 3, 4 and 5 are one decision.  The same cursor, bound at three places:

```loft
cur = &l.next;    // a child field: every walker, every depth, every operation
cur = &head;      // a variable: the first `cur = &cur.next` writes `head` (D1); a whole
                  // write after it is refused by rule (G3) — a `&` parameter makes it
cur = &h.head;    // a holder's field: a whole write is lost or runs out of memory; a
                  // `&` parameter works when called by name and loses it through a
                  // function value (D2)
```

**The mechanism, read from the emitted code** (`loft introspect`, both forms of one
program; [probes/p3-field-links/kind/](probes/p3-field-links/kind/) holds the programs and
the four of the timing below):

- A **`&` parameter** carries the kind of its place at RUN time: it points at a cell, and
  the cell holds a variable's view or a field's address under a tag (`OpSlotTag`,
  `SLOT_FIELD_BIT` in `src/keys.rs`).  A re-point rewrites the cell, tag and all.
- A **local link** has its kind fixed at COMPILE time: a companion variable holds the
  field's address (`_slot_cur_N = OpGetField(…)`), every whole write is emitted as that
  field's write, and no tag exists.  It cannot go from a variable to a field because the
  kind would change along the path.
- A **record stored in line** has neither: the call site copies it in and stores it back
  (D5, D10).  The comment at the site gives the reason — the slot holds a record pointer
  *"which no `&S?` link can name"*.

The matrix agrees to the cell: of the 171 root cells that fail, 167 are at a local link
or at a holder's in-line field, and the 4 left are D3, a defect inside the tagged cell's
own path.  Where the kind travels in the value, a function value and a lambda are right
too (a child start: 0 of 200; a variable start: D3's cell only).

**Four ways to close it**, each probed at its premise:

| | The alternative | Measured | Where it stops |
|---|---|---|---|
| A | **State the layout.**  The rules list the exceptions and the compiler refuses what it cannot do: a re-point of a link bound to a variable, a local link to a holder's field, an in-line record handed to `&` through a function value.  The taught idiom is a cursor that starts at a child (a head node) or a `&` parameter called by name | the idiom holds: 200 of 200 cells from a child; 48 of 50 from a variable or a holder through a parameter called by name (the two are D3).  Existing code that would be refused: 17 re-points of a variable-bound link, all in 6 programs that test that rule; no local link to a holder's field; 16 function types taking a `&Record`, in 4 suite cells | `(B-Ref-Uniform)` and `(B-OutOfLine)`'s *"not observable"* each take an exception, and the first spelling a programmer writes — `cur = &head` — is the refused one |
| B | **One layout.**  A field whose type lies on a size cycle is stored out of line wherever it sits, so `h.head` is a child slot | 5 such fields in the corpus, all suite cells | a VARIABLE is still no slot (D1, G3 stay), and a non-null record field and a record element stay in line (D2's `q16`, D5's non-null rows): it closes the holder rows for `L?` and nothing else |
| C | **The kind at compile time**, for a parameter as for a local link: one callee body per kind of place | — | no static kind exists for the commonest program: in `cur = L { v: x }; cur = &cur.next;` from a variable the link is variable-kind on the first turn and field-kind after.  That is `(B-OutOfLine)`'s refusal clause, restated; and a function value has no body to pick |
| D | **The kind at run time, for every link.**  A local link is the cell a parameter already is, and the cell learns the in-line kinds | the parameter is this construction for two kinds, and right in every root cell but D3's.  Cost at the ship tier, a hundred million steps down a list (medians of seven runs): a plain view 341 ms, a local link 325 ms, a parameter from a child 260 ms, a parameter from a variable 696 ms.  The factor two is not the variable: the same walk from a variable holding a COPY of the list takes 290 ms.  It belongs to the tagged walk over a list built by front pushes; cause not found | **assumed**: that the cell's word has room for two more kinds (bits 29 to 31 of the position are taken); that an in-line nullable slot can be written through a link at all, which is the reason the store-back was built; D3 lies in this path and comes first |

**Counted over** 5,975 programs (the suite, `tests/`, `lib/`, `default/`, `doc/`) by a
text scan, not by the compiler: 57 hold a recursive struct.  A local clone of the core
libraries (46 programs) holds no link to a variable, no re-point and no `&T?` parameter.
The consumer applications were not read.

**The reading, first.**  C is not available and B is partial, so the choice looked like
stating the layout (A) or hiding it behind a run-time kind (D), and D was recommended.

**The owner's objection (2026-12-03): a run-time kind blocks optimisation.**  The emitted
C bears it out.  The body of `walk(slot: &L?)`, one turn of its loop
(`--native-emit`, `kind/m4`):

```c
t2 = (uint8_t) (loft_slot_read(cx, *v0_slot).store_nr == 0xFFFF);          /* slot != null */
t4 = loft_get_int(cx, loft_slot_read(cx, *v0_slot), 0);                     /* slot.v       */
v2__slot_slot_1 = loft_slot_tag(cx, loft_field(cx, loft_slot_read(cx, *v0_slot), 8));
```

Three reads of the cell, each a test of the tag and a load of the child it names, where a
local link holds one cached view.  (Whether the C compiler merges the three was not
checked; the times above say it does not always matter and once matters by a factor two.)
The recommendation is therefore withdrawn, and the alternative that the first reading
missed is the fifth: it ruled out a compile-time kind in the LINK and never asked for a
compile-time shape of the PLACE.

**E — every place a link can name has one shape per type, chosen at compile time.**
Then a link has one kind, the callee needs no tag, and the tag the parameter carries
today can go.  By type:

| The link's type | Today | Under E | Evidence |
|---|---|---|---|
| `&T?`, `T` on a size cycle (a list or tree cursor) | a child field is a slot; a variable is a view, told apart by the run-time tag; a holder's field is copied in and stored back | every place is a child slot.  A holder's field of such a type is stored out of line (alternative B, 5 fields in the corpus).  A VARIABLE whose link is taken, or that is handed to a `&T?` parameter, is given the field shape by the compiler — the head node a programmer writes by hand today.  Both are decided per variable and per field at compile time | the hand-written form is right in **500 of 500** cells, on the interpreter and on the C backend alike: 200 from a local head node, and 300 from a head node kept in a holder, in a keyed element and in a vector element (`link_matrix_headnode.py`), with every walker, a function value and a lambda included |
| `&Rec`, a record not on a cycle | a variable: the whole write SWAPS the variable's handle for a new record.  A record in line: copied in, stored back | the link is the record's address and a whole write is written INTO that record | the handle swap is itself a defect (D12 below): every other holder of the old handle is left behind.  Writing into the record has no second holder to miss |
| `&S?`, `S` not on a cycle | a variable: a handle or null.  A field: a tagged slot, copied in and stored back | the link is the slot's address; a linked variable takes the slot's shape | **assumed** — no hand-written form exists to probe |

What E costs: one small record for each root variable that is linked (the others keep
today's representation and today's optimisations — the price is paid by address-taken
variables only, known at compile time), and a copy where a handle is swapped today.
**Assumed, not measured:** that the tag has no second use that keeps it (the absent
exit of a `-> &T?` return shares the bit); the cost of writing a large record into place
against a handle swap; that a variable's shape can differ by whether it is linked without
showing in `(B-Copy)` or in a closure's capture.

**What E does not give: the element link of P3-C1.**  An address is ended by growth, so
with E alone the ruling refuses `q22`, as first recorded.  A position link needs the
container's place and an index — a second, wider link shape for elements, also fixed at
compile time where the argument is written `v[i]`, and a path for a nested one.  That is
its own decision and is left open.

### D12 — a whole write through `&Rec` to a variable swaps its handle (silent, store lifetime)

```loft
fn both(e: &Rec, a: Rec) -> text { e = Rec { n: 20, t: "TWO" }; "{a.t}:{a.n}" }
inside = both(r, r);             // "two:2" — `a` still reads the record `r` no longer is
```

`kind/r1`, both backends and both builds; a field write through the same pair is live
(`r3`: `two:20`).  With a closure that reads `r` the old record is freed under it: a
freed read on the interpreter, *"a store was freed twice"* on the C backend (`r2`,
which the store records report; they are silent on `r1`).
`(F-ParamHeap)` gives `TWO:20`, or `(B-Ref-Reshape)` refuses the call for the
reassignment — it does neither.  D7 is the same event on a `&S?`.

**Taken into the plan as C11** (the owner's direction, 2026-12-03; not built): E as the destination; A's refusals at once for
the silent rows, as before — D1's re-point, D2's function value, and D12's pair.  In
order: the link matrix as a gate; D3; the linked variable in field shape, with which D1,
G3 and the refusal clause of `(B-OutOfLine)` go and the parameter's tag becomes constant;
the write-into for `&Rec`, with which D5's and D10's non-null rows and D12 go; the
holder's field out of line; the tagged slot last.  The steps and the probes that guard
each: [README.md § C11](README.md#c11--one-shape-per-place-no-kind-at-run-time-the-owners-direction).

## Rules owed

1. **When does a write through a `&` parameter land?**  `(B-Ref-Read)` and
   `(B-OutOfLine)` say at the write; `(F-ParamRef)` calls the parameter *"the explicit
   write-back channel"* and names no moment; the implementation does both, by layout (D5).
   **Ruled (owner, 2026-12-03): at the write**
   ([§ The owner's ruling on D5](#the-owners-ruling-on-d5-and-what-it-reaches-2026-12-03)).
   Owed: the sentence in `(F-ParamRef)` and its `@C` entry.
2. **Two `&` arguments, one inside the other.**  `(B-Ref-Reshape)` names `f(v[i], v)`;
   the pair of two `&` places is not written, and the vector twin is already refused
   (D4).  Ruled: refused when the callee writes the outer whole —
   [README.md § C15](README.md#c15--two--arguments-one-inside-the-other-ruled).
3. **`(B-OutOfLine)`'s refusal clause.**  It names *"a whole variable"*; the
   implementation applies it to a holder's field under the same words, and the `&`
   parameter is exempt from it (G3).  It says which places it covers, or it goes when a
   link carries its kind.
4. **What `&` can name.**  `(B-Ref-Lvalue)` lists a variable, a field and an element with
   no exception; G1 and G2 are exceptions by layout.  They are fixed, or the rule lists
   them and `(B-OutOfLine)` drops *"not observable"*.
5. **A `&` parameter through a function value** — `(O-Opaque)` × `(F-ParamRef)` has no
   sentence and no cell; D2 is its first.
6. **Which events end a link to an element?**  `(B-Disturb)` lists GROWING, and with it
   an insert and a removal, for the reason that elements move.  Under the owner's
   direction (C13) a move is not an event for an element link — the link follows — and
   the events that remain are a reorder, a replacement of the container, an overwrite of
   the element and the removal of the element itself.  `(I-Position)` already says this
   of a walk; `(B-Disturb)`, `(B-Ref-Reshape)` and `(I-Item)` owe the same text.  What the
   last event means is C14
   ([README.md § C14](README.md#c14--a-link-whose-own-element-is-removed-ruled)).
7. **A callee the call cannot see.**  `(O-Opaque)` says what a caller assumes of a
   function value's RETURN; what it assumes of the DISTURBANCES is not written (D13).

## Features wanted

None.  Every idiom of the outside set has a loft spelling that the rules already define;
what fails is the spelling at a root.  Recorded so the next pass does not raise them: a
cursor stored in a struct field (an iterator that keeps its place) was not met in a
consumer, a library or an issue; the recursive `append(slot.next, v)` stops at 10,000
frames by design and its warning says so.

## What the batch did not cross

The link matrix on a two-child tree, on an enum variant's child, on a tuple member and on
a `vector<S?>` element; the matrix under `#width 32`, in a browser and through a library
(the hand probes ran there); `par` workers writing through a link from a root; a generator
holding a `&` PARAMETER across `yield`, where the store-back of D5 has no return to run
at; an element link into an `index` collection, under `par`, and under `#width 32` or in a
browser (the element-link series ran on the three native configurations of both builds); the hand probes on `main`'s C backend (the matrix ran there, the hand probes on the
interpreter only).  Owed from P0 as before: the rows in RULE_CROSSINGS.md and the slot
matrix, which follow the fixes and are the gathering stream's.
