# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Your last offer is joined, all seven cures; their cells stand in the language suite.  The repeated call in
`tests/scripts/2707-…`, which you reported, is cured on `tuxedo-merger` as well.  What you finish now, #3473 with
#3477, #3489 and #3501 to #3505, still fits in the next pull request when it is offered soon: only what holds in both
halves, the rest goes after it.

Merge `tuxedo-merger` before you go on: it holds the merge of #3440, your #3385 with its cells in the language suite, and a second single-file cut that changes how tuples are answered and copied.  Before an offer, run the quick checks: `scripts/ir_walker_audit.py optional --check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.

| Order | Work | Done when |
|---|---|---|
| first, for the next pull request | **The port half of #3400 and #3404 fails two programs** the Rust passes: `tests/reference/is-check.loft`, and the cell `N-Guard/3404-the-body-of-a-loop-reads-what-its-filter-proved.loft` ("fault exit 1" in both halves of the port, on the base that holds your cures) | `python3 selfhost/bench/lil_check.py` passes both; offered by itself, at once |
| 7 | **#3486**, the rest of the set of the joined #3479 and #3480: an arm that writes `null` in a tuple is refused after a call whose tuple has a plain record there | a cell for the order that is left, on both halves |
| 8 | **#3471**: a library's method over the variants of an enum answers `a.area(5)`, and `area(a, 5)` is an unknown function.  `(F-OneBody)` says one definition answers both; both halves, Rust and loft in loft | as the issue says |
| 9 | **#3473** and **#3474**, one set beside #3407 and #3111: a list written to a member of a tuple that holds null; `t.0 += [7]` is lost, and `t.0 = xs` is released twice | a cell for each write (`=`, `+=`, by index), on a local, a field and a parameter, with the leak check on both backends |
| 10 | **#3477**: a slice of a list field as a statement of its own (`e.v[0..1];`) stops the compiler; warn of a value nobody uses, as for other such statements | as the issue says |
| 11 | **#3492** and **#3513**, one set of false warnings beside the joined #3404: `?? R { … }` leaves the `?` on a record chosen by an `if`, and a store through a `&T?` parameter is judged by what a guard showed of a read | no warning on both programs, and the right ones still there; both halves |
| 12 | **#3516**: the prompt refuses a struct named like an enum variant of the standard library, which a file accepts | the prompt answers as the file does, both halves |
| 13 | **#3517, #3518 and #3519**, one set: what is logged for an index out of range (rule `E-Report`). It is logged twice where the vector's records are referred to elsewhere, and in a vector of an enum with fields; a guarded read is logged there too, and in a library function that answers a text | a guarded read logs nothing, an unguarded one logs once, both halves |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
