<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->
# Commands — the full reference

Every `make` target, script and tool an agent working on loft reaches for, with what it does
and when to use it.  `CLAUDE.md` § Key commands keeps the everyday ones; this is the rest, and
the longer form of those.  The bounds every run carries are [RUN_BOUNDS.md](RUN_BOUNDS.md); how
to wait on a run is [CODE.md § shell](CODE.md).

```bash
cargo run --bin loft -- prog.loft        # run     |  -- repl  |  -- introspect prog.loft  |  -- --help
loft debug prog.loft:12 [--lib dir]      # STOP at line 12: read/edit the live frame, step
                                         #   (pipe commands on stdin; `--rpc` = scripted NDJSON)
                                         #   reach for this INSTEAD of adding println — DEBUG.md
make doc                                 # regenerate doc/*.html: fetches the library packages,
                                         #   then gendoc.  A bare `cargo run --bin gendoc` on a box
                                         #   without them keeps the committed lib pages
make ci                                  # fmt → clippy → test (full local gate).  Unreliable
                                         #   here (memory, a sibling gate)?  Run the SAME gate
                                         #   on GitHub, no PR needed: `gh workflow run ci.yml
                                         #   --ref <branch> -f os=ubuntu-latest` — CI_BUDGET.md
                                         #   § When the local gate is unreliable.  Either gate
                                         #   VALIDATES; never re-run one for a green notice once
                                         #   its failures are fixed and checked — the PR's CI is
                                         #   the verdict (CI_BUDGET.md § After a red gate)
make test                                # clippy + test → result.txt
./scripts/find_problems.sh --changed [ref]      # SECONDS — the tight loop: the subjects YOUR
                                         #   DIFF touches (uncommitted edits, or vs `ref`),
                                         #   an edited tests/<x>.rs picks its own binary, an
                                         #   edited corpus file picks the corpus runners.
                                         #   Falls back to the curated set, saying why, when
                                         #   the diff touches what every binary depends on.
./scripts/find_problems.sh --subject <name>     # one area by name; use this or --changed while
                                         #   iterating, not `make ci`.  Subjects: parser scopes
                                         #   codegen runtime store wasm packages lsp sql docs
                                         #   host (`--list-subjects` to see them + exclusions).
                                         #   Shape: --changed/--subject while iterating → the
                                         #   two clippy variants → ONE gate per change whose
                                         #   reach you cannot bound, via `scripts/ci-run.sh
                                         #   start` (a ~15 s pre-flight — fmt, audit rows, doc
                                         #   drift — refuses a gate that would stop on them).
                                         #   AFTER a gate, red or not: `ci-run.sh recheck` —
                                         #   its failed tests + what changed since — NOT a
                                         #   restart; the push names gate + recheck.  A new
                                         #   gate only for a change of unknown reach (a new
                                         #   refusal, inference, a new op) — CI_BUDGET.md § After
                                         #   a red gate.  The gate runs your diff's subjects
                                         #   FIRST and QUEUES behind another checkout's (one at a
                                         #   time on this box, LOFT_GATE_PARALLEL=1 beside it);
                                         #   ~20 min, twice that with two gates live.
./scripts/find_problems.sh --bg|--peek|--wait   # background full-suite run + inspect/block
make after-join / make after-fix         # WHAT A CHANGE NEEDS, AND NOTHING MORE: reads the
                                         #   changed files from git (a join: what the join
                                         #   added; a fix: since the last green run here) and
                                         #   runs only the steps they call for — fmt, the lint
                                         #   gates, clippy, the ratchets, the changed guards on
                                         #   both backends, the diff's test subjects (a fix) —
                                         #   on the DEV binary, each with its reason and its
                                         #   seconds; what needs a release build or a runner is
                                         #   REPORTED as the dispatch it needs (`--dispatch`
                                         #   sends them).  `--dry-run` is the plan.  Every
                                         #   step stays inside twenty minutes; a release build
                                         #   here is never part of it.  `--pr` (before a PR
                                         #   push, via `scripts/pr_push.py`) adds the PR-only
                                         #   checks.  A rerun skips a cargo/lint step whose
                                         #   inputs did not change and runs the last reds
                                         #   first; `--fresh` runs all — JOINING.md § The script
