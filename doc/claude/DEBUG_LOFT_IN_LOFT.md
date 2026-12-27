<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Debugging loft in loft: compare every layer with the Rust implementation

A program the Rust implementation answers and loft in loft does not (a `FAIL` row of
`selfhost/bench/lil_check.py`), or answers differently, is debugged by one method: **compare
every debug output the two implementations give for that program, and start at the earliest
layer where they differ.**  The symptom — the bytecode writer's `stopped: …`, a wrong answer at
run time — is usually several layers after the cause, and reading it first is how a fix lands in
the wrong layer.  The tool is `make lil-diff`.

The two implementations are meant to agree on every one of these outputs, not only on the
answer (§ The parity goal).  What to type for the rest of the work, from taking a version to
offering yours, and how to read what GitHub says of a commit:
[LOFT_IN_LOFT_WORKFLOW.md](LOFT_IN_LOFT_WORKFLOW.md).

## First, the binary

Every comparison reads the Rust side through ONE `loft` binary: it runs the program, it writes
the standard-library image the loft side starts from (`std.store`, `LOFT_EMIT_PARSED` of an
empty program), and it compiles the loft-side tools.  A binary built before the tree's last
compiler edit makes every program look broken in the same way, and a matrix of trees run with
that one binary agrees with itself in every cell.

- `lil_diff.py` refuses a binary built from other sources than this tree's: a binary carries a
  stamp of the text it was built from (`build.rs`, `source_stamp`), so a copy and a build of
  another checkout are judged like any other.  `--any-loft` overrides it.
- `lil_check.py` warns on the same conditions and runs anyway.

Both read `scratch.loft_not_of_tree` (`selfhost/bench/scratch.py`).  `scripts/lil_tools_fetch.py
loft` puts the binary of these sources at `target/release/loft` without a Rust build, where the
`integration` branch had the same sources (Linux x86_64), and never replaces one that is the
tree's own.  Otherwise run `cargo build --release --bin loft` in the checkout the comparison runs
from.

## Where the check's tools come from

Four loft programs do the loft side of every check: `lil_elab`, `lil_middle` and `lil_vm` (the
three stages) and `cgen` (the C writer).  Building one takes minutes and about 3 GB, so every
script that needs one asks `scratch.cached_tool`, which takes the first that serves:

