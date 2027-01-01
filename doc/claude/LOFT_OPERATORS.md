# Loft Operators and Conversions

Operators and their precedence, operators on your own types, the null discharges (`??`, `x?`,
`x!`), the null test that narrows, `as` and the conversion rules, and parsing JSON into a
struct.  Part of the language reference: [LOFT.md](LOFT.md).

---

Listed by precedence, loosest first — each level binds **tighter** than the one above
it, so a lower level groups last (outermost) and a higher level groups first (innermost):

| Precedence | Operators                              | Notes                   |
|------------|----------------------------------------|-------------------------|
| 0 (loosest)| `??`, `?? return`, `?? break`, `?? continue` | null-coalescing / early exit (C56) |
| 1          | `\|\|`, `or`                           | logical OR              |
| 2          | `&&`, `and`                            | logical AND             |
| 3          | `==`, `!=`, `<`, `<=`, `>`, `>=`       | comparison              |
| 4          | `\|`                                   | bitwise OR              |
| 5          | `^`                                    | bitwise EOR             |
| 6          | `&`                                    | bitwise AND — *infix only*; a **leading** `&` is the reference annotation, not an operator (see § References (`&`)) |
| 7          | `<<`, `>>`                             | bit shift               |
| 8          | `-`, `+`                               | addition/subtraction    |
| 9          | `*`, `/`, `%`                          | multiplication/division/modulo |
| 10         | `**`                                    | power — **right-associative** |
| 11 (tightest)| `as`                                 | type cast/conversion (right operand is a *type*) |

**Associativity.** All binary operators are **left-associative** (equal-precedence
operators group left-to-right: `a - b - c` is `(a - b) - c`) except `**` (power),
which is **right-associative**: `2 ** 3 ** 2` is `2 ** (3 ** 2) = 512`. Worked groupings:
`1 + 2 & 3` is `(1 + 2) & 3 == 3` (additive tighter than bitwise-and); `2 * 3 ** 2` is
`2 * (3 ** 2) == 18` (power tighter than multiply); `x as integer as float` is
`(x as integer) as float` (`as` left-associative).

**Comparisons do not chain (non-associative).** The comparison operators
(`==`, `!=`, `<`, `<=`, `>`, `>=`) are **non-associative**: writing two at the same level —
`a == b == c`, `1 < x < 10` — is a **compile error**, because left-associative grouping would
make it `(a == b) == c`, silently comparing a *boolean* to the third operand (the classic C
footgun). Parenthesise if you truly mean the boolean compare (`(a == b) == c`), or combine with
`&&` for a range test (`1 < x && x < 10`).

**A boolean and an integer are not comparable.** `true == 1`, `flag != 0` and the like are a
**compile error** — a `boolean` is `true`/`false`/`null`, not `0`/`1`, so the two are different
types (consistent with `bool < int`, which was always rejected). Convert explicitly if you
really mean it. (`b == null` on a `boolean?` is fine — `null` is not an integer.)

**`==` compares what a value holds, for every type (@C91).** Two structs are equal when their
fields are, a vector when its elements are (in order), a `hash` / `sorted` / `index` / `spatial` /
`trie` when it holds the same records whatever order they were inserted in, a struct-enum value
when the variant and its fields are; a `reference<T>` field is followed to the record it names,
and a cyclic value terminates.  `b = a` copies (@C86), so `a == b` is `true` afterwards.  No type
redefines it (@C134), and `x == null` tests presence.  Whether two names are **one record**
is asked with `&` on both sides — `&a == &b` / `&a != &b` — and `&` on one side only is refused.
`0.0 == -0.0`, and a float key agrees: `0.0` and `-0.0` are one entry of a keyed collection.
Rule: [formal/operational.md](formal/operational.md) `(E-Eq)`.

