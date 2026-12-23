<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# PYTHON_BAR — what Python's iterators let a program SAY, measured against loft

**What this document is:** a bar, not a plan. It takes one part of Python — the iterator
protocol, generators, the lazy built-ins and `itertools` — and asks whether a loft program says
the same thing, and as shortly at the use site. Every entry is a small program that either
runs green on both backends or is refused with a named diagnostic; nothing here is a
commitment to implement.

**Audience:** the coding agent. The method, the expectation line and the scoring are
[OCAML_BAR.md § 0](OCAML_BAR.md#0-how-probes-work)'s; read that first.

**Where the position lives.** The user-facing cut of this subject is
[vs Python § 15](../../00-vs-python.html#iterators), kept by
`tests/comparisons/iterators.loft`; the subject row is
[SUBJECTS.md](../SUBJECTS.md#subjects-with-no-recorded-rationale). The language reference is
[LOFT_CONTROL.md § Custom iterators](../LOFT_CONTROL.md#custom-iterators-i13) and
[COROUTINE.md](../COROUTINE.md); the rules are `formal/iteration.md` and `formal/coroutines.md`.

---

## Evaluation

Measured at `c7f2d2d71`, every probe on both backends, from a scratch directory. <!-- doc-lint: ok -->
**The two backends agreed on every cell.**  17 of 26 pass.  A probe whose spelling is wrong for
a capability loft has is scored in the real spelling, and the row names it.

| entry | measured | what answered | disposition | where |
|---|---|---|---|---|
| A1 user type protocol | **PASS** | `operator next(self) -> integer?`; null ends the walk and `c#next ?? -7` is the default | `floor` | `(I-Cursor)` |
| A2 `iter` of a collection | **PASS** | `v as iterator<integer>`; the `for` goes on where `it#next` stopped | `floor` | `(I-Cursor)` |
| A3 generator resumes | **PASS** | `yield`, `yield from`, `exhausted(g)` | `floor` | `(G-Next)`, `(G-Delegate)` |
| A4 `next(g)` as a function | **PASS** | refused: *"`next(g)` is not the step: a cursor steps with `#next` after the place that holds it, `g#next`"* | `floor` | `(I-Cursor)` |
| B1 filtered comprehension | **PASS** | `[for x in v if c { e }]` | `floor` | `(I-Comp)` |
| B2 `map` is lazy | FAIL | `gen.map(f)` is a `vector<integer>`, built at once; `m#next` on it is refused | `low` | `(I-Map)` |
| B3 lazy `map` written once | **PASS** | two generic generator functions on `iterator<T>`, a capturing lambda, items made on demand | `floor` | this probe |
| B4 `zip` | FAIL | *"Unknown function zip"* | `low` | — |
| B5 `enumerate` | **PASS** | the spelling is `x#index`, and `x#last` answers the last element | `floor` | `(I-Index)`, `(I-Last)` |
| B6 `itertools` written once | **PASS** | `take`, `mapg`, `keep`, `chain` as generic generators over an endless source | `floor` | this probe |
| B7 `zip` written once | **PASS** | `iterator<(A, B)>`, destructured in the loop body | `floor` | this probe |
| B8 fold a generator | **PASS** | the spelling is `g.reduce(0, f)`; `sum(g)` is refused, as `sum` takes a vector | `floor` | `(I-Reduce)` |
| B9 `any` / `all` | FAIL | *"Unknown field vector<integer>.any"* | `low` | — |
| C1 generator return value | FAIL | refused: *"a generator has no `return` — it produces values only through `yield`"* | `low` | `(G-Return)` |
| C2 send a value in | FAIL | `got = yield x` — *"Expect token ;"*: `yield` is a statement | `low` | — |
| C3 yield an absent value | FAIL | `iterator<integer?>` refused: *"`iterator` elements are always dense"* | `low` | [COROUTINE.md CL-1](../COROUTINE.md#known-limitations) |
| D1 second pass over a copy | **PASS** | a bind of an `operator next` type copies it | `floor` | `(B-Copy)` |
| D2 second pass over a generator | FAIL | `h = g` is a second name for one generator: the walk through `h` leaves `g` exhausted | `low` | `(G-Hold)` |
| D3 `peek` and a count | **PASS** | `peek(it)`, `it#count` on `iterator<integer[#count]>` | `floor` | `(I-Peek)`, `(I-Keep)` |
| D4 any cursor type | **PASS** | `<C: Steps>` and `vector<C.Item>` | `floor` | `(I-Cursor)` |
| D5 return a pipeline | **PASS** | the spelling is `yield from up(0, n * 2);`; a generator as the tail value is refused | `floor` | `(G-Return)`, `(G-Delegate)` |
| D6 combinator over any cursor | FAIL | `f: fn(C.Item) -> U` — *"Syntax error: unexpected '->'"*: a companion type is not read inside a function type | `low` | — |
| E1 `for … else` | FAIL | *"Expect token ;"* | `low` | — |
| E2 append while walking | **PASS** | refused: *"Cannot add elements to 'w' while it is being iterated"* | `floor` | `(I-Write)` |
| E3 remove while walking | **PASS** | `x#remove` removes the current element and no element is skipped | `floor` | `(I-Remove)` |
| E4 insert into a hash while walking | **PASS** | the walk gives the entries it started with; the two new ones are kept and not visited | `floor` | `(I-Snapshot)` |

### What the nine gaps come to

- **Missing from the standard library, writable today** (B2, B4, B9): a lazy `map` and
  `filter`, `zip`, `any` and `all`. B3, B6 and B7 are each of them written in loft, generic,
  on both backends. A program's own `fn map<T, U>(self: iterator<T>, …) -> iterator<U>` is
  selected for a cursor receiver, so the lazy form can also carry the name `map`.
- **Refused by a rule that records no rationale** (C1, C3, D2): `(G-Return)`, the dense item
  type and `(G-Hold)` each state the behaviour; no `DESIGN_DECISIONS.md` entry says why, so
  the rows read `low` and not `won't` ([README § Disposition](README.md#disposition--the-one-word-each-entry-carries)).
- **No spelling** (C2, D6, E1).

### Diagnostics the probes met

Each of these is a refusal that is right and a message that names the wrong thing:

| probe | written | the message | what the programmer needs to hear |
|---|---|---|---|
| B2 | `m#next` on a vector | *"`m#next` is no longer a position: the byte offset after the item last taken is `m#after`"* | `m` is a vector; a cursor over it is `m as iterator<integer>` <!-- doc-lint: ok --> |
| B8 | `sum(up(1, 5))` | *"`sum` cannot tell what T is — no argument's type names it"* | `sum` takes a vector; fold a generator with `reduce` |
| D5 | a generator call as the tail value | *"`for v in <generator>() { yield v; }` forwards another generator's values"* | `yield from <generator>();` is the shorter form of the same |

### A yielded null

C3 measures the type. The value still passes: a generator that yields a null local warns at
the `yield` (*"a nullable `integer?` is stored into the yielded value of the non-null type"*),
a `for` over it runs the body three times, and `g#next` answers null with `exhausted(g)` still
false — CL-1 as [COROUTINE.md](../COROUTINE.md#known-limitations) states it.

---

## Tier A — The protocol (regression floor)

Python's protocol is two methods: `__iter__` hands out an iterator and `__next__` steps it,
raising `StopIteration` at the end. `iter(x)` and `next(it[, default])` are the functions over it.

### A1_user_type_protocol

Python: a class with `__next__`; `next(it, -7)` answers the default at the end.

```loft
// @BAR: pass
struct Countdown { n: integer }
operator next(self: Countdown) -> integer? { if self.n <= 0 { return null; } self.n -= 1; self.n + 1 }
fn main() {
  c = Countdown { n: 3 };
  s = "";
  #ends "n reaches 0"
  for x in c { s += "{x},"; }
  d = c#next ?? -7;
  assert(s == "3,2,1," and d == -7, "walk {s} default {d}");
}
```

### A2_iter_of_a_collection

Python: `it = iter(v); next(it)`, then `for x in it` takes the rest.

```loft
// @BAR: pass
fn main() {
  v = [10, 20, 30, 40];
  it = v as iterator<integer>;
  a = it#next ?? -1;
  s = "";
  for x in it { s += "{x},"; }
  assert(a == 10 and s == "20,30,40,", "first {a} rest {s}");
}
```

### A3_generator_resumes

Python: a generator function, `yield from`, and a `for` over a generator already stepped once.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn both() -> iterator<integer> { yield from up(1, 3); yield from up(10, 12); }
fn main() {
  g = both();
  a = g#next ?? -1;
  s = "";
  #ends "both() ends"
  for x in g { s += "{x},"; }
  assert(a == 1 and s == "2,10,11," and exhausted(g), "first {a} rest {s}");
}
```

### A4_next_as_a_function

Python spells the step `next(g)`. loft refuses that spelling and names its own.

```loft
// @BAR: refuse "g#next"
fn up() -> iterator<integer> { for i in 0..3 { yield i; } }
fn main() { g = up(); x = next(g); assert(x == 0, "x {x}"); }
```

## Tier B — Lazy combinators and `itertools`

Python's `map`, `filter` and `zip` are lazy, a generator expression is a lazy comprehension,
and `itertools` holds `chain`, `islice`, `takewhile`, `count`, `accumulate` and the rest.

### B1_filtered_comprehension

Python: `[x * 10 for x in v if x % 2 == 1]`.

```loft
// @BAR: pass
fn main() {
  v = [1, 2, 3, 4, 5];
  c = [for x in v if x % 2 == 1 { x * 10 }];
  assert("{c}" == "[10,30,50]", "c {c}");
}
```

### B2_map_is_lazy

Python: `m = map(f, gen)` is an iterator; `next(m)` runs `f` once.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn main() {
  m = up(1, 4).map(|x| { x * 2 });
  a = m#next ?? 0;
  assert(a == 2, "a {a}");
}
```

### B3_lazy_map_written_once

The same capability written in loft: two generic generator functions, called as
methods, with a capturing lambda. The log shows each item is made when it is asked for.

```loft
// @BAR: pass
struct Log { t: text }
fn lazy_map<T, U>(self: iterator<T>, f: fn(T) -> U) -> iterator<U> { #ends "self ends" for x in self { yield f(x); } }
fn lazy_filter<T>(self: iterator<T>, p: fn(T) -> boolean) -> iterator<T> { #ends "self ends" for x in self if p(x) { yield x; } }
fn src(l: Log) -> iterator<integer> { for i in 1..5 { l.t += "make{i} "; yield i; } }
fn main() {
  l = Log { t: "" };
  k = 10;
  #ends "src ends"
  for x in src(l).lazy_filter(|n| { n % 2 == 0 }).lazy_map(|n| { n * k }) { l.t += "use{x} "; }
  assert(l.t == "make1 make2 use20 make3 make4 use40 ", "order: {l.t}");
}
```

### B4_zip

Python: `for n, t in zip(a, b)` stops at the shorter source.

```loft
// @BAR: pass
fn main() {
  a = [1, 2, 3];
  b = ["x", "y"];
  s = "";
  for p in zip(a, b) { (n, t) = p; s += "{n}{t},"; }
  assert(s == "1x,2y,", "s {s}");
}
```

### B5_enumerate

Python: `for i, x in enumerate(v)`; the last element needs a length test.

```loft
// @BAR: pass
fn main() {
  s = "";
  for x in ["a", "b", "c"] { s += "{x#index}{x}{if x#last { "." } else { "," }}"; }
  assert(s == "0a,1b,2c.", "s {s}");
}
```

### B6_itertools_written_once

`islice`, `map`, `filter` and `chain` written once, generic over the item, composed
over an endless source.

```loft
// @BAR: pass
fn take<T>(g: iterator<T>, n: integer) -> iterator<T> {
  if n > 0 { #ends "n items" for x in g { yield x; if x#count + 1 >= n { break; } } }
}
fn mapg<T, U>(g: iterator<T>, f: fn(T) -> U) -> iterator<U> { #ends "g ends" for x in g { yield f(x); } }
fn keep<T>(g: iterator<T>, p: fn(T) -> boolean) -> iterator<T> { #ends "g ends" for x in g if p(x) { yield x; } }
fn chain<T>(a: iterator<T>, b: iterator<T>) -> iterator<T> { yield from a; yield from b; }
fn naturals() -> iterator<integer> { i = 0; #endless "the consumer stops" while true { yield i; i += 1; } }
fn main() {
  s = "";
  #ends "take ends it"
  for x in take(mapg(keep(naturals(), |n| { n % 3 == 0 }), |n| { n * n }), 4) { s += "{x},"; }
  v = [7, 8];
  t = "";
  #ends "both end"
  for x in chain(v as iterator<integer>, take(naturals(), 2)) { t += "{x},"; }
  assert(s == "0,9,36,81," and t == "7,8,0,1,", "s {s} t {t}");
}
```

### B7_zip_written_once

`zip` written once over two item types, yielding a tuple.

```loft
// @BAR: pass
fn zip2<A, B>(a: iterator<A>, b: iterator<B>) -> iterator<(A, B)> {
  #ends "the shorter ends"
  while true { x = a#next ?? break; y = b#next ?? break; yield (x, y); }
}
fn main() {
  a = [1, 2, 3];
  b = ["x", "y"];
  s = "";
  #ends "zip2 ends"
  for p in zip2(a as iterator<integer>, b as iterator<text>) { (n, t) = p; s += "{n}{t},"; }
  assert(s == "1x,2y,", "s {s}");
}
```

### B8_fold_a_generator

Python: `sum(gen)` folds an iterator without building a list.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn main() { t = up(1, 5).reduce(0, |a, b| { a + b }); assert(t == 10, "t {t}"); }
```

### B9_any_all

Python: `any(x > 2 for x in v)`, `all(...)`.

```loft
// @BAR: pass
fn main() {
  v = [1, 2, 3];
  assert(v.any(|x| { x > 2 }) and !v.all(|x| { x > 2 }), "any and all");
}
```

## Tier C — A generator as a coroutine

A Python generator also receives: `g.send(v)` makes `v` the value of the `yield` expression,
`return v` ends it with a value (`StopIteration.value`, the value of `yield from`), and it
may yield `None` like any other value.

### C1_generator_return_value

Python: `return 5` inside a generator.

```loft
// @BAR: pass
fn g() -> iterator<integer> { yield 1; return 5; }
fn main() { h = g(); a = h#next ?? 0; assert(a == 1, "a {a}"); }
```

### C2_send_a_value_in

Python: `got = yield x` and `g.send(21)`. The probe uses the smallest spelling that
would say it.

```loft
// @BAR: pass
fn echo() -> iterator<integer> { got = 0; #endless "the consumer stops" while true { got = yield got * 2; } }
fn main() { g = echo(); a = g#next ?? -1; b = g.send(21) ?? -1; assert(a == 0 and b == 42, "a {a} b {b}"); }
```

### C3_yield_an_absent_value

Python: `yield None` in the middle; the consumer sees three items.

```loft
// @BAR: pass
fn g() -> iterator<integer?> { yield 1; yield null; yield 3; }
fn main() {
  n = 0;
  #ends "g ends"
  for _ in g() { n += 1; }
  assert(n == 3, "n {n}");
}
```

## Tier D — A cursor as a value

A Python iterator is an object: a second name aliases it, `itertools.tee` and `copy` make a
second pass, and a plain function may build one and return it.

### D1_second_pass_over_a_copy

A type with `operator next` is a value: a bind copies it, so each copy walks on its own.

```loft
// @BAR: pass
struct Countdown { n: integer }
operator next(self: Countdown) -> integer? { if self.n <= 0 { return null; } self.n -= 1; self.n + 1 }
fn main() {
  c = Countdown { n: 3 };
  d = c;
  s = ""; #ends "n reaches 0" for x in d { s += "{x}"; }
  t = ""; #ends "n reaches 0" for x in c { t += "{x}"; }
  assert(s == "321" and t == "321", "copy {s} original {t}");
}
```

### D2_second_pass_over_a_generator

Python: `a, b = itertools.tee(g)` gives two passes. loft has no spelling for it; the
probe asks whether a bind makes the second pass.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn main() {
  g = up(1, 4);
  h = g;
  s = ""; #ends "up ends" for x in h { s += "{x}"; }
  t = ""; #ends "up ends" for x in g { t += "{x}"; }
  assert(s == "123" and t == "123", "copy {s} original '{t}'");
}
```

### D3_peek_and_count

Python needs `more_itertools.peekable` to look ahead, and a counter of its own.

```loft
// @BAR: pass
fn main() {
  v = [10, 20, 30];
  it = v as iterator<integer[#count]>;
  a = it#next ?? -1;
  p = peek(it) ?? -1;
  b = it#next ?? -1;
  assert(a == 10 and p == 20 and b == 20 and it#count == 2, "a {a} p {p} b {b} count {it#count}");
}
```

### D4_any_cursor_type

Python: a function over "any iterable", by duck typing. loft bounds on `Steps`.

```loft
// @BAR: pass
struct Countdown { n: integer }
operator next(self: Countdown) -> integer? { if self.n <= 0 { return null; } self.n -= 1; self.n + 1 }
fn howmany<C: Steps>(c: C) -> integer { t = 0; #ends "c ends" for _ in c { t += 1; } t }
fn listed<C: Steps>(c: C) -> vector<C.Item> { [for x in c { x }] }
fn main() {
  n = howmany(Countdown { n: 4 });
  l = listed(Countdown { n: 3 });
  assert(n == 4 and "{l}" == "[3,2,1]", "n {n} l {l}");
}
```

### D5_return_a_pipeline

Python: a plain function returns an iterator it built, `def twice(n): return up(0, n * 2)`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn twice(n: integer) -> iterator<integer> { yield from up(0, n * 2); }
fn main() { s = ""; #ends "twice ends" for x in twice(2) { s += "{x},"; } assert(s == "0,1,2,3,", "s {s}"); }
```

### D6_combinator_over_any_cursor

One lazy combinator over EVERY cursor type, a `Steps` type included, without `as`.

```loft
// @BAR: pass
struct Countdown { n: integer }
operator next(self: Countdown) -> integer? { if self.n <= 0 { return null; } self.n -= 1; self.n + 1 }
fn lazy_map<C: Steps, U>(self: C, f: fn(C.Item) -> U) -> iterator<U> { #ends "self ends" for x in self { yield f(x); } }
fn main() {
  s = "";
  #ends "n reaches 0"
  for x in Countdown { n: 3 }.lazy_map(|n| { n * 2 }) { s += "{x},"; }
  assert(s == "6,4,2,", "s {s}");
}
```

## Tier E — Loop forms around a walk

Python allows a list to change under its own loop and lets the loop carry an `else` arm.

### E1_for_else

Python: `for … else` runs the `else` arm when no `break` did.

```loft
// @BAR: pass
fn main() {
  hit = false;
  for x in [1, 2, 3] { if x == 9 { break; } } else { hit = true; }
  assert(hit, "the else arm runs when no break did");
}
```

### E2_append_while_walking

Python appends to the list being walked and visits the new elements. loft refuses it.

```loft
// @BAR: refuse "while it is being iterated"
fn main() {
  w = [1, 2, 3];
  for x in w { if x == 1 { w += [99]; } }
  assert(len(w) == 4, "len {len(w)}");
}
```

### E3_remove_while_walking

Python: removing from a list under its loop skips the next element.

```loft
// @BAR: pass
fn main() {
  v = [1, 2, 3, 4, 5, 6];
  s = "";
  for x in v { if x % 2 == 0 { x#remove; } else { s += "{x},"; } }
  assert(s == "1,3,5," and "{v}" == "[1,3,5]", "walked {s} left {v}");
}
```

### E4_insert_into_a_hash_while_walking

Python: inserting into a dict under its loop raises `RuntimeError`.

```loft
// @BAR: pass
struct E { k: integer, v: text }
fn main() {
  h: hash<E[k]> = [E { k: 2, v: "b" }, E { k: 1, v: "a" }];
  t = "";
  for e in h { t += "{e.k}{e.v},"; if e.k == 1 { h += [E { k: 0, v: "z" }, E { k: 5, v: "q" }]; } }
  assert(t == "1a,2b," and len(h) == 4, "walked {t} len {len(h)}");
}
```
