<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# CI budget — what runs when, where the time goes, what to split

> **Where the 20-minute rule is ENFORCED.** In the LOCAL gate, not in GitHub CI.
> `make ci` carries a hard cancel at `CI_BUDGET_SECS` (default 1200s), implemented in
> `scripts/ci_budget.sh`; a run that passes it is killed, `result.txt` gets
> `CI-RESULT: CANCELLED`, and the message says to CUT THE WORK rather than raise the number.
> The reason it is a cancel and not a report: a gate that grows is a gate that stops being run —
> measured 2026-09-12, a local `make ci` on macOS passed **45 minutes**, which is long enough
> that the honest response is to skip it, and a gate nobody runs protects nothing.
>
> GitHub CI's sharded legs previously carried `timeout-minutes: 20` and no longer do; they take
> the same 90 the unsharded legs take, which is a HANG guard rather than a budget. A hosted
> runner's wall time is not the diff's to control — a slow runner, a cold cache or a queue makes
> the same commit red or green — and the cancel threw away the leg's output, the one thing that
> would have said why it ran long.
>
> **A WARM local run of the whole suite fits in 20 minutes** (owner): nothing to rebuild, every
> test.  When one does not, that is the trigger to optimise the SUITE — make its slow tests
> fast, parallelise them, or move them to a nightly or PR leg — and the limit is never raised,
> nor worked around: a LOCAL run is one run — splitting it into several capped runs
> (`--partition` halves) to cover what one cannot is the cap circumvented, not met.  Sharding
> is for CI only.  Enforced twice:
> `global-timeout = "20m"` in `.config/nextest.toml`'s default profile (nextest itself cancels
> the run, however it was started), and `scripts/hard_cap.sh`, which `find_problems.sh` arms
> around a whole invocation, rebuild included.  Where a warm run stands, measured per binary:
> `cargo nextest run --status-level pass` and sum each binary's durations — the matrix suites
> that compile one native program per cell are the place to look first.  First check that the
> time is the tests' own: a test whose cells each take most of a second while the same cell by
> hand takes milliseconds is a SPAWN cost, and a crowded `target/debug/deps` is one
> (TEST_ENVIRONMENTS.md § macOS).  Two levers are measured and unbuilt, for when a warm run
> breaks the cap again: link the loft runtime as a shared library for test/semantics builds
> (each test binary carries ~9 MB of runtime code, re-linked per cell), and emit only the
> stdlib functions a program reaches (a one-line program emits ~500 functions, 3 722 lines).
>
> **The same rule holds for a NIGHTLY job that outgrows its limit: the limit stays, and the job
> does less repeated work** (owner's direction).  The valgrind sweep was cancelled at
> its 120 minutes on every run.  The cure was measured, not assumed: a per-file timing column
> showed the stdlib being re-parsed under memcheck in every one of 1 753 runs and a handful of
> store-ceiling guards running into the per-run limit.  Parsing once (a warm bundle) and planning
> the runs from a plain pre-pass took the work from 20 046 s to 11 913 s — TEST_ENVIRONMENTS.md § Recipe
> (valgrind).  Profiling the slow files also found four defects, a quadratic interpreter path
> among them, which a longer limit would have kept hidden.
>
> ⚠ Two gates on this box roughly double each other's wall time, so a sibling checkout running
> its own gate is the one case where `CI_BUDGET_SECS=... make ci` is the right answer for a
> single run. That is a fact about the box, not about the diff.
>
> **A macOS box is not the Linux gate's twin, and four facts bit.**  Its
> `/bin/sh` is bash 3.2: a single quote inside `"${x:+…}"` is read as an opening quote (the
> recipe died with *unexpected EOF while looking for matching `'`*), and `BASHPID` does not
> exist.  It ships no `flock` (`brew install flock`; the recipe runs UNSERIALISED without it,
> saying so).  It has no `/proc`, so `scripts/gate_lock.sh` can tell HELD from FREE but never
> name the holder — it answers `HELD_UNKNOWN` there and its self-test SKIPS, stated, because
> its cells are /proc verdicts.  And this box runs an endpoint-security agent (Kandji's ES
> system extension) at a steady 25–37 % of one core, which taxes every exec and file event —
> the spawn-heavy phases (a C compile per native test program, the scratch sweep) more than a hot loop —
> so a timing taken here beside a build is not a timing.
>
> ⚠ A mid-run kill can tear the debug rlib (`undefined symbol: anon.*.llvm.*` out of
> `libloft.rlib`); recover with `cargo clean -p loft`. The cancel message says so.

## `CI-RESULT` measured only the TEST phase — cause found and FIXED (2026-09-01)

**`CI_MAX_FAIL` — how many test failures a gate collects before it stops (default 5).**
`make ci CI_MAX_FAIL=1` is the old fail-fast behaviour and `CI_MAX_FAIL=all` runs the whole
suite whatever happens; the run's own header line in `result.txt` says which it used.

The default moved off 1 because of what a stop-at-one gate costs when a tree has SEVERAL
independent failures: each ~20-minute gate reports exactly one, and the count is learnable only
by fixing and re-running.

Not `all` by default either: a genuinely broken tree fails thousands of tests and then spends
its full wall clock saying what the first screenful already said. Five answers the question the
count is actually being asked — *is this red one defect or several?* — and a run that wants the
complete list asks for it.

The verdict is the whole `&&` chain: a red `fmt` or `clippy` fails the gate and skips no later phase.  Before 2026-09-01 a `;` split the chain and `CI-RESULT: ALL GATES PASSED` measured the test phase alone; the incident is in the history companion.  Read `CI-RESULT` in `result.txt`, not the exit status of whatever launched the gate.

**And a bare `cargo clippy` will not show you what `make ci` denies.** `make ci` passes
`-D warnings`, so lints that print as *warnings* in an ad-hoc `cargo clippy --release
--all-targets` are *errors* there. An eight-argument function sat as a visible warning through
several ad-hoc lint checks and a dozen full-gate runs before anything reported it as a failure.
Run `cargo clippy --release --all-targets -- -D warnings` when you want the answer `make ci`
will give.

## Do not rebuild under a running suite — and the open gate-efficiency work (@PLN159)

**The same hazard, one step smaller: do not REBUILD while a background suite runs.**  The gate
lock stops a second `make ci`; nothing stops a `cargo build` in the same checkout, and the running
suite links what it finds rather than what it started with.  Measured 2026-09-16 on
`157-native-4x`: rebuilding the release binary and the cdylibs under a `find_problems.sh --bg` run
produced **eleven** failures — three `par_nested`, five `n3_parity`, `ownership_drop_gate`, a
`poison_claim` TIMEOUT at 300 s — none of which reproduced on a clean run of the same commit, and
all of which read as ownership regressions rather than as what they were.  One real failure hid
among them.  So: do every build, `cargo fmt` and `clippy` leg BEFORE arming the suite, and while
it runs touch only files nothing is compiling — docs, plans, an issue.  This is the sibling of
PERFORMANCE.md's *never run perf or a bench beside the gate*, and of the same @PLN159 cause: a test
binary and the artefact it links have to come from one source state.

### Open work (from @PLN159, closed 2026-09-08)

| item | what | trigger / size |
|---|---|---|
| **E — read the PR** | On the first real PR run after the split: the four shards' walls (`gh run view --json jobs`), the `Finished test profile` line inside `Test` (expected seconds, was 4m05s), and the run AFTER it restoring warm (`Build` shows deps Fresh, the corpus and build caches restored).  Record here; the projection was heavy 29.3 → ~18 min | the next PR; XS |
| **F′ — a cache for the wasm builds** | `--html` / `--native-wasm` write `<dir>/.loft/<stem>.wasm` with no key and recompile every run (`html_embed` 60 s per test isolated).  A `<stem>-<hash>` entry keyed like the native cache (generated C ⊕ the clang/WASI toolchain's version ⊕ `wasm-opt --version` ⊕ flags); seam: a lookup before `c_driver::build_wasm` compiles the emitted C, a publish after it writes the module.  Pays only on a run whose generated C did not move — a docs- or tests-only re-gate — never on a fix iteration; a `--native` probe needs no cache | when docs-only re-gates are measured to matter; S |
| **G — the gate lock's default** | `make ci` queues behind another checkout's gate (`/tmp/loft-gate.lock`); `LOFT_GATE_PARALLEL=1` restores the throttle.  Queue finishes the first gate at 1× and the second at the same 2× the throttle gave both, and removes the OOM and load-flake reruns; an agent waiting on the lock is idle | the owner's call; XS to flip |
| **Pin the artefact a long gate measures** | A sweep that consumes `target/release/loft` records its hash at start and fails loudly when it moves (or copies the binary aside); the gate lock is `make ci`-only and does not stop a `cargo build` beside a sweep | when the next sweep is contaminated; S |
| **The crate split** | The 22 s a one-function edit costs is the 325 k-line crate's frontend; a workspace (parser · typing · store · runtime · codegen · cache/registry) gives cargo's crate-level "unchanged, not rebuilt" — the true analogue of a Makefile's per-file rule | H; a plan of its own |

## A LOCAL `make ci` is ~10 min, and it is two tests (2026-08-21)

This document is about the CI runner. A developer's complaint is different — *a local
`make ci` costs ten minutes and blocks iteration* — and it has a different answer, so it is
recorded separately rather than folded in.

**A red gate is not re-run to verify its fix (owner).** Once a gate has named the
tests it failed, what is left to check is those tests: rerun them alone
(`cargo test --release --test <binary> <name>`, or `find_problems.sh --changed`) and push.  A
test whose own retry passed in the gate (`TRY 2 PASS`) is rerun alone too, never by
restarting the gate.

**Measured on 24 cores.** Full run: **572 s**, of which `cargo nextest` is ~478–572 s and the
three builds ~130 s. So the test step is the whole question.

**The thread count is capped by MEMORY as well as cores.** `make ci` sizes its
build and test parallelism as `nproc / live-gates`, floored at 2 — and now also capped at
`MemAvailable / 0.7 GiB` (`CI_MEM_JOBS` in the Makefile): a thread's peak is roughly 0.7 GiB
(the C compiler for native fixtures, the release build's codegen units), so sizing by cores alone
over-commits a small-memory box into swap — measured on a 14 GiB laptop, 20 threads drove
swap use from 7.6 to 10.3 GiB mid-gate while a browser and rust-analyzer held their usual
residency. `MemAvailable` is read once at gate start and already discounts that residency;
the gate's banner says when the cap bit (`memory-capped`). GH runners are RAM-rich per core,
so CI itself never throttles.

**When a gate DIES, ask who signalled it before asking why.** Two `make ci` runs ended on
2026-09-04 with `make: *** [Makefile: ci] Terminated` — SIGTERM, so not the kernel OOM
killer or `systemd-oomd`, which send SIGKILL and print `Killed` — with no OOM record in the
journal and every checkout's tooling killing only by recorded pid. Both had been started as an
agent tool's background task, which makes the gate a child of that tool's process tree and
lets anything that stops the tree stop the gate. `scripts/ci-run.sh start` is the launcher for
a reason: it detaches the gate (`setsid nohup`), records the signal a wrapper receives, and,
with `strace` on the PATH, runs `make` under a signals-only trace so the sender's pid, uid and
`si_code` land in `target/gate-signals.log`, beside a process-table snapshot taken the moment
`make` dies (`target/gate-killer-snapshot.txt`). `scripts/ci-run.sh status` then answers
KILLED with the sender named, instead of a verdict-less `result.txt`.  Two more instances
2026-09-07 (one 5 s in, one 7 min in, both launched as agent-tool background tasks; kernel
journal, `systemd-oomd` and `systemd-tmpfiles` all clean) — the pattern is the harness's
process tree, not the box, and `ci-run.sh start` is the launcher that survives it.

**A SECOND gate on the box turns native tests RED, not slow.** With
`LOFT_GATE_PARALLEL=1`, or with a sibling checkout's gate live while yours starts, the two
storms of native compiles meet and the LINKER is what gives: a native cell fails with `native compile:
error: linking with `cc` failed: exit status: 1`, the harness reports it as a failed test, and
the verdict names a subject nothing is wrong with. Measured over four runs of one tree on one
night: `keyed_fast_paths::the_general_paths_give_the_same_answers_on_native` failed in the two
gates that overlapped another gate (all 14 cells, every one a link failure — one of those
windows also killed the sibling's own gate with `3227/5263 tests were not run due to signal`),
and PASSED in the two that did not, while passing standalone at load 37 in between. So a lone
native red in a loaded gate is a claim to re-run before it is a defect to chase; the
discriminator is a gate on a quiet box, and it costs one run. The load average at the START of
your gate is what predicts it — `uptime` before `ci-run.sh start`.

**The tree is frozen while its gate runs.** `make ci` builds and reads the working tree, so an
edit under `src/` while it runs goes into whatever it builds next, and even an edit undone
again fails it: `rewrite_census` refuses a `target/release/loft` older than any source it was
built from, and that is a test of mtimes, not of content.  Draft in the scratchpad (a copy of
a kept C unit, a copy of a script) and apply after the verdict.

**A gate that reports `QUEUED behind another gate` may be queued behind NOTHING.**
`make ci` serialises with `exec 9>/tmp/loft-gate.lock` followed by `flock 9`, and fd 9 is
INHERITED by every process the gate spawns — including the long-lived `loft` server children some
tests start (`tests/engine_host_kernel.rs`'s `run_s3_scenario` spawns one per scenario). When such
a child outlives its gate — its `Guard` drop never runs, which is exactly what the paragraph above
describes happening to harness-child gates — it is reparented to init and keeps holding the lock.
Every later gate on the box then blocks in `flock 9` indefinitely and reports only *"QUEUED behind
another gate on this box"*, naming a gate that no longer exists. Measured: an orphan from an
08:48 run held the lock while both checkouts' gates sat queued for 48 and 20 minutes with a
one-minute load average of **0.05** — nothing was compiling, in either tree.

The tell is that the holder is not a gate: `fuser -v /tmp/loft-gate.lock` names a `loft`
process, and `ls -l /proc/<pid>/fd/9` points at the lock file. Clear it by killing that pid
specifically — never by pattern, which reaches the sibling checkout's live gate. **The load
average is the cheap discriminator** — a real queue has a busy box behind it.

**And the reporting was the other half — the 90 minutes went to a MESSAGE, not to the lock.**
Closing the descriptor stops this cause; it does nothing for the next one, because the waiter
could not tell a real queue from a stuck lock and said the reassuring thing either way. Three
defects stacked in six lines: `flock 9` waited unbounded, the *"QUEUED behind another gate"*
line asserted a fact nothing verified, and it printed ONCE and then went silent — so a static
line read as normal while both boxes idled. Meanwhile every reader of `.ci-running` already
gated on `kill -0` (seven sites: `ci-run.sh`, `box-claim.sh`, `Makefile` ×3). The LOCK was the
one place that never asked, and it is the one that hung.

So the question has ONE home, `scripts/gate_lock.sh` — `state` · `why` · `doctor` · `selftest`
— consulted by the Makefile's waiter, by `ci-run.sh status`, and by `ci-run.sh doctor` alike,
because a second decoder of it is what produced the defect. It answers `FREE`,
`HELD_LIVE <pid> <cwd>` or `HELD_ORPHAN <pid> <cwd>`:

* the waiter re-reports every 60 s (`flock -w 60` in a loop) with the holder and the load. It
  deliberately does NOT time out and fail — a slow box must not become a failed gate; what it
  may not do is be silent.
* `ci-run.sh status` splits the two answers that need OPPOSITE responses. **QUEUED** (a live
  gate in another checkout holds it) keeps `wait` waiting, and now says so truthfully instead
  of reporting `RUNNING` while nothing compiles. **BLOCKED** (nothing running accounts for the
  lock) exits 3, so `wait` stops instead of hanging as before.
* `ci-run.sh doctor` is the front door for *"why is my gate not running"*: fd holders with
  their ppid and cwd, orphans flagged, the load, each checkout's claim, and a verdict.
  Enumerating that by hand is what this cost twice in one session.

⚠ **The holder record never decides.** `gate_lock.sh claim` writes `<pid> <cwd>` after
acquiring, but the state is derived from the KERNEL — a holder is accounted for when its
`ppid != 1` (an orphan is reparented to init) or a live `.ci-running` names it. The record only
supplies a human label. That distinction was measured the hard way while building this: the
first version read a MISSING record as "orphan", and loft2's gate — mid-`cargo-nextest`, no
record because it ran the older Makefile — was confidently reported as an orphan whose pid
should be killed. A verdict that tells an operator to kill a live gate is worse than the
silence it replaces, so the live-holder-without-a-record case is a permanent cell in the
selftest (`make ci` runs it beside the other script self-tests; cells 3 and 4 are the two
observations that look identical and need opposite verdicts).

⚠ **`make -n ci` RUNS the gate — it is not a dry run.** The whole `ci` recipe is ONE
backslash-continued line, and it contains `$(MAKE)`; make executes a recipe line mentioning
`$(MAKE)` even under `-n`, so the entire chain runs. Measured 2026-09-10: `make -n ci` as a
"does the recipe parse" check took the box lock, wrote the holder record and started
compiling — while an unrelated gate's `result.txt` was still the current one, so the run
appended into a file whose header names a DIFFERENT run, which is this document's own
stale-verdict hazard arriving by a new route. To check the recipe's shape, read it, or run
`make --dry-run` on a target that does not recurse.

**The verdict line names the failing TEST and how many, not the first `error[` in the file.**
`ci-run.sh` used to take `grep -m1 "^error|FAIL \["`, and a cargo error always comes BEFORE the
test run, so a gate whose only failure was `doc_hygiene::quality_optional_table_matches_the_audit`
reported `error[E0425] … generate_register_from_loft_with_bridges` — a registry package the
branch had never touched, 1500 lines above the real failure (loft#1448).  Both agents on this box
triaged that line and went looking at the cdylib.  **Read the failing test, not the captured
detail**, and the verdict now says it: `FAILED 1 test(s) — loft::doc_hygiene::quality_optional…`.

The COUNT is the other half, because it splits two reds that need opposite responses.  **FAILED
with 0 test failures is the toolchain, the box or the target dir** — a stale `libloft.rlib`, a
corrupt `target/debug/incremental`, a full disk — **and FAILED with a count is the code.**  That
distinction was re-derived from error text three times in one evening before it went into the
line.

**Kill a background sweep by its PARENT, and the parent is not named after the work.**
`scripts/valgrind-sweep.sh` runs its memchecks under `xargs -P N`, so killing every
`valgrind.bin` just lets the `xargs` start the next batch, and a `pkill -f valgrind` never
matches the process that owns the queue.  Worse, if the launching shell is gone the `xargs` is
reparented to init, so it survives being aimed at through its own session.  Find it with
`ps -eo pid,ppid,pgid,cmd | grep "[v]algrind"` and kill the PPID the children share.  The
general shape: a name-based kill can only find processes whose name you already know, and a
work queue's parent shares no name with its work.

**A background gate whose SUBJECT keeps moving measures nothing, and nothing in the foreground
says so.**  A valgrind sweep left running against `target/release/loft` while that binary was
rebuilt five times for an unrelated fix produced 250 rows of results about no particular build.
The rule — do not rebuild while a gate runs — is easy to hold for a foreground command and easy
to forget for one that is already detached, which is exactly when it costs the most.  Pin a long
sweep to its own worktree (`git worktree add --detach <dir> HEAD`, build there, run there) so the
main checkout stays free to iterate.

**A gate makes its own room.**  A full disk fails the NATIVE corpus with `FAIL
unknown-mode` after `low space` lines and the linker with `cannot find lib<dep>.rlib`, both of
which read as code faults; every gate therefore runs `scripts/disk_headroom.sh` first, which
reclaims loft's own scratch, the incremental caches and — with no gate alive — this checkout's
gate scratch until 20 GB is free, and refuses below 2 GB (RUN_BOUNDS.md § Scratch hygiene).  By
hand: `make disk-headroom`.

**Run a 19-second triple FIRST when the change touches parser diagnostics, guards or docs.**
`make ci` stops at its first failure, so each cycle surfaces exactly ONE new problem and costs
the full ten minutes to do it. Measured over one afternoon's work on the nullable-collection
cluster: five consecutive cycles, each ending on a different thing — a stale audit row in
QUALITY.md, a flaky browser test, a cdylib rebuild that blew a 60 s per-test budget, a real
corpus breakage, and a stale `doc/examples.js`. Three of those five are caught by

```bash
cargo nextest run --release -E 'binary(doc_hygiene) + binary(wrap) + binary(issues)'
```

which takes **19 s**. It does not replace `make ci` — the corpus breakage and the cdylib budget
are only reachable from the full run, and `Stores::find`'s unit test was found by nothing else
— but it converts three of the five ten-minute cycles into one twenty-second one.

Two specific traps behind that list, both worth knowing before they cost a cycle:

* **`doc/examples.js` is a tracked SHADOW of `examples/*.loft`.** Editing an example without
  re-running `loft --interpret scripts/build-playground-examples.loft` leaves the playground
  serving the old text, and `doc_hygiene::doc_examples_js_is_up_to_date` fails. Regenerate in
  the same commit.
* **Never run cargo beside a live `make ci`.** They share a target directory, and the collision
  surfaces as a mold link error — `undefined symbol: anon.<hash>.llvm.<hash>` against a stale
  `libloft.rlib` — which reads exactly like a real link failure and is not. A clean tree with
  nothing else building is the only valid run, and
  the wrapper's own exit code is not the verdict — it has been observed as 0 on a run whose
  `result.txt` said FAILED, so read `CI-RESULT` in `result.txt` rather than `$?` of whatever
  invoked it (a pipe into `tail`, for instance, reports `tail`'s status). `CI-RESULT` itself
  is trustworthy again — see § `CI-RESULT` measured only the TEST phase.

⚠⚠ **The "slowest tests" list is a trap, and reading it is how this went wrong the first
time.** JUnit `time` is WALL clock, so on a saturated machine it counts *waiting*:

| test | in the full run | alone |
|---|---|---|
| `deliver_reconstructs_nested_value_in_js` | **89.4 s** | **0.9 s** |

Summing those wall times gave "4696 s of CPU" and a confident, wrong conclusion that
`deliver_wasm` was the biggest cost. It is ~1 s a test. **Anything derived from JUnit `time`
under load measures contention, not work** — isolate before believing it.

**So the local ten minutes is NOT two tests, and there is no single hot test at all.** Isolating
the slowest entries from a contended run on an idle box:

| test | in the contended run | alone | inflation |
|---|---:|---:|---:|
| `pln10_n2_cdylib_text_wrapper_returns_owned_string` | 280 s | **14.0 s** | 20× |
| `dhtml_vector_arg_gl_host_import_is_emitted` | 234 s | **19.1 s** | 12× |
| `a_declared_font_reaches_the_emitted_page` | 230 s | **0.9 s** | **255×** |

The cost is STRUCTURAL: ~4 474 tests of which a large share shell out to the C compiler or link a
cdylib, saturating the cores, so wall clock is set by how much else is running rather than by any
one test. The two levers that follow are behavioural, not code:

1. **Do not run two gates at once.** A second checkout's `make ci` took this one from ~10 min to
   **19 min** (load 42 on 24 cores) and, the same morning, triggered the `systemd-oomd` kill that
   ended a session. Check `pgrep -af "make ci"` and its cwd first.
2. **Do not use `make ci` as the iteration loop — nor as the answer to its own red.**
   `./scripts/find_problems.sh --subject <name>` is seconds; the full gate runs once per change
   whose reach you cannot bound, and a red one is followed by `scripts/ci-run.sh recheck`, not a
   restart (§ After a red gate).  Measured cost of getting this wrong: six full gates in one day
   on a three-line change, and four in one afternoon on fixes to constants.

⚠ The general lesson is the one this document already teaches about JUnit `time` and did not
apply to itself: **a recorded measurement is a claim with a date on it.** Re-measure before
acting on one, especially when it is the number that decides what to optimise.

### A cloud session: the disk is the limit, not the CPU (2026-09-28)

A Claude Code on the web session runs on a fresh container with four cores, 15 GB of memory
and a FIXED writable allowance, and every gate that died there died of the disk.  Measured
in one session: the machine idle (load 0.02), a release build of `loft` in 2–3 minutes —
and three runs killed mid-link, each leaving a log that ended without a verdict because the
`echo exit` that would have written one failed too.  The symptoms to recognise, all of them
disk: `ld terminated with signal 7 [Bus error]`, `No space left on device`, loft's own *low
space in /var/tmp/loft-test-scratch* warning, a `--native` cell failing with a code-shaped
message (CLAUDE.md § `make sweep-scratch`).  What filled it:

| consumer | measured |
|---|---|
| `target/debug/deps` — every test binary of every dependency hash, 382 of them | 16 GB (`issues`: 225 MB, 96 MB of it debug sections) |
| `target/debug/incremental` — rebuilt by every `cargo check`/`clippy` pass | 5 GB per pass |
| `make falsify`'s control build, one full release target per ref | ~2 GB each, kept under `~/.cache/loft-falsify` |
| `/tmp/loft_native_*`, the test scratch, `.loft/` caches beside probe files | hundreds of MB |

Three things make it reliable, and the first two need nothing from the person:

1. **The session-start hook** (`.claude/hooks/session-start.sh`, web sessions only): sets
   `CARGO_INCREMENTAL=0` (each target is built once per session, so the cache is pure
   cost), removes the previous session's incremental cache and falsify control builds,
   runs `make sweep-scratch`, and prints the headroom.
2. **`find_problems.sh` refuses a run that would not fit.**  A curated or full run needs
   about 20 GB free (`LOFT_GATE_MIN_FREE_GB`, `0` switches it off); short of that it exits 2
   before building anything and names what fits: a `--subject` run, the space to reclaim,
   or the GitHub gate.  Note the trap that reaches this guard: `--changed` widens to the
   whole curated set whenever the diff touches `src/main.rs` or `src/lib.rs`, which every
   test binary depends on — a two-line edit there is a 16 GB run.
3. **The full gate runs on GitHub, not here.**  The section below has the dispatch; a
   session without `gh` uses the GitHub MCP tool (`actions_run_trigger`, `run_workflow`
   on `ci.yml` with `os=ubuntu-latest`, then `actions_get` on the run).  Locally, keep to
   `--subject <name>` and single `cargo test --test <name>` runs, and read `df -h /`
   before each — the allowance never grows back except by deleting.

**One build configuration per checkout.**  `CARGO_INCREMENTAL` is part of cargo's profile
hash, so a test binary built with it on and the same one built with it off are two files.
`find_problems.sh` and `make` build with it off (`scripts/sccache_env.sh`); a bare `cargo
test`, or a nextest command lifted out of `find_problems.sh` and run by hand, builds with it
on, and the first such run in a checkout writes a second copy of every test binary it selects
— about 65 GB for the whole set, beside the incremental cache it adds.  So a test run that
builds in `target/debug` either goes through `find_problems.sh` or sources
`scripts/sccache_env.sh` first; `cargo build --bin loft` alone may stay incremental, the edit
loop it is for being one binary.  The same holds for a feature flag: a one-off variant build
(`--no-default-features`, `--all-features`, debug assertions) gets its own `--target-dir`,
deleted after.  A test's scratch belongs under `/var/tmp/loft-test-scratch-<tag>` (what
`find_problems.sh` sets `TMPDIR` to), which the janitor sweeps — never in `target/`.  The
janitor's per-checkout cap (`TARGET_KEEP_GB`, `scripts/disk_janitor.sh`) catches a second set
only above it.

### When the local gate is unreliable, run the same gate on GitHub (2026-09-08)

A local `make ci` is one process tree on a shared laptop.  On 2026-09-08 the waiter for
one was killed for memory while the gate ran on at 10 of 14 GiB used, and a gate under that
pressure can die the same way (SIGKILL, no verdict) — a run that ends without a verdict is
not a gate, however far it got.  The owner's rule: **do not fight the box; the identical
gate runs on GitHub against the pushed commit.**  `ci.yml` carries a `workflow_dispatch`
trigger, so a branch needs no PR to be gated:

```bash
git push origin <branch>                    # a dispatch runs the commit GitHub holds
gh workflow run ci.yml --ref <branch> -f os=ubuntu-latest
gh run list --workflow ci.yml --branch <branch> --limit 1      # its run id
gh run watch <run-id> --exit-status         # or poll: gh run view <run-id>
```

Dispatch ONCE.  `gh workflow run` returns before the run is listed, and `ci.yml`'s concurrency
group cancels a branch's running dispatch for a newer one, so a second dispatch "because nothing
showed" cancels the first, and cancelling that "duplicate" leaves the commit with no run at all.
Wait for the listing instead (`until gh run list … --json status --jq '.[0].status' | grep -qv
completed; do sleep 5; done`).

`os=ubuntu-latest` is the local gate's twin: the PR matrix is Linux-only (macOS and
Windows are placeholders there), and so is `make ci`.  One dispatch per push: the
workflow's concurrency group cancels an in-progress run on the same ref (every ref but
`main`), so a second dispatch after a follow-up commit CANCELS the first — which is the
right outcome (the newer commit supersedes), but a cancelled run is no verdict for the
older one.  A dispatch takes the push-to-main
path rather than the PR path, without the differential oracle unless `os=all` — strictly more than `make ci`, in ~20 min.  `os=all` adds macOS and
the ~30-min Windows leg; reach for it when the change touches a platform seam.  `make
release-gate` is the heavier sibling (every nightly against one commit, 60–90 min) and is
release evidence, not a branch gate.

**A fix is verified by probing the tests that were red, nothing more.**  Take the failing names
from the red job's log and probe those on the platform that failed; the PR's own run is the full
verdict, so dispatching `ci.yml`, `miri.yml` or `revalidate-libs.yml` beside it only fills the
shared job slots (about twenty at once) and leaves the PR's own jobs queued behind it.  A whole
workflow is dispatched only for a gate that has no per-test probe.  Which probe answers which
red step: [DEVELOPMENT.md § Probing a red step during PR validation](DEVELOPMENT.md#probing-a-red-step-during-pr-validation).

**A question about a few tests on one platform is a focused probe, not a gate.**  Each runs
a nextest filterset (or a bash snippet) on one runner, has no concurrency group — so it can
run beside a `ci.yml` dispatch without cancelling it — and never saves a cache:

```bash
gh workflow run linux-probe.yml --ref <branch> -f filter='binary(native) or binary(n2_cdylib)'
gh workflow run linux-probe.yml --ref <branch> -f run='readelf -d target/release/loft'
gh workflow run win-cdylib.yml  --ref <branch> -f filter='binary(native)'   # both link modes
gh workflow run windows-probe.yml --ref <branch> -f tests='--test native'  # cargo test args
gh workflow run macos-probe.yml --ref <branch> -f filter='…'               # the native corpus
```

`win-cdylib` stops at its first failing test, so one environmental failure hides every
answer after it: leave out what that runner cannot host — `test(/native_scripts_/)` (the
corpus fills its temp disk) and a test that runs `target/release/loft` by path, which this
job never builds (`package_layout`).  `linux-probe` restores the Linux leg's cache read-only — a cache only a push to `main` saves,
so it starts cold whenever that one has been evicted — and runs the tests the way `ci.yml`'s
Test job does (dev profile, the `ci` nextest profile, the release binary built first), so its
answer is that leg's answer for the tests it selects.  GitHub dispatches a workflow by name
only once the file is on `main`; before that, a push of the commit to the probe's own branch
(`linux-probe`, `windows-probe`) runs its standing probes — for `linux-probe`, every test
binary that runs a native-package program.

**The inner loop can die the same way, and earlier than the tests (2026-09-21).**  A
`find_problems.sh --subject store` run that had passed two hours before was killed for
memory while still COMPILING — a subject links tens of test binaries in parallel, and the
link step is where the memory goes.  Two things had changed, neither in the repo: a
session's scratch directory under a RAM-backed `/tmp` had grown to gigabytes of finished
clones, and an editor's language server was holding more.  So before a heavy local run on
a box where `/tmp` is a tmpfs, read `free -h` AND `df -h /tmp` (a full `/` is the other
half — `make sweep-scratch`), delete scratch whose durable copy exists, and bound the run:
`CARGO_BUILD_JOBS=4 NEXTEST_TEST_THREADS=4 ./scripts/find_problems.sh --subject <name>`
finishes later and finishes.  A killed run is no verdict, exactly as above.

What a GitHub run cannot do: measure a ratio (`make speed` and `bench/stats.py` are reports
and stay local, because a shared runner's timing is noise and a flaking timing gate is one
people learn to ignore) or read this box's scratch.  What it does that a local
run cannot: run cold, on a machine nobody else is using, and leave a verdict that
`release-checklist` can read by sha.  Local tooling (`scripts/ci-run.sh`,
`find_problems.sh --subject`) stays the inner loop; the dispatch replaces only the final
`make ci`.

## What a build and each check costs here — the ladder

`src/` is ONE crate (`loft`, ~486k lines).  An edit to any file in it recompiles the whole
crate, rustc's front end runs a crate serially, and the release profile is not incremental —
so what a change costs is decided by WHICH build answers the question, not by the size of the
edit.  Measured on the 24-core box; the dated runs are in the history companion
§ The build-cost ladder, and a number that decides what to do is re-measured first.

| the question | the cheapest answer | after a one-file edit |
|---|---|---|
| does it compile, what does the type checker say | `cargo check --bin loft` | ~1 min on a quiet box (its artefacts are separate from a build's: the first check in a session warms them, ~1 min more) |
| what does the fixed binary DO — `--interpret`, `--native`, `introspect`, `--native-emit` | `cargo build --bin loft` (dev): `target/debug/loft` runs `--native` against the `deps/` rlib this build wrote | 3–6 min alone; 24 min beside a sibling's dependency build |
| a release binary | `cargo build --release --bin loft` | 20–40 min — needed by the tests that spawn `target/release/loft` |
| the tests my diff touches | `find_problems.sh --changed` | seconds; a `src/` edit selects the curated set (~70 s warm) on top of the dev test-binary build and the release rlib.  The curated set builds no wasm rlib: its `--html` / `--native-wasm` tests go through the C, and the Rust-writer ones live in `mod rust_writer` (nightly).  `--subject <name>` / `--changed` build the wasm rlibs only when a selected binary drives a page |
| one area | `find_problems.sh --subject <name>` | seconds to a minute |
| the whole gate | `scripts/ci-run.sh start`, or `gh workflow run ci.yml` | ~20 min; two live gates double it |
| the receipt of a new guard | `make falsify` | the control is installed main (no build); this tree is the checkout's own dev build — ~20 s when `target/debug` is current, a crate recompile when it is not (a commit moves HEAD, which the build bakes in).  Beside a running gate it uses a separate target dir: ~9 min warm-deps, half an hour on a loaded box.  Never while an edit is pending |
| release and lifetime of every shape | `cargo test --release --test ownership_drop_gate` | an hour class: dozens of native compiles on every core — nothing runs beside it |
| which corpus files a lowering change moves | the census (CODEGEN_METHOD.md § the corpus census) | the emission diff: minutes; running every moved file natively: hours when the rule fires broadly — bound the native run by what the diff names |

**The rules the ladder gives.**

- Iterate on the dev binary.  One release build per fix, at the end, for the rlib — never one
  per hypothesis: a day in which fourteen release builds answered questions the dev binary or
  `cargo check` could have answered is the history companion's measurement.
- Name the cause from an artefact (`loft introspect`, `--native-emit`) BEFORE a build; a fix
  built on a hypothesis the artefact never showed is a build that may change nothing.
- One heavy job at a time — a build, a gate, a falsify run, the drop gate, a native census, a
  `cargo test` of many binaries.  Beside one another they slow every one of them and the one
  waited on most of all: a load of 75 here was one session's own drop gate, reported as
  sibling load.  Read the next unit's code while a build runs; wait on a pid or an output
  file, never a sleep loop.
- Every gate the change can move runs BEFORE the push; a gate first run on GitHub after it
  costs the gate, a fix build, and a red tip a sibling may already have joined.
- Land one fix per push.  A defect found while verifying is fixed in its own next push, not
  folded into this one; it is filed only when it blocks you or needs a design and could have
  reached users (CLAUDE.md § Bug-filing policy).

## What a compiler change needs before its commit — and what runs beside the work

**The rule.** A change in this loop (a rewrite clause, an op, a runtime path) is verified by
the checks that FIND defects, in the foreground, in minutes: the guard's matrix on BOTH
backends under the falsifiers, the emission pins, the two clippy variants, and ONE targeted
A/B on the row the change is for (the consumer's driver binary, seconds).  Then commit, push,
and start the broad gate on GitHub against that sha (`gh workflow run ci.yml --ref <branch>
-f os=ubuntu-latest`).  Everything wider is a BACKSTOP and runs in the background while the
next unit is built: the curated local suite (`find_problems.sh --bg`), and `make perf-check`
over the lanes the census flagged — once per arc, not per commit.

**What it must never be:** a foreground wait.  Nothing here needs a quiet box: the perf
threshold is 15 %, the noisy rows are flagged, and a move is one that repeats.  Holding the
box idle for a measurement, and then for the suite, is how a verified unit sat for two hours
(the history companion has the measurement).

**The traps that turned one perf-check into three:**

* a lane crashes — that is a DEFECT in the change, found by the run doing its job; fix it,
  and rerun only that lane (`ARGS="--package DIR=NAME"`), never the set;
* `no baseline to compare with` — this host has no committed results row; the A/B is then
  `perf_check.py --baseline <saved on-run.tsv>` with the switches OFF, on the flagged lanes
  named explicitly (`--package …`, `--only …`), because with the switches off the census
  names a different, smaller set and measures the wrong thing.


## Agents beside the work: at most two that debug or fix

**The rule.** A session runs at most TWO extra agents that debug or fix at the same time.  Each
one builds its own tree and runs its own checks (`find_problems --changed`, subjects, falsify
controls) — a full loft retest per agent — and every checkout on this box shares the CPU and
the disk.  Past two, the agents' checks stop finishing inside their caps and each worktree's
`target/` (tens of GB) pushes the disk toward its floor.  At two, do the next task in the main
session or wait for one to finish; remove a finished agent's worktree once its commits are
joined (`git worktree unlock` + `git worktree remove`), which is where the disk goes.

## After a red gate: recheck, do not restart

**The rule.** One full gate per change whose reach you cannot bound.  When it goes red, fix what
it NAMED and run `scripts/ci-run.sh recheck`; do not start another gate.  A recheck builds on the
last gate in this tree (`.ci-gate-head`, written by `start`) and runs, each timed:

* the pre-flight — `cargo fmt --check`, QUALITY.md's audit rows against
  `ir_walker_audit.py`, the `τ?` shape-test ratchet (`make optional-ratchet`),
  `check_doc_drift.sh` (`scripts/gate_preflight.sh`, under a minute);
* both clippy variants the gate runs, when Rust changed since the gate;
* EXACTLY the tests the gate failed (`.ci-failed`, nextest `binary_id(=…) & test(=…)`);
* `find_problems.sh --changed <gate sha>` — the subjects the change since the gate touches.

A green recheck writes `.ci-recheck`, and `ci-run.sh status` shows it beside the gate verdict
for as long as it describes HEAD.  The push then names both: *full gate on `<sha>`, and a
recheck of the change since.*

**When a new full gate IS owed** — the fix's reach is not known, so `--changed` cannot map it:
a new refusal or warning, a type-inference or coercion change, a new op or builtin, a change to
shared lifetime/codegen machinery.  `--changed` maps a PATH to a subject, and a change to what the
compiler ACCEPTS can break a cell in a subject it never names (a new refusal broke three tests
in `codegen` from a `.loft` under `doc/claude/plans/`, 2026-09-24).  A fix to a constant, a
fixture, a derived row, formatting or a lint attribute is not that.

**The same holds for a set of subject runs, a corpus suite, or any run larger than the failure it
reports.**  When `find_problems.sh` subjects (or `cargo test` over several binaries) come back
with one or a few failures, the answer is EXACTLY those tests — `cargo test --release --test
<binary> <name>`, or the one subject that holds them — plus `--changed` for what the fix itself
touches.  Never re-launch the whole set because a failure was fixed, and never stop a run that is
still answering to start the same set again on a newer build: every subject the earlier run
passed is still answered unless the fix's reach is unknown in the sense of the paragraph above,
and then it is ONE new run, not a restart per fix.  Re-running everything is the easy reflex
because it needs no thought about what moved; deciding what moved is the work, and a rerun of
forty-five minutes for one test is the cost of skipping it.

**A run VALIDATES; it is never run for a green notice** (owner).  A gate — local, or a
`gh workflow run ci.yml` dispatch — is started only when it answers a question no cheaper check
answers: does a change of unknown reach break something, or does a fix whose check cannot run
here hold.  Once every failure a run named is fixed and that fix has passed its own check (the
failed test, the script that reported it, the row measured on the runner), the branch is done:
do not start another run to turn the red verdict green.  The green verdict belongs to the PR,
whose own `ci.yml` runs on the exact sha that merges.  An agent branch does not merge as it is —
it lands as part of a join of the active branches — so its own verdict, its tallies and its
pinned rows are superseded the moment the join is made, and a run spent confirming them confirms
nothing that reaches `main`.

### Sizing the checks for a performance change

Size the local checks to how far the change reaches and how quietly it could fail.
A performance rewrite that computes the same thing through the same functions, and fails
LOUDLY when its one risk goes wrong, needs four things.  First, its guard: hand-computed cells
aimed at that risk, falsified once by planting the defect.  Second, the switch back to the old
form, which (R-Switch) requires anyway.  Third, `find_problems.sh --changed`.  Fourth, one
timing.  Then push; the PR's `ci.yml` runs the full gate on the exact commit, and it is the
one gate the change owes for a new op.

A local full suite, a corpus A/B, a second planted defect or a round-trip check is warranted
only when the change reaches every run, or the paths the instruments depend on, or when its
failure would be SILENT.  Operand fusion is the loud case: a wrong operand position breaks
nearly every loop, as a wrong value or a hang, which the guard shows on its first run — so
the guard and one plant are what it owes.  A change on the interpreter's fast stack path is
the other case: it reaches every interpreted run and every instrument's checked path, so one
full suite is owed.  The sizing that set this is in
[CI_BUDGET-history.md § Sizing the superinstruction checks](CI_BUDGET-history.md#sizing-the-superinstruction-checks).

**The pre-flight** runs in `ci-run.sh start` and refuses to queue a gate that would stop on one
of its checks (`CI_NO_PREFLIGHT=1` skips it; `CI_PREFLIGHT=full` adds `doc_hygiene` and
`frontend_counts` through nextest — seconds of tests, minutes of compiling when the release
test binaries are stale, so not the default).

## A gate cut short resumes on the same tree

**Passes carry over only on an IDENTICAL tree.** Every gate records the tests that passed,
keyed by a fingerprint of the whole working tree (`scripts/gate_ledger.py`, in
`target/gate-ledger/`), and that includes a run the budget cancelled or a signal killed.  A gate
started on the same fingerprint runs only the tests with no pass on record, so a gate the
budget cut off at 5468 of 5486 tests reruns 18 instead of 5486.  On a changed tree every test
runs.  Every test binary links `libloft`, and 156 of 375 read repository files at run time,
some through helpers in `tests/common`, so a pass taken before a change proves nothing about the
tree after it.  A change of known reach is `recheck`'s job (above).  `make ci` names a resumed
run (`RESUMED on an identical tree — N of M tests …`), and so does the verdict.  `CI_FULL=1`
runs everything.

**The budget counts from the lock.** The 20 minutes start when the gate holds the box's gate
lock (`.ci-lock-held`), not when it is queued.  A gate that waited behind another checkout's
gate was charged the wait and cancelled before it had compiled anything.  A budget cancel
reports as `CANCELLED`, with passed / failed / not-run counts.  Before this it fell through to
`FAILED 0 tests — toolchain/box`.

## The rule that decides placement

A check belongs to one of these groups.  What decides is **who has to stop when it is red**.

| group | where it runs | when it is red | what it holds |
|---|---|---|---|
| **1a. Always green: the base** | every pass on `integration` (`tools-build.yml`) | `integration-ready` stays where it is, and only fixes join the next pass | what another agent needs to build on the commit, and nothing else: loft and the loft-in-loft tools build, and a fresh checkout builds from them; the command of loft in loft type-checks; the language suite; a fixed sample of the loft-in-loft programs |
| **1b. Always green: the checks of every push** | `integration-ready`, each time it moves (`ready-checks.yml`) | no PR is cut from that commit; the branch stays, and the fix goes into the next pass or onto `daily-pr` | `after.py fix --pr`: format, clippy, rules, documents, counts, censuses, allocation pins, and the Rust tests of what changed since the last commit on which these checks were green |
| **2. For the PR** | the run of `daily-pr`, cut from the `integration-ready` commit that holds the regression cures and the number of cures the owner named | a red **required** check blocks the merge, and its small fix goes straight onto `daily-pr` once the run has finished; a red in the rest is a fix for the next pass | all Rust tests, the store lifetime scan, the C backend sweep, ASan, `stack_align_guard`, the browser, the viewer, wasm, compatibility with the libraries |
| **3. Daily** | `main`, at night | nobody stops: the fix goes into a next pass | the real macOS and Windows machines, the slow sanitizers and toolchains, all libraries and consumer projects, the registry |

An important fix may stop 1b and the round to get their machines (`scripts/integration.py push
--urgent 'why'`); a commit whose checks were stopped is not checked.

**The same-day rule: every daily red gets an agent the same day.**  The agent that does the joins
assigns it; the list is the issue `[ci] Red steps`
([#1772](https://github.com/loft-lang/loft/issues/1772)), which `advisory-failures.yml` keeps.

The required checks are `Test` on the three platform names, `Clippy`, `Format`,
`Language suite (ubuntu-latest)` and `store lifetime scan (ubuntu)`.  On a PR the macOS and Windows
ones answer without a machine: the real ones run on each push to `main` and at night.

Outside the groups: the round on `integration-ready` and the comparison of the emitted C
report and hold nothing back, and some work is done once a week (§ The weekly work).

Group 2 tests what THIS DIFF can break, group 3 what THE WORLD can break.  Toolchain drift,
published-library rot, registry decay and time-passing checks are "the world": running them per
PR says nothing about the diff, costs the author minutes, and trains everyone to ignore red.
Memory safety, codegen correctness and internal invariants are "the diff": they must fail on the
PR that introduced them, when the author still has the context to fix it.  So **a gate that cannot
fail because of a diff does not belong on a PR, however cheap it is.**

## The weekly work

`scripts/weekly.py` holds the list and shows every row.  **When a row is overdue, one issue
(label `weekly-work`) opens by itself**; it names the row, since when, the command and what counts
as done.  `weekly-work.yml` rewrites it every day and closes it when nothing is overdue.

| row | up to date while |
|---|---|
| registry signature | it is less than 6 days old: from 7 days no PR can merge |
| scan of the changed code | one was recorded this week (`weekly.py done code-scan`); the row holds a date and nothing else |
| write-up of the fixes people could install for over a week | the pass of this week was recorded, on the day of the scan (`weekly.py done fix-write-ups`); the row holds a date and nothing else |
| release gate, contract scope of `registry-validation`, CodeQL, `repro-build` | the newest weekly run on `main` is green |
| stability read, performance row | the last week has its row ([STABILITY_METHOD.md § The weekly read](STABILITY_METHOD.md#the-weekly-read--make-stability-read)) |
| file split | the read counts fewer Rust files over 5000 lines than before, or none ([RELEASE.md § File split](RELEASE.md)) |
| overlapping tests | the last week took three grown rules through a pass, or none has grown ([TESTING.md § Curating the suite](TESTING.md)) |

The dates come from the data on `main` and on the branches where work is gathered, so a record
counts once it is pushed there.  A source that cannot be read counts as overdue.  A red run, or a
file too large for one week, can be accepted for a time: `weekly.py accept ROW --note '…'`.

## The slot matrix's runs

`tests/slot_matrix.rs` (@PLN221) is seven tests, one a slot family, that together run 6,061
generated cells on the interpreter and a sample of about 900 on the C backend: 15 s of
wall time on a developer machine, the families side by side.  The C backend compiles each
cell, a tenth of a second apiece and 96% of a full run, so the full matrix on both
(`slot_matrix.py gate --full`, about 100 s here) is not what the tests run: on a CI runner it is several
times slower and passes the per-test time limit.  The seven tests take between 16 s and 68 s each there,
and are in the per-PR test legs as any test binary.
The rest of the C backend is the night's: `miri.yml`'s `slot-matrix-c` runs `gate --full`, every
cell on both backends against the same baseline, and reports in the daily digest.  The wider
runs below have no baseline of their own and are run by hand:

| Run | Cells | Both backends |
|---|---|---|
| the tests (a C sample) | 6,061 | 15 s |
| `gate --full` | 6,061 | about 100 s |
| `--context all --frame all` | about 23,000 | 5 min 33 s |
| `--depth 2` | about 15,000 | 3 min 9 s |

Every generated program runs under loft's own `LOFT_TIMEOUT` (40 s interpreted, 60 s
compiled; 6 s and 20 s for what is left of a program once one of its cells was stopped), so
a cell that loops costs its limit and is named, and cannot hold the leg.

## What runs when — today

The number is the group of § The rule that decides placement; rows without one follow the row above
them, down to the weekly ones.

| cadence | jobs | trigger |
|---|---|---|
| **1a — each pass: a push to `integration`** (`tools-build.yml`) | `loft` for Linux, then `lil_elab`, `lil_middle`, `lil_vm` and `cgen` side by side, offered in the `tools` pre-release under the key of what each was built from, for machines that would build them themselves.  One that is offered already is not built.  Beside them the language suite, after them a build from a fresh checkout and loft-in-loft programs in four parts.  When all are green `integration-ready` moves | `push: integration` |
| **before 1a — each batch of offers** (`offer-queue.yml`, which calls `offer-batch.yml`) | `loft` and the check tools that the batch changes, then its loft-in-loft programs and 1/40 of the corpus in six parts; after a red the failed programs for each offer alone, and the others together.  At most 6 machines at once, one batch at a time, none beside a run of a pull request or of `integration`.  It answers the offers and holds nothing else ([LOFT_IN_LOFT_WORKFLOW.md](LOFT_IN_LOFT_WORKFLOW.md#what-the-queue-does)) | `scripts/integration.py offer` |
| **1b — each time `integration-ready` moves** (`ready-checks.yml`) | the quick checks of a push (`scripts/pr_checks.py`), clippy, the documents, registers, censuses, the C of every language cell written with and without the cached standard library (`scripts/warm_diff.sh --emit`, about 5 minutes), the store lifetime scan and hygiene, reports on the output being the same anywhere, the contract goldens and what other repositories hold, and the Rust tests of what changed on zero to six machines (`scripts/pass_tests.py`), with the script corpus and the heavy binaries after any change of code, since a pull request's required `Test` runs them; the type check of the whole command of loft in loft (`scripts/pr_checks.py port-command`, about 7 minutes); the differential oracle (`tests/differential_oracle.rs`), which a pull request does not run; programs that draw, through the published drawing libraries (`scripts/draw_check.py`); three jobs only report: the comparison of the emitted C, one Windows machine with the Rust tests of what changed (`windows_leg` in `scripts/pass_tests.py`: those the change names, and as many others as about 35 minutes hold, the next ones each time), and the new and changed language cells with `LOFT_POISON`, the leak check and AddressSanitizer (`scripts/changed_cells.py`).  What a job leaves out is an annotation titled `NOT TESTED` | started by `tools-build.yml` |
| **reports only — each time `integration-ready` moves** (`ready-round.yml`) | moros, crawler and routing, the libraries they use, the loft-in-loft corpus whole, the C backend sweep, and the interpreter's tests with debug assertions, `LOFT_VERIFY_STACK` and `LOFT_POISON_CLAIM` (`scripts/invariant_sweep.sh`), the programs that answer otherwise than on the last release (`scripts/release_compare.py`, 2 jobs), at most 4 machines at once, none while a PR's run is waiting or going.  Reports, holds nothing back | started by `tools-build.yml` |
| **2 — per PR** (`ci.yml`) | full suite on ubuntu (macOS and Windows answer with a placeholder), ASan UAF/OOB (ubuntu), `stack_align_guard`, browser build+probe, Clippy, Format, Doc hygiene, CodeQL (`codeql.yml`, scoped by `.github/codeql/codeql-config.yml`), feature catalogue, contract-goldens drift, API compat, the store lifetime scan (`leak-scan`, required), several advisory doc jobs, the advisory `loft fmt --check` over `selfhost/` and `lib/` (`loft-format`, pull requests only, red until the formatter is final: FORMATTER.md § The CI check), **the language suite** (`language-suite`: loft-lang/loft-suite at the commit `tests/loft-suite.pin` names, every rule cell on the interpreter and the C backend through `loft --tests` against the release binary the diff builds — required, on every diff, @PLN193), **the C backend sweep** (`c-sweep`: every corpus program through the C backend in its three macro modes against the interpreter, six shards of about fifteen minutes; advisory, @PLN203 C8); where the diff touches their paths also Miri, ASan, the poison, stack-shadow and ThreadSanitizer gates and the debug assertions (`miri.yml`, macOS legs among them), `browser-threads`, `repro-build` and `revalidate-libs`, all advisory | `pull_request` |
| **per PR touching `src/`, `default/`, `selfhost/`, `tests/scripts/` + push to main** (`loft-in-loft.yml`) | `loft in loft` — `loft` built once, a build leg per tool (the three stages and `cgen`) feeding four shards over `selfhost/bench/loft_in_loft.list`, each program checked through both halves of the loft-written toolchain: the whole loft interpreter path runs it as `loft --interpret` does, and the C generator in loft writes the Rust writer's unit for it, which runs alike (`selfhost/bench/lil_check.py`, @PLN91).  The list only grows; `lil_check.py --discover --write` re-pins it in the commit that moves it.  **Advisory, never a required check** | `pull_request` (paths), `push: main`, `workflow_dispatch` |
| **per PR touching what the loft-written compiler is built from, reports only** (`ship-compare.yml`) | the Rust loft, then `lil_elab`, `lil_middle`, `lil_vm` and `cgen` each compiled as one whole with `--ship`, two at a time; a tool whose inputs did not change comes from the cache.  Weekly and by hand each is built file by file at `-O3` too, unless a pull request runs.  One machine then runs the programs of `selfhost/compare/ship-programs.tsv` through both and puts the table on the run's page ([LOFT_IN_LOFT_WORKFLOW.md](LOFT_IN_LOFT_WORKFLOW.md#is-loft-in-loft-a-lot-slower-than-rust)).  Red is another answer, a crash or no table; a ratio never is.  Never a required check | `pull_request` (paths), weekly, `workflow_dispatch` |
| **per PR + push to main** (`daily-build.yml`) | the three RELEASE bundles — `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu` (in the release's manylinux image) — each through `scripts/make-release.sh`, smoke-tested by running a program out of the unzipped bundle, uploaded as a 30-day artifact.  The first merge of a day (UTC) is that day's **daily release** (`scripts/daily_release.py`): a pre-release `daily-<version>` whose files are never replaced, and the same files on `daily`, whose links stay the same.  A later merge of the day only keeps its artifacts.  A system whose leg is red is missing until "Re-run failed jobs" of that run adds it; `daily` keeps its older files for it.  **Advisory, never a required check** — a bundle leg must never block a merge the gate itself passed.  On a pull request a re-push stops its predecessor; on `main` each commit's run stands on its own, and the uploads take turns.  Exists because release bundles are attached to `v*` tags ONLY, so between monthly releases the only way to run current loft was to compile it — which needs a machine that survives `codegen-units=1` on this crate, and a contributor whose laptop does not is what prompted it | `pull_request`, `push: main`, `workflow_dispatch` (one triple or all) |
| **once per PR, on dispatch** (`miri.yml`, `pr_head: true`) | the nightly jobs a pull_request run skips, on the PR's head commit; reports as `nightly / PR head` and in the PR's `Nightly health` comment, never a required check; its jobs start once the PR's own runs on that commit have theirs on runners (`pr-ci-started`) ([DEVELOPMENT.md § The PR-head nightly](DEVELOPMENT.md#the-pr-head-nightly)) | `workflow_dispatch` |
| **push to main** | everything above **plus the real macOS and Windows test legs**, five shards each | `push: main` |
| **every night 20:00, one run** (`nightly.yml`) | every check of `main` no pull request carries, as parts of one run with one result; Saturday's adds the weekly parts: § [The nightly run](#the-nightly-run) | `schedule`, `workflow_dispatch` |
| **on `src/**`, `default/**`** | `revalidate-libs` — ONE suite pass per published lib, scored twice: does it still compile + test (a break is the freeze's business), and is it RELEASE-READY — RED on any warning, since a lib carrying them fails its own `LOFT_DENY_WARNINGS` CI. **Advisory, never a required check**; blocking on a release | `push`, `pull_request` |
| **weekly, Thursdays 05:00** | `codeql` over `main`, beside its run on every PR | `schedule`, GitHub's own scan |
| **on demand — the release evidence** | `release-gate` — the parts of the nightly run that are the release's (`ci.yml` full matrix incl. Windows + oracle, `miri.yml` all gates, `revalidate-libs`, `browser-threads`, `repro-build`) and `switch-ab` (each both-backend optimisation on against off over the corpus and the suite, `scripts/switch_ab.py`, every one, over four machines; `registry-validation` is deliberately not a leg, since the registry is never release-coupled and a package's own defect turned the gate red twice) and `release-compare` (every program beside the last release, interpreted and compiled, and the lifetime report of every program: eleven jobs, four at once) called as reusable workflows against ONE commit, ending in one `verdict` job that is red if any leg is not `success` — advisory PR jobs included, and a leg red for a reason outside the candidate WAIVED on the record (`make release-checklist ARGS="--waive <leg> --note '…'"`). `make release-gate` dispatches and waits; `make release-checklist` reads the run for HEAD's sha. Never on a PR, never tags (§ The schedule is not a clock) | `workflow_dispatch`, or push to the `release-gate-probe` branch |
| **library repos** | one `library-ci` per repo, all callers of `library-ci-reusable.yml`, and **`ci / <package>` is a REQUIRED check on every repo's `main`** (41 contexts, one per package; `strict` off, so a PR need not be rebased onto a moved `main`, and `enforce_admins` off, so the owner's direct pushes to `main` still land — the way every library fix reaches it today): the per-package test matrix, plus a repo-level **`unreleased work`** job — a branch ahead of the default branch with no PR, a PR nobody has touched, or a `loft.toml` version the registry has never seen, each red after 14 days without activity (`scripts/unreleased-work.py`, `stale-days` to tune) | `push: main`, `pull_request` |
| **on demand only** | `ci-probe` (where CI time goes) and `gate-probe` (re-runs the debug-assertions sweep and the browser UI gate on a real 4-vCPU runner, each beside a cell proving it can still FAIL). Measurement, never gates, never on a PR; and the focused probes — `linux-probe`, `windows-probe`, `win-cdylib`, `macos-probe` — which answer a few tests on one platform (§ When the local gate is unreliable) | `workflow_dispatch`, or push to the `ci-probe` / `gate-probe` branch |

### Long jobs stay inside their limits by doing less, not by more time

A job that nears its limit is cut, never given a higher one: the C sweep reuses each
program's C result while its unit, links, compiler and flags are unchanged
(`LOFT_CSWEEP_CACHE`, restored and saved per shard), so an ordinary commit recompiles only
what changed, and its six shards are dealt by measured time (`scripts/c_sweep_costs.tsv`) so
a sweep where every result misses still fits; the lowering census writes each program's C and
compiles none; the macOS sweep is four jobs, not more, because the wait for a macOS machine is
what ends a job there, and a shard without the shared loft builds its own; the ASan leak gate scans the corpus file by
file only when it is already red; an Android guard the emulator lost (no exit status, or an
exit with nothing written) is run once more before it counts.

### The MSVC sweep's compile limit is kept by the C it is given

The nightly `C backend sweep, msvc` shards give `cl /O1` 120 s per program, four compiles at
a time, and that limit is not raised.  `cl`'s time grows about with the square of a function's size, so the C backend caps the function
instead: a semantics build writes a body over 300 runtime-call sites as parts
([C_BACKEND.md](C_BACKEND.md) § Large functions are split into parts).  What remains per program is
the runtime every unit carries, about a second of `cl` time (`@C169`).

### A test that spawns a pool declares its share

nextest runs `NEXTEST_TEST_THREADS` tests side by side, and a test that sizes an inner pool
from the core count multiplies that: six native corpus chunks at 24 native compiles each in
`heavy-wide`, beside a 24-slot pool and a drop-gate chunk's 24 spawned `loft`s, was **184
contending threads**, and the box hung.  So every test that spawns workers
carries `threads-required` in `.config/nextest.toml` and sizes its pool from
`common::lanes::lanes(cap)`, which answers the same number under nextest
(`UNDER_NEXTEST`) and the cores by hand; `native::pool_tests_declare_their_lanes_to_nextest`
fails when a pool-spawning test is missing from the override.  A new test that spawns
processes in parallel joins that override's filter, or it reintroduces the multiplication.
The wider cure — the corpus leaving the crate for a suite of its own — is @PLN193.

### The test step runs in two passes

`make ci` and `ci.yml`'s Test step run nextest twice.  The MAIN pass (`--profile ci`) runs
everything but the starvation victims, with the compile-storm makers — `native`,
`n3_parity`, `n3_use_native`, the drop gate's native cells — in the six-slot `heavy-wide` group
and `html_wasm` in `html-wasm-wide`.  The SECOND pass (`--profile ci-victims`) runs the
networked tests a storm starves — `multiplayer_v2`, `multiplayer_v3`, `wasm_debug_relay` —
one at a time, after every storm has ended.  `scripts/ci_test_filter.py victims` prints that
set from `.config/nextest.toml`, so the Makefile, the workflow and nextest select one list.
The second pass writes its junit to `target/nextest/ci-victims/`; the duration and speed gates
read the main pass's.  The local run (`find_problems.sh`, the `default` profile) schedules the
same way: the storm makers six wide, then the victims alone under `ci-victims` — one run, under
one cap.  One at a time the storm makers were a 716 s chain the cap cut; six wide, 313 s.
A per-change run (PR, push, the local curated run) leaves out every `mod rust_writer` test
(`ci_test_filter.py nightly`), `wasm_debug_relay`'s Rust-writer page among them, so its
victims pass holds the two multiplayer suites.

## The nightly run

`nightly.yml` is the only workflow with a `schedule:` beside CodeQL's: a check that is to run at night
becomes a part of it (`doc_hygiene::only_the_nightly_run_starts_on_a_clock`).  Each part is a workflow of
its own, called under its file's name, so a job reads `<file>.yml / <job>` and the file still runs for a
pull request, a push or by hand.  The parts of a line follow each other; the lines run beside each other.

| line | part | what it asks |
|---|---|---|
| loft's own | `ci.yml`, five test legs at once | the full suite on ubuntu, macOS and Windows, and the native suites under a STATIC link (`static-link`: `LOFT_NATIVE_CABI=0`, every suite that links a package, ubuntu and macOS, @PLN197).  The compiled backend is the C (`@C170`) |
| | `miri.yml` in three turns: `sanitizers`, `sweeps`, `rest` | Miri, ASan UAF/OOB, ASan interpreter leak, POISON arena-UAF, POISON-CLAIM claimed-slot gate (both backends), STACK-SHADOW frame-slot gate, TSan, native-backend ASan, the C backend's ASan sweep (`c-sweep-unsound`, eight shards), debug-assertions, valgrind memcheck sweep (release binary, both backends), the slot matrix with every cell on the C backend (`slot-matrix-c`, @PLN221), release-gate sweeps (the ignored tests whose reason names the job: ownership fuzz replay, SI-2 check, whole corpus in one process, cross-mode and native leak gates, keyed-collection poison sweep and differential, seed-corpus replay), toolchain matrix (beta, nightly and the MSRV building loft), library health, stale-plan audit |
| | `self-compile.yml`, one machine | `make self-compile ARGS="cgen --self"`: `cgen` elaborated by `lil_elab`, closed by `lil_middle`, written by `cgen`, compiled with `cc`, and compared byte for byte against the Rust-built `cgen` over ten corpus programs and over `cgen.loft` itself (~48.5 min wall, 6,973 MiB peak RSS in `lil_middle --close`) |
| beside it, after `ci.yml` | `windows-scripts.yml` | each script's cheapest invocation on Windows (`scripts/windows_smoke.tsv`) |
| | `browser-threads.yml` | the threaded-wasm browser leg |
| | `registry-validation.yml` (scope `tip`), three at once | each published package's NEWEST stable installed + tested on both backends, 42 legs |
| | `revalidate-libs.yml`, three at once | the published libraries against `main`, as for a pull request |
| | `consumer-main-health.yml`, two at once | each consumer's tip (moros, dryopea, Moros-Economy-Development, crawler) against loft main, every package on both backends; a stability meter (STABILITY_ROADMAP.md § The owner's directive) |
| | `lib-main-health.yml`, two at once | published libs against their own `main` |
| | `lib-branch-report.yml`, `weekly-work.yml` | unmerged branches across the library repos; the weekly work that is overdue |
| Saturday's night, in `miri.yml`'s turns | what `ordinary` leaves out on the other nights | Miri, ASan UAF/OOB and the ASan leak gate on macOS, and the C backend's poison sweep (four shards): many minutes, and nothing found for weeks.  A pull request still runs Miri and ASan on macOS |
| Saturday's night, after `ci.yml` | `repro-build.yml` | reproducible-build check |
| | `switch-ab.yml` (`changed`), one machine | the optimisations both backends run that were added or changed, on against off |
| | `ship-compare.yml`, two at once | the loft-written tools at `-O3`, whole and file by file, beside the Rust loft |
| | `registry-validation.yml` (scope `contract`), three at once | from the contract boundary on (`CONTRACT_FLOOR` in `scripts/registry_matrix_versions.py`), the newest release of each API line: under the soft freeze loft does not break a release that works, so one release per API checks the promise.  Older releases are held (a pin or a lock resolves them) but not tested; `full`, every published version, is by hand (`workflow_dispatch`) |

**One result.**  A red job of loft's own makes the run red.  A red library, package or game is told on the
run's page and does not (`report_only`; `scripts/nightly_report.py`).  A red `@nightly-class: unsound` job
opens the `nightly-failure` issue.  Whoever reads how one workflow did at night reads that part of the run
(`scripts/night.py`): the red-steps issue, `weekly.py`, `pr_watch.py`, the stability read.

**Nothing is asked twice of one commit** (`scripts/nightly_plan.py`).  A job that asks about the commit alone
is left out where the commit has its answer: `ci.yml` from the push run that ended green or red, but for the
native static link; that link, the sanitizers, the sweeps, the censuses, valgrind, the release-gate sweeps
and the attic from an earlier night.  A test leg or a sweep shard without an answer (cancelled, no machine)
runs by itself; any other job without one brings its whole group.  What the world changes runs every night:
advisories, toolchains, the registry, libraries, consumer projects.  The report shows each answer taken over
as "not repeated, same commit as <day>", and a red among them keeps the result red.  Saturday's checks stand
there with what they last said, and keep the `nightly-failure` issue open until they are asked again.
`gh workflow run nightly.yml -f repeat=true` asks everything again.

**A check that stays green must be able to go red.**  Miri, the ASan jobs and the C backend's ASan and poison
sweeps end with a fault made on purpose, which they have to report (`scripts/checker_control.py`).

**The same subject in `ci.yml` and `miri.yml`, and why both stay.**  ASan on ubuntu: a pinned compiler there,
the newest nightly compiler here.  The C sweeps: plain C on Linux there; under ASan, under poison and by
other compilers here.  The language suite: its rule cells there, its attic here.

**The bound.**  About twelve jobs at once, and fifteen in the weekly night, so that a pull request opened in
the evening finds machines; in the first ten minutes the short jobs of `ci.yml` pass it.  A new part goes to
the end of a line, never beside one.  Saturday's parts with those of every night are what the release gate
runs, but for the optimisations nobody touched and the comparison with the last release.

## The schedule is not a clock — the release gate

The schedule gives no evidence about a merge: a scheduled run starts when GitHub gets to it, on whatever `main` is then.

- **A green `make ci` is not evidence about POISON, the debug-assertions gate, or any macOS leg**, nor
  about the shipped libraries ([REVALIDATE_LIBS.md](REVALIDATE_LIBS.md)).  Ask before a merge with
  `gh workflow run miri.yml --ref <branch>`: a dispatch runs its whole set.
- ⚠ **Two of those gates need no dispatch: they are a MINUTE each on a developer machine**, plain
  `nextest` runs of the ordinary corpus with one env var, as the nightly runs them:

  ```bash
  LOFT_POISON=1       cargo nextest run --release --lib --test issues --test wrap                         --test strings --test frame_vars -E 'not test(library_suite)'
  LOFT_VERIFY_STACK=1 cargo nextest run --release --lib --test issues --test wrap                         --test strings --test frame_vars -E 'not test(library_suite)'
  ```

  Run BOTH before pushing a change to shared store-lifetime or codegen machinery: a freed store that
  is READ, or a frame slot nobody wrote, no ordinary run reports.  The macOS legs and the
  debug-assertions gate need CI.

The **release gate** (`release-gate.yml`) is the deliberate counterpart: the
checks of `main` called as reusable workflows (`workflow_call`, the pattern
`library-ci-reusable.yml` already uses) against one commit, with a `verdict` job that
reads every leg's result from `needs` and is red on anything that is not `success`.
Three properties are load-bearing:

- **It cannot drift from the nightly**, because it does not restate the nightly — it
  calls it. A gate added to `miri.yml` is in the release gate the same commit.
- **A called workflow sees its CALLER's event**, so each nightly takes the path its own
  `workflow_dispatch` takes (full matrix, non-PR extras) with no `mode` plumbing through
  its conditions. It sets one input, `miri.yml`'s `from_gate`, which keeps `notify`
  and `daily-status` out: a candidate run must neither open nor
  auto-CLOSE the nightly's tracking issue. The concurrency groups of `ci.yml`,
  `revalidate-libs.yml` and `browser-threads.yml` carry `github.workflow` (the caller's
  name) so a gate leg neither queues behind nor cancels a standalone run on the same ref.
- **What a PR shows as advisory is blocking here.** A called workflow's result is
  `success` only if every job in it succeeded, so the seven advisory `ci.yml` jobs count
  without a list of names to keep in step.

It is the release's evidence (`A-release-gate` on `make release-checklist`, keyed by
HEAD's commit), not a replacement for the schedule: a red nightly is still fixed the
day it appears, or the gate finds a month of them at once. Cost is the nightlies' own
— `ci.yml` 37–82 min, `miri.yml` 22–34 min, the rest under 15 — in parallel, so about
an hour and a half of wall clock for a release that happens monthly.

## Each leg builds only the binaries it runs

**Rule: a test leg builds the test binaries it runs and nothing else — one compile of the
crate, no release build — and restores no `target/`.**  Of a leg's wall, the test phase was a third and the rest was build: every
leg compiled all 445 test binaries and ran its share, compiled the crate a second time in
release because twenty-two binaries spawned `target/release/loft` (and skipped silently
without it), restored a whole `target/` that made the build no faster (the dependencies
are half a minute of a cold build; the rest is loft and its test crates, which change with
every commit), and warmed two wasm runtime rlibs for each of the two binaries whether or
not a test of the leg ran a page (the measurements: [the history companion § Where a test
leg's minutes went](CI_BUDGET-history.md#where-a-test-legs-minutes-went)).  Every test
spawns the loft its own build made (`CARGO_BIN_EXE_loft`); a test that wants the release
binary is a test of the release row, not of the gate.

What `ci.yml` does:

- **`scripts/ci_shards.py` decides the leg a binary runs on, and nothing else does.**
  `corpus` runs the whole `native` binary (the script corpus, each chunk taking the whole
  runner, and native's other single-slot tests); `heavy` runs the other single-slot binaries
  that drive an `--html` page (`html_wasm`, `wasm_debug_relay`, `multiplayer_v3`); the rest
  — every other `tests/*.rs`, the unit tests, the bin targets' tests — is packed into
  `rest-a/b/c` by the measured seconds in `scripts/ci_shards.tsv`, a test that takes the
  whole runner (`threads-required`) counted four times, since nothing runs beside it.  The
  `Shard` step answers each leg's `--test …` flags; `Build`, the warm-up and both nextest
  passes take them, so the build and the run select one set.  `ci_test_filter.py` composes
  the SAME filterset for every leg (its shard argument is accepted and selects nothing);
  a single-slot group's member on a rest leg still runs in its one slot there.
  `proof` fails when a binary is in no leg or in two; it runs on every leg and in `make ci`.
- The wasm32-unknown-unknown target is installed on the legs with a binary that drives a
  `--html` page (`ci_shards.py html`): the html tests skip without it.  `--html` and
  `--native-wasm` compile through the C and clang, so no leg builds a wasm runtime.
- The build is `cargo test --no-run` with the leg's targets, not `cargo build`: nextest
  runs the TEST artefacts, and for `--lib` that is the crate compiled once more as its
  unit-test harness, which a `cargo build --lib` does not make — the test step then spent
  two minutes compiling before its first test.
- The Linux/macOS cargo cache keeps the registry, the git db and `~/.loft/build-cache`
  and no `target/`: a restore in seconds, and the half-minute of dependencies compiled
  cold.  The read-only restorers (`index-hygiene`, `leak-scan`, `viewer-smoke`, the
  language suite, the release row) read the same list.
- **`scripts/ci_timing.py legs <run>`** prints every leg's queue wait, its steps and its
  total against the 20-minute budget, and each leg writes its own `Leg timing` table to
  its job summary — the table a long leg is read from, before anything is split.

Three rest legs and not more: the budget is met by making each leg quick, not by adding runners — a
fourth leg would cost a runner for every run to shave a minute.  Re-pack
when a leg pulls away from the others: `scripts/ci_shards.py measure <junit>…` from the
run's `nextest-junit-*` artifacts rewrites the table, `pack` shows the result.

## What to optimise and split

### F. The cache budget — a cache that is never restored is a cost, not a cache (2026-09-28)

**Rule: everything `ci.yml` saves in one run must fit GitHub's 10 GB per-repo cache
budget, with room for the nightlies — and it is saved on `main` only.** Over the budget,
GitHub evicts least-recently-used entries, so an over-budget run evicts its own caches
before the next run restores them. A branch can restore only its own caches and
main's, so a branch save helps that branch alone and evicts main's, which every run uses.

What `ci.yml` does (what a run saved before is in the history companion):

- **Saves on `main` only** (`github.ref == 'refs/heads/main'`); every other run restores.
- **`target/loft-native-cache` is out of the Linux/macOS cargo cache.** The compiled
  native test binaries are 9–13 GB, and their key includes the loft build's fingerprint
  (`native_fingerprint` in `src/main.rs`), so any commit touching loft's source misses
  all of them. The `corpus` shard's own cache of them is gone for the same reason.
  Windows keeps its copy: that cache holds nothing else large.
- **`index-hygiene`, `leak-scan` and `viewer-smoke` restore the `test` job's cache read-only.** They
  build the same release `loft`; their own 3.5 GB caches only competed for the budget.
  A restore matches only a save with the identical `path:` list, so theirs is a copy.
- **The save key is the restore step's `cache-primary-key`.** A second
  `hashFiles('**/Cargo.lock')` at save time also hashed the gitignored
  `tests/fixtures/libs/*/native/Cargo.lock` the warm-up step creates, so the saved key
  never matched the next run's exact-prefix restore key.

**The other workflows follow the same rule.** Every cache step is a `restore` plus a
`save` that runs on `main` only and not after an exact hit, so a nightly refreshes its
cache and a PR, a tag or a probe branch reads it without writing. `api-compat` (PR only)
restores ci.yml's `test` cache read-only instead. Two exceptions: `ci-probe.yml` measures
a cold→warm pair on its own `probe-*` namespace and still saves from its branch, and
`library-ci-reusable.yml` runs in the calling library's repository, against its budget.

To check it holds: `gh api repos/loft-lang/loft/actions/cache/usage` after a main run, and
the `Restore cargo registry and build` step of the NEXT PR run reading `Cache restored
from key`, not `Cache not found`.

## The daily overview

The nightly run's page is the digest of a night (§ [The nightly run](#the-nightly-run)); `miri.yml`
started by hand on `main` writes its own in `daily-status`.  An issue is filed only for a gate whose red
means *the language is broken*, never from a PR: the jobs of `miri.yml` that carry
`# @nightly-class: unsound` as the first line of their block, which every list follows
(`doc_hygiene::nightly_gate_classes_drive_every_list_that_reads_them`).

### Reading a red nightly — the day it appears

The release gate does not change the daily discipline: a red nightly is fixed the day it
appears, because the legs that run only there — macOS, Windows, the oracle, the sanitizer
and invariant gates — are where a deep-internals change is found red, and each unfixed one
masks the next. Three things make the reading honest:

- **Read the run's ref before debugging it** — `gh run view <id> --json headBranch,headSha`.
  The nightly runs `main`, and a commit on your branch may already have closed it: "cannot
  reproduce" reads as flakiness when it is a fix you already have.
- **Build a control at that sha without touching your tree** — `git archive <sha> | tar -x
  -C <dir>`: no worktree, no branch, no index change. Confirm the failure there with the
  gate's exact command, copied byte-for-byte from the workflow yaml; then attribute the
  fixing commit by reading the diff, and verify by running the same command on your tree.
- **A separate `CARGO_TARGET_DIR` needs the stdlib beside the binary.** Every test that
  SPAWNS the loft binary fails with *"cannot load standard library"* until
  `ln -sfn <repo>/default <target>/release/default` — four harness artefacts read as
  findings before that was known.

## See also

- [TESTING.md](TESTING.md) — the test framework; [RUNNING_TESTS.md](RUNNING_TESTS.md) — `LOFT_LOG`, targeted-suite map
- [DEVELOPMENT.md](DEVELOPMENT.md) — workflow and where changes land; [PERFORMANCE.md](PERFORMANCE.md) — runtime benchmarks (not CI cost)
- [CI_BUDGET-history.md](CI_BUDGET-history.md) — the dated measurements and experiments behind this doc