1. a build kept on this machine, under `target/selfhost-tools/`;
2. the `tools` pre-release of the loft repository (Linux x86_64), by plain download;
3. a build the `loft-in-loft` workflow kept, through `gh`;
4. where only the compiler was edited, the build of [the loft you started
   from](#after-an-edit-of-the-compiler);
5. a build made here.

A build serves only when it was made from the same inputs: the loft sources the tool uses, the
manifests, `selfhost/crt`, the standard library, the compiler and the switches that change a
build (`scratch.tool_inputs`).  An edit under `selfhost/src/` that a tool uses therefore builds
that tool here.  A pull request's build is never taken.  Looking takes a few seconds, at most
about ten when GitHub does not answer; then the tool is built here and one line says why.  Each
run says once where its tools came from:

```
check tools: lil_vm is built here: nearest on GitHub is f5688e67f3, 1 files differ: selfhost/bench/lil_vm.loft
check tools: cgen ready here; lil_elab, lil_middle fetched from GitHub's tools pre-release; lil_vm built here
```

| To | Use |
|---|---|
| never take GitHub's builds, for a test of the build itself | `--local-tools`, or `LOFT_LIL_TOOLS=local` for every script |
| see what a check would use, changing nothing | `selfhost/bench/lil_check.py --tools` |
| see what GitHub has for this checkout | `scripts/lil_tools_fetch.py --list` |
| fetch ahead of the first check | `scripts/lil_tools_fetch.py` |
| offer a build to every machine | push it to `integration`: `tools-build.yml` builds, tests and offers it (`scripts/lil_tools_publish.py`, which offers from the oldest supported system alone) |
| run the tests that lie beside a tool, on this checkout's build of it | `selfhost/bench/tool_tests.py NAME` |
| ask whether all that a checkout of this commit fetches is offered: loft, the tools, their states | `scripts/lil_tools_publish.py --ready` (exit 0 only then) |

### After an edit of the compiler

An edit in `src/` gives every tool another key, though nothing in the tools changed.  The check then
takes the loft GitHub offers for the newest `integration` commit your branch holds, and the tools
of that loft: they are downloaded, or, where you edited a tool as well, built by it with your edit
(`selfhost/bench/offered_loft.py`).  Your loft is what they are compared with, and every run names
the commit:

```
check tools: cgen, lil_elab, lil_middle, lil_vm built by the loft of <commit>, your loft has not compiled them; it compiles and runs each program itself
```

- **What still finds a defect in your loft.**  Its interpreter answers every program, as before.  The
  C it writes was tested by building the tools; now it compiles and runs each checked program, and a
  program that answers otherwise than interpreted is a `FAIL … compiled by your loft`, unless the
  offered loft does so too.  So the C writer is tested on the programs you check and no others:
  after an edit of it, check programs that use what you changed.  `--local-tools` also builds the
  tools with your loft, and so does each pass on `integration`.
- **When your loft builds them after all.**  The run says why: the standard library (`default/`), the
  C runtime (`src/c`, all but its Rust), `loft-ffi`, `Cargo.toml`, `Cargo.lock` or `build.rs` differs
  from that commit; the two lofts write different images of the standard library, which is how an
  edit of the image format shows; or that loft is not among those offered, or does not build your tool.
- **Verdicts are kept apart** from those of tools your own loft built.
- `selfhost/bench/offered_loft_proof.py --kind codegen` (`--list` names the kinds) edits the compiler
  harmlessly and then with a defect, and says whether the check stays green and goes red.

### After an edit of a tool

A tool whose sources were edited is built here, and only the edited files are: the per-file build
([SPLIT_BUILD.md](SPLIT_BUILD.md)) keeps a header and the C of each file under
`selfhost/bench/.loft/per-file/`.  A checkout that has no such state for its loft first takes the
one GitHub offers for the tool and that loft's sources (`selfhost/bench/tool_state.py`), objects
included, so the first edit there costs that file's front end and C compile, and the front end
of the program, which every build runs.

loft and the tools offered there run on Ubuntu 24.04 (glibc 2.39) and every newer Linux of x86_64.
That oldest system is stated once, in the `runs-on` line of the job `loft` in `tools-build.yml`:
the last link of each tool, its tests and the check that nothing asks for a newer C library follow
from it.  To move to a newer one, change that line; nothing older is supported.  The tools' C is
compiled on Ubuntu 26.10, so on a machine with its C compiler the offered objects serve an edit.

Each tool's name and program (`[library] entry`) are stated in `tools/<name>/loft.toml`, its tier
in `scripts.toml` beside it, which only our scripts read; the scripts and the workflow take them
from there (`scratch.tools`).  Adding a tool is adding its directory, with both files, a
`README.md` and `tests/`: a build is offered only when those tests pass on
it.  `tier = "ship"` says GitHub offers the optimised build; a build here is the
semantics one, ready sooner, unless `LOFT_CGEN_TOOL_BUILD` (`LOFT_<NAME>_TOOL_BUILD`; for the
three stages `LOFT_LIL_STAGE_TOOL_BUILD`) names a tier.

`cgen` has two tiers.  A run that sets no `LOFT_CGEN_TOOL_BUILD` accepts either: they write the
same C, the shipped one faster.  CI builds its own tools and takes none.
`selfhost/bench/cgen_cycle.sh` and `cgen_build_survey.sh` build `cgen` themselves: they measure
that build.  `selfhost/bench/tool_cache_test.py` checks all of this without a compiler or a network.

## The tool

```bash
make lil-diff P=tests/docs/07-vector.loft                 # the summary and the first difference
make lil-diff P=prog.loft ARGS="--show image:slots"       # one channel's whole diff
make lil-diff P=prog.loft ARGS="--stdlib --show image:slots"   # with the stdlib's functions
make lil-diff P=prog.loft ARGS="--channels '^LOFT_VAR' --fn n_main"
make lil-diff P=prog.loft ARGS="--native"                 # adds the C layer, both C writers
```

It runs the program with the environment `lil_check.py` uses for it (`_cell_env_for`: the
leak checks, `LOFT_SCOPE_PORT=1`, a `TMPDIR` per run) on the Rust side
(`loft --tests`, or `--interpret` for a `@SCRIPT`) and on loft in loft (`run_front --tests`
with the standard-library image).  A program that writes files runs its channels one at a time.

### What it prints

```
lil_diff tests/docs/07-vector.loft — score 1260
  differ       6 channels, 1260 lines
  no twin      0 channels, 0 lines  (Rust prints them; loft in loft reads no such switch)
  agree        2 channels
  silent       0 channels  (this program does not reach them)

  layer     channel                              rust    lil   diff  status
  front     diagnostics                             0      1      1  differ
  image     image:slots                           419    416    291  differ
  …
what the run answered differently (the symptom):
  diagnostics: +stopped: not carried by the bytecode writer in loft: n_println: a text without a slot

the first difference, in the earliest layer: …
```

The rows are in pipeline order — `front`, `scope`, `rewrite`, `image`, `bytecode`, `run`,
`c` — so the first `differ` row is where to start.  Each channel's status:

| status | meaning | what to do |
|---|---|---|
| `differ` | both sides print it, and the lines differ | the work: the earliest one is the cause's layer |
| `no twin` | the Rust side prints it; loft in loft reads no such switch | a port is owed (§ The parity goal) |
| `no rust` | only loft in loft prints it | a Rust twin is owed, or the name is a loft-in-loft-only reader |
| `agree` | the same lines | — (`--all` lists them) |
| `silent` | neither side printed anything for this program | the program does not reach that code |

The **score** is the lines that differ plus the lines with no twin.  It measures how far the two
implementations are apart on this program, and a change to either side is judged by whether it
lowers it.

### The channels

- **Every `LOFT_*` debug switch either side reads**, found in the sources on each run
  (`src/**/*.rs`; `selfhost/src`, `lib/loft_*/src`), so a new trace is a channel without an
  edit to the tool.  A switch runs as a flag (`1`), as a file the trace is written to
  (`LOFT_TRACE_BYTECODE`, `LOFT_TRACE_BIND`, …), as a function-name filter (`LOFT_VAR_TABLE`,
  `LOFT_TRACE_VARFLAGS`: `--fn`, default `main` or the first test), or once per preset
  (`LOFT_LOG=full|static|minimal`).  What the switch ADDED to the run is compared: the lines
  past the run without it, and the file it wrote.  Behaviour switches (`LOFT_NO_*`, limits) and
  switches about something other than compiling and running a program (the engine host's
  channel, the startup cache, a debugger snapshot) are not channels.
- **The image reports** `image:ir`, `image:types`, `image:slots`, `image:ownership`,
  `image:schema`, `image:ctable`: each side writes its own image of the program
  (`loft --emit-image`, `run_front --emit-image`) and ONE printer, `selfhost/compare/reports.loft`,
  reads both, so a difference is one the two pipelines made and never one of two printers.  The
  reports list the program's own functions; `--stdlib` (`LOFT_REPORT_STDLIB=1` on the printer)
  lists the standard library's too in `ir`, `types` and `slots`, for a difference inside one of them.
- **`diagnostics`** and **`output`**: the program's own stderr and stdout, the symptom.

`--keep DIR` writes each side's text per channel; `--tsv FILE` one row per channel.  A run takes
a few minutes once the tools are built (each channel runs both sides); `--channels REGEX`
narrows it to seconds.

## The method, worked through one program

`tests/docs/07-vector.loft` stopped with `n_println: a text without a slot` — the bytecode
writer's message, the `run` layer.

1. `make lil-diff P=tests/docs/07-vector.loft`: `image:slots` differs, two layers earlier.
2. `--stdlib --show image:slots`: on the loft side `println`'s `__work_1` has scope `-` and no
   slot; on the Rust side scope 1, slot `[24, 48)`.  Six more standard-library functions are
   unslotted on the loft side only.
3. Where does the loft side get `println`?  Its scope pass lays out only the program's own
   functions and takes the standard library's as settled from `std.store`
   (`scope_check::check`, `settled`), so the question moves to the image: the same printer on
   `std.store` alone shows `println` unslotted — the Rust binary wrote it that way.
4. The same image from a binary built from the current tree slots it: the gate's binary was
   older than the tree (§ First, the binary), and no source was at fault.

Each step read a layer earlier than the last, and none read the bytecode writer.

## The parity goal

Every debug output the Rust implementation gives has a twin in loft in loft with the same text,
for every program: a trace is ported with its switch, its format and its points.  Until then a
`no twin` row is a port owed, and the score over a set of programs is the measure that shrinks
as the twins are written.  The conventions a ported trace follows are
[plans/91-self-host/port-debug-output.md](plans/91-self-host/port-debug-output.md).

**The tests that read the kernels are long.**  `lil_check.py` makes the kernel files they read, and
`lower_test`, `types_test`, `narrow_test`, `frame_test`, `run_test`, `fill_test` and `bodies.loft`
take minutes each, most of it in `lil_elab` and `lil_middle`.  `LONG_PROGRAMS` in `lil_check.py` deals
them over the shards; the walks behind the time are listed in
[probes/whole_tree_walks.md](plans/254-rust-out/probes/whole_tree_walks.md).

**Three of them do not pass the port check yet:** `run_test`, `fill_test` and `bodies.loft`.
`lil_middle` reaches the check's 8 GiB of memory on each, after ten minutes or more, so a higher time
limit would not help.  Rust runs all three in every PR (`tests/selfhost.rs`).

**Nothing compares where a refusal points.**  A cell's `@EXPECT_ERROR` holds the start of the text
alone, so the port may point elsewhere or say less and still agree.
[probes/refusal_places.py](plans/254-rust-out/probes/refusal_places.py) compares the text and the
place over every refusal cell, and `refusal_places.tsv` beside it holds what differs.

## Beside it

- `selfhost/bench/lil_check.py` — the gate: which programs fail, not why.  Its `FAIL` lines end
  with the `make lil-diff` line for the first one.
  `--timings` times every step of every program — Rust's run, `lil_elab`, `lil_middle`,
  `lil_vm`, `cgen`, the C compiler and the compiled program — and prints them per program,
  slowest first, beside the verdict.  A `fault timeout` names one step past the per-step
  `--timeout`; this names which one.
- `selfhost/compare/compare.py` — the strict per-layer verdict (`EQUAL` / `DIFFERENT` /
  `MISSING`) of the image layers, the run's allocations and leaks, and the binds:
  [plans/91-self-host/1b-compare.md](plans/91-self-host/1b-compare.md).
- `selfhost/front/elab_trace.py` — the elaborator's own trace, statement by statement, when the
  first difference is in the `front` layer:
  [plans/91-self-host/debugging-the-port.md](plans/91-self-host/debugging-the-port.md).
- `scripts/emit_compare.py PROG.loft…` compares the C of both compilers, here and in every pass
  on `integration`: [LOFT_IN_LOFT_WORKFLOW.md § Where does my C
  differ](LOFT_IN_LOFT_WORKFLOW.md#where-does-my-c-differ-and-what-does-each-step-cost).  It fails
  nothing; it is the measure of what @PLN254 has left.
