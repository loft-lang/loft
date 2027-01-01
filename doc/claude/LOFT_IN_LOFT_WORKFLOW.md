<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Working on loft in loft with the integration workflow

For whoever ports the compiler to loft (`selfhost/`, `lib/loft_*`): what to type, by question, and
what the answer looks like.  A push to `integration` starts one run of
`.github/workflows/tools-build.yml` on GitHub, called a **pass**.  It builds loft and the four
check tools (`lil_elab`, `lil_middle`, `lil_vm`, `cgen`), offers them for download and checks the
commit.  All commands run from the root of the checkout; `gh` needs a login.

- [Is there a version I can take](#is-there-a-version-i-can-take)
- [Does loft in loft give other results than Rust](#does-loft-in-loft-give-other-results-than-rust)
- [I changed a file: how do I test it quickly](#i-changed-a-file-how-do-i-test-it-quickly)
- [What did the last pass say](#what-did-the-last-pass-say)
- [Where does my C differ, and what does each step cost](#where-does-my-c-differ-and-what-does-each-step-cost)
- [How long does each of my files take to build](#how-long-does-each-of-my-files-take-to-build)
- [Which program fails, and in which step](#which-program-fails-and-in-which-step)
- [How do I hand over finished work](#how-do-i-hand-over-finished-work)

## Is there a version I can take

```bash
scripts/integration.py update
```

It merges the branch `integration-ready` into yours, with the suite commit that belongs to it, and
fetches its loft and check tools.  `integration-ready` is the newest commit that is a sound base: its
loft and check tools work and can be downloaded.  Commit your work first.

| Answer | What to do |
|---|---|
| `integration-ready does not exist yet: …`, exit 3 | stay on your own tip |
| a list of conflicts, exit 1 | solve them, `git add` them, run `update` again: it finishes the merge |
| exit 0 | you have it |

**Merge, never rebase.**  A test's header names the commit its guard was seen to fail on
(`@falsified-at`).  A rebase gives your commits other names, and those receipts then point nowhere.
How the branch moves: [DEVELOPMENT.md § The `integration` branch](DEVELOPMENT.md#the-integration-branch).

## Does loft in loft give other results than Rust

Ask it for one program:

```bash
python3 selfhost/bench/lil_check.py prog.loft
```

`1 of 1 program(s) pass both halves` means no difference was found; what that leaves out is
[below](#what-no-check-compares).  Otherwise there is a `FAIL` line with two verdicts:
`interpreter`, the program run by `lil_vm`, and `compiler`, the C of `cgen` compiled and run.  The
first word tells the kind:

| Kind | How it reads | Look next at |
|---|---|---|
| **It answers something else.**  The worst kind: nothing stops | `differ …`, `fail stdout mismatch`, `fail exit 0/0 line N` (the program printed other text); `differ silent-pass` (Rust ends with an error, loft in loft does not) | `make lil-diff P=prog.loft` |
| **It refuses** what Rust accepts | `refused …` (the elaborator), `unscoped …` (the scope pass), `unpassed …` (the IR passes), `stopped …` or `unwritten` (the bytecode writer); in the second verdict `refused …` can also be `cgen`'s; `noimage …`: no image was written | the message, then `make lil-diff` |
| **It crashes**, an assertion fails, or it hangs | `fault exit N …`, `fault timeout`, `fault double-free`; `nobuild …`: the C compiler refuses its C | the message; `--timings` for the step |
| **Only the C differs**, the answers agree | no `FAIL`: `emit_compare.py` says `differs` | [Where does my C differ](#where-does-my-c-differ-and-what-does-each-step-cost) |
| **The diagnostics differ** | a missing `@EXPECT_ERROR` or `@EXPECT_WARNING` makes the program fail; any other difference is in the row `diagnostics` of `make lil-diff` | `make lil-diff P=prog.loft` |

`oracle-fail` is no difference: Rust's own run of the program failed, so correct the program first.

An assertion that fails in loft in loft and holds in Rust also reads as `fault`, although it is a
wrong answer.  Read the message before you call it a crash.

**Where a pass shows it.**  The job `loft-in-loft programs with the offered tools` checks
a fixed fortieth of the corpus, enough to say that the offered tools work: its `FAIL` lines are as
above.  The report on the C is on the page of the checks that follow
(`ready-checks.yml`).  The whole corpus, the
changed programs too, runs in `ready-round.yml` once `integration-ready` has moved, and in
`loft-in-loft.yml` on a pull request and on `main`.

**Where the known ones are listed.**

- `selfhost/bench/loft_in_loft.fails.tsv`: programs of the corpus, one a line with both verdicts.
  A list without lines means that all of them pass.
- `selfhost/bench/loft_in_loft.attic.fails.tsv`: the same for the suite's attic.

These lists only shrink: `tests/doc_hygiene.rs` fails when one grows, and a listed program that
starts to answer wrong is a `FAIL` again.  A listed program that passes is named in the
answer, and `--write` takes it off the list.  A difference in the C alone is in no list: the report of each pass counts those.

### What no check compares

`agree` and `pass` say less than they seem to.  Nothing fails on any of these:

- **What a test prints.**  Text is compared for a `@SCRIPT` program, and for a program with a `main`
  and no annotations under `tests/scripts` or in the suite.  Of every other program, a file of
  `test_` functions above all, only the exit is compared: a wrong value that no assertion reads
  passes.  That holds for a file of your own, outside those directories, too.
- **Stores that the compiled program leaves behind.**  It warns and ends with exit 0.
- **A warning or an advice that no annotation claims**, and the wording of a store report.
  `make lil-diff` shows both, for the program you give it.  Its row `diagnostics` also has what the
  tools say of themselves: `stores not freed … main_vector<TypeT>` is a leak of the elaborator,
  since `TypeT` is a type of the compiler and not of your program.
- **The C itself.**  The report counts the differences, and makes nothing red.
- **Programs outside the corpus**: a consumer's program or library is not run through loft in loft.
  A run after each pass is planned for that.
- **Speed.**  The times are reported and have no limit but the time limit of a step.

So when a value matters, assert it, or make the program a `@SCRIPT`.

## I changed a file: how do I test it quickly

```bash
python3 selfhost/bench/lil_check.py --tools            # what must be built, and why; builds nothing
LOFT_BUILD_TIMES=1 python3 selfhost/bench/lil_check.py prog.loft
```

**"The loft half type-checks" means `loft --check selfhost/front/loft.loft`**, which holds every file but
`el_contract`. A check tool holds a part: `lil_elab` the whole elaborator, `lil_middle` most `el_*` files but none of
the passes that run over the parsed program (`el_place_follow`, `el_place_fixup`, `el_walk_position`, `el_read_ahead`,
`el_group_versions`, `el_chain_settle`), so a change there is checked with `lil_elab`.

The check builds the tools your file is part of, and only those; the others are taken from this
checkout or from GitHub.  After an edit of the compiler alone none is built: they are those of the
loft you started from ([DEBUG_LOFT_IN_LOFT.md](DEBUG_LOFT_IN_LOFT.md#after-an-edit-of-the-compiler)).
One line says where each came from:

```
check tools: cgen ready here; lil_elab, lil_middle fetched from GitHub's tools pre-release; lil_vm built here
```

Such a build is per file: files you did not change keep their headers and their objects.  The first
one in a fresh checkout takes that state from GitHub too, and says `lil_vm is built from GitHub's
per-file state, the edited files alone`.  With `LOFT_BUILD_TIMES=1` you see what was reused:

```
library front ends   wall    0.51 s  1 process at most 1 at once, …, 1 reused
C compiles           wall    0.22 s  1 process at most 1 at once, …, slowest tinylib.loft 0.22 s, 4 reused
```

One file changed should read as one library front end and one or two C compiles.  More is built
when:

- **the file is in a circle of `use` lines**: the front end runs again for the whole circle.  The
  elaborator's circle is 74 files, and nearly as slow as a whole build;
- **a type, a constant or a signature changed** that other files use: their C changes too;
- **anything under `src/` or `default/` changed**: then your loft is another one, and all four tools
  are built whole.  Do a change in loft first and the Rust half last, in one go;
- **no state fits**: the line `is built whole, GitHub's per-file state does not serve` says why.

Keep the order of `--lib` options as the scripts have it: another order builds the headers again.
More on the build: [SPLIT_BUILD.md](SPLIT_BUILD.md); on where tools come from:
[DEBUG_LOFT_IN_LOFT.md § Where the check's tools come from](DEBUG_LOFT_IN_LOFT.md#where-the-checks-tools-come-from).

## What did the last pass say

```bash
gh run list -R loft-lang/loft -w tools-build.yml -L 5                   # the newest passes
gh run list -R loft-lang/loft -w tools-build.yml --commit <full sha>    # the pass of one commit
gh run view <run id> -R loft-lang/loft                                  # its jobs; red ones with their steps
gh run view <run id> -R loft-lang/loft --log-failed                     # what the red steps printed
```

The last one answers only when the whole run has ended.  Before that, take the job's number from
`gh run view`:

```bash
gh api repos/loft-lang/loft/actions/jobs/<job id>/logs
```

| Job | What green proves |
|---|---|
| `loft (linux x86_64)` | loft builds and runs a program on both backends; it is offered |
| `lil_elab`, `lil_middle`, `lil_vm`, `cgen` | the tool builds with that loft; it is offered |
| `a fresh checkout builds from the state` | one changed file costs one front end and at most two C compiles elsewhere |
| `language suite (0/4)` … `(3/4)` | every rule's cells hold in **Rust's** loft, on both backends |
| `loft-in-loft programs with the offered tools` | the changed programs and the sample agree with Rust |
| `integration-ready` | all of the above; the branch has moved to this commit |

Then two more runs start on that commit (`gh run list -R loft-lang/loft -w <file>`):

- **The checks**, `ready-checks.yml`.  Green: a pull request can be cut from the commit.  Red: the
  branch stays where it is, and the fix goes into the next pass or onto `daily-pr`.
- **The round**, `ready-round.yml`: the corpus whole, and programs with their libraries.  It only
  reports.

| Job of the checks | What green proves |
|---|---|
| `clippy`, `hygiene`, `census`, `rules, decisions, suite pin`, `documents and catalogues` | the Rust sources, the counted lists, the citations and the documentation are in order |
| `quick checks of every push` | the text checks a pull request runs are green too: format, catalogue, receipts, documentation (`scripts/pr_checks.py`) |
| `Rust tests 1/3 (…)`, `front-end allocation pins` | the Rust tests of what changed since the last commit whose checks were green, by the subjects in the name; the whole curated set where the change reaches every test (`scripts/pass_tests.py plan`) |
| `C from Rust and from loft in loft` | nothing: it reports, see the next question |

`python3 scripts/ready_overview.py` says in its last line whether a pull request can be cut.  How far the loft-written compiler is from doing
without the Rust one is in the part before it, a line per
subject beside the round before.

## Where does my C differ, and what does each step cost

On GitHub, for a sample of the corpus and its largest programs: open the page of the checks' run
(`gh run view <run id> -R loft-lang/loft --web`).  The report has the number of programs and
functions that differ, the causes with the one in most programs first, the programs that are
furthest apart, the ones only one side accepts, and the processor time and peak memory of Rust and
of each of the three steps.  A cause has the first line that differs, the step it comes from, and
the smallest program that shows it.  Every function that differs is a line of `functions.tsv`,
beside the differences themselves:

```bash
gh run download <run id> -R loft-lang/loft -n emitted-c -D /tmp/emitted-c
```

Here, for one program:

```bash
python3 scripts/emit_compare.py prog.loft --out /tmp/emit
```

It ends with the same report, and `/tmp/emit/0000-prog.loft.diff` is the difference, Rust's lines
with `-`.  Rust's side is `loft --emit-c`; `--form run` compares what `loft --native` compiles,
and `--form ship` what `loft --ship` does, without assertions.  The report of the checks has a part
for `emit-c` and one for `ship`.  Only `same` is equal:

| Answer | Meaning |
|---|---|
| `same` | the texts are equal |
| `differs in numbers or order only` | a difference as the next one; often another numbering of types or functions |
| `differs` | another text; the answer of the program can still be the same |
| `only Rust writes C`, `only loft in loft writes C` | one side refused; the column `why` has the message |

Read the times as a comparison of the steps, not of the compilers: Rust is optimised in full, the
three tools as a rule are not, and the report names their build.

The C is the last layer.  To find the first one that differs:

```bash
make lil-diff P=prog.loft
```

How to read its table and go on from there:
[DEBUG_LOFT_IN_LOFT.md § The tool](DEBUG_LOFT_IN_LOFT.md#the-tool).

## Is loft in loft a lot slower than Rust

The bar: with both optimised in full, loft in loft does not have to be quicker than the Rust loft,
and it must not be a lot slower.  Your own tools cannot say, since they are compiled file by file at
a light level.  `ship-compare.yml` builds the four tools with `--ship` on a PR that changes them,
and puts a table on the page of its run (`lil_elab` in 16 units, as the C compiler needs more than
GitHub's memory for one; its row says so).  Once a week it builds them file by file at `-O3` too, and
the table has a column for each way; while a pull request runs, it builds nothing.
To have one for a branch:

```bash
gh workflow run ship-compare.yml --ref <branch>     # -f only=files/lil_vm: that build alone, no table
gh run download <run id> -R loft-lang/loft -n ship-compare -D /tmp/ship   # ship.tsv, report.md
```

| In the table | Meaning |
|---|---|
| `work` | `run`: a program is compiled and interpreted; `c`: the C of a shipped build is written; `tests`: a file of tests is interpreted |
| `ratio` | loft in loft over Rust, all steps together: Rust's front end is one step, so there is no ratio per step |
| `was` | the ratio in the newest table of the PR's base branch, or of `main` |
| `peak MB` | the largest single process: the steps run one after another |
| a dash for the instructions | the machine does not count them; the ratio is then of the processor time, which moves some percent from run to run |
| `not finished` | a step failed; the line under **Wrong** has the step and its message, and the run is red |
| `another answer` | loft in loft answered otherwise, so its cost says nothing; its first error line stands under **Wrong**, and the run is red |
| `not compared` | a tool this program needs was not built; the reason is under the tables.  One that ran out of memory stands there with its largest process |

The first line counts the programs that were compared.  Where a row compares nothing the run
carries a warning titled `NOT COMPARED` too, with the tool that was not built.

The second table has the steps, so a high ratio is looked for there first.  A program that only
compiles (`c`) shows the compiler; one that runs long (`run`) shows `lil_vm`.

The run keeps the tools it timed for 14 days, function names included, so `perf` can name what is
slow in one.  To install the newest of them here:

```bash
python3 scripts/lil_tools_fetch.py --ship          # --list: only say what GitHub keeps
perf record target/ship-tools/lil_vm/lil_vm --pure closed prog.loft
python3 scripts/ship_compare.py --loft target/release/loft --tools target/ship-tools
```

Each line tells the commit a tool was built from and how many source files differ here.  They stand
apart in `target/ship-tools`, where no check looks: the checks go on with their own tools, compiled
file by file.

Here it needs room for whole builds, which take many minutes and gigabytes each:

```bash
python3 scripts/ship_compare.py --loft target/release/loft --only fibonacci
```

The programs are listed in `selfhost/compare/ship-programs.tsv`.

## How long does each of my files take to build

```bash
python3 scripts/unit_times.py github:lil_vm --top 5                          # the newest build
python3 scripts/unit_times.py github:lil_vm --against github:lil_vm:1 --top 5    # against the one before
```

Each line is one file: its front end and its C compile in milliseconds, the compile's peak memory
in KiB and the size of its C in bytes:

```
total_ms  front_ms  front_kib  cc_ms  cc_kib  unit_bytes  file
60054     -         -          60054  -       9685603     src/el_ex_loop.loft
```

`-` is a cost nobody measured: a build made before `LOFT_BUILD_TIMES` kept the peak and the front
end has it in those two columns, and so has a file whose front end took less than one sample of 5 ms.

`--against` prints what moved, and `all files` as its last line.  Two builds ran on two machines,
so a change of a tenth in every file is the machine; one file that moves alone is yours.
`--by unit_bytes` sorts by the size of the C, which does not depend on the machine.

A build compiles only the C that changed.  For the other files the compile is that of the last
build that made the same C, and the first line says for how many.  `front_kib` stays `-`: one front
end reads the whole program, and its memory is in the last line of `LOFT_BUILD_TIMES=1`.

## Which program fails, and in which step

```bash
python3 selfhost/bench/lil_check.py --changed origin/integration-ready    # every program you changed
                                                                          # (origin/integration until that branch exists)
python3 selfhost/bench/lil_check.py --timings prog.loft                   # each step of one program
```

`--changed`, a shard and a whole run leave out the programs of `SLOW_PROGRAMS` in `lil_check.py` and
print `NOT CHECKED` for each; a program given by name is checked.  Rust runs them in every PR
(`tests/selfhost.rs`).  The list only shrinks.  Each process a
check starts may take 8 GiB of address space (`LOFT_CHECK_MEMORY=<GiB>`, 0 for no bound).

A run of over a minute says every minute how many programs it has checked and which have been running
for a minute or more, and prints a program that is not right when it finds it.  `--budget SECONDS`
ends a run with the verdicts it has and prints `NOT REACHED` for the others, which is a failure.  Such a run
takes the ordinary programs first and the compiler's own tests (`selfhost/`) after them, and its end
counts the two apart.  Where the own tests begin changes each day, so what one day does not reach another
one does; the run prints the call that repeats its order (`--day N`).  A program over a minute is named with its time (`TIME`), the slowest first, and
under a `FAIL` stand the first lines each half, and the Rust loft, said about the failure.  The CI
jobs give it five minutes less than their own limit, past which GitHub stops a job without a result.
The table of `--timings-tsv` grows while the run goes on.

`--timings` prints the steps in the order they ran, with the exit code:

```
14.8s  tests/docs/07-vector.loft  (8 steps, slowest 5.3s)  interpreter: agree  compiler: pass
     3.6s  at     5.0s  rc    0  check    lil_elab --batch-tests
     2.8s  at     8.5s  rc    0  check    lil_middle --batch-close
     0.7s  at    12.6s  rc    0  check    loft --tests
     1.1s  at    13.3s  rc    0  check    lil_vm --batch-run
     1.3s  at    14.4s  rc    0  check    cgen
     5.3s  at    15.8s  rc    0  check    cc -O1 -std=c11 …
```

`loft --tests` is Rust's run, the answer the others are held against.  The first step with another
`rc` than 0 is the one that failed; `TIMEOUT` marks one that was stopped.  A program that was
checked before with the same inputs is answered from a cache and shows fewer steps:
`--no-verdict-cache` runs them all.  `--timings-tsv FILE` writes the same steps as a table, with the
processor time and the peak memory of each.  A pass keeps such tables, with what its jobs and builds
cost, in a pre-release of their own per month (`scripts/chain_times.py`).

## How do I hand over finished work

```bash
scripts/integration.py check                       # the steps your files call for; --all: the programs too
git push
scripts/integration.py offer --note "one line on what it is"
scripts/integration.py offers                      # each offer: waiting, checked or refused with why
```

`check` ends with `green on <commit>` or `red: <the steps>`.  `offer` takes only a commit that is
pushed, with its suite commit, and whose last `check` was green.  Commit first: a check of uncommitted
files is refused.  `check --all` runs here what the queue runs on GitHub: the changed programs through
`lil_check.py`, and besides them the changed suite rules and, after a change of the compiler, the walk census.

- **A worktree without a branch** offers with `offer --as NAME`; the commit is kept as `refs/keep/NAME`.
- **The suite commit of an offer** stands on a branch of loft-suite, such as `agents-work`: the queue
  fetches branches, so a commit that only a `refs/keep` ref holds is refused.
- **A cloud session** may push its own branch alone.  `offer` then makes the offer the tip of that branch,
  and `offers` lists it like any other.  A later commit on the branch takes the offer back: offer again.
- **Suite cells of a cloud session** lie under `suite-cells/`.  The queue names them and does not test
  them; somebody pushes them to loft-suite.

### What the queue does

`offer` starts it and nothing else does by hand.  It takes every waiting offer as one batch:

| Step | What | When it goes wrong |
|---|---|---|
| collect | merges the offers on `integration`, oldest first, and their suite commits | an offer that conflicts is left out, stays `waiting` and is told the files; one that adds a program to `SLOW_PROGRAMS` or to a list of known failures is `refused` |
| batch | builds loft and the tools that are not offered yet, then runs the changed programs and a fixed 1/40 of the corpus on both halves; beside them `tests/per_file_build.rs`, where the batch changes something it can read | what the time did not reach is named, and the batch stays `waiting` |
| alone | after a red: the programs and tests that failed, for each offer by itself and for `integration` | red alone: `refused`, with program and message; red on `integration` too: held against nobody |
| without them | the others together | green: `checked`; where each passed alone and they failed together, the newest waits |

- **Checked holds for that commit.**  A new offer of the same name is checked again.
- **It gives way** to every run of a pull request and of `integration`: it ends as `cancelled` and
  starts again after them.
- The answers are commits under `refs/offer-answers/<name>`; `offers --json` gives them to a script.
- The batch is chosen and judged by `scripts/offer_queue.py`, whose tests play a whole queue on
  stand-in repositories: `python3 scripts/offer_queue_test.py`.
