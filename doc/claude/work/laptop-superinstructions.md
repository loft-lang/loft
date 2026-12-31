# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Your cut of #3604, #3606 and #3612 is joined**, and its nine cells stand in the language suite, with the corrected
text of `I-Break/a-break-ends-the-loop-walking-the-cursor`.  Merge `origin/tuxedo-merger` before you go on.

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
| third, one of the oldest | **#3171**: build step 1 of the design on the issue, an answer that is a place in one argument is handed up as a view when the caller only reads it. The rule is right: it is (B-Copy) and (F-Ret) left out where no program can see it, decided at compile time. Four conditions. The body `f@ln<mask>` is asked for only where `variants::in_reach` allows a body today, so a file built alone never needs the inside of another file. A fact the caller needs about a function of another file comes from that file's header, and where the header does not say it the call keeps its copy. A body is made only for a call that uses it. `param_writes` answers for a plain parameter in `copy_view::disturbs` too, as you propose. Step 2 (A or B) waits for numbers | P1 to P5 are cells, right in both halves and on both backends; the table of the issue measured again; on the issue, for `lil_middle`: its build time, the size of its C and the number of extra bodies, before and after |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