**Tuples compare lexicographically.** All six operators work between two tuples of the same
arity: the first element decides, and later elements are consulted only while the earlier
ones are equal — so `(1, 9) < (2, 0)` and `(1, 9) < (1, 10)`, while `(1, 9) < (1, 9)` is
false and `(1, 9) <= (1, 9)` is true. Elements are compared with their OWN operators, so
text compares by value (`(1, "abc") == (1, "abc")`) and a nested tuple recurses. An element
type with no such operator says so about the element — `(false, 1) < (true, 0)` reports
*"No matching operator '<' on 'boolean' and 'boolean'"*, because a tuple never invents an
ordering its elements do not have. Different arities are not comparable.
See [TUPLES.md § Comparison](TUPLES.md).

Unary operators: `!` (logical not), `-` (negation / sign), `~` (bitwise NOT). A unary prefix
binds **tighter than every binary operator and than `as`**, and **looser than every postfix**:
its operand is a primary with the calls, fields, indexes and `?` that follow it, so `-5.abs()`
is `-(5.abs()) == -5` and `!b as text` is `(!b) as text`
([grammar.md `(G-Prefix)`](formal/grammar.md)). So `-2 ** 2` is `(-2) ** 2 == 4` (read `-2` as the number
*negative two*), *not* `-(2 ** 2) == -4` as in Python/maths (which treat `-` as a weaker
operator). For a **literal** base this matches the "`-2` is a number" intuition and is silent;
for a **non-literal** base (`-x ** y`, `-f() ** y`) loft emits a **warning** nudging you to
parenthesise, since there the `-` reads as an operator on a subexpression. The grammar rule is
uniform either way — only the reminder is added. Wrap explicitly if you mean the negation to
apply last: `-(x ** 2)`.

`~x` computes the bitwise complement (all bits flipped): `~0 == -1`, `flags & ~32` clears bit 5.
Only defined for `integer`; use `as integer` to convert other types first.

Assignment operators: `=`, `+=`, `-=`, `*=`, `/=`, `%=`.

**Integer `/` and `%` with negatives.** Integer division **truncates toward zero**
(`-7 / 2 == -3`, not `-4`), and `%` returns the remainder that takes the sign of the
**dividend** (`-7 % 2 == -1`, `7 % -2 == 1`) — the C/Rust convention, so `a == (a / b) * b + a % b`
holds. When you want a remainder that wraps into `[0, n)` (the sign of the *divisor*, for
circular indexing), use `floor_mod`: `(-1).floor_mod(3) == 2`. Division or `%` by zero is a
**null**, never a fault (@C80) — discharge it with `?? default`.  An integer division whose answer becomes a float by
itself has lost its fraction first, so `half: float = 7 / 2` is 3 and warns (`fraction-lost`): write `7 as float / 2`
for 3.5, or `(7 / 2) as float` where the whole number is meant.

## Operators on your own type — `operator compare`, `plus`, `minus`, `times`, …

A type gets `<`, `<=`, `>` and `>=` from one method written with `operator` in place of `fn`:

<!-- from tests/reference/operator-compare.loft -->
```loft
value struct Date { ms: integer }
pub operator compare(self: Date, other: Date) -> Ordering { self.ms <=> other.ms }

#test
fn test_a_date_is_ordered_by_its_operator_compare() {
  d1 = Date { ms: 1 };
  d2 = Date { ms: 2 };
  assert(d1 < d2 && (d1 <=> d2) == Less, "d1 <=> d2 is Less");
  assert(!(d1 >= d2), "(d1 <=> d2) != Less");
  dates = [d2, d1];
  dates.sort();                // and every generic bounded by `Ordered`
  assert(dates[0] == d1, "sorted by compare");
}
```

`operator plus`, `minus`, `times`, `divided_by` and `remainder` give `+`, `-`, `*`, `/` and `%`
the same way, `operator negate` the unary `-x`, and `a += b` is `a = a + b`.  The LEFT operand's type decides, chosen by the right operand's
type among its definitions: `d - span` and `d - other_date` may be two `minus`, and `3 * w` is
refused where `w * 3` is not.

