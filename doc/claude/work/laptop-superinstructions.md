# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Your cures of #3639, #3640, #3609 and #3516 are joined**, and the four cells stand in the language suite.  Merge
`origin/tuxedo-merger` before you go on.

**Move to the new base before you offer #3171**: `integration-ready` has the Body structure, and its loft and tools can be
downloaded.  The five steps are in [README.md § Over to the Body structure](README.md#over-to-the-body-structure).

**Before #3171, read issue #3656.** A function that returns its own call and otherwise answers a list out of a field of
its parameter gets that list emptied: the buffer handed to the call is adopted from itself.  `speed` cures it in the
late borrows and the tail jump.  Your first step hands the same kind of answer up as a view, so take these forms in your
matrix: `return f(...)` as a self-call, the same behind `else`, through a second function, and a name bound to it first.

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
| **next**, one of the oldest | **#3171**: build step 1 of the design on the issue, an answer that is a place in one argument is handed up as a view when the caller only reads it. The rule is right: it is (B-Copy) and (F-Ret) left out where no program can see it, decided at compile time. Four conditions. The body `f@ln<mask>` is asked for only where `variants::in_reach` allows a body today, so a file built alone never needs the inside of another file. A fact the caller needs about a function of another file comes from that file's header, and where the header does not say it the call keeps its copy. A body is made only for a call that uses it. `param_writes` answers for a plain parameter in `copy_view::disturbs` too, as you propose. Step 2 (A or B) waits for numbers | P1 to P5 are cells, right in both halves and on both backends; the table of the issue measured again; on the issue, for `lil_middle`: its build time, the size of its C and the number of extra bodies, before and after |
| **after your offer of #3171** | **#3665**, a wrong answer that nothing reports: `todo = [for t in todo[0..len(todo) - 1] { t }]` in a loop loses elements from the second round on, on both backends. The issue names the place: the end of the walk is still read from the list being replaced, while everything else reads the copy. Look at the whole set first: a slice, an open slice, a filter, a nested walk, a field and a list element as the place written. A numbered release has it, so it is no regression. Rust and loft in loft together  The half in loft in loft is there (`ren_bsrc` in `build_comprehension`, `el_ex_loop.loft`): the Rust follows it, and the lines marked `loft#3665` in `selfhost/` and `lib/` go back to the comprehension with your cure | the program of the issue answers `[0,2,1]` on both backends and through both halves; a cell for each form |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
