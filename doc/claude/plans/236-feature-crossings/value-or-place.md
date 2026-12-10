<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 — the value or the place: one rule under eight rulings

**Status: analysis, 2026-12-10, on `tuxedo-loft2` at `8328a3f2`; nothing here is built and
nothing is ruled.**  Three questions of meaning for the owner
([§ The three questions](#the-three-questions)), four defects for the builder stream
([§ Found on the way](#found-on-the-way)).  The interpreter and `--native` agree on every
answer below.

- [Why this doc](#why-this-doc)
- [The rule](#the-rule)
- [Six programs](#six-programs)
- [What exists](#what-exists)
- [The eight rulings against the rule](#the-eight-rulings-against-the-rule)
- [The three questions](#the-three-questions)
- [What other languages do](#what-other-languages-do)
- [Found on the way](#found-on-the-way)
- [Measured and assumed](#measured-and-assumed)

## Why this doc

The passes of this plan put one or two questions to the owner each, and
[outlook.md](outlook.md) reads that as a definition that converges.  Eight of those rulings
are about one subject — when a name is its own value and when it stands for a place that
lives elsewhere — and each answers it for one more form: a bind, a loop variable, a
parameter, a whole write, a value struct, an operator's operand, a capture.  The formal
text has those eight sentences and not the one they follow from.

This doc writes that one rule, checks the eight against it, and shows with programs a
programmer writes where they do not fit.  Its cells and its census are in
[probes/value-or-place/](probes/value-or-place/).

## The rule

> **A name holds a value of its own.**  Reading it gives its contents; writing it, whole
> or in part, changes only what it holds.
>
> **Except a binder name over a record type.**  A parameter, a loop variable or a pattern
> capture whose type is a struct, an enum with fields, a vector or a keyed collection
> STANDS FOR THE PLACE it was handed: a read sees the place, and a part write — a field,
> an element, an append — writes the place.  A whole write ends that: from there the name
> holds a value of its own.
>
> **`&` stands for its place at every type**, whole writes included, and never ends.

The value types are the scalars, text, a tuple and a value struct: for them a binder name
is a name like any other.

## Six programs

Each is a cell in [probes/value-or-place/](probes/value-or-place/); its `// TODAY:` line is
what both backends print.

### 1. A turn loop — `e01_turn_loop.loft`

```loft
for u in units {
  if u.hp == 0 { u = respawn(u); }
  u.turns += 1;
}
```

Three units, the second dead.  Afterwards the turn counters read **`1 0 1`**: the counter
of the replaced unit went to the loop variable's own record and is gone.  One statement,
`u.turns += 1`, wrote the collection twice and a private record once, and nothing is said.
This is the rule's "a whole write ends that", decided by the path the program took.

### 2. A set kept in a parameter — `e02_set_in_a_parameter.loft`

```loft
fn note(set: vector<integer>, adds: vector<integer>, drop_at: integer, gone: integer) {
  for a in adds {
    if a#index == drop_at { set = [for y in set if y != gone { y }]; }
    set += [a];
  }
}
```

Add 1, add 2, remove 1, add 3.  The caller holds **`[1,2]`**: every add up to the first
removal, and nothing after it.  This is the shape of
`selfhost/src/el_ex_assign.loft::fresh_through`, whose Rust original
(`src/parser/control.rs::fresh_on_every_path`) takes `&mut Vec<u16>` and calls `retain`.
The port reads the same and means something else.

### 3. An operator or a function — `e03_operator_or_function.loft`

```loft
a = p + nudge(p);            // an operator
b = add(p, nudge(p));        // a function
c = add_const(p, nudge(p));  // a function whose parameters are `const`
changed = p != moved(p);     // the use case of C24-R1
```

`nudge` moves `p` in place and answers the correction.  Today all four read the position
AFTER the nudge: **`901 901 901 false`** — `changed` is false though `p` moved.  With
C24-R1 built the first and the last read the contents (`1`, `true`) and the two functions
do not: writing `add(p, q)` for `p + q` changes the answer.

### 4. Helpers over a list — `e04_list_helpers.loft`

| The helper's body | The caller's list, from one wall | The compiler says |
|---|---|---|
| `walls += [w]` | 2 | — |
| `walls = walls + [w]` | **2** | *"a parameter's assignment stays in this function"* |
| `walls = []` | 1 | the same, rightly |
| `walls = other` | 1 | the same, rightly |
| `walls = other + [w]` | **5**: the four walls of `other` and one | *"… stays in this function"* |

A whole write to a vector parameter writes the caller's vector when its right side is a
`+` whose left operand is a vector, and rebinds otherwise (`[w] + walls` rebinds).  The
same holds for a loop variable.  P4-R1's view matrix crossed records only.

### 5. A program's own collection — `e05_own_collection.loft`

```loft
fn extend_vector(route: vector<integer>, more: vector<integer>) { route += more; }
fn extend_path(route: Path, more: Path) { route += more; }   // Path defines `operator plus`
```

**`vector 2 | path 1`**.  `+=` on a vector appends to the caller's; on a type whose `+`
the program wrote, `(Op-Compound)` makes it `route = route + more`, a whole write, and the
caller's path keeps its length.  A program cannot give its own collection the meaning the
built-in one has.

### 6. A parameter as a working value — `e06_working_value.loft`

```loft
fn rotor(p: Part) -> Part { p = limb(p, 1); limb(p, 2) }
```

The shape of `dryopea/src/catalogue.loft::cat_rotor`.  **`caller 1 | answer 2`**: the
caller's part gained the first limb, written through the parameter before it was rebound,
and not the second.  The answer is right; the caller's part is changed by half of what the
function did.

## What exists

`probes/value-or-place/param_census.py` over 7,042 `.loft` files — this repository, the
libraries, dryopea, moros, crawler, hexbody, routing, lavition — lists every write to the
bare name of a record-typed plain parameter.  It is a reading aid: a shadowing local is
counted.

| The write | Sites | What they are |
|---|---|---|
| `p += …` on a vector, a hash, a sorted, an index | 521 | the append idiom; every one relies on the write reaching the caller |
| `p += …` on a record | 8 | a `File` written with the stdlib's own `+=` |
| `p = …` on a vector, no `+` | 18 | tests and probes of the rebind rule, a local the census took for a parameter, and two real ones: `ir_stream.loft::fuse_list` (a working value, answered) and `el_ex_assign.loft::fresh_through` (program 2) |
| `p = … + …` on a vector | 2 | neither is the form of program 4 (a literal, a later statement on the line) |
| `p = …` on a record | 30 | tests and probes of the rebind rule, and one real one: `dryopea/src/catalogue.loft::cat_rotor` (program 6) |
| `p = …` on a hash | 2 | locals of the same name, not parameters |

`const` is written on 2,503 parameters of roughly 22,000 functions in the libraries and the
consumers.  P4's census of loop variables (6,106 files) found seven whole writes, each to a
scalar or a text.

So: the append through a parameter is the commonest write there is, a whole write to a
record-typed binder name is rare outside the tests of its rule, and one of the three real
ones is a defect.

## The eight rulings against the rule

| Ruling | Verdict | Why |
|---|---|---|
| `(B-Copy)`, @C181 — a plain bind copies | derives | the rule's first sentence |
| `(I-Item)` — a loop variable is a view | derives | a binder name over a record.  Its disturbance clause is a second way the view ends, and that one *"tells the author"* where a whole write does not |
| `(F-ParamHeap)` — a parameter shares the caller's store | derives | the same.  Its sentence on `const` meets C24-R1 in question 3 |
| P4-R1 — a whole write to a view rebinds | the rule's own third clause | it makes what a name is depend on the path taken (programs 1, 2); it does not hold for a vector today (program 4) |
| P5-R1 — a value struct is a value everywhere | derives | by its type; unbuilt |
| C24-R1 — an operator's operand is a value, a call keeps `(F-ParamHeap)` | **does not derive** | an operator's parameters are binder names over records, so the rule makes them places.  The ruling is an exception by form (program 3) |
| C20 — an operator's operands are `const` | independent | it is what could make C24-R1 derive: question 3 |
| P17-R1 — a written capture is a link | not on this seam | it holds for a captured scalar too.  It decides by a fact of the whole body (*written anywhere*), where P4-R1 decides by the path |

`(Op-Compound)` — *"`a ⊕= b` is `a = a.m(b)`"* — is a ninth text on the seam.  With P4-R1
it says `walls += [w]` in a helper rebinds; 521 sites and `(F-ParamHeap)`'s own wording
(*"`p.field += …` is visible to the caller"*) say it writes the place.

## The three questions

Each is a question of meaning: its alternatives answer differently for a program above.

### Q1 — what is a whole write, and what is `+=`, on a collection?

| | A — P4-R1 reaches collections; `+=` on a collection is an append to the place | B — a collection is exempt from P4-R1 |
|---|---|---|
| program 4, `walls = walls + [w]` | 1 (today 2) | 2 |
| program 4, `walls = other + [w]` | 1 (today 5) | 5, and `[w] + other` is 1: the rule has to name a shape |
| program 4, `walls += [w]` | 2 | 2 |
| the 521 append sites | unchanged | unchanged |
| the warning *"stays in this function"* | true | false on two shapes |
| `(Op-Compound)` | narrowed: `a = a.m(b)` for a type whose `m` answers a new value; on a collection `+=` is the append | as written |
| program 5 | open either way: a program's type has no spelling for an in-place `+=` (a feature candidate, as P5-G1 to G5 are) | the same |

No site the census found changes its answer under A.  **Recommended: A.**

### Q2 — a view that ends on some paths

| | W1 as ruled, silent (today) | W1, and the mix is told | W3 — a whole write to a record-typed binder name is refused |
|---|---|---|---|
| program 1 | `1 0 1` | `1 0 1`, with a warning at `u.turns += 1`: this write reaches the collection on some paths only | refused; `u.hp = 10` or `units[u#index] = respawn(u)` |
| program 2 | `[1,2]` | `[1,2]`, with the warning at `set += [a]` | refused; a `&` parameter is the spelling |
| program 6 | `caller 1` | `caller 1`, nothing said: no part write follows the rebind | refused; `q = limb(p, 1)` |
| the 3 real sites, the tests of the rule | unchanged | 1 warned (`fresh_through`) | 3 refused, the tests rewritten |
| `(I-Item)`'s *"the author is told"* | holds for a disturbance only | holds for both ways a view ends | not needed |

The second column changes no answer and no ruling.  It is a `warning`, not `advice`:
ignoring it can give a wrong result (DIAGNOSTICS.md § Diagnostic tiers).  **Recommended:
the second column.**  W3 was P4-R1's third alternative and was declined for the
working-value loops; program 6 is the same use on a parameter.

### Q3 — is a `const` binder name a value?

| | Yes — a `const` parameter holds the contents its argument had at the call | No (today, `(F-ParamHeap)` as written) |
|---|---|---|
| program 3 with C24-R1 built: operator, function, `const` function, `changed` | `1 901 1 true` | `1 901 901 true` |
| C24-R1 | derives: C20 makes an operator's operands `const` | stays an exception by form |
| an operator and a function of one signature | mean the same when the function says `const` | differ, with no spelling that makes them agree |
| `(F-ParamHeap)` | one sentence reopened: *"even when the other parameter is declared `const`"* | as written |
| `both(p, p)` with one `const` parameter and one written | the `const` one reads the contents at the call | it reads the write |
| the 2,503 `const` parameters | a copy only where a later argument writes the place or the same place is handed to a written parameter; a reader pays nothing, as under C24-R1 | unchanged |

A `const` name cannot be written through, so the only program that tells the two columns
apart is one where another route writes the place during the call.  **Recommended: yes**,
ruled before C24-R1 is built, since it decides whether that build is one rule or two.

## What other languages do

From the languages' definitions, not from a run.

| The rule's part | The same in | Rust |
|---|---|---|
| a bind gives the name its own value | Swift and C# structs, C++, Go structs | `=` never aliases: it moves, and a copy is `.clone()` |
| a binder name over a record stands for the place | Java, Python, JavaScript, Kotlin classes | `&mut` at the definition and the call; `for e in &mut v` |
| a whole write to it rebinds, by path | Java, Python, JavaScript, Go | `p = x` on a `&mut T` is a type error, `*p = x` writes the place |
| `&` | C++ references, Swift `inout`, C# `ref` | `&mut` with `*p = …` |
| a value struct | Swift and C# structs | any type that is not a reference |

Each half is a known model: a bind is value semantics, a binder is call by sharing.  In the
languages that share at a binder a bind shares too, so they have one model; loft copies at
a bind and shares at a binder for one type.  Fortran and Ada do the same, and both make the
aliasing program illegal or erroneous where loft defines its answer.  Rust refuses every
program that tells the contents from the store (`&p + w(&mut p)` does not compile); loft
declined that on purpose (VS_RUST.md), which is why each such program needs a ruling.

Where the rulings stand apart from all of them:

- **An operator that differs from a function of its signature** (C24-R1 without Q3).  In
  Rust, C++, Swift, Kotlin, C# and Python `a + b` is a call and means what the call means.
- **`+=` as `a = a + b` for every type** (`(Op-Compound)`).  Rust (`AddAssign`, `&mut
  self`), C++, Swift, Kotlin (`plusAssign`) and Python (`__iadd__`) make `+=` an operator
  of its own that writes its left place.  Python's lists are exactly Q1's A: `p += [7]`
  writes the list, `p = p + [7]` rebinds.
- **A whole write that writes through a shared parameter** (program 4's two shapes): none.

## Found on the way

For the builder stream; not filed.

| Id | Kind | What | Where |
|---|---|---|---|
| VP-D1 | Defect (silent) | a whole write to a vector parameter or loop variable whose right side is a `+` with a vector on its left writes the place, against P4-R1 and against the warning on the same line | `e04` |
| VP-D2 | Defect (port) | `fresh_through` removes from its `set_fresh` parameter with a whole write where the Rust original calls `retain` on a `&mut Vec`: after a removal the caller keeps the removed variable and loses every later add.  Read, not run: no failing program was built | `selfhost/src/el_ex_assign.loft:4036`; `e02` is its shape |
| VP-D3 | Defect (store) | a compound write to a by-value record parameter through the program's operator ends with *"a store was freed twice"* on the interpreter under the store checks; `--native` answers.  P5-D1's cure covers the loop variable only | `e05` |
| VP-M1 | Message | *"a parameter's assignment stays in this function"* is printed on the two shapes of VP-D1, where it does not | `e04` |

## Measured and assumed

- **Measured**: the six cells, on the interpreter (store checks on) and `--native`, on
  `tuxedo-loft2` at `8328a3f2`; the census counts.  Its rows on a whole write were sorted
  into tests and real code by file name, and the three real ones were opened.
- **Assumed**: the answers in the columns for what is not built are computed by hand from
  the rule.  The cost line of Q3 rests on C24-R1's own reading of `writes_vector`, not on a
  run.  The other languages' columns are from their definitions.
- **Not crossed**: a pattern capture (the rule names it; no cell here writes one), a keyed
  collection as the binder's type, `par`, and the closures of P17.
