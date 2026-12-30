# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Your four cures of the prompt and of `-> vector` are joined**, and the new cell stands in the language suite.  Merge
`origin/tuxedo-merger` before you go on.  `B-Ref-Intro/a-link-to-a-fn-value-is-a-link-like-any-other`, which you saw
fail, passes for another hand on the tree you merged with, one more cure in it, a release build, both backends, the store checks on.  So
say in your next commit text how you ran it: the sha of the tree, the backend, the kind of build, the switches, and the
line and message it ends with.

Merge `tuxedo-merger` before you offer.  Then run the quick checks: `scripts/ir_walker_audit.py optional
--check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.  Strike the rows below that your offer
cures.

**Before you offer issue #3575**: `v: vector<u8> = [for i in 0..10 { i }]` is right today and would be refused.  The
owner refuses a form only after the ways to keep it are tried, and P7-Q16 in your list of questions decides it alone.
So put in the offer:

- how many lines in the libraries, the games and the suite would be refused, each with file and line;
- whether what loft has can prove that such a number fits: the bounds of a `for` over a constant range, and a step from
  it (`i * 2`), as a constant `[200]` is taken for a `u8` today;
- what the same rule says of `m += [i]` in a written loop, which is refused already.

The two halves that stand apart, the value that does not fit and the fallback that is used, are wanted at once: offer
#3517, #3518 and #3519, and the fallback, without waiting for this.  Then #3171, which stands first.

| Order | Work | Done when |
|---|---|---|
| first, one of the oldest | **#3171**, one of the oldest, a design first: a function that answers a part of its argument hands up a copy, so a walk over a nested value costs the square of its depth. The meaning stays, the answer is the caller's own; the question is when the compiler may leave the copy out, because the caller only reads the answer and drops it. #3147 and #3165 changed that place, so measure again on the base. No run-time test and no counter may decide it, and the plain spelling is the one to make fast | on the issue: the rule in a few lines, what each side must know at compile time, two or three small programs that would break a wrong rule, and what it wins in the walk of the issue. Build it only after that is read **The design stands on the issue** and waits to be read; nothing is built. |
| 13 | **#3517, #3518 and #3519**, one set: what is logged for an index out of range (rule `E-Report`). It is logged twice where the vector's records are referred to elsewhere, and in a vector of an enum with fields; a guarded read is logged there too, and in a library function that answers a text | a guarded read logs nothing, an unguarded one logs once, both halves |
| 15 | **#3575**: a `[for …]` given to a list of a narrow number stores what does not fit. It is refused as `[n]` and `[n; 2]` are, and a fallback (`?? 7`) is used, in both halves | every place the issue names has a cell; the libraries, on a copy, compile as before, or the offer names each line that does not |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
