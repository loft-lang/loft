# OCAML_BAR — expressiveness probes measured against OCaml

**Status of this document:** a bar, not a plan. It lists things OCaml expresses
directly, and whether loft does. Every entry is a small program that either runs green on both
backends or is refused with a named diagnostic. Nothing here is a commitment to
implement; it is a ruler the project can be held against, and re-measured after
every change that touches generics, closures, patterns, dispatch or nullability.

**Audience:** the coding agent. Read this whole file before touching any probe.

**Method.** Every probe is run on both backends and scored by the CAPABILITY its "OCaml
expresses" line names, in loft's real spelling. § Evaluation is the one home of each entry's
status; an entry below holds only its probe and the question it asks.  Where the docs and the
compiler disagree, the compiler is the truth and the doc page is a bug to file.  Earlier
measurements, and the documentation-derived statuses they replaced, are in
[OCAML_BAR-history.md](OCAML_BAR-history.md).

---

## Evaluation

Every probe re-run as written at `58601f08a` (`tuxedo-pr1866-next`), both backends, from a scratch directory; <!-- doc-lint: ok -->
A3 and C1 re-measured in their real spelling through their guards, and tier H measured new.  The
other rows answer as they did at `b194678c`. <!-- doc-lint: ok -->
A5, C7, C8 and H1 re-measured 2026-10-25 at `943ffa89b` (`157-native-4x`, loft-lang/plans#202), both backends: <!-- doc-lint: ok -->
C8 and H1 pass as written, C7 by the advice the plan added, A5 through `reference<>`.  H6 re-measured at the plan's P5a (`(R-TailSelf)`, both backends): `count(100000, 0)` answers 100000 where it stopped at 10 000 frames. <!-- doc-lint: ok -->
**The two backends agreed on every cell except where a cell says otherwise.**  A probe whose
spelling is wrong for a capability loft has is scored in the real spelling, and the row names
it.

| entry | measured | what answered |
|---|---|---|
| A1 map, two variables | **PASS** | `fn map2<T, U>(…)` as written |
| A2 fold | **PASS** | as written |
| A3 variable not in first param | **PASS** | `zip<T, U>` building a `vector<(T, U)>`, both backends (guard `a-generic-over-a-vector-of-tuples-of-its-type-variables.loft`; loft#1868, fixed pending merge).  `empty_of<T>() -> vector<T>` stays refused: *"Generic function must have at least one parameter of type T"* <!-- doc-lint: ok --> |
| A4 generic struct | **PASS** | as written |
| A5 generic recursive enum | **PASS** | as written, by value: `enum Tree<T> { Leaf, Node { left: Tree<T>, value: T, right: Tree<T> } }` compiles (@C159, `(T-Recursive)`) and answers at `integer` and at `text`; `reference<Tree<T>>` remains the form for sharing one node between two places (suite `heap/H-RefHome`), and a constructor nested behind `&` is A5b's refusal (loft-lang/plans#202) |
| A5b recursive enum, monomorphic | **PASS** | `Add { l: reference<Expr>, r: reference<Expr> }`, each node bound to a local and linked with `&`; nesting the constructors inline is refused (*"Cannot assign ref(Lit) to field Add.l"*) |
| A6 user `Result` | **PASS** | field-init shorthand works (`Err { error }`), and a text parse is discharged at the cast (`s as integer ?? 0`) |
| A7 user-declared interface | **PASS** | the spelling is `fn area(self: Self) -> float` (INTERFACES.md) |
| A8 associated type | **PASS** | `type Rows: Cursor`, `Self.Rows` inside the interface, and `S.Rows` / `S.Item` across a generic's parameters, return (`-> vector<S.Item>`) and body (`@FR-G-Companion`) |
| B1 closures in a vector | FAIL | named refusal: *"a capturing closure cannot be stored in a collection …"* |
| B2 handler table | FAIL | B1, and `hash<(…)>` has no tuple element type |
| B3 two closures, one written scalar | FAIL | named refusal: *"mutated through a closure and captured by 2 closures"* — design-negotiable |
| B4 local recursive function | **PASS** | `fn go(n: integer) -> integer { … go(n - 1) … }` inside the body, capturing what a lambda does (`@FR-L-FnNested`).  Two that call each other stay at file scope (@C63) |
| B5 capture a `&` parameter | **PASS** | capturing and writing through a `&` parameter works (`[1,10]` → `[2,11]`), written `fn(i: integer) { v[i] += 1; }` |
| B6 compose | **PASS** | `compose<T, U, V>` returning `\|x\| { g(f(x)) }`, called with `fn(n: integer) -> integer { … }` lambdas or named functions.  An untyped `\|n\|` argument is not inferred through a generic parameter (*"No matching operator '+' on 'T'"*) |
| C1 nested constructor pattern | **PASS** | non-recursive nesting, and the recursive shape through a `reference<Expr>` field, both backends (guard `a-field-sub-pattern-asks-the-record-a-reference-field-points-at.loft`; loft#1870, fixed pending merge) <!-- doc-lint: ok --> |
| C2 literal in field position | **PASS** | `Circle { r: 0.0 } => "point"` |
| C3 field rename + as-binding | **PASS** | the as-binding is spelled `whole: Rect { w: width, h }` (`@FR-P-Cap` at the arm root, @PLN186): a view of the subject beside its renamed field.  `@` is not loft's spelling |
| C4 tuple of variants | **PASS** | as written (`Playing { hp }` field-init shorthand works) |
| C5 or-pattern with bindings | **PASS** | as written: `Circle { r } \| Sphere { r } => r` (`@FR-P-Multi`; `\|` and `,` are one separator, LOFT_CONTROL.md § Match expressions).  An or-pattern stands at every position: a tuple subject, a tuple element, a field, a plain-struct subject (@PLN186) |
| C6 exhaustiveness through nesting | PARTIAL | sound but conservative: the hole is refused, named by its outer variant (*"missing: X"*), not as `X { i: B }`, and coverage spread over nested arms is not counted — arms that together cover `X` are refused the same way unless one `X { … }` arm is total |
| C7 scalar-match hole diagnosed | **PASS** | the `match-scalar-hole` advice at the match (*"this `match` over character names 2 values and no `_` arm — a value none of them names selects no arm, and the statement does nothing"*; `LOFT_NO_SCALAR_HOLE` silences it), and the `text?` warning where the null reaches a non-null sink.  The uncovered VALUE is not named — a scalar domain is not finite, so the hole is named by what the arms cover (loft-lang/plans#202 P3) |
| C8 head/tail pattern | **PASS** | as written: `[]` with `[x, ..rest]` covers every length, `(M-Total)`'s vector clause (loft-lang/plans#202 P4; suite `matching/M-Total`).  The probe's `fn sum` still collides with the reserved stdlib name — spell it `total` |
| D1 generic return smuggles null | FAIL — a DECIDED edge | `formal/types.md` (N-Index) trusts a constant index by contract (@C80) |
| D2 empty-stub default | **PASS (warns)** | emits `warning[empty-body-return]` (denied under `LOFT_DENY_WARNINGS=1`), steering stubs to `{ 0.0 }` while keeping `@C80` default semantics |
| E1, E2 structural sharing | WONTFIX — by design | a kept old version is a copy (`@FR-B-Copy`): 200 nodes put in front of a kept list of 100,000 take 804 ms (829 native), and 0 ms where the old list is given up.  Sharing is the by-index form, nodes in one vector and a version an index: 4,000 inserts keeping every version take 11 ms (2 native), against 2,766 (2,262) for the update form keeping one.  [§ Tier E](#tier-e--structural-sharing--design-negotiable-as-a-tier) |
| F1 missing combination named | changed | a definition over a plain-enum VALUE is refused at the declaration (*"'Rock' is a value of the plain enum 'Hand', not a type … take a 'Hand' and 'match' on its value"*) |
| F2 enum-level fallback | **PASS** | `match (a, b) { (Rock, Scissors) => true, …, _ => false }` over the plain enum |
| H1 functional record update | **PASS** | `Unit { hp: 0, ..u }` as written: a copy of `u` with `hp` written, `u` kept, lowered to `d = u; d.hp = 0;` (loft-lang/plans#202 P2; suite `binding/B-Copy`).  A variant updates the same way when the base's static type IS that variant (`c: Circle`, or `..(s as Circle)` inside `if s is Circle`); an enum-typed base is refused |
| H2 immutable binding | **PASS** | `total: const integer = 5; total = 6;` → *"Cannot modify const variable 'total'"*.  The default is the opposite of OCaml's: a binding is mutable unless declared `const` |
| H3 abstract type | **PASS** | `p.x` on a `geo::Pt` from outside `geo` → *"field `x` of `Pt` is not `pub` in `geo`"*, naming the cure (`pub x`); a field is private to its file (@C140).  A non-`pub` `type` alias named by a `pub` fn is OCaml's `type t` (`tests/pub_visibility.rs`). |
| H4 phantom type parameter | **PASS** | `Door<Closed>` into a `Door<Open>` parameter → *"expected Door<Open>, got Door<Closed>"* |
| H5 structural equality | **PASS** | `==` on structs and on enum variants with fields compares by value |
| H6 recursion as the loop | pass | a self-call in tail position of a scalar function is a jump to its entry (`(R-TailSelf)`): `count(100000, 0)` answers 100000 on both backends; a frame that owns a store jumps too (a text or store-held local, a parameter passed through, a result held in a store); a shape the frame cannot reuse stays a call and `warning[tail-call-not-jumped]` names it (@C155) |
| H7 match guard | **PASS** | `Circle { r } if r > 10 => …` |
| H8 option chaining | **PASS** | `h = half(n) ?? return null;` returns null from the function when `half` does — OCaml's `let*` over `option`.  (`half(n)?` is the type's DEFAULT, `0`, not an early return) |
| H9 mutually recursive types | **PASS** | `Dir` holds `vector<Entry>`, `Entry` holds `Dir?`, either declared first.  The first spelling named the type `File` and hit [loft#1882](https://github.com/loft-lang/loft/issues/1882) <!-- doc-lint: ok --> |
| H10 partial application | FAIL | `fire = damage(10, 3, _)` → *"`_` discards the value assigned to it"*; a closure says it today (`fn(a: integer) -> integer { damage(10, 3, a) }`), and an untyped `\|a\|` there is refused (*"Cannot infer type for lambda parameter 'a'"*) because nothing gives `a` its type.  Storing such closures in a collection is B1 |
| G1–G13 regression floor | covered | every cited page is a test: `tests/docs/*.loft` generate the reference pages and run in `make ci` |

**Score (capability, both backends):** A 7/8 (and A5b's monomorphic form passes) · B 2/6 ·
C 6/8 + 2 partial · D 0/2 · E not measured · F 1/2 · H 7/10 + 1 partial.

### Open defects

| entry | issue | what it is |
|---|---|---|
| A3 | [loft#1868](https://github.com/loft-lang/loft/issues/1868) | a tuple holding a type variable, as a vector element, is never instantiated — `silent-wrong`; fixed pending merge <!-- doc-lint: ok --> |
| C1 | [loft#1870](https://github.com/loft-lang/loft/issues/1870) | a field sub-pattern through a `reference<T>` field never matches — `silent-wrong`; fixed pending merge <!-- doc-lint: ok --> |
| H9 | [loft#1882](https://github.com/loft-lang/loft/issues/1882) | a name written above the program's own type of a stdlib type's name (`File`) binds to the stdlib type, so every use is refused naming the same type twice <!-- doc-lint: ok --> |

### Spellings the probes got wrong

A probe that does not parse is a FAIL only when no current spelling expresses the capability.
Rewrite it first:

- **Field-init shorthand works in named record and variant literals** (`Playing { hp }`, `Pt { x, ..base }`), as well as in patterns (`@FR-E-Record`); anonymous `{ a, b }` without a type name stays refused.
- **One arm for several variants with bindings is `|` or `,`** — the same separator.
- **An as-binding is `whole: Pattern`**, not `whole @ Pattern`.
- **A typed lambda is `fn(n: integer) -> integer { … }`**; `|n: integer|` is refused.
- **`> >`** closes two type-argument lists in a variant field; `>>` there reads as two comparisons.
- **There is no `loop` keyword** — `while true`.
- **The expectation line is `// @BAR: …`** — `#` opens a file directive.
- **A stdlib name is reserved** (`sum`).
- **A text parse is discharged at the cast**: `s as integer ?? 0`.
- **A type named like a stdlib type** (`File`) must be declared above its first use until loft#1882 closes. <!-- doc-lint: ok -->

---

## 0. How probes work

Probes live in `tests/bar/ocaml/`, one `.loft` file each, named exactly as the
heading of the entry (`A1_map_two_type_vars.loft`, …). Each file is a complete
program with `fn main()` and `assert(...)` calls.

Each probe carries an expectation on its first line. ⚠ Write it as `// @BAR: …`, not as the
`# bar: …` shown below — `#` opens a file directive in loft (*"Unknown file directive '#bar'"*):

```
# bar: pass
```
The program must compile and run to completion, exit 0, on **both**
`loft --interpret` and `loft --native`. Differential behaviour between backends
is a FAIL even if one side is green.

```
# bar: refuse "substring of the required diagnostic"
```
The compiler must refuse the program, and the diagnostic must contain the
substring. A probe that is *supposed* to be refused and compiles instead is a
FAIL — some entries below measure that loft catches a mistake OCaml would catch.

```
# bar: measure <metric> <bound>
```
The program runs green and additionally reports a number (via the memory
diagnostics or `ticks`) that must satisfy the bound. Only tier E uses this.

A script `tools/bar.loft` (to be written, ~50 lines: iterate the directory,
run both backends, compare with the first line, print a table) turns the
directory into a single `make bar` target. `make bar` must never be part of
`make ci` until the project *chooses* to make a tier a compatibility promise;
until then it is a report, and the report goes into `doc/claude/bars/OCAML_BAR_STATUS.md`
as a dated table.

**Syntax caveat.** Probes for features loft does not have yet use *proposed*
syntax, chosen to be the smallest extension of what exists. The formal rule that
eventually lands may spell it differently. The criterion is the capability
named in the entry's "OCaml expresses" line, never the exact spelling; when the
spelling changes, rewrite the probe and note it in the status table.

**Scoring.** Each tier reports `passed / total`. The bar is reached when every
tier except the ones marked *design-negotiable* is at `total / total`.
Design-negotiable entries are places where loft's memory model gives a defensible
reason to say no forever; they are listed so that "no" is a recorded decision,
not an omission.

---

## Tier A — Parametric polymorphism

Several type variables, generic structs and generic enums exist (@PLN165); § Evaluation
names what is still refused. Reference: `25-generics.html`.

### A1_map_two_type_vars

OCaml expresses: `List.map : ('a -> 'b) -> 'a list -> 'b list` — a user-written
`map` whose result element type differs from its input element type.

```
# bar: pass
fn map2<T, U>(v: vector<T>, f: fn(T) -> U) -> vector<U> {
  out: vector<U> = [];
  for e in v { out += [f(e)]; }
  out
}

fn main() {
  lens = map2(["a", "bb", "ccc"], |s| { len(s) });
  assert(lens[2] == 3, "text -> integer: {lens[2]}");
  labels = map2([1, 2], |n| { "#{n}" });
  assert(labels[0] == "#1", "integer -> text: {labels[0]}");
}
```

### A2_fold_accumulator_type

OCaml expresses: `List.fold_left : ('a -> 'b -> 'a) -> 'a -> 'b list -> 'a`.
Accumulator type independent of element type.

```
# bar: pass
fn fold<T, A>(v: vector<T>, init: A, f: fn(A, T) -> A) -> A {
  acc = init;
  for e in v { acc = f(acc, e); }
  acc
}

fn main() {
  total_len = fold(["ab", "cde"], 0, |acc, s| { acc + len(s) });
  assert(total_len == 5, "fold text into integer: {total_len}");
  joined = fold([1, 2, 3], "", |acc, n| { "{acc}{n}" });
  assert(joined == "123", "fold integer into text: {joined}");
}
```

### A3_type_var_not_in_first_param

OCaml expresses: `let empty () = []` — a polymorphic value whose type is fixed
by the *use site*, and `zip : 'a list -> 'b list -> ('a * 'b) list` where the
second variable first appears in the second argument.

```
# bar: pass
fn zip<T, U>(a: vector<T>, b: vector<U>) -> vector<(T, U)> {
  out: vector<(T, U)> = [];
  for i in 0..len(a) { out += [(a[i], b[i])]; }
  out
}

fn empty_of<T>() -> vector<T> { [] }

fn main() {
  pairs = zip([1, 2], ["x", "y"]);
  assert(pairs[1] == (2, "y"), "zip: {pairs[1]}");
  names: vector<text> = empty_of();
  assert(len(names) == 0, "return-type-directed instantiation");
}
```

### A4_generic_struct

OCaml expresses: `type ('a, 'b) pair = { first : 'a; second : 'b }`.

```
# bar: pass
struct Pair<T, U> { first: T, second: U }

fn swap<T, U>(p: Pair<T, U>) -> Pair<U, T> {
  Pair { first: p.second, second: p.first }
}

fn main() {
  p = Pair { first: 1, second: "one" };
  q = swap(p);
  assert(q.first == "one", "swapped first: {q.first}");
  assert(q.second == 1, "swapped second: {q.second}");
}
```

### A5_generic_recursive_enum

OCaml expresses:
`type 'a tree = Leaf | Node of 'a tree * 'a * 'a tree` and
`let rec size = function Leaf -> 0 | Node (l, _, r) -> 1 + size l + size r`.
A user-defined container, recursive, generic in its element.

```
# bar: pass
enum Tree<T> {
  Leaf,
  Node { left: Tree<T>, value: T, right: Tree<T> },
}

fn size<T>(t: Tree<T>) -> integer {
  match t {
    Leaf => 0,
    Node { left, value, right } => 1 + size(left) + size(right),
  }
}

fn main() {
  t = Node { left: Node { left: Leaf, value: 1, right: Leaf }, value: 2, right: Leaf };
  assert(size(t) == 2, "size: {size(t)}");
  s = Node { left: Leaf, value: "a", right: Leaf };
  assert(size(s) == 1, "instantiated at text: {size(s)}");
}
```

### A6_user_result_type

OCaml expresses: `type ('a, 'e) result = Ok of 'a | Error of 'e` plus
`Result.bind`. The ability to define `Option`/`Result` as ordinary data, in
user code, without the language's null flow being involved.

```
# bar: pass
enum Result<T, E> {
  Ok { value: T },
  Err { error: E },
}

fn and_then<T, U, E>(r: Result<T, E>, f: fn(T) -> Result<U, E>) -> Result<U, E> {
  match r {
    Ok { value } => f(value),
    Err { error } => Err { error },
  }
}

fn parse_positive(s: text) -> Result<integer, text> {
  n = s as integer;
  if n == null { Err { error: "not a number: {s}" } }
  else if n <= 0 { Err { error: "not positive: {n}" } }
  else { Ok { value: n } }
}

fn main() {
  r = and_then(parse_positive("7"), |n| { Ok { value: "{n * 2}" } });
  assert(r is Ok, "chained ok");
  e = and_then(parse_positive("-1"), |n| { Ok { value: "{n}" } });
  assert(e is Err, "error short-circuits");
}
```

### A7_user_declared_interface

OCaml expresses: a signature `module type ORDERED = sig type t val compare : t -> t -> int end`
and code parameterised over it. The nearest loft shape is a *user-declared*
interface used as a bound. The catalogue lists "Interfaces & bounded generics"
(@F26); the generics page lists eight built-in bounds and says each guarantees
"exactly the operations in this table"; the stdlib *Interfaces* page is empty.
Whether a user can declare one is therefore **unknown from the docs**.

```
# bar: pass
interface Area {
  fn area(self) -> float;
}

struct Sq { side: float }
struct Circ { r: float }
fn area(self: Sq) -> float { self.side * self.side }
fn area(self: Circ) -> float { 3.0 * self.r * self.r }

fn total_area<T: Area>(v: vector<T>) -> float {
  sum = 0.0;
  for s in v { sum += s.area(); }
  sum
}

fn main() {
  assert(total_area([Sq { side: 2.0 }, Sq { side: 1.0 }]) == 5.0, "bound on user interface");
  assert(total_area([Circ { r: 1.0 }]) == 3.0, "second instantiation");
}
```

### A8_associated_type

OCaml expresses: `module type CONTAINER = sig type 'a t val elt : 'a t -> 'a end`
— a signature naming a companion type. The catalogue lists @F113 "Associated
types — an interface names a companion type". Verify it, and that a generic
function can use the companion type in its signature.

```
# bar: pass
interface Source {
  type Item;
  fn next(self) -> Item?;
}

fn drain<S: Source>(s: S) -> vector<S.Item> {
  out: vector<S.Item> = [];
  loop { x = s.next() ?? break; out += [x]; }
  out
}

struct Counter { n: integer, limit: integer }
fn next(self: &Counter) -> integer? {
  if self.n >= self.limit { null } else { self.n += 1; self.n }
}

fn main() {
  got = drain(Counter { n: 0, limit: 3 });
  assert(got == [1, 2, 3], "drained via associated type: {got}");
}
```

---

## Tier B — Closures

Documented state (`26-closures.html`): capture is automatic; scalars/text are
copied at definition time, collections/structs are shared by reference; a
written scalar may be captured by only one closure; a `&` parameter cannot be
captured; a capturing closure cannot be stored in any collection, only in a
struct field; closures may be returned from functions.

### B1_vector_of_capturing_closures

OCaml expresses: `let handlers = [ (fun x -> x + base); (fun x -> x * scale) ]`.
A list of closures each carrying its own environment.

```
# bar: pass
fn main() {
  base = 10;
  scale = 3;
  steps: vector<fn(integer) -> integer> = [
    |x| { x + base },
    |x| { x * scale },
  ];
  v = 1;
  for f in steps { v = f(v); }
  assert(v == 33, "(1 + 10) * 3 == {v}");
}
```

### B2_handler_table

OCaml expresses: `Hashtbl.add on_event "jump" (fun () -> player.vy <- -jump_v)`.
A keyed table of closures that mutate shared state.

```
# bar: pass
struct Player { y: integer, vy: integer }

fn main() {
  p = Player { y: 0, vy: 0 };
  jump_v = 5;
  on: hash<(text, fn())> = {};
  on["jump"] = || { p.vy = -jump_v; };
  on["land"] = || { p.vy = 0; };
  on["jump"]();
  assert(p.vy == -5, "handler mutated shared struct: {p.vy}");
  on["land"]();
  assert(p.vy == 0, "second handler: {p.vy}");
}
```

### B3_two_closures_share_written_scalar  *(design-negotiable)*

OCaml expresses: `let r = ref 0 in (fun () -> incr r), (fun () -> !r)` — two
closures over one mutable cell. loft's documented rule: a scalar a closure
writes to may be captured by only one closure; the documented cure is a struct.

```
# bar: pass
fn main() {
  count = 0;
  bump = || { count += 1; };
  read = || { count };
  bump(); bump();
  assert(read() == 2, "both closures see the same cell: {read()}");
}
```

### B4_recursive_local_function

OCaml expresses: `let rec go acc = function [] -> acc | x :: xs -> go (x + acc) xs in go 0 lst`
— a recursive helper defined inside a function body, closing over locals.

```
# bar: pass
fn sum_to(n: integer) -> integer {
  step = 1;
  fn go(acc: integer, i: integer) -> integer {
    if i > n { acc } else { go(acc + i, i + step) }
  }
  go(0, 1)
}

fn main() {
  assert(sum_to(10) == 55, "local recursive fn closing over n and step: {sum_to(10)}");
}
```

### B5_closure_captures_ref_param  *(design-negotiable)*

OCaml has no `&`; the analogue is capturing a mutable record passed in. loft
refuses capturing a `&` parameter in any shape (documented). Record the
decision; probe kept so the refusal is *tested*, not assumed.

```
# bar: refuse "cannot be captured"
fn bump_all(v: &vector<integer>) {
  f = |i| { v[i] += 1; };
  for i in 0..len(v) { f(i); }
}
fn main() { xs = [1]; bump_all(&xs); }
```

### B6_compose  *(depends on A1, A3)*

OCaml expresses: `let ( >> ) f g x = g (f x)`.

```
# bar: pass
fn compose<T, U, V>(f: fn(T) -> U, g: fn(U) -> V) -> fn(T) -> V {
  |x| { g(f(x)) }
}

fn main() {
  h = compose(|n| { n + 1 }, |n| { "{n}!" });
  assert(h(1) == "2!", "composed: {h(1)}");
}
```

---

## Tier C — Pattern depth and exhaustiveness

Documented state (`29-match.html`, `09-enum.html`): arms bind struct-enum
fields, but "the variable names must match the field names exactly"; tuple
patterns are shown over scalars and `_`; guards, or-patterns, ranges, `null`
and enum exhaustiveness exist; a scalar match with no matching arm answers null
silently; the "nested match" section is a match *expression* in an arm body,
not a nested pattern.

### C1_nested_constructor_pattern

OCaml expresses:
`match e with Add (Lit 0, r) -> r | Add (l, Lit 0) -> l | e -> e`.

```
# bar: pass
enum Expr {
  Lit { v: integer },
  Add { l: Expr, r: Expr },
}

fn simplify(e: Expr) -> Expr {
  match e {
    Add { l: Lit { v: 0 }, r } => r,
    Add { l, r: Lit { v: 0 } } => l,
    _ => e,
  }
}

fn main() {
  e = Add { l: Lit { v: 0 }, r: Lit { v: 7 } };
  assert(simplify(e) is Lit, "left zero dropped");
  match simplify(e) { Lit { v } => assert(v == 7, "kept 7: {v}"), _ => assert(false, "wrong shape") }
}
```

### C2_literal_in_field_position

OCaml expresses: `| Circle 0.0 -> "point"`.

```
# bar: pass
enum Shape { Circle { r: float }, Rect { w: float, h: float } }

fn main() {
  s = Circle { r: 0.0 };
  k = match s {
    Circle { r: 0.0 } => "point",
    Circle { r }      => "circle {r}",
    Rect { w, h }     => "rect",
  };
  assert(k == "point", "literal inside field pattern: {k}");
}
```

### C3_field_rename_and_as_binding

OCaml expresses: `| Rect { w = width; _ } as whole -> ...` — binding a field
under a different name, and binding the whole value alongside its parts.

```
# bar: pass
enum Shape { Circle { r: float }, Rect { w: float, h: float } }

fn main() {
  s = Rect { w: 2.0, h: 3.0 };
  d = match s {
    whole @ Rect { w: width, h } => "{width}x{h} of {whole.w}",
    Circle { r } => "c",
  };
  assert(d == "2x3 of 2", "rename + as-binding: {d}");
}
```

### C4_tuple_of_variants

OCaml expresses:
`match state, ev with Playing p, Damage d when p.hp <= d -> Dead | ...`.
Two scrutinees, each destructured, in one arm.

```
# bar: pass
enum State { Dead, Playing { hp: integer } }
enum Event { Tick, Damage { amount: integer } }

fn step(s: State, e: Event) -> State {
  match (s, e) {
    (Dead, _) => Dead,
    (Playing { hp }, Damage { amount }) if hp <= amount => Dead,
    (Playing { hp }, Damage { amount }) => Playing { hp: hp - amount },
    (Playing { hp }, Tick) => Playing { hp },
  }
}

fn main() {
  s = step(Playing { hp: 3 }, Damage { amount: 5 });
  assert(s is Dead, "lethal damage");
  t = step(Playing { hp: 3 }, Damage { amount: 1 });
  match t { Playing { hp } => assert(hp == 2, "hp: {hp}"), _ => assert(false, "wrong") }
}
```

### C5_or_pattern_with_bindings

OCaml expresses: `| Circle r | Sphere r -> r` when both sides bind the same
names at the same types.

```
# bar: pass
enum Solid { Circle { r: float }, Sphere { r: float }, Cube { s: float } }

fn main() {
  x = Sphere { r: 2.0 };
  r = match x {
    Circle { r } | Sphere { r } => r,
    Cube { s } => s,
  };
  assert(r == 2.0, "shared binding across or-pattern: {r}");
}
```

### C6_exhaustiveness_through_nesting

OCaml *warns* here: leaving out `Node (Leaf, _, Node _)` is reported as a
missing case with the pattern spelled out.

```
# bar: refuse "not covered"
enum T { Leaf, Node { l: T, r: T } }

fn f(t: T) -> integer {
  match t {
    Leaf => 0,
    Node { l: Leaf, r: Leaf } => 1,
    Node { l: Node { l, r }, r: _ } => 2,
  }
}
fn main() { f(Leaf); }
```

### C7_scalar_match_hole_is_diagnosed

OCaml refuses to be silent: a non-exhaustive match is a warning by default.
loft documents that a scalar match selecting no arm answers null and "the
compiler will not remind you". A *warning* (not an error — null-flow is a
deliberate design) that names the hole satisfies this entry.

```
# bar: refuse "may select no arm"
fn main() {
  k = match 7 {
    1 => "one",
    2 => "two",
  };
  assert(k == null, "silent null");
}
```

### C8_vector_head_tail_pattern

OCaml expresses: `| [] -> 0 | x :: xs -> x + sum xs`. loft's @F99 sequence
patterns (alternation, optionals, repetition, capture) may already cover this.

```
# bar: pass
fn sum(v: vector<integer>) -> integer {
  match v {
    [] => 0,
    [x, ..rest] => x + sum(rest),
  }
}
fn main() { assert(sum([1, 2, 3]) == 6, "head/tail: {sum([1,2,3])}"); }
```

---

## Tier D — Nullability soundness

OCaml's `option` is checked: a `'a`-typed value is never absent. loft documents
two holes where a declared non-null type carries null or a fabricated default.

### D1_generic_return_cannot_smuggle_null

Documented: `gen_v[0]` is typed `T` and still answers null on an empty vector,
"so the null travels through a return type that says it cannot be there".

```
# bar: refuse "may be null"
fn first<T>(v: vector<T>) -> T { v[0] }
fn main() {
  e: vector<integer> = [];
  x = first(e);
  assert(x == 7, "unreachable");
}
```

### D2_empty_stub_default_is_explicit

Documented: an empty-body variant method "hands back the type's default", a
real value a caller cannot distinguish from a computed one.

```
# bar: refuse "empty body"
enum Shape { Circle { r: float }, Rect { w: float, h: float } }
fn area(self: Circle) -> float { 3.0 * self.r * self.r }
fn area(self: Rect) -> float { }
fn main() {
  s: Shape = Rect { w: 1.0, h: 1.0 };
  total = s.area() + 1.0;
  assert(total == 1.0, "silent 0.0");
}
```

---

## Tier E — Structural sharing  *(design-negotiable as a tier)*

OCaml's persistent structures cost O(path) per update because immutable nodes
are shared. loft's copy/move semantics (@F106) and store make sharing an
explicit, non-default operation. This tier does not ask for a GC; it asks
whether *some* opt-in mechanism (a refcounted immutable node type, a
`shared<T>`, store-level aliasing) can give persistent update at the same
asymptotic cost. If the answer is "no, by design", record it and mark the tier
WONTFIX. These probes use the memory diagnostics (`stdlib-memory-diagnostics`);
adapt the metric call to whatever it exposes.

**Verdict: WONTFIX, by design.**  An update copies its base (`@FR-B-Copy`); where the base
ends at the update the copy is left out (@PLN236 C17), but a kept old version is a copy,
so E1's cons and E2's insert cost O(n) when the old structure stays.  What gives O(path)
with every version kept is the by-index form: the nodes in one vector, a node's links and
a version's root are indices, and an insert appends the copied path.  The timings, by
`probes/p4-record-update/cost/t09`, `t12` and `e12` under
[plans/236-feature-crossings](../plans/236-feature-crossings/p4-record-update.md), are in
the evaluation row.

### E1_persistent_cons_is_O1

OCaml: `let ys = 0 :: xs` allocates one cell regardless of `len xs`.

```
# bar: measure bytes_delta < 256
enum List { Nil, Cons { head: integer, tail: List } }

fn main() {
  xs: List = Nil;
  for i in 0..10000 { xs = Cons { head: i, tail: xs }; }
  before = memory_used();
  ys = Cons { head: -1, tail: xs };
  after = memory_used();
  println("bytes_delta {after - before}");
  assert(ys is Cons, "built");
  assert(xs is Cons, "original still intact");
}
```

### E2_persistent_tree_insert_is_Olog

OCaml: `Map.add` into a map of n entries allocates O(log n) nodes and leaves the
old map valid.

```
# bar: measure bytes_delta < 4096
# (a 100k-element balanced tree; one insert must not copy the tree)
```

Body: a user-written balanced tree of 100k integers (any balancing scheme),
one `insert` producing a *new root* while the *old root* remains a valid tree
with 100k elements; report `bytes_delta` across the single insert; assert both
roots answer `contains` correctly for a probe value. Write the body once A5 and
C1 pass; until then this entry is blocked and reads `BLOCKED(A5,C1)`.

---

## Tier F — Dispatch exhaustiveness

Documented (`09-enum.html`): a per-variant method called on a value held as the
enum "works like a match on its variant, and a match must cover every variant";
a method on the enum itself is the `_` arm. @F122 adds multiple dispatch. This
tier checks the OCaml-grade property — a missing case is a compile error that
*names* it — survives the move from single to multiple dispatch.

### F1_missing_combination_named

```
# bar: refuse "Rock, Paper"
enum Hand { Rock, Paper, Scissors }
fn beats(a: Rock, b: Scissors) -> boolean { true }
fn beats(a: Paper, b: Rock) -> boolean { true }
fn beats(a: Scissors, b: Paper) -> boolean { true }
fn main() {
  x: Hand = Rock; y: Hand = Paper;
  assert(!beats(x, y), "no definition for (Rock, Paper)");
}
```

### F2_enum_level_fallback_covers_combinations

```
# bar: pass
enum Hand { Rock, Paper, Scissors }
fn beats(a: Rock, b: Scissors) -> boolean { true }
fn beats(a: Paper, b: Rock) -> boolean { true }
fn beats(a: Scissors, b: Paper) -> boolean { true }
fn beats(a: Hand, b: Hand) -> boolean { false }
fn main() {
  x: Hand = Rock; y: Hand = Paper;
  assert(!beats(x, y), "fallback picked");
  assert(beats(Paper, Rock), "specific picked over fallback");
}
```

---

## Scope — OCaml's semantics, not its syntax

The bar takes what an OCaml program can SAY and leaves the notation behind.  Currying and
application by juxtaposition (`f x y`), `let … in` chains, `fun x ->` and `function`, `;` /
`;;` sequencing, `'a` type variables and the operator spellings (`::`, `@`, `|>`) are not
entries: each tier writes its capability in loft's own spelling, and a probe is never a
request for OCaml's notation.

---

## Tier H — Semantics a game author can use

What OCaml's type system makes a program state or refuse, outside generics, closures and
patterns (tiers A–C).

### H1_functional_record_update

OCaml expresses: `{ u with hp = 0 }` — a copy with one field changed, as one expression.

```loft
// @BAR: pass
struct Unit { hp: integer, x: integer, y: integer }
fn main() { u = Unit { hp: 10, x: 3, y: 4 }; d = Unit { hp: 0, ..u }; assert(d.hp == 0 && d.x == 3 && u.hp == 10, "update"); }
```

### H2_immutable_binding

OCaml expresses: every `let` binding is immutable; mutation needs a `ref` or a `mutable` field.

```loft
// @BAR: refuse "const"
fn main() { total: const integer = 5; total = 6; assert(total == 6, "rebound"); }
```

### H3_abstract_type

OCaml expresses: a signature `type t` hides the record behind the module's functions, so a
caller cannot read or build `t` except through them.  The probe imports a library `geo` whose
`pub struct Pt { x, y }` is built by `origin()` and changed by `moved(p)`.

```loft
// @BAR: refuse "x"
use geo;
fn main() { p = geo::moved(geo::origin()); assert(p.x == 1, "a field read from outside its library"); }
```

### H4_phantom_type_parameter

OCaml expresses: `type 'state door`, with `close : open door -> closed door` — a state that
exists only in the type.

```loft
// @BAR: refuse "Closed"
struct Open { u: integer }
struct Closed { u: integer }
struct Door<S> { name: text, state: S }
fn close(d: Door<Open>) -> Door<Closed> { Door { name: d.name, state: Closed { u: 0 } } }
fn main() { d = Door { name: "front", state: Closed { u: 0 } }; e = close(d); assert(e.name == "front", "closed twice"); }
```

### H5_structural_equality

OCaml expresses: `=` compares records and variants by value.

```loft
// @BAR: pass
struct Pt { x: integer, y: integer }
enum Shape { Circle { r: integer }, Dot }
fn main() {
  assert(Pt { x: 1, y: 2 } == Pt { x: 1, y: 2 }, "struct eq");
  a: Shape = Circle { r: 3 }; b: Shape = Circle { r: 3 }; c: Shape = Shape.Dot;
  assert(a == b && a != c, "variant eq");
}
```

### H6_recursion_as_the_loop

OCaml expresses: a call in tail position reuses the frame, so recursion runs to any depth.

```loft
// @BAR: pass
fn count(n: integer, acc: integer) -> integer { if n == 0 { acc } else { count(n - 1, acc + 1) } }
fn main() { assert(count(100000, 0) == 100000, "deep"); }
```

### H7_match_guard

OCaml expresses: `| Circle r when r > 10 -> "big"`.

```loft
// @BAR: pass
enum Shape { Circle { r: integer }, Dot }
fn size(s: Shape) -> text { match s { Circle { r } if r > 10 => "big", Circle { r } => "small {r}", Dot => "dot" } }
fn main() { assert(size(Circle { r: 20 }) == "big" && size(Circle { r: 2 }) == "small 2", "guard"); }
```

### H8_option_chaining

OCaml expresses: `let* h = half n in half h` over `option`.

```loft
// @BAR: pass
fn half(n: integer) -> integer? { if n % 2 == 0 { n / 2 } else { null } }
fn quarter(n: integer) -> integer? { h = half(n) ?? return null; half(h) }
fn main() { assert(quarter(12) == 3, "12"); assert(!quarter(6), "6 is not a quarter"); assert(!quarter(5), "5: half(5) is null"); }
```

### H9_mutually_recursive_types

OCaml expresses: `type dir = { entries : entry list } and entry = { sub : dir option }`.

```loft
// @BAR: pass
struct Dir { name: text, entries: vector<Entry> }
struct Entry { name: text, sub: Dir? }
fn count(d: const Dir) -> integer { n = 0; for e in d.entries { n += 1; if e.sub { n += count(e.sub) } } n }
fn main() {
  d = Dir { name: "root", entries: [Entry { name: "a" }, Entry { name: "b", sub: Dir { name: "b", entries: [Entry { name: "c" }] } }] };
  assert(count(d) == 3, "count {count(d)}");
}
```

### H10_partial_application

OCaml expresses: `let fire = damage 10 3` — a function with its first arguments filled in.  loft
has no currying (a call with fewer arguments is a default or another overload), so the probe
marks the open argument with `_`, which takes its type from `damage`'s signature.

```loft
// @BAR: pass
fn damage(base: integer, mult: integer, armor: integer) -> integer { base * mult - armor }
fn main() { fire = damage(10, 3, _); assert(fire(4) == 26 && fire(7) == 23, "partial"); }
```

---

## Tier G — Regression floor (documented PASS, keep green)

These are things the docs already show working. They are in the bar so that
work on tiers A–F cannot regress them unnoticed. Each is a straight lift of a
documented example; do not "improve" them.

| probe | source page | what it pins |
|---|---|---|
| G1_escaping_closure | 26-closures | `make_adder(10)` returned lambda keeps its capture |
| G2_closure_into_map_filter | 26-closures | capturing lambda handed to `map`/`filter` |
| G3_struct_field_holds_closure | 26-closures | `Stepper { advance: fn … }` |
| G4_single_T_bounded_user_type | 25-generics | `gen_max<T: Ordered>(Money, Money)` via `OpLt` |
| G5_walkable_tree_walk | 25-generics | `Crate` + `children` → `tree_walk` |
| G6_enum_exhaustiveness_error | 29-match | `# bar: refuse` — omitted variant is named |
| G7_guard_reads_binding | 29-match | `Circle { radius } if radius > 10` |
| G8_or_range_null_text_patterns | 29-match | the scalar pattern set |
| G9_tuple_scalar_pattern | 29-match | `(2, "b")` |
| G10_yield_from | 27-coroutines | generator delegation |
| G11_sequence_pattern | @F99 page | alternation / repetition / capture |
| G12_multiple_dispatch_basic | @F122 page | one name, two-parameter combination |
| G13_enum_fallback_method | 09-enum | `fn area(self: Shape)` as the `_` arm |

---

## Working rules for the agent

- Re-measure before believing this file. § Evaluation is the last measurement and names
  its commit; when you run the probes again, move it to OCAML_BAR-history.md and write the
  new one. The probe files and `make bar` are the baseline PR still owed — "OCAML_BAR
  baseline", no feature work in it.
- One probe file per entry, first line is the expectation, nothing else about
  the harness leaks into the probe.
- When a probe's proposed syntax cannot even be parsed, that is still FAIL, not
  "invalid probe". The probe is a request; the syntax is a placeholder.
- When a decision is taken that an entry is out of scope by design, do not
  delete it. Mark `WONTFIX`, cite its DESIGN_DECISIONS.md entry (the declined-features
  register), keep the probe as a `refuse` so the refusal stays tested.
- A tier only becomes part of `make ci` by an explicit decision recorded in
  COMPATIBILITY.md. Until then `make bar` is a report.
- Never mark PASS on one backend. Both or neither.
- Tier A's generics are @PLN165's (finished). What remains in tier A is a defect
  (loft#1868) or a refusal § Evaluation names, not a plan arc. <!-- doc-lint: ok -->
