# Loft Collections, Structs and Calls

Vectors, key-based collections, structs and record initialization, methods and call spellings, assertions, `sizeof` and random numbers.  Part of the language reference: [LOFT.md](LOFT.md).

---

## Vectors

```
v = [1, 2, 3]               // create with literal
v: vector<integer> = []     // empty vector with type annotation
buf: vector<single> = []    // empty vector of f32
v += [4]                    // append one element
v += [5, 6]                 // append multiple elements
for x in v { }             // iterate
v[i]                        // index; i>=len -> null, negative i counts from the end (see below)
v[start..end]               // slice range (end exclusive)
v[start..=end]              // slice range (end inclusive)
v[start..]                  // open-ended slice to end
v[..end]                    // open-start slice from 0 to end (exclusive)
[elem; 16]                  // repeat initializer: 16 copies of elem
[for n in 1..7 { n * 2 }]  // vector comprehension (builds [2, 4, 6, 8, 10, 12])
[for n in 1..10 if n % 2 == 0 { n }]  // comprehension with filter
```

**A vector can also be taken apart by `match`** — `[first, ..rest]`, `[a, .., z]` and the other
slice patterns are in [§ Slice patterns](LOFT_CONTROL.md#slice-patterns-matching-a-vector).

**The vector built-ins are stdlib methods on `vector`** — `reverse`, `reserve`, `insert`,
`sort`, `filter`, `map`, `reduce`: `reverse(v)` and `v.reverse()` are one call (as are
`filter(v, f)` / `v.filter(f)` and the rest), and a program defines its own `reverse` for its own types beside it
(`fn reverse(self: Roster)`), one definition per receiver type; one for `vector` itself is
refused, as for any stdlib method.  They are calls in every respect: `insert`'s index and
element are values before the vector grows, so `v.insert(0, v[1])` inserts the element that
was at index 1, and the element converts as any element store does (`2` into a
`vector<float>` is `2.0`; `300` into a `vector<u8>` is refused).  `sort` takes any element
with a `<` (`Ordered`): a struct defining `operator compare` sorts by it, stably, and a null sorts first.
`reduce` folds into any accumulator — a number, a `text`, a struct, a vector — and takes any
function value, a fn-ref variable or a capturing lambda included.  `map`, `filter` and `reduce`
also accept any keyed collection (`hash`, `sorted`, `index`, `trie`, `spatial`), where `map` and
`filter` return a `vector`, and an `iterator<T>` cursor, where they return a cursor (`(I-Map)`).

**Slices are iterators, and a vector wherever a vector is expected.**  `v[lo..hi]`
can be used in `for x in v[lo..hi] { … }` and wherever an iterator is accepted
without building anything; wherever a `vector<T>` is expected — a local
(`sub = v[lo..hi]`), a function argument (`f(v[lo..hi])`), a return, a struct
field's value, an element of a literal — it is the fresh vector that local
would hold, independent of `v`.  Only a KEYED range slice (`sorted`, `index`,
`trie`) stays a `for`-only iterator.

**A slice of read-only bytes is a view, and read-only itself.**  A `vector<u8>` that
came from `file_map` (or from a library's buffer) is read-only, and `sub = v[lo..hi]`
on it copies nothing: `sub` reads the same bytes in place, for as long as it is bound,
however `v` is rebound or dropped meanwhile.  Reading it is what reading any vector is.
Writing it (`sub[0] = 1`, `sub += [2]`) is refused with the message a write into the
mapping gets, and the cure is the same: bind it (`w = sub`), which copies, and write `w`.
An empty slice is an ordinary empty vector.

**Negative slice bounds count from the end (@P384).**  `v[2..-1]` is
"element 2 up to (not including) the last": on `[10, 20, 30, 40, 50]`
it yields `30, 40`.  `v[-2..]` yields the last two elements.  A
negative bound is shorthand for `len(v) + bound`, so `v[0..len(v) - 1]`
and `v[0..-1]` are the same slice.

**Scalar `v[i]` follows the same negative rule — mind the null-guard footgun.**
The full picture: `i ∈ [0, len)` → the element; `i ≥ len` → `null`; a **negative**
`i ∈ [-len, -1]` counts **from the end** (`v[-1]` is the last element, `v[-len]` the
first — the same rule as negative slice bounds above); `i < -len` → `null`.  Because a
negative index in range yields a real element, a *computed* index that can go negative
does **not** null-guard: `if v[i] { … }` and `v[i] ?? d` only catch `i ≥ len`, not a
`-1` "not-found" sentinel or a subtraction underflow.  Test `if i >= 0` first (or `?? d`
only after a `>= 0` check) when `i` may be negative.

**When `v[i]` reads as the element, and when as `τ?`.**  An index the compiler can trust
reads as the element type; any other index reads as `τ?`, because it may be out of range
(`formal/types.md` `(N-Index)`).  Trusted: a constant (`v[0]`, `v[-1]`), `len(v)` of the same
vector minus a constant, the variable of an active `for` loop,
the counter of a loop over the same vector (`for x in v { v[x#index] }`), an index a guard proves
(`if i < len(v)`, `assert(i < len(v))`, `if i >= len(v) { return … }`), and integer arithmetic
over those.  These need no `??`:

<!-- from tests/reference/vector-index.loft -->
```loft
v = [P { x: 1 }, P { x: 2 }, P { x: 3 }];
first = take(v[0]);                    // a constant
last = take(v[len(v) - 1]);            // len of the same vector, minus a constant
total = 0;
for j in 0..len(v) {
  total += take(v[j]);                 // the variable of a loop over 0..len(v)
}
i = 1;
mid = if i < len(v) { take(v[i]) } else { 0 };   // a guard that proves the bound
end = take(v[-1]);                     // a constant counted from the end
each = 0;
for p in v {
  each += take(v[p#index]);            // the counter of a loop over the same vector
}
```

Trust removes the `?` from the type, not the check: a trusted index that does overrun (`for j
in 0..10` over a shorter vector) still answers null at run time.  Not trusted: any other local
(`k = n - 1; v[k]`), a local holding a length (`n = len(v); v[n - 1]`: whether it still holds
the length would depend on every function a later call reaches — write `v[-1]` instead),
a bare length (`v[n]` is always past the end), and one vector's length or counter used on
another.  Discharge an untrusted read with `!` where an invariant guarantees the element, `?`
for the type's default, or `?? d` for a default you give:

<!-- from tests/reference/vector-index.loft -->
```loft
k = n - 1;
a = take(v[k]!);                       // present by an invariant: `!` halts when it is not
b = take(v[5]?);                       // out of range: the type's default, P { x: 0 }
c = (v[n] ?? P { x: 9 }).x;            // a default you give
```

**A bind of an element is a copy; `&` is the link.**  `tmp = v[j]` holds slot `j`'s record as
it was at the bind (`@C181`), so a write through `tmp` stays in `tmp`, and a later write to the
slot does not reach it.  The classic swap through a temp therefore swaps:

<!-- from tests/reference/vector-views.loft -->
```loft
tmp = v[j];     // a copy of slot j's record
v[j] = v[k];    // copies k's record into slot j
v[k] = tmp;     // and j's into slot k: the two records swap
```

The copy costs nothing where it cannot be observed: a bind that is only read, while nothing
writes its slot or reshapes its container, stays a view of the slot in the compiled program.

To write the slot, link it with `&`:

<!-- from tests/reference/vector-views.loft -->
```loft
c = &v[0];  c.n = 99;  v.remove(2);  // `&` writes the slot; the link is done before `v` changes
```

A link to `v[i]` may name no element — an index past the end — so its fields read as `τ?`.
Where the element must be there, say so with `!`: `c = &v[i]!` links it, halts if it is
absent, and reads `c`'s fields present after that (`for x in c.items` needs no `?? []`).

A plain bind keeps its own copy through any change to the container, so a write to it never
reaches the slot.  A write that nothing reads afterwards is reported (`lost-write`):

<!-- from tests/reference/vector-views.loft -->
```loft
c = v[0];  v.remove(2);  c.n = 99;   // a copy: the write stays in `c`
```

Overwriting a place keeps the place: `o.inner = Box{…}` writes into the place `o.inner`
already occupies, so a link to it (`w = &o.inner`) sees the new value and still writes through.
What the old value owned is released, though, so a link INTO it (`x = &o.inner.v[0]`) is
refused, as the changes below are.

**Write `&` and you get an error instead of a copy.**  `c = &v[0]` says *"I want a
live link"* — an ownership decision, not a hint — so loft will not quietly hand you a
copy.  Where it cannot honour the link, it refuses the program instead.  All five
things that end a place do this: removing from the container, growing it, writing a
KEY field through the reference, replacing the container itself, and overwriting a
record the reference points into.

```
error: cannot remove from `v` while `c` references an element of it — a removal
  renumbers the remaining elements, so a write through `c` would no longer reach
  the element it names. Move the removal after the last use of `c`, or bind
  without `&` to work on a copy
```

The same refusal covers a **call**: passing an element of a container and the
container itself to a function that removes from it (`shift(v[2], v)`) is rejected,
whether or not the parameter is spelled `&` — a struct parameter names the caller's
element either way, so the write would be lost either way.  Pass the INDEX instead
and read the element again after the removal:

<!-- from tests/reference/vector-views.loft -->
```loft
fn shift(idx: integer, all: &vector<Box>) { all.remove(0); all[idx - 1].n = 99; }
```

For a keyed collection the remedy is to re-insert rather than to reorder, because the
key write IS the thing that cannot be honoured — changing a key would leave the element
reachable by no key at all:

<!-- from tests/reference/vector-views-refused.loft -->
```loft
c = &s[30];  c.key = 5;      // refused
```

A keyed record moves by ASSIGNMENT under the new key, the old one removed.  The subscript of
an assignment names the key: a copy of the record is placed under it, with its key field set
to the subscript, whatever key the record carried (`Col-Assign`, loft#1716):

<!-- from tests/reference/vector-views.loft -->
```loft
s[5] = s[30];  s[30] = null; // the subscript names the key: a copy under 5, then 30 removed
```

**Why an error rather than some defined behaviour.**  loft may always drop an error
later, but never add one after the language freezes — so refusing keeps the door open.
If loft one day gains the machinery to honour these references properly, every program
that compiles today still compiles and the refused ones start working.  Had it shipped
the silent copy instead, that copy would be the contract forever.

Full rule + the reasoning:
[OWNERSHIP_MODEL.md § A view lasts as long as the thing it names](OWNERSHIP_MODEL.md#a-view-lasts-as-long-as-the-thing-it-names--and-loft-says-when-it-does-not).

**Empty vectors** require a type annotation so the compiler knows the element type.
Use `v: vector<T> = []` instead of the older `[for _ in 0..0 { default }]` pattern.

**All items of a list decide its type.** `[1, 2.5]` is a `vector<float>`, and one item that may be
absent makes the list a `vector<T?>`, whichever place it has: `[S { n: 1 }, null]` and
`[find(k), S { n: 1 }]` are both a `vector<S?>`. A type you write counts first: `v: vector<S> = [s, null]`
stays a `vector<S>`, and the `null` is warned about.

To remove elements while iterating, use `v#remove` inside a filtered loop (see [For loops](LOFT_CONTROL.md#for-loops)).

---

## Key-based collections (hash / index / sorted)

All three keyed collection types support single-element removal by assigning `null` to a subscript:

<!-- from tests/reference/keyed-collections.loft -->
```loft
h[key] = null;          // hash: remove element whose key field equals key
idx[nr, name] = null;   // index: remove element by compound key
s[key] = null;          // sorted: remove element by key field
```

Removing a key that is not present is a **no-op** (safe, no error).

`sorted` and `index` collections support forward and reverse iteration:
<!-- from tests/reference/keyed-collections.loft -->
```loft
for v in sorted_col { fwd += v.n; }         // forward — visits elements in key order
for v in rev(sorted_col) { bwd += v.n; }    // reverse — visits elements in reverse key order
```

Lookup also returns `null` when an element is absent:
<!-- from tests/reference/keyed-collections.loft -->
```loft
if h[key] { found = true; }
elem = idx[42, "foo"];    // null if not present
```

**All keyed-collection subscripting is by KEY, never by position (@C99).** On a
`sorted` / `index` / `hash`, `coll[k]` looks up the element whose key **equals**
`k` — not the element at position `k` — so `s[20]` finds key 20 and `s[1]`
returns `null` when there is no key 1 (it is not position 1). On an ordered
`sorted` / `spatial`, a **range** subscript is likewise key-addressed: `s[lo..hi]`
is a **key-range** query (`s[15..35]` selects the elements whose key is in
`[15, 35)`, not positions 15..35), and `spatial` uses the same form for proximity
(`xs[(x,y)..(x2,y2)]`). This is the same key-addressing as `s[k]` and
`s[k] = null` — it only *looks* like a vector's positional slice `v[1..3]`.
**Porting a positional `v[1..3]` to a sorted changes its meaning**; use the key
range you want, or iterate and count positions yourself.

**Gotcha (INC#2) — vector has a richer literal/build API than the keyed
collections.** All four collection types share `+=`, `for` iteration
(hash iterates via its internal ordered index, or without the sort as
`unordered(h)`), and subscript removal
(`h[key] = null`), but **comprehensions** (`[for x in c if p { … }]`)
produce only a `vector<T>`; there is no `sorted<T>` / `index<T>` / `hash<T>`
comprehension form — instead, build a vector literal and assign it to a
keyed-collection field, which does implicit conversion.  Inside a `for`
loop, `#index` is valid on vector and sorted but a compile error on index
collections.  When porting code between collection types, treat these gaps
as structural differences rather than bugs — they are intentional and not
planned to close.

**`spatial<T[x,y]>` / `spatial<T[x,y,z]>` (1–3 coordinate axes, @PLN48) is a
related keyed collection** backed by a Morton/Z-order radix tree.  It shares
`+=` append, `for` iteration (visited in the tree's natural Morton order —
no sort, unlike `hash`), `.len()`, and the full point subscript: `xs[x, y]`
reads the record at exactly that point (`null` when empty), `xs[x, y] = mob`
inserts-or-replaces, and `xs[x, y] = null` removes — the same three roles
`h[k]` has on a `hash`.  Note the point subscript takes the coordinates as
separate subscripts (`xs[3, 6]`), where the range forms below parenthesise
them.  Proximity queries use range-slice
syntax instead of new keywords or methods: `xs[(x1,y1)..(x2,y2)]` is the
bounding box and gives exactly what is inside it, while
`xs[(x,y)..]` and `xs[(x,y)..:n]` walk OUTWARD from that point, nearest
first — two cursors seeded either side of the query, so `..:n` answers `n`
records from any origin and a query past every record still answers its
neighbours.  The walk is
APPROXIMATE: it orders by Morton distance, which jumps at quadrant
boundaries, so a truly-near point can arrive a little late.  Reach for a
symmetric box, `xs[(x-r, y-r)..(x+r, y+r)]`, when the answer must be exact.
See [STDLIB.md § Keyed collections](STDLIB.md#keyed-collections-hash--index--sorted)
for the full syntax table.

**`trie<T[field]>` keys on ONE text field** and shares the same radix tree as
`spatial` — only the key oracle above it differs, so `spatial` is coordinates and
`trie` is bytes.  It shares `+=` append, `for` iteration (in key order, no sort),
`.len()`, and the exact subscript `t[key]` (`null` when absent — never a
neighbour).

What it offers that `sorted<T[text]>` cannot is the **prefix**:

```
for w in words["kerk"..]    { … }   // every key beginning with "kerk", in key order
for w in words["kerk"..:20] { … }   // the first 20 of them
```

The prefix IS the query.  A `sorted` range needs a successor string
(`words["kerk".."kerl"]`) that the caller has to construct, gets wrong at a byte
boundary, and which answers a key INTERVAL rather than a prefix — so `t[a..b]` is
refused, and it names `sorted` as the kind that answers an interval.  Key order is
BYTE order and the terminator sorts before any byte, which is why `kerk` precedes
`kerkstraat` precedes `kerkweg`.  Exactly one key field: a trie orders one key's
bytes, so several keys have no order to share (use `sorted<T[a, b]>` for that).

### Two collections over one element type are ONE record set

Declare two collections over the same element struct in one struct and you get **two routes to
a single set of records**, not two collections. Filling either fills both:

<!-- from tests/reference/two-collections.loft -->
```loft
struct Tile { k: integer, n: text }
struct Level { tiles: vector<Tile>, by_key: hash<Tile[k]> }
```

An append through one member is visible through the other:

<!-- from tests/reference/two-collections.loft -->
```loft
lvl = Level { };
lvl.tiles += [Tile { k: 7, n: "gate" }];
// len(lvl.by_key) is 1 — the hash is a VIEW of the same record
```

That is the point of the feature: the keyed view stays in step with the list with no code to
keep it in step, and it works whichever member you spell the insert through.

**When it happens — one line:** two or more collections over the same element type, in the same
struct **or struct-enum variant**, **at least one of them keyed** (`hash` / `sorted` / `index` /
`spatial` / `trie`). Field order does not matter, and neither does whether the vector's element
is nullable (`vector<Tile?>`). Two plain vectors over one element type are **independent** — a group needs a
keyed member.

**When you want them apart**, say so in the TYPES — there is no per-field opt-out:

| written this way | result |
|---|---|
| a second element **struct** (`vector<Chosen>` beside `hash<Tile[k]>`), fields identical | **independent** |
| the two collections in **different structs** | **independent** |
| both as **locals** rather than struct fields | **independent** |
| `type Chosen = Tile;` then `vector<Chosen>` | ⚠ **still one group** — an alias names the same type |

The second struct is the escape, and it costs a field copy to move between them:

<!-- from tests/reference/two-collections.loft -->
```loft
struct Chosen { k: integer, n: text }
fn to_chosen(t: Tile) -> Chosen { Chosen { k: t.k, n: t.n } }

struct Picks { by_key: hash<Tile[k]>, picked: vector<Chosen> }
```

⚠ **Nothing at the declaration tells you which you got** — a group that did not form looks
exactly like an empty one, so `len(view) == 0` is the symptom to recognise. Details, teardown
and the record-ownership rules: [DATABASE.md § Clearing one member of a linked group](DATABASE.md).

---

## Structs and record initialization

Named form (recommended; type is explicit, and `Point { x, y: 2.0 }` is field-init shorthand for
`Point { x: x, y: 2.0 }` whenever a local or parameter `x` is in scope — `@FR-E-Record`):
```
point = Point { x: 1.0, y: 2.0 }
point2 = Point { x, y: 2.0 }
```

Anonymous form (type is inferred from context; requires explicit `field: expr` pairs):
```
point = { x: 1.0, y: 2.0 }
```

Fields not specified get their `= expr` default, or the zero value for their type.
Nullable fields default to `null`. An enum field takes its enum's default, which is the first
variant (or the first one whose own fields have defaults, `(D-Enum)` in
[formal/types.md](formal/types.md)); the `omitted-field-zero` advice names it. Give the field
`= <variant>` for another one, or type it `E?` where the program must know that nothing was given.
Omitting a `reference<T>` field is a compile error: it has no default.

**A record with some fields changed is an UPDATE**: `d = Unit { hp: 0, ..u }` binds `d` to a copy
of `u` and then writes the named fields — exactly what `d = u; d.hp = 0;` does, in one expression.
`u` keeps its value (`(B-Copy)`, [formal/binding.md](formal/binding.md)) — except for a type
with a scope-end hook (`operator drop`): `d = u` MOVES such a value (`(H-Move)`), and so does the update,
so a later read of `u` is refused (`read-after-move`, `(H-Spent)`), and an update of a parameter
the caller still owns is refused (`copy-of-droppable`, `(H-Copy-Refuse)`,
[formal/heap.md](formal/heap.md)).  The named fields are
written as the assignments they stand for, so a `text` or collection field releases what the copy
brought and a `const` field is refused; and each field reads the BASE, never the half-written
copy (`Unit { y: u.hp, hp: u.y, ..u }` swaps).  `..base` is the last entry.  The base is a `Unit`
and never absent — discharge a `Unit?` first (`..(u ?? Unit { … })`, or `..u?` for the
type's default).  A **variant** is updated
the same way when the base's type IS that variant: a `Bin` local, parameter, field or call
result, or the checked cast `..(n as Bin)` inside `if n is Bin`.  The copy carries the tag, so no
check runs when the program does.  A base typed as the enum (`n: Node`) may hold any of its
variants and is refused, naming that cast; a generic enum's variant has no type of its own, so
there `match` on the base and build the variant from its fields.  A whole **struct-enum** is
copied by naming the enum: `saved = Ty { ..st.expect }` copies whichever variant the base holds,
tag and fields, and names no fields of its own (`(B-Copy)`).  A plain `saved = st.expect` is the
same copy (`@C181`): it survives a later change of the place.  A generic enum's copy names its instance on the binding, `t: Tr<integer> = Tr { ..h.t }`,
as a generic struct's does.

**A nullable STRUCT-enum (`Shape?`) works** as a local, a parameter, a return, a struct FIELD and
a `vector<Shape?>` element — `= null`, `== null`, truthiness, `??`, `match` and reassignment in
both directions all behave (loft#1065, loft#1071). How absence is STORED follows the slot, as the
null model says it should: a handle carries the reference sentinel, while an inline slot is a
four-byte record pointer where absence is `0`.

Iterating one works too: in `for e in v { e == null }` the loop binding is a sub-reference to the
element slot, and the test reads that slot's word rather than a handle's sentinel.

Field access uses `.`:
```
point.x
arg.long.len()
```

### Shared field names

Field names are type-scoped, not globally unique.  Different structs and enum
variants can share a field name — the compiler resolves the correct field by
the type of the receiver:

<!-- from tests/reference/shared-fields.loft -->
```loft
struct Point { x: float, y: float }
struct Rect { x: float, y: float, w: float, h: float }
```

Each type's `x` is its own field, at its own offset:

<!-- from tests/reference/shared-fields.loft -->
```loft
p = Point { x: 1.0, y: 2.0 };
r = Rect { x: 10.0, y: 20.0, w: 30.0, h: 40.0 };
assert(p.x == 1.0, "Point's x");
assert(r.x == 10.0, "Rect's x (different offset, same name)");
```

This also works between struct-enum variants:
<!-- from tests/reference/shared-fields.loft -->
```loft
enum Shape {
  Circle { radius: float, label: text },
  Square { side: float, label: text }
}
```

and a shared name reads on either variant:

<!-- from tests/reference/shared-fields.loft -->
```loft
c = Circle { radius: 5.0, label: "big" };
s = Square { side: 3.0, label: "small" };
assert(c.label == "big", "the Circle's label");
assert(s.label == "small", "the Square's label");
```

Verified: works in vectors (`pts[0].x`), function parameters, and across
struct/enum boundaries.  See `tests/scripts/23-field-overlap-structs.loft`
and `tests/scripts/24-field-overlap-enum-struct.loft`.

### Value structs (`value struct`)

A `value struct` is a struct with **value (copy) semantics** and **zero heap overhead** as a
field of another record or as a vector element (@PLN101).  Reading one out of a field or element
yields an independent copy — mutating the copy never writes back through the source:

<!-- from tests/reference/value-structs.loft -->
```loft
value struct Point { x: integer, y: integer }

struct Path { points: vector<Point> }
```

An element bound from the vector is a copy:

<!-- from tests/reference/value-structs.loft -->
```loft
p = Path { points: [Point { x: 1, y: 2 }, Point { x: 3, y: 4 }] };
q = p.points[0];   // q is a COPY of element 0
q.x = 99;          // p.points[0].x is still 1 — no aliasing
```

- **Copy, not alias — as every bind.**  A bind holds the source's value at the bind for a
  plain `struct` too (@C181: a later `p.points[0].x = 9` is not seen through it; `&` is the
  link).  What a `value struct` changes is where it lives and how it is passed (the two
  bullets below) — everything else (operators through `operator` definitions, `{v}` /
  `{v:spec}` formatting, `as` conversions) works exactly as for a reference `struct`.
- **Zero-cost inside records and vectors.**  Fields and elements are stored inline (no per-field
  or per-element allocation), and a read-only use (e.g. `for pt in p.points { s = s + pt.x }`)
  is left as a zero-cost view — a `vector<value struct>` allocates the same as the raw scalar
  layout, flat in the element count.  A standalone local may own its own store (negligible; a
  loop reuses the slot).
- **Nullable as `Point?`.**  A value struct is inline bytes with no null sentinel, so `Point`
  is never null and must be initialised; `Point?` is a tagged slot that holds a point or null
  (formal/types.md (N-Opt), layout.md (L-Null-Tag)).
- **A parameter is a value too.**  A plain value-struct parameter, `self` included, holds the
  argument's value: a write to it stays in the callee, and `&Point` is how a function changes
  the caller's point.  A callee that only reads its parameter gets it with no copy.

Use a `value struct` for small wrapper types that must be as cheap as the raw field they wrap
(e.g. `DateTime { ms: integer }`, `Point`, `Color`) — where the copy semantics of a scalar are
what you want.  Use a reference `struct` when a plain parameter should share the caller's
record, so the callee's field writes reach it.

### First-grade custom types — operators, formatting, `as` (@PLN99)

A user `struct` (or `value struct`) can behave exactly like a built-in across three surfaces —
this is what makes a wrapper type (`DateTime`, `Money`, `Colour`, a `Decimal`, a URL) ergonomic
rather than a bag of functions.  Each is an `operator` method — written with the keyword
`operator` where a function has `fn` — and reached only through its form: `a.plus(b)` is
refused, naming `a + b` (formal/operators.md (Op-Name)).  Mark the type and
these methods `pub` to use them across a `use` boundary.  The full rules:
[formal/operators.md](formal/operators.md).

- **Operators** — `operator compare(self: T, other: T) -> Ordering` gives `a < b`, `<=`, `>`,
  `>=` and `a <=> b` (one call: `a < b` is `(a <=> b) == Less`); `operator plus` / `minus` / `times` /
  `divided_by` / `remainder` give `+`, `-`, `*`, `/`, `%`, and `a += b` with them;
  `operator negate` gives `-x`.  `==` and `!=` always compare the fields (@C134).  They
  dispatch **directly**, not only inside `<T: Ordered>`.
  **One operator may be overloaded on its second operand's type** — `operator minus(self: T, o:
  T)` beside `operator minus(self: T, o: integer)`, in either order: `a - b` reaches the one
  the right operand's type selects, the exact type preferred over a conversion ((F-Recv),
  `formal/calls.md`), and a `<T: Subtractable>` body takes the `(T, T)` one.  A second operand
  no overload takes errors (`No matching operator '-' on 'T' and 'text'`, naming the `operator`
  to declare), and so does a type with no such operator (`dt + 5` stays a compile error —
  distinct-type safety is free).  A function named `OpLt` / `OpAdd` / … is an ordinary
  function (@C132).
- **Scope end** — define `operator drop(self: T)` and it runs when the value's OWNER dies: the
  binding's own scope exit, the early-`return`/`break` paths, reverse-declaration order within a
  scope (@PLN125 arc B), and a REASSIGNMENT of the binding, which releases the record it
  displaces once the new value is computed.  Copying a droppable into a struct field, an enum payload or a
  collection element MOVES it — the source stops dropping, and the container's death releases
  what it holds, its own hook first and then its members (@PLN139).  A plain whole-value copy
  (`t = s`, the variable an `if` arm yields, `t = s; return t`) moves it the same way: the
  copy releases, the source does not; a copy off a PARAMETER leaves the caller as the owner
  ([INTERFACES.md § `operator drop`](INTERFACES.md)).  Taking a value back OUT
  (`v.remove(i)`, `v[i] = other`) does not release it.  A drop **cannot fail** (@C80 — no caller
  is left to tell), so it may not return and anything whose failure matters stays an explicit
  call (`tx.commit()` answers, the closing brace does not).  It receives only `self`, whose data
  is COPIED at construction, so its effect reaches the world (I/O, a `#c` handle it owns) rather
  than a caller's collection.  Full contract, including what it deliberately does NOT do:
  [INTERFACES.md § `operator drop`](INTERFACES.md).
- **Element reads** — `[…]` belongs to the built-in collections; a matrix, a bitset, a row or a
  ring buffer reads through a named method, `x.at(i)`, whose index type is whatever it declares
  (a row addressed by column NAME takes a `text`).  `x[i]` on a program's type is refused naming
  that cure ([INTERFACES.md § Indexing](INTERFACES.md#indexing--a-library-type-reads-through-a-named-method)).
- **Formatting** — define `operator to_text(self: T, spec: text) -> text`.  Then `"{x}"` calls it with
  `spec == ""` and `"{x:anything}"` passes `"anything"` as written — the type owns its spec
  vocabulary (the Python `__format__` model; core learns no date/money tokens) — except `:j`,
  which is the data form below and never reaches it, and a field-shaping front (a fill,
  `<` `>` `^`, a width), which pads the result: `"{x:>12date}"` is `to_text(x, "date")` padded
  to 12 ([formatting.md](formal/formatting.md) `(F-Spec)`).  A type that lays itself out to a
  width — a table — takes a third parameter, `operator to_text(self: T, spec: text, width:
  integer) -> text`: it receives the hole's width (`"{t:80}"`, or `"{t:cols}"` with `cols` an
  integer variable), `0` when the hole names none, and the result is still padded to it.  A type
  has one `operator to_text`; its shape decides what each hole hands it.

  ⚠ **Display text and data text are two different things** (@C177, `formal/formatting.md`
  `(F-Mode)`).  Text for a PERSON — `"{x}"`, `println(x)`, `x as text` — uses your
  `operator to_text` wherever the value sits: on its own, as a vector's element, as a struct's
  field, inside a variant.  Text for a PROGRAM to read back — `"{x:j}"`, JSON — always uses the
  built-in rendering and never calls your `to_text`, because nothing checks that your text can be
  parsed again.  So store or send `"{x:j}"`; show `"{x}"`.

  ```grammar
  struct Event { at: DateTime, what: text }
  println("{e}");        // {at:2026-11-30 12:00,what:"lunch"}   — for a person
  save("{e:j}");         // {"at":{"ms":1796…},"what":"lunch"}    — reads back: `text as Event`
  ```

  A type with no `to_text` of its own, and none inside it, writes the same text both ways.
- **Conversions** — define `operator to_<t>(self: S) -> T`, where `t` is `T`'s name in snake
  case (`operator to_date_time(self: text) -> DateTime`), and `s as T` dispatches it:
  a date text `as DateTime`, `"red" as Colour`, `"1.5" as Decimal`.  A conversion INTO the
  program's type may take a foreign `self` (`text`, `integer`).  With no matching conversion,
  `as T` is a clean compile error (not a silent mis-cast).

**When to reach for this — and which library types still should.**  A type earns
the full treatment when it hits all four axes `DateTime` does: **(1)** it is one
value or a small fixed bundle (so `value struct`'s zero-cost copy fits), **(2)**
it has arithmetic or ordering meaning (→ operators), **(3)** it has a canonical
text form (→ `to_text`), **(4)** it converts to/from a primitive or text (→ `as`).
`DateTime` / `Duration` (the `time` lib) are the shipped exemplars.  Prime
un-upgraded candidates in the current libraries, highest-leverage first:

- **`Colour`** — today a bare packed `integer` in `graphics` / `imaging` with
  hand-rolled `rgb()` / `color_r()` free functions (the exact pre-`DateTime`
  shape).  A `value struct Colour { packed: integer }` with blend/scale
  operators, a `{c:#}` → `#RRGGBB` `to_text`, and `Colour ↔ integer` / `↔ text`
  conversions packs **flat** in pixel buffers (no heap cost) and is the clearest
  next dogfood — it exercises every part of the machinery, as `DateTime` did.
- **`Vec2` / `Vec3` / `Rect` / `Point`** — today plain **heap** structs with
  `add3` / `scale3` / `dot3` free functions; as zero-cost value structs with
  `+` / `*` / `dot` operators they allocate flat in a vector, so the win lands
  exactly where you make thousands of them (meshes, particles, physics).
- **`Version`** (registry semver — hand-rolled parse + compare), **`Angle`**, and
  a units family (`ByteSize`, `Money` / `Decimal`) round out the list.

Guards: `loft-suite/attic/scripts/511-first-grade-operators.loft`, `tests/scripts/512-first-grade-format.loft`, `loft-suite/rules/operators/Op-Conv/513-first-grade-conversions.loft`.

---

## Methods and function calls

Functions whose first parameter is named `self` can be called with dot syntax:
```
text.starts_with("prefix")
text.to_uppercase()
```

Otherwise they are called as free functions:
```
len(collection)
round(PI * 1000.0)
```

**Gotcha (INC#8) — a `self` function takes both spellings; a plain one takes
one.**  A function whose first parameter is `self` answers `x.f(…)` AND `f(x, …)`
— the second resolves by the receiver's type — and a package's method is imported
by name like any function (`use lib::(f)`).  A plain first-parameter name makes a
free function, and its method spelling is refused by name.  **A `self` method is
not a fn-ref value**, so it cannot be handed to `map`/`filter` or to a parameter of
function type — the refusal names the cure, wrap it in a lambda, `map(v, |q| { q.m(…) })`
(guard `tests/error_messages/cases/56_method_is_not_a_fn_ref.loft`).  In
the standard library `len(v)`, `abs(n)`, `text.starts_with(s)` are `self`
functions and callable either way; `sum_of(v)` and `print(s)` are free-only.  When
in doubt, try the free form first — it works for both kinds.

**A `&` parameter calls like the value it references.**  `&` is how an argument is
PASSED, not a different type, so inside `fn f(v: &vector<integer>)` the name `v` is
the vector and every call form it supports works on it — `len(v)`, `v.len()`,
`size(v)`.  The same holds for `&text`, the keyed collections, a `&Struct` and a
`&integer`.  There is nothing to unwrap first (loft#824):

<!-- from tests/reference/ref-params.loft -->
```loft
fn total(v: &vector<integer>) -> integer {
  v += [9];        // the append reaches the caller's vector
  len(v)           // …and the length is the vector's, not a reference's
}
```

Note the trade the `&` asks for: it earns its place only when the function writes
through it.  A helper that just reads is told *"Parameter 'v' has & but is never
modified; remove the &"* — drop the `&` and the by-value signature reads the same.

### Both call spellings, one definition

A `self` function is callable as a method and as a free function:

<!-- from tests/reference/methods.loft -->
```loft
pub fn exists(self: Doc) -> boolean {
  self.format != "missing"
}
```

Both spellings call it:

<!-- from tests/reference/methods.loft -->
```loft
// Can be called as:
a = f.exists();      // method syntax
b = exists(f);       // free function syntax
```

Both spellings exist on purpose: `v.sin()` for a programmer whose fingers learned
the Rust convention, `sin(v)` for one who never did — neither is forced on the
other, and they reach the same function.

**`both` is deprecated.**  A first parameter named `both` used to be the spelling
for "method and free function"; `self` now does all of it, including an import by
name (`use lib::(f)` brings in the methods `lib` declares under that name), so `both`
names nothing more.  It still compiles and means exactly `self`,
with the warning `both-receiver-deprecated` — rename the parameter to `self`.

**One name, one body per type.**  A method and a free function with the same name
whose first parameter has the same type are refused, whichever is declared first:

```
struct Pt { x: integer }
fn doit(self: Pt) -> integer { self.x + 1 }
fn doit(p: Pt) -> integer { p.x + 2 }   // error: Cannot redefine 'doit' … declare it once as a `self` method
```

Otherwise `p.doit()` and `doit(p)` would run different code — and before the
refusal the free one was silently unreachable, because `doit(p)` resolves to the
method.  The one `self` function already takes both spellings.  A free function
on a different type (`fn doit(q: Qt)`) is an ordinary overload and stays legal.
The rule is `formal/calls.md (F-OneBody)`.

### Named arguments

Any parameter can be passed by name using `name: value` syntax.  Positional arguments
come first; once a named argument appears, all subsequent must be named.  Parameters
not provided must have a default value.

```
fn connect(host: text, port: integer = 8080, tls: boolean = true) -> text
connect("example.com")                         // all defaults
connect("example.com", tls: false)             // skip port
connect(host: "example.com", port: 443)        // all named
```

Both spellings of a call take names, including the method one — `cfg.render(dry: true)`
and `render(cfg, dry: true)` are the same call.  The receiver is argument 0, so naming
it (`render(self: cfg)`) is the one thing that does not work: it is already provided.

A default is an **expression**, evaluated at the call rather than stored as a constant.
It runs once per call, not at all when the caller supplies the argument, and it may read
a parameter declared before it:

```
fn window(rows: integer, height: integer = rows * 10) -> integer { height }
window(4)      // 40 — the default reads `rows`
window(4, 7)   // 7  — the default is not evaluated
```

A default is **not part of the function's type**.  Adding one to an existing function
keeps every direct call working, but a fn-ref of type `fn(integer) -> integer` stops
matching the moment a second parameter arrives however optional it is — so growing the
signature of something handed out as a VALUE is a breaking change ([INTERFACES.md](INTERFACES.md)).

Catalogue: @F17.

---

**A function that calls itself as its last step runs to any depth.**  `count(n - 1, acc + 1)`
as the value an `if` arm answers, the value a `return` hands back, or the last statement of a
void function, is a jump to the function's entry, not a call: the recursion a loop would
express — a cursor and an accumulator carried through — reaches 100 000 and more, on both
backends, where an ordinary call stops at 10 000 frames in a development build (`--interpret`,
`--native`); a `--ship` build recurses until the machine's stack is full, or until 65 535 of
its frames each hold a store.  A local held in a store (a text, a vector, a record) is
released before the jump, its type's `operator drop` included; a vector or record parameter is
passed through as the pointer the call would share — itself, another parameter, a part of one
(`r.next`, `v[i]`) — and a text or `&` parameter as itself.  A value-struct parameter, and a
text parameter the body writes (`s += "x"; f(n - 1, s)`), are the frame's own copies, handed
on as themselves.  A text, record, vector, tuple or generic result is delivered as the call
would deliver it, and what the caller owns afterwards is what the call would have left it.
What the jump cannot bind the way a call does stays an ordinary call, and
`warning[tail-call-not-jumped]` names the variable and the cure: an argument that makes a fresh value (`f(n - 1, acc + "x")`) or names a local, a text
parameter handed another text (`swap(n - 1, b, a)` over two texts or two value structs), a tuple parameter (the
frame copies it), and a result that is a
closure or a tuple holding one or a tuple; a generic is warned about per instance (`swap<text>` where `swap<S>` jumps).  A self-call
that is an operand (`1 + f(n - 1)`), or whose value is bound to a local before it is returned
(`r = f(n - 1); r`), is an ordinary call and keeps its frame.

## Assertions

```
assert(condition)
assert(condition, "message")
```

Panics at runtime if the condition is false.

Catalogue: @F44; guard: `loft-suite/attic/scripts/1147-assert-eq-reports-both-sides-at-the-call-site.loft`.

---

## Sizeof

```
sizeof(integer)    // 8
sizeof(u8)         // 1 (packed field size)
sizeof(u16)        // 2
sizeof(MyStruct)   // the field sizes, padded to a multiple of the largest alignment
sizeof(vector<T>)  // 4 — every collection field is one record pointer
sizeof((u8, u8))   // 2 — a tuple is stored as a struct with those members
sizeof((u8, u32))  // 8 — the u32 starts at 4, its natural boundary
sizeof(my_var)     // size of the variable's type
```

`sizeof(TYPE)` returns the byte size used when the type is stored as a struct field or
vector element. For range-constrained integer types (`u8`, `u16`, etc.) this is the packed
size (1 or 2 bytes), not the stack slot size. A struct places its fields largest first and
pads its size to a multiple of its largest field's alignment, so every element of a
`vector<MyStruct>` is aligned: `struct { n: integer, b: boolean }` is 16, not 9 (@C138). A
binary file written with `f#write` does not carry that padding — its records are the field
widths summed. `sizeof(expr)` answers
`sizeof` of the expression's type — a `u8` local or field is 1, a `vector` local 4 —
except a struct-enum value, whose size is computed at runtime from the variant it holds.
An absent struct-enum value holds no variant and sizes as its type, like `sizeof(Shape)`.

Catalogue: @F45; guards: `tests/scripts/89-sizeof.loft`,
`loft-suite/attic/scripts/1779-sizeof-of-an-expression-is-sizeof-of-its-type.loft`,
`loft-suite/attic/scripts/1781-sizeof-and-type-name-read-a-tuple-type.loft`.

---

## Random numbers

Three functions for pseudo-random integer generation, from the `random` library. All use its one PCG-64 generator per process.

```grammar
rand_seed(seed: integer)                   // seed the generator
rand(lo: integer, hi: integer) -> integer  // uniform in [lo, hi]; null if lo > hi
rand_indices(n: integer) -> vector<integer>// shuffled [0..n-1]
```

`rand_seed` makes sequences reproducible:

<!-- from library:random -->
```loft
rand_seed(42);
a = rand(1, 100);  // same value every run with seed 42
```

`rand_indices` is the idiomatic way to randomly visit all elements of a collection:

<!-- from library:random -->
```loft
rand_seed(7);
items = ["a", "b", "c"];
for i in rand_indices(len(items)) { println(items[i]) }
```
