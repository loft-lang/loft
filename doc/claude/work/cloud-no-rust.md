# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

**Stop at the next commit and do this first: the next pull request waits for your cures.**  Fourteen issues are
cured on your branch and nowhere else: #3438, #3447 to #3450, #3452, #3454, #3455, #3458, #3460, #3461, #3463, #3478
and #3483.  No new ledger rows, no new programs before this is offered:

1. `git merge origin/tuxedo-merger`.  Some 40 files meet others' work, most in `selfhost/` and the ledgers; the
   ledgers are regenerated, not solved by hand.
2. Run the cells of those issues.  One that does not hold after the merge stays out; name it.
3. Push, with `Ready-to-merge:` and the numbers in the commit text, and one line on what you did not check.

A branch without that line is not merged, however much stands on it.

The owner's rule behind this list: loft in loft is the whole of the Rust version, or better.  It drops nothing
by itself.  A feature goes only when it is unstable in the Rust version too, and then it leaves the Rust first.

Your offers up to the said cases on the interpreter are merged, the Windows and macOS cures with them, and the cells you wrote under `cells/rules/` stand in the
language suite now; merge `tuxedo-merger` before you go on.  What you finish next needs a `Ready-to-merge:` line of its own.

| Order | Work | Done when |
|---|---|---|
| first | **The rest you named yourself**: the cure of `v: vector<text> not null` on the built port, and the 2 of 431 cases in which `said_parse` differs | offered with a `Ready-to-merge:` line |
| now | **Offer what is cured**: the cures of #3438, #3447 to #3450, #3452, #3454 and #3455, each that stands in both halves with its cell, as one cut with a `Ready-to-merge:` line.  Name in it what is not checked; one that is not finished stays out | the line is on your branch |
| with #3360 and #3539 | **#3540**: a list of a native that a function hands on is never released where a field, a tuple or an `if` takes it.  One set with the two you hold; claim it | the program of the issue leaves nothing behind, on both backends and in both halves |
| after it | **#3456**, the name of a type written as a value is taken for `null`: claim it, and look at it with #3454 as one set (a value where a type stands, and the reverse) | cured in both halves with a refusal cell |
| with #3460 | **#3462**: a named argument takes no part in the choice of an overload.  One set with #3460, the choice of an overload; claim it first | both forms answer alike in both halves, with a cell |
| after those | **#3476**: `loft --html` with `engine_host` says the toolchain is incomplete.  The message first: it names what a page has not; then `run_local` and `run_client` in a page, as the library says of itself | the program of the issue, as a page |
| 1 | **The ledger**: verify each row of `src-ledger.tsv` and bring it to the state of today.  First the rows marked `leaves`, and what the Rust does without a row: [PORT_WORK Part 13, 12](../plans/254-rust-out/PORT_WORK.md#12-the-ledger-says-what-is-there-today) | as that part says |
| 2 | What the ledger shows as `made` in Parts 5 to 8 of [PORT_WORK](../plans/254-rust-out/PORT_WORK.md) | its rows are `covered` |

Cells that you cannot push to `loft-suite`: `doc/claude/plans/254-rust-out/cells/rules/<chapter>/<Rule>/`.

`tests/selfhost.rs` lists every file of `selfhost/tests/` now; a file you add needs its line there, or its place in
`PORT_CHECK_FILES`.

Leave alone: the other lines of the lists in `tests/selfhost.rs`, the debugger and the profiler (`tuxedo-porter`), and rows 18, 19, 27,
28 and 30 to 34 of Part 8, which `tuxedo-porter` has now.