`x as T` calls `operator to_t(self: S) -> T`, the target's name in snake case
(`operator to_date_time(self: text) -> DateTime` parses a date text `as DateTime`); a conversion
INTO your type may take a foreign `self`.  `operator to_text` and `operator next` give `"{x}"`
and `for e in x` the same way.  `==` and `!=` compare the fields of every type, always — no type
redefines them, and a comparison of a type's own is a named method; `!x` is the presence test
on every type.
`[…]` belongs to the built-in collections (a type reads through a named method, `x.at(i)`), and
`**` and the bit operators a type cannot define yet.  An interface names the same methods:
`interface Ordered { operator compare(self: Self, other: Self) -> Ordering }`.

An operator that answers a value leaves its operands as they were, as `+` does on a number:
`compare`, `plus`, `minus`, `times`, `divided_by`, `remainder`, `negate` and every `to_t` hold
an operand of a struct, a vector or a collection read-only, and a write through one is refused
where it is written.  To build the answer from an operand, bind it and write the bind, or
write a literal over it — both are built in place when the result goes back into the operand,
so `path += p` stays linear:

```loft
operator plus(self: Path, p: Point) -> Path { r = self; r.pts += [p]; r }
operator plus(self: Path, p: Point) -> Path { Path { pts: self.pts + [p], n: self.n + 1 } }
```

A helper the operator hands an operand to declares that parameter `const` when it only reads
it (`fn size(t: const Tree?) -> integer`), as for any `const` value.  A value struct, a number
and a text are the operator's own values already, and may be written inside it.  `next`, `lit`, `hole_<kind>`, `copy` and `drop` change what they are called on, and
are not held.

Each form is one call of the LEFT operand's method, operands in the order they are written.
A method declared with plain `fn` is an ordinary method, and the operator on that type is
refused saying so; a function NAMED for an operator (`fn OpLt`, `fn OpAdd`) is ordinary too.
An `operator` definition is reached only through its form: `a.plus(b)` is refused saying `a +
b`, so the name stays free for a program's own `fn plus`.  `a <=> b` is the comparison itself,
the `Ordering` of the left operand's `operator compare` — the stdlib's on every built-in ordered
type — so a field-by-field order is `(self.a <=> o.a).then(self.b <=> o.b)`.

A plain enum (no variant carries fields) is the one type of yours that takes no `operator
compare`: its order is its declaration, which `<`, `<=>`, `sort`, `min_of`, `max_of`, a sorted
key and a walk all use, with nothing to define (@C204).  An `operator compare` on one is refused;
sort by another order with `sort_by` and a key (`v.sort_by(fn(r: Rank) -> integer { 0 - (r as
integer) })`), or give that order to a struct that holds the enum.  An enum whose variants carry
fields takes `operator compare` as a struct does.  The rules:
[formal/operators.md](formal/operators.md).

## The `??` operator (null-coalescing)

`lhs ?? rhs` evaluates to `lhs` if it is not null, otherwise evaluates to `rhs`:

<!-- from tests/reference/null-operators.loft -->
```loft
name = record.optional_field ?? "unknown";
count = map_lookup ?? 0;
first = a ?? b ?? c;    // chains: first non-null of a, b, c
```

The operator is right-associative and chains: `a ?? b ?? c` is `a ?? (b ?? c)` — the same value
either way (the first non-null operand, evaluated left to right and stopping there), and the
grouping that makes every operand an arm whose bind COPIES (loft#1612, `formal/grammar.md`
(G-Assoc)).
If `lhs` has a statically-known `null` type (the bare `null` literal), `??` returns `rhs` directly.

**Result type — the discharge is only as complete as the fallback.** `a ?? b` yields `a` when
non-null else `b`, so it can still be null exactly when `b` can: the result type is the non-null
base **only if the fallback `b` is non-null**. A nullable fallback — a bare `null` literal, or a
`τ?`-typed expression — keeps the result `τ?`, so `y: integer = x ?? null` warns that a null
reaches the non-null slot (`(N-Store)`). A chain discharges to non-null iff its *last* fallback is
non-null: `x ?? (a / b) ?? 7` is `integer` (ends in `7`), while `x ?? null` is `integer?`. Discharge
into a non-null slot with a real default (`x ?? 0`), or keep the slot `τ?`.

