# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

| Order | Work | Done when |
|---|---|---|
| 1 | **#3229**, which you have in hand: a generic over a list that may hold null | as the issue says |
| 2 | **#3001**, the port half: the Rust half and the cell are on your branch.  One of the five oldest issues | the cell passes on both halves |
| 3 | **Three questions of [p7-questions.md](../plans/236-feature-crossings/p7-questions.md) that are answered**, below | each has its rule, its cell and its row changed |
| 4 | **#3357, decided by the owner** (P7-Q11): all elements of a list literal decide its type together | as the issue says |
| 5 | **#3358**: a returned tuple literal with an `S?` in it answers garbage | as the issue says |
| 6 | **#3351, #3352, #3350**: three faults of a default that is calculated.  One set; the rules settle them | as the issues say |
| 7 | **#3348**: an append counts items that it has already added | as the issue says |
| 8 | **#3367**: a text sum with a nullable operand after the first is typed `text`.  Take it with #3368 if one place cures both | as the issue says |
| 9 | **#3385, decided by the owner** (P7-Q5, P7-Q6): every `match` has an arm for each value or a catch-all: a boolean, a tuple, and one number or text too.  A variable takes what its position can still have | as the issue says; `(M-Total)` and the two rows of p7-questions changed |

## The answers of row 3

Leave out what is on your branch already.

- **P7-Q9** (the owner): arms that split a variant by its enum or boolean fields count together, as tuples and
  structs do.  Change `(M-Total)` and rows C6 and C17 of the bar.  The message names what is missing, such as
  `Pin { c: Green }`.
- **P7-Q13**: `redundant-coalesce` also reports a default behind a value that can never be absent: `f()!`, a
  struct or a list that is written out.  A default behind a plain call can still run, so it stays silent.
- **P7-Q14** (`(N-Store)`): warn.  **P7-Q15** (`(E-Left)`): both sides of the `+` run.
- **P7-Q10** and **P7-Q12**: they stay as they are.

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
