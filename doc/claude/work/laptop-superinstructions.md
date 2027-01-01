# The work of `laptop-superinstructions`

How to work, offer and claim: [README.md](README.md).

**Please push what you have of issue #3320 now**, half done as well, with a line in the commit text that says where it stands and what
holds it up.  It is one of the five oldest without a cure.  If it is larger than it looked, say so: then it is cut smaller.

**Your cures of #3667 and #3666 are joined**, and their five cells stand in the language suite.  Merge
`origin/tuxedo-merger` before you go on.  Your cell of R-LentAnswer stood there already, by `speed`, with its receipt.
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
| **now**; #3698 is joined with its cells | **#3320**, one of the five oldest. Decided by the owner, in a comment there: a tuple prints the way it is written, `(1,"a")`, at any depth, also in a list and in a field of a record; `:j` keeps the object with `_0` and `_1`; and the plain form is read back, as for a list. Claim it first. Look for every reader of the old form, the libraries and games among them, and name what you find | the programs of the issue and a round trip, in both halves, with cells; the rule row in `formal/formatting.md`, `TUPLES.md` and `INCONSISTENCIES.md` § 28 say it |
| then, one of the five oldest and free since now | **issue #3302**: a tail call beside a `return` of a local record stays a call, without the warning `(R-TailSelf)` asks for, and stops at the frame limit. Claim it first. The rule gives two right outcomes: the jump, or the call with `tail-call-not-jumped`. The jump is the better one where the local record does not outlive its pass. A sketch of both halves, never compiled and older than the Body structure, stands at `refs/keep/tail-call-own-list-wip`: read it as a sketch. Cells for both outcomes, on both backends and through loft in loft. |
| then | **#3709**: a function answers differently, or is refused, when it stands in a used file instead of the main one. Every library can meet it, and two of its four cases are silent. Look for the one cause first: who looks a name up from the program's own file (`Data::fn_def_nr` and its like, in the parser and in the passes), where the function at hand has a file of its own. The captures released twice are cured by `projects` in its work for #2749: leave `capture_builds`, `rebound_captures`, `Data::fn_def_nr` in `src/data/lookup.rs` and the cascade lookup in `src/store_records/ends.rs` to it.  With that work 31 of the 55 cells are left, so merge it first; `param_aliases` (case 2) is yours. The issue warns that the check of case 2 then refuses ten places of right code: those places stay as they are, and the check learns to tell them apart, or case 2 is offered by itself later | the four cases in both halves, with cells that have a library beside them; the 55 cells of the issue run again as a library, and each that still differs is named with its reason |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
