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
**The two backends agreed on every cell but F13.**  31 of 40 pass.  A probe whose spelling is wrong for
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
| B9 `any` / `all` | **PASS** | `any(v, test)`, `all(v, test)` and `count_if(v, test)` over a vector; the method spelling `v.any(test)` is refused, and so is a generator as the first argument | `floor` | this probe |
| C1 generator return value | FAIL | refused: *"a generator has no `return` — it produces values only through `yield`"* | `low` | `(G-Return)` |
| C2 send a value in | FAIL | `got = yield x` — *"Expect token ;"*: `yield` is a statement; the spelling loft has is C4 | `low` | — |
| C3 yield an absent value | FAIL | `iterator<integer?>` refused: *"`iterator` elements are always dense"* | `low` | [COROUTINE.md CL-1](../COROUTINE.md#known-limitations) |
| C4 send through a shared record | **PASS** | the consumer writes a field of a record the generator holds, and the generator reads it at its next step; a rebind of the variable is not seen | `floor` | `(G-Arg-Share)`, `(G-Arg-Rebind)` |
| D1 second pass over a copy | **PASS** | a bind of an `operator next` type copies it | `floor` | `(B-Copy)` |
| D2 second pass over a generator | FAIL | `h = g` is a second name for one generator: the walk through `h` leaves `g` exhausted | `low` | `(G-Hold)` |
| D3 `peek` and a count | **PASS** | `peek(it)`, `it#count` on `iterator<integer[#count]>` | `floor` | `(I-Peek)`, `(I-Keep)` |
| D4 any cursor type | **PASS** | `<C: Steps>` and `vector<C.Item>` | `floor` | `(I-Cursor)` |
| D5 return a pipeline | **PASS** | the spelling is `yield from up(0, n * 2);`; a generator as the tail value is refused | `floor` | `(G-Return)`, `(G-Delegate)` |
| D6 combinator over any cursor | FAIL | `f: fn(C.Item) -> U` — *"Syntax error: unexpected '->'"*: a companion type is not read inside a function type | `low` | — |
| E1 `for … else` | FAIL | *"Expect token ;"*; with the closing `;` the refusal of a statement that writes no place | `won't` | @C211 |
| E2 append while walking | **PASS** | refused: *"Cannot add elements to 'w' while it is being iterated"* | `floor` | `(I-Write)` |
| E3 remove while walking | **PASS** | `x#remove` removes the current element and no element is skipped | `floor` | `(I-Remove)` |
| E4 insert into a hash while walking | **PASS** | the walk gives the entries it started with; the two new ones are kept and not visited | `floor` | `(I-Snapshot)` |
| F1 `count`, `repeat`, `cycle` | **PASS** | `cycle` keeps the items of its first pass in a `vector<T>` | `floor` | this probe |
| F2 `enumerate`, `starmap` | **PASS** | `iterator<(integer, T)>`; the function takes the two tuple members | `floor` | this probe |
| F3 `accumulate`, `pairwise` | **PASS** | a second `for` over the same cursor takes what the first left, so no nullable accumulator is needed | `floor` | `(I-Cursor)` |
| F4 `takewhile`, `dropwhile`, `filterfalse`, `islice` | **PASS** | `islice` numbers items with `x#count` | `floor` | this probe |
| F5 `batched`, `compress`, `chain.from_iterable` | **PASS** | `iterator<vector<T>>`; a `vector<iterator<T>>` forwarded with `yield from` | `floor` | `(G-Own)`, `(G-Hold)` |
| F6 `zip_longest` | **PASS** | the two fill values are parameters, as an item cannot be null | `floor` | this probe |
| F7 `product` | **PASS** | over two vectors: the second source is walked once per item of the first | `floor` | this probe |
| F8 `combinations` | **PASS** | the index walk, yielding a `vector<T>` | `floor` | this probe |
| F9 `permutations` | **PASS** | a generator that walks itself over the shorter rest | `floor` | this probe |
| F10 `groupby` | **PASS** | `peek(g)` decides whether the run goes on; a run is a `vector<T>`, and the key is bound `K: Equatable` | `floor` | `(I-Peek)` |
| F11 `any`, `all`, a count, `nth`, first match | **PASS** | plain generic functions; `any` stops at the first hit and leaves the rest in the cursor | `floor` | `(I-Cursor)` |
| F12 `tee` | **PASS** | two generators share one record holding the source and a buffer | `floor` | this probe |
| F13 `tee`, generic | FAIL | `--native` passes; the interpreter halts with *"panic: t.buf[i] is null"* | `open` | § Open defects |

### What the eight gaps come to

- **Missing from the standard library, writable today** (B2, B4): a lazy `map` and
  `filter`, and `zip`. B3, B6, B7 and tier F are each of them, and the rest of
  `itertools`, written in loft, generic, on both backends. A program's own `fn map<T, U>(self: iterator<T>, …) -> iterator<U>` is
  selected for a cursor receiver, so the lazy form can also carry the name `map`.  `any` and
  `all` take a vector and no cursor (B9).
- **Refused by a rule that records no rationale** (C1, C3, D2): `(G-Return)`, the dense item
  type and `(G-Hold)` each state the behaviour; no `DESIGN_DECISIONS.md` entry says why, so
  the rows read `low` and not `won't` ([README § Disposition](README.md#disposition--the-one-word-each-entry-carries)).
- **No spelling** (C2, D6). C2's capability has another one: C4.
- **Declined** (E1): a loop has no `else` arm, @C211.

### Open defects

Each fails on the interpreter and is right on `--native` unless it says otherwise; each has
its repro and its boundary in the issue.

| probe | what fails | issue |
|---|---|---|
| F13 | a generic generator appending to a vector field of its generic record argument reads the item back as null; the record with concrete types (F12) is right | [loft#2969](https://github.com/loft-lang/loft/issues/2969) <!-- doc-lint: ok --> |
| a look-ahead `takewhile` | `peek` on a cursor inside a generic generator panics; the generator for one item type is right | [loft#2967](https://github.com/loft-lang/loft/issues/2967) <!-- doc-lint: ok --> |
| a sliding window | a vector rebound to a comprehension over itself inside a generic generator corrupts a store, and the C backend refuses the program; `held.remove(0)` is right on both | [loft#2968](https://github.com/loft-lang/loft/issues/2968) <!-- doc-lint: ok --> |

The `iter` library (loft-libs-core) is written around the three: its `take_while` and `zip`
take one item they do not give, its `windows` removes the first item in place, and it has no
`tee`.

### Diagnostics the probes met

Each of these is a refusal that is right and a message that names the wrong thing:

| probe | written | the message | what the programmer needs to hear |
|---|---|---|---|
| B2 | `m#next` on a vector | *"`m#next` is no longer a position: the byte offset after the item last taken is `m#after`"* | `m` is a vector; a cursor over it is `m as iterator<integer>` <!-- doc-lint: ok --> |
| B8 | `sum(up(1, 5))` | *"`sum` cannot tell what T is — no argument's type names it"* | `sum` takes a vector; fold a generator with `reduce` |
| D5 | a generator call as the tail value | *"`for v in <generator>() { yield v; }` forwards another generator's values"* | `yield from <generator>();` is the shorter form of the same |
| E1 | `for … { } else { }` with no closing `;` | *"Expect token ;"* | a loop has no `else` arm; the message that says so is reached only with the `;` written |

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

Python: `any(x > 2 for x in v)`, `all(...)`.  loft has both as calls over a vector, with
`count_if` beside them; the probe is scored in that spelling.

```loft
// @BAR: pass
fn main() {
  v = [1, 2, 3, 4];
  a = any(v, |x| { x > 3 });
  b = all(v, |x| { x > 3 });
  c = count_if(v, |x| { x > 2 });
  assert(a and !b and c == 2, "vector: {a} {b} {c}");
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

### C4_send_through_a_shared_record

The capability of C2 in the spelling loft has. The third step shows that a rebind of the
consumer's variable does not reach the generator.

```loft
// @BAR: pass
struct Inbox { v: integer }
fn running_total(inbox: Inbox) -> iterator<integer> {
  total = 0;
  #endless "the consumer stops asking"
  while true { total += inbox.v; yield total; }
}
fn main() {
  inbox = Inbox { v: 10 };
  g = running_total(inbox);
  a = g#next ?? 0;
  inbox.v = 5;
  b = g#next ?? 0;
  inbox = Inbox { v: 100 };
  c = g#next ?? 0;
  assert(a == 10 and b == 15 and c == 20, "a {a} b {b} c {c}");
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

Python: `for … else` runs the `else` arm when no `break` did.  loft declines the arm (@C211):
a search that can miss is a function answering `T?`.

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

## Tier F — The rest of `itertools`, written once

Each routine below is a loft generator or a plain generic function, with the call that
proves it. None is in the standard library for a cursor: `any`, `all` and `count_if` there
take a vector.

### F1_count_repeat_cycle

`itertools.count`, `repeat`, `cycle`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn count_from(start: integer, step: integer = 1) -> iterator<integer> { i = start; #endless "the consumer stops" while true { yield i; i += step; } }
fn repeat<T>(x: T, n: integer) -> iterator<T> { for _ in 0..n { yield x; } }
fn cycle<T>(g: iterator<T>) -> iterator<T> {
  saved: vector<T> = [];
  #ends "g ends"
  for x in g { saved += [x]; yield x; }
  if len(saved) > 0 { #endless "the consumer stops" while true { for x in saved { yield x; } } }
}
fn main() {
  a = ""; #ends "the break" for x in count_from(10, 5) { if x > 25 { break; } a += "{x},"; }
  b = ""; #ends "repeat ends" for x in repeat("ab", 3) { b += x; }
  c = ""; #ends "the break" for x in cycle(up(1, 4)) { if x#count >= 7 { break; } c += "{x}"; }
  assert(a == "10,15,20,25," and b == "ababab" and c == "1231231", "a {a} b {b} c {c}");
}
```

### F2_enumerate_starmap

`enumerate` as a function, with a start, and `itertools.starmap`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn enumerate<T>(g: iterator<T>, start: integer = 0) -> iterator<(integer, T)> { #ends "g ends" for x in g { yield (start + x#count, x); } }
fn starmap<A, B, U>(g: iterator<(A, B)>, f: fn(A, B) -> U) -> iterator<U> { #ends "g ends" for p in g { (a, b) = p; yield f(a, b); } }
fn main() {
  v = ["a", "b", "c"];
  s = ""; #ends "ends" for p in enumerate(v as iterator<text>, 1) { (i, x) = p; s += "{i}{x},"; }
  t = ""; #ends "ends" for x in starmap(enumerate(up(5, 8)), |i, n| { i * n }) { t += "{x},"; }
  assert(s == "1a,2b,3c," and t == "0,6,14,", "s {s} t {t}");
}
```

### F3_accumulate_pairwise

`itertools.accumulate` and `pairwise`. Each needs the first item before the loop.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn accumulate<T>(g: iterator<T>, f: fn(T, T) -> T) -> iterator<T> {
  #ends "g ends"
  for first in g { acc = first; yield acc; #ends "g ends" for x in g { acc = f(acc, x); yield acc; } }
}
fn pairwise<T>(g: iterator<T>) -> iterator<(T, T)> {
  #ends "g ends"
  for first in g { prev = first; #ends "g ends" for x in g { yield (prev, x); prev = x; } }
}
fn main() {
  s = ""; #ends "ends" for x in accumulate(up(1, 6), |a, b| { a + b }) { s += "{x},"; }
  t = ""; #ends "ends" for p in pairwise(up(1, 5)) { (a, b) = p; t += "{a}{b},"; }
  e = 0; #ends "ends" for _ in pairwise(up(1, 2)) { e += 1; }
  assert(s == "1,3,6,10,15," and t == "12,23,34," and e == 0, "s {s} t {t} e {e}");
}
```

### F4_takewhile_dropwhile_filterfalse_islice

`itertools.takewhile`, `dropwhile`, `filterfalse` and `islice(start, stop, step)`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn take_while<T>(g: iterator<T>, p: fn(T) -> boolean) -> iterator<T> { #ends "g ends" for x in g { if !p(x) { break; } yield x; } }
fn drop_while<T>(g: iterator<T>, p: fn(T) -> boolean) -> iterator<T> {
  dropping = true;
  #ends "g ends"
  for x in g { if dropping and p(x) { continue; } dropping = false; yield x; }
}
fn filter_false<T>(g: iterator<T>, p: fn(T) -> boolean) -> iterator<T> { #ends "g ends" for x in g if !p(x) { yield x; } }
fn islice<T>(g: iterator<T>, start: integer, stop: integer, step: integer = 1) -> iterator<T> {
  #ends "stop items"
  for x in g { i = x#count; if i >= stop { break; } if i >= start and (i - start) % step == 0 { yield x; } }
}
fn main() {
  a = ""; #ends "ends" for x in take_while(up(1, 9), |n| { n < 4 }) { a += "{x}"; }
  b = ""; #ends "ends" for x in drop_while(up(1, 9), |n| { n < 4 }) { b += "{x}"; }
  c = ""; #ends "ends" for x in filter_false(up(1, 9), |n| { n % 2 == 0 }) { c += "{x}"; }
  d = ""; #ends "ends" for x in islice(up(0, 100), 2, 11, 3) { d += "{x},"; }
  assert(a == "123" and b == "45678" and c == "1357" and d == "2,5,8,", "a {a} b {b} c {c} d {d}");
}
```

### F5_batched_compress_chain_all

`itertools.batched`, `compress` and `chain.from_iterable`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn batched<T>(g: iterator<T>, n: integer) -> iterator<vector<T>> {
  b: vector<T> = [];
  #ends "g ends"
  for x in g { b += [x]; if len(b) == n { yield b; b = []; } }
  if len(b) > 0 { yield b; }
}
fn compress<T>(g: iterator<T>, keep: iterator<boolean>) -> iterator<T> {
  #ends "the shorter ends"
  for x in g { k = keep#next ?? break; if k { yield x; } }
}
fn chain_all<T>(gs: vector<iterator<T>>) -> iterator<T> { for g in gs { yield from g; } }
fn main() {
  a = ""; #ends "ends" for b in batched(up(1, 8), 3) { a += "{b}"; }
  sel = [true, false, true, true];
  c = ""; #ends "ends" for x in compress(up(1, 9), sel as iterator<boolean>) { c += "{x}"; }
  d = ""; #ends "ends" for x in chain_all([up(1, 3), up(7, 9), up(4, 5)]) { d += "{x}"; }
  assert(a == "[1,2,3][4,5,6][7]" and c == "134" and d == "12784", "a {a} c {c} d {d}");
}
```

### F6_zip_longest

`itertools.zip_longest(a, b, fillvalue=…)`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn zip_longest<A, B>(a: iterator<A>, b: iterator<B>, fill_a: A, fill_b: B) -> iterator<(A, B)> {
  #ends "both end"
  while true {
    x = a#next;
    y = b#next;
    if x == null and y == null { break; }
    yield (x ?? fill_a, y ?? fill_b);
  }
}
fn main() {
  v = ["x", "y"];
  s = ""; #ends "ends" for p in zip_longest(up(1, 5), v as iterator<text>, 0, "-") { (n, t) = p; s += "{n}{t},"; }
  assert(s == "1x,2y,3-,4-,", "s {s}");
}
```

### F7_product

`itertools.product(a, b)`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn product<A, B>(a: vector<A>, b: vector<B>) -> iterator<(A, B)> { for x in a { for y in b { yield (x, y); } } }
fn main() {
  s = ""; #ends "ends" for p in product([1, 2], ["a", "b", "c"]) { (n, t) = p; s += "{n}{t} "; }
  assert(s == "1a 1b 1c 2a 2b 2c ", "s {s}");
}
```

### F8_combinations

`itertools.combinations(v, r)`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn combinations<T>(v: vector<T>, r: integer) -> iterator<vector<T>> {
  n = len(v);
  if r >= 0 and r <= n {
    idx = [for i in 0..r { i }];
    done = false;
    #ends "the last combination"
    while !done {
      yield [for i in idx { v[i]! }];
      k = r - 1;
      #ends "k passes the front"
      while k >= 0 and idx[k]! == k + n - r { k -= 1; }
      if k < 0 { done = true; } else {
        idx[k] = idx[k]! + 1;
        for j in k + 1..r { idx[j] = idx[j - 1]! + 1; }
      }
    }
  }
}
fn main() {
  s = ""; #ends "ends" for c in combinations(["a", "b", "c", "d"], 2) { s += "{c[0]}{c[1]} "; }
  n = 0; #ends "ends" for _ in combinations([1, 2, 3, 4, 5], 3) { n += 1; }
  z = 0; #ends "ends" for _ in combinations([1, 2], 0) { z += 1; }
  assert(s == "ab ac ad bc bd cd " and n == 10 and z == 1, "s {s} n {n} z {z}");
}
```

### F9_permutations

`itertools.permutations(v)`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn permutations<T>(v: vector<T>) -> iterator<vector<T>> {
  if len(v) <= 1 { yield v; } else {
    for i in 0..len(v) {
      rest = [for x in v if x#index != i { x }];
      #ends "the rest is shorter"
      for p in permutations(rest) { out = [v[i]]; out += p; yield out; }
    }
  }
}
fn main() {
  s = ""; #ends "ends" for p in permutations([1, 2, 3]) { s += "{p[0]}{p[1]}{p[2]} "; }
  assert(s == "123 132 213 231 312 321 ", "s {s}");
}
```

### F10_group_by

`itertools.groupby(g, key)`: runs of equal keys, in source order.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn group_by<T, K: Equatable>(g: iterator<T>, key: fn(T) -> K) -> iterator<(K, vector<T>)> {
  #ends "g ends"
  for first in g {
    k = key(first);
    run = [first];
    #ends "the key changes or g ends"
    while true { nx = peek(g) ?? break; if key(nx) != k { break; } run += [nx]; _ = g#next; }
    yield (k, run);
  }
}
fn main() {
  v = ["apple", "avocado", "banana", "blueberry", "cherry", "apricot"];
  s = ""; #ends "ends" for p in group_by(v as iterator<text>, |w| { w[0..1] }) { (k, run) = p; s += "{k}:{len(run)} "; }
  assert(s == "a:2 b:2 c:1 a:1 ", "s {s}");
}
```

### F11_reducers

The built-ins that consume an iterator: `any`, `all`, a count, the n-th item, the first match,
and `max` by `reduce`.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
fn any<T>(g: iterator<T>, p: fn(T) -> boolean) -> boolean { #ends "g ends" for x in g { if p(x) { return true; } } false }
fn all<T>(g: iterator<T>, p: fn(T) -> boolean) -> boolean { #ends "g ends" for x in g { if !p(x) { return false; } } true }
fn count_items<T>(g: iterator<T>) -> integer { n = 0; #ends "g ends" for _ in g { n += 1; } n }
fn nth<T>(g: iterator<T>, n: integer) -> T? { #ends "g ends" for x in g { if x#count == n { return x; } } null }
fn first_where<T>(g: iterator<T>, p: fn(T) -> boolean) -> T? { #ends "g ends" for x in g if p(x) { return x; } null }
fn main() {
  g = up(1, 100);
  a = any(g, |n| { n == 5 });
  rest = g#next ?? -1;
  assert(a and rest == 6, "any stops at the first hit: {a} {rest}");
  assert(!all(up(1, 9), |n| { n < 5 }) and all(up(1, 5), |n| { n < 5 }), "all");
  assert(count_items(up(3, 10)) == 7, "count");
  assert((nth(up(10, 20), 3) ?? -1) == 13 and nth(up(10, 12), 9) == null, "nth");
  assert((first_where(up(1, 50), |n| { n * n > 200 }) ?? -1) == 15, "first_where");
  m = up(4, 9).reduce(0, |a, b| { if b > a { b } else { a } });
  assert(m == 8, "max by reduce {m}");
}
```

### F12_tee

`itertools.tee`: two passes over one source, each at its own position.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
struct Tee { buf: vector<integer>, src: iterator<integer> }
fn side(t: Tee) -> iterator<integer> {
  i = 0;
  #ends "the source ends"
  while true {
    if i >= len(t.buf) { x = t.src#next ?? break; t.buf += [x]; }
    yield t.buf[i]!;
    i += 1;
  }
}
fn main() {
  t = Tee { buf: [], src: up(1, 5) };
  a = side(t);
  b = side(t);
  s = "{a#next ?? 0}{a#next ?? 0}{b#next ?? 0}{a#next ?? 0}";
  #ends "ends"
  for x in b { s += "{x}"; }
  s += "|{a#next ?? 0}{a#next ?? 0}";
  assert(s == "1213234|40", "s {s}");
}
```

### F13_tee_generic

The same, generic over the item, cut down to one side.

```loft
// @BAR: pass
fn up(a: integer, b: integer) -> iterator<integer> { for i in a..b { yield i; } }
struct Tee<T> { buf: vector<T>, src: iterator<T> }
fn side<T>(t: Tee<T>) -> iterator<T> { i = 0; #ends "src ends" while true { if i >= len(t.buf) { x = t.src#next ?? break; t.buf += [x]; } yield t.buf[i]!; i += 1; } }
fn main() { t = Tee { buf: [], src: up(1, 5) }; s = ""; #ends "ends" for x in side(t) { s += "{x}"; } assert(s == "1234" and len(t.buf) == 4, "s {s} len {len(t.buf)}"); }
```
