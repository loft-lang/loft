<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 255 — Tools as packages

## Status

Active (`@PLN255`, [loft-lang/plans#255](https://github.com/loft-lang/plans/issues/255)).
`.github/workflows/tools-build.yml` builds loft and the four check tools for Linux from the
`integration` branch and offers them in the `tools` pre-release, and every check script takes a
tool from there before it builds one.  Each tool is a directory under `tools/` with its manifest,
README and tests, and a build is offered only when those tests pass on Ubuntu 24.04, the oldest
system it has to run on.  The state of a build per file is offered beside it, so an edit builds the
files it reaches.

## Goal

Each tool our checks and scripts run is a loft package with its own manifest, README and tests,
built and validated on GitHub and fetched by every machine whose sources it fits.  Who changes a
tool starts from GitHub's build too: an edit costs the files it reaches, not the whole tool.

## Effort + design

- **Effort:** M (`E1` S, `E2` XS, `E3` S, `E4` S, `E5` S, `E6` S, `E7` S, `E8` M, `E9` S, `E10` S, `P2` S, `P3` S for each tool, `P4` S,
  `P5` XS for each tool, `P6` S)
- **Design:** ~ (`E1`–`E7`, `E9` and `P2`–`P4` set, `E8` after its probe)

## The invariant

**A tool's facts have one home: its package.**  Its name and entry program (`loft.toml`) and its
build tier (`scripts.toml`) are read from there by every script and by the workflow, and nowhere
restated.  Three rules
follow from it or stand beside it:

- **Identity is content.**  A build is named by everything it was made from
  (`selfhost/bench/scratch.py::tool_digest`: the loft sources it uses, the manifests, the
  runtime, the compiler), never by its version number.  A build that does not match is not used.
- **Offered means validated.**  GitHub keeps a build only after the tool's own tests passed on
  that build.
- **Local always works.**  Without GitHub, or with the local override, a tool is built here.

Tools stay out of the public registry: they change several times a day, and a consumer of loft
has no use for them.

## What was probed

- **A package can hold a program and its tests today.**  A package whose entry file has a `main`
  runs with `loft src/<name>.loft`, interpreted and with `--native`, and `loft test` runs its
  tests.
- **`[library] entry` may name a file outside the package**, and `loft build native` builds it, so
  a tool whose program lies in `selfhost/` needs no change to loft.
- **A build from GitHub starts and is found here.**  All four tools of one `main` commit were
  fetched and placed under the keys the check asks for; an edited source, a new file beside the
  runtime and a compiler built from other sources are each refused.

## Where a build comes from

- **One source: the `integration` branch** ([DEVELOPMENT.md § The `integration`
  branch](../DEVELOPMENT.md#the-integration-branch)), moved only to a joined commit whose checks
  passed.  No other branch starts a build that is offered.
- **`integration-ready` names the newest commit whose builds are all offered and whose checks
  passed**: the last job of `tools-build.yml` asks `scripts/lil_tools_publish.py --ready` and
  moves it, never by force.
- **One place: the `tools` pre-release** of the loft repository, no release of loft.  A file is
  `<tool>-<key>-linux-x86_64.tar.gz`, the program with the libraries it opens; `loft` itself is
  there under the stamp of its sources.
- **One name is one content**, so a file is never replaced and an offered one is not built again.
  Files older than 14 days are removed (`scripts/lil_tools_publish.py --prune 14`).
- **What each file cost** lies beside a tool built file by file, `<tool>-<key>-linux-x86_64.times.tsv`,
  and the costliest files on the run's page.  `cgen` is built as one program and has none.
- **One build runs from Ubuntu 24.04 (glibc 2.39) up**, the system of the cloud containers; nothing
  older is supported.  The tools are compiled on Ubuntu 26.10, the one our machines run, so their
  objects carry the C compiler version this side looks for; only the last link reads the C library
  of 24.04.  loft is built on 24.04 itself.  The oldest system is stated once, in the `runs-on` line
  of the job `loft` of `tools-build.yml`.
- **Linux x86_64 only.**  Every other machine builds its own.

## The state of a build

A tool of the semantics tier is built file by file ([SPLIT_BUILD.md](../SPLIT_BUILD.md)): each loft
file has a header, one C file and one object.  That state is offered as one archive per tool, for
who changes the tool.

- **It fits a loft, not a tool:** it is looked up by the stamp of the loft that made it, and the
  newest one for the tool is taken.  A header names the build of loft that wrote it, so the
  archive goes with the loft of the pre-release, not with one built elsewhere.
- **It says which sources it was made from**, a content hash for each file.  After unpacking, a
  file whose source differs is marked old; length and date alone would miss an edit of equal length.
- **It is one archive for each tool:** of the 221 C files `lil_vm` and `lil_elab` share, 193 are
  equal; of their 222 shared headers, 111.  Merging them would need a rule for each difference.
- **It never replaces** state a checkout made itself with the same loft.
- **An object is shared by its content**, not by its tool: its name is the hash of the C text, the
  flags and the compiler's version.  The three tools hold 782 C files, 397 of them different, so
  one tool's objects serve the others.  A header is never shared this way.
- **What it cannot shorten:** files that use each other in a cycle are built as one job, 74 files
  in the tools today (@PLN253).  And the program's own front end reads every file on every build:
  161 s of one processor for `lil_vm` with nothing edited and every header reused, so it is the
  floor of a build from the state.

## The builder

A tool is a loft program, so any loft that compiles it right may build it.  After an edit of the
compiler the offered loft of the `integration` commit the branch holds is that builder
(`selfhost/bench/offered_loft.py`), and the edited loft is what the tools are compared with.

- **It serves while both lofts hand the tools the same things:** the same `default/`, C runtime and
  dependencies, and the same image of the standard library, byte for byte.  A tool reads nothing
  else that the edited loft wrote.
- **What building the tools used to test is tested apart:** the edited loft compiles and runs each
  checked program, since no tool runs the C it writes.  The limit: its C writer is tested on the
  programs that are checked, not on the tools' large sources.  `--local-tools` still builds the
  tools with it, and so does each pass on `integration`.
- **It is never silent:** each run names the commit whose loft built the tools, or says why the
  edited one builds them, and the verdicts of the two are kept apart.
- **It outlives the Rust compiler** (@PLN254): then the offered loft is the only builder there is,
  and only the comparison with a second compiler goes.

## The package

```toml
[package]
name = "cgen"
version = "0.1.0"
loft = ">=2026.12"

[library]
entry = "../../selfhost/front/cgen.loft"   # the program to build
```

`tools/cgen/scripts.toml`, read by our scripts alone, says how GitHub builds what it offers:

```toml
tier = "ship"                              # or "semantics"
```

It lies in `tools/<name>/` beside `README.md` (what it does, how to run it, what its output
means) and `tests/`.  The programs stay where they are until their package needs them moved.

## Sub-arcs

| Item | Verify — what goes red | Status |
|---|---|---|
| **P1** — one list: the scripts, the workflow and the fetch script read the tools from `tools/*/loft.toml` | the cache keys of the four tools are the same before and after; the stand-in tests (`selfhost/bench/tool_cache_test.py`) | Done |
| **E1** — the state holds no absolute path, and a switch that cannot change a build does not name a stored unit (`src/per_file_build.rs`, `cache::INERT_ENV`, their loft twins) | a program built once builds again when named from another directory (loft#3009); state of a removed checkout, used in a second one with a library outside the program's folder and one file edited, answers right and rebuilds that file alone; another job count rebuilds nothing | Done (`tests/per_file_build.rs`) |
| **E2** — the tools are built with the C compiler our machines have | a tool's state, unpacked here, compiles no C of a source file before the first edit | Done: 242 of the 243 objects of `lil_vm` serve; one file, the shared unit, is compiled on the first build |
| **E3** — pack the state with its content hashes, offer it, place it in a checkout | an edit of equal length is rebuilt; state of another loft is refused; a checkout's own state is left alone | Done; the job `state` of `tools-build.yml` checks it on a real tool in every pass |
| **E4** — a script that must build a tool places the state first | in a fresh checkout with one leaf file edited: one front end and at most two C compiles (the file and the shared unit), and the tool gives the `lil_check` verdicts of a tool built whole | Done; the same job checks it, in a checkout at another path |
| **E5** — what each file costs, read from GitHub: time, then peak memory, then the front end apart | a child of a process that holds several hundred MiB reports its own peak; `scripts/unit_times.py github:<tool>` lists the files | Built |
| **E6** — a tool's build on GitHub starts with the objects of the builds before it, of every tool | a second build of unchanged C compiles no file; an edit that changes one C file compiles that one, in each tool that has it; the tool answers as one built from nothing | Done; the run's page counts the compiled and the reused files of each tool, and the tool's own tests run on that build |
| **E7** — builds that run at the same time in one checkout compile a C file they share once (`src/c_driver.rs`, `split_build`) | three tools built together compile each distinct C file once; a build that is killed leaves no other build waiting; a failed compile fails every build that needs the file | Done (`tests/c_emit.rs`, and the claim tests of `src/c_driver.rs`) |
| **E8** — the check tools of a checkout with a Rust edit are built and run with the offered loft of the integration commit it holds; its own loft is the side they are compared with | per kind of edit (codegen, runtime headers, operator, image format, standard library) the verdicts equal those of tools the edited loft built; where they cannot, the script says so and builds with the edited loft (`selfhost/bench/offered_loft_proof.py`) | Done for the six programs the proof runs; owed: the whole corpus, once, against tools the edited loft built |
| **E9** — `scripts/integration.py`: `update` merges `integration-ready` and the suite commit it pins and fetches the builds; `check` checks what the branch changed since; `offer` records a pushed, checked cut where the joins find it | `scripts/integration_test.py`, on stand-in repositories: a pin conflict is resolved, any other stops the merge; an unpushed or unchecked cut is not offered | Done |
| **E10** — one build of loft and the tools for every system from Ubuntu 24.04 up | each tool passes its own tests on 24.04 before it is offered, and nothing offered asks for a newer glibc than that system has (`tool_cache_test.py`); on 26.10 they write the same C and give the same `lil_check` verdicts as builds linked there | Done |
| **P2** — `cgen`: README, tests, and the workflow offers a build only when its tests pass | a `cgen` with a seeded defect fails its own tests and is not offered; the C it writes for a fixed set of programs is unchanged | Done: with a product written as a sum in the C, `tools/cgen/tests/records.loft` fails |
| **P3a** — `lil_vm` · **P3b** — `lil_elab` · **P3c** — `lil_middle`: README and tests | per tool: a seeded defect in its layer turns its own tests red without the corpus run; `lil_check` gives the verdicts it gave | Done.  Each defect turned the tool's own tests red: `lil_vm` a remainder that takes the sign of the divisor (`values.loft`), `lil_elab` a default argument given as null (`names.loft`), `lil_middle` a closing block of a returning scope without its frees (its one test) |
| **P4** — a tool names its program with `[library] entry`, as every package does | a wrong key or tier in `scripts.toml` is refused by name; the keys of the tools whose program lies in `selfhost/` are the same before and after | Done: loft needs no change |
| **P5** — further tools, first `tools/fmt` and `tools/indexer` | each arrives as a directory alone: a diff that also touches a script or the workflow fails the phase | Done: both are a manifest, a README and tests, and each tool's tests go red on a defect put in it |
| **P6** — the crossing pass | the cells below, each run on a machine without a build and on one with a stale build | Done: no cell takes an older build, and each says where its tool came from (`tool_cache_test.py`, class `Crossing`; offline, an uncommitted edit and not logged in also against GitHub itself) |

**P6 crosses:** offline and not logged in · a fork's or a pull request's build · an uncommitted
edit · two checkouts wanting the same tool at once · another machine with an older C library ·
a build GitHub no longer keeps · a tool whose tests cannot run there (it is never offered:
`test_a_tool_without_tests_fails`, `test_a_program_with_steps_of_its_own`).

## Open design questions

- **Q1 — Does a package say it is a program in a table of its own?**  Decided by the owner: no, it
  uses `[library] entry`.  The format then has one way to name the starting file, which it already
  had, and nothing new has to be kept.  The tier is no fact of the package but of how we build it,
  so it stands in `scripts.toml`, which loft never reads.

## Cross-arc dependencies

- **@PLN242** — the tools are the consumers of the compiler libraries; this plan does not move
  library code.
- **@PLN249** — the build per file whose state `E1`–`E4` share.
- **@PLN253** — a member of a `use` cycle built alone: the edits the state does not shorten.
- **@PLN254** — the list and the packages work without `cargo`; the compiler's part of the key
  becomes the loft-built compiler.
- **@PLN179** — ports `scripts/lil_tools_fetch.py` to loft; it is written once here, not twice.

## Documentation

- [COMMANDS.md](../COMMANDS.md) — a line for `scripts/lil_tools_fetch.py` and the local override
- [DEBUG_LOFT_IN_LOFT.md](../DEBUG_LOFT_IN_LOFT.md) — where the check's tools come from
- [PACKAGES.md](../PACKAGES.md) § the manifest — a program's `[library] entry`
- `tools/<name>/README.md` — one for each tool
- [ROADMAP.md](../ROADMAP.md) — this plan's row

## See also

- [SPLIT_BUILD.md](../SPLIT_BUILD.md) — the per-file build and its stored state
- [LIBRARY_AUTHORING.md](../LIBRARY_AUTHORING.md) § The testbed — the validation a package gets
