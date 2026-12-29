# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Merge `tuxedo-merger` before you go on: it holds your cure of #3111, and its seven cells are in the language suite, the two that replace a file included.  Three quick checks were red on that offer and are repaired there; run them before you offer: `scripts/ir_walker_audit.py optional --check-ratchet` (a shape test asks `.base()`), `scripts/o_proxy_check.py` (an empty owner list says which fact it reads) and `scripts/join.py quality-rows --check`.

| Order | Work | Done when |
|---|---|---|
| 5 | **#3400**: `if d is Dot { d }` as the filter of a comprehension stops the compiler.  A message that says the braces after `is Dot` name fields is enough | as the issue says |
| 6 | **#3404**: a field behind `v is V && p && ...` is warned about as unchecked; the warning gates, so a right program is refused | as the issue says |
| 7 | **#3436** and **#3437**, one set: a `match` whose arms are a call's tuple and a written one is refused, and compiled code refuses an arm that names the tuple first | a cell for each form, on both halves |
| 8 | **#3471**: a library's method over the variants of an enum answers `a.area(5)`, and `area(a, 5)` is an unknown function.  `(F-OneBody)` says one definition answers both; both halves, Rust and loft in loft | as the issue says |
| 9 | **#3473** and **#3474**, one set beside #3407 and #3111: a list written to a member of a tuple that holds null; `t.0 += [7]` is lost, and `t.0 = xs` is released twice | a cell for each write (`=`, `+=`, by index), on a local, a field and a parameter, with the leak check on both backends |
| 10 | **#3477**: a slice of a list field as a statement of its own (`e.v[0..1];`) stops the compiler; warn of a value nobody uses, as for other such statements | as the issue says |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
