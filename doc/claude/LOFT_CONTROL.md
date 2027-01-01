# Loft Control Flow and Variables

Conditionals, loops, `break`/`continue`, `return`, custom iterators, parallel blocks, `match`, slice patterns, `is`, and variables.  Part of the language reference: [LOFT.md](LOFT.md).

---

## Control flow

### If / else if / else

```
if condition {
    // ...
} else if other {
    // ...
} else {
    // ...
}
```

`if` can be used as an expression when both branches produce a value:
```
result = if x > 0 { x } else { -x }
```

Rules: [formal/operational.md](formal/operational.md) `(E-IfT)`; the condition is a truthiness position, `(E-Truthy)`.

### For loops

```
for item in collection {
    // item is each element
}
```

Ranges:
```
for i in 1..10 { }            // 1 to 9 (exclusive end)
for i in 1..=10 { }           // 1 to 10 (inclusive end)
for i in 0.. { }              // 0, 1, 2, … until the body breaks out (as Rust's `0..`)
```

An enum without fielded variants walks its variants in declaration order — the type is the
set of its values — and a range of variants walks that run of them:
```
for c in Color { }            // Red, Green, Blue
for c in Green.. { }          // Green, Blue — an open range ends at the last variant
for c in rev(Color) { }       // Blue, Green, Red
```
An enum whose variants carry fields is refused (`type_of(x).variants` lists their names), and
both ends of a range are variants of one enum.  `i as Color` is the variant numbered `i` from
1, `null` for an integer that numbers none; `c as integer` is the number back
([formal/iteration.md](formal/iteration.md) `(I-Enum)`, [formal/operators.md](formal/operators.md) `(Op-EnumNum)`).

Text iteration yields characters:
```
for c in some_text { }    // c: character
```

Filtered iteration:
```
for item in collection if item.active { }
```

Reverse iteration:
```
for i in rev(1..10) { }        // integer range in reverse (9, 8, 7, …, 1)
for x in rev(sorted_col) { }   // sorted / index collection in reverse key order
```

A walk with no use for the order:
```
for e in unordered(h) { }      // a hash without its key sort: every entry once, in an
                               // order loft chooses and keeps the same from run to run
```
A plain `for e in h` walks a hash in key order, which costs a sort of its entries each time
the walk starts.  `unordered(h)` skips the sort.  The order it gives is not promised (it is
not the insertion order once an entry has been removed), but it does not change between runs
of the same program.  On a vector, `sorted`, `index`, `spatial` or `trie` it changes nothing:
those walk in their own order without a sort.  A hash whose element type has another keyed
collection over it walks in key order even under `unordered`.  `unordered` on a range or a
text is refused: those already walk in their own order.

Inside a loop, the iteration variable supports several attributes using `#`:

| Attribute    | Meaning                                                                              |
|--------------|--------------------------------------------------------------------------------------|
| `v#index`    | For **text** and **text-slice** (`t[a..b]`) loops: byte offset of the **start** of the current character in `t`. |
|              | For **vector**, **slice** (`v[a..b]`), **`rev`**, and **sorted** loops: 0-based position of the current element in the collection; on a cursor typed `iterator<T[#index]>`, the position of the item last taken (`it#index` / `x#index`). |
|              | Not supported on **index** loops or unpositioned generators (compile error — use `#count` instead). |
| `v#after`    | For **text** loops, **text-slice** loops, and `iterator<character[#index]>` cursors (`it#after` / `c#after`): byte offset in `t` immediately **after** the current character.  (`#next` is no position: it is refused, naming `#after`.) |
| `v#count`    | Number of iterations completed so far (works on all collection types).               |
| `v#first`    | `true` for the first element only (works on all collection types).                   |
| `v#last`     | `true` for the last element only: a vector, a slice, a literal, a range, a text, a `sorted`, an `index`, or a cursor typed `iterator<T[#last]>`.  Computed when read, so a loop that never asks pays nothing; refused on a filtered loop or a `hash`, `spatial` or `trie`. |
| `v#remove`   | Remove the current element — in a plain or filtered loop over a vector, slice, or keyed collection, or via `it#remove` / `x#remove` on a mutable collection cursor (see below). |
|              | On a `&` link to a node of a linked list, in a loop or not: `slot#remove` removes the node the link names, and the link then names the node that followed.  The list spelling `slot = slot.next` is refused, since it differs from the step `slot = &slot.next` by one `&` ([LOFT_DECLARATIONS.md](LOFT_DECLARATIONS.md)). |

**A loop word is read, never written** (`(I-LoopWord)`): `v#index`, `v#count`, `v#first`,
`v#last` and a text loop's `v#after` take no `=`, no `&` argument and no `&` link — they are
the loop's own state.  Copy one into a local (`i = v#index`); to jump through a vector, walk it
with `while` and an index you keep.

**Collection type support matrix:**

| Attribute | `vector` / slice | `sorted` | `index` | `hash` / `spatial` / `trie` |
|-----------|------------------|----------|---------|-----------------------------|
| `#first`  | ✓                | ✓        | ✓       | ✓ (key order)               |
| `#count`  | ✓                | ✓        | ✓       | ✓                           |
| `#index`  | ✓ (0-based in `v`) | ✓ (0-based array position) | ✗ compile error | `hash`: ✓ (0-based in key order) |
| `#remove` | ✓                | ✓        | ✓       | ✓ (or `h[key] = null`)      |

