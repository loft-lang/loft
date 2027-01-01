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
in loft in loft: leave those three to it.  Your step 2 of issue #3171 is merged, with issue #3691.  It hands out links to parts where a caller only reads, so
ask of your own cut what happens when one of the parts is written through such a link while the list lives, also through a
link kept in a local (`w = &h.l[0]!; x = &w.k; setn(x);`), and give it cells in your next offer, with what it answered.
  **You did that, and found a hole: good.**  `speed` answers the same question in its cut of issue #3636, for every rule that asks it,
so its form stays: take your changes of `src/lent_answer.rs`, `src/copy_view.rs`, `scope_lent_answer.loft` and `walk_view.loft`
out of your offer, and leave the cell in.  If your form keeps a list lent where the one of `speed` copies (`own_part`), say
which program shows it, and it is added there.  Offer issues #3667 and #3666 without waiting for that; the cell may
fail until the cut of `speed` is merged, so name it in the offer.  The last form of issue #3171, an answer that is
one record (`same(n)`, `first(n)`), goes to `speed` with its views for the answers of calls: you need not build it.

| Order | Work | Done when |
|---|---|---|
| once the loft of `integration-ready` that can be downloaded has the cure of #3665 | put the comprehension back on the lines of `selfhost/` and `lib/` whose comment names #3665. Not before: the check tools are built by the downloaded loft, and one without the cure loses the items in silence | no comment names #3665 as the reason for a loop |
| **now** | the cells for a write through a link, above; then **#3667**, a guard of a `match` that orders a value that may be null gives no warning, where an `if` does. It is beside your #3669 | both halves warn in the guard, not where an arm before it takes `null` and not where the guard asks `x != null` first |
| after that | **#3666**, a range with one open end in `match` (`10..`, `..0`, `..=0`). Decided: build it; the issue says what each form takes, and that a number still needs its catch-all arm. Your warning of #3669 then also knows these ranges | the program of the issue prints `minus small big` on both backends and through both halves, with a cell for each form |
| then | **#3698**, `null` among the alternatives of an arm (`1 \| null`, `R \| null`, `w: null`) is refused with a message about `OpEqInt`, where `null` as an arm of its own is taken. Claim it first. It is the same code as #3667, so look at both before you close either | the program of the issue answers `1 1 1 1 1` in both halves, with a cell |
| then | **#3320**, one of the five oldest. Decided by the owner, in a comment there: a tuple prints the way it is written, `(1,"a")`, at any depth, also in a list and in a field of a record; `:j` keeps the object with `_0` and `_1`; and the plain form is read back, as for a list. Claim it first. Look for every reader of the old form, the libraries and games among them, and name what you find | the programs of the issue and a round trip, in both halves, with cells; the rule row in `formal/formatting.md`, `TUPLES.md` and `INCONSISTENCIES.md` § 28 say it |

## Where new cells go

Cells that you cannot push to `loft-suite`:
`doc/claude/plans/236-feature-crossings/probes/p7-match-completeness/suite/<Rule>/`, only the new ones.  All cells you had
there are in the language suite now; the folder starts empty.

Leave alone: #3317, #3339 to #3343, #3355, #3369 and #3370 (tuples and copies), which others have in hand.
