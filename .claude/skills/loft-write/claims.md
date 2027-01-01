<!-- the claims of the loft-write skill as programs: read when the skill and loft disagree -->
# loft-write: the claims, as programs

What the [loft-write skill](SKILL.md) says about loft, each as a small program that shows it.  After
a change of the language or of the skill, run them all:

```bash
scripts/skill_claims.py                 # every claim, on the interpreter and compiled
scripts/skill_claims.py --only cursor   # the ones about one subject
```

A claim is a heading, a quote of the skill (`says`), and what the program does: `answers` is the end
of what it prints, `warns` a part of the warning (its code, where it has one), `refused` a part of
the error's text.  The script holds
the quote to the skill's text and the program to loft.  A claim that does not hold means that one of
the two is wrong: `doc/claude/formal/` says which.

A new sentence in the skill about what loft does, and above all about what it refuses, gets a claim
here in the same commit.

## Binds, copies and links

### A bind copies

- says: `w = r.v; w[0] = 99` leaves `r.v` unchanged
- answers: [1,2] 99

```loft-claim
struct V { v: vector<integer> }
fn main() {
  r = V { v: [1, 2] };
  w = r.v;
  w[0] = 99;
  println("{r.v} {w[0]}");
}
```

### `&` links

- says: Bind `w = &r.v` to write through
- answers: [99,2]

```loft-claim
struct V { v: vector<integer> }
fn main() {
  r = V { v: [1, 2] };
  w = &r.v;
  w[0] = 99;
  println("{r.v}");
}
```

### A loop variable writes through

- says: **A loop variable WRITES THROUGH**
- answers: 0

```loft-claim
struct R { n: integer }
fn main() {
  v = [R { n: 1 }];
  for e in v { e.n -= 1; }
  println("{v[0].n}");
}
```

### A write to a copy nobody reads warns

- says: It warns on `w = v` followed by an unread `w[i] = …`
- warns: lost-write
- answers: [1,2]

```loft-claim
fn main() {
  v = [1, 2];
  w = v;
  if 1 < len(w) { w[0] = 9; }
  println("{v}");
}
```

### A link that replaces a whole text

- says: reads see the caller's current value, writes write the caller
- answers: 2

```loft-claim
fn inc(n: &integer) { n = n + 1; }
fn main() {
  x = 1;
  inc(x);
  println("{x}");
}
```

### A `&` that is never written

- says: **`&` that is never mutated is a compile error**
- refused: has & but is never modified

```loft-claim
fn f(n: &integer) -> integer { n }
fn main() {
  x = 1;
  println("{f(x)}");
}
```

## Parameters, loop variables and captures

### A parameter is not assigned

- says: are never the target of `=`
- refused: is a parameter and is not assigned

```loft-claim
fn f(n: integer) -> integer {
  n = n + 1;
  n
}
fn main() { println("{f(1)}"); }
```

### A parameter that is written and never read

- says: **A by-value text, tuple or value struct that is written and never read warns** (`lost-write`)
- warns: lost-write
- answers: a

```loft-claim
fn log(out: text) { out += "x"; }
fn main() {
  o = "a";
  log(o);
  println(o);
}
```

### A text parameter is not reassigned

- says: A `text` parameter is not reassigned, like any other
- refused: is a parameter and is not assigned

```loft-claim
fn f(msg: text) -> text {
  msg = msg + "!";
  msg
}
fn main() { println(f("a")); }
```

### A loop variable is not assigned

- says: (also a loop variable, a capture)
- refused: is a loop variable and is not assigned

```loft-claim
fn main() {
  for x in 0..2 {
    x = 5;
    print("{x}");
  }
}
```

### No whole link of a parameter

- says: no whole link is made of one (`l = &p`)
- refused: is a parameter and no link is made of it

```loft-claim
struct R { n: integer }
fn f(p: R) {
  l = &p;
  l.n = 3;
}
fn main() {
  r = R { n: 1 };
  f(r);
  println("{r.n}");
}
```

### A compound write to a parameter is allowed

- says: A compound write (`n += 1`, `v += [x]`)
- answers: 2 2

```loft-claim
fn f(n: integer) -> integer {
  n += 1;
  n
}
fn a(v: vector<integer>) { v += [4]; }
fn main() {
  v = [1];
  a(v);
  println("{f(1)} {len(v)}");
}
```

## Null and arithmetic

### Uncomputable arithmetic answers null

- says: `÷0` and overflow yield null
- answers: true 7

```loft-claim
fn div(a: integer, b: integer) -> integer? { a / b }
fn main() {
  println("{div(1, 0) == null} {div(1, 0) ?? 7}");
}
```

### A negative index counts from the end

