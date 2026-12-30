# The work of `laptop-superinstructions`

**Hold the merge of `tuxedo-merger` while this line is here:** its newest join is still being checked.
Go on with your work on the base you have.

How to work, offer and claim: [README.md](README.md).

**Your cures of the tuples are joined**, fourteen issues, and their cells stand in the language suite.  Merge
`origin/tuxedo-merger` before you go on.  The code of the prompt's cures (#3516, #3543, #3544) came along; they count as
cured when their tests have run, so offer them next.  Where your cure of a part of a chosen answer met another one, the
whole step in `src/scopes/scan_set.rs` is gone: the parser's copy stands.

Merge `tuxedo-merger` before you offer.  Then run the quick checks: `scripts/ir_walker_audit.py optional
--check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.  Strike the rows below that your offer
cures.

| Order | Work | Done when |
|---|---|---|
| 12 | **#3516, #3543 and #3544**, the prompt: run their tests in both halves | offered with a `Ready-to-merge:` line |
| 13 | **#3517, #3518 and #3519**, one set: what is logged for an index out of range (rule `E-Report`). It is logged twice where the vector's records are referred to elsewhere, and in a vector of an enum with fields; a guarded read is logged there too, and in a library function that answers a text | a guarded read logs nothing, an unguarded one logs once, both halves |
| 14 | **#3558**: a function may declare `-> vector` without an element type, and the program then corrupts memory. A parameter written that way is refused | the return gets the refusal of the parameter, at the declaration, both halves |
| 15 | **#3575**: a `[for …]` given to a list of a narrow number stores what does not fit. It is refused as `[n]` and `[n; 2]` are, and a fallback (`?? 7`) is used, in both halves | every place the issue names has a cell; the libraries, on a copy, compile as before, or the offer names each line that does not |
| 7c, after your next offer | **#3171**, one of the oldest, a design first: a function that answers a part of its argument hands up a copy, so a walk over a nested value costs the square of its depth. The meaning stays, the answer is the caller's own; the question is when the compiler may leave the copy out, because the caller only reads the answer and drops it. #3147 and #3165 changed that place, so measure again on the base. No run-time test and no counter may decide it, and the plain spelling is the one to make fast | on the issue: the rule in a few lines, what each side must know at compile time, two or three small programs that would break a wrong rule, and what it wins in the walk of the issue. Build it only after that is read |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
