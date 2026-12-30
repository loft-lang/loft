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
| 13 | **#3517, #3518 and #3519**, one set: what is logged for an index out of range (rule `E-Report`). It is logged twice where the vector's records are referred to elsewhere, and in a vector of an enum with fields; a guarded read is logged there too, and in a library function that answers a text | a guarded read logs nothing, an unguarded one logs once, both halves |
| 14 | **#3558**: a function may declare `-> vector` without an element type, and the program then corrupts memory. A parameter written that way is refused | the return gets the refusal of the parameter, at the declaration, both halves |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
