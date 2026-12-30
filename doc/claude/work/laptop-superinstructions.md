# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Offer what is finished now.**  Your branch holds the cures of the stored tuples and more (#3534 to #3537, #3548,
#3516, #3543, #3544, #3471) and none of it is offered.  Mark the last commit of a finished set with `Ready-to-merge: yes`
as soon as both halves are right; a set still in work, such as #3556 and #3557, follows in the next offer.  #3548 corrupts
memory, so it should reach the others soon.

Merge `tuxedo-merger` before you offer.  Then run the quick checks: `scripts/ir_walker_audit.py optional
--check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.  Strike the rows below that your offer
cures.

| Order | Work | Done when |
|---|---|---|
| 7 | **#3524** with **#3486**, one set.  #3524: a call that answers `(L, integer)` is refused where `(L?, integer)` is declared, for a record, a text or a list.  #3486, the rest of the set of the joined #3479 and #3480: an arm that writes `null` in a tuple is refused after a call whose tuple has a plain record there | a cell for the order that is left, on both halves |
| 7a | **#3530**: a tuple in a field or a list element, built from its own members (`b.t = (b.t.1, b.t.0)`), reads what it just wrote; wrong without a word | as the issue says: a local, a field, an element and a nested tuple, both halves |
| 7b | **#3534**, **#3535**, **#3536** and **#3537**, the rest of the stored tuples, one set with 7 and 7a.  #3534 first, it answers wrong without a word: `b.t = (null, 7)` keeps the old enum value.  Then a tuple with a list written into a list element (compiled), and two refusals in a generic | each program of the issues answers as it says, for a field, an element and a link to one, both halves |
| 8 | **#3471**: a library's method over the variants of an enum answers `a.area(5)`, and `area(a, 5)` is an unknown function.  `(F-OneBody)` says one definition answers both; both halves, Rust and loft in loft | as the issue says |
| 11 | **#3492**, **#3513** and **#3529**, one set of false warnings beside the joined #3404: after `?? return` a local still counts as absent where the record is written out in an arm; `?? R { … }` leaves the `?` on a record chosen by an `if`, and a store through a `&T?` parameter is judged by what a guard showed of a read | no warning on both programs, and the right ones still there; both halves |
| 12 | **#3516**: the prompt refuses a struct named like an enum variant of the standard library, which a file accepts | the prompt answers as the file does, both halves |
| 13 | **#3517, #3518 and #3519**, one set: what is logged for an index out of range (rule `E-Report`). It is logged twice where the vector's records are referred to elsewhere, and in a vector of an enum with fields; a guarded read is logged there too, and in a library function that answers a text | a guarded read logs nothing, an unguarded one logs once, both halves |
| 14 | **#3558**: a function may declare `-> vector` without an element type, and the program then corrupts memory. A parameter written that way is refused | the return gets the refusal of the parameter, at the declaration, both halves |
| 7c, after your next offer | **#3171**, one of the oldest, a design first: a function that answers a part of its argument hands up a copy, so a walk over a nested value costs the square of its depth. The meaning stays, the answer is the caller's own; the question is when the compiler may leave the copy out, because the caller only reads the answer and drops it. #3147 and #3165 changed that place, so measure again on the base. No run-time test and no counter may decide it, and the plain spelling is the one to make fast | on the issue: the rule in a few lines, what each side must know at compile time, two or three small programs that would break a wrong rule, and what it wins in the walk of the issue. Build it only after that is read |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
