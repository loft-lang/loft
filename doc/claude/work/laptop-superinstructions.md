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
| once the loft of `integration-ready` that can be downloaded has the cure of #3665 | put the comprehension back on the four lines of `selfhost/` and `lib/` whose comment names #3665, and in `small_programs_test.loft`. The check tools are built by that downloaded loft: with the lines put back sooner it builds tools that lose entries and say nothing | the four lines read as comprehensions, and `lil_check` agrees with tools built from them |
| waits for a decision | **#3171**, step 2: A or B of the design on the issue. Step 1 is offered, and the numbers the choice waits for are on the issue | the owner or the merger has chosen, and the row says which |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
