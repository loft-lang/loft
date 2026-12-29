# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Before every row below: the next pull request is being gathered, and your cures belong in it.**
Offer what is finished now, with `git merge origin/tuxedo-merger` first and a `Ready-to-merge:` line with the
issue numbers: #3400 and #3404, #3436, #3437, #3479, #3480 and #3485.  What is not finished stays out and goes
with the pull request after this one.

Merge `tuxedo-merger` before you go on: it holds the merge of #3440, your #3385 with its cells in the language suite, and a second single-file cut that changes how tuples are answered and copied.  Before an offer, run the quick checks: `scripts/ir_walker_audit.py optional --check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.

| Order | Work | Done when |
|---|---|---|
| 5 | **#3400**: `if d is Dot { d }` as the filter of a comprehension stops the compiler.  A message that says the braces after `is Dot` name fields is enough | as the issue says |
| 6 | **#3404**: a field behind `v is V && p && ...` is warned about as unchecked; the warning gates, so a right program is refused | as the issue says |
| 7 | **#3436** and **#3437**, one set: a `match` whose arms are a call's tuple and a written one is refused, and compiled code refuses an arm that names the tuple first | a cell for each form, on both halves |
|  | **#3479** and **#3480**, the same set: a tuple local answered under a declared tuple with a `?` member, and a first arm with a `null` member beside a call.  With them the other order, **#3486**: a first arm that is a call whose record cannot be absent, and a later arm that writes `null` there; one rule for how the arms of a tuple join cures both orders.  **#3489**, found from #3480: `r = (null, 5)` in a local stops the compiler on both backends; an error that says to name the type of the tuple is enough.  The cure of #3369 (`git log --grep 3369`) is the neighbour of #3479: the delivery reads the tuple the tail was converted from.  Look there first | with #3436 in one cut |
| 8 | **#3471**: a library's method over the variants of an enum answers `a.area(5)`, and `area(a, 5)` is an unknown function.  `(F-OneBody)` says one definition answers both; both halves, Rust and loft in loft | as the issue says |
| 9 | **#3473** and **#3474**, one set beside #3407 and #3111: a list written to a member of a tuple that holds null; `t.0 += [7]` is lost, and `t.0 = xs` is released twice | a cell for each write (`=`, `+=`, by index), on a local, a field and a parameter, with the leak check on both backends |
| 10 | **#3477**: a slice of a list field as a statement of its own (`e.v[0..1];`) stops the compiler; warn of a value nobody uses, as for other such statements | as the issue says |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