cargo test --release --test ir_schema_roundtrip   # the IR codec over the whole stdlib + every
                                         #   tests/scripts file + every program of the language
                                         #   suite beside the tree (../loft-suite, LOFT_SUITE_DIR);
                                         #   run it after an IR-schema/serialiser change
                                         #   (`make ci` runs it in the pool)
make suite ARGS="@FR-B-Copy --mode both-c" # the LANGUAGE SUITE (loft-lang/loft-suite, beside
                                         #   this tree): one rule's cells on the interpreter and
                                         #   the C backend, a chapter
                                         #   (`--chapter heap`), or everything.  A new .loft test
                                         #   is a CELL there, under its rule; `tests/scripts`
                                         #   keeps only what this repo names — TESTING.md.  Every
                                         #   corpus SWEEP (round-trip, leak scan, valgrind, switch
                                         #   A/B, wasm, axes, …) walks the suite too, through
                                         #   scripts/corpus_files.sh · scripts/corpus.py ·
                                         #   tests/common/corpus.rs — the one list
make release-gate                        # every nightly against THIS commit in ONE CI run, one
                                         #   verdict — the release evidence (`release-checklist`
                                         #   reads it by HEAD's sha).  This does not excuse a red
                                         #   nightly run (`nightly.yml`, 20:00 UTC) — fix it the same day
scripts/weekly.py                        # the work that is due every week: what is overdue, and its command
scripts/integration.py update            # merge integration-ready and the suite commit it pins,
                                         #   then fetch its loft and check tools; `check` checks
                                         #   what the branch changed since, `offer` hands the
                                         #   checked, pushed commit to the queue, `offers` lists
                                         #   what is offered and what the queue says of it —
                                         #   DEVELOPMENT.md § The integration branch
scripts/cargo_turn.py run -- cargo build … # a build that starts when there is room for it: at most
                                         #   two at once, oldest first, as far as memory goes; the
                                         #   short check and our scripts stand there too; `list` shows it
scripts/lil_tools_fetch.py loft          # target/release/loft for these sources from GitHub, no
                                         #   Rust build, where `integration` had the same ones
scripts/lil_tools_fetch.py [--list]       # take the loft-in-loft check tools from GitHub's build
                                         #   when one fits this checkout, instead of building them.
                                         #   Every check does this itself; `--local-tools` or
                                         #   LOFT_LIL_TOOLS=local builds here instead
                                         #   (DEBUG_LOFT_IN_LOFT.md § Where the check's tools come from)
scripts/pr_checks.py                     # the quick checks a pull request and integration-ready run, by the same commands (--list)
src/c/tests/run.py [TEST ...]            # the C runtime's own tests, in C: needs a C compiler alone, seconds
scripts/source_rules.py                  # the rules about the source's text that Rust tests hold, in seconds (--list); one of the above
scripts/ready_state.py                   # how integration-ready, the open PRs and main stand: green, red with
                                         #   the first error lines, and NOT TESTED by name
scripts/ready_overview.py [COMMIT]       # that, and whether a PR can be cut from it; --issues: what is fixed on
                                         #   it and found by way of that; --without-rust: how the loft-written
                                         #   compiler stands beside the Rust one
scripts/changed_cells.py --loft PATH     # the language cells new or changed since the last green commit, with
                                         #   LOFT_POISON, the leak check and AddressSanitizer
scripts/chain_times.py keep --run ID     # what a pass of tools-build.yml cost, kept in the pre-release
                                         #   timings-<month>: each job and step, program, suite cell and
                                         #   built file.  Its own last job runs it; add `--dry-run --out DIR`
                                         #   to look at a run here
