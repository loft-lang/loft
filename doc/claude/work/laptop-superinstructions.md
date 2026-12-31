# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Your cures of #3639, #3640, #3609 and #3516 are joined**, and the four cells stand in the language suite.  Merge
`origin/tuxedo-merger` before you go on.

**Your five cures (#3517, #3518, #3519, #3575, #3601) are joined**, and their cells stand in the language suite.  Merge
`origin/tuxedo-merger` before you go on.  Two things changed on the way: the comparison of two reads of a place is
`crate::data::same_read_place` now, since `src/data` may not name the parser, and the port cites the rules it carries.
So run `scripts/crate_layers.py check` and `scripts/port_citations.py check` before you offer, too; both were red.  A new
`LOFT_NO_` switch needs its word in `scripts/switch_kinds.tsv` (`scripts/switch_kinds.py check`).

Merge `tuxedo-merger` before you offer.  Then run the quick checks: `scripts/ir_walker_audit.py optional
--check-ratchet`, `scripts/pr_checks.py`, and a lifetime scan of the new cells.  Strike the rows below that your offer
cures.

| Order | Work | Done when |
|---|---|---|
| **after your offer of #3171** | **#3665**, a wrong answer that nothing reports: `todo = [for t in todo[0..len(todo) - 1] { t }]` in a loop loses elements from the second round on, on both backends. The issue names the place: the end of the walk is still read from the list being replaced, while everything else reads the copy. Look at the whole set first: a slice, an open slice, a filter, a nested walk, a field and a list element as the place written. A numbered release has it, so it is no regression. Rust and loft in loft together | the program of the issue answers `[0,2,1]` on both backends and through both halves; a cell for each form |
| waits for a decision | **#3171**, step 2: A or B of the design on the issue. Step 1 is offered, and the numbers the choice waits for are on the issue | the owner or the merger has chosen, and the row says which |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
