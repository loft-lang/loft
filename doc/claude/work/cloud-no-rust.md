# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

**Your offer is joined**: the Windows and macOS cures, the six issues and the rows of the ledger.  Merge
`origin/tuxedo-merger` before you go on.  The join added three things that an offer needs from you next time: the
format of `tests/selfhost.rs`, a row in `src-ledger-judged.tsv` for each new test inside `src/`, and in a new cell the
`@falsified-at` line above `CHANNEL`, with an `ARMED` line where a switch shows the fault
(`python3 scripts/pr_checks.py format`, `src-ledger`, and `python3 scripts/falsify-review.py --check`).
`called.loft` had two changes at once: the porter's rolling window stands, with your second exit code and digests in it.

The owner's rule behind this list: loft in loft is the whole of the Rust version, or better.  It drops nothing
by itself.  A feature goes only when it is unstable in the Rust version too, and then it leaves the Rust first.

Offer each finished batch with a `Ready-to-merge:` line of its own, once a day at least.

A new test names every folder its modules come from in its `// @ARGS:` line, also the ones they use themselves:
`build_times_test` was red on Linux and Windows without `lib/loft_ir/src`, and is repaired.

| Order | Work | Done when |
|---|---|---|
| **0, first** | **What your offer says is not tested**: the tests of rows for Windows and macOS on GitHub. Read the Windows job of the checks on `integration-ready` once your offer is in it, and cure what is still red there | the heavy jobs of Windows and macOS are green, or name what is left |
| **0a, holds the pull request** | **Four of your tests fail on GitHub** in "Rust tests 4/6" of the checks on `integration-ready`. (1) `repository_test::test_every_code_says_a_fix_and_where_to_read_of_it`: "92 cases are read". `calls_codes.txt` gained `test_not_written` and lost `redundant_null_negation` and `constant_condition` in a merge: give each of the two a program that still reaches its code, or say in `DIAGNOSTICS.md` terms why none can; do not lower the number to make it green. (2) `scripts_test::test_the_index_is_whole_and_nothing_in_it_is_broken`: `make index` ends with "host loft binary missing", so the test asks for a release build that this job does not make. (3) `private_cache_test` runs into its 120 s, at `test_a_build_works_in_a_folder_of_the_user_alone`: find what takes the time. (4) In the check of loft in loft `processes_test::test_a_stop_takes_the_tree` fails in both halves, and in the Rust too | all four green on GitHub |
| **0b, before your offer** | **Take one cure out of your branch**: `len` of a captured list (`measures_the_capture` in `src/use_analysis.rs`, and its half in `post_scope_dead_stores.loft`). The same red is cured in the cut `follow-the-element`, offered before yours, which judges an append and a write into an element apart, so that `e[0] = 7; len(e)` still warns. Keep your test for it if it asks something that `test_callee_disturb` does not. The split of the said tests is what was asked: offer it with the rest | your branch merges without a conflict over that cut |
| 0c | `library_runs_test::test_a_program_over_several_libraries_runs` and `small_programs_test::test_what_a_program_hands_back`, through `lil_check.py` itself | both right through both halves |
| **1, the main work (owner)** | **The Rust tests that have no loft test yet**: the rows of [test-ledger-tests.tsv](../plans/254-rust-out/test-ledger-tests.tsv) whose status is `open`.  First class `wrapper` (they run a `.loft` file that is there), then `language`, those with a candidate in the column `first` before the rest.  Per test: read what it asserts; name the cell or `.loft` test that asserts all of it, or write that cell; run it on both backends and through both halves of loft in loft; then its row in `test-ledger-closed.tsv` | no row of class `wrapper` or `language` is `open` |
| 1b | **The Rust files marked "not ported" in `selfhost/citations/NONE.tsv`.** About fifty, and the mark says nothing: `src/parser/match_expr.rs` has its loft half since long, while `src/scopes/acting_links.rs` had none at all and three programs were wrong through it. Read each file and find the loft functions that do its work; most of them were cut out of a bigger file whose loft half is there. Start with the newest files: a cure that went into the Rust alone is the likely gap | each file has a register that names its loft files, or keeps the mark with what is missing: the function, and a small program that shows it. A gap that gives a wrong answer is filed. `port_citations.py check` stays clean |
| 2 | Class `output`, the tests of the emitted C and of dumps: which can be asked of loft in loft's own output today, through `cgen` and `lil_middle`; the others name what they wait for | each row is closed or names what it waits for |
| 3 | The 29 rows of `src-ledger-judged.tsv` marked `made`, Parts 5 to 8 of [PORT_WORK](../plans/254-rust-out/PORT_WORK.md) | its rows are `covered` |
| waits | Class `host`: it moves with the tool it tests, when there is one `loft` program | |

**Every batch of programs closes its rows in the same commit.**  Your groups `calls_loads`, `calls_depths`,
`calls_values`, `calls_leaks` and `calls_warned` hold 67 programs of the Rust tests, and the ledger still counts those
tests as `open`: close their rows first, each with the file and case that asserts all of it.  Where a program holds
only a part of its test, the row stays open and says which part is missing.  The count of open rows is how the owner
sees this work.

Offer the ledger often, about every fifty rows, with the count of open rows per class before and after in the commit
text.  A program that answers wrong in loft in loft on the way: write it down for `tuxedo-porter` in the commit text
and go on with the next row; a wrong answer of the Rust is an issue, filed and left free.

Cells that you cannot push to `loft-suite`: `doc/claude/plans/254-rust-out/cells/rules/<chapter>/<Rule>/`.

`tests/selfhost.rs` lists every file of `selfhost/tests/` now; a file you add needs its line there, or its place in
`PORT_CHECK_FILES`.

Leave alone: the other lines of the lists in `tests/selfhost.rs`, the debugger and the profiler (`tuxedo-porter`), and rows 18, 19, 27,
28 and 30 to 34 of Part 8, which `tuxedo-porter` has now.