selfhost/bench/lil_check.py --tools      # per check tool: ready, being built, or what differs
make self-compile [ARGS="cgen --self"]   # elaborate, close, write C and build a self-host tool (`cgen`,
                                         #   `lil_vm`, `lil_middle`, `lil_elab`) with `cc`, then compare byte
                                         #   for byte over ten corpus programs (`--self`: also over its own
                                         #   source), naming any differing line and what did not run
make falsify GUARD=<guard.loft> [REF=<commit>]  # does this guard FAIL on the build it was
                                         #   written to catch?  Compares exit/asserts/leak/
                                         #   panic apart and names the channel that moved.
                                         #   Every new tests/scripts file records its answer
                                         #   (`@falsified-at:`, gated) — GUARDS.md.  Without
                                         #   REF the control is the INSTALLED main, no build:
                                         #   `make install-main` once per main change, and
                                         #   score BEFORE the branch is joined (once main has
                                         #   the fix, REF= and a full build per control)
scripts/analyze_listing.py <path …>      # the UNGUARDED null-producing sites of loft programs,
                                         #   counted by kind: a divide, remainder, add or index
                                         #   read whose null nothing reads (`--list` for each
                                         #   `file:line:column`, `--entry` for a package,
                                         #   `--max N` as a ceiling) — plans/248-analyzer
scripts/api_lint.py -c <target>          # a public surface held to API_SURFACE.md: missing or
                                         #   stale docs, exact duplicates, and the signatures a
                                         #   caller can get wrong unnoticed (`S4` two adjacent
                                         #   parameters of one type, `S4f` a bare flag);
                                         #   `--check` fails on one the baseline does not hold
scripts/misuse_census.py --native --list # the stdlib called WRONGLY on purpose: each cell's
                                         #   answer and the rung it lands on, from "refused" to
                                         #   "wrong and silent"; fails when a cell left its row
                                         #   (`<cells.loft> --lib DIR --surface DIR` for a library)
make speed                               # what got slower/faster — a REPORT, never a gate
make speed-gate                          # the one speed GATE: a test 3x and +5 s slower than on
                                         #   main (median speed divided out) that is STILL that slow
                                         #   rerun alone.  Runs in `make ci` and on every Linux PR leg;
                                         #   contention never repeats alone — scripts/test_speed_gate.py
make rewrite-census                      # which REWRITES still fire where they did: per bench
                                         #   and per compiled writer (Rust, C), the admissions of
                                         #   each R- rule against a committed baseline — a DROP (a
                                         #   fix tightened a condition) fails, named by rule, bench
                                         #   and writer, and so does a rule applied by another set of
                                         #   phases (`scripts/rule_phases.py`); seconds, exact, in `make ci`
                                         #   and on the PR.  `-bless` records a deliberate decline
scripts/port_citations.py check|table|file <rs>  # what the PORT cites against the Rust file it
                                         #   answers for (@PLN246): one register per Rust file in
                                         #   `selfhost/citations/`, its pinned count still to judge;
                                         #   in the hygiene test.  `pin` lowers a pin after a batch
make alloc-census                        # what each bench routine asks of the OS HEAP once warm
                                         #   against `bench/portal/alloc_steady.tsv`, and that table
                                         #   against `origin/main`'s (BASE=<ref>): a routine that calls
                                         #   the heap more per op, or leaves more blocks behind, fails
                                         #   with the loft line that calls; 20 s, in `make ci` and on
                                         #   the PR.  ARGS="--libs" adds the library benches;
                                         #   `-bless` rewrites the table (PERFORMANCE.md)
make walk-census                         # which LOOPS still step plainly: main's compiler and this one
                                         #   read the same selfhost entry programs, and a walk only
                                         #   this one leaves on the run-time table fails (a change
                                         #   proves less; R-WalkPlain); on the PR, and nothing to do
                                         #   without a change of the compiler.  ARGS="--base <ref>"
