# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

**Now: offer the batch that closes the class `host`** (ten rows are left open on your branch).  Finish its type check and
the tests that the commit text names as not run, cure what they show, then a `Ready-to-merge:` line.

**In that batch, a red step of `main`** (Test, windows-latest, heavy): two of your tests need more than their
bound of 120 s on Windows.  `library_runs_test.loft` runs 18 programs in `test_a_library_runs_its_own_tests`, and
`library_programs_test.loft` runs all of its programs in one function.  Cut each into files of their own with a part of
the programs, so that a part stays well under a minute there; every program stays tested and the bound is not raised.
`image_content_test` and `https_tests` need the same cut: they pass on a retry only.  So does `rule_places_test`, for
another cause: `tests/scripts/a-file-read-loop-holds-its-cursor.loft` writes a file of a fixed name in the temporary
directory (its `fn path`), so two runs at the same time write one file.  Give the name a part of its own for each run.

**Move to the new base before your next row**: `integration-ready` has the Body structure, and its loft and tools can be
downloaded.  Thirteen of your files meet the change.  The five steps are in
[README.md § Over to the Body structure](README.md#over-to-the-body-structure).

**Next: issue #3663, decided by the owner.**  `loft self-update` on a daily build installs the newest daily build when
there is a newer one.  The issue says all that is wanted.  Both halves in one offer: `src/self_update.rs` and
`self_update_cmd` in `src/main.rs`, `selfhost/src/lil_self_update.loft`, `lil_release.loft` and `lil_help.loft`.  Claim
it when you start.  Its test serves the files of a daily build locally; no test fetches a real one.

**After it: issue #3668, decided by the owner**, a wrong answer that nothing reports: a second declaration of a name
that still exists (`total: integer = 9` in a block, over an outer `total`) is refused, with two ways out in the message.
The comment on the issue says what is wanted; the decision is C221.

**Then: issue #3637, decided by the owner.**  A file's own definition wins over a name that `use lib::*` brings in,
with one advice; a name imported by itself (`use lib::(a, b)`) stays refused.  Decision C98 and the last comment on the
issue say what is wanted, the cells and the text included.  Rust and loft in loft together.

**After #3637, eight small ones of the parser, each decided or settled by a rule, in this order:** issue #3673 (a number is
taken where a character belongs, and the other way round; (C-Only) refuses it; count first who leans on it), issue #3674 (a
field given twice in a literal is refused), issue #3671 (a statement that does nothing gets the `dropped-result` warning; with
it the message for a write to a constant, which reads "Not implemented operation = for type integer"), issue #3672 (`split`
accepts a text), issue #3675 (a value compared with itself or assigned to itself gets a warning), issue #3676 (a whole-number
division that goes into a float gets a warning), issue #3677 (`lost-write` for a text and a
tuple parameter), issue #3678 (`x?.f ?? d` never uses `d` for an absent `x`: a warning).  Both halves each
time; one offer for each.

**A red check of yours, with your next offer**: `called_built_test.loft`, `a_nest_with_no_thread_for_its_next_stack_is_refused`,
fails in the corpus job of `integration-ready`.  `nest.sh` starts `target/release/loft`, and the machine answers "Permission
denied": a program that is downloaded there has lost its right to run.  See first which loft the other rows start there and
let this one start the same.

**Then the ten rows**: the nine of `host_call.rs` (cut their loft test into parts that each stay within the time bound;
the bound is not raised), and `nullable_ret_buffer.rs` and `nstore_caret.rs`.  After them, the rows that wait for
something: go through them once and close each whose reason is gone.

**Your earlier offer is joined**: the Windows and macOS cures, the six issues and the rows of the ledger.  Merge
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
| 0d | Merge `tuxedo-merger` first: your last offer is in it.  The build tool `selfhost/bench/lil_elab.loft` still called `scan_syntax_diagnostics` in its old form: grep `selfhost/bench` and `selfhost/front` too when you change a function's parameters | merged |
| 0c | `library_runs_test::test_a_program_over_several_libraries_runs` and `small_programs_test::test_what_a_program_hands_back`, through `lil_check.py` itself | both right through both halves |
| **1, the main work (owner)** | **The Rust tests that have no loft test yet**: the rows of [test-ledger-tests.tsv](../plans/254-rust-out/test-ledger-tests.tsv) whose status is `open`.  First class `wrapper` (they run a `.loft` file that is there), then `language`, those with a candidate in the column `first` before the rest.  Per test: read what it asserts; name the cell or `.loft` test that asserts all of it, or write that cell; run it on both backends and through both halves of loft in loft; then its row in `test-ledger-closed.tsv` | no row of class `wrapper` or `language` is `open` |
| 1a | **Three programs loft in loft gets wrong and the Rust does not**: issue #3652 first (`v[i] ?? null` in a generic function answers a value that is not null: a wrong answer, silently), then issue #3653 and issue #3654 (refusals). If you filed them, the claim is yours; look first whether one of your last cures covers them already | each answers as the Rust through `lil_check.py`, with a cell or a port test; `Fixes #…` in the commit |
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
