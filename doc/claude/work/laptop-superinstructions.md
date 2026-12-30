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

**#3517, #3518, #3519 and #3575 are offered**, with #3601, found on the way: a list took the range of a `[for …]` in its
source for its own.  #3171 stands first and waits until its design is read; #3604 goes on meanwhile,
with #3606, on which its cure stands: a local built into a place whose store does not run.

| Order | Work | Done when |
|---|---|---|
| first, one of the oldest | **#3171**, one of the oldest, a design first: a function that answers a part of its argument hands up a copy, so a walk over a nested value costs the square of its depth. The meaning stays, the answer is the caller's own; the question is when the compiler may leave the copy out, because the caller only reads the answer and drops it. #3147 and #3165 changed that place, so measure again on the base. No run-time test and no counter may decide it, and the plain spelling is the one to make fast | on the issue: the rule in a few lines, what each side must know at compile time, two or three small programs that would break a wrong rule, and what it wins in the walk of the issue. Build it only after that is read **The design stands on the issue** and waits to be read; nothing is built. |
| 16 | **#3604**: a `break`, `continue` or `return` inside the value of an assignment leaves the half that was built (`v += [x, if x == 3 { continue; } else { 9 }]` keeps a lone 3). (E-Asgn) and (E-Asgn-Compound) settle it: the value comes first, and nothing is written when it is left. Each rewrite that builds in place says when it holds, and none asks whether the value can leave the statement: one question for all of them, asked in one place, not a test per rewrite. A value that cannot be left keeps its rewrite, so no program gets slower | all rows of the issue's table right in both halves and on both backends; the expected text of `I-Break/a-break-ends-the-loop-walking-the-cursor` corrected to ` 5:a 4:a 3`; the C of programs without such a value unchanged |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
