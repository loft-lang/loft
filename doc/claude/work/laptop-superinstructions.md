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
| **first: the next PR waits for it** | **#3171, step 1 answers an empty list.**  A body that releases a local of its own and answers a part of an argument gives its caller an empty list, and says nothing.  It is in the joined line and not on `main`, so it has to be right before the next PR.  Your work in progress on it ("an answer is lent only where its value is the answer") is the cure: offer it by itself, before #3665 and the rest, with a cell that fails without it on both backends.  If it grows, tell so in a commit text: then step 1 is taken out of the line until the cure is there, and nothing of yours is lost  `copy_view::Reach`, which your rule also asks, is being widened by the agent `speed` (issue #3686: it must also answer for a part of the record); you keep `src/lent_answer.rs` and its loft half, and leave `copy_view` to that agent. |
| **after that** | **#3665**, a wrong answer that nothing reports: `todo = [for t in todo[0..len(todo) - 1] { t }]` in a loop loses elements from the second round on, on both backends. The issue names the place: the end of the walk is still read from the list being replaced, while everything else reads the copy. Look at the whole set first: a slice, an open slice, a filter, a nested walk, a field and a list element as the place written. A numbered release has it, so it is no regression. The half in loft in loft is there (`ren_bsrc` in `build_comprehension`, `el_ex_loop.loft`): the Rust follows it, and your cure puts the comprehension back on the lines of `selfhost/` and `lib/` whose comment names the issue | the program of the issue answers `[0,2,1]` on both backends and through both halves; a cell for each form |
| **after #3665** | **#3171, step 2: A.**  The other body answers a list of links to the parts, and the loop of the caller follows them.  B is out: the owner does not want the code of loft in loft rewritten for what the compiler can do, since every programmer would have to write it so too.  Four things hold.  The proof is the one of step 1 and is made at compile time.  A file built alone needs nothing of another file but its header, and keeps the copy where the header does not say enough.  The plain loop keeps its spelling.  Where a part is not a place (a value made in the arm) the copy stays.  Give the calls that change in `lil_middle`, and the instructions of a run, before and after | `Bin { l, r } => [l, r]` in the table of the issue grows with the number of nodes on both backends, with the same answers |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
