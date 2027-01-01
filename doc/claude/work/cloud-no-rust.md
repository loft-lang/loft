# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

**Your offer of the declared type, the names in messages and issues #3675, #3689, #3693 and #3694 is joined**, with its
cells in the language suite: merge `origin/tuxedo-merger` before you go on.  Offer the later ones the same way.  You need not
build loft in loft first: the type check and the quick checks are enough, and the commit says what has not run.

Three things the join changed, for the next time:
- A rule that you and this list settle by `(B-Scope)` is written as that.  "(owner)" stands only behind what the owner
  has said, so R25 in the README of plan 254 reads "by `(B-Scope)`".
- `BOTH_BACKEND_SWITCHES.md` was over its 1000 lines; the switches of branches, locals and loops stand in
  `BOTH_BACKEND_LOCAL_SWITCHES.md`.  A contract document writes "issue #n", also where you only move a line.
  `python3 scripts/pr_checks.py doc-lint` and `doc-timeline` tell both.
- A later base holds the cure of issue #3636 in `selfhost/src/scope_call_writes.loft` and `scope_lent_answer.loft`.

**Your `split` with a text (issue #3672), the told division (issue #3676), the index of a list and the report of `lil_check` are
joined too**, with their cells.

**Ahead of everything: 56 tests that are red on `integration-ready`, and the next pull request needs them green.**
Parts 2/6, 4/6 and 5/6 of "Rust tests" in the newest run of `ready-checks.yml`; `gh api repos/loft-lang/loft/actions/jobs/<id>/logs`.
Offer them by themselves, as soon as they are right:
1. 39 in `tests/parse_errors.rs` and under `tests/issues` get a warning more than they expect, from issues #3671 and #3675.
   Where the same statement is refused already (`unknown_var`, `typo_var_name`, `wrong_if`, `wrong_cast`, `unknown_sizeof`, the two
   `pln87_d_bind_7` and the like), the compiler is what changes: a statement with an error gets no advice on top, in both
   halves.  Where the program does what the warning says (`v == v` only to use `v`, `x = x`), the test changes: use the
   value in another way, or expect the warning.  Look in `tests/` and in the cells for more of each, not at these 39 alone.
2. `tests/debugger.rs::repl_at_frame_evaluates_struct_frame`: seeding a frame, which runs `pt = Point{x:3,y:4}` in a session
   made from the program's parser, binds nothing, where one pass earlier it bound the name.  Find the change that did it; a name
   declared a second time, or the declared type of a name, is where I would look first.

3. Part 4/6, `tests/selfhost.rs`: ten of its sixteen hold the same programs as texts (`said_parse`, `said_issues`, `said_json`, their
   `more` halves, `said_lifetimes`, `said_lints`, `said_two_wordings`).  They follow what you decide under 1, in the same offer, so that the
   Rust and loft in loft say the same.  `said_drop_gate_more` is cured.  Then `every_selfhost_test_file_has_its_test`:
   `host_live.loft` stands in `selfhost/tests` and in no list.  And look at `scripts`, `site` and `repository` there.

4. Four of the same kind in the round over the corpus: `replaced_loft_test`, `test_the_installer_puts_down_the_whole_bundle` (the loft in
   Rust fails there as well), `called_programs_test` (answers `silent-pass`), `called_libraries_test`, `test_what_a_library_shows`, and
   `host_live.loft`, which is run as a program of its own.

Not yours any more: loft in loft refuses `split` with a text.  The port does not know the second form of a method of the standard library;
`tools` cures it.  The cells of #3672 were not run in loft in loft, as your commit says, and five of the port's own tests found it.

**First: what the next round finds in this offer.**  Issue #3689 and the three late cures for #3693 and #3694 have only been
type-checked in loft in loft, and the suite has not run on `--native`.  The next pass builds the tools from it: read its round
on `integration-ready`, and cure what is red of yours ahead of the rest.

**Then the other small ones of the parser, each decided or settled by a rule:** issue #3677 (`lost-write` for a text and a tuple
parameter), issue #3678 (`x?.f ?? d` never uses `d` for an absent `x`: a warning), and a captured number assigned to itself in a
closure (`n = n`), which the Rust tells and loft in loft does not.  You left that last one to `tuxedo-porter`, who is at the
self-compile: it is yours.  Both halves each time; one offer for each.

Row 34 of the old QUESTIONS.md stays at the end of your list, as R25 says it: `(B-Ref-Repoint)`, the cell that expects the
refusal turned round, and the build.

**No row of the test ledger is open any more; 399 wait for something.**  139 of them wait for one thing, row 45 of
[PORT_WORK](../plans/254-rust-out/PORT_WORK.md): the switches and traces of the rewrites that the Rust reads and loft in loft does
not.  127 wait for the build of a file alone (`projects` has it).  So row 45 is yours now, and the porter leaves it to you.

After those of the parser, in this order:
1. **Row 45.**  Start with the off switches and traces that most ledger rows wait for, and offer about every thirty rows closed.
   A switch goes into the pass that decides, by the name it has in the Rust, and its test shows both answers.  One that the
   Rust has and no test or document uses: name it, it may leave the Rust first, by the owner's word.  None is dropped here.
   `tuxedo-porter`, `projects` and `speed` change the same passes: small offers, and merge `origin/tuxedo-merger` often.
2. Row 1b of the table: the Rust files marked "not ported" in `selfhost/citations/NONE.tsv`.
3. The rows marked `made` in `src-ledger-judged.tsv`: each needs something loft in loft does not do yet.  Say per row what has to
   be built and how large it is, before you build one; the porter has the file-by-file ship build (row 62).
4. The corpus job of the next round on `integration-ready`: your cut tests, and the five that now hold on its machine, run
   there for the first time.  Cure what is still red, ahead of the three above.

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
