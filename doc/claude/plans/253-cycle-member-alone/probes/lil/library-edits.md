# Loft in loft: a library file edited after a first build

Three programs for steps 5e, 5f and 5h of [the plan](../../README.md).  Each is `lib/r.loft`,
`lib/q.loft` and `main.loft`; `loft` is the self-hosted compiler
(`selfhost/front/loft.loft`), and the answer to hold is the interpreter's:

```bash
loft --native --lib lib main.loft          # the first build
echo "fn u() -> integer { 1 }" >> main.loft
loft --native --lib lib main.loft          # places both libraries from their headers
```

`lib/r.loft`, in all three:

```loft
pub struct Row { pub key: text, pub n: integer }
```

## 5e: a vector of a library's nullable

```loft
// lib/q.loft
use r;
pub fn opt(v: vector<r::Row?>) -> integer { s = 0; for e in v { s = s * 100 + (e?.n ?? 3); } s }
pub fn f() -> integer { 1 }

// main.loft
use r;
use q;
fn main() { println("{q::f()}"); }
```

Answer: `1`, twice.  The second build says `cannot place q: missing stub enum{Null:…}`
(`LOFT_TRACE_HEADERS=1`), and the file parsed from source is then refused: "`r::` names a library
this file does not `use`".

What stays untested through this: a stored `reference<T>` in one file puts the payload of a `T?`
in a record of its own in every file (`@FR-L-Total`).  `program_layouts::given_ref_targets` hands
that to a library job, but no program with a `vector<r::Row?>` reaches it.

The same refusal with a hook the program's own file declares on a library's type:

```loft
// lib/q.loft
use r;
pub struct Pair { pub a: r::Row, pub b: r::Row }
pub fn twice(e: r::Row) -> Pair { Pair { a: e, b: e } }

// main.loft
use r;
use q;
operator copy(self: r::Row) { println("copied {self.n}"); }
fn main() { e = r::Row { key: "a", n: 7 }; p = q::twice(e); println("{p.a.n + p.b.n}"); }
```

Answer: `copied 7` twice, then `14`; and the same after a line is added to `lib/q.loft`, where the
job of `q` says `cannot place r: missing stub main::t_3Row_#copy`, because the header of `r`
names the program's hook.

## 5f: a local keyed collection in a library alone

```loft
// lib/q.loft
use r;
pub fn f() -> integer { h: hash<r::Row[key]> = [r::Row { key: "k", n: 5 }]; h["k"]?.n ?? 0 }
```

`main.loft` as in 5e.  Answer: `5`, twice.  The second build does not link: undefined reference to
`loft_types`.

## 5h: a body that travels

```loft
// lib/q.loft
use r;
pub fn tag<T>(x: T, a: r::Row) -> text { "{a}" }

// main.loft
use r;
use q;
struct Mine { a: integer }
fn main() { m = Mine { a: 1 }; println("{q::tag(m, r::Row { key: "a", n: 7 })}"); }
```

Answer: `{key:"a",n:7}`, twice, and again after a line is added to `lib/q.loft`.  The second build
is refused: "a generic instance whose template has no second-pass body".

A written `&text` parameter carries the type numbers across (`header_write::remap_node` maps the
definitions of a body and none of its type numbers):

```loft
// lib/q.loft
use r;
pub fn put(o: &text, a: r::Row) { o += "{a}"; v = [a, a]; o += "{v}"; }

// main.loft
use r;
use q;
struct Mine { a: text }
fn main() { m = Mine { a: "s" }; q::put(m.a, r::Row { key: "a", n: 7 }); println("{m.a}"); }
```

Answer: `s{key:"a",n:7}[{key:"a",n:7},{key:"a",n:7}]`, twice.  With three lines added to
`main.loft` that declare two structs, one with a vector of the other, and format it, the second
build says "a new record in a collection other than a vector": the number names another type.  No
program is known where that answers wrong without a refusal.