- says: **A negative index counts from the end.**
- answers: 5 4 [3,4,5] true [1,2,3,4,50] true 9

```loft-claim
struct R { n: integer }
fn main() {
  v = [1, 2, 3, 4, 5];
  k = 2;
  println("{v[-1]} {v[-k]} {v[-3..]} {v[-9] == null}");
  v[-1] = 50;
  println("{v}");
  e: vector<integer> = [];
  println("{e[-1] == null}");
  s = [R { n: 1 }, R { n: 2 }];
  l = &s[-1];
  l.n = 9;
  println("{s[-1].n}");
}
```

### A kept length proves no index

- says: a kept length included
- warns: is stored into the local `x` of the non-null type
- answers: 3

```loft-claim
fn main() {
  v = [1, 2, 3];
  n = len(v);
  x: integer = v[n - 1];
  println("{x}");
}
```

### A loop's own index is proved

- says: `v[x#index]` inside `for x in v`
- answers: 1122

```loft-claim
fn main() {
  v = [1, 2];
  for x in v {
    y: integer = v[x#index];
    print("{y}{x}");
  }
  println("");
}
```

### `<` on a value that may be null

- says: **`<` on a value that may be null warns** (`ordering-of-a-nullable`)
- warns: ordering-of-a-nullable
- answers: true

```loft-claim
struct P { age: integer? }
fn main() {
  p = P { age: null };
  println("{p.age < 18}");
}
```

### A whole division that becomes a float

- says: **A whole division that becomes a float warns** (`fraction-lost`)
- warns: fraction-lost
- answers: 3

```loft-claim
fn main() {
  half: float = 7 / 2;
  println("{half}");
}
```

### A `?` inside a chain

- says: **A `?` inside a chain hides the absence from what follows** (`absence-lost`)
- warns: absence-lost
- answers: 0 7

```loft-claim
struct Pt { n: integer }

fn main() {
  v = [Pt { n: 1 }];
  println("{v[5]?.n ?? 7} {v[5].n ?? 7}");
}
```

### A bare parse is refused

- says: **A bare `text as integer` is refused** (`text-parse-may-fail`)
- refused: text-parse-may-fail

```loft-claim
fn main() {
  s = "12";
  println("{s as integer}");
}
```

### No null in a plain type

- says: `null as integer` is a // compile error
- refused: cannot cast `null` to the non-null `integer`

```loft-claim
fn main() {
  n = null as integer;
  println("{n}");
}
```

### The default of an enum is its first variant

- says: bare enum → its **first-declared** variant
- answers: Hot

```loft-claim
enum Kind { Hot, Cold }
fn main() {
  k: Kind? = null;
  println("{k?}");
}
```

## Enums and tuples

### An enum is a number only through `as`

- says: **An enum is a number only through `as`:**
- refused: write `as integer` for its variant number

```loft-claim
enum Kind { Hot, Cold }
fn main() {
  k = Cold;
  println("{k + 1}");
}
```

### Variants count from 1

- says: (the first variant is 1)
- answers: 1 2

```loft-claim
enum Kind { Hot, Cold }
fn main() { println("{Kind.Hot as integer} {Kind.Cold as integer}"); }
```

### `is` tests a field after `:`

- says: a literal, a range or a `|` list after the `:` tests the field in both
- answers: true true false

```loft-claim
enum Shape { Circle { radius: integer }, Rect { w: integer, h: integer } }
fn main() {
  s: Shape = Circle { radius: 3 };
  println("{s is Circle { radius: 3 }} {s is Circle { radius: 1..5 }} {s is Circle { radius: 1 | 2 }}");
}
```

### `is` binds under the field's own name

- says: `is` binds a field under its own name only
- refused: an `is` capture binds a field under its own name

```loft-claim
enum Shape { Circle { radius: integer }, Rect { w: integer, h: integer } }
fn main() {
  s: Shape = Circle { radius: 3 };
  if s is Circle { radius: r } { println("{r}"); }
}
```

### A field bound by `is` is read in the rest of an `and`

- says: in the rest of an `and` and in the guard of a
- answers: 3 big

```loft-claim
enum Shape { Circle { radius: integer }, Rect { w: integer, h: integer } }
fn size(s: Shape, n: integer) -> text {
  match n {
    1 if s is Circle { radius } and radius > 2 => "big",
    _ => "small",
  }
}
fn main() {
  s: Shape = Circle { radius: 3 };
  if s is Circle { radius } and radius > 2 { println("{radius} {size(s, 1)}"); }
}
```

### A field bound by `is` is not read after `or`

- says: After `or` it is refused.
- refused: a field capture cannot be combined with `or`

