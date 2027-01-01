# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

**The batch that closes the class `host` is joined**, issue #3663 with it: merge `origin/tuxedo-merger` before you go on.
The four cells of `cells/rules` stand in the language suite, and that folder is empty again.  Your cure of
`nest.sh` came with it.

**First: offer what you have.**  Seven cures stand on your branch and are in no joined line: issues #3637, #3661, #3668, #3673,
#3674, #3671 and #3685, with the slow tests cut in files of their own and the steady `https_waits_test`.  Merge
`origin/tuxedo-merger` (four files meet: `CHANGELOG.md`, `scripts/slot_reach.tsv`, `called_compiled_test.loft`,
`host_call_test.loft`), run your usual checks and give the `Ready-to-merge:` line.  Say in its text which programs of the
language suite follow issue #3668, by file and line, so that the suite moves with it.

**In the same offer, two tests that hold up the next pull request**, since the Rust tests of `integration-ready` run them and a
pull request needs those green:
- `ssh_client_test.loft`: `cc -std=c11` over BearSSL is refused by gcc 14 and later (`getentropy` is not declared under strict
  C).  The Rust compiles those files without `-std`; do the same.
- `kernel_client_test.loft`, two of its six (`test_ticks_go_on_while_a_request_is_out`,
  `test_the_two_servers_of_the_board_say_the_same`): the libraries `server` and `web` are not installed there.  Let them say what
  they need and hold there, as your other tests do, and tell which job does have them, so that they are held somewhere.
If the merge grows large, offer these two by themselves first.

**After that offer, the other small ones of the parser, each decided or settled by a rule:** issue #3672 (`split`
accepts a text), issue #3675 (a value compared with itself or assigned to itself gets a warning), issue #3676 (a whole-number
division that goes into a float gets a warning), issue #3677 (`lost-write` for a text and a
tuple parameter), issue #3678 (`x?.f ?? d` never uses `d` for an absent `x`: a warning).  Both halves each
time; one offer for each.

**A test of yours that is red in the corpus**: `unwritable_place_test.loft`, both tests, with the Rust loft as with yours:
"no such file: …/p.loft".  The corpus runs as an administrator in a folder that is private to it, and the user that `START`
becomes cannot go through that folder.  `START` asks only whether that user reaches `loft`; let it ask the same of `$W`, and
choose a folder it can reach where there is one, so that the test is held there and not only passed over.

**Two more of yours are red in the corpus**: `called_built_test.loft`, one of its 15, the thread sanitizer's (it exits 0 as it
should and what it says differs), and `called_layouts_test.loft`, which needs more than the 600 s of a program there.

**Joined beside your work**: `called_compiled_test.loft` builds the C library that `lcabi` binds before it runs, and
`host_call_test.loft` says when its host program was stopped after 180 s; the writer of that program is now built once
instead of interpreted.  Merge `origin/tuxedo-merger` before you touch either.

**Then the ten rows**: the nine of `host_call.rs` (cut their loft test into parts that each stay within the time bound;
the bound is not raised), and `nullable_ret_buffer.rs` and `nstore_caret.rs`.  The same loft test,
`host_call_test.loft`, is red in the corpus job of `integration-ready`: with the Rust loft
`test_c_host_program_loads_and_calls_compiled_loft_units` ends with `host_call_live failed (-2)`, and loft in loft passes.
The file takes 411 s there, so look first whether that call met a time bound of its own.  Two more
of your loft tests are red in that job, in the half the Rust loft runs: `called_c_test.loft` (one of its 56 programs differs,
`native_c_builds_caches_and_runs_the_program_under_the_run_bounds`) and `called_emitted_test.loft` and
`called_ends_test.loft` (both over the time bound).  After them, the rows that wait for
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