**Note:** For complex LHS expressions (function calls, field chains), the compiler automatically
materialises the result into a temporary variable so the expression is evaluated exactly once.
Simple variable reads skip the temporary since they have no side effects.

## A null test that leaves proves the value is there

After a test that stops the code when a value is absent, the value reads as present for the
rest of the block, with no `??` needed (`formal/types.md` `(N-Guard)`):

<!-- from tests/reference/null-guard.loft -->
```loft
fn shout(s: text) -> text {
  "{s}!"
}

fn describe(s: text?) -> text {
  if s == null { return "nobody"; }   // the absent case has left
  shout(s)                            // s reads as text here
}

fn greet(name: text?) -> text {
  assert(name != null, "a name");     // a failed assert stops the program
  shout(name)                         // name reads as text here
}
```

The test must be about one name (`v != null`, `if v`, or `v == null` on its failing side), and the
proof lasts until the block ends or the name is written: assigned, or handed to a `&` parameter,
which may store anything there.  A loop body runs again, so a write anywhere in it ends, at the
loop's head, a proof made before the loop.  A closure does not see the proof: inside it, write
`v!`.  The same tests also prove a divisor
non-zero, a square root's operand non-negative, and an index in bounds by contract
(`assert(i < len(v))` before `v[i]`): a NEGATIVE index past the front still reads null
(`(N-Index)`), so test `i >= 0` too when `i` can be negative.

## The `x?` operator (default-fallback) — @PLN116

