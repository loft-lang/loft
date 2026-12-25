<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 255 — Tools as packages

## Status

Open (`@PLN255`, [loft-lang/plans#255](https://github.com/loft-lang/plans/issues/255)).
`.github/workflows/tools-build.yml` builds loft and the four check tools for Linux from the
`integration` branch and offers them in the `tools` pre-release;
`scripts/lil_tools_fetch.py` takes a fitting build of the four from the workflow that runs
them.  An offered build has not run tests of its own yet (`P2`, `P3`).  The tools' names, sources and tiers are still written out in the scripts and the workflow.  No tool is a
package yet.

## Goal

Each tool our checks and scripts run is a loft package with its own manifest, README and tests,
built and validated on GitHub and fetched by every machine whose sources it fits.

## Effort + design

- **Effort:** M (`P1` S, `P2` S, `P3` S for each tool, `P4` S, `P5` XS for each tool, `P6` S)
- **Design:** ~ (`P1`–`P3` set; `P4` waits for Q1)

## The invariant

**A tool's facts have one home: its package's `loft.toml`.**  Its name, entry program and build
tier are read from there by every script and by the workflow, and nowhere restated.  Three rules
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
- **An unknown `[program]` table is ignored** by the manifest reader, silently, so `P1` needs no
  change to loft.  The reverse side is Q1: a mistyped key in it is silent too.
- **A build from GitHub starts and is found here.**  All four tools of one `main` commit were
  fetched and placed under the keys the check asks for; an edited source, a new file beside the
  runtime and a compiler built from other sources are each refused.

## Where a build comes from

- **One source: the `integration` branch** ([DEVELOPMENT.md § The `integration`
  branch](../DEVELOPMENT.md#the-integration-branch)), moved only to a joined commit whose checks
  passed.  No other branch starts a build that is offered.
- **One place: the `tools` pre-release** of the loft repository, no release of loft.  A file is
  `<tool>-<key>-linux-x86_64.gz`; `loft` itself is there under the stamp of its sources.
- **One name is one content**, so a file is never replaced and an offered one is not built again.
  Files older than 14 days are removed (`scripts/lil_tools_publish.py --prune 14`).
- **What each file cost** lies beside a tool built file by file, `<tool>-<key>-linux-x86_64.times.tsv`,
  and the costliest files on the run's page.  `cgen` is built as one program and has none.
- **Linux x86_64 only.**  Every other machine builds its own.

## The package

```toml
[package]
name = "cgen"
version = "0.1.0"
loft = ">=2026.12"

[program]
entry = "../../selfhost/front/cgen.loft"   # the program to build
tier = "ship"                              # "semantics" (the default) or "ship"
```

It lies in `tools/<name>/` beside `README.md` (what it does, how to run it, what its output
means) and `tests/`.  The programs stay where they are until their package needs them moved.

## Sub-arcs

| Item | Verify — what goes red | Status |
|---|---|---|
| **P1** — one list: the scripts, the workflow and the fetch script read the tools from `tools/*/loft.toml` | the cache keys of the four tools are the same before and after; a small fifth tool is built, fetched and used by adding its directory alone; a script that still names a tool is found by a grep guard, seeded once to prove it fires | Open |
| **P2** — `cgen`: README, tests, and the workflow offers a build only when its tests pass | a `cgen` with a seeded defect fails its own tests and is not offered; the C it writes for a fixed set of programs is unchanged | Open, after P1 |
| **P3a** — `lil_vm` · **P3b** — `lil_elab` · **P3c** — `lil_middle`: README and tests | per tool: a seeded defect in its layer turns its own tests red without the corpus run; `lil_check` gives the verdicts it gave | Open, after P2, and when no other stream edits these programs |
| **P4** — loft reads `[program]`: in the loft implementation first, then its Rust twin | a wrong key or tier in it is refused by name on both; every published manifest reads as before | Blocked on Q1 |
| **P5** — further tools, first `tools/fmt` and `tools/indexer` | each arrives as a directory alone: a diff that also touches a script or the workflow fails the phase | Open, after P2 |
| **P6** — the crossing pass | the cells below, each run on a machine without a build and on one with a stale build | Last |

**P6 crosses:** offline and not logged in · a fork's or a pull request's build · an uncommitted
edit · two checkouts wanting the same tool at once · another machine with an older C library ·
a build GitHub no longer keeps · a tool whose tests cannot run there.

## Open design questions

- **Q1 — Is `[program]` part of loft's documented manifest?**  With it, any package can say it is a
  program, and `loft install` could one day install tools.  It is then a documented format that
  has to be kept.  Without it, the table stays a convention of our scripts, checked by them.
  Recommended: decide after `P2`, when two tools have used it.

## Cross-arc dependencies

- **@PLN242** — the tools are the consumers of the compiler libraries; this plan does not move
  library code.
- **@PLN249** — how fast a tool is built when no fitting build exists.
- **@PLN254** — the list and the packages work without `cargo`; the compiler's part of the key
  becomes the loft-built compiler.
- **@PLN179** — ports `scripts/lil_tools_fetch.py` to loft; it is written once here, not twice.

## Documentation

- [COMMANDS.md](../COMMANDS.md) — a line for `scripts/lil_tools_fetch.py` and the local override
- [DEBUG_LOFT_IN_LOFT.md](../DEBUG_LOFT_IN_LOFT.md) — where the check's tools come from
- [PACKAGES.md](../PACKAGES.md) § the manifest — `[program]`, with `P4`
- `tools/<name>/README.md` — one for each tool
- [ROADMAP.md](../ROADMAP.md) — this plan's row

## See also

- [SPLIT_BUILD.md](../SPLIT_BUILD.md) — the per-file build and its stored state
- [LIBRARY_AUTHORING.md](../LIBRARY_AUTHORING.md) § The testbed — the validation a package gets
