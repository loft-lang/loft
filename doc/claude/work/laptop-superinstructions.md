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

**Shared from now on:** `views_of`, `Uses`, `live_range` and `disturbs` of `src/lent_answer.rs`, with their twins in
`selfhost/src/scope_lent_answer.loft`, also answer for R-CopyView (`src/copy_view.rs`): is a value only read for as long as it
lives.  `speed` makes them visible and builds on them.  Go on changing what is inside as your work needs, and keep what they
answer; where that has to change, say so in the offer.

**A wrong answer of the lent answers, and `speed` cures it now (issue #3636):** a write through a `&` link to a field is taken for a read.
```loft
fn all(h: H) -> vector<P> { h.l }
fn setn(n: &integer) { n = 9; }
fn by_link(h: H, x: &integer) -> integer { v = all(h); setn(x); v[0]!.k }   // 9 where x lies in h.l[0]; must be 1
```
It lies in `reads_parameter` (`src/lent_answer.rs`) and `callee_written_params` (`src/use_analysis.rs`), with `reads_parameter_now`
in loft in loft: leave those three to it.  The last form of issue #3171, an answer that is
one record (`same(n)`, `first(n)`), goes to `speed` with its views for the answers of calls: you need not build it.

| Order | Work | Done when |
|---|---|---|
| **now** | **#3698**, `null` among the alternatives of an arm (`1 \| null`, `R \| null`, `w: null`) is refused with a message about `OpEqInt`, where `null` as an arm of its own is taken. Claim it first. It is the same code as #3667, so look at both before you close either | the program of the issue answers `1 1 1 1 1` in both halves, with a cell |
| then | **#3320**, one of the five oldest. Decided by the owner, in a comment there: a tuple prints the way it is written, `(1,"a")`, at any depth, also in a list and in a field of a record; `:j` keeps the object with `_0` and `_1`; and the plain form is read back, as for a list. Claim it first. Look for every reader of the old form, the libraries and games among them, and name what you find | the programs of the issue and a round trip, in both halves, with cells; the rule row in `formal/formatting.md`, `TUPLES.md` and `INCONSISTENCIES.md` § 28 say it |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