Postfix `x?` discharges a nullable `x: T?` to `T` by falling back to `T`'s **default** when
`x` is null — pure sugar for `x ?? construct_default(T)`. Where `??` supplies *the default you
give*, `?` supplies *the default the type gives*; that pairing is the mnemonic (`??` = my
default, `?` = the type's). It relieves the `?? 0` / `?? ""` / `?? 0.0` boilerplate that loft's
own null-flow manufactures (DN3 makes float ops yield `float?`; index/map/field reads are
nullable by the @C80 model).

<!-- from tests/reference/null-operators.loft -->
```loft
x = (a / b)?;                // integer? → 0 on divide-by-zero
name = row.label?;           // text?    → "" when the field is null
first = points[i]?;          // Point?   → Point{} (every field defaulted) on out-of-bounds
colour = pixel.tint?;        // Colour?  → the first-defined enum variant
```

Precedence: `?` binds **tightest** (like `.`/`[]`), tighter than `as` and every binary operator,
so `a.b?` is `(a.b)?`, `x? as T` is `(x?) as T`, and — because `??` lexes greedily over `?` —
`a ?? b?` is `a ?? (b?)`. Chaining works: `points[i]?.x` discharges then reads the field.

**A `?` inside a chain ends the question whether anything was there.**  In `points[i]?.x ?? 7` the `?` gives an empty
`Point` for a missing one, and its `x` is 0: the 7 is never used.  Other languages spell a null-safe step `?.`; in loft
the plain `.` is that step, and the absence travels to the end of the chain: `points[i].x ?? 7`.  A `??`, a `?? return`
and a test against null behind such a `?` warn (`absence-lost`), unless the `??` gives what the `?` gives (`?? 0`).

The **default** is the one `has_default(T)` / `construct_default(T)` predicate that also backs the
`S{}` zero value (one home per fact, [Goal E](GOALS.md)): scalar → `0`/`0.0`/`false`/`'\0'`,
`text` → `""`, collection → empty, a **bare** enum → its first-defined variant, record → `S{}` with
every field defaulted, nullable `U?` → `null`.

An enum's first variant is passed over when it needs the enum itself: `Tree { Node { left: Tree,
right: Tree }, Leaf }` defaults to `Leaf`.  A record's enum field takes the enum's default as any
other field takes its type's; `= <variant>` on the field overrules it, and a field typed `E?`
defaults to `null`, never to the first variant.

A **bare reference / non-null `DbRef`** has **no default**, and neither has an enum none of whose
variants ends.  So `x?` on them, or on a record that holds one, and the matching `S{}` are a
**compile** error (a static well-definedness check, fully consistent with "no *runtime* errors
ever" — @C80).

`x?` on a value whose type cannot hold null (a non-null `u8` field, say) is an identity plus
`warning[redundant-default-fallback]` (mirrors `redundant-coalesce` for `??`).

**On the left of an assignment, the `?` is on the READ.** `place? op= e` writes `place`; the
`?` says which value to read when `place` is null. So `x? += 3` on a null `x` is `3` — the
accumulate-from-the-zero idiom — while the bare `x += 3` leaves it null, because a compound
assignment on a scalar or `text` PROPAGATES. For a **collection** the two spellings agree:
appending to a null collection builds the empty one first, so `b.d? += [r]` and `b.d += [r]`
mean the same thing. A plain `place? = e` has no read to discharge and means `place = e`.

<!-- from tests/reference/null-operators.loft -->
```loft
hits: integer? = null;
hits? += 1;                 // 1     — the `?` read the zero, the write landed in `hits`
misses: integer? = null;
misses += 1;                // null  — no `?`, so the null propagates through `+`
```

**A right side that changes the place it is added to is refused.** `o.n += f(o)`, where `f`
writes `o.n`, does not say which value counts, so take the value first:

```loft
x = f(o);
o.n += x;
```

The same goes for `o.n = o.n + f(o)`, for every operator and every type, and for a list handed to
a function that appends to it (`lines += [flush(word, lines)]`). A function of the same file that
writes another field of `o` is fine (@C215, `@FR-E-Asgn-Compound`).

`(a ?? d) += e` is refused rather than guessed: it names two values and no place, so it takes
no assignment at all. A place whose **address calls a function** is fine — `w[idx()]? += 1`
calls `idx()` once, as [@C92](DESIGN_DECISIONS.md) requires of every compound assignment.
Rule: `@FR-E-Asgn-Discharge`, [formal/operational.md](formal/operational.md).

**`e!` takes no default:** the value when present, a halt when absent, its message quoting
the operand (@C160, `(N-Present)`). For a read an invariant guarantees — a table entry by its
own index — where any default would hide a corrupt input. Written against the operand (`x!`;
`!x` with a space is a negation), and it reaches a record with a `reference<T>` field
and a `&T` reference, which `?` cannot:

<!-- from tests/reference/null-operators.loft -->
```loft
p = rows[i]!;               // present, or a halt: "rows[i] is null"
```

## The `as` operator

Used for explicit type casts and conversions:
```
3.14 as integer          // numeric cast: float to integer (truncates toward zero) → integer
"json-text" as Program   // deserialize text as a struct
```

**`as` has two different jobs — a numeric cast vs. a fallible parse.** When the left
operand is a *number*, `as` reinterprets it (truncate/narrow/widen). When the left
operand is **text**, `as integer` / `as float` / `as single` is a **parse that can
fail**, so a bare cast — which asserts it cannot — is a compile error
(`error[text-parse-may-fail]`). Say what a bad parse becomes:
```
n = s as integer             // COMPILE ERROR — a parse cannot be asserted
n = s as integer ?? 0        // n : integer    (a bad parse gives the default)
n = s as integer?            // n : integer?   (null on a bad parse, discharge later)
```
(`(N-Cast)` in [formal/types.md](formal/types.md) — a bad parse is a reachable fault like `÷0`/OOB.)

## Type-conversion rules — when does loft convert automatically?

Loft applies conversions in three modes: **implicit** (no annotation),
**format-only** (implicit, but only inside `"{…}"` interpolation), and
**explicit** (`as` required).  The mode depends on the types involved,
not on the context — which means you can predict what a conversion will
do by looking up the pair in this table:

| From → To                          | Mode          | Notes |
|------------------------------------|---------------|-------|
| `τ?` → `boolean` | Implicit | asks whether the value is there: null is `false`, every other value `true`, `0`, `""` and `[]` too.  A `τ` without the `?` is refused wherever a `boolean` is wanted (`test-not-written`): write the test.  See [LOFT.md § Null representation](LOFT.md#null-representation) |
| Integer ↔ `float` in arithmetic    | Implicit      | `3 + 1.5` is `4.5` — the integer widens to the float operand's width |
| Integer / `single` → `float`       | Implicit      | widening; `single` (32-bit) widens to `float` (64-bit) with no loss |
| Integer → `single`                 | Implicit      | `[1, 2]` is a valid `vector<single>` |
| `float` → `single`                 | Explicit `as` | NARROWING (64→32-bit loses precision).  A bare decimal literal is `float`; write a **`single` literal** with the `f` suffix (`1.0f`) or cast (`x as single`).  This is enforced element-wise: a `vector<single>` literal must be `[1.0f, 2.0f]` or `[a as single, …]` — `[1.0, 2.0]` (float literals) is a compile error ("would lose precision"), never a silent truncation |
| `i32` / narrow int → `integer`     | Implicit      | widening; a 4-byte `i32` (or `u8`/`u16`/`i8`/`i16`) widens into the 8-byte `integer` with no loss |
| `integer` → `u8`/`u16`/`i8`/`i16`/`u32`/`i32` | `?? d`, a `τ?` destination, or a mask | NARROWING — a plain `integer` is 64-bit; writing one into a narrow **struct field**, local, parameter or return (any narrow storage) that the compiler cannot prove fits is refused, and so is a bare `as` there: "narrowing cast from integer to u16 may not fit at runtime; use `u16?` for a checked cast (value or null), give it a fallback with `as u16 ?? <value>`, or mask it first, `(<value> & 65535) as u16`".  A **constant that provably fits** the target is exempt (`x: u16 = 5`, `f(200)`).  The check is range containment **or a drop in storage width**, so it covers every narrow alias — including `i32`, which the range half cannot see (see the row below).  (guard `loft-suite/attic/scripts/931-i32-narrowing-is-checked.loft`) |
| `integer` → `i32` — why it needs the width half | Explicit `as` | `i32` spans the whole 32-bit range, which is the range a plain `integer` *reports*: the 64-bit value lives in an 8-byte slot the bounds do not describe.  So the two specs differ in `forced_size` alone, and `[s.min,s.max] ⊆ [d.min,d.max]` holds for a pair whose storage drops 8 → 4 — range containment alone would let an `i32` field take `5000000000` and store `705032704`. <!-- doc-lint: ok --> The **implicit** stores therefore compare storage width; an **explicit** `as i32` is refused the same way (`i32?`, `as i32 ?? <value>` or a mask are the cures) |
| `float` → integer                  | Explicit `as` | `pi as integer` truncates toward zero; preserves the current sentinel semantics |
| `text` → integer / float / single  | Explicit `as ?? d` or `as τ?` — **a PARSE** | `s as integer` is a fallible parse, so the bare cast is refused (`text-parse-may-fail`). Say what a bad parse becomes: `s as integer ?? 0` (a default) or `s as integer?` (`integer?`, null on a bad parse). This is `(N-Cast)` — a bad parse is a reachable fault, exactly like `÷0` and out-of-bounds indexing. Contrast the *numeric* casts above (`float`→`integer`, width narrowing), which reinterpret an existing number rather than parse text |
| Integer / float / boolean → `text` | **Format-only** | `"n={m}"` renders the value inline; `t = m` with `t: text` is a compile error.  If you want the rendered form as a standalone text value, assign through interpolation: `t = "{m}"` |
| `character` ↔ `integer` (codepoint)| Explicit `as` | `'a' as integer` yields 97 and `98 as character` is `'b'`.  An argument, a field, an element, a key, a default and an answer refuse one where the other is declared; an operator reads the character's number by itself (`'a' + 1`, `c < 128`) |
| `character` ↔ `text`               | See § String literals | Indexing vs. slicing asymmetry; concatenation via interpolation |
| Plain enum → integer (its variant number) | Explicit `as` | `Cold as integer` is 2: variants count from 1.  No position converts one unasked — an argument, an operand beside a number, a declared local, a field, an element, an index, a range bound and a return each refuse it, naming the `as`.  Two values of one enum compare and order with no `as` (`d > North`) (`(Op-EnumNum)`) |
| Integer → plain enum               | Explicit `as` | `2 as Kind` is the variant numbered 2; a number outside `1..=n` is null |
| `text` (of form `"VariantName"`) → plain enum | Explicit `as` / `as E?` | `"West" as Direction`; a literal naming no variant is refused, a runtime text naming none answers the first variant and warns unless written `as E?` (null) or followed by `?? <variant>` (`@C131`) |
| Struct-enum variant → parent enum  | Implicit on assignment | `p: Shape = Circle { r: 1.0 }` works without `as` |
| Struct-enum variant ← parent enum  | `as V` / `as V?` | `if s is V { s as V }` is checked; an unchecked `s as V` warns and a miss answers `V` with its fields defaulted, `s as V?` answers null (`@C131`) |
| `text` → struct / vector<T>        | Explicit `as` or `.parse` | `raw as Program` or `Program.parse(raw)` |

**Rule of thumb:** conversions that cannot fail (widening numeric,
struct-enum up-cast, rendering for display) are implicit.  Conversions
that can fail (narrowing, parsing) require `as` or `.parse` so the
failure point is visible at the call site.  The one special case is
"integer/float → text" — implicit only inside format strings, explicit
elsewhere — because loft treats format interpolation as a dedicated
rendering operation, not a general coercion.

**Narrowing an integer *value* (expression casts).** Writing `x as u8`
when the compiler cannot prove `x` fits `0..=255` is a **compile error**,
not a silent truncation.  Pick the form by what should happen to an
out-of-range value:

- **Fallback** — `x as u8 ?? d`.  A checked narrowing with a default: the
  value when it fits `u8`, otherwise `d` (which must itself fit `u8`).
  The result is a `u8`, so it drops straight into a `u8` field / return /
  local with no further cast.  `x as u8? ?? d` means the same thing; the
  `?`-free form is the natural one.
- **Mask** — `x & 0xFF`.  Keeps the low bits (wraps an out-of-range
  value).  The mask proves the range where it meets the store, so
  `b: u8 = x & 0xFF` needs no `as` — the idiom for byte packing, RGBA, and
  hashing.  The proof belongs to the expression, not to a variable:
  `m = x & 0xFF` makes `m` an `integer`, and `b: u8 = m` is refused.  Mask
  at the store, or declare `m: u8 = x & 0xFF`.
- **Constrain the source type** — declare it `integer limit(0, 255)` (or
  `u8`).  A value that provably fits narrows implicitly, no cast.

Loft does **not** refine a value's range from an `if` guard — inside
`if x <= 255 { … }`, `x` is still a full `integer`.  Use one of the forms
above.

## Parsing (JSON → JsonValue tree → struct)

JSON support has two layers:

**1. `JsonValue` enum (preferred for new code).** `json_parse(text) -> JsonValue` returns
a typed tree covering all six RFC 8259 kinds (`JNull`, `JBool`, `JNumber`, `JString`,
`JArray`, `JObject`).  Malformed input returns `JNull`; the error trail is in
`json_errors()`.  Chained access (`v.field("k").item(0).as_text()`) is safe — every
intermediate failure produces `JNull`, never a trap.  Full surface reference in
[STDLIB.md § JSON](STDLIB.md).

<!-- from tests/reference/json-values.loft -->
```loft
v = json_parse(`{{"users":[{{"name":"Alice"}}]}}`);
name = v.field("users").item(0).field("name").as_text();   // "Alice"
// every intermediate failure produces JNull, never a trap