```loft-claim
enum Shape { Circle { radius: integer }, Rect { w: integer, h: integer } }
fn main() {
  s: Shape = Circle { radius: 3 };
  ok = true;
  if ok or s is Circle { radius } { println("{radius}"); }
}
```

### A tuple prints as it is written, and reads back

- says: `"{t}"` writes the tuple as the source does, `(1,"a")`
- answers: (1,"a") a {"_0":1,"_1":"a"}

```loft-claim
fn main() {
  t = (1, "a");
  back = "{t}" as (integer, text);
  println("{t} {back.1} {t:j}");
}
```

### A tuple is not iterated

- says: **No tuple iteration**
- refused: Unknown in expression type

```loft-claim
fn main() {
  p = (1, 2);
  for m in p {
    println("{m}");
  }
}
```

### A tuple holds no reference

- says: **No `reference<T>` member**
- refused: a tuple cannot hold a `reference<…>` member

```loft-claim
struct R { n: integer }
fn main() {
  r = R { n: 1 };
  p: (integer, reference<R>) = (1, &r);
  println("{p.0}");
}
```

## Loops and cursors

### A cursor steps with `#next`

- says: `it#next`, `peek(it)`
- answers: 1 1 2

```loft-claim
fn main() {
  v = [1, 2];
  it = v as iterator<integer>;
  println("{peek(it)} {it#next} {it#next}");
}
```

### `next(it)` is refused

- says: A cursor steps with `it#next`, not `next(it)`
- refused: step-written-as-call

```loft-claim
fn main() {
  v = [1, 2];
  it = v as iterator<integer>;
  println("{next(it)}");
}
```

### The position after a character is `#after`

- says: v#after // byte offset after current char (text only)
- answers: 0-1 1-3

```loft-claim
fn main() {
  for c in "aé" { print("{c#index}-{c#after} "); }
  println("");
}
```

### `#next` is no position

- says: `c#next` is no longer a position
- refused: `c#next` is no longer a position

```loft-claim
fn main() {
  for c in "ab" { print("{c#next} "); }
}
```

### No `#index` on an `index`

- says: `#index` is NOT supported on `index` collections
- refused: #index is not supported on index<T> collections

```loft-claim
struct K { id: integer }
fn main() {
  v: index<K[id]> = [K { id: 2 }];
  for x in v { println("{x#index}"); }
}
```

### No `#last` on a filtered loop

- says: refused on a filtered loop, hash, spatial, trie
- refused: a filtered loop knows its last match only by testing the rest

```loft-claim
fn main() {
  v = [5, 6];
  for x in v if x > 5 { println("{x#last}"); }
}
```

### `break` with a value returns it

- says: break expr; // RETURNS expr from the enclosing (non-void) function
- answers: 30

```loft-claim
fn g() -> integer {
  for i in 0..5 {
    if i == 3 { break i * 10; }
  }
  0
}
fn main() { println("{g()}"); }
```

### A `while` says what ends it

- says: needs one of `#decreases <measure>`, `#ends "<what ends it>"`, `#bound <most rounds>` or
- answers: 3

```loft-claim
fn main() {
  a = 21;
  b = 9;
  #decreases b
  while b != 0 {
    r = a % b;
    a = b;
    b = r;
  }
  println("{a}");
}
```

### A struct parameter is shared, a scalar copied

- says: a struct or a collection is shared, so a field or element write (and `+=`) reaches the caller
- answers: 2 7 1 2

```loft-claim
struct R { n: integer }
fn f(r: R, v: vector<integer>, k: integer) {
  r.n = 7;
  v += [2];
  k += 1;
  print("{k} ");
}
fn main() {
  r = R { n: 1 };
  v = [1];
  k = 1;
  f(r, v, k);
  println("{r.n} {k} {len(v)}");
}
```

### Nested loops need two names

- says: **Nested same-name loops**
- refused: shadows the enclosing loop's

```loft-claim
fn main() {
  for i in 0..2 {
    for i in 0..2 { print("{i}"); }
  }
}
```

### A loop variable takes no local's name

- says: **A loop variable named like an existing local**
- refused: shadows a local named

```loft-claim
fn main() {
  x = 1;
  for x in 0..2 { print("{x}"); }
  println("{x}");
}
```

### An enum's variants are walked

- says: an enum's variants, in declaration order
- answers: Hot Cold

```loft-claim
enum Kind { Hot, Cold }
fn main() {
  for c in Kind { print("{c} "); }
  println("");
}
```

## Functions, `map` and closures

### A function inside a function calls itself

- says: captures as a lambda does and may call itself
- answers: 120

```loft-claim
fn main() {
  fn go(n: integer) -> integer { if n < 2 { 1 } else { n * go(n - 1) } }
  println("{go(5)}");
}
```

### A lambda does not call its own name

