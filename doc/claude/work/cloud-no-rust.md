# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

**Your next task, ahead of all below: untangle the compiler's own files, the C writer first, then the scope pass** (the
owner's order, in [untangling.md](../plans/253-cycle-member-alone/untangling.md): what holds each group together, and the
rules for a cut).  It is the largest brake on every agent and on the compile of a single file, and the test ledger that you
carried is nearly empty.  Your offer of
the last reds of the corpus is joined, with its cells in the language suite.

1. Merge `origin/tuxedo-merger` and build your port again with the cured Rust.  Run the programs that were red on it once
   more; offer a cure for what is still wrong, and nothing else, before the cut.
2. The cut of the C writer by `C_WRITER_CUT.md`, which is read and right: every function keeps one home, and seven are
   handed down.  Begin with the moves that need nothing handed down (`cgen_cx`, `cgen_seen`, `cgen_ask`), each an offer of
   its own.  A move shares no commit with a change.
3. A copy of both operands at each level, which you found in your measured tree, is a cost that a plain program pays too.
   Say in the offer with which smallest program it shows, and whether `const` on the parameter takes it away.  If the
   compiler can see that the copy is not needed and makes it all the same, file it as a performance defect.
4. The scope pass, as said below.

**Your five issues (#3780, #3781, #3345, #3782, #3786) are joined**, with their cells in the language suite and a line in the changelog.

**Your first scope cut is read and fits the line but for one thing.**  The cure of two regressions (#3779, #3787) came in after it and
touches `scope_args`, `scope_handoff`, `scope_join_rewrite`, `scope_lease_calls` and `scope_reshape_refusals`; the first three conflict.
Merge `origin/tuxedo-merger`, carry those lines to where your cut put the functions, and write `Ready-to-merge: yes`; no whole run
again for that.

**Three reds of yours on `integration-ready`, ahead of the scope cut.**  They are red in the corpus jobs of the round on the tools
with your cures in them.
- `F-Visible/3620-a-program-reads-all-of-its-stack-frames`, interpreted only: the assertion on `here.file` fails.  The jobs start the
  program by a full path, and the Rust gives the path relative to the folder it runs in; look at that first.
- `G-Own/3704-a-closure-yielded-in-a-tuple-stays-the-generators`: six stores are not freed, interpreted and compiled.
- `selfhost/tests/called_programs_test.loft`, compiled only: 1 of the 21 recorded answers of `calls_language` differs,
  `any_all_and_count_if_are_no_methods_of_a_list`; the exit code is right and the text is not.

**The scope cut may start: this is your first task now.**  The large offer of `projects` and the generics of `fixer` are both on
`tuxedo-merger`; merge it and cut by `SCOPE_CUT.md`, in small offers, the moves that hand nothing down first, each joined the same
day.  The other agents leave `scope_*` alone, with one exception: a cure of a regression for the January release may still change a
few lines there.  Where such a cure meets your cut, I carry it over in the join.  The issues and the tree of files below come after it.

**After the scope cut, ahead of the tree of files: issues #3347, #3349 and #3356, looked at as one set**, both halves: each is a
choice with a part or a `??` in an arm, bound to a local or a field.  Of #3347:  A bind whose `if` has a part of a record in one
arm and a literal in the other leaves the literal with its hidden buffer, so the buffer runs the drop hook one pass late and for
the wrong record.  Run its program on today's loft first; the answer may have changed since it was filed.  It answers wrong and
says nothing, and the three are among the five oldest issues without a cure.  Then the tree of files, and row 45 of `PORT_WORK.md`.

**The tree of files is nearly finished; do not design it again.**  `git fetch origin refs/keep/tree-of-files` has it in both
halves (`src/parser/use_tree.rs`, `selfhost/src/use_tree.loft`, `el_use_tree.loft`) with its tests.  Owed: cells in the language
suite that compare the whole output, a comparison of both halves, the static checks, and one commit in place of the steps.  Read it
against your own design of the check on missing `use` lines and say what you would change before you change it.

**Your cure of the copied program is joined**, and the next integration pass builds the tools from it: measure the writing of
`tools/fmt/fmt.loft` on those, and say whether it is back at what it took before the cut.  The cause is wider than your file: naming a
part of a record (`b = x.b`) became a copy of the whole part because the record holds function values.  The plain spelling should be
the fast one.  File it as a performance defect with the smallest program, unless one exists.

**With the scope cut: the missing `use` lines.**  A file that names another module without a `use` line of its own hides an edge
from the tree of files.  `nouse.py` lists them and `--add` writes the lines; it comes into `scripts/` with the next offer of
`projects`.  Yours are `scope_*` and the C writer.

**After the scope cut, and ahead of the issues above: the tree of files.**  Step 4 of the plan in
[253-cycle-member-alone](../plans/253-cycle-member-alone/README.md), rule S1 of its strict rules: the order of the files comes from their
`use` lines alone.  With it comes a check that refuses a module that is named without a `use` line, in both halves, with a message
that names the file and the line to write.  Write the design first, in at most a page, and offer that on its own; nobody else has
this work.

The parser's group (`el_*`) is not yours: its trial comes first.  Row 45 below goes on after the scope pass; only the reds
of a pass that are yours come in between.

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

**Your commit with the red tests, issue #3678 and the forms of one name in two files is joined**, its cells stand in the suite.  Thank
you: 52 places in loft in loft that lost an absence is a real find.  Merge `tuxedo-merger` first.  The join changed one thing: the four
jobs that run in the container install the same packages, so `curl` and `unzip` stand in all four (`scripts/ready_round_test.py`
tells it).

**Ahead of everything: loft in loft built with that commit.**  You say that this build runs; the next pass does it on GitHub as well.
Read what is red there of yours, the eight programs and `B-Ref-Lvalue/3333` included, and cure it first: the next pull request waits
for it.  Until that request is open, only cures of reds and regressions join; offer everything else as before, it joins after.

A program with its own `split`, called as `par(r = split(s), 4)`, is refused (`par_tuple_return_int_int`); another agent has that.

**The strict rules of the build file by file bind all work in loft in loft:**
[strict-rules.md](../plans/253-cycle-member-alone/strict-rules.md).  For you S3, S4, S7 and S10 count most: no second parse, no source of
a library read by its user, no written C read again, and no loft code rewritten to get past the compiler.

**First: what the next round finds in this offer.**  Issue #3689 and the three late cures for #3693 and #3694 have only been
type-checked in loft in loft, and the suite has not run on `--native`.  The next pass builds the tools from it: read its round
on `integration-ready`, and cure what is red of yours ahead of the rest.

**Then the last small one of the parser, settled by a rule:** a captured number assigned to itself in a
closure (`n = n`), which the Rust tells and loft in loft does not.  You left it to `tuxedo-porter`, who is at the
self-compile: it is yours.

Row 34 of the old QUESTIONS.md stays at the end of your list, as R25 says it: `(B-Ref-Repoint)`, the cell that expects the
refusal turned round, and the build.

**No row of the test ledger is open any more; 399 wait for something.**  139 of them wait for one thing, row 45 of
[PORT_WORK](../plans/254-rust-out/PORT_WORK.md): the switches and traces of the rewrites that the Rust reads and loft in loft does
not.  127 wait for the build of a file alone (`projects` has it).  Row 45 is yours, after the files, and the porter leaves it to you.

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
