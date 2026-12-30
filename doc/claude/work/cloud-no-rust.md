# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

**Your five issues are joined** (a list a function hands on, names in a call, the name of a type, `engine_host` in a
page, a link's plain bind), with your last commits.  The five cells stand in the language suite.  Merge
`origin/tuxedo-merger` before you go on.  Clippy refused three names in `named_arguments.rs` and one condition in
`calls.rs`; both are repaired: run `cargo clippy --bin loft -- -D warnings` before an offer.  Put nothing new into
`el_ex_deliver.loft`: it stands near the ceiling of 5000 lines and is split soon.  Go on with row 1.

`B-Ref-Intro/a-link-to-a-fn-value-is-a-link-like-any-other`, which you saw release a store twice, passes for another
hand on a later tree, a release build, both backends, the store checks on.  Run it once on a build of your merged tree.
Does it still fail, then say in your next commit text: the sha of the tree, the kind of build, the switches, and the
line and message it ends with.

The owner's rule behind this list: loft in loft is the whole of the Rust version, or better.  It drops nothing
by itself.  A feature goes only when it is unstable in the Rust version too, and then it leaves the Rust first.

Your offers up to the said cases on the interpreter are merged, the Windows and macOS cures with them, and the cells you wrote under `cells/rules/` stand in the
language suite now; merge `tuxedo-merger` before you go on.  What you finish next needs a `Ready-to-merge:` line of its own.

**Offer what is finished now.**  The next pull request waits for your macOS and Windows cures (rows 0 and 0b), your cure
of #3593 and the pipe of the C runtime.  Merge `origin/tuxedo-merger`, run the quick checks and end the commit text with
`Ready-to-merge:`.  Go on with row 1 after that, and offer each finished batch the same way, once a day at least.

A new test names every folder its modules come from in its `// @ARGS:` line, also the ones they use themselves:
`build_times_test` was red on Linux and Windows without `lib/loft_ir/src`, and is repaired.

| Order | Work | Done when |
|---|---|---|
| **0, first** | **Three of your tests are red on macOS on `main`** (the job "Test (macos-latest) [heavy]" of its newest CI run). `no_compiler_test`: `/bin/false` is not there on a Mac (it is `/usr/bin/false`), and the message ends in "install the Xcode command-line tools (`xcode-select --install`)". `lang_server_test::test_an_overview_is_offered_and_opened`: a count comes with spaces before or after it from the Mac's `wc` or `uniq`, `"127        1"`. `https_test`: more than 120 s in `test_a_paged_load_says_what_it_does_not_trust` | each asks the same on Linux and macOS, none skips there, and `https_test` takes under 30 s here without losing a case; no limit is raised |
| **0b, with it** | **Six of your tests are red on Windows on `main`** (the job "Test (windows-latest) [heavy]" of the same run). `git_test`: the working tree and "not a git repository" print Windows paths and line ends. `introspect_test::test_the_names_a_source_can_see`: `D:\a\…` with `\` and `/` mixed. `no_compiler_test`: `cl.exe` is found where the test expects no compiler, and it is given what `cc` would take. `pipes_test::test_a_full_disk_is_a_failure`: there is no `/dev/full`. `store_trace_test`: `NAME=C:/…` is read as a path. `processes_test`: more than 120 s | each asks the same there; what Windows does not have is named in the test and left out there only. A place where loft itself is wrong is an issue, not a changed test |
| **0c** | **Tests of loft in loft that do not end within their limit** in the check of every program (the interpreted compiler runs them): `base_names_test`, `called_test`, `places_test`, `free_order_test`, `slot_matrix_test` (687 s), `host_call_test` (811 s), `run_test` (584 s). And two that fail there: `library_runs_test::test_a_program_over_several_libraries_runs` and `small_programs_test::test_what_a_program_hands_back`. Say for each what takes the time: a test that asks too much at once is split by subject; a slow step of loft in loft is a fault, named on an issue with its time | each ends within 120 s on GitHub, or names the issue of the slow step; the two are right |
| **1, the main work (owner)** | **The Rust tests that have no loft test yet**: the rows of [test-ledger-tests.tsv](../plans/254-rust-out/test-ledger-tests.tsv) whose status is `open`.  First class `wrapper` (they run a `.loft` file that is there), then `language`, those with a candidate in the column `first` before the rest.  Per test: read what it asserts; name the cell or `.loft` test that asserts all of it, or write that cell; run it on both backends and through both halves of loft in loft; then its row in `test-ledger-closed.tsv` | no row of class `wrapper` or `language` is `open` |
| 1b | **The Rust files marked "not ported" in `selfhost/citations/NONE.tsv`.** About fifty, and the mark says nothing: `src/parser/match_expr.rs` has its loft half since long, while `src/scopes/acting_links.rs` had none at all and three programs were wrong through it. Read each file and find the loft functions that do its work; most of them were cut out of a bigger file whose loft half is there. Start with the newest files: a cure that went into the Rust alone is the likely gap | each file has a register that names its loft files, or keeps the mark with what is missing: the function, and a small program that shows it. A gap that gives a wrong answer is filed. `port_citations.py check` stays clean |
| 2 | Class `output`, the tests of the emitted C and of dumps: which can be asked of loft in loft's own output today, through `cgen` and `lil_middle`; the others name what they wait for | each row is closed or names what it waits for |
| 3 | The 29 rows of `src-ledger-judged.tsv` marked `made`, Parts 5 to 8 of [PORT_WORK](../plans/254-rust-out/PORT_WORK.md) | its rows are `covered` |
| 4 | Issue #3593: the refusal of a sandboxed call names `fn:t_4Held_go`, a selector that does nothing for a method or a `drop` hook | the selector in the message works when it is followed, in both halves |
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
