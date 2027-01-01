# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Your cures of #3320, #3302 and #3723 are joined**, and their five cells stand in the language suite; the two cells
that held the refusal of a tuple's text are gone.  Merge `origin/tuxedo-merger` before you go on.
A new cell gives its receipt as `@falsified-at: <commit>` with `CHANNEL` and `WITNESS`, as that one does.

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
| **now** | **#3709**: a function answers differently, or is refused, when it stands in a used file instead of the main one. Every library can meet it, and two of its four cases are silent. Look for the one cause first: who looks a name up from the program's own file (`Data::fn_def_nr` and its like, in the parser and in the passes), where the function at hand has a file of its own. The captures released twice are cured by `projects` in its work for #2749: leave `capture_builds`, `rebound_captures`, `Data::fn_def_nr` in `src/data/lookup.rs` and the cascade lookup in `src/store_records/ends.rs` to it.  With that work 31 of the 55 cells are left, so merge it first; `param_aliases` (case 2) is yours. The issue warns that the check of case 2 then refuses ten places of right code: those places stay as they are, and the check learns to tell them apart, or case 2 is offered by itself later | the four cases in both halves, with cells that have a library beside them; the 55 cells of the issue run again as a library, and each that still differs is named with its reason |
| 2 | **#3327**: a closure that writes a captured list whole, with a `+` chain that starts with a literal (`v = [9] + w`), keeps only the literal and says nothing. The same write to a local or a field is right, so look at the captured destination first. `fixer` has an offer on the way that touches closures: merge the line before you start | the six forms of the issue and a captured text, in both halves, with cells under L-CapWrite |
| 3 | **#3324**: a `return` inside the right side of a text `+=` keeps a copy of the text on the interpreter. The release on that path names the variable and not the lifted work text | the four forms of the issue release it, in both halves; a cell that the leak check reads |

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
