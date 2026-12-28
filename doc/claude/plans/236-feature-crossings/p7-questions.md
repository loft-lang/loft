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
| P7-Q5 | A tuple or struct `match` that leaves a value out, where every position is an enum or a boolean | advice, and the match answers `τ?` | keep: an enum subject refuses, but a tuple's holes are easier to miss than to name |
| P7-Q6 | The advice of P7-Q5 uses the code `match-scalar-hole` | the same code | keep: one cure, and a code is a frozen surface |
| P7-Q7 | `w: A \| B => …` | `w` is the value, whichever alternative matched | keep |
| P7-Q8 | `A \| w: B => …`, and a name inside only one of several nested alternatives | refused: the name would be unbound in the other | keep |
| P7-Q9 | Arms that split a variant by its fields: `Pin { c: R }`, `Pin { c: G }`, no `_` | refused as "missing: Pin", as ruled for C8 | reopen C8 and count them: Rust and OCaml do, and the row is C6 and C17 of the [bar](../../bars/OCAML_BAR_PATTERNS.md) |

## Values that may be absent

| ID | Question | Today | Recommended |
|---|---|---|---|
| P7-Q10 | A list whose items are `S?`, also from a comprehension or a `map` | `vector<S?>` | keep |
| P7-Q11 | A list whose first item is `S` and a later one `S?` | `vector<S>`, with a warning at the later item | keep: the first item sets the type everywhere |
| P7-Q12 | A block that ends in a local of type `S?` | answers `S?` | keep |
| P7-Q13 | A default after a value that is always there: `f()! ?? d`, `S { … } ?? d`, `[1, 2] ?? d` | accepted in silence; the default never runs | add an advice: the code reads as if the value could be absent |
| P7-Q14 | `fn f() -> text { c: text? = null; c }`: a `text?` local answered where `text` is declared | null, in silence; the same with a parameter `t` warns, but not after `t += "x"` | warn there too, as `(N-Store)` says; it is new noise in programs that compile clean today |
| P7-Q15 | `r + f()` where `r: text?` is null and `f` does something | `f` does not run, where it does run for `integer?` and for `r += f()` | run it: an operand of `+` is evaluated whatever the other holds |

## Open work

- A generic over a list of records that may be absent (loft#3229): `T` is the value's type, `R?`, in
  every parameter, and only the element of a `vector<T>` is stored with its tag (`@FR-L-Null-Tag`,
  `@FR-G-Mono`), as the hand-written twin stores it.  The marks a template puts on the elements of
  `vector<T?>` (`TV_ELEM_READ`, `TV_ELEM_SET`) go on those of `vector<T>` too, and an instance whose
  `T` cannot be absent drops them.  20 of 24 rows of the matrix answer wrong today or are refused.

## Rules added

- `(H-TextAppend)` in [formal/heap.md](../../formal/heap.md): `o.s += t` writes the addition behind the text the field
  holds, and no name of the old text sees it change (loft#3297).  It states the cost; the answer
  is what `(E-Asgn-Compound)` already gave.

## Not a question of meaning

- The new suite cells wait in [probes/p7-match-completeness/suite](probes/p7-match-completeness/suite)
  until this session may push to `loft-suite`.
- This session makes no `offer`: it may push its own branch only.  The merger takes
  `laptop-superinstructions` from its commits (owner): a commit titled `WIP:` is not finished, and
  the newest commit with a `Ready-to-merge:` line, which says what was checked, is the cut.
