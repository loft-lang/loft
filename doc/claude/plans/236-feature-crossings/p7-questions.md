# P7 — questions of meaning for the owner

The pattern and default cures of `laptop-superinstructions` each took a sensible default where a
rule left a choice.  This page lists those choices.  "Today" is what the branch does; a question
with no answer stays as it is today.  Part of [p7-match-completeness.md](p7-match-completeness.md).

## Programs that compiled before and are refused now

| ID | Question | Today | Recommended |
|---|---|---|---|
| P7-Q1 | A pattern that binds one name twice, `(a, a) => …`, where nothing reads the name | refused, `(P-Linear)` | keep: the second bind hides the first in silence |
| P7-Q2 | A bare `fn f(x: integer);` with no body, no `#native` and no `#c`, in a published library | refused, `(F-Code)` | keep: such a function has nothing to run |
| P7-Q3 | A pattern binding spelled with a capital, `Rest => …`, where no variant has that name | refused | keep: a misspelled variant would take every value |
| P7-Q4 | `h += f()!` where `f` answers a whole keyed collection | refused, as `h += f()` is; `h += { [K { … }] }` adds | keep |

## What a pattern may say

| ID | Question | Today | Recommended |
|---|---|---|---|
| P7-Q5 | A `match` that leaves a value out, over anything but an enum | **decided (owner, loft#3385)**: refused, as an enum's is — a boolean and a tuple name what they miss, a number, a character or a text needs a catch-all, a name takes every value its position can have.  A plain struct keeps advice and `τ?` | read for the build: a `null` in a tuple position is one of that position's values, as in a variant's field, so it needs an arm; the absent value of the subject itself is not changed |
| P7-Q6 | What becomes of the code `match-scalar-hole` | **decided (owner, loft#3385)**: the refusal has no code, as an enum's has none | the code still names a plain struct's hole, the one subject not decided |
| P7-Q7 | `w: A \| B => …` | `w` is the value, whichever alternative matched | keep |
| P7-Q8 | `A \| w: B => …`, and a name inside only one of several nested alternatives | refused: the name would be unbound in the other | keep |
| P7-Q9 | Arms that split a variant by its fields: `Pin { c: R }`, `Pin { c: G }`, no `_` | counted together, as tuples and structs are; a value left out is named, `missing: Pin { c: Green }` (`(M-Total)`) | decided by the owner; C6 and C17 of the [bar](../../bars/OCAML_BAR_PATTERNS.md) |
| P7-Q17 | What the braces after `is V` may bind: `is Val { v: w }` and `is Box { s: Circle { r } }` | a field named alone is bound, `field: pattern` tests it, and a name inside the pattern is refused, naming `match` | bind them, so that the braces read as in an arm: one sentence to learn in place of two, and C21b and C31 of the bar need the other name.  `{ n: integer = 3; … }` stays a block: no pattern holds a `=` |
| P7-Q18 | The body of a `par` loop hands a value its workers read to a function value nobody can name there: a parameter, an element of a list, the answer of a call (loft#3771) | accepted, and no worker sees the write if it makes one | refuse it, as a write that may happen; the ways out are the copy the message names, or a parameter typed `fn(const Bag)`, which is checked where it is handed over.  It refuses programs that are right today |
| P7-Q19 | `a = mk(); clear = fn() { a = Nope; }; a = mk(); clear();` — is `a` cleared? | it depends on the type: an `a` of type `E?` is (`(L-CapWrite)`: one variable, both directions), one of type `E` is not (`(L-CapRebind)`: the closure keeps the record it was built with) | one answer for both: a variable a closure writes whole is one variable, whatever its type.  A reader sees no `?` at the site, and the write is lost without a word |

## Values that may be absent

| ID | Question | Today | Recommended |
|---|---|---|---|
| P7-Q10 | A list whose items are `S?`, also from a comprehension or a `map` | `vector<S?>` | keep |
| P7-Q11 | A list whose first item is `S` and a later one `S?` | `vector<S?>` with no warning, whatever the order; a written `vector<S>` still warns | decided: all items decide the type (`(N-List)`, loft#3357) |
| P7-Q12 | A block that ends in a local of type `S?` | answers `S?` | keep |
| P7-Q13 | A default after a value that is always there: `f()! ?? d`, `S { … } ?? d`, `[1, 2] ?? d` | warned, `redundant-coalesce`; a default behind a plain call stays silent, since it can still run | decided: warn (`(N-Coal)`) |
| P7-Q14 | `fn f() -> text { c: text? = null; c }`: a `text?` local answered where `text` is declared | warned, as `return c;` and an `integer?` are; a parameter after `t += "x"` too | decided: warn (`(N-Store)`) |
| P7-Q15 | `r + f()` where `r: text?` is null and `f` does something | `f` runs, and the sum is null | decided: run it (`(E-Left)`) |
| P7-Q16 | `v: vector<u8> = [for i in 0..2 { n + i }]` with `n = 300`: refuse it, as `[n]` is, or store what the type has for it? | the default, `[0,0]`, or null where the type has one; `?? 7` answers 7, an `else` behind the store runs, and the advice `narrow-fallback` says it.  A loop over constant bounds proves its variable, so `0..10` says nothing | decided by the owner: never refused (@C127, loft#3575) |

## Rules added

- `(H-TextAppend)` in [formal/heap.md](../../formal/heap.md): `o.s += t` writes the addition behind the text the field
  holds, and no name of the old text sees it change (loft#3297).  It states the cost; the answer
  is what `(E-Asgn-Compound)` already gave.

## Not a question of meaning

- The suite cells are in `loft-suite`, under the rule each guards.
- This session makes no `offer`: it may push its own branch only.  The merger takes
  `laptop-superinstructions` from its commits (owner): a commit titled `WIP:` is not finished, and
  the newest commit with a `Ready-to-merge:` line, which says what was checked, is the cut.
