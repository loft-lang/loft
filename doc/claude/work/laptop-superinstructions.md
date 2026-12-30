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

**Issue #3575: a comprehension into a narrow list is never refused (owner, @C127).**  A value that does not fit takes the
type's default, or null where the type has one.  Take the refusal out of both halves, and set P7-Q16, the changelog, the
cells and the rule text to that.  So `[for i in 0..2 { n + i }]` with `n = 300` into a `vector<u8>` answers `[0,0]`, which
is right.  What is wrong, and is the work:

| Program, with `n = 300` | Answers | By the rule |
|---|---|---|
| `vector<i8>` from `n + i` | `[-128,-128]` | `[0,0]` |
| `vector<u32>` from `i - 5` | the two numbers plus 2³² | `[0,0]`, (I-Narrow-U32) |
| `vector<i32>` from `n * n * n * n + i` | the low 32 bits | null, what an `i32` element answers for `+=` (C127's `templates()` row) |
| `vector<u8>` from `(n + i) ?? 7` | `[0,0]` | `[7,7]` |
| `vector<u8?>` from `n + i` | `[null,null]` | right |

- A `limit(lo, hi)` type takes zero where its range holds it, else the bound nearest zero.  The same in every place the
  issue names: a field, a write to a field, `+=`, an argument, a returned value.
- It says so as `x += 10` does on a `u8`: the advice `narrow-fallback` and the `range_defaulted` line, from the code that
  gives them now.  An `else` behind the store runs.
- **A loop over constant bounds proves its variable** in `int_range` (`src/parser/store_check.rs`), so `0..10` gives no
  advice, and `v += [i]` and `x: u8 = i` in such a loop are taken.  A cut of its own, after the values.
- The refusals of `x: u8 = n`, `[n]` and `v[0] = n` stay as they are: C127 asks the author there.

Offer #3517, #3518 and #3519 without waiting for this.  Then #3171, which stands first.

| Order | Work | Done when |
|---|---|---|
| first, one of the oldest | **#3171**, one of the oldest, a design first: a function that answers a part of its argument hands up a copy, so a walk over a nested value costs the square of its depth. The meaning stays, the answer is the caller's own; the question is when the compiler may leave the copy out, because the caller only reads the answer and drops it. #3147 and #3165 changed that place, so measure again on the base. No run-time test and no counter may decide it, and the plain spelling is the one to make fast | on the issue: the rule in a few lines, what each side must know at compile time, two or three small programs that would break a wrong rule, and what it wins in the walk of the issue. Build it only after that is read **The design stands on the issue** and waits to be read; nothing is built. |
| 13 | **#3517, #3518 and #3519**, one set: what is logged for an index out of range (rule `E-Report`). It is logged twice where the vector's records are referred to elsewhere, and in a vector of an enum with fields; a guarded read is logged there too, and in a library function that answers a text | a guarded read logs nothing, an unguarded one logs once, both halves |
| 15 | **#3575**: a `[for …]` given to a list of a narrow number stores what does not fit. It takes the default, or null where the type has one, as the paragraph above says; it is never refused. A fallback (`?? 7`) is used, in both halves | every place the issue names has a cell; the libraries, on a copy, compile as before, or the offer names each line that does not |
| 16 | **#3604**: a `break`, `continue` or `return` inside the value of an assignment leaves the half that was built (`v += [x, if x == 3 { continue; } else { 9 }]` keeps a lone 3). (E-Asgn) and (E-Asgn-Compound) settle it: the value comes first, and nothing is written when it is left. Each rewrite that builds in place says when it holds, and none asks whether the value can leave the statement: one question for all of them, asked in one place, not a test per rewrite. A value that cannot be left keeps its rewrite, so no program gets slower | all rows of the issue's table right in both halves and on both backends; the expected text of `I-Break/a-break-ends-the-loop-walking-the-cursor` corrected to ` 5:a 4:a 3`; the C of programs without such a value unchanged |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