match v {
  JObject { fields } => { kind = "object with {len(fields)} field"; },
  JArray { items }   => { kind = "array of {len(items)}"; },
  _                  => { kind = "other"; }
}
```

**2. `Type.parse(text)` (legacy, transitional).**  Parses JSON or loft-native text
directly into a struct record.  `Type.parse(JsonValue)` is the preferred replacement
(shipped).

Works for plain structs AND struct-enums (P159).  Struct-enum JSON uses a
discriminant wrapper: `{"Circle":{"radius":3.14}}`.

A failed parse leaves the record at its type's zeros, so ASK whether it failed — either
surface answers, and both are cleared by the next parse:

```
user = User.parse(`{{"id":42,"name":"Alice"}}`);
scores = vector<Score>.parse(`[{{"value":10}},{{"value":20}}]`);
shape = Shape.parse(`{{"Circle":{{"radius":3.14}}}}`);   // struct-enum round-trip

if json_errors() != "" { log_warn(json_errors()); }   // the JSON surface: one text
for e in user#errors { log_warn(e); }                 // the record surface: a vector<text>
```

`x#errors` is a `vector<text>` with one entry per value that did not fit in the parse that
built the value `x` holds — every mismatch, in both parse forms — empty after a parse that
succeeded: test it with `len(x#errors) > 0`.  A value that did not fit leaves its field at
the type's default; the values around it are read.  Reading it
changes nothing, and each of `user`, `scores` and `shape` above answers for its own parse
(@C148).  The errors go where the WHOLE value goes — bound, rebound, passed, returned from a
function, copied to another variable.  A value built any other way has none, and neither has a
part copied out of a parsed value or a parsed value stored into a field or an element.  Ask a
variable: `f()#errors` does not parse, and a variable that is neither a record nor a vector is
refused.  The one-step `Type.parse(text)`, the `text as T` cast and the staged
`Type.parse(json_parse(text))` all fill it; `json_errors()` carries the same mismatches as one
text.  A field the text leaves out takes its default: an enum field its enum's first variant, a
`JsonValue` field `JNull` (`@FR-D-Json`, STDLIB.md § JsonValue surface), an `E?` field null.  A
record with a field that has no default is refused by `text as T` and `T.parse(…)`
(`text-parse-may-leave-a-field-unfilled`).

