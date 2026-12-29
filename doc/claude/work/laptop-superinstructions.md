# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Merge `tuxedo-merger` now, before you go on: your branch stands on an older one, which lacks what `integration-ready` holds.  One source meets work of others there, `selfhost/src/el_ex_member.loft`, and `CHANGELOG.md` keeps both sides.  Then offer what is finished, with a `Ready-to-merge:` line: #3348, #3350, #3351 and #3352, the eight receipts below, and what the merged tree was checked with.

| Order | Work | Done when |
|---|---|---|
| 1 | **#3398**, which you have in hand: a default that is calculated, in a generic struct.  It need not hold the offer of the four that are finished | as the issue says |
| 2 | **#3111**, one of the five oldest issues: in a generic, a value a call hands back or a tuple's member is not copied.  The `fixer` releases it; read its last comment first | the cells pass on both halves, with the leak check on |
| 4 | **#3385, decided by the owner** (P7-Q5, P7-Q6): every `match` has an arm for each value or a catch-all: a boolean, a tuple, and one number or text too.  A variable takes what its position can still have | as the issue says; `(M-Total)` and the two rows of p7-questions changed |
| 5 | **#3400**: `if d is Dot { d }` as the filter of a comprehension stops the compiler.  A message that says the braces after `is Dot` name fields is enough | as the issue says |
| 6 | **#3404**: a field behind `v is V && p && ...` is warned about as unchecked; the warning gates, so a right program is refused | as the issue says |
| with your next offer | **The receipts of eight cells of `loft-suite`** miss a field, and a check of `main` counts that as red ([GUARDS.md](../GUARDS.md), the patch receipt).  `HOLDS`: `3001-an-append-keeps…`, the two `3025-a-…`, `3229-a-variable-bound…`, `a-text-grown-by-formatting…`, `a-tuple-answered-at-another-width…`.  `ARMED`: `3129-a-member-of-a-tuples…`.  `WITNESS`: `a-variant-split-with-a-value-left-out…` | `python3 scripts/falsify-review.py --check` names none beyond `tests/falsified_docs.baseline` |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