**Gotcha — `#index` does not mean the same thing on text and vector.** On a text
loop `c#index` is a **byte offset** into the underlying UTF-8 (so it advances by
2–4 per non-ASCII character); on a vector or sorted loop `v#index` is a 0-based
**element position**.  Code that relies on `#index` being a counter — say
`if c#index == 5 { … }` — works on ASCII, then quietly stops working when an
emoji or accented letter is added.  When you want a 0-based character count
that matches vector semantics, use `c#count`; when you want byte offsets for
slicing (e.g. `txt[c#index..c#after]`), use `c#index`.

Text iteration example — `#index` and `#after` are consistent: `c#after == c#index + len(c)`,
with one exception.  A NUL character reports `len(c) == 0` (`character`'s null IS code
point 0, so the two are one value), while the walk still steps over its one byte — there
`c#after == c#index + 1`.  Slicing `txt[c#index..c#after]` stays correct either way; only
`len(c)` under-reports.  Guaranteeing forward progress is what stops a NUL from ending
the loop, or spinning it forever (loft#755).
```
// "Hi 😊!": H@0..1, i@1..2, ' '@2..3, '😊'@3..7, '!'@7..8
for c in "Hi 😊!" {
    // c#index = start byte of current character
    // c#after = first byte of the next character
}
```

`v#remove` removes the current element in a plain or filtered `for` loop (over a vector, a slice
`v[a..b]`, `rev(…)`, or a keyed collection):
```
for v in x if v % 3 != 0 {
    v#remove;
}
```

It removes exactly one element, releases what that element owned, and — when the
collection is one member of a [linked collection group](DATABASE_INDEXES.md#removing-one-entry-with-eremove-loft903)
— takes the element out of every member.  Removing while walking backwards
(`for e in rev(c)`) or over a slice (`for e in v[a..b]`, moving the slice's end back by one) is
equally safe: the cursor lands on the next element in the direction being walked.  The same holds
when elements are removed, inserted, or cleared through a helper or `&` link during a vector or
slice walk: the walk follows the element it gave last, while reordering (`sort`, `reverse`) under an
active walk is refused ([formal/iteration.md](formal/iteration.md) `(I-Position)`).

**Mutation guard:** Appending to a vector while iterating over it is a compile error:

```
for e in v { v += [4]; }  // ERROR: Cannot add elements to 'v' while it is being iterated
```

This protects a vector walk, which re-reads its length each step, against never ending.

Exceptions:
- `e#remove` is safe and allowed — it adjusts the iterator position after removal, so every
  element is still visited. A filter chooses WHICH elements to drop; it is not what makes
  removal legal, and `for e in v { e#remove; }` empties the vector visiting each element once.
- Field accesses are not blocked: `db.items += x` is allowed even if `db.items` is iterated via a local variable.
- A `sorted` or an `index` may be added to: its walk resumes by key (below), so a record added
  past the walk's place is given in its turn and one added behind it is not.
- A `hash`, a `spatial` or a `trie` may be added to: its walk does not give the new record.

**A walk over a `sorted` or an `index` resumes by key.**  Its place is the key it gave last, so
a write between two steps changes nothing it gives wrongly — whether the body makes it, a
function the body calls makes it, or another holder of a cursor over the collection does:

```
for p in db.by_name {
    if p.name == "b" { db.by_name["b"] = null; grow(db); }  // remove this record, add many
}
// gives every key once, in order: the ones `grow` added past "b" too
```

The next step gives the smallest key above the one given last (the largest below it, walking
`rev`); a key inserted past the walk's place is given in its turn, one inserted behind it is not,
a removed one is not.  A range `db.by_name["b".."m"]` ends at its bound by key.  A `hash`, a
`spatial` and a `trie` walk a snapshot taken when the loop starts: a record removed before the
walk reaches it is not visited, a record replaced at the same key (`h += [P { k, … }]`) yields the
updated record, and one added at a new key is not seen ([formal/iteration.md](formal/iteration.md)
`(I-Snapshot)`).

### While loops

<!-- from tests/comparisons/loops.loft -->
```loft
#ends "done() says so"
while !done() { step(); }  // while works

#ends "should_exit() breaks out"
while true {           // infinite until a break
    if should_exit() { break; }
    step();
}
```

Repeats as long as the condition holds — `while true { }` runs until something stops
it.  A `while` says what ends it on the line above, `#decreases <measure>` (checked),
`#ends "<what>"`, `#bound <rounds>` or `#endless "<why>"`, unless it steps one counter toward
a fixed bound every round, which the compiler proves ends
([LOFT_DECLARATIONS.md](LOFT_DECLARATIONS.md), `loop-without-end`, @C203).  A `for` over a bounded range carries its own end; `for i in 0.. { }` is the other
unbounded loop, counting up until the body breaks out (`for i in 1.. { if i * i > 50 {
first = i; break; } }` leaves `first` at 8). `break` and `continue` work inside a `while`
exactly as in a `for`.

A `while` has no loop VARIABLE, so it cannot be named by the labelled forms below:
there is no way to leave an outer `while` from inside an inner loop except a flag.
A labelled `x#break` does cross a `while` on its way out, so an inner `while`
nested in a `for x` can still leave that `for`.

### Break and continue

```
break
continue
```

Only valid inside a loop.

**Labelled break — `loop_var#break`.** To exit an *outer* loop from inside an inner
one, write `outerVar#break` using the loop variable's name.  This reuses the
`#attribute` syntax (see § Loop attributes — `#first`, `#count`, `#index`,
`#remove`) as a control-flow statement: `x#break` is not a property read but a
jump to just past the loop whose iterator is `x`.  A bare `break` always exits
the nearest enclosing loop.

```
for x in 1..5 {
    for y in 1..5 {
        if y > x       { break; }        // exits the inner y loop only
        if x * y >= 16 { x#break; }      // exits BOTH loops (jumps past x loop)
    }
}
```

**Gotcha (INC#18).** `x#break` looks like an attribute access but is a jump
instruction — it produces no value and cannot appear on the right of `=`.  The name
must be a real loop variable, or a cursor a loop walks (below, `c#break`): any other local is refused with a message naming the
loop variables that CAN be written (`n` is not a loop variable … write a plain `break`, or
`i#break`); guard `tests/parse_errors.rs`.

**Labelled continue — `loop_var#continue`.** Symmetric to `x#break`: use
`x#continue` from inside an inner loop to skip the remainder of the current
*outer* iteration (named by `x`).  Semantics: jump back to the top of the
`x` loop and advance it by one step, abandoning any remaining inner-loop
iterations and any code between the inner loop's closing `}` and the end
of the outer body.  A bare `continue` still targets only the innermost
loop.

**A loop has no `else` arm (@C213).**  `else` after a `for` or a `while` is refused: after a
statement `else` belongs to a store ([LOFT.md](LOFT.md) § A store that did not take).  A
search that can miss is a function answering `T?`, and the caller reads it through `??`:

```
fn first_adult(v: vector<User>) -> User? {
    for u in v { if u.age >= 18 { return u; } }
    null
}

name = (first_adult(users) ?? nobody).name;
```

A test for "nothing matched" is the same shape with a `boolean` answer, and a retry that
gives up is a flag the loop sets before its `break`.

### Return

```
return value
return           // for void functions
```

The last expression in a block (without a trailing `;`) is automatically returned.

`?? return` (C56): if the left side of `??` is null, return from the function
immediately with the right-hand value:
```
id = param(req, "id") ?? return bad_request("missing id");
val = lookup(id)       ?? return;    // void function: return nothing
```

`?? break` and `?? continue` do the same for the enclosing loop: on a null they leave it or
skip to its next turn, and otherwise the left side's value is bound, non-null:
```
for k in 0..len(v) {
  x = v[k] ?? continue;     // skip the holes
  s += x;
}
row = next_row(src) ?? break; // stop at the first absent row
```
A labelled jump (`i#break`, `i#continue`) is allowed there too.  Outside a loop each is
refused as the bare word is.

`?? exit(code)` and `?? panic("…")` do the same for the program: on a null it stops with that
status, or with the panic's report, and otherwise the value is bound — the shape a script
writes where a shell writes `|| exit 1`:
```
contract = version(manifest) ?? exit(1);     // no manifest version: status 1, nothing printed
```
A call that never returns is the only kind admitted there; `assert` returns, so it is a
default like any value and is refused by type.

Rules: [formal/calls.md](formal/calls.md) `(F-Return)`, `(F-Ret)` (the value returned is a fresh, independent value); `?? return`, `?? break`, `?? continue`, `?? exit(…)` and `?? panic(…)` are `(E-Coalesce)` with a jump in the fallback, which `(C-Never)` in [formal/types.md](formal/types.md) admits at any type — a call that never returns is such a jump.

### Custom iterators (I13)

Any struct or struct-enum with an `operator next(self: T) -> Item?` method can be used in a
`for` loop.  Returning `null` from `next` terminates the loop.  It is written `operator`,
not `fn`, like every method an operator form reaches (`@FR-Op-Mark`): a plain `fn next` is
an ordinary method, and a `for` over the type is refused naming it.

```
struct Counter { current: integer, limit: integer }
operator next(self: Counter) -> integer? {
    val = self.current;
    self.current = val + 1;
    if val >= self.limit { return null; }
    val
}

c = new_counter(5);
for x in c { }    // iterates 0, 1, 2, 3, 4
```

`Item` is any type: a scalar, a `text`, a struct, a collection, or an enum.  Whatever it
is, the loop ends on the null of THAT type and on nothing else — a `0`, an `""` and a
`false` are ordinary elements, and the loop yields them.

Declare the item `Item?`, not `Item`.  Both run, but a non-null SCALAR return warns when
`next` hands it `null`, because a scalar's null is a reserved value of its own range.

Inside the body the loop variable is typed as the non-null `Item`: the loop has already
ended by the time `next` answers null, so the body never binds one.

`#count` and `#first` work on every cursor.  `#index` and `#remove` are refused on an unpositioned
or non-collection generator, and work on cursors whose type keeps them (`iterator<T[#index]>`,
`iterator<T[#remove]>`; see below).

A cursor is a place: the loop steps `c` itself, so after `for x in c { }` it is where the loop
left it, and a function handed `c` inside the loop takes its items from the same stream (a
parameter typed `&iterator<T>` may also rebind the caller's cursor slot).
`c#next` takes one item — `x = c#next ?? break` in a `while` — on a type with `operator next` and
on a generator alike, and `#next` after a field or an element steps the cursor kept there
(`h.g#next`, `tasks[i]#next`).  `next(c)` and `c.next()` are refused, naming `c#next`: the step
has one spelling.  To walk a type with `operator next` without moving `c`, walk a copy:
`d = c; for x in d { }`.  A generator and a cursor made with `as` have no copy: `d = c` is a
second name for the one cursor, and a step through either moves both
([formal/coroutines.md](formal/coroutines.md) `(G-Hold)`).  A `const` cursor cannot be stepped
([formal/iteration.md](formal/iteration.md) `(I-Cursor)`).

Any source a `for` walks becomes a cursor with `as`: `args as iterator<text>`, `v[2..6] as
iterator<integer>`, `rev(v) as iterator<integer>`, `(0..20) as iterator<integer>` (`(a..=b)`,
`(a..)`, `rev(a..b)`, `rev(a..=b)`), `Color as iterator<Color>` (and `(Red..Blue) as
iterator<Color>`), `t as iterator<character>`, `t[1..6] as iterator<character>`, `c as
iterator<integer>` for a type with `operator next`.  The cursor
steps the same items in the same order as the loop would, and a handler handed it takes its
parts — a command line is one loop and a few small functions:

```grammar
it = arguments() as iterator<text[#count]>;
for a in it {
  if a == "--file" { file = it#next ?? panic("argument {it#count}: --file needs a name"); }
}
```

`peek(c)` (or `c.peek()`) answers the item the next step will give and leaves it in the cursor:
whoever steps next gets it, and `peek` at the end is `null`.  A cursor whose type keeps `#last`
answers `c#last`, and a loop over it `x#last` — both a peek, read where asked, so the source runs
one item early only where the type says so:

```grammar
it = arguments() as iterator<text[#last]>;
for a in it { if a#last { … } }
```

A keyed collection is a cursor over its records in key order — `db.by_name as iterator<P>` —
and, like its `for`, a cursor over a `sorted` or an `index` resumes by key when the collection
changes between two steps.  A generic over a cursor bounds on
`Steps` and names its item `C.Item`: `fn firsts<C: Steps>(c: C) -> iterator<C.Item>`.

`c#break` ends the loop that walks the cursor `c`.  Inside that loop it is `break`.  A function
handed `c` can write it too: the function returns at once, and the caller leaves its
`for x in c` right after the call — here at `3`, before the `<` that follows the call:

<!-- from loft-suite/rules/iteration/I-Break/a-break-ends-the-loop-walking-the-cursor.loft -->
```loft
fn stop_at(c: Cd, x: integer) { if x == 3 { c#break; } }
#test
fn test_a_callee_ends_the_callers_loop() {
  c = Cd { n: 5 };
  s = "";
  for x in c { s += " {x}"; stop_at(c, x); s += "<"; }
  assert(s == " 5< 4< 3" and c.n == 2, "callee: {s} | {c.n}");
}
```

The break passes through any depth of calls that hand `c` on.  Inside a package the compiler
works out which functions break; a `pub` function, a lambda and a function value say it in the
parameter's type, `g: iterator<T[#break]>`, and then break as any other.  It is refused where it
has no loop to end: a call that can break a cursor no loop around it walks, a cursor kept in a
field, and a breaking function whose parameter does not say so where it has to
([formal/iteration.md](formal/iteration.md) `(I-Break)`).

A cursor's type lists what it keeps after its element type,
`iterator<T[#count, #index, #last, #break, #remove]>`:
- `g#count` is the number of items taken from `g` by anyone — the loop, a handler, a copy, `next` —
  since it was made, and it is still there after the loop ends.  Inside the loop `x#count` stays the
  loop's own passes; the two differ when a handler takes items.
- `it#index` (and `x#index` in `for x in it`) on a cursor made with `as` from a positioned source
  (`vector`, slice `v[a..b]`, `rev(…)`, `text`, text slice `t[a..b]`) is the position in that source
  of the item last taken (`null` before the first take and after the end), and on a text cursor
  `it#after` (and `c#after`) is the byte offset right after that codepoint so `t[start..it#after]`
  slices a `peek`-terminated run cleanly; neither `peek(it)` nor `it#last` disturbs `it#index` or
  `it#after`.
- `it#remove` (and `x#remove` in `for x in it`) on a cursor made with `as` from a mutable collection
  (`vector`, slice, `sorted`, `index`, `hash`, `spatial`, `trie`) removes the item last taken
  immediately at that statement; local `c as iterator<T>` bindings infer `#remove` automatically on
  mutable collections, while helper parameters declare `iterator<T[#remove]>`.
- Stateful capabilities (`#count`, `#index`, `#remove`) are kept from where the cursor is made; a
  cursor keeping more passes where less is asked, and an existing cursor cannot invent one it was
  not made with ([formal/iteration.md](formal/iteration.md) `(I-Keep)`).

A program may also define `fn exhausted(self: T) -> boolean` for its own iterator type.  The
built-in `exhausted(gen)` answers only for a generator (`iterator<T>`, nullable included); for
any other type the call reaches the program's definition, or is refused when there is none.

Rules: [formal/iteration.md](formal/iteration.md) `(I-Next)`, `(I-Done)` — `next` is asked once per step and `null` is the end.

### Parallel blocks (A15)

`parallel { }` runs each top-level expression concurrently, and continues once every one
of them has finished:

```
parallel {
    task_a();
    task_b();
}
// continues after both arms complete
```

No trailing `;` is required after the closing `}`.

Each expression is one ARM, and each arm runs against its own read-only view of the
program's state.  So an arm may READ an enclosing local, and may declare and use locals of
its own, but it may not write enclosing state — assigning an enclosing local, mutating one
through a reference, and capturing a function parameter are all compile errors, not silent
no-ops.  Copy a parameter into a local first if an arm needs its value.

An arm's result is discarded.  When you need the answers back, use `for x in xs par(y =
f(x), n) { … }`, which delivers each worker's value to the loop body.

Every arm is running before any has to finish, so arms may wait on each other — a server arm
and the client arm that talks to it.  Both backends run them so (`@FR-C-Arms`, guard
`loft-suite/rules/concurrency/C-Arms/2568-parallel-arms-run-at-once.loft`); a build without
threads (WASI, a microcontroller, a C build without POSIX) runs them in order.

### Match expressions

Pattern matching dispatches on enum variants, scalar values, or struct types:

```
result = match direction {
    North | South => "vertical",
    East | West => "horizontal"
}
```

In every `match` a comma follows each arm; it may be left out after the last arm and after an arm
whose body is a `{ … }` block (`@FR-M-Sep`).

**Enum match:** each arm names a variant. All variants must be covered or a `_` wildcard
must be present. The `_` comes last: an arm written after it, or after any unguarded arm
that takes every value (a bare name, `x: _`, a tuple pattern of only names and `_`), is refused,
because it can never be selected. Or-patterns (`|`) combine variants into a single arm. Struct-enum arms
can destructure fields:

```
match shape {
    Circle { radius } if radius > 0.0 => PI * radius * radius,
    Circle { radius }                 => 0.0,
    Rect { width, height }            => width * height
}
```

`Rect { width: w, height }` binds `width` as `w` — a bare lowercase name after a field is a
binding under that name, even when a variable of that name is in scope (`@FR-P-Point`).  A
literal, a range or `_` in that position tests the field instead (`Circle { radius: 0 }`,
`Circle { radius: 1..4 }`).

**One arm for several variants.**  `|` and `,` both list the patterns of one arm — a
*multi-pattern arm* (`@FR-P-Multi`) — whether the variants bind fields or not:

```
match s {
    Circle { r } | Sphere { r } => r,     // or: Circle { r }, Sphere { r } => r
    North | South => 0,
    Pt => 0
}
```

Each pattern binds from its own variant, and the body runs for whichever one matched.  A name
every pattern binds takes the join of its types (`integer` and `u8` give `integer`); types with
no join are refused, naming the capture (`@FR-P-Alt-Same`).  A name only some patterns bind is
nullable in the body (`@FR-P-Alt-Diff`): `Circle { r } | Pt => r ?? 0`.  `null` may be one of them,
over any kind of value: `1 | null`, `Red | null`, `w: Circle { r } | null`.  A rename links fields
of different names into one variable: `Circle { r }, Rect { w: r, h } => r`.  A guard after the
last pattern applies to whichever one matched.  A multi-pattern arm takes enum variants and,
over a tuple subject, whole tuple patterns — so one arm covers both orders of a pair:

```
match (a, b) {
    (Circle { r }, Square { s }) | (Square { s }, Circle { r }) => r * 10.0 + s,
    _ => 0.0
}
```

Every value needs an arm (`@FR-M-Total`).  Arms that together name every value of a tuple's enum
and boolean positions need no `_`: `(A, _)` with `(B, _)` covers an `(E, integer)`, and a name takes
all its position can hold (`(Green, n) => …`).  A tuple they leave out is a compile error that names
it, and so is the missing half of a boolean; a number, a character or a text always needs a `_` or a
bare name as its last arm.  Where nothing is meant, say `_ => null` (the match is then nullable) or
`_ => {}`.  Only over a plain struct does a value left out still answer `null`, with advice at the
match that names it.

An alternative may also stand inside one tuple element — `(Circle { r } | Square { r }, k) =>
r + k` — and a plain-struct subject lists patterns the same way: `P { x: 0, y: v } | P { x: v,
y: 0 } => v` (a field's bare name, `y: v`, binds it).  A field's pattern lists alternatives the
same way as a tuple element's: `Box { s: Circle { r } | Square { r }, n } => r + n`.

**A pattern reads the same wherever it stands** (`@FR-P-Position`): in an arm, a field, a tuple
element, and a slice element before or after the `..`.

| written below the arm | takes |
|---|---|
| `Order { lines: [first, ..] }`, `([], _)`, `[[1, ..], ..]` | a slice pattern over a vector |
| `Rect { at: (0, y) }`, `((1, b), c)` | a tuple pattern over a tuple |
| `Order { n: count: 1..=9 }`, `[.., last: 7 \| 8]` | a name, then the test of the value it names |
| `Order { n: 10.. }`, `(..0, _)`, `[..3, x]` | a range with one open end; `[..rest]` and `[.., x]` stay the rest |
| `[(A \| B), ..]`, `(A \| B) => …` | alternatives grouped by parentheses |
| `Order { state: State::Paid }` | a variant named through its enum |

`w: A | B` names the value whichever alternative takes it.  Reading a field through `w` then
warns unless the body checks the variant first, for `w` may hold either.

One pattern binds a name once: `(x, x)` is refused, and two values are compared in a guard,
`(a, b) if a == b` (`@FR-P-Linear`).

**Bind a variant's fields or leave.**  A `match` is a value, and an arm that leaves — `return`,
`break`, `continue` — fits any type (`(C-Never)`), so one line takes a field out of the variant
you expect and leaves on any other.  It is loft's `let … else`, and the shape tree-walking code
needs most:

<!-- from tests/reference/match-bind-or-leave.loft -->
```loft
fn pair_sum(n: Node) -> integer? {
  r = match n { Pair { r } => r, _ => return null };
  l = match n { Pair { l } => l, _ => return null };
  l + r
}
```

For a nullable value the same is `x = lookup(k) ?? return null` (§ Return), and when the
variant's fields are only needed inside a block, `if n is Pair { l, r } { … }` (§ `is`).

`name:` before an arm's pattern binds the matched value itself, beside the pattern's own names —
`whole: Rect { w, h } => w * h + area(whole)` — and `other: _ => area(other)` is the catch-all that
binds it.  The name is a view of the subject, not a copy: a write through it reaches the subject.
A bare lowercase name at the arm root is not a binding; it is refused as a misspelled variant,
and the error names the `name: _` spelling.

Whether a destructured field is a **view of the subject** or a **copy** depends on the
field's type:

| payload type | writing through the binding |
|---|---|
| `text`, `vector`, and other heap values | updates the value being matched — a **view** |
| `integer`, `float`, `boolean` and other scalars | changes the binding only — a **copy** |

```
match e {
    Holder { items } => { items += "y"; }      // heap: `e`'s payload is now "…y"
    _ => { }
}

match n {
    Num { v } => { v += 9; }                   // scalar: `n` is unchanged
    _ => { }
}
```

The view rule holds for a `text` payload as well as a heap one (loft#673) and through
nested patterns (`Wrap { inner: Holder { items } }`).  To change a scalar payload, build
the variant again (`n = Num { v: 9 }`).  A whole new value takes a name of its own: `v = 9` is
refused.

A whole-value BIND is a third case and always copies — `b = e.items; b += "y"` leaves
`e` alone (@C86); the difference is that a pattern binding is not a bind, and you never
wrote the copy.  A subject that is a temporary (`match make_e() { … }`) has nothing to
write back to, so a write there updates only the arm's own view.

**Scalar match:** the subject is an integer, text, float, boolean, or character. Arms
are literal values, ranges, `null`, or `_`.  A range may leave one end open: `100..`, `..0`,
`..=0`; no range takes a `null`, and ranges that together name every number still need the `_`:

```
match score {
    null     => "absent",
    90..=100 => "A",
    80..90   => "B",
    ..0      => "below zero",
    1 | 2 | 3 => "low",
    _        => "other"
}
```

**Guard clauses:** any arm may have an `if` guard after the pattern. The guard is
evaluated when the pattern matches, with the arm's captures already bound, so it can
test them (`[a, _, _] if a > 10`, `(n, _, true) if n > 10`); if the guard is false,
matching falls through to the next arm. A guard may read the value being matched but not
change it: a guard that assigns it, or passes it to a function that changes it, is a compile
error, because the arms after it would test something else (`formal/matching.md` `(M-Fixed)`).
Change the value in the arm's body, after the tests, or match on a copy. The one arm that refuses a guard is a **cursor**
match arm, where the pattern advances the shared cursor before the guard could be tested
— put the test inside the arm body there. Guarded arms do **not** count toward exhaustiveness — because the guard
can fail at runtime, the compiler cannot guarantee the arm will handle that variant.
Even if every variant has a guarded arm, a wildcard `_ =>` or an unguarded arm covering
each variant is still required:
```
match color {
    Red if is_bright   => "bright red",
    Green if is_bright => "bright green",
    Blue               => "blue",
    _                  => "other"       // required — Red and Green guards may fail
}
```

**Arms that test a variant's fields** cover the variant together when they name every value of those
fields between them; that works for a field whose type is an enum or a `boolean`.  A value they
leave out is named in the error: `missing: Pin { c: Green }`.
```
match shape {
    Pin { c: Red }   => 1,
    Pin { c: Green } => 2,      // with the arm above, every `Pin`
    Dot              => 0
}
```

**JsonValue match:** the typed JSON tree returned by `json_parse(text)` is a
struct-enum, so pattern matching is the canonical way to dispatch on a parsed
JSON value.  Each arm names a variant; the destructured field exposes the
inner payload (`items` for `JArray`, `fields` for `JObject`, `value` for the
primitive variants).  A wildcard or `JNull` arm covers parse failures.
`match json_parse(raw) { … }` does the same without the variable.

```
v = json_parse(raw);
match v {
    JObject { fields } => for f in fields { handle(f.name, f.value) },
    JArray  { items }  => for vi in items { handle_element(vi) },
    JNumber { value }  => log_info("scalar number: {value}"),
    JNull              => log_warn("parse error: {json_errors()}"),
    _                  => log_warn("unsupported root kind")
}
```

**Match is an expression:** it produces a value that can be assigned or returned. All
arms must produce the same type (or void).

### Slice patterns (matching a vector)

A match arm can also describe the **shape of a vector**: how many elements it has, what sits
at the front or the back, and what lies in between. Each element you name becomes a variable
inside the arm.

```
match v {
    []           => "empty",
    [only]       => "one: {only}",
    [first, ..]  => "starts with {first}",
    _            => "other"
}
```

**A slice pattern matches the whole vector.** `[a, b, c]` matches a vector of exactly three
elements — not the first three of a longer one. Use `_` for an element you do not need, and a
literal to require a particular value:

```
match v {
    [a, _, c] => a + c,      // exactly 3 elements; the middle one is ignored
    [1, x]    => x,          // exactly 2, and the first must be 1
    _         => 0
}
```

An element takes what an arm takes: `[1 | 2, x]` asks for 1 or 2 first, and `[7..9]` is one
element from 7 up to, not including, 9. The same holds in a tuple pattern: `(1 | 2, "x" | "y")`,
`(10..20, s)`. An UPPER_CASE name is a constant and is compared: `LIMIT => …`, `[LIMIT, ..]`.

**`..` skips the middle.** Put it between the elements you care about, with a comma on each
side that has an element. The vector may be any length that leaves room for them:

```
match v {
    [first, .., last] => last - first,   // 2 or more elements
    _                 => 0
}
```

**`..name` also captures what it skipped**, as a `vector` you can return, index, or change:

```
match v {
    [head, ..tail] => len(tail),        // everything after the first
    _              => 0
}

match v {
    [first, ..mid, last] => len(mid),   // everything between the two ends
    _                    => 0
}
```

Order the arms from the most specific to the least: `[head, ..tail]` already matches every
vector with at least one element, so an arm below it that also starts with one element would
never be reached.  An arm below one that takes every vector — `_`, a name, or `[..rest]` — is refused.  Over a
`vector<T>?`, `[..rest]` takes every vector that is there, so one arm that takes the absent
vector (`null` or `_`) may still follow it.

**A slice pattern can fail, so a match on a vector ends with a catch-all — or with arms that
together cover every length.** One slice arm is never complete on its own, because some length
escapes it — except `[..rest]`, which takes every length.  The arms are complete when an exact arm covers each short length and a rest arm
every length from there on, each with plain element bindings and no guard — `[]` with
`[x, ..rest]` is the list recursion:

```
fn total(v: vector<integer>) -> integer {
  match v {
    [] => 0,
    [x, ..rest] => x + total(rest),
  }
}
```

Otherwise end with `_` or with a bare name, which binds the whole vector:

```
match v {
    [a, b] => a + b,
    whole  => len(whole)      // or `_ => 0`
}
```

Leaving both out is a compile error: *"match on vector is not exhaustive — a slice pattern can
fail (a length no arm matches); add a `_ =>` or a bare-binding final arm, or arms that together
cover every length (`[]` and `[x, ..rest]`)"*.

**What a binding gives you** depends on the element type, and follows the same view-or-copy
split as the rest of the language:

| element type | writing through the binding |
|---|---|
| a struct, or a nested `vector` | updates the element inside the matched vector — a **view** |
| `integer`, `float`, `boolean`, `character` | changes the binding only — a **copy** |
| `text` | changes the binding only — a **copy** |
| a `..name` rest, or a repetition's collected vector | a **fresh** vector, independent of the subject |

```
match ps { [p, ..] => { p.x = 99; }, _ => { } }   // struct element: ps[0].x is now 99
match ns { [n, ..] => { n += 76; },  _ => { } }   // scalar element: n is 77, ns is unchanged
```

Note the one place this differs from an enum arm: a `text` **payload** of a variant is a view
(above), but a `text` **element** of a vector is a copy. Mutating a captured `..rest` never
touches the vector it came from, which is what makes it safe to return.  A capture is never the
target of `=` (`(P-CapNoAssign)`): give a new value a name of its own; `+=` and a write to a
part are allowed.

A capture answers the value the pattern **matched**.  After the arm gives the place a new value,
it still reads the old one, and a write through it from there on does not reach the subject:

```
match b { Box { k } => { k.n = 9; b.k = Part { n: 50 }; k.n = 3; } }   // b.k.n is 50, not 3
```

**Element patterns.** Beyond a name, a `_` and a literal, an element of a struct-enum vector
can be matched by its variant, and a run of elements can be collected into one binding. This is
what lets a single arm describe the shape of a token sequence:

| form | matches |
|---|---|
| `Kw { word }` | an element of that variant, binding its field |
| `(A { n } \| B { m })` | either variant; a field only some branches bind is nullable, and null when a branch without it matched |
| `(x: Num)*` | zero or more `Num` elements, collected into `x` |
| `(x: Num)+` | one or more |
| `(x: Num)*(Comma)` | a run with a separator between items; the separator is not collected |
| `xs:integer*` | a plain scalar element type: every element matches, so this is a typed `..xs` — what follows it is read from the end, `[xs:integer*, last]` |
| `(Kw { k } Op { o })?` | an optional group — if absent, its captures read `null` |

```
match toks {
    [Kw { word }, ..rest]        => "keyword {word}, {len(rest)} more",
    [(x: Num)*, End { e }]       => "{len(x)} numbers then {e}",
    _                            => "no match"
}
```

A variant element may itself be matched deeper — `[Box { inner: Num { n } }, ..]` binds `n`.
A slice arm takes an `if` guard like any other arm.

An element written **after** a `..` takes the same forms as one before it — a name, `_`, a
literal or a variant pattern (`[Kw { word }, .., End { e }]` binds `e` from the last element;
guard `loft-suite/rules/matching/P-Rest/a-named-rest-leaves-room-for-the-fixed-elements-after-it.loft`).
A multi-pattern arm (`A { r }, B { r } => …`, § Match expressions) takes slice patterns too:
`[], [_] => "short"` (guard
`loft-suite/rules/matching/P-Multi/an-or-pattern-arm-links-its-bindings-over-a-vector-too.loft`);
a name only some of its patterns bind is nullable (guard
`tests/scripts/a-name-only-some-listed-patterns-bind-is-nullable.loft`).

### `is` variant check

The `is` operator tests whether an enum value is a specific variant:

<!-- from tests/reference/is-check.loft -->
```loft
d: Dir = North;
if d is North { hit = true; }       // true
assert(!(d is South));       // negation
```

A unit variant has no fields and so no capture list: the `{` after `d is North` always opens
the block, whatever the block starts with (`if d is North { hit = true; }`).

For struct-enums, `is` can also capture variant fields into local variables:

<!-- from tests/reference/is-check.loft -->
```loft
s = Circle { radius: 3.14 };
if s is Circle { radius } {
  area = PI * radius * radius;   // radius is in scope here
}
// radius is NOT in scope here
```

Multiple fields:
<!-- from tests/reference/is-check.loft -->
```loft
if shape is Rect { width, height } {
  area = width * height;
}
```

With else:
<!-- from tests/reference/is-check.loft -->
```loft
if shape is Circle { radius } {
  area = PI * radius * radius;
} else {
  area = 0.0;
}
```

In loops:
<!-- from tests/reference/is-check.loft -->
```loft
for item in shapes {
  if item is Circle { radius } {
    total += radius;
  }
}
```

The filter of a loop does the same for its body, in a comprehension too:
<!-- from tests/reference/is-check.loft -->
```loft
for item in shapes if item is Circle { radius } { total += radius; }
```

**`is not`, multi-variant `|`, and early-exit guard narrowing (`@FR-E-Is`, `@FR-N-Guard`):**
`is` accepts contextual `not` immediately after `is` (`s is not Circle`), `::`-qualified variant
names (`Shape::Circle`, `pkg::Variant`), and `|`-separated
variant alternations (`s is Dot | Pin`, `s is Ball { r } | Orb { r }` when every listed variant
binds the same field set with compatible types).  When `if s is not V { field } { … }` has no
`else` and its `then` arm diverges (`return`, `break`, `continue`, `panic` or `exit`), the captured
fields stay in scope for the rest of the enclosing block (`let … else` style), and `s` is
narrowed to `{V₁ … Vₖ}` (silencing `variant-field-unchecked` on fields shared across the proven
variants):

<!-- from tests/reference/is-check.loft -->
```loft
fn round_radius(s: Solid) -> float {
  if s is Dot | Pin {
    return 0.0;
  }
  if s is not Ball { r } | Orb { r } {
    return 0.0;
  }
  r
}
```

**`field: pattern` tests a field** with the patterns a `match` arm takes there — a value, a range,
`a | b`, `null`, a variant, a record, a list — and a field named alone is still bound:

<!-- from tests/reference/is-check.loft -->
```loft
unit = Circle { radius: 1.0 };
assert(unit is Circle { radius: 1.0 });           // the variant, and the value in it
assert(shape is not Rect { width: 0.0..1.0 });
if shape is Rect { width, height: 3.0..9.0 } {    // `width` bound, `height` tested
  area = width;
}
```

**A bound field stands in the rest of the condition** behind `and`, and in the body; a guard binds
for its arm:

<!-- from tests/reference/is-check.loft -->
```loft
if shape is Rect { width, height } and width > height { area = width * height; }
if shape is Rect { width } and unit is Circle { radius } { area += width * radius; }
```

Behind `or` or `??` the body would also run where the test did not hold, so a test that binds is
refused there, and one name bound by two tests is refused: nest the tests, or use a `match`.

A test without a field named alone is a `boolean` like any other, so it stands beside `and`,
`or` and `!`.  A name inside the pattern of a field (`is Box { s: Circle { r } }`) is refused: a
`match` binds it.

**Disambiguation:** `if s is Circle { radius } { body }` — the parser
uses lookahead to distinguish field capture `{ ident [, ident]* }` from
an if-body `{ statements }`.  If the `{` is followed by an identifier
then `,` or `}`, or a field is given a pattern, it is the list; otherwise it is the if-body, also
where that opens with a declaration (`{ n: integer = 3; … }`).  A capture binds each field
under its own name; to bind one under another name (`radius: r`), use `match` — `is Circle
{ radius: r }` is refused with that advice.  In a loop's filter the same reading leaves
`[for s in shapes if s is Circle { s }]` without a body, which is refused: write
`if (s is Circle) { s }`.

---

## Variables

Variables are declared implicitly on first assignment. Their type is inferred:

**A plain bind copies, whatever it reads.**  After `a = b` for struct-typed
variables the two do not alias (`b.v = 42` leaves `a.v` unchanged), and a
field or an element is no different: `e = v[i]` holds the record as it was
at the bind, so `e.f = x` leaves `v[i]` alone and a later write to `v[i]`
does not reach `e`.  To share, say so: `e = &v[i]` links the element
([LOFT_DECLARATIONS.md § References](LOFT_DECLARATIONS.md)).  Two things share
without a `&`: a `reference<T>` struct field, which is a pointer, and a
closure's capture of a struct or a collection
([LOFT_LITERALS.md § Closures](LOFT_LITERALS.md)).

**A `reference<T>` field may be nullable, and the `?` costs it nothing.**
`next: reference<Node>?` is the linked-list terminator: the field keeps the
pointer's own bytes and spells absence inside them, so it is the same size
and still shares.  A plain `Node?` field may point back at its own type too — a
list, a tree ([LOFT.md](LOFT.md)) — and holds a child of its own.  The two are
different types, not two spellings of one: `reference<Leaf>?` links, `Leaf?`
copies.
```
x = 42
name = "hello"
items = [1, 2, 3]
```

Variables may be explicitly initialized from expressions:
```
data = configuration as Program
```

Rules: [formal/binding.md](formal/binding.md) `(B-Copy)` (a plain bind copies), `(B-Ref-Alias)` (`&` links).