- says: call the name it is being assigned to (use a named `fn`)
- refused: is not bound yet

```loft-claim
fn main() {
  f = fn(n: integer) -> integer { if n < 2 { 1 } else { n * f(n - 1) } };
  println("{f(5)}");
}
```

### No write through a captured link to a scalar

- says: cannot write through a link to a scalar or a text
- refused: Cannot write through the link

```loft-claim
fn main() {
  s = 1;
  q = &s;
  f = fn() { q = 7; };
  f();
  println("{s}");
}
```

### A capturing closure is in no collection

- says: be put into a collection when it captures anything
- refused: a capturing closure cannot be stored in a collection

```loft-claim
fn main() {
  k = 1;
  f = fn() -> integer { k };
  v = [f];
  println("{len(v)}");
}
```

### A scalar is captured by value, a struct shared

- says: a scalar or `text` by value, a struct or collection shared
- answers: 32

```loft-claim
struct R { n: integer }
fn main() {
  a = R { n: 1 };
  f = 10;
  g = fn(x: integer) -> integer { x * f + a.n };
  f = 99;
  a.n = 2;
  println("{g(3)}");
}
```

### `map` over a generator is lazy

- says: they answer a CURSOR
- answers: make 0 got 0 make 1 got 2

```loft-claim
fn nums() -> iterator<integer> {
  for i in 0..5 {
    print("make {i} ");
    yield i;
  }
}
fn main() {
  for v in map(nums(), |x| { x * 2 }) {
    print("got {v} ");
    if v >= 2 { break; }
  }
  println("");
}
```

### A cursor is collected with a comprehension

- says: (`[for y in map(g, f) { y }]`)
- answers: [0,2,4]

```loft-claim
fn gen() -> iterator<integer> { for i in 0..3 { yield i; } }
fn main() {
  w = [for y in map(gen(), |x| { x * 2 }) { y }];
  println("{w}");
}
```

### `map` does not change its source

- says: A callback that writes its record parameter is refused
- refused: writes its parameter

```loft-claim
struct R { n: integer }
fn b(r: R) -> R {
  r.n = 9;
  r
}
fn main() {
  v = [R { n: 1 }];
  w = map(v, b);
  println("{w[0].n}");
}
```

### No `#index` in a loop over `map`

- says: has `x#count` but no `x#index`
- refused: this loop walks values without positions

```loft-claim
fn main() {
  v = [1, 2];
  for x in map(v, |y| { y }) { println("{x#index}"); }
}
```

## Your own operators and hooks

### An operator is not called by name

- says: `a.plus(b)` is refused (write `a + b`)
- refused: is an `operator` definition and is not called by name

```loft-claim
struct R { n: integer }
operator plus(self: R, o: R) -> R { R { n: self.n + o.n } }
fn main() {
  a = R { n: 1 };
  println("{a.plus(a).n}");
}
```

### `operator drop` runs when the value ends

- says: `drop` (the value ends)
- answers: 1 drop 1

```loft-claim
struct D { n: integer }
operator drop(self: D) { println("drop {self.n}"); }
fn main() {
  d = D { n: 1 };
  println("{d.n}");
}
```

### `operator copy` answers nothing

- says: `copy` (runs on the new copy, answers nothing)
- refused: `operator copy` cannot return

```loft-claim
struct R { n: integer }
operator copy(self: R) -> R { R { n: self.n } }
fn main() {
  a = R { n: 1 };
  b = a;
  println("{b.n}");
}
```

## Text and files

### Characters or bytes

- says: `"héllo"[0..4]` is `"hél"`; `"héllo".char_slice(0, 4)` is `"héll"`
- answers: 5 6 hél héll

```loft-claim
fn main() {
  s = "héllo";
  println("{len(s)} {s.size()} {s[0..4]} {s.char_slice(0, 4)}");
}
```

### A character is no text

- says: **`character == text` is a compile error**
- refused: No matching operator '==' on 'character' and 'text'

```loft-claim
fn main() {
  c = 'a';
  println("{c == "a"}");
}
```

### A File seeks with `#after`

- says: `f#after = pos` seeks to an absolute byte offset
- answers: 4 7

```loft-claim
fn main() {
  p = "{temp_dir()}/loft-skill-claim-{ticks()}.bin";
  {
    f = file(p);
    f#format = LittleEndian;
    f += (7 as i32);
    at = f#after;
    f#after = 0;
    println("{at} {f#read as i32}");
  }
  _ = delete(p);
}
```

### `#next` is no File position

- says: (`f#next` is refused, naming it)
- refused: the position the next read or write lands at in a File is `f#after`

```loft-claim
fn main() {
  f = file("{temp_dir()}/loft-skill-claim.bin");
  f#next = 0;
}
```
