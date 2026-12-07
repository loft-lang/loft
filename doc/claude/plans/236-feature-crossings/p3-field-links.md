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
- **Probes**: [probes/p3-field-links/](probes/p3-field-links/) — 363 programs in twelve series
  and a library,
  run by `LOFT=<binary> probes/p3-field-links/run_probes.sh probes/p3-field-links/<series>`,
  and the generated link matrix, `link_matrix.py`, 600 cells, with its three variants
  (`link_matrix_more.py`: more start places, a two-child node, a `#width 32` file) and two more
  configurations (`link_matrix_cfg.py`: through a library, in a browser).  A probe whose expectation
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
  ([§ A link to an element](p3-element-links.md#a-link-to-an-element--what-the-programmer-means-and-what-can-be-built)).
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
no key"*.  Both builds, the three configurations alike.  **Built (@C186):** the whole write
through the link keeps the key it sits under, as `c10m` does (P3-D32), and the link handed to
a callee that writes its `&` whole is refused.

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

### D17 — a whole write through a `&` enum parameter that gives or takes away the variant's fields (a store freed twice)

```loft
enum Sh { None, Circle { r: integer }, Sq { s: integer } }
fn set(slot: &Sh) { slot = Circle { r: 9 }; }
fn main() { l: Sh = None; set(l); println("{l}"); }    // Circle {r:9}, then "a store was freed twice"
```

| The place given | from no fields to fields | from fields to no fields | from fields to fields |
|---|---|---|---|
| a root variable | freed twice (`uncrossed/e01`); inside a function the program stops before it prints (`e05`) | freed twice (`e02`) | right (`e03`) |
| a holder's field | right (`e04a`) | freed twice (`e04b`) | right |
| the same write made on the place itself | right (`e06`) | right | right |

Both builds, both backends, exit code 1; the store records are silent on all of them.  It
is the commonest way to write an enum list — `fn push(slot: &Ls, x: integer)` appending
to a list that starts as `Nil` (`uncrossed/v02a`, `v02c`; a list that starts with a node
is right, `v02b`).  `(B-Ref-Uniform)` gives the answer of the last row.

### D18 — a library's `pub` record cannot be built into an optional slot from outside (a refusal the rule does not give)

```loft
// mlib.loft
pub struct P { pub x: integer, pub y: integer }
pub struct H { pub p: P?, pub n: integer }
// the program
use mlib::*;
struct Mine { p: P?, n: integer }
fn main() { m = Mine { n: 7, p: P { x: 9, y: 1 } }; }
// error: `__nullable<P>` is not `pub` in `mlib`, so it cannot be built outside that file
```

`(F-Visible)` gives the answer: a `pub` struct with every field `pub` is built by a
literal outside its file.  The refusal names a type the programmer never wrote and cannot
declare `pub`.  It is not about links — the matrix through a library met it in the eight
cells that write a literal into such a slot — and its boundary is:

| | Refused (`library/optional/`) | Taken |
|---|---|---|
| where the literal stands | a `P?` field of the program's OWN struct, in its literal and by a write (`o01`, `o02`); the library's struct (`o03`); a `vector<P?>` element, in the vector literal, appended and written (`o04`); a variant's field (`o05`) | a local, an argument, a result, a tuple member (`o07`) |
| how the value arrives | a literal | the same value through a variable first (`o06`) |
| what the library declares | a `pub` field of type `P?`, in a struct or a variant | `P?` only in a struct that is not `pub` (`o08`), in a signature, or nowhere |

Both builds, both import spellings, a file library and a package, a browser build and a
`#width 32` file; a compile error, so every backend.  No library in the local clone of the core libraries has a `pub` field of
an optional record today; the other published libraries were not read.

### D19 — under `par`, a write through a `&T?` slot parameter of a helper is not refused; the C backend writes the parent's data

```loft
fn cut(slot: &L?) { slot = null; }
fn work(a: L) -> integer { cut(a.next); if a.next == null { 1 } else { 0 } }
// for a in ls par(r = work(a), 2) { … }
// interpreter: panic, "Write to read-only store … (locked by: borrow_locked_for_light_worker)"
// --native:    1 1 1, and every list of `ls` is cut — the workers wrote and released the parent's records
```

THREADING.md's rule (@C93): any write reaching a worker parameter is refused, across
helpers.  It is, for every shape but this family's own:

| The helper's parameter, given the loop element or a context argument | Result |
|---|---|
| `l: L` (a field write), `l: &L`, `n: &integer`, `r: &Rec`, `v: &vector<Rec>`, `self: L`, two helpers deep | refused, the path named (`work → outer → inner writes captured …`); `uncrossed/p26` |
| `slot: &Rec?`, `k: &integer?` — an optional stored in line | refused: the record at the call site, as a write of the worker's own (the stored-back copy of D5), the integer in the helper (`p27`, `p28`) |
| **`slot: &L?` — a child slot of a type that holds itself** | **not refused**: a field write (`p22`), a whole write (`p23`), two helpers deep (`p24`), from a view (`p25`), through a link the worker bound (`p11`), a function value (`p12`), a link to a place return (`p15`) |

Seven probes, both builds: the interpreter stops in its run-time guard, `--native` and
`--ship` run, answer as if the write were allowed and leave the source changed
(`99,11,12,.` for `10,11,12,.`); the store records are silent.  The only backstop is a
run-time check one backend has.  The same writes made in the worker's own body — direct,
through a link, stepped, an unlink, on a place return — are refused (`p08`–`p10`,
`p13`, `p14`, `p16`–`p18`, `p21`), and reading through a link into shared data is right
(`p04`–`p07`, `p20`), as is writing a copy the worker made (`p19`).

## A link to an element — moved

What a link to an element means, the decision on growth, a link that follows its element
and a link whose own element is removed: [p3-element-links.md](p3-element-links.md).

## The next decision: two `&` arguments, one inside the other (2026-12-03)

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
   element](p3-element-links.md#a-link-to-an-element--what-the-programmer-means-and-what-can-be-built)) — at run time, so a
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
Investigated, with four alternatives: [§ The second design note,
investigated](#the-second-design-note-investigated-the-step-and-the-unlink).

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

**Taken into the plan as C18** (the owner's direction, 2026-12-03; not built): E as the destination; A's refusals at once for
the silent rows, as before — D1's re-point, D2's function value, and D12's pair.  In
order: the link matrix as a gate; D3; the linked variable in field shape, with which D1,
G3 and the refusal clause of `(B-OutOfLine)` go and the parameter's tag becomes constant;
the write-into for `&Rec`, with which D5's and D10's non-null rows and D12 go; the
holder's field out of line; the tagged slot last.  The steps and the probes that guard
each: [README.md § C18](README.md#c18--one-shape-per-place-no-kind-at-run-time-the-owners-direction).

## The second design note, investigated: the step and the unlink

`slot = &slot.next` walks; `slot = slot.next` removes a node.  On a tree the
`walk-or-write` lint tells a slip from an intention by the sibling that is dropped; a list
node has no sibling.  Sixteen probes (`probes/p3-field-links/step/`) and a census
(`step/step_census.py`), on both backends.

**The slip and the intended program are the same loop.**  Four slips, each one `&` short,
each silent, each deleting nodes:

| | Meant | The slip answers | The same loop, meant |
|---|---|---|---|
| `s1` walk to the last node | `0,10,20,30,40` | `0,40` | keep only the last node |
| `s2` insert in order | `0,10,20,25,30,40` | `0,25,30,40` | `m3`: remove the leading run below a bound |
| `s5` sum a list | the list kept | the list emptied | `m5`: a walk that consumes each node |
| `s6` walk to the end and append | `…,40,99` | `0,99` | replace the rest by one node |

**What exists.**  5,037 `.loft` files: 43 steps and 28 unlinks written through a link, 40
loops that move one — 31 that only step, 4 with both forms, 5 that only unlink — every
one in a test or the suite, none in a library or in the compiler written in loft.  An
intended unlink written as a call answers the same in every shape (`h3`, `h5`, `h7`,
`h8`, after a walk `h9`).  `slot#remove` is not taken on a link: the form exists for a
loop variable and a cursor (`x1`).

| | Alternative | Validated | Where it stops |
|---|---|---|---|
| S1 | the docs say it: the lint cannot guard a list | the three docs that promise the warning are named in § The docs check | all four slips stay silent |
| S2 | an advice on the two loops that are never the best spelling: a drain with nothing else in its body, which is `slot = null` (`m4`), and a loop whose condition reads the field its body unlinks through (`s1`) | no loop in the 5,037 files has either shape, so nothing new is reported on existing code | catches `s1` and `s6`; `s2` and `s5` — the search walk and the visiting walk, the common ones — stay silent |
| S3 | the warning on every unlink written in a loop through a link, a list included; an intended one is written as a call | the call form is right in five shapes on both backends | 9 of the 40 loops would warn, all intended, each to be rewritten; a helper is a convention, not a word of the language |
| S4 | removal gets its own word on a list link — `slot#remove`, the word a loop variable and a cursor already have — and `slot = slot.f` in a loop on a list then warns as it does on a tree | the meaning is the call form of S3 (five shapes); the compiler already knows a list node from a tree node (the lint's own exception); `#remove` is free on a link (`x1`) | a feature to build; a tree keeps `slot = slot.right`, since which child moves up has to be said; 9 loops rewritten, all in tests |

**Recommended: S4**, with S2 at once since it costs nothing and reports nothing on
existing code.  The slip is silent because a list gives the lint nothing to see; the
only cure that covers the common walks is for an intended removal to look different
from a step, and the language already has the word.  **Measured since:** `slot#remove`
on a link is the inline unlink, 9–13% under the call form over 3 million nodes.  **Ruled
(2026-12-07) one step further — the spelling refused everywhere, the word the removal — and
built as `@C192`**:
[§ C16](#c16--the-step-and-the-unlink-on-a-list-ruled-built).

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
   link carries its kind.  **Written 2026-12-05** with C18 step 3 (@C183): a linked local is
   a field, and the clause names the locals that keep their frame slot.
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

## The second batch: the list the first did not cross (2026-12-03)

Run on the same two builds.  **No new design question; one new defect (D17), and four
recorded classes reach further than their rows say.**

**The link matrix on three more start places** (`link_matrix_more.py starts`, 300 cells,
139 not ok, the interpreter and the C backend alike in every cell).  Not ok per 25 cells:

| start | link | param | fnvalue | lambda |
|---|---|---|---|---|
| `variant` — `wr.head`, an `L?` field of an enum variant held in a local | 18 refused, 1 runaway, 3 wrong | 1 wrong | 20 wrong | 20 wrong |
| `velemq` — `vs[0]`, an element of a `vector<L?>` | 18 refused, 1 runaway, 1 crash, 2 wrong | 1 wrong | 20 wrong | 20 wrong |
| `tuple` — `t.1.next`, a child field of a record that is a tuple member | 13 store faults | 0 | 0 | 0 |

The first two are `holder`'s row: a record stored in line, in two more places, so C18's
third shape has four homes and not two (a holder's field, a keyed element's field, a
variant's field, a `vector<L?>` element).  The third is `place`'s row (D6): the answer is
right and a store is then freed twice, after a re-point and a whole write.  A link to a
tuple member that is itself an `L?` is refused, with a message of its own.

**The matrix on a node with a second child** (`tree`, 600 cells) and **in a `#width 32`
file** (`w32`, 600 cells), on the interpreter and on the C backend: the same 171 cells as
the list, in all four runs.  On the two-child node every cell that is right keeps the
second child of each node the walk leaves and drops it with a node it removes.  The two
backends differ only in HOW four cells of one class fail — the whole write at depth 0
through a link to an in-line record (C18), `replace` and `unlink` from a holder's field and
from a keyed element's field:

| Run | `replace` | `unlink` |
|---|---|---|
| two-child node, interpreter | runs out of memory | a panic in the store |
| two-child node, C backend | runs out of memory | runs out of memory from the holder, a segmentation fault from the keyed element |
| 32-bit file, interpreter | the list unchanged (`1,2,3`) | a panic in the store |
| 32-bit file, C backend | a segmentation fault | a wrong list (`2,` for `2,3`) |

One defect with five faces, so a fix is checked on both backends and at both widths.

**By hand** (`uncrossed/`, 33 programs, three configurations and the store records):

| What | Probes | Result |
|---|---|---|
| `par`: a worker builds a tree from a root of its own through a `&` parameter, walks a local link, links elements of a vector and a hash | `p01`–`p03` | right on all three |
| a generator holding a `&` parameter across `yield` | `g01` | refused by rule, whatever place it is given, with the cure in the message; the store-back of D5 has no return to miss |
| an element link into an `index` collection | `i10a`–`i10n` | as the hash answers, cell for cell, with two differences: growth under a link is refused for an index where the hash admits it (`i10c`, `i10h`), and D11 reaches it (`i10j`: reachable by neither key) |
| a variant's child, walked by a local link and written whole | `v01a`–`v01d` | from a ROOT variable the write lands on the variable — D1, with no refusal where the struct twin has one (`v01b`: `0` for `--0`, silent); from a holder's field it is refused with a message that names the link as its own holder (`v01a`), where the `&` parameter runs (`c04b`, `v01d`) — G3's neighbour; a field write at the end of the walk is right (`v01c`) |
| a recursive enum as a list: append and remove through a `&` parameter | `v02a`–`v02f`, `v03` | right, but for the list that starts empty in a root variable: D17 |
| a whole write through a `&` enum parameter | `e01`–`e06` | D17 |
| the element-link and `uncrossed` series as `#width 32` files (interpreter) | 107 programs | each verdict as in the 64-bit file, but for two timing probes the 32-bit file refuses: a value that may be absent, stored into a non-null integer, is a warning at 64 bits and an error at 32 (`v[i].n = v[i].n + r` with an index not proved in range) — outside this family, for the presence pass |
| the hand probes on `main`, its three configurations | 253 programs | 172 right on all three, 73 not right and alike on all three, 8 differing in HOW: `alias/q12` is D9's answer disagreement, and seven are one recorded defect each, a panic on the interpreter and a wrong answer or a fault on the C backend (`q14`, `k28`, `a12`, `r01`, `r02`, `f7`, `s7`); no class the first batch did not have |

## The third batch: a library, a browser, and what `par` workers share (2026-12-03)

The three lines the second batch left.  **No new design question; two new defects (D18,
D19), neither in the link itself, and one more reach of C18.**

**The matrix through a library** (`link_matrix_cfg.py lib`): every type, `show`, `mk`, the
walker and the place return are `pub` items of a library file, the program imports them
with `use mlib::*`; a link walker and a lambda stay in the program.  The same cells as in
one file — 171 of 600, and 139 of 300 on the three start places of the second batch.
Eight cells change HOW they fail: a literal written whole through a link at depth 0 into
an in-line slot (`insert`, `replace` from a holder's field, a keyed element's field, a
variant's field and a `vector<L?>` element) is refused with D18's message where the
one-file form runs out of memory, crashes or answers wrong; the `fill` and `fill2` cells
of the same four starts, refused in one file for another reason, give D18's message too.
The interpreter and the C backend are alike in every cell, of both matrices.

**The matrix in a browser** (`link_matrix_cfg.py html`: each cell built with `--html` and
its page loaded in headless Chromium by `html_run.js`): the same 171 of 600 cells, each
failing as on the interpreter — 61 refused, 91 wrong answers, 19 that stop.  The three
start places of the second batch: the same 139 of 300, one cell changing how it fails (`velemq.link.0.replace`, a
crash on the interpreter and a wrong answer in the browser).

**A link under `par` into what the workers share** (`uncrossed/p04`–`p28`, 25 programs,
three configurations and the store records): the loop element and the context arguments
are the parent's, read-only by rule.  Eighteen are right — every read through a link, every
refusal of a write in the worker's body, a copy written.  Seven are D19.  In a browser
and as `#width 32` files each of the 25 answers the same; in the browser the seven run and
write the parent's data, as on the C backend.

**C18 through a place return** (`uncrossed/r01`–`r03`): a link bound to a place return
that names an IN-LINE `L?` field, then stepped, is not refused where the direct link
(`cur = &h.head; cur = &cur.next`) is: a store freed twice from a local holder, a corrupt
reference from a parameter, on all three configurations; the store records report both.
Without the step it reads right.  It is C18's refusal missed on one more road, and D6's
neighbour (there the field is a child and the fault needs a whole write).  The same in a
browser and at 32 bits.

## What is still not crossed

Of this family's list, nothing.  Not run: the two-child matrix through a library and in a
browser.  Owed from
P0 as before: the rows in RULE_CROSSINGS.md and the slot matrix, which follow the fixes
and are the gathering stream's.

## Open, by class (probe run 2026-12-05, 71 of 358 not ok)

`LOFT=target/release/loft CFGS=interp probes/p3-field-links/run_probes.sh <dir>` over each
probe directory; the link matrices are clean (`link_matrix.py` 600, `link_matrix_headnode.py`
300, `link_matrix_more.py starts` 300 and `tree` 600, none failing).  Each class is closed
by a compile-time rule or a compile-time refusal, never a run-time test.  An expectation is
re-read against P3-R1, P3-R2, C13, C14, C18 and @C181 before it counts as a defect.

| class | what | probes |
|---|---|---|
| ~~K5~~ | a record stored in line handed to `&` (C18 steps 4 and 6; P3-D2) — **closed 2026-12-05** (@C185): a whole write through `&R`, `&R?`, `&E`, `&E?` writes into the place, an empty nullable place is given a record first, nothing is stored back, a template's `&T` decides it per instance; P3-D9's write through a `&` scalar is seen by the value-record and hoist passes.  `q06` `q07` `q08` `q12` `q16` `r1` `r2` `x1` `x5` run; `q22` `q23` are refused as P3-R1 says; `q14` (a local a closure captures, given a new record through `&L?`) is refused by `(L-CapHeap)`: which record the capture shares after the call is a run-time fact; `x7`, `c2a` `c2c` `s6` are refused until K6.  Step 6's tagged-slot shape for a linked variable is not built: what it would let run (P3-G1) stays a refusal | `alias/q14` |
| K6 | a link to an element follows its element (P3-R2).  **An append in the link's frame built (@C191, P3-D38):** `c1a` `c8a` `s9` run (an index written after the bind is read from a copy taken at the bind).  **An add by literal key in the link's frame built (@C191, 2026-12-07):** `c10c` runs.  **A callee's growth built (@C193, C13 step 2, 2026-12-07):** `c2a` `c2c` `c2d` `c2e` `c2g` `c2h` `c11c` `s5` `s7` `x7` `alias/q22` `q24` and `f1` `f5` `f6` run — the call names the callee's *by index* form (@PLN239 P4 step 3), and a link open across a call that only appends is bound again after it.  Still refused: `c10h` (a key computed at run time) and `s6` (the callee rebinds its container), both owner calls.  **Keyed links built (@C186, P3-D30–D32):** `c10j` `c10o` `i10j` run; **a growth's reach built (@C189, P3-D35):** `c11a` and `follow/n1` run — the outer vector's growth leaves the inner one's record; `c11c` grows the inner vector too and stays K6's; `c7a` is not K6 — a plain bind copies `(B-Copy)`, its answer is `two:2` with `lost-write`; `step/s6` is C16's.  **Function values built (@C187, P3-D13):** `f2`–`f4` are refused as their calls by name are | `element-link/c10h` `s6`; `follow/u3` (P3-D39) |
| ~~K7~~ | an ancestor of a live link written null (P3-D14, P3-D16) — **closed 2026-12-05**: @C184 for the call, the whole write as a use, a link at any depth, the null of an owning local | `element-link/f7`–`f10`; `nested/a04` `a07` `a09`–`a13` `r01` `r02`; `soundness/r08*` `r09` |
| ~~tag leak~~ | **closed 2026-12-07**: `c01` runs; `c02` ran but warned on `cur += …` under `cur != null` — a compound assignment read its place with the declared `τ?` where the guard proved `τ` (any nullable record local, not only a link); now read as the guard proved (`(N-Guard)`, `compound/`) | `c01`, `c02`; `compound/` |
| ~~par read~~ | **closed** (re-measured 2026-12-07): `p07` runs on both backends | `uncrossed/p07` |
| ~~enum root~~ | **closed 2026-12-07**: a struct-enum local whose link steps into a variant's child lives in a head node (@C183), and `c is Neg` proves `c` present (`(N-Guard)`), so `&c.e` binds — `v01b` runs; a holder's dense field stored in line, then a child, is refused naming the cure (`v01a`; declared `Expr?` it runs, `enumroot/e15`) | `uncrossed/v01a` `v01b`; `enumroot/` |
| ~~the rest~~ | **closed**: the unlink slip is C16 (built, @C192), the walk-or-write lint on a list with it, and a library's types run (re-measured 2026-12-07).  A reorder through a function value in a walk is refused at compile time where the value holds one function (P3-D34, `follow/w9` runs) | `step/s1` `s2` `s5` `s6`; `lint/w2` `w3`; `library/use_lib` |

Found on the way (K7): a link below a SIBLING of the written field is refused too
(`b = &t.left.left; t.left.right = null`), at depth two as before and now at every depth — the
place of a link through child records is its root and a summed offset, which cannot tell two
subtrees of one child apart.  A refusal the rules do not give, in the safe direction; the
control `B-OutOfLine/a-link-below-a-sibling-of-a-written-field-runs` keeps the root's own
siblings apart.

Beside the table: a refused generic `&` of an open recursive field (`c = &s.head` in a
generic function) is followed by four more errors about `c` (P3-D8).  A linked local that is
returned runs (`cur = &l; cur = &cur.next; cur.v = 9; l`), and the tuple rows P3-D25, P3-D27
and P3-D28 are fixed (README.md § P3 defects), re-measured 2026-12-07.

## C16 — the step and the unlink on a list (ruled, built)

`slot = &slot.next` walks a list and `slot = slot.next` removes a node from it.  On a
tree the `walk-or-write` lint catches the slip by the sibling it drops; a list node has
none, so the commonest slip on the commonest recursive shape is silent — and it is the
same loop as a program someone means: a search walk one `&` short is "remove the leading
run", a sum one `&` short is "a walk that consumes"
([the four slips](p3-field-links.md#the-second-design-note-investigated-the-step-and-the-unlink)).

| | Alternative | Validated | Where it stops |
|---|---|---|---|
| S1 | the docs say the lint cannot guard a list | the three docs are named | every slip stays silent |
| S2 | an advice on two loops that are never the best spelling: an empty drain (it is `slot = null`) and a loop whose condition reads the field it unlinks through | neither shape occurs in 5,037 files | catches two of the four slips; the search walk and the visiting walk stay silent |
| S3 | the warning on every unlink in a loop, a list included; an intended one is written as a call | the call form is right in five shapes on both backends | 9 of 40 loops warn, all intended; a helper is a convention, not a word |
| S4 | `slot#remove` on a list link, the word a loop variable and a cursor have; then `slot = slot.f` in a loop on a list warns as on a tree | the meaning is S3's call form; the compiler already tells a list node from a tree node; the form is free on a link | a feature to build; a tree keeps `slot = slot.right`; 9 loops rewritten, all in tests |
| S5 | S4's word, and the spelling `slot = slot.next` through a link to a list REFUSED everywhere, in a loop or not | the same text on a plain local walks and on a link removes (`60 0,10,20,30,.` against `60 0,.`); 8 sites in 5 test programs, none in the libraries or games; the word is the inline unlink, 9–13% under the call form | a deliberate break; S2 and S3 fall away |

**Ruled (owner, 2026-12-07): S5** — *"forbid the `slot = slot.next` way of deletion and point to
the `#remove` there, that forces programmers to deliberately notate it."*  Built as `@C192`
([DESIGN_DECISIONS_OWNERSHIP.md](../../DESIGN_DECISIONS_OWNERSHIP.md#c192--on-a-list-a-removal-through-a-link-is-the-word-remove)):
a LIST node is a struct with one field of its own kind; `l#remove` parses as the unlink
`l = l.next`, so both backends keep one lowering; the refusal names both cures; a tree keeps
`slot = slot.right` and `#remove` on a tree link is refused, naming each write.

| Built | Its guard |
|---|---|
| `slot#remove` on a `&` parameter, a field link, a link to a whole local; generic; a node holding another record; twice; on an empty place | `remove/w01`–`w11`; the suite cell `iteration/I-Remove/a-remove-on-a-list-link-unlinks-the-node-it-names`; `step/h*`, `m*` rewritten with the word |
| `slot = slot.next` (and `slot.next.next`) through a link to a list refused | `remove/r01`–`r08`; `step/s1`, `s2`, `s5`, `s6`; `lint/w2`, `w3`; the cell `binding/B-OutOfLine/a-whole-write-of-a-list-link-from-its-own-path-is-refused` |
| what stays legal: a plain walk, a tree unlink, `l = null`, a literal, a field write, the step | `remove/a01`–`a07` |
| the 8 sites in 5 programs rewritten; `(I-Remove)`, `(B-OutOfLine)`, the docs and F21 | — |

**Found on the way:** a field link to a list node declared BELOW its users escaped the
refusal, the same root as three declaration-order defects met here — `cur = &l` with `l: L?`
refused, a stepped link written whole refused, `cur = &l.next; cur = null` writing nothing; all
four are fixed ([c4-declaration-order.md § Links into a list](c4-declaration-order.md#links-into-a-list)).
Fixed too: a link to a parameter re-points through a slot cell (the step wrote into the
parameter, silent); `#remove` and `@C192` reach a link to any whole variable; a stepped link's
field write is a write of its `&` root; and that write no longer ends the link, which refused
every tree insert through one (cells `B-OutOfLine/a-link-to-a-parameter-steps-…`, `I-Remove/a-remove-on-a-link-to-a-whole-…`, `I-Remove/an-unlink-through-…`, `B-Disturb/a-field-write-through-a-stepped-link-…`).  A by-value parameter's walk
`cur = cur.next` read after a free (`remove/a02` under `LOFT_POISON`) is fixed: the release waits
for the copy (`@FR-O-Detach`), and the records count a copy as a read of its source
(`F-ParamRebind/a-rebind-to-a-view-of-the-parameters-own-store-copies-before-the-release`); so is
its neighbour, the value's temporary owning or viewing as the parameter's type said rather than
as the value does (`…/a-rebind-value-read-from-the-parameter-is-owned-or-viewed-as-the-value-is`).
