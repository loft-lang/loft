# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Your last offer is joined, all eleven cures; their cells stand in the language suite, so write the receipts there
(or offer the changed cells as new ones, as below).  A pull request is open and takes only cures of its own
regressions: what you offer now goes into the next one.

Merge `tuxedo-merger` before you go on: it holds the merge of #3440, your #3385 with its cells in the language suite, and a second single-file cut that changes how tuples are answered and copied.  Before an offer, run the quick checks: `scripts/ir_walker_audit.py optional --check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.

| Order | Work | Done when |
|---|---|---|
| first, small | Fourteen of your fifteen new cells miss a line in their receipt: `python3 scripts/falsify-review.py --check` names each with what it lacks (`HOLDS:`, what must not move; `WITNESS:`, what the control answers; one `CHANNEL:`) | the command prints none of them |
| 7 | **#3524** with **#3486**, one set.  #3524: a call that answers `(L, integer)` is refused where `(L?, integer)` is declared, for a record, a text or a list.  #3486, the rest of the set of the joined #3479 and #3480: an arm that writes `null` in a tuple is refused after a call whose tuple has a plain record there | a cell for the order that is left, on both halves |
| 7a | **#3530**: a tuple in a field or a list element, built from its own members (`b.t = (b.t.1, b.t.0)`), reads what it just wrote; wrong without a word | as the issue says: a local, a field, an element and a nested tuple, both halves |
| 7b | **#3534**, **#3535**, **#3536** and **#3537**, the rest of the stored tuples, one set with 7 and 7a.  #3534 first, it answers wrong without a word: `b.t = (null, 7)` keeps the old enum value.  Then a tuple with a list written into a list element (compiled), and two refusals in a generic | each program of the issues answers as it says, for a field, an element and a link to one, both halves |
| 8 | **#3471**: a library's method over the variants of an enum answers `a.area(5)`, and `area(a, 5)` is an unknown function.  `(F-OneBody)` says one definition answers both; both halves, Rust and loft in loft | as the issue says |
| 11 | **#3492**, **#3513** and **#3529**, one set of false warnings beside the joined #3404: after `?? return` a local still counts as absent where the record is written out in an arm; `?? R { … }` leaves the `?` on a record chosen by an `if`, and a store through a `&T?` parameter is judged by what a guard showed of a read | no warning on both programs, and the right ones still there; both halves |
| 12 | **#3516**: the prompt refuses a struct named like an enum variant of the standard library, which a file accepts | the prompt answers as the file does, both halves |
| 13 | **#3517, #3518 and #3519**, one set: what is logged for an index out of range (rule `E-Report`). It is logged twice where the vector's records are referred to elsewhere, and in a vector of an enum with fields; a guarded read is logged there too, and in a library function that answers a text | a guarded read logs nothing, an unguarded one logs once, both halves |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
