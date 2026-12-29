# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Your cut with the seven issues is merged: merge `tuxedo-merger` before you go on.  It also holds the cure of #3383 (a variant is a type for a parameter alone) and of #3294 and #3334 (a function field in data, and the calculated defaults of a text that is read): #3350 to #3352 touch the same code.

| Order | Work | Done when |
|---|---|---|
| 1 | **#3350, #3351, #3352, #3398**, which you have in hand: a default that is calculated.  #3398 is the same in a generic struct | as the issues say |
| 2 | **#3111**, one of the five oldest issues: in a generic, a value a call hands back or a tuple's member is not copied.  The `fixer` releases it; read its last comment first | the cells pass on both halves, with the leak check on |
| 3 | **#3348**: an append counts items that it has already added | as the issue says |
| 4 | **#3385, decided by the owner** (P7-Q5, P7-Q6): every `match` has an arm for each value or a catch-all: a boolean, a tuple, and one number or text too.  A variable takes what its position can still have | as the issue says; `(M-Total)` and the two rows of p7-questions changed |
| 5 | **#3400**: `if d is Dot { d }` as the filter of a comprehension stops the compiler.  A message that says the braces after `is Dot` name fields is enough | as the issue says |
| 6 | **#3404**: a field behind `v is V && p && ...` is warned about as unchecked; the warning gates, so a right program is refused | as the issue says |
| with your next offer | **The receipts of eight cells of `loft-suite`** miss a field, and a check of `main` counts that as red ([GUARDS.md](../GUARDS.md), the patch receipt).  `HOLDS`: `3001-an-append-keeps…`, the two `3025-a-…`, `3229-a-variable-bound…`, `a-text-grown-by-formatting…`, `a-tuple-answered-at-another-width…`.  `ARMED`: `3129-a-member-of-a-tuples…`.  `WITNESS`: `a-variant-split-with-a-value-left-out…` | `python3 scripts/falsify-review.py --check` names none beyond `tests/falsified_docs.baseline` |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