**A function field is written as the function's name** (`@FR-D-Function`), in text, in JSON and in a
store file, and read back from it:

```
struct Button { label: text, click: fn() -> text = nothing }
fn nothing() -> text { "" }
fn save() -> text { "saved" }

b = Button { label: "Save", click: save };
t = "{b:j}";                    // {"label":"Save","click":"save"}
(t as Button).click();          // "saved"
```

The limits are part of the rule:

1. A text gives the full name of a function, `save`, or `buttons::save` for one of another file; never
   an expression, a closure, a lambda or a number.  A field that holds a closure or a lambda is left
   out when it is written.
2. The function's type is exactly the field's.
3. It is one of the program's own functions, or a `pub` one of a library the program uses; never one
   of the standard library, and never one a library keeps to itself.
4. Which functions those are is fixed when the program is compiled.
5. Anything else gives the field its default and a line in `#errors`; a field the text leaves out
   takes its default.  A type with a function field that declares no default cannot be read, and a
   literal has to name one.
6. In a sandbox a load needs the grants of every function it can name, the default included.

The checked `text as T?` answers null as soon as one value in the text does not fit (`@FR-N-Cast?`),
at any depth: a wrong kind of value, a name the enum has no variant for, a `null` written for an
enum field that may not be null, or no JSON at all.  `text as vector<T>?` is null for one bad row, and `text as T ?? d` answers
`d` for the same texts.  A null holds no `#errors`: `json_errors()` says why.  A missing field that
has a default takes it, an extra one is ignored, and `[]` is an empty vector.  Guards:
`loft-suite/rules/types/N-Cast/3122-a-checked-cast-of-a-text-is-null-when-a-value-does-not-fit.loft`,
`loft-suite/rules/types/D-Enum/a-checked-parse-takes-the-default-of-an-enum-field-the-text-leaves-out.loft`,
`loft-suite/attic/scripts/a-record-errors-read-answers-for-its-own-parse.loft`,
`loft-suite/attic/scripts/a-vector-errors-read-answers-for-its-own-parse.loft`.

---
