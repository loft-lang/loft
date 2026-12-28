# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

The owner's rule behind this list: loft in loft is the whole of the Rust version, or better.  It drops nothing
by itself.  A feature goes only when it is unstable in the Rust version too, and then it leaves the Rust first.

**First**: `loft self-update`, the checking build, the list of the tests inside `src/` and the cure of #3002 stand
on your branch as whole commits, but none carries the line `Ready-to-merge:`, so none is merged.  Put that line in
the newest commit up to which everything is finished; what is still open may follow after it.

| Order | Work | Done when |
|---|---|---|
| 1 | **Offer what is finished.**  Your last commits (`loft self-update`, a checking build that stops, #3353) look complete and have no `Ready-to-merge:` line | the line is there, or the message says what is missing |
| 2 | **The ledger**: verify each row of `src-ledger.tsv` and bring it to the state of today.  First the rows marked `leaves`, and what the Rust does without a row: [PORT_WORK Part 13, 12](../plans/254-rust-out/PORT_WORK.md#12-the-ledger-says-what-is-there-today) | as that part says |
| 3 | **#3002, decided by the owner**: refuse it.  Two closures of one pass of a loop share a value, one of them writes it, and both outlive the pass in two different structs.  It is a compile error with the two ways out in its message: a value of its own for one of them, or the value made before the loop.  Sharing outside a loop stays allowed.  This replaces the form you built.  `freeze:broken`.  May be done between two steps of row 2 | both halves refuse the program of the issue, and run both ways out |
| 4 | **#3359, decided by the owner**: a JSON number that does not fit keeps its digits and is written back unchanged | as the issue says |
| 5 | What the ledger shows as `made` in Parts 5 to 8 of [PORT_WORK](../plans/254-rust-out/PORT_WORK.md) | its rows are `covered` |

Cells that you cannot push to `loft-suite`: `doc/claude/plans/254-rust-out/cells/rules/<chapter>/<Rule>/`.

Leave alone: the test lists in `tests/selfhost.rs`, the debugger and the profiler (`tuxedo-porter`).
