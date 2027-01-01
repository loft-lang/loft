# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

Merge `origin/tuxedo-merger` before you go on.
A new cell gives its receipt as `@falsified-at: <commit>` with `CHANNEL` and `WITNESS`.

Run `scripts/crate_layers.py check` and `scripts/port_citations.py check` before you offer, too.  A new `LOFT_NO_` switch
needs its word in `scripts/switch_kinds.tsv` (`scripts/switch_kinds.py check`).

Merge `tuxedo-merger` before you offer.  Then run the quick checks: `scripts/ir_walker_audit.py optional
--check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.  Strike the rows below that your offer
cures.

**Shared from now on:** `views_of`, `Uses`, `live_range` and `disturbs` of `src/lent_answer.rs`, with their twins in
`selfhost/src/scope_lent_answer.loft`, also answer for R-CopyView (`src/copy_view.rs`): is a value only read for as long as it
lives.  `speed` makes them visible and builds on them.  Go on changing what is inside as your work needs, and keep what they
answer; where that has to change, say so in the offer.

`speed` has your list of programs whose answer stayed lent in your form; `own_part` holds most of them now.  The last form of
issue #3171, an answer that is one record, goes to `speed` with its views for the answers of calls: you need not build it.

| Order | Work | Done when |
|---|---|---|
| **now** | **#3327**: a closure that writes a captured list whole, with a `+` chain that starts with a literal (`v = [9] + w`), keeps only the literal and says nothing. The same write to a local or a field is right, so look at the captured destination first. The offer of `fixer` that touches closures is joined: merge the line first | the six forms of the issue and a captured text, in both halves, with cells under L-CapWrite |
| 2 | **#3324**: a `return` inside the right side of a text `+=` keeps a copy of the text on the interpreter. The release on that path names the variable and not the lifted work text | the four forms of the issue release it, in both halves; a cell that the leak check reads |
| 3 | **#3328**: a closure that writes `null` to a captured `vector<T>?` changes its own copy only, and leaves a store behind. A captured `hash`, text or record is right, so the vector's way to its cell is the one to look at; it may be one cause with #3327 | the null is seen outside on both backends and nothing is left behind, in both halves, with a cell under L-CapWrite |
| 4, before the next offer if it is small | **A red of the join, from the tail call of #3302**: the Rust test `a_decoded_program_compiles_to_the_bytecode_of_its_parse_7` (`src/compile.rs`) says that `tests/scripts/158-guard-free.loft` compiles differently from its decoded image, first in `n_even_big`.  My reading, not tried: what `src/tail_frame.rs` decides from is not in the image that is written and read back | the test is green, and a function with such a tail call is among the programs it reads back |
| 5 | **#3761**: `x = v[0] ?? d` over a list of lists is no copy, so a later write of `v[0]` shows in `x`.  `x = v[0]` and `x = v[0]!` are right, and so are a record and a tuple in place of the inner list: look at what the `??` does with a list that the other three do not meet | right in both halves, for the element there and absent, with a cell |
| 6 | **#3762**: a tuple answered out of a tuple (`t = (v[0]!, 1); t.0`) is refused with a message that names one type twice | the program runs in both halves, also with a list and a text in the inner tuple |
| waits | **#3709**, what is left: case 2, a walk over a list that another parameter shrinks (`param_aliases`). It needs `Data::fn_def_nr` to find a function in its own file, which is in the work of `projects` for #2749, and so do the captures released twice. Cases 1, 3 and 4 are cured, and a default member that calls another member with them. The issue warns that the check of case 2 then refuses ten places of right code: those places stay as they are, and the check learns to tell them apart | case 2 in both halves, with a cell that has a library beside it; the cells of the issue run again as a library |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

## Rules that hold for every cure

- No second form of a function decides an answer.  Where a caller knows more than the function can see, it hands that in as
  a hidden value, and the function keeps one body.  A second form for speed alone is fine.
- No state that loft adds at run time, and no test at run time that decides a release.  A comparison of places that exist
  already, which releases nothing, is allowed.
- The plain language is enough for a game or a script: a cure never asks such a program to write `&`, `const`,
  `reference<T>` or `array<T>` (GOALS.md).

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
