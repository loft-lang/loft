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

Answer: `1`, twice.

Not tested yet: a stored `reference<T>` in one file puts the payload of a `T?`
in a record of its own in every file (`@FR-L-Total`).  `program_layouts::given_ref_targets` hands
that to a library job, and a program with a `vector<r::Row?>` now reaches it.

The same with a hook the program's own file declares on a library's type:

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

Answer: `copied 7` twice, then `14`; and the same after a line is added to `lib/q.loft`.  Both
compilers parse `r` from source there: the job of `q` does not know the program's hook, which the
header of `r` names.

## 5f: a local keyed collection in a library alone

```loft
// lib/q.loft
use r;
pub fn f() -> integer { h: hash<r::Row[key]> = [r::Row { key: "k", n: 5 }]; h["k"]?.n ?? 0 }
```

`main.loft` as in 5e.  Answer: `5`, twice, and again after a line is added to `lib/q.loft`.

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

Answer: `{key:"a",n:7}`, twice, and again after a line is added to `lib/q.loft`.

A written `&text` parameter:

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

Answer: `s{key:"a",n:7}[{key:"a",n:7},{key:"a",n:7}]`, twice; and the same with three lines
added to `main.loft` that declare two structs, one with a vector of the other, and format it.

[`library_bodies.py`](library_bodies.py) writes one program for each of about fifty bodies, in both
shapes.  Its header says what it needs and which executable to give it.
