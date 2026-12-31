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
| **with your offer of #3171**, a red check of yours | `tests/coroutine_view.rs`, test `an_item_is_read_in_place_exactly_where_no_program_can_tell`, is red on `integration-ready` since your cure of the copies that saw a later write.  No answer is wrong: an optimisation got lost.  Eighteen loops that read each item in place copy it now, with the reason "the turn can write a record of the item's type", also where the function called only reads: `t += val(r)`, `r.tot()`, and `filter(ps as iterator<P>, |p| { p.a % 2 == 1 })`.  So the question what a called function writes seems to be answered with "anything" there, for a named function as well as for a lambda; look first whether `use_analysis::params_written_through`, which your #3171 asks, already answers it, and whether your tree still has the red.  Do not write the new verdicts into the test to make it green: only a line whose copy a program can really tell may change, each with that program | the test is green with the old verdicts, or each changed line has its program; the port decides the same; your cells of the cure stay right |
| waits for a decision | **#3171**, step 2: A or B of the design on the issue. Step 1 is offered, and the numbers the choice waits for are on the issue | the owner or the merger has chosen, and the row says which |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