scripts/return_matrix.py run --backend both # THE RETURN MATRIX (@PLN236): each way of returning with
                                         #   each kind of `T?` result, the answer from a model;
                                         #   `cell <kind.origin.way>` one cell alone, `gate` against
                                         #   `scripts/return_matrix.baseline`, `selftest` (TESTING.md)
make slot-matrix [ARGS="--filler all"]     # THE SLOT MATRIX (@PLN221): each operand position of the
                                         #   syntax with a counted expression in it.  Bare, it runs
                                         #   every slot with its plain variable, which validates the
                                         #   register; `--filler all` is the whole matrix,
                                         #   `--backend both` adds the C backend (under a minute)
                                         #   and `--slot <id>` narrows it to one position;
                                         #   `--context all --frame all` adds a loop, a branch and
                                         #   parameters (eight times the cells), `--depth 2` every
                                         #   wrapper filler around every other (five times).  `walk --old
                                         #   <binary>` runs it on an older build beside this one:
                                         #   what it would have caught, and what has regressed  `scripts/slot_matrix.py
                                         #   list` shows the slots.  Two PR gates: `check` (new
                                         #   syntax needs a row in `scripts/syntax_slots.tsv`) and
                                         #   `gate` (no cell fails outside
                                         #   `scripts/slot_matrix.baseline`; `--family F` for one
                                         #   of the seven tests of `tests/slot_matrix.rs`; `gate
                                         #   --update` after a fix, then read the diff).  `cell '<statement with
                                         #   <S>>' --type <type>` tries one shape at once and
                                         #   prints the rows it would be; `expr '<expression with
                                         #   <C>>' --type <type>` tries one EXPRESSION in every
                                         #   slot of its type and inside every wrapper.  A long
                                         #   run goes to the background with `--bg FILE` before
                                         #   the command: it ends FILE with `slot_matrix: done`,
                                         #   which `scripts/wait_for.sh` waits for.  `explain
                                         #   <cell>` lays one failing cell open: its program kept,
                                         #   loft's diagnostics on, its IR diffed with its twin's
scripts/pattern_matrix.py [--list]       # EVERY PATTERN AT EVERY POSITION: one program per (pattern form,
                                         #   place a pattern stands) — the arm, a field, a tuple or
                                         #   slice element — compared with the answer the form
                                         #   fixes; `ok`, `WRONG` or `refused` per cell, `--list`
                                         #   the first diagnostic of each cell that is not `ok`.
                                         #   A report, no gate (bars/OCAML_BAR_PATTERNS.md)
make reason-census                       # WHICH REWRITES SAY WHY: per R- rule, the source sites
                                         #   that report why it refused a site and which site it
                                         #   admitted (a scan of `src/`, no build), and its state:
                                         #   reports · nothing to report (`// @no-decline: <why>`
                                         #   above its `fired` call) · owes its reasons
                                         #   (`// @decline-owed: <what it refuses on>`) · silent
                                         #   (unread).  `--missing` the silent rules, `--owed` the
                                         #   owing ones, `--check` against
                                         #   `tests/reason_census.baseline` (a rule never falls
                                         #   silent; a marker needs its text), `--self-test`.  A
                                         #   rule no census counts reads its reason from
                                         #   formal/rewrites.md's phase table (`not counted — …`)
make decline-census                      # HOW FAR EACH REWRITE REACHES: per R- rule, the sites it
                                         #   admitted against the sites it REFUSED, the refusals
                                         #   ranked by reason — a routine over its bar is a shape a
                                         #   rewrite declined, and the top reason of a rule that
                                         #   matters is the next arc, by yield.  Rules without
                                         #   decline reporting read `not reported`, never covered.
                                         #   A REPORT (`ARGS="--record"` keeps the snapshot); it
                                         #   also counts the labels each rule uses, and names the
                                         #   rules that fired in NO program and the reporting
                                         #   rules that refused NOTHING.  Every writer is run
                                         #   `ARGS="--functions <prog.loft> [name …]"`: one program
                                         #   by FUNCTION — what each rule rewrote there and what
                                         #   each test refused (REWRITE_REASONS.md)
