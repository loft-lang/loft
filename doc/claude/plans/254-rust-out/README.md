<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 254 — Rust out of the loft repository

## Status

Open, `status:next` on [@PLN254](https://github.com/loft-lang/plans/issues/254).  This page is a
plan and a measurement: no Rust file is removed by it.  It is the ruling that the Rust
implementation leaves this repository, and the work [@PLN91](../91-self-host/README.md) does not
list for that.

**It waits for [@PLN253](../253-cycle-member-alone/README.md)** (R11): every loft file compiles on
its own first.  Until then only what measures goes on (R13): the readiness table, the reports
behind it, and the ledgers of P3 and P3b.

**It has two thresholds, not one.**  At [the switch](#the-switch--loft-in-loft-decides-the-rust-runs-beside-it)
loft in loft becomes the check that decides, with the Rust still here; what stands before it is
speed.  At the cut (P7) the Rust leaves; what stands before that is the checks written in Rust.

## Goal

This repository holds no Rust and `loft` is built from its own sources through the committed C
seed with a C compiler alone; every Rust file lives, with its history, in a project of its own.

## Goals, each with its check

A goal is met when its check reads as stated, never when it is declared.

| # | Goal | The check |
|---|---|---|
| G1 | **No Rust in this repository.** | `git ls-files '*.rs' 'Cargo.toml' 'Cargo.lock' 'rust-toolchain.toml'` prints nothing; no workflow, Makefile line or script names `cargo` or `rustc`.  A guard pins both counts at 0. |
| G2 | **loft builds itself.** | The seed-built toolchain compiles its own sources and the C it writes equals the C it was built from, per unit ([toolchain-seed.md](../91-self-host/toolchain-seed.md) P5). |
| G3 | **One executable.** | `loft` is the binary built from `selfhost/front/loft.loft`; the seed holds no Python and no shell wrapper between the command line and the stages. |
| G4 | **The oracle stays in the tree.** | The interpreter written in loft is what the C backend's answers are compared with, on every program of the corpus and the suite. |
| G5 | **Every check that guards the tree still runs.** | The ledger of P3 has a row for each of the 484 `tests/*.rs` files and for each script of [rust-tied-scripts.tsv](rust-tied-scripts.tsv), and none reads `undecided`. |
| G6 | **The Rust project stands on its own.** | The new repository is this one whole at the cut tag (R4): `cargo build --release` and its test suite are green there, and every path the cut deletes here exists there. |
| G7 | **The performance reference is C, built by the loft lane's compiler.** | Each `bench/*/bench.c` prints the hash its `bench.rs` printed; `bench/stats.py` has a `cref` lane built with the compiler and flags of the `cship` lane, and no `rust` lane (R5). |
| G9 | **No Rust in the libraries.** | In each of the eight `loft-libs-*` repositories `git ls-files '*.rs' 'Cargo.toml'` prints nothing (R10). |
| G10 | **No property is lost with a test inside `src/`.** | The ledger of P3b has a row for each `#[test]` that `probes/src_tests.py --list` prints: `covered` with the test that covers it, `made` with the one written for it, or `leaves` with the reason. |
| G8 | **No port comment names a Rust file.** | [@PLN246](../246-port-rule-citations/README.md)'s `selfhost/citations/rs_names.pin` reads 0 and its `owed.pin` reads 0 or each remaining line names its issue. |

## The switch — loft in loft decides, the Rust runs beside it

After the switch a program is right when loft in loft answers as the rules say.  The Rust still
runs on the same programs; where the two differ the rule decides, not the Rust.

| # | What must hold first | The check | Now |
|---|---|---|---|
| S1 | **Each file compiles on its own**, in any order, a `use` cycle included, by default | @PLN253: a file alone gives the bytes of the whole build, for `lil_elab`, `lil_middle`, `lil_vm` and `cgen` | Rust built each of 79 elaborator files alone; with two switches on 71 are equal, 6 differ in a number in a comment, 2 in a body.  The loft twin equals Rust on a cycle of three files; its whole build of the elaborator is not measured to the end |
| S2 | **The emitted C is equal, byte for byte** (R12): Rust and loft in loft, whole and per file | `scripts/emit_compare.py` over the corpus: 0 functions differ, nothing normalised away | The form `--emit-c` writes: 6 of 7 programs of `tests/docs` the same bytes on `7cac6b8cb6`, one differs in 4 functions; the corpus is not measured.  The forms of a run and of `--ship`: [below](#the-three-forms-of-the-c) |
| S2b | **A whole program is equal in each build** (R15): development (`--native`), `--production` and `--ship` | `routing` (no library, number kernels), then `crawler` (the largest, with its libraries): the C of both compilers the same bytes in the three builds, and the program built from loft in loft's C passes the program's own tests | Not measured |
| S3 | **Answers are compared in full**: printed text, stores left, diagnostics, for every program | `lil_check.py` over the corpus, with those three in its verdict | The exit is compared everywhere, the text not for 339 programs that print; a store left by a compiled program is a warning; diagnostics only where an annotation asks.  For 1,394 plain programs with a `main` the compiled half runs `cgen` on the image of the Rust front end, so its `pass` says nothing of `lil_elab` and `lil_middle` |
| S4 | **A test's switch works in the port** | Per `LOFT_*` switch on an `@ARMED` line a program that must FAIL with it on, through both halves | 110 programs name one; 14 use a switch the port names nowhere; for the rest a name in the source is no proof |
| S5 | **The rule against run-time deciders is guarded on the port** | `scripts/runtime_lifetime.py` counts `selfhost/src` and `lib/loft_*` too | It reads `src` and `default` |
| S6 | **Loft in loft is fast enough** | Its time against Rust per step and program, the largest gap first | On those 8 programs 18.4 times Rust's processor time (tools at `-O1`, Rust in full), 54 times on 720 lines.  The bound is an open question below |
| S7 | **The port reports a use after free and a double free** (R21): its interpreter at run time, its lifetime report at compile time | [PORT_WORK.md](PORT_WORK.md) Part 2, and Part 9's planted fault found where the Rust finds it | The lifetime report finds the planted fault at all 40 places the Rust's does, and at no other.  At run time both are reported, by its interpreter and by its C: of 40 places with the fault planted each answers as the Rust does there |

### Where the port's time goes

Measured for S6 on 2026-12-25, one container, the tools at `-O1`.  Thirteen programs of
`tests/scripts` with a `main` took 15.2 times the Rust's processor time.  An empty program takes
8.7 times: 1.4 seconds against 0.16, so a small program pays for the start.

| Program | Elaborator | Middle | Interpreter |
|---|---|---|---|
| empty | 0.47 s | 0.57 s | 0.24 s |
| 108 lines | 1.05 s | 1.61 s | 0.57 s |
| 419 lines | 1.85 s | 2.52 s | 0.55 s |

On the empty program 46% of the elaborator's instructions and 48% of the middle's are in the
functions that copy a record (`loft_copy_claims*`, `loft_copy_bytes`), before the stores made and
freed for the copies.  One place to look first: `children` (`selfhost/src/scope_fn.loft:646`),
which answers a node's children as a new vector and is called by the walks of many passes.
It copies the whole subtree at each level: a chain of `else if` takes the middle 1.6 s at 25 branches,
5.5 s at 100 and 22.6 s at 200; the Rust runs the last in 0.5 s, start to end.

Under `LOFT_STRICT_STORES` the interpreter checks at every instruction that frees or reads a store:
a program that builds a large tree took over 100 s against 7 s.  That is the price of the check, paid
only where it is asked for.

In CI three green runs of `loft-in-loft` took 56, 59 and 82 minutes, 20 to 24 of them for building
the tools; three green runs of `ci.yml` took 38, 47 and 66.

### The three forms of the C

Equal C (S2) holds for each form Rust writes.  `--production` sets `LOFT_PRODUCTION`, under which
the parser leaves out the marks against a second drop; it is compared as a build of its own (S2b).  Read from the sources and tried on four programs
of `tests/docs`; `--lean` gave the text of `--emit-c` in all four.

| Form | What sets it apart in Rust | What loft in loft lacks |
|---|---|---|
| `--emit-c`, a closed program | — | The list of causes.  The first: `calls_undeclared` (`selfhost/src/el_def_fields.loft`) takes a method called in a default (`end: integer = len(t)`) for undeclared and writes a function for it |
| A run (`--native`): open, since it can be reloaded while it runs | The rewrites over the whole program are off: small functions stay calls, records go by reference | A way to ask the check tools for it; the scope passes and the C writer read `open_world` already |
| `--ship`: closed, plus five things | Assertions without an effect and the calls that only assert are removed (`src/parser/ship_assertions.rs`); so are the checks of `#bound` and `#decreases`; no marks against a second drop; no bound on call depth; functions stay whole | Nothing known: `selfhost/src/el_ship_assertions.loft` removes the assertions, and `LOFT_SHIP` sets the rest.  `scripts/emit_compare.py --form ship` compares it, on `integration-ready` over a sample and the programs in `selfhost/compare/ship` |

The state per line is the readiness table of `scripts/ready_overview.py --without-rust`; a line nobody measured
reads "not measured".  Making loft in loft a required check of `main` is the owner's own step and
no part of this work.

## Effort + design

- **Effort:** VH.  P1, P3 and P5L carry it; the cut itself (P7) is S.
- **Design:** ~ — the goals, the order and the checks are fixed; P3's ledger and P4's parts are
  cut once they are counted.

## Measured

The Rust counts and the cargo row are `rust-left.pin` on `tuxedo-merger` @ `61df71c2`; the other
rows are as first measured on `tuxedo-porter` @ `d087a69`.  The Rust still grows: since the first
count 31 files, 14,236 lines of `src/`, four test files, two workflows and five scripts that call
a Rust tool, each of them a check or a tool of the work towards the switch.

| What | Count |
|---|---|
| Rust in `src/` | 715,152 lines — the parser 176 k, the scope pass 60 k, the C writer 46 k, the stores 40 k, the decisions 37 k |
| Rust in `tests/` | 227,324 lines in 484 files; 4,947 `#[test]` there and 1,475 in `src/` |
| Other Rust | `loft-ffi`, `loft-ffi-build`, `loft-ffi-macros`, `plugin-api`, `fuzz`, `wasm-sync` (3,293 lines); 23 `bench/*/bench.rs` (5,436 lines, `std` only) |
| loft | `selfhost/` 294,504 lines, `lib/` 125,046, `tools/` 18,488 |
| The C runtime | `src/c/` 95,318 lines of `.h` and `.c`: C already, it stays |
| loft-in-loft holdouts | 0 (`MAX_LIL_FAILS`); the attic list 2 |
| Tests inside `src/` | 1,480 on `a214a43c2b` (`probes/src_tests.py`): 1,048 call Rust functions only, 432 hold a loft program |
| The toolchain seed | P0–P7 all open |
| The gate's `cli` tool | a shell script over `selfhost/bench/lil_loft.py` and four stage binaries |
| The driver in loft | twelve `lil_*.loft` modules, 8,175 lines, against `src/main.rs` (12.8 k), the REPL (5.8 k) and the registry (about 10 k) |
| `#rust` bodies | 388 in `default/*.loft`, 4 in `lib/` |
| cargo in the build | 27 of 39 workflows; 151 Makefile lines; 93 Python and shell scripts call a Rust tool, 111 scripts under `scripts`, `tools`, `selfhost` and `bench` name `cargo` or `target/release` |
| @PLN246 | 0 port comment lines name a `.rs` file (514 at the start); 147 register lines read "the port owes it" (231), 11 of them @PLN253's own work in flight; 0 citations left to judge |

The counts above are a reading on that day; [POSITIONS.md](POSITIONS.md) is the live one.
What it shows that the table does not: the holdout list compares answers, and the surveys
that compare a layer byte for byte — the gate @PLN91's port method asks for — have baselines
written against older suite commits, reading 2,222 of 2,987 programs for the elaborator's IR
and 129 of 2,282 for the scope pass.  Whether those are the position or only stale is not
known until they are run again; "parity" in this plan means the answers agree.

Two timings, 4 cores, cold, taken on `ab954c5`: the stage tools build from the Rust `loft` in 41 minutes; the
loft-written front end, built at the checked tier, was 16 minutes and 2.1 GB into its own C
generator's source when the run was stopped — not a refusal and not a pass.

## What @PLN91 covers, and what it does not

@PLN91 is enough for the compiler: the front end, the bytecode writer, the runner and the C
generator, each under a byte-equal gate, with the seed and the fixpoint designed in
[toolchain-seed.md](../91-self-host/toolchain-seed.md).  It was written for another end:
[main-switch.md](../91-self-host/main-switch.md) defines the switch as the loft-built binary
shipping while the Rust stays live beside it, and its stage 6 takes the Rust out "when the
ledger says so, not at a date".  For the goal above it lacks:

1. **The ruling.**  R1 below replaces the ledger as what decides stage 6.
2. **The Rust tests.**  Strand 11 names `tests/selfhost.rs` and `compare.py`; the other 479
   files have no plan, and `tests/doc_hygiene.rs` holds the ratchets every plan rests on.
3. **The host tools with no counterpart in loft:** the language server and the debug adapter
   (`src/bin/loft-lsp.rs`, `loft-dap.rs`), `gendoc`, `loft-keygen`, `loft-components`, and the
   playground and gallery, which are the Rust interpreter built by `wasm-pack`.
4. **The performance reference**, which is `rustc -O` by definition (@C136).
5. **The build around the compiler:** the workflows, the Makefile, the scripts.
6. **The cut:** where the Rust goes and how its history goes with it.
7. **Its own position tables,** which predate parity: [README.md § Status](../91-self-host/README.md#status)
   and [rust-free-build.md § Where it stands](../91-self-host/rust-free-build.md#where-it-stands)
   read 718 of 1,825 programs, the IR passes not ported and the C generator not started.

## Sub-arcs

| Item | What it builds | Verify — what goes red if it is done wrong | Status |
|---|---|---|---|
| **P0 — the positions** | [POSITIONS.md](POSITIONS.md), written by `scripts/rust_left` (a loft script; `make rust-left`): the Rust by directory, the Cargo files, the workflows, Makefile lines and scripts that name a Rust tool, the `#rust` bodies, and the loft-in-loft surveys' baselines with the suite commit each was written against.  The counts are pinned in [rust-left.pin](rust-left.pin).  Held from today, so they only fall: the crates, the performance twins, the Cargo files, the workflows and scripts calling a Rust tool, @PLN246's `.rs` names.  Reported until the fixpoint and held from then: the Rust of `src/` and `tests/`, the Makefile's lines, the `#rust` bodies — the Rust still follows every language change.  @PLN91's pages point at the page instead of carrying counts. | A planted `Cargo.toml` fails `rust_left check`; a planted `src/*.rs` is reported and passes; a count that fell asks for its pin to be lowered — each run by hand on this branch. | Built.  Owed, on a local checkout: `make rust-left` called from `make ci`; the four survey baselines run again, since every one was written against a suite commit that is no longer the pin. |
| **P1 — loft builds itself** | [toolchain-seed.md](../91-self-host/toolchain-seed.md) P0–P6, unchanged.  Its P0 probe decides the size of the rest: what the front end and the generator refuse on their own five sources, and how long they take. | The fixpoint: C(S2) = C(S1) per unit.  A build over the 2-minute bar of PERFORMANCE.md is a red of this phase, not a later one — after the cut it is the edit loop. |In-flight — the porter: the toolchain's own sources through the loft front end and generator |
| **P2 — one executable** | [cli-driver.md](../91-self-host/cli-driver.md) steps 1–14, each subcommand diffed against the Rust tool on the same input; the seed's `loft` is `selfhost/front/loft.loft`. | Per subcommand, the output and the exit code equal the Rust tool's over its test inputs; `lil_loft.py` and `lil_front_driver.py` are deleted and the loft-in-loft gate still reads 0. | Open |
| **P3 — the Rust tests and the scripts tied to Rust** | **The equivalence pass (R9).**  A ledger, one row per `tests/*.rs` file and per test in it, naming its `.loft` equivalent: a suite cell or a `.loft` test that fails on the defect the Rust test catches.  Where there is none, one is created — as a suite cell under its `@FR-` rule, passing `lil_check.py` — and only then is the row closed.  A test of a Rust type or function has no equivalent to make: its row reads `leaves`, with the formal rule it stood for or `none`.  A test that reads the compiler's output (emitted C, a census, a dump) has its equivalent in the same output of the loft toolchain over the same program.  The scripts that call `cargo` or `rustc` or read `.rs` files (164 of @PLN179's 512, 124 of them a gate, a CI caller or a hook: [rust-tied-scripts.tsv](rust-tied-scripts.tsv)) get the same ledger — **retarget** (reads the port, calls the loft binary), or **leaves** (its subject is Rust alone: clippy, the crate layers) — and the retargeted ones are @PLN179's first tranche (R6). | An equivalent is accepted when it goes red where the Rust test does: under the `LOFT_NO_*` switch or the planted defect that turns the Rust test red (`make falsify`).  A pair that is not shown red together stays `unverified`; the counts of `unverified` and `undecided` rows are pinned and only fall. | Ledger built, no row closed.  [test-ledger.tsv](test-ledger.tsv) (480 files) and [test-ledger-tests.tsv](test-ledger-tests.tsv) (4,071 tests), written by `probes/test_ledger.py`: a FIRST classing from each file's text, with the `.loft` tests naming the same rule or issue as candidates (5,164 read: this tree and the suite at its pin).  By file: 26 wrappers (67 tests), 96 with a candidate (1,952), 110 owed (681), 187 output (913), 9 script (102), 30 host tools (300), 22 leaving (56).  Per test inside the files holding loft source: 481 name a rule or issue a `.loft` test names, 2,152 name none — a file's header cites the rule, its tests mostly do not, so the pass reads a file at a time.  The classing is by pattern and a sample of 14 files showed about 3 doubtful (a pin on emitted output read as a candidate, and the reverse): the class is where a row is looked at first, and the verdict goes into `test-ledger-closed.tsv` by hand, which the probe reads back.  Next: the 26 wrappers through `make falsify`, on a local checkout.  **Scripts:** [script-verdicts.tsv](script-verdicts.tsv) gives all 164 a verdict by pattern, and the 44 gate-level ones that read Rust sources a verdict by READING them ([script-verdicts-ruled.tsv](script-verdicts-ruled.tsv), which the probe never overwrites): 21 retarget (5 a path change, 13 the extraction rewritten, 3 the check redesigned), 8 only lose their Rust branch, 6 leave, 4 follow the test runner, 3 need only the binary, 2 only name Rust.  What the reading found is listed under [What the scripts need first](#what-the-scripts-need-first). |
| **P3b — the tests inside `src/`** | A ledger with a row for each of the 1,480 tests P3's ledger does not read, and for the 245 it classes `leaves`: **covered** by a named `.loft` test or suite cell; **made**, where the property still has to hold in the port or the C runtime and nothing asserts it, so a test is written; or **leaves**, where the subject is Rust alone, with the reason.  The property is written down before the verdict: such a test has no counterpart to look up.  Stores and data first (180 of the 1,048 that call Rust functions only: `src/database`, `store.rs`, `data.rs`), since a fault missed there is silent; then the registry and installing; the lexer, parser and variables; the rest. | A `covered` or `made` row is accepted when that test goes red on the defect the Rust test catches.  A row without a verdict is counted, and the count only falls. | All 1,480 judged: 352 covered, 839 made, 289 leave; shown on a defect only where the row's note says so.  The ledger is reading and may start now (R13); the tests follow in small lots |
| **P4 — the host tools** | The language server and debug adapter as loft programs over `lil_intel` and the `--rpc` engine; `gendoc` in loft; the playground from the loft interpreter's C through clang's wasm target, as `--html` pages are built; `loft-keygen` and the registry's signature check; Android through the NDK's clang (@PLN203 C6).  `loft-ffi`, `plugin-api` and the cdylib loader are not ported: they leave. | Each tool diffed against the Rust tool's output on recorded sessions; the playground runs `tests/docs/*.loft` with the answers the page shows today. | Open |
| **P5 — the reference in C** | `bench.c` beside each of the 23 `bench.rs` here: the same op, the same row format, the same hash, written as a C programmer would write it (an open-addressing table where `HashMap` stood, `pthread` where `std::thread` did) and built with the compiler and flags of the loft lane (R5).  `run_bench.sh`, `stats.py` and the portal read the `cref` lane.  While both twins exist every routine's ratio is recorded against both, and @C136's bar is restated from that table in one commit with the baselines. | `stats.py` fails a row whose hash differs from the Rust twin's while both exist; the table of both ratios per routine names every routine that changes side of the bar. | Built, table owed.  `bench/cref.h` and 23 `bench.c` (6,474 lines): each prints its Rust twin's hash on every row and the same sink at two repetition counts, compiles without warnings under gcc and clang, and is clean under ASan+UBSan.  `stats.py --lanes rust,cref,c,cship` prints `cship/cref` and `cref/rust` per routine; the verdict stays on the Rust twin.  Owed: the table, taken on the owner's machine, and from it the number (open question 2).  To review with the table: where a C programmer does less work than the Rust twin did — one reused buffer for a text per item (`char_roundtrip`, `par_text`, `panel_build`), a fixed table for a hash map (`lru_mixed`) — the C twin runs at 0.15 to 0.4 of the Rust one, and the row is that much harder on loft. |
| **P5L — the library sweep** | A sweep of its own over the eight `loft-libs-*` repositories, after P5 has set the form of a C twin (R10): the 39 library `bench.rs` (22,420 lines, `std` only) each become a `bench.c`, in the order the portal weighs them, and the Rust twin is deleted in the same change; `loft-libs-net/plugin_runtime`'s two crates are removed, their failure cases (`security_gate.rs`, `limits.rs`) first written into its DESIGN.md as the cases a loader must refuse. | Per package: the `bench.c` prints the hash its `bench.rs` printed, checked before the Rust twin is deleted; G9's command per repository. | Open |
| **P6 — the build without cargo** | The PR gate, the nightlies and the release build from the seed; `library-ci-reusable.yml`, which every library repository calls at `@main`, and `loft-libs-graphics`'s `browser.yml` and `sanitize.yml`, which build loft with cargo themselves, switched before the cut (R7); `make` targets and scripts call the loft binary; the 388 `#rust` bodies and their parser line go. | One full release cycle in which no job installed a Rust toolchain. | Open |
| **P7 — the cut** | The Rust project is this repository mirrored whole at the cut tag, history included, nothing filtered (R4), as R22 orders it.  Then one commit here deletes the Rust paths (`src/**/*.rs`, `tests/**/*.rs`, the crates, `fuzz`, the Cargo files) and moves `src/c/` to a path that no longer says `src`. | G1 and G6 together: every path the deleting commit removes exists in the mirror at the tag, and both builds are green at their tags. | Open |

## What the wrapper tests need first

The 26 files that only run `.loft` files were read test by test, as the cheap end of the
ledger ([test-ledger-closed.tsv](test-ledger-closed.tsv)).  Of their 66 tests 12 close as
they stand, 31 need something the `.loft` file or its runner does not have, 11 read the
compiler's output and belong with that class, 9 test a host tool and 3 leave.  A closed row
here says the `.loft` file carries every assertion the Rust test makes and passes on the port;
that it fails on the defect is shown on a build with the defect, on a local checkout.

What the 31 wait on is a short list, and each item is a feature of the test runner or of the
port, built once:

| Needed | Tests | Note |
|---|---|---|
| A run under a switch or with an environment, named in the file's header | 14 | `@ARMED` says it; the port's interpreter does not read most of the switches (`LOFT_STRICT_STORES`, `LOFT_HEADROOM_VERIFY`, the strict-index pair), so such a run passes without being armed.  Four of the 14 are the two lint corpora, which are not in a test directory |
| A run that must FAIL under a switch | 2 | The control that shows a guard bites; no annotation says it |
| An expected-output companion, or asserts in the program | 3 | The programs only print: the Rust wrapper is their whole oracle.  Two also want the `--ship` tier, where alone the value-record defect showed |
| Warnings denied for the file | 1 | The defect is a warning that must not fire |
| A fresh-process run | 1 | One process per file |
| A leak guard that counts text buffers | 5 | The store leak guard does not; the port does not read `LOFT_TEXT_TIMELINE` |
| The same file run several ways | 5 | As built, with a rewrite off, under a verifier |

The 31 tests, file by file under the feature each waits on, are in
[runner-handoff.md](runner-handoff.md), written for the port's builder.

Two corpora the wrappers run sit under `doc/claude/plans/`, where no runner looks, and
`tests/c_tail/exits.loft` is refused by the port probed here.

## What a sample of the candidate class says

Before reading the 96 files where a `.loft` test cites the same rule or issue, 40 of their
1,952 tests were drawn at random and judged one by one
([test-ledger-sample.tsv](test-ledger-sample.tsv)): 24 the ledger calls candidate, 16 it calls
owed.

| Verdict | Of 40 | Scaled to the class |
|---|---|---|
| Closed — a `.loft` test has the same program shape and asserts the same outcome | 5 | about 240 |
| Partial — the cell under the same rule exists and lacks this test's case | 13 | about 480 |
| Owed — nothing asserts it | 7 | about 280 |
| Reads the compiler's output | 6 | about 340 |
| Tests a host tool | 8 | about 590 |
| Leaves | 1 | about 20 |

Forty tests give the shape, not the count.  What the sample settles:

- **The class is not mostly closable.**  One test in eight has its equivalent, and two of
  the five closed ones only by coverage that happens to contain the construct.
- **The ledger's guess per test predicts nothing.**  Its first candidate was the real
  equivalent in 1 of the 24 rows it offered one for, and 2 of the 5 closed tests were ones it
  called owed.  A shared rule tag finds the right cell and the wrong case.
- **Nearly half are not language tests.**  14 of 40 read tool output or test a host tool,
  in files the ledger classes by their majority.
- **A partial is one position on an axis**: the vector element where the cell has the field
  and the tuple, two view bases where it has one, the 4-byte character.  That is a case
  added to an existing cell, not a new one.
- **What no `.loft` test can say today**: that a warning is absent or stands at a column,
  what `--production` logs, a `main` that returns a text.  Some `.loft` files the Rust tests
  drive assert nothing themselves: the Rust test is the oracle.  And the suite's attic, which
  the ledger does not search, holds two of the five equivalents.

So the pass over this class is read as the Rust test first, then the cell: the ledger's
candidates are not a list to tick off.

## The ledger by test

A file's class is its majority, and the two readings above found a fifth to a half of the
tests in a file outside it.  `test_ledger.py` therefore classes each test again, from its own
body and the helpers of the file it calls, and `test-ledger-tests.tsv` carries that class.

| A test's class | Tests | What closes it |
|---|---|---|
| language — a loft program and the answer or refusal it must give | 1,772 | A suite cell: found, extended by a case, or written |
| wrapper — runs a `.loft` file that exists | 477 | The file, once the runner can arm it as the wrapper does |
| output — reads what the compiler prints | 738 | The same output of the loft toolchain (waits on P2) |
| host — a host tool, the command line, the harness | 786 | Moves with that tool's port (P4) |
| script — runs a script or reads the tree | 83 | The ledger of scripts (R6) |
| leaves — a Rust type or function | 245 | Nothing to make |

So 2,249 of the 4,101 tests want a `.loft` equivalent, where the classes of the files said
2,727; 303 of the language tests have a `.loft` test naming their rule or issue.  The
language tests sit in every class of file: 1,189 in the candidate files, 325 in the owed
ones, 253 in files that mostly read output.

Against the 106 tests judged by hand the per-test class agrees for 77, and for 84 on the
split that sizes the work (wants an equivalent, reads output, host or leaves); the class of
the file agreed for 43.  Its errors lean one way: of the 21 hand-judged output tests it calls
9 language or wrapper.  It sizes the pass and orders it; the verdict on a test is still its
row in `test-ledger-closed.tsv`.

## What the output tests read

The tests the ledger classes output, by the output each names (715 when this was counted,
738 on the tree since):

| Output | Tests | The port's source names it |
|---|---|---|
| A trace or dump switch (`LOFT_TRACE_*` and the like) | 262 | 126 yes (93 of them one switch, the destination trace); 21 in the C runtime only; 115 nowhere, over some 35 switches of one to seven tests each |
| The `introspect` report | 140 | yes |
| The per-file build: units, headers, their traces | 118 | yes |
| A dump, a golden file, a census | 102 | — |
| The emitted C | 93 | the generator is the port's own; `--emit-c` and `--native-emit` are not in its source |

A sample of 36, drawn across the five rows and read one by one
([test-ledger-output-sample.tsv](test-ledger-output-sample.tsv)):

- **A third are not output tests** (12 of 36): five host tests, four language tests run
  under a switch or a second build, two that become behaviour tests, one Rust unit test.
  All 7 drawn from the dump row and 3 of the 5 per-file ones were of this kind — those two
  rows are the classifier's weak names — against 2 of the 24 from the other three rows.  Read
  that way the class holds about 500 tests.
- **What an output test is for**: 16 of the 24 real ones show a rewrite fired, or did not,
  where the program answers the same either way; 4 pin the shape of emitted code; 3 read a
  report that is the product; 1 stands in for behaviour.
- **Two thirds carry over as they are**: 16 of 24 are the same check on the port's output,
  most with only a switch name or a searched text changed.  The port's `introspect` prints
  the IR in the same form, and one trace matches to the line.
- **The usual gap is a switch, not an output**: where the port lacks something it is more
  often the `LOFT_NO_*` switch that turns a rewrite off than the text the test reads.  A test
  that only wants a marker absent under its switch passes on a port that never writes the
  marker: two of the sample are that.
- **7 of 24 need the port to print something new**: five a trace line or a verdict each,
  two a whole report (a drop-copy census, the `--report-copies` classes).

All of it is read from the sources; no test was run against the port.  So this class does not
wait on a design: it waits on the one executable (P2) for the flags, and on a list of
switches and trace lines that the sample puts at roughly a third of its tests.

## The tests inside `src/` — stores and data first

`probes/src_tests.py --ledger` writes [src-ledger.tsv](src-ledger.tsv) from the verdicts in
[src-ledger-judged.tsv](src-ledger-judged.tsv).  The first tranche is judged: the 225 tests of
`src/store.rs`, `src/data.rs` and `src/database/`, each with the property it guards written
down first.  Every verdict is a reading of the Rust, the C and the tests; nothing was run.

| Where the property lives once the Rust is gone | Covered | Made | Leaves |
|---|---|---|---|
| The C runtime | 7 | 68 | — |
| The port | 1 | 30 | — |
| A loft program can see it | 52 | 12 | — |
| The Rust alone | — | — | 55 |
| **225** | **60** | **110** | **55** |

- **Half the tranche owes a test, and 71 of those 110 guard against a silent fault**: 48 in
  the C runtime, 17 in the port, 6 a program would show.
- **The C store has one test file that needs no Rust**, `selfhost/crt/tests/store.loft`,
  which claims, writes, reads and frees.  What the allocator does with its free blocks —
  confirming a footer, parking, the carve in place, the indexed scan, growing the tail,
  shrinking — is asserted by the Rust tests alone, and a loft program cannot see where a block
  lies.  About 30 rows wait on one decision: a C harness for `src/c`, or more calls in the
  `crt` shim that test file uses.
- **The C reads and writes a record without a bound.**  `loft_at` and `loft_st_i32` add the
  record number to the buffer and go; the Rust refuses a record number past the store, a
  read one word past the end and both block copies out of bounds.  Five rows are `made` and
  cannot pass before the C has the check, or the plan says it does not want it.
- **The store verifier is only ever asked to accept.**  No test independent of the Rust hands
  it a graph it must reject.
- **20 of the 60 covered rows rest on the suite's attic**, not on a cell under a rule.
- **What leaves is whole mechanisms**: the debugger's journal (11 tests), the layout
  self-check (12), the reverse call index and two definition indexes of `data.rs` (8).

Read in the port and not yet run: no refusal of a function key whose spelling starts with a
digit, which would decode to another name; `#package` reach that folds `..` as text where the
Rust follows a link; a function type always spelled with `-> result` and never with `const`.

### The registry and installing

The second tranche: the 221 tests of `registry*.rs`, `install.rs`, `self_update.rs`,
`manifest.rs`, `lockfile.rs` and `package.rs`.  Read, not run.

| Where the property lives | Tests | Verdict |
|---|---|---|
| Not ported: the tool must still do it, and the port has no counterpart | 128 | made |
| The port has a counterpart | 81 | made; for 57 of them it visibly does something else |
| The C runtime | 4 | made |
| The Rust alone | 8 | leaves |

- **Nothing was covered** when this was read; what Part 5 built since is.  No test that needed no Rust asserted a
  property of the registry,
  the installer, a manifest or a lock file; 141 of the 213 that owe a test guard against a silent fault.
- **The port's command-line tool has the verbs and not the safeguards**: 770 lines of
  `lil_registry.loft` stand where about 10,000 of Rust do.  It checks no signature, resolves
  no version range, reads no advisory, and `self-update` and `audit` answer success without
  doing the work.  So this tranche is the list of what P2 and P4 have to build, each row a
  property with the Rust test that states it; [PORT_WORK.md](PORT_WORK.md) Part 5 has the
  faults that are the port's own and what was checked in its source.
- **The one rule the port carries as the Rust does** is the range match of a lock pin
  (`satisfies`, `semver_cmp` in `el_def_package.loft`), private and untested.
- **The flat `registry.txt` format goes (R16)**: its six tests leave.

### The compiler front

The third tranche: the 197 tests of `src/parser/`, `lexer.rs`, `const_eval.rs`,
`use_analysis.rs`, `src/variables/` and `src/scopes/`.

| Where the property lives | Covered | Made | Leaves |
|---|---|---|---|
| A loft program can see it | 68 | 31 | — |
| The port | 5 | 55 | — |
| The C runtime (its lexer and JSON reader) | — | 9 | — |
| The Rust alone | — | — | 29 |

66 of the 95 `made` guard against a silent fault.  Four programs were run on the fresh
builds of both compilers, in `probes/src-ledger/`; [PORT_WORK.md](PORT_WORK.md) Part 6 has
them.  The rest is read.

- **The port's sandbox admitted what the Rust refuses.**  A sandboxed function with a `while`
  that has no bound, and one that calls itself, ran; the profile's `data_budget`, `max_input_n` and
  `max_string_len` were read and not used.  Both are done since (Part 6), and so are their tests.
- **The C lexer takes three literals the Rust refuses**, and gives another value: `1.12ea`
  is 1.12, a 21-digit integer is 0, an unknown escape is `?`.
- **Two self-checks of the Rust compiler have no port counterpart**: the slot validator and
  the walk that finds a text freed on the way to its own return.  Their 12 tests that must
  fire are `made`, by hand, where the reading said `leaves`: what they hold is a property of
  every compiled program.  The other 15 leave.
- **Three ownership checks of `use_analysis.rs` are not ported** (15 rows, `made`).  R21: they
  stay owed, as tests of the lifetime report.
- **Covered rows lean on few files**: 47 of the 52 closure-cell tests on two.

### The C writer, JSON, file access and the IR readers

The fourth tranche: the 196 tests of `src/c/`, `json.rs`, `src/file_access/` and
`ir_schema.rs`, `ir_read.rs`, `ir_store.rs`.  Read; one program run.

| Where the property lives | Covered | Made | Leaves |
|---|---|---|---|
| The C runtime | 10 | 30 | — |
| The port | 14 | 44 | — |
| A loft program can see it | 7 | 5 | — |
| The Rust alone | — | — | 86 |

39 of the 79 `made` guard against a silent fault.

- **The IR readers leave, 62 of 78**: they translate between the Rust's own graph and store
  records, and in the port the IR is declared once and lives in the store.  What is owed is
  one thing no test does without the Rust: save the compiler's IR as an image, load it, and
  find the annotations there; and refuse an image of another format.
- **The 14 covered rows of the C writer have a runner that leaves.**  Their `.loft` twins in
  `selfhost/tests/` are run by `tests/selfhost.rs` alone.  This is runner work, as in
  [runner-handoff.md](runner-handoff.md).  Splitting a function and splitting into units, 23
  tests, have a faithful port and no test.
- **JSON in C mirrors the Rust function for function and its words are unguarded**: no test
  asserts a message, a byte offset, a column or the caret (12 rows); a bare enum value in
  the lenient dialect, the int64 edges and `\r\n` input are asserted nowhere.
- **A source file named with a backslash is another file to the port** — run on both fresh
  builds: with `weird\name.loft` beside `weird/name.loft` the Rust runs the first and the
  port the second, and says nothing.  The port has no model of a path: containment is a text
  prefix, and what counts as the standard library is decided by two different text rules.
- **Two things leave whose use does not**: the list of TLS sources and their archive, and
  the wide ledger behind `scripts/wide_ledger.py`.  [PORT_WORK.md](PORT_WORK.md) Part 7.

### The rest of the tool

The last two tranches: the 641 tests of the 84 remaining files.  Read; the probes that
were run are named.

- **The security checks of the tool are where the port is thinnest.**  A cached native
  binary is run because it exists, where the Rust refuses one that is group-writable, a link
  or setuid.  `verify-self` walks the manifest and checks no path, no added file and no signed
  index.  Android packaging stops before the APK, so the four tests behind
  `doc/security/2026-11-android-ship-debug-keystore.md` have nothing to guard.  The port's
  `#c` check carries the count of parameters and none of the type refusals.
- **A cache that does not know what it holds.**  The image of the standard library is named
  by the version alone (`lil_cli.loft`), so an edited `default/` answers from the old image;
  a C shim is taken by its date, with no key over its source.
- **Commands that answer without doing the work**: `debug` moves a line number over the
  text, `develop` writes a marker nothing reads, `compat check` prints "compatible",
  `cache prune` empties the live generation too, `--migrate-long` is three text replaces and
  turns `x: longitude` into `x: integeritude`.
- **The C runtime matches the Rust wherever it was read and is guarded almost nowhere**:
  the arena, the hash, vector growth, the memory limit, the paged reader, the engine host's
  seal and admit, the git query's closed vocabulary.  What a loft program cannot see needs a
  test in C.
- **Run and equal**: a subtraction past the smallest integer answers null on the Rust, the
  port's interpreter and its C.

### The whole ledger

All 1,478 tests inside `src/` have a property and a verdict.

| Where the property lives | Covered | Made | of them silent | Leaves |
|---|---|---|---|---|
| The port has a counterpart | 436 | 83 | 22 | — |
| Not ported: the tool must still do it | 68 | 127 | 54 | — |
| The C runtime | 239 | 11 | 8 | — |
| A loft program can see it | 222 | 2 | 1 | 3 |
| The Rust alone | — | — | — | 287 |
| **1,478** | **965** | **223** | **85** | **290** |

- **Of 1,474 tests 242 have nothing beside them yet.**  222 were covered when the ledger was
  read; the rest came with the ports of Parts 5, 6 and 8, and with the tests of the C runtime.
- **Many rows share a test.**  The rows not ported are requirements on features of the tool, and
  fall to P2 and P4 as those are built.  Those of the port and of the C runtime are the real
  count of tests to write, the latter in C (R17).
- **291 rows say the port visibly does something else.**  Five were run and differ
  ([PORT_WORK.md](PORT_WORK.md) Parts 6 and 7), three were run and are equal; the rest are
  read, and Parts 5 and 8 list the gravest.
- **41 of the 222 rows covered at first rest on the suite's attic**, and 14 on a `.loft` test only a
  Rust harness runs.
- **Few rows were shown on a defect.**  The tests in `src/c/tests/` were, each on a fault planted in
  the runtime.  Any other covered row whose note says nothing of it is a reading that a test asserts
  the property, not a test seen to go red.

For the owner:

1. ~~A C test harness for `src/c`, or more calls in the `crt` shim?~~  Ruled: R17, tests in C.
2. ~~Does the port's store-records checker stand for the three checks of
   `use_analysis.rs`?~~  Ruled: R21, yes, on two conditions.
3. ~~What is a backslash in a path the compiler is given?~~  Ruled: R18, an error.
4. ~~Which of the unported features does the tool keep?~~  Ruled: R20, everything the Rust has.

## What the scripts need first

Read from the 44 gate-level scripts; each line is work that precedes a retarget, or a hazard
of the cut itself.

- **Three things the port does not have, that scripts read from the Rust.**  The rewrite
  census (`fired`/`declined`/`admitted`): `reason_census.py`, `rule_tags.py phases --check`
  and the measured half of `rule_phases.py` have nothing to read until the port records its
  rewrites.  The list of published triples (`PUBLISHED_TRIPLES`): `gen-toolchain-entry.py`
  (run by the release workflow) and `check-release-published.py`.  `CONTRACT_VERSION`:
  `check_contract_goldens.sh` and its loft twin.  The two constants move to a file neither
  implementation owns before either script is touched.
- **The registry's trusted keys are Rust source.**  `registry-sign.sh` and
  `registry-heartbeat.sh` read the key bytes from `src/registry_keys.rs` and build
  `loft-keygen` with cargo; C has Ed25519 verification only.  `registry-sign.sh` runs its
  trust check only `if [ -f src/registry_keys.rs ]` and otherwise prints a warning and signs:
  deleting the file turns the check off.  The keys get a home and the check fails without
  them BEFORE P7, whatever else of P4 is done.
- **An owner's hard rule is not guarded on the port today.**  `runtime_lifetime.py` greps
  `src` and `default` only; its patterns match in `selfhost/src` and `lib/loft_*` now.  A
  path change — the first retarget to make.
- **Two ownership and IR audits want more than a new parser.**  `o_proxy_check.py`: the port
  spells the read `len(dep) == 0` at about 60 sites and carries 4 of the `@FR-O-Proxy asks`
  declarations.  `ir_walker_audit.py`: the port's `children()` ends in `_ => []` where the
  Rust walker is exhaustive.  Each is a change to the port as well as to the script.
- **Gates called from Rust tests lose their caller.**  `tests/doc_hygiene.rs`,
  `tests/selfhost.rs`, `tests/slot_matrix.rs` and `tests/extraction_hygiene.rs` start at
  least seven of these scripts; a retargeted gate is given a caller in the Makefile or a
  workflow in the same change.
- **A script that finds no files can read as clean.**  `lint_comments.sh` exits 0 on "no
  source files found".  A retarget makes the empty walk a failure.

## Phase ordering

Four things fix the order: @PLN253 is in before anything here continues (R11), except what
measures (R13); nothing Rust is removed before the fixpoint is green (P1); a phase that needs
neither the fixpoint nor another phase comes first after that; and what the cut would break is
switched before the cut, never at it.  "now" in the table reads: once @PLN253 is in.

| Step | What | Starts when | Why here |
|---|---|---|---|
| **0** | **@PLN253**, and beside it what measures: S2 to S6's reports, the ledger of P3b. | now | Only a file that compiles alone has a time and a memory of its own to work on, and equal C needs no judgement. |
| **0b** | **The switch**: S1 to S7 hold, S2b with them, then loft in loft decides. | S1–S7 | The Rust beside it shows every difference while it can still be asked. |
| **1** | **P0 — the positions and the pins.**  One session. | now | Every later step is read as a count that falls.  Without the pins nobody can say which push moved one, and @PLN91's tables still describe the tree before parity. |
| **1** | **P1's probe — the toolchain's own sources through itself** (in flight, the porter). | now | Its answer sizes P1: what is refused, how long a build takes.  Everything in step 3 waits on P1. |
| **2a** | **P5 — the 23 C twins, the `cref` lane, the table of both ratios.** | now | Needs no fixpoint.  It sets the form P5L copies, and its table is what the open question on @C136's number is ruled from. |
| **2b** | **P3's ledger, then the doubles.**  Every row classed; the 92 files that only run `.loft` files closed first, then the 73 that cite a shared issue, then the 197 with no equivalent in sight. | now | The cheap rows show how well the falsification check works before the costly ones lean on it. |
| **2c** | **R6 — the verdict per script, and the retargets.**  Order 1 of [rust-tied-scripts.tsv](rust-tied-scripts.tsv) first; the audits that keep an owner's rule by reading Rust (`runtime_lifetime.py`, `rule_tags.py`) before any other. | now | A retargeted audit starts guarding the port the day it lands, cut or no cut. |
| **2d** | **@PLN246 P4 — the `.rs` names out of the port's comments.**  Done: 514 lines to 0, and @PLN246's last 15 citations judged (7 carried, 8 registered as owed, `owed.pin` 130 after the lines naming a holdout no longer held were judged again). | now | Comment-only, gated already; after the cut the names point into another repository. |
| **3a** | **P1 to the fixpoint**, then the seed in CI as a second build beside cargo. | the probe is answered | The gate for all removal. |
| **3b** | **P2 — one executable**, a subcommand at a time, in the order CI and a release call them: run and test, `--native`, `install` and the lock file, then the rest. | P1 green | The seed's `loft` must be the driver before anything is switched to it. |
| **3c** | **P3's third class**: the tests that read the compiler's output, against the loft toolchain's output. | P2's run and emit commands | They compare text only the loft driver prints. |
| **3d** | **P4 — the host tools**: the registry's signature check and `loft-keygen`, `gendoc`, the playground, then the language server and debug adapter, then Android. | P2 | Ordered by what a release cannot ship without. |
| **4** | **P5L — the library sweep.** | P5 done | Last use of `rustc` outside this repository's own build; ends before P6 drops the `rust` lane. |
| **5** | **P6 — the build without cargo.**  In shadow first: each job runs on the seed-built binary beside the cargo one and a difference fails the job; then cargo is taken out; then one full release cycle. | 3b–3d and 4 done | The switch is observed before it is relied on. |
| **6** | **P7 — the cut**, at a release tag: the mirror, the archive's build and suite green, then the deleting commit. | G1–G9's checks read as stated | S, once everything above holds. |

Steps 1 and 2 are plans, measurements and C: a cloud session can carry 1 (P0), 2a, the ledgers
of 2b and 2c, and 2d.  Step 3 on is built on a local checkout.

## Rulings

- **R1 — the Rust leaves this repository (owner, 2026-12-24).**  It replaces the ledger of
  [README.md § The double implementation](../91-self-host/README.md#the-double-implementation--while-the-rust-is-here)
  as what decides @PLN91's stage 6: the cut is taken when the goals' checks are green.
- **R2 — the oracle is the interpreter in loft (owner, 2026-12-24).**  The differential check
  of the C backend goes on unchanged with it.  What two implementations of the front end
  caught is caught by the suite's hand-computed cells, cell first, as CLAUDE.md already asks.
- **R3 — the performance twins are C (owner, 2026-12-24).**
- **R5 — the C reference is built by the loft lane's compiler (owner, 2026-12-24).**  The ratio
  then measures loft's C against a programmer's C and nothing else.  Two twins written as a
  probe (gcc 13 `-O3`, the Rust twin `rustc -O` = 1): `fib` 0.62, `word_count` 0.40 with an
  FNV-1a table; under clang 0.90 and 0.43; a table that copies Rust's SipHash 1.58.  The
  reference moves by a different factor per routine, so no single factor restates the bar.
- **R6 — the scripts tied to Rust are @PLN179's first tranche (owner, 2026-12-24).**  Of the
  359 Python and shell scripts outside plan probes, 163 call `cargo`, `rustc`, clippy or rustfmt
  or read `.rs` files, and of the 96 that read only the Rust, 64 are called by the Makefile, a
  workflow or a test.  A script is retargeted BEFORE it is ported: the twin harness compares a
  port with its original on the same input, so the original is first made to read the port and
  call the loft binary, then ported under the twin.  No typed `cargo` library is built for
  @PLN179's T4: those scripts call the loft binary or leave.
- **R10 — every library is without Rust, by a sweep of its own (owner, 2026-12-24).**  The
  sweep ports the libraries' performance twins and removes `plugin_runtime`'s crates (P5L).
  It follows P5, which sets the form of a C twin on the 23 here, and ends before P6 takes the
  `rust` lane out of `stats.py`.  It does not hold the cut in any other way.
- **R7 — the library CI is in this plan (owner, 2026-12-24).**  All eight library repositories
  call this repository's reusable workflow at `@main`, so the cut breaks them the same day;
  that workflow, and `loft-libs-graphics`'s two that build loft with cargo, change in P6.
- **R4 — the Rust project is the whole repository at the cut tag (owner, 2026-12-24).**  Not
  the Rust paths alone: the build reads little outside them, but of the 480 `tests/*.rs`
  files 149 name `scripts/`, 130 `tests/scripts/`, 85 `lib/`, 74 `default/`, 43 `doc/` and 37
  `index/`, so a filtered tree cannot run its suite, and a submodule would put those paths
  under a subdirectory.  The whole tree builds and tests as it does today, and keeps the Rust
  beside the loft sources, the suite and the docs it agreed with.

- **R11 — the single-file compile comes first (owner, 2026-12-25).**  Every loft file compiles on
  its own, a file of a `use` cycle included, before this plan continues.  The compiler takes
  files in any order (`@FR-F-Order`): no code is moved and no `use` line cut to break a cycle.
- **R12 — the emitted C is fully equal (owner, 2026-12-25).**  Between Rust and loft in loft, and
  between a file alone and the whole build.  Equality needs no judgement, so a difference in a
  comment or a number counts.
- **R13 — measuring goes on meanwhile (owner, 2026-12-25).**  Tests and reports that say how ready
  loft in loft is may be added at any time; they remove nothing.
- **R14 — the largest obstacles (owner, 2026-12-25).**  For the switch it is speed: the largest
  gaps between loft in loft and Rust are cured first.  For the removal it is the tests written
  directly in Rust.  A Rust test that only starts loft on a program can be built again.

- **R15 — a larger program proves the switch (owner, 2026-12-25).**  At least one larger program
  is equal in its development, production and ship builds.  The `--ship` tier of loft in loft is
  therefore part of the switch, not of the cut.
- **R16 — the flat `registry.txt` format goes (owner, 2026-12-25).**  It is not ported, and
  it leaves the Rust tool too, before the cut.  Taking it out of the Rust and the tools is the
  owner's side; this plan only stops counting it.  Its six tests leave; choosing a version and
  classing an installed package stay properties of the tool, on the JSON index.
- **R17 — the C runtime is tested in C (owner, 2026-12-25).**  What a loft program cannot see
  of `src/c` — where a block lies, a capacity, a count of fetches — gets a test in C beside
  the runtime, built with the C compiler alone; the runtime is headers, so a test that includes
  one reaches its `static` functions.  They are in `src/c/tests/`: `python3 src/c/tests/run.py`
  builds and runs them in seconds, with the address and undefined-behaviour checkers where the
  compiler has them, and CI runs it as `pr_checks.py c-runtime`.  Behaviour at the runtime's edge
  stays a `.loft` test.
- **R18 — a path is spelled with `/`, and `\` is an error (owner, 2026-12-25).**  On every host,
  on the command line and in a program.  The Windows port turns `/` into the host's separator
  where it calls the host; the Unix path is the one kept fast.  It replaces `@FR-Path-Sep`,
  which takes both separators ([paths.md](../../formal/paths.md)).  Owed: that rule and
  `(Path-Inside)`'s "both separators"; both compilers and `src/c/loft_io.h`; and
  `test_a_backslash_separates` in
  `tests/scripts/a-program-cannot-tell-which-platform-it-runs-on.loft`, which asserts the
  opposite.
- **R19 — a second spelling is looked for only where a name is created (owner, 2026-12-25).**
  On a host whose file system keeps case apart, a read of `B.txt` beside `b.txt` fails without
  the check, so only the log line goes; run on both compilers.  `@FR-Path-Case` says so, and both
  compilers do it.  `delete`, `rmdir` and `move` still look before they answer `Other`, which the
  suite's cell pins; an existing name costs them one question to the file system.  In the C runtime a path that exists goes from
  1,361 ns to 827, a missing one in a directory of 300 files from 47,579 to 735.  macOS and
  Windows fold case and keep the full check.
- **R20 — loft in loft is the whole of the Rust version, or better (owner).**  Everything the
  Rust version does, loft in loft does before the cut, on every platform the Rust does it on; a
  difference is accepted only where it is an enhancement.  The debugger, REPL completion,
  `api_diff`, the profiler, Android packaging, `--html` embeds and fonts, the ESP image gate,
  the build phase, the crash report, `LOFT_NET_PROFILE` and `gendoc` keep their rows as `made`.
  That the port lacks a feature, or that it is hard to build there, is never a reason to drop
  it, and time does not weigh against keeping one.  A feature goes only when the owner finds it
  unstable in the Rust version too: one ruling each, and it is taken out of the Rust FIRST,
  which shows its effect on every test, document, script and library while the code is still at
  hand.  The port then builds all of the Rust that is there.  Its rows turn to `leaves` when the
  Rust no longer has it; any other `leaves` row is for what only the Rust's own insides need,
  never for something a user can see.
- **R21 — the lifetime report takes the place of the three ownership checks of
  `use_analysis.rs` (owner, 2026-12-25).**  A use after free and a double free are found during
  development and testing, and the tool that explains a lifetime stays.  `introspect
  --show-ownership` prints the lines of `LOFT_LIFETIME_CHECK` for the function it shows, in the
  Rust first, then in the port; the three checks go after that.  Their 15 rows stay `made`, as
  tests of the report.  With a guarded free made plain in one function at a time, 128 places in
  `tests/scripts`, the store-records checker reported 40 and the three checks 4, none of them
  alone; of 60 such programs run, the 10 that broke are the 10 it reported; the three checks
  also warned on 2 of 120 clean programs.  Two conditions, both before the switch (S7): the
  port's checker finds the same faults at those places, and the port's interpreter reports both
  kinds under `LOFT_STRICT_STORES` and `LOFT_POISON`.  Measured the same day: the first holds
  (Part 9 of [PORT_WORK.md](PORT_WORK.md)); of the second, the double free is reported, the use
  after free is not.
- **R22 — the Rust project is `loft-lang/loft-rust`, read-only (owner, 2026-12-25).**  It is the
  whole tree with its history at the cut tag (R4).  In this order: the owner makes the repository
  with Actions off, since 30 workflows start on a push or a clock, `release.yml` on a `v*` tag;
  the mirror is pushed; one commit on top names the Rust version in `rust-toolchain.toml`, which
  asks for the newest stable today, and points the README at loft; the build and the suite pass
  there once (G6); then GitHub's archive setting goes on.  The crates are not stored with it:
  `Cargo.lock` holds the 189 to their versions, and a copy of them is 310 MB.

## Open design questions

The smaller ones, each with what is worked to meanwhile, are in [QUESTIONS.md](QUESTIONS.md).

1. ~~Its name and home.~~  Ruled: R22, `loft-lang/loft-rust`, read-only.
2. **@C136's number against the C reference:** keep 3x, which is stricter by R5's factors, or
   the number that leaves today's list of defects as it is.  Ruled once P5's table exists.

3. **How fast is fast enough for the switch (S6)?**  A factor against Rust, or a time for the
   check of a pull request.  Ruled once the largest gaps are ranked and the tools are measured at
   the ship tier.

## Cross-arc dependencies

- **@PLN253** — S1, and what this plan waits for.  **@PLN249** — the per-file build it completes.
- **@PLN91** — P1 and P2 are its toolchain seed and CLI driver; this plan adds the rest and R1.
- **@PLN246** — G8; its P3 re-judges the "owed" lines that cite holdouts now gone.
- **@PLN179** (scripts in loft) — ports the scripts of R6 first, and is where P3's `tree` class
  lands when a check moves to loft.
- **@PLN84** (ZT-E, the plugin runtime) — its staged Rust leaves in P5L; what it needs when it
  resumes is written there.
- **@PLN203** (C6) — Android without rustc, in P4.
- **@PLN243** (the C runtime in loft) — untouched by this plan: the C runtime stays C here.

## Composition matrix — Stage A

Not applicable: no value, type or operation is added.  The language is the same before and
after; every phase is judged by an exact comparison with what the Rust tool gives today.

## Documentation

- [README.md](../91-self-host/README.md), [main-switch.md](../91-self-host/main-switch.md)
  and [rust-free-build.md](../91-self-host/rust-free-build.md): the positions (P0), and R1
  where they say the Rust stays live.
- CLAUDE.md: the build and test commands, § Dogfood loop (at the cut: a change lands in loft only), the
  matrix-first protocol's "fix it in the reference".
- `CONTRIBUTING.md`, `README.md`, `doc/claude/TESTING.md`, `NATIVE.md`, `C_BACKEND.md`,
  `RELEASE.md`: building from the seed; no cargo.
- `bench/README.md` and DESIGN_DECISIONS.md @C136: the reference lane (P5).
- `CHANGELOG.md`: May need a change — `--native` extensions built as a Rust cdylib are gone.
- The skills that name cargo (`loft-test`, `loft-codegen`).

## See also

- [@PLN254](https://github.com/loft-lang/plans/issues/254) — the tracker issue.
- [C_DIFFERENCES.md](C_DIFFERENCES.md) — where the two compilers write other C, by cause.
- [@PLN91](../91-self-host/README.md) — the self-hosting epic;
  [toolchain-seed.md](../91-self-host/toolchain-seed.md),
  [cli-driver.md](../91-self-host/cli-driver.md),
  [rust-dependencies.md](../91-self-host/rust-dependencies.md).
- [@PLN246](../246-port-rule-citations/README.md) — the port's own citations.
- `bench/README.md` — the lanes and the hash rule P5 keeps.
