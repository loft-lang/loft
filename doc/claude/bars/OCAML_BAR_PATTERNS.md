<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# OCAML_BAR_PATTERNS — what OCaml's and Rust's patterns let a program SAY, measured against loft

**What this document is:** tier C of [OCAML_BAR.md](OCAML_BAR.md), in a file of its own. It
asks one question of `match`: which pattern can a program write, where may it stand, and what
does the compiler catch — with Rust's patterns beside OCaml's, because the two agree on almost
all of it and loft's `match` is spelled after Rust's. It is a bar, not a plan: every entry is
a small program that runs green on both backends or is refused with a named diagnostic, and
nothing here is a commitment to implement.

**What it is not:** a list of differences to remove. loft's matcher is held to being highly
functional, not to equality with either language. An entry is a defect when loft answers
wrong, or when a rule of its own does not hold; anything else is a gap with a disposition.

**Audience:** the coding agent. The method, the expectation line and the scoring are
[OCAML_BAR.md § 0](OCAML_BAR.md#0-how-probes-work)'s. The Rust answers quoted here were run
through `rustc`; the OCaml ones are the manual's.

**Where the position lives.** The language reference is
[LOFT_CONTROL.md § Match expressions](../LOFT_CONTROL.md#match-expressions) and
§ Slice patterns; the rules are [formal/matching.md](../formal/matching.md); the user page is
`doc/29-match.html`.

---

## Evaluation

C1–C8 are scored in [OCAML_BAR.md § Evaluation](OCAML_BAR.md#evaluation). C9–C33 and the
position matrix were measured at `747d05e9f`, every probe on both backends, from a scratch <!-- doc-lint: ok -->
directory; the open defects were measured again on main at `f5688e67f`. <!-- doc-lint: ok -->
**The two backends agreed on every probe and on every cell of the matrix.**

| entry | measured | what answered | disposition | where |
|---|---|---|---|---|
| C9 literals at the arm | **PASS** | integer, negative, text, float and boolean literals; `true` with `false` covers a boolean | `floor` | `(P-Point)`, `(M-Bool)` |
| C10 ranges | **PASS** | `1..=9`, `10..100`, character ranges, two ranges in one arm | `floor` | `(P-Range)` |
| C10b open-ended range | FAIL | refused, naming the cure: *"open-ended range pattern `lo..` is not supported in match arms — write the two-sided form … or use a guard like `n if n >= lo`"*; the guard works | `low` | — |
| C11 constant as a pattern | FAIL | alone in an arm and as a slice element the constant BINDS and takes every value, with no diagnostic; in a field, after `\|`, after `-` and as a range bound it is compared; as a tuple element it is refused | `open` | loft#3025 <!-- doc-lint: ok --> |
| C12 bind and test | **PASS** | `d: 1..=9`, `low: -1 \| 0`, `other: _` at the arm and at a slice element before `..`; the other positions are § The position matrix | `floor` | `(P-Cap)` |
| C13 alternation inside a pattern | FAIL | in a field it passes; as a slice element, and in parentheses as a tuple element, `1 \| 2` is computed as a bitwise or and the pattern tests for 3 | `open` | loft#3028 <!-- doc-lint: ok --> |
| C14 a name bound twice | FAIL | accepted: both bindings are made and the last wins, so `(x, x)` over `(1, 2)` answers `same 2`; `Rect { w: k, h: k }` gets no diagnostic at all | `open` | loft#3026 <!-- doc-lint: ok --> |
| C15 an arm no value reaches | PARTIAL | a repeated enum variant is `warning[unreachable-match-arm]`, and an arm after a catch-all is refused; a repeated scalar literal (`1 => …, 1 => …`) and a literal inside an earlier range (`0..10 => …, 5 => …`) are not reported | `low` | `(M-Wild)` |
| C16 exhaustive over a tuple | FAIL | compiles with no diagnostic and answers null from a function declared `-> integer`; a plain struct subject with a tested field does the same | `open` | loft#3027 <!-- doc-lint: ok --> |
| C16b a tuple covered by its arms | pass, unchecked | runs, because no match over a tuple is checked for coverage (C16) | `open` | loft#3027 <!-- doc-lint: ok --> |
| C17 nested option | PARTIAL | the three arms are refused (*"missing: Val"*): coverage spread over arms is not counted, which is C6. With `_` as the last arm it answers `two 7`, `one`, `zero` | `low` | `(M-Total)` |
| C18 some fields of a record | **PASS** | a field the pattern does not name is not tested, in a variant and in a plain struct. Rust's marker, `Rect { h, .. }`, is a parse error (*"Expect token }"*) | `floor` | `(M-Variant)`, `(P-Point)` |
| C19 a capture shadows inside its arm | **PASS** | the outer `r` is 5 after the match | `floor` | `(B-Scope)` |
| C20 write through a capture | FAIL | a scalar capture is a copy: `r += 1` is lost and nothing reports the write. A `text`, vector or record capture is a view and the write reaches the subject | `low` | [LOFT_CONTROL.md § Match expressions](../LOFT_CONTROL.md#match-expressions) |
| C21 test, bind or leave | **PASS** | `if o is Val { v } { … }`, `if o is not Val { v } { return -1; }`, `a is Val \| Nope` | `floor` | [LOFT_CONTROL.md § `is`](../LOFT_CONTROL.md#is-variant-check) |
| C21b two tests in one condition | FAIL | refused, naming the cure: *"a field capture cannot be combined with a condition … Nest the test … or use a `match` guard"* | `low` | — |
| C22 destructure outside `match` | **PASS** | `(a, b) = pair` and `for (n, s) in pairs` | `floor` | `(T-Destr)` |
| C22b destructure a record | FAIL | `P { x, y } = p` is *"Unknown variable 'x'"*; a nested tuple, `((a, b), c) = t`, is *"Tuple destructuring requires plain variable names"* | `low` | — |
| C23 `match` where an expression stands | **PASS** | an operand, an argument, a format hole, an arm of another match | `floor` | `(M-Expr)` |
| C24 arms that leave | **PASS** | `continue`, `break` and `return` beside arms that answer a value | `floor` | `(C-Never)` |
| C25 an absent subject | **PASS** | `null` is an arm of its own over an `E?` and an `integer?` | `floor` | `(M-Absent)` |
| C26 a guard on an or-pattern | **PASS** | the guard is asked of each alternative that matches, which is Rust's answer and not OCaml's | `floor` | `(P-Guard)`, @C162 |
| C27 patterns inside a slice | PARTIAL | a tuple pattern as an element passes; a slice pattern as an element is *"Expect token }"* | `open` | loft#3030 <!-- doc-lint: ok --> |
| C28 a tuple of three, a tuple inside | PARTIAL | three elements pass; a tuple pattern as a tuple element is *"Unknown variable 'b'"* | `open` | loft#3030 <!-- doc-lint: ok --> |
| C29 a pattern in a parameter | FAIL | `fn add((a, b): (integer, integer))` is *"Expect attribute"* and a lambda's `\|(a, b)\|` is *"Expect token \|"*; the tuple is taken apart in the body | `low` | — |
| C30 loop while a pattern matches | **PASS** | `while cur is Cell { v, rest } { … }` | `floor` | [LOFT_CONTROL.md § `is`](../LOFT_CONTROL.md#is-variant-check) |
| C31 a binding test in a guard | FAIL | refused: *"`{ v }` after `is Val` is the field-capture list, not the body — a block has to follow it"*; a guard takes a test that binds nothing | `low` | — |
| C32 an integer range covered | FAIL | runs and answers right, with `advice[match-scalar-hole]` and a `text?` type: two ranges that are every `u8` are not seen to be | `low` | `(M-Total)` |
| C33 a literal test in `is` | FAIL | `if a is Val { v: 3 }` is *"Expect token ;"*; `is` takes names to bind and no test | `low` | — |

**Score (C9–C33, capability, both backends):** 12 pass · 1 pass unchecked · 4 partial ·
12 fail, of 29 probes.

### Open defects

| entry | issue | what it is |
|---|---|---|
| C11 | [loft#3025](https://github.com/loft-lang/loft/issues/3025) | a constant named alone in an arm or as a slice element binds and takes every value — `silent-wrong` <!-- doc-lint: ok --> |
| C14 | [loft#3026](https://github.com/loft-lang/loft/issues/3026) | a name bound twice in one pattern is accepted and the last binding wins <!-- doc-lint: ok --> |
| C16 | [loft#3027](https://github.com/loft-lang/loft/issues/3027) | a match over a tuple or a struct that leaves a value out answers null from a non-null type — `silent-wrong` <!-- doc-lint: ok --> |
| C13 | [loft#3028](https://github.com/loft-lang/loft/issues/3028) | a literal alternation in a slice element or a parenthesised tuple element is a bitwise or — `silent-wrong` <!-- doc-lint: ok --> |
| matrix | [loft#3029](https://github.com/loft-lang/loft/issues/3029) | a half-open range as a slice element is read as two elements around a rest: `[7..9]` is `[7, .., 9]` — `silent-wrong` <!-- doc-lint: ok --> |
| matrix, C27, C28 | [loft#3030](https://github.com/loft-lang/loft/issues/3030) | a pattern is not read the same at every position: 70 of the matrix's 176 cells are refused <!-- doc-lint: ok --> |

### What the findings come to

- **One cause under most of them: a sub-pattern is not a pattern.** Rust and OCaml have one
  pattern grammar, read the same at every depth. loft reads the arm, a field, a tuple element
  and a slice element each in its own way, so a form that works in one is refused, or means
  something else, in the next. § The position matrix is that statement as a table, and
  loft#3025, loft#3028, loft#3029 and loft#3030 are its cells. <!-- doc-lint: ok -->
- **Coverage is checked for an enum subject and for nothing built from one.** A tuple of
  enums and a struct holding one are finite, and a hole in them is silent (C16).
- **Two mistakes Rust and OCaml refuse are accepted**: a name bound twice (C14) and a scalar
  arm no value reaches (C15).
- **Writable today, each with a guard, a nested test or a line in the body**: an open-ended
  range (C10b), two tests in one condition (C21b, C31), a literal test in `is` (C33), a record
  or a nested tuple taken apart in a bind or a parameter (C22b, C29).
- **Coverage is not counted over a scalar's ranges** (C32), nor over arms that cover a nested
  value together (C17, C6).
- **A write to a scalar capture is lost in silence** (C20). The view-or-copy split by payload
  type is the documented rule; what is missing is the report of a write nothing reads.

### Spellings the probes got wrong

- **A capture is `name: pattern`**, not `name @ pattern`: `d: 1..=9`, `whole: Rect { w, h }`.
- **A catch-all that binds is `other: _`**; over a scalar subject a bare name binds too
  (`k if k >= 100 => …`).
- **A struct pattern names the fields it wants and no `..`.**
- **A qualified variant is `E::A`** in a pattern and `E.A` in an expression; at the arm only
  (loft#3030). <!-- doc-lint: ok -->

---

## The position matrix

Rust and OCaml express: any pattern as a sub-pattern of any other. This table asks it of
loft directly: each row is one pattern, each column one place a pattern stands, and the cell
says whether the program printed what the pattern fixes — `7 | 8` takes 7 and 8 wherever it
is written.

```bash
scripts/pattern_matrix.py            # the three tables, interpreter and --native
scripts/pattern_matrix.py --list     # each cell that is not `ok`, with its first diagnostic
```

`ok` prints the expected line on both backends; `WRONG` compiles and prints another line;
`refused` does not compile. 98 ok, 70 refused, 8 WRONG of 176 cells. `K` is a file-scope
constant, `K = 7`; `n:` and `w:` are captures.

**integer**

| pattern | arm | variant field | struct field | tuple element | slice `[p]` | slice `[p, ..]` | slice `[.., p]` | slice in a field |
|---|---|---|---|---|---|---|---|---|
| `7` | ok | ok | ok | ok | ok | ok | ok | refused |
| `-7` | ok | ok | ok | ok | ok | ok | ok | refused |
| `7..=8` | ok | ok | ok | refused | refused | refused | refused | refused |
| `7..8` | ok | ok | ok | refused | WRONG | refused | refused | refused |
| `7 \| 8` | ok | ok | ok | refused | WRONG | WRONG | WRONG | refused |
| `(7 \| 8)` | ok | ok | ok | WRONG | refused | refused | refused | refused |
| `4 \| 7..=8` | ok | ok | ok | refused | refused | refused | refused | refused |
| `n: 7..=8` | ok | refused | refused | refused | ok | ok | refused | refused |
| `n: 7 \| 8` | ok | refused | refused | refused | ok | ok | refused | refused |
| `K` | refused | ok | ok | refused | WRONG | WRONG | WRONG | refused |

**enum**

| pattern | arm | variant field | struct field | tuple element | slice `[p]` | slice `[p, ..]` | slice `[.., p]` | slice in a field |
|---|---|---|---|---|---|---|---|---|
| `A` | ok | ok | ok | ok | ok | ok | ok | refused |
| `A \| B` | ok | ok | ok | ok | ok | ok | ok | refused |
| `C { x }` | ok | ok | ok | ok | ok | ok | ok | refused |
| `C { x: 1 }` | ok | ok | ok | ok | ok | ok | ok | refused |
| `B \| C { x }` | ok | ok | ok | ok | ok | ok | ok | refused |
| `A \| C { x: 2 }` | ok | refused | refused | refused | refused | refused | refused | refused |
| `w: C { x }` | ok | refused | refused | ok | ok | ok | refused | refused |
| `w: A \| B` | ok | ok | ok | ok | ok | ok | refused | refused |
| `E::A` | ok | refused | refused | refused | refused | refused | refused | refused |

**text**

| pattern | arm | variant field | struct field | tuple element | slice `[p, ..]` | slice `[.., p]` |
|---|---|---|---|---|---|---|
| `"x"` | ok | ok | ok | ok | ok | ok |
| `"x" \| "y"` | ok | ok | ok | refused | refused | refused |
| `t: "x"` | ok | refused | refused | ok | ok | refused |
| `t: "x" \| "y"` | ok | refused | refused | refused | ok | refused |

Reading the `WRONG` cells: `7 | 8` and `(7 | 8)` test for 15, the bitwise or (loft#3028); <!-- doc-lint: ok -->
`7..8` in `[p]` is `[7, .., 8]` (loft#3029); `K` in a slice binds (loft#3025). At the arm <!-- doc-lint: ok -->
`K` is refused only because the cell's `_` arm follows it; alone it binds there too.

---

## Tier C — the probes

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

### C9_literals_at_the_arm

Rust and OCaml express: a literal of every scalar type as a pattern — `-1`, `"one"`, `0.0`, `true`.

```
// @BAR: pass
fn int(n: integer) -> text { match n { -1 => "minus one", 0 => "zero", _ => "other" } }
fn word(t: text) -> integer { match t { "one" => 1, "two" | "deux" => 2, _ => 0 } }
fn real(x: float) -> text { match x { 0.0 => "zero", 0.5..1.5 => "near one", _ => "far" } }
fn flag(b: boolean) -> integer { match b { true => 1, false => 0 } }
fn main() {
  assert(int(-1) == "minus one" and int(0) == "zero" and int(1) == "other", "integer literals");
  assert(word("deux") == 2 and word("x") == 0, "text literals");
  assert(real(1.0) == "near one" and real(1.5) == "far", "a float range excludes its upper bound");
  assert(flag(true) == 1 and flag(false) == 0, "true and false cover a boolean");
}
```

### C10_ranges

Rust expresses: `1..=9`, `10..100`, `'a'..='z' | 'A'..='Z'`. OCaml has the character range only (`'a'..'z'`).

```
// @BAR: pass
fn size(n: integer) -> text { match n { 1..=9 => "digit", 10..100 => "two", k if k >= 100 => "big", _ => "none" } }
fn letter(c: character) -> boolean { match c { 'a'..='z' | 'A'..='Z' => true, _ => false } }
fn main() {
  assert(size(9) == "digit" and size(10) == "two" and size(99) == "two" and size(100) == "big", "bounds");
  assert(size(0) == "none", "below every range");
  assert(letter('q') and letter('Q') and !letter('1'), "two ranges in one arm");
}
```

### C10b_open_ended_range

Rust expresses: `100.. => …` and `..=0 => …`, a range open at one end.

```
// @BAR: refuse "open-ended range pattern"
fn size(n: integer) -> text { match n { 100.. => "big", _ => "small" } }
fn main() { assert(size(100) == "big", "from 100 up"); }
```

### C11_constant_as_a_pattern

Rust expresses: `const LIMIT: i64 = 10; match n { LIMIT => … }` — a constant is compared, at every position. OCaml has no constant pattern and binds the name.

```
// @BAR: pass
LIMIT = 10;
fn at(n: integer) -> text { match n { 1 => "one", LIMIT => "limit", _ => "other" } }
fn head(v: vector<integer>) -> text { match v { [LIMIT, ..] => "limit", _ => "no" } }
fn main() {
  assert(at(10) == "limit" and at(11) == "other", "the constant is compared: {at(11)}");
  assert(head([10, 1]) == "limit" and head([11, 1]) == "no", "in a slice too: {head([11, 1])}");
}
```

### C12_bind_and_test

Rust expresses: `d @ 1..=9`, `Some(n @ (1 | 2))`. OCaml expresses: `(1 | 2) as n`, at every depth.

```
// @BAR: pass
fn kind(n: integer) -> text { match n { d: 1..=9 => "digit {d}", low: -1 | 0 => "low {low}", other: _ => "other {other}" } }
fn first(v: vector<integer>) -> text { match v { [d: 1..=9, ..] => "digit {d}", _ => "no" } }
fn main() {
  assert(kind(4) == "digit 4" and kind(0) == "low 0" and kind(40) == "other 40", "at the arm");
  assert(first([4, 0]) == "digit 4" and first([40]) == "no", "at a slice element");
}
```

### C13_alternation_inside_a_pattern

Rust expresses: `Some(1 | 2)`, `[1 | 2, ..]`. OCaml expresses: `Some (1 | 2)`, `(1 | 2) :: _`.

```
// @BAR: pass
enum Opt { Nope, Val { v: integer } }
fn field(o: Opt) -> text { match o { Val { v: 1 | 2 } => "low", Val { v } => "val {v}", Nope => "none" } }
fn head(v: vector<integer>) -> text { match v { [1 | 2, ..] => "low", _ => "no" } }
fn main() {
  assert(field(Val { v: 2 }) == "low" and field(Val { v: 3 }) == "val 3", "in a field");
  assert(head([1]) == "low" and head([2]) == "low" and head([3]) == "no", "in a slice: {head([1])} {head([2])} {head([3])}");
}
```

### C14_a_name_bound_twice

Rust refuses `(x, x)` (E0416, *"identifier `x` is bound more than once in the same pattern"*); OCaml refuses it too (*"Variable x is bound several times in this matching"*).

```
// @BAR: refuse "bound twice"
fn pair(a: integer, b: integer) -> text { match (a, b) { (0, _) => "zero", (x, x) => "same {x}" } }
fn main() { assert(pair(1, 2) != "same 2", "(x, x) is not a test for equality"); }
```

### C15_an_arm_no_value_reaches

rustc warns *"unreachable pattern"* on the second arm; OCaml's warning 11 (*"this match case is unused"*) does the same for a repeated literal.

```
// @BAR: refuse "unreachable"
fn f(n: integer) -> integer { match n { 0..10 => 1, 5 => 2, _ => 3 } }
fn main() { assert(f(5) == 1, "5 is taken by the range above it"); }
```

### C16_exhaustive_over_a_tuple

Rust refuses this match: *"non-exhaustive patterns: `(E::A, E::B)` and `(E::B, E::A)` not covered"*. OCaml's warning 8 names `(A, B)`.

```
// @BAR: refuse "not exhaustive"
enum E { A, B }
fn pair(x: E, y: E) -> integer { match (x, y) { (A, A) => 1, (B, B) => 2 } }
fn main() { assert(pair(A, A) == 1, "the arms leave (A, B) and (B, A) out"); }
```

### C16b_a_tuple_covered_by_its_arms

Rust and OCaml accept a tuple match whose arms cover the product only together, with no wildcard arm.

```
// @BAR: pass
enum E { A, B }
fn pair(x: E, y: E) -> integer { match (x, y) { (A, _) => 1, (_, A) => 2, (B, B) => 3 } }
fn both(a: boolean, b: boolean) -> integer { match (a, b) { (true, true) => 3, (true, false) => 2, (false, _) => 0 } }
fn main() {
  assert(pair(A, B) == 1 and pair(B, A) == 2 and pair(B, B) == 3, "no `_` arm is needed");
  assert(both(true, false) == 2 and both(false, true) == 0, "booleans");
}
```

### C17_nested_option

Rust expresses: `Some(Some(v))`, `Some(None)`, `None` — three arms that cover `Option<Option<T>>` with no wildcard. OCaml the same.

```
// @BAR: pass
enum Opt<T> { Nope, Val { v: T } }
fn depth(o: Opt<Opt<integer> >) -> text {
  match o { Val { v: Val { v } } => "two {v}", Val { v: Nope } => "one", Nope => "zero" }
}
fn main() {
  inner: Opt<integer> = Val { v: 7 };
  a: Opt<Opt<integer> > = Val { v: inner };
  assert(depth(a) == "two 7", "both layers: {depth(a)}");
}
```

### C18_some_fields_of_a_record

Rust expresses: `Rect { w, .. }`. OCaml expresses: `Rect { w; _ }`. loft needs no marker for the fields left out.

```
// @BAR: pass
enum Sh { Rect { w: integer, h: integer, tag: text }, Dot }
struct P { x: integer, y: integer, z: integer }
fn width(s: Sh) -> integer { match s { Rect { w } => w, Dot => 0 } }
fn pick(p: P) -> integer { match p { P { x: 0, z } => z, P { y } => y } }
fn main() {
  assert(width(Rect { w: 3, h: 4, tag: "t" }) == 3, "the fields not named are not tested");
  assert(pick(P { x: 0, y: 5, z: 6 }) == 6 and pick(P { x: 1, y: 5, z: 6 }) == 5, "a plain struct");
}
```

### C19_a_capture_shadows_inside_its_arm

Rust and OCaml: a name bound by a pattern lives in its arm, and an outer variable of that name is untouched after the match.

```
// @BAR: pass
enum Sh { Circle { r: integer }, Dot }
fn main() {
  s = Circle { r: 7 };
  r = 5;
  x = match s { Circle { r } => r * 2, Dot => 0 };
  assert(x == 14 and r == 5, "the arm's `r` ends with the arm: {x} {r}");
}
```

### C20_write_through_a_capture

Rust expresses: `match &mut s { Circle { r } => *r += 1, … }`. OCaml reaches it through a `mutable` field.

```
// @BAR: pass
enum Sh { Circle { r: integer }, Dot }
fn main() {
  s = Circle { r: 7 };
  match s { Circle { r } => { r += 1; }, Dot => {} }
  got = match s { Circle { r } => r, Dot => 0 };
  assert(got == 8, "the write reaches the subject: {got}");
}
```

### C21_test_bind_or_leave

Rust expresses: `if let`, `let … else { return }`, `matches!(x, A | B)`.

```
// @BAR: pass
enum Opt { Nope, Val { v: integer } }
fn get(o: Opt) -> integer {
  if o is not Val { v } { return -1; }
  v
}
fn main() {
  a = Val { v: 3 };
  n = Nope;
  seen = 0;
  if a is Val { v } { if n is Nope { seen = v; } }
  assert(seen == 3, "a capture, then a second test nested in its block");
  assert((a is Val | Nope) and !(n is Val), "`is` is a boolean, with alternatives");
  assert(get(a) == 3 and get(n) == -1, "bind or leave");
}
```

### C21b_two_tests_in_one_condition

Rust expresses: `if let Val { v } = a && let Val { v: w } = b { … }` (a let chain).

```
// @BAR: refuse "a field capture cannot be combined with a condition"
enum Opt { Nope, Val { v: integer } }
fn main() {
  a = Val { v: 3 };
  b = Val { v: 4 };
  if a is Val { v } and b is Val { v: w } { assert(v + w == 7, "both bound"); }
}
```

### C22_destructure_outside_match

Rust and OCaml express: a pattern in a binding, a parameter and a loop — `let (a, b) = pair;`, `for (n, s) in pairs`.

```
// @BAR: pass
fn add(pair: (integer, integer)) -> integer { (a, b) = pair; a + b }
fn main() {
  seen = "";
  for (n, s) in [(1, "a"), (2, "b")] { seen += "{n}{s}"; }
  assert(add((3, 4)) == 7 and seen == "1a2b", "a tuple into names, in a bind and in a loop");
}
```

### C22b_destructure_a_record

Rust expresses: `let P { x, y } = p;`. OCaml expresses: `let { x; y } = p`.

```
// @BAR: pass
struct P { x: integer, y: integer }
fn main() {
  p = P { x: 1, y: 2 };
  P { x, y } = p;
  assert(x == 1 and y == 2, "fields into names");
}
```

### C23_match_where_an_expression_stands

Rust and OCaml: `match` is an expression, written wherever a value is.

```
// @BAR: pass
enum C { Red, Green }
fn name(c: C) -> text { match c { Red => "r", Green => "g" } }
fn main() {
  c = Green;
  n = 1 + match c { Red => 10, Green => 20 };
  d = match c { Red => "a", Green => match n { 21 => "c", _ => "d" } };
  assert(n == 21 and d == "c", "an operand, and an arm's own match");
  assert("{match c { Red => 1, Green => 2 }}" == "2", "a format hole");
  assert(name(match n { 21 => Red, _ => Green }) == "r", "an argument");
}
```

### C24_arms_that_leave

Rust expresses: an arm of type `!` — `return`, `break`, `continue` — beside arms that answer a value.

```
// @BAR: pass
fn first_big(v: vector<integer>) -> integer? {
  for x in v {
    k = match x { 0 => continue, 1..=9 => x, 99 => break, _ => return x };
    if k > 5 { return k * 100; }
  }
  null
}
fn main() {
  assert(first_big([0, 3, 7]) == 700 and first_big([0, 3, 50]) == 50, "continue, a value, return");
  assert(first_big([99, 7]) == null, "break");
}
```

### C25_an_absent_subject

Rust and OCaml express: `None => …` beside the arms for the present value.

```
// @BAR: pass
enum C { Red, Green }
fn f(c: C?) -> integer { match c { null => 0, Red => 1, Green => 2 } }
fn g(n: integer?) -> text { match n { null => "none", 0 => "zero", _ => "some" } }
fn main() {
  none: C? = null;
  nothing: integer? = null;
  assert(f(none) == 0 and f(Green) == 2, "`null` is an arm of its own");
  assert(g(nothing) == "none" and g(0) == "zero" and g(7) == "some", "absent is not zero");
}
```

### C26_a_guard_on_an_or_pattern

OCaml's warning 57 is about this case: with a guard on `p | q`, OCaml tests the guard for the FIRST alternative that matches only. Rust asks the guard of each alternative.

```
// @BAR: pass
enum P { Two { a: integer, b: integer } }
fn big(p: P) -> text { match p { Two { a: x, b: _ } | Two { a: _, b: x } if x > 5 => "hit {x}", _ => "none" } }
fn main() {
  assert(big(Two { a: 1, b: 9 }) == "hit 9", "the guard is asked of the second alternative too");
  assert(big(Two { a: 1, b: 2 }) == "none", "neither passes");
}
```

### C27_patterns_inside_a_slice

Rust expresses: `[(a, b), ..]`, `[[a, ..], ..]`. OCaml expresses: `(a, b) :: _`, `(a :: _) :: _`.

```
// @BAR: pass
fn pairs(v: vector<(integer, integer)>) -> integer { match v { [(a, b), ..] => a + b, _ => -1 } }
fn nest(v: vector<vector<integer> >) -> integer { match v { [[a, ..], ..] => a, _ => -1 } }
fn main() {
  assert(pairs([(1, 2)]) == 3, "a tuple pattern as an element");
  assert(nest([[1, 2], [3]]) == 1, "a slice pattern as an element");
}
```

### C28_a_tuple_of_three_and_a_tuple_inside

Rust and OCaml express: a tuple pattern of any width, and a tuple pattern as a tuple element.

```
// @BAR: pass
fn three(a: integer, b: text, c: boolean) -> text { match (a, b, c) { (1, "x", true) => "all", (_, _, false) => "off", _ => "else" } }
fn inner(p: ((integer, integer), integer)) -> integer { match p { ((1, b), c) => b + c, _ => -1 } }
fn main() {
  assert(three(1, "x", true) == "all" and three(2, "x", false) == "off" and three(1, "y", true) == "else", "three");
  assert(inner(((1, 2), 3)) == 5, "a tuple pattern inside a tuple pattern");
}
```

### C29_a_pattern_in_a_parameter

Rust expresses: `fn add((a, b): (i64, i64))`, `|(a, b)| a + b`. OCaml expresses: `let add (a, b) = a + b`, `fun (a, b) -> a + b`.

```
// @BAR: pass
fn add((a, b): (integer, integer)) -> integer { a + b }
fn main() {
  sums = [(1, 10), (2, 20)].map(|(a, b)| { a + b });
  assert(add((3, 4)) == 7 and sums == [11, 22], "a tuple taken apart where it arrives");
}
```

### C30_loop_while_a_pattern_matches

Rust expresses: `while let Cell { v, rest } = cur { … }`.

```
// @BAR: pass
enum L { End, Cell { v: integer, rest: L } }
fn main() {
  cur = Cell { v: 1, rest: Cell { v: 2, rest: End } };
  total = 0;
  #bound 10
  while cur is Cell { v, rest } { total += v; cur = rest; }
  assert(total == 3, "the loop ends at the first value that is no Cell: {total}");
}
```

### C31_a_binding_test_in_a_guard

Rust expresses: `Val { v } if let Val { v: w } = b => v + w` (an `if let` guard).

```
// @BAR: pass
enum Opt { Nope, Val { v: integer } }
fn f(a: Opt, b: Opt) -> integer {
  match a { Val { v } if b is Val { v: w } => v + w, Val { v } => v, Nope => 0 }
}
fn main() { assert(f(Val { v: 1 }, Val { v: 2 }) == 3 and f(Val { v: 1 }, Nope) == 1, "the guard binds `w`"); }
```

### C32_an_integer_range_covered

Rust accepts `match n { 0..=127 => …, 128..=255 => … }` over a `u8` with no wildcard: the ranges are every value.

```
// @BAR: pass
fn half(n: u8) -> text { match n { 0..=127 => "low", 128..=255 => "high" } }
fn main() { assert(half(5 as u8) == "low" and half(200 as u8) == "high", "the two ranges are every u8"); }
```

### C33_a_literal_test_in_is

Rust expresses: `if let Val { v: 3 } = a { … }`, `matches!(a, Val { v: 3 })`.

```
// @BAR: pass
enum Opt { Nope, Val { v: integer } }
fn main() {
  a = Val { v: 3 };
  hit = false;
  if a is Val { v: 3 } { hit = true; }
  assert(hit, "a field tested against a literal");
}
```