make perf-portal                         # WHERE NATIVE STANDS AGAINST RUST, BY CLASS: measures
                                         #   every bench lane here and renders ONE page,
                                         #   doc/claude/PERF_PORTAL.md — a median per mechanism
                                         #   class (keyed, vector-build, call, record-field, …),
                                         #   every routine under its class, and the surveyed
                                         #   library routines still waiting for a row (@PLN158).
                                         #   `perf-portal-render` re-renders from saved runs;
                                         #   PACKAGES="--package <scratch clone>/drawing=drawing"
                                         #   adds a library's own bench.  The lanes are the
                                         #   Rust twin and the C backend, checked (`c`) and
                                         #   probed (`cship`, fault checks dropped, @PLN201),
                                         #   the checked hash VALIDATED (bench/README.md
                                         #   § The C lanes).  A REPORT, never a gate
                                         #   Run it, and perf-check, on the benchmark
                                         #   machine (the tester's laptop), never on the
                                         #   shared build box: it times the others' builds too
make perf-check [ARGS="--only 16,17"]     # ONCE PER ARC, IN THE BACKGROUND, never a foreground
                                         #   wait — a commit needs the matrix, the pins, clippy
                                         #   and one targeted A/B on its own row; CI_BUDGET.md
                                         #   § What a compiler change needs.  It measures the
                                         #   lanes the census says the change touched (or
                                         #   ARGS' lanes) and compares each routine's ratio to
                                         #   Rust with this machine's last committed row
                                         #   (bench/portal/results/<host>.tsv); a move ≥ 15 %
                                         #   is listed, a slowdown exits 1.  `--record` makes
                                         #   the run the new baseline — commit it with the
                                         #   change, that file IS the trend history
make perf-trend [ARGS="--routine ease"]   # how each routine MOVED over the committed portal
                                         #   history: the movers between their last two
                                         #   measurements, or one routine's whole series with
                                         #   the commits each point sits between (the bisect
                                         #   range).  A report; ratios compare within one
                                         #   machine only
make perf-local [ARGS="13/split"]        # every measurement THIS checkout took — each stats.py
                                         #   run, full or partial, per routine, tagged by
                                         #   --subject; hand prices via `local.py add`.  Local,
                                         #   never committed — bench/README.md § Local results
python3 bench/stats.py                   # C vs the Rust reference per bench routine, as
                                         #   STATISTICS: --n calibrated per lane, a warm-up
                                         #   round dropped, 7 interleaved samples pinned to the
                                         #   fastest core, the ratio with its RANGE and an
                                         #   ok / OVER / unclear verdict (the C ship lane's)
                                         #   against --bar (2.0);
                                         #   hashes must agree across lanes.  `--tsv` keeps a
                                         #   run to diff against the next — bench/README.md
make interp-gap [ARGS="--only 14"]       # INTERPRETER vs NATIVE per bench routine: the
                                         #   ratio, what the interpreter executes (ops by
                                         #   family, bytes copied) and the native-only
                                         #   rewrites in those functions — the candidates to
                                         #   move into the IR phase.  A report, by hand
                                         #   (bench/README.md § Interpreter against native)
make ops-census                          # which bytecode operators anything still EMITS:
                                         #   live / unexercised (src/ names it, no program
                                         #   emits it — a test gap or a leftover reader) / orphan (nothing emits it and
                                         #   nothing in src/ names it — a retirement CANDIDATE,
                                         #   never a verdict).  A grep cannot answer this: the
                                         #   parser COMPUTES most operator names, so `OpEqText`
                                         #   is emitted by every text `==` and appears nowhere
                                         #   in src/.  A REPORT, read per release — RELEASE.md
make profile ARGS="--interpret p.loft"   # which loft FN/LINE/PATH burns the time; PROFILE_FLAGS=
                                         #   "--mem" heap by loft line at the PEAK, "--paths" the
                                         #   paths that reached each allocation, "--engine" perf
                                         #   over loft's own Rust.  `make profile-corpus` checks
                                         #   the instruments against known answers — PERFORMANCE.md
