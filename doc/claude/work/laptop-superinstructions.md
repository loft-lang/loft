# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Merge `tuxedo-merger` before you go on: it holds your last offer (#3348, #3350 to #3352, #3398, the receipts), and its cells are in the language suite.  `src/parser/definitions.rs` and `selfhost/src/el_dispatch.loft` now ask both `made` and the name whether the compiler wrote a function.

| Order | Work | Done when |
|---|---|---|
| 1 | **#3111**, one of the five oldest issues: in a generic, a value a call hands back or a tuple's member is not copied.  Offer it by itself as soon as it is right on both halves; the rows below wait for it | the cells pass on both halves, with the leak check on |
| 4 | **#3385, decided by the owner** (P7-Q5, P7-Q6): every `match` has an arm for each value or a catch-all: a boolean, a tuple, and one number or text too.  A variable takes what its position can still have | as the issue says; `(M-Total)` and the two rows of p7-questions changed |
| 5 | **#3400**: `if d is Dot { d }` as the filter of a comprehension stops the compiler.  A message that says the braces after `is Dot` name fields is enough | as the issue says |
| 6 | **#3404**: a field behind `v is V && p && ...` is warned about as unchecked; the warning gates, so a right program is refused | as the issue says |
| 7 | **#3436** and **#3437**, one set: a `match` whose arms are a call's tuple and a written one is refused, and compiled code refuses an arm that names the tuple first | a cell for each form, on both halves |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