make thirdparty                          # third-party code loft + every published library ship,
                                         #   link or build in: undeclared code, upstream drift,
                                         #   unreviewed advisories (NVD, OSV, GitHub) — THIRDPARTY.md
make index ; ./scripts/idx tag:@P259     # rebuild + query the tracker index (prefer over grep -rn)
make work                                # the open issues that are PICK-UP work: minus
                                         #   `fixed-pending-merge` (fix landed, awaiting merge)
                                         #   and `status:planned` (fix path is a PLAN, measured
                                         #   there).  START HERE to find the next task, and use
                                         #   `ARGS=--count` for the scalar.  A failed query is
                                         #   exit 2, never an empty list — ISSUE_TRACKING.md.
                                         #   This checkout's own claims with no fix pushed are
                                         #   listed below it: they come FIRST
scripts/issue_rules.py [--issue N]       # the open issues per formal rule and chapter; with N the
                                         #   set to look at before curing N — ISSUE_TRACKING.md
make disk-headroom                       # ROOM FOR A GATE: every gate runs this first; by hand
                                         #   when a build says `No space left on device`.  This
                                         #   checkout's scratch only, never a sibling's live run
make janitor-install                     # once per box: installs loft-disk-janitor +
                                         #   loft-sweep-target, wires Claude Code and Antigravity
                                         #   (agy) hooks (including an ENOSPC PreInvocation
                                         #   circuit breaker), and enables a 15-min systemd user
                                         #   timer — sweeps superseded/idle Cargo 1.100+ units
                                         #   under .cargo-lock, ~/.loft caches, and git-ignored
                                         #   scratch older than 3 days (scripts/janitor_keep.txt
                                         #   opts paths out; `scripts/disk_janitor.sh --dry-run`
                                         #   shows what would go); under 100 GB free it clears
                                         #   build output of every checkout and session until
                                         #   300 GB are — RUN_BOUNDS.md
make sweep-scratch                       # reclaim loft's temp scratch (dead-process native
                                         #   artefacts, aged test caches, old agent sessions);
                                         #   `df -h /` before a gate — a full disk fails the
                                         #   NATIVE corpus with a code-shaped message
scripts/join.py run [SRC …]              # JOIN sibling branches: survey what this tree lacks
                                         #   (by content, not ancestry), pick source by source,
                                         #   re-derive every artefact in scripts/derived_
                                         #   artefacts.json, verify — stops at each decision.
                                         #   Steps one by one: survey/apply/rederive/verify/
                                         #   guards — JOINING.md § The script
scripts/derive-ci.sh                     # the PURE derived artefacts (compiled stdlib, surface,
                                         #   browser bundle, doc pages, …) regenerated ON A
                                         #   RUNNER and committed back; ratchets stay local —
                                         #   JOINING.md § Derived artefacts on a runner
scripts/pr_push.py <PR>                  # the ONE way to push the next branch to an open PR:
                                         #   refuses while its run is in flight or without a
                                         #   fast-forward; runs `after.py fix --pr` (the PR-only
                                         #   checks) first; `--dry-run` · `--watch` —
                                         #   DEVELOPMENT.md § The PR cycle
scripts/pr_watch.py <PR>                 # a PR run's reds AS THEY END: run it in the background;
                                         #   it exits on each new red job (log saved under
                                         #   .git/loft-pr-watch/), at the run's end and its
                                         #   deadline; first call lists main's red nightlies.
                                         #   `--once` one look · `--sha` a probe's commit —
                                         #   DEVELOPMENT.md § The PR cycle
make view                                # branch-aware doc/code viewer; binds LOOPBACK,
                                         #   LOFT_VIEW_PORT (default 8765).  Remote:
                                         #   ssh -N -L 8765:127.0.0.1:8765 <host>
```
