---
name: loft-test
description: >-
  Where a loft test goes and how to write it. USE THIS whenever you add, move or review a
  test: a language-suite cell (../loft-suite/rules/<chapter>/<rule>/ — the default home for
  a new .loft test), a Rust test in tests/*.rs, a tests/docs page, a guard that scans the
  tree, or probes graduating into regression tests. Covers which home a test belongs in, the
  test-binary layout, the code! and cross_mode! macros, the @EXPECT_ERROR / @EXPECT_FAIL /
  @ARGS / @NAME annotations, marking a test expected-to-fail or ignored, P-ids, the
  @falsified-at receipt every new guard records (make falsify), and which check to run for a
  change. Not for running down why a test fails (loft-debug) or fixing what it exposes.
user-invocable: false
---

# Loft Testing Reference

## Where does my test go?

Three homes, in the order to reach for them ([TESTING.md](../../../doc/claude/TESTING.md) §
Overview):

1. **A cell in the language suite** — `../loft-suite/rules/<chapter>/<rule>/<name>.loft`, a
   self-contained loft program under the formal rule it exercises, run on both backends.
   **The default for any new `.loft` test.**  `tests/scripts/` keeps only a program something
   in THIS repo names by path.
2. **`tests/docs/<NN>-<topic>.loft`** — when the test is also a page of the user documentation.
3. **`tests/*.rs`** — for what a script cannot express: an exact diagnostic set, a Rust API, a
   compiler internal, a process-level fixture, a cross-mode stdout matrix.

**Every test program names the rule it guards** (owner: no test runs without a link to a
rule).  Its header cites `@FR-<Rule>` with a line saying what of the rule it checks — a link
is good when breaking that rule would fail the program's assertions or expected output, not
when the program merely touches the construct.  No rule states the behaviour?  Then the rule
comes first (its formal text, the citations at the code sites that enforce it, and this
program as its falsified guard — the owner decides it), never a test without one.
`every_test_program_names_its_rule` holds the count of unlinked programs per home to its
baseline ([TESTING.md § Curating the suite](../../../doc/claude/TESTING.md)).

**And a change to the SYNTAX owes the slot matrix a row.**  A new operator, keyword or `#`
attribute adds its operand position to `scripts/syntax_slots.tsv` (with its hand-computed
line in `scripts/syntax_expect.tsv`), or its reason to `scripts/syntax_outside.tsv`;
`doc_hygiene` fails until it does.  A fix that makes generated cells pass removes their
lines from `scripts/slot_matrix.baseline` ([TESTING.md § The slot
matrix](../../../doc/claude/TESTING.md)).

The rest of this skill is the how: the suite-cell and script annotations, the `code!` and
`cross_mode!` macros, ignores, naming, and the `@falsified-at` receipt.  Running down why a
test fails is the `loft-debug` skill; runtime log knobs are
[RUNNING_TESTS.md](../../../doc/claude/RUNNING_TESTS.md) § LogConfig.

---

## Test-binary layout

Each `tests/*.rs` file becomes one integration-test binary.  Pick the
binary that matches the kind of behaviour you're verifying.

| Binary | Purpose | Typical macro / harness |
|---|---|---|
| `tests/wrap.rs` | Loft script suites in `tests/scripts/*.loft` and `tests/docs/*.loft` driven through the **interpreter** (`dir` / the chunked `loft_suite_NN`). | Reads scripts from disk; no Rust-level macro. |
| `tests/native.rs` | Same scripts driven through `--native` (`native_dir` / `native_features` / `native_scripts`) — the C backend, each file as `loft --tests <file> --native`.  Catches codegen vs interp divergence. | Disk-driven; `run_all_on_c`. |
| `tests/issues.rs` | The regression register — small named pins for fixes.  Prefer a language-suite cell where the fix can be shown as a loft program: it runs on both backends. | `code!(...)` |
| `tests/expressions.rs` | Language feature tests grouped by topic. | `code!(...)` and `expr!(...)` |
| `tests/parse_errors.rs` | Negative tests — the loft source must produce a specific diagnostic. | `code!(...).error(...).warning(...)` |
| the `*_matrix.rs` binaries | Cross-mode matrices (`tuple_matrix`, `closure_matrix`, `coroutine_matrix`, `mut_closure_matrix`, `binary_io_matrix`, `template_matrix`, `par_nested`) — every cell runs interp + `--native` and asserts byte-identical stdout. | `cross_mode!(name, body)` |

That is the load-bearing subset.  The full census is `ls tests/*.rs` — most binaries
are single-topic and self-describing (`exit_codes.rs`, `error_messages.rs`,
`leak.rs`, `codegen_emitter.rs`, `slots.rs`, golden harnesses like
`crystal_editor_gold.rs` / `layout_golden.rs`, …); TESTING.md carries the framework
reference.  Do not extend a table here — it drifts.

**When unsure where a test belongs**, look for an existing test that
shares the *kind* of failure you'd reproduce (parse error → parse_errors,
runtime mismatch → issues, native-vs-interp → tuple_matrix, codegen
template → codegen_emitter).  Match the shape, don't invent a new file.

**Common module:** `tests/common/mod.rs` is `mod common;` from each
binary.  It exposes `cached_default()` (cached default-stdlib parse —
avoids a per-test stdlib re-parse) and `cross_mode::run_cross_mode()` (the cross-mode
harness).  Every helper there is `#[allow(dead_code)]` because not
every binary uses every helper.

---

## The `code!` macro — primary unit-test API

Lives in `tests/testing.rs`.  Used by issues / expressions / parse_errors /
slots and others (`grep -l 'code!' tests/*.rs` is the census).

```rust
mod testing;
extern crate loft;
use loft::data::Value;

#[test]
fn my_test() {
    code!("fn test() { x = 3 + 4; }")        // loft source
        .expr("x")                            // expression to evaluate
        .result(Value::Int(7));               // expected value
}
```

Chain methods:

| Method | Effect |
|---|---|
| `.expr(s)` | After running the loft source, evaluate this expression and capture its result for `.result()` |
| `.result(v)` | Assert the most recent `.expr()` produced this `Value` (`Value::Int`, `Value::Text`, `Value::Boolean`, `Value::Null`, …) |
| `.tp(t)` | Assert the result type matches |
| `.advice(msg)` | Expect an `advice:` diagnostic (the non-gating tier) |
| `.slots(…)` / `.invariants_pass()` | Slot-layout / invariant assertions (see `tests/testing.rs`) |
| `.error(msg)` | Expect this exact diagnostic (substring or full).  Format: `"<text> at <test_name>:<line>:<col>"`.  Multiple `.error(...)` calls assert multiple diagnostics. |
| `.warning(msg)` | Same as `.error` but for warnings.  Warnings don't suppress execution. |
| `.fatal(msg)` | Expect a fatal panic with this message. |

The loft source must declare `fn test() { ... }` — the framework
runs `test` after parsing.  Helper fns at file scope are fine; one
inside a body is a local helper, never a test.

`expr!` is shorthand for "wrap a single expression in `fn test() { … }`":

```rust
expr!("3 + 4").result(Value::Int(7));
```

Use `code!` when you need a multi-statement test or fixture
declarations; `expr!` for one-liners.

---

## The `cross_mode!` macro — interp ↔ native equivalence

Lives in `tests/common/cross_mode.rs` (its header doc is the contract — the
run-by-default decision is @PLN114).  Used by the seven matrix binaries
(`tuple_matrix`, `closure_matrix`, `coroutine_matrix`, `mut_closure_matrix`,
`binary_io_matrix`, `template_matrix`, `par_nested`); the
`run_cross_mode_expect` / `_rejected` / `_leak_free` variants cover
expected-output, must-refuse and leak-free cells:

```rust
mod common;

cross_mode!(my_cell, r#"
    fn test() {
        t = (3, 7);
        print("{t.0},{t.1}\n");
        assert(t.0 == 3 && t.1 == 7, "my_cell");
    }
"#);
```

Mechanics:
1. Writes the body to `<temp_dir>/loft_xmode_<test_name>.loft` (`$TMPDIR`, else `/tmp`).
2. Runs `loft --interpret` and `loft --native` as subprocesses
   (uses `env!("CARGO_BIN_EXE_loft")`); `--native` is the C backend.
3. Captures both stdouts, normalises CRLF→LF and trailing
   whitespace, asserts:
   - both modes succeed (exit 0),
   - **both stdouts are byte-identical**.

**Body contract:**
- The body must declare `fn test() { … }` — that is the entry point.
- Helper fns must live alongside `fn test`, not nested inside it.
- The harness appends `fn main() { test(); }`, so don't include your own.

**The cells RUN BY DEFAULT** (@PLN114): the macro applies no `#[ignore]`, and the
whole tuple matrix takes on the order of seconds on a warm target/ — the cost was
never the issue; the silence was.  Run it like any binary:

```bash
cargo test --release --test tuple_matrix              # all cells
cargo test --release --test tuple_matrix e1_d1_int_int_local   # one cell
```

(Do NOT pass `-- --ignored` — with no ignored cells it runs ZERO tests and reads
as green.)

---

## Pure loft tests — suite cells, `tests/scripts/*.loft` and `tests/docs/*.loft`

A suite cell runs on both backends through `loft --tests` (`make suite`, the required
`Language suite` check).  In this repo a `.loft` test file under `tests/docs/` or
`tests/scripts/` is picked up by:

- `tests/wrap.rs::dir` and the chunked `loft_suite_NN` tests (the chunking is explained at
  wrap.rs § loft_suite) — runs it through the **interpreter** end-to-end.
- `tests/native.rs::native_dir` / the chunked `native_scripts_NN` — compiles the program
  through C and runs the **native** binary.
- The wasm leg of a corpus file is the C sweep (`scripts/c_sweep.py --wasm` over
  `scripts/corpus_files.sh`), not a test binary.

### Which functions are the tests

`loft --tests` runs the zero-parameter functions marked `#test` on the line before them; a name
means nothing (`@FR-F-Test`).  A file that marks none has every zero-parameter function run,
`main` included, so once a file marks one, mark them all: an unmarked `test_…` beside it is a
helper that never runs.  `tests/wrap.rs` has its own rule (TESTING.md § `tests/wrap.rs`).

### What a `.loft` test asserts with

**Three asserts: `assert(cond, msg)`, `assert_eq(got, want, what)` and `assert_ne(got,
want, what)`** (STDLIB.md § Output and Diagnostics; `what` is optional). There is no
`assert_true` and no `Test::` namespace — habits from other languages that cost a compile
error.

```loft
assert_eq(seen, 3, "generator arrivals");   // fails as `generator arrivals: got 2, want 3`
assert(seen == 3, "the generator arrives three times: {seen}");
```

Prefer `assert_eq` wherever it applies: it reports BOTH sides. It needs the type to be
`Printable` (every scalar and `text`; a struct or vector without a `to_text` is refused at
compile time), so for those use `assert(a == b, "…{got}…")` — `==` compares content for
every type — and interpolate the value you GOT into the message, since a bare "assertion
failed" tells the next reader nothing the source does not.

**That's why pure loft tests have a bigger testing scope than Rust
integration tests.**  A `code!(...)` test in `tests/issues.rs`
exercises one execution path (the in-process interpreter via
`State::execute`).  A `.loft` program runs on both backends — interpreter
and `--native` — and any divergence between them surfaces as a
backend-specific failure (the wasm leg of either is the corpus sweep).  When you fix a
codegen bug, one cell in the language suite locks both backends in one
stroke; the same coverage in Rust would be separate tests.

This is also why **the cross-mode Rust harness exists at all**: a matrix
needs precise per-cell control of which loft snippet runs in which
mode and a stdout-equivalence assertion.  For broader regression
coverage where you trust the assertions in the script body itself, a
language-suite cell is the lighter-weight option.

### Where to put a new `.loft` test

A new language test is a CELL in the language suite by default — `doc/claude/TESTING.md` §
Overview.  `tests/scripts/` keeps only the programs something in this repository names.

| Location | Purpose | Doc fields required? |
|---|---|---|
| `../loft-suite/rules/<chapter>/<rule>/<name>.loft` | **The default home.**  A self-contained program under the formal rule it exercises (`rules/closures/L-CapKeep/2273-…`), run on both backends by `make suite ARGS="@FR-<Rule>"` and the required `Language suite` check.  Commit it on the suite branch of the same name, record its receipt, then bump `tests/loft-suite.pin` here to that suite commit. | No — but `@falsified-at:` is gated (below) |
| `tests/scripts/<name>.loft` | Only a program something in this repository names (a test binary, a doc, a tool reads it by path).  Live naming: the issue number as prefix (`1004-…`) or a descriptive slug. | No — but `@falsified-at:` is gated (below) |
| `tests/docs/<NN>-<topic>.loft` | Topic-level documentation script.  Output is part of the public language reference (`gendoc` writes HTML from these). | **Yes** — `@NAME` + `@TITLE` |
| `tests/lib/<name>.loft` | Library fixture for tests using `// @ARGS: --lib tests/lib`. | No |

### Test-driver annotations

All annotations are line comments of the form `// @KEY[: VALUE]`, placed
either in the file header (above the first declaration) or just above a
specific `fn`.

| Annotation | Scope | Effect |
|---|---|---|
| `// @NAME: <short>` | Header (docs only) | Short name for the HTML doc index.  Required in `tests/docs/*.loft`. |
| `// @TITLE: <text>` | Header (docs only) | Full title for the rendered doc page.  Required in `tests/docs/*.loft`. |
| `// @ARGS: --lib <dir>` | Header | Extra CLI args passed to both wrap.rs and native.rs runners.  Only `--lib <dir>` is recognised at the test layer; other flags are ignored.  Use to point a script at a fixture directory (e.g. `// @ARGS: --lib tests/lib`). |
| `// @EXPECT_ERROR: <substring>` | Anywhere | The script is expected to fail parse / scope-check / runtime with a diagnostic containing this substring.  Multiple `@EXPECT_ERROR:` lines accumulate.  Native runs **skip** files with `@EXPECT_ERROR` (the negative test only runs against the interpreter). |
| `// @EXPECT_WARNING: <substring>` | Anywhere | Like `@EXPECT_ERROR` but for warnings — execution proceeds. |
| `// @EXPECT_FAIL` | File-level (header) **or** fn-level (the comment block immediately above a `fn`) | Tolerate a panic.  File-level: parse / scope-check / runtime failures are accepted anywhere.  Fn-level: only the named fn's panic is tolerated; sibling fns still must pass.  Add a colon-trailing reason when known: `// @EXPECT_FAIL: native function not loaded`.  Native runs skip the file only for a FILE-LEVEL `@EXPECT_FAIL`; a fn-level one skips just that fn and the siblings still run natively (loft#1311). |
| `// #warn <text>` | Anywhere | Older-style expected warning.  Still supported; `@EXPECT_WARNING:` is preferred for new tests. |
| `// @falsified-at: <ref>` | Header — **GATED** for every `tests/scripts/*.loft`, and written into every new suite cell | The falsification receipt: `make falsify GUARD=<file> [REF=<commit>]` proves the guard FAILS on the build it was written to catch (without `REF`, against the installed main — `make install-main`), and this records the answer (`@falsified-at: none — <reason>` when no such build exists).  `tests/doc_hygiene.rs` fails any scripts file without it (pre-existing files ride `tests/falsified.baseline`, a shrink-only ratchet).  The receipt also says how to score the guard again — CHANNEL, WITNESS and HOLDS, plus ARMED for a leak guard — checked by `scripts/falsify-review.py --check` with its own shrink-only `tests/falsified_docs.baseline`.  A ref run also WRITES the `@falsified-by:` patch `tests/falsified/<guard>.patch` (it replaces an older guard's receipt); a stale patch is refreshed with `scripts/receipts_ci.py --only "<guard>.patch"` — GUARDS.md § The patch receipt.  GUARDS.md § A guard that never failed is not a guard. |

**Diagnostic-format rule:** the `<substring>` for `@EXPECT_ERROR` and
`@EXPECT_WARNING` is a substring match against the rendered diagnostic.
Don't include the trailing ` at file:line:col` location — that's
appended by the renderer and would break when line numbers shift.  Just
the message text.

### File-level skip arrays

When a script can't run in one backend (rare; usually a known feature
gap), name it in the relevant skip array instead of marking the script
itself with `@EXPECT_FAIL`:

| Constant | When to add |
|---|---|
| `SUITE_SKIP` (in `wrap.rs`) | Used for "interpreter can't run this" — extremely rare since the interpreter is the reference backend. |
| `NATIVE_SKIP` (in `native.rs`) | For `tests/docs/`: native-specific feature gap. |
| `SCRIPTS_NATIVE_SKIP` (in `native.rs`) | Same as `NATIVE_SKIP` but for `tests/scripts/`. |

The library-test lists (`LIB_*_SKIP` in `wrap.rs`, `native.rs`, `html_wasm.rs`) and what every
entry must carry are TESTING.md § Every skip.

Prefer `@EXPECT_FAIL` for "this is broken right now" (single source of
truth in the script) and the skip arrays for "this backend
fundamentally can't run this kind of script" (orthogonal to the bug
status).

### When a `.loft` test is preferred over a Rust unit test

- The bug reproduces in a sequence of statements that already mirrors
  loft idioms (file I/O, struct construction, vector ops).
- You want both backends to assert the same behaviour without
  writing the assertion twice.
- The fix is in codegen / runtime, where backend divergence is the
  actual hazard.
- The compiler path synthesises a definition (a wrapper, a dispatcher, an
  instance): a `code!` snippet skips the two-pass stability check that
  `loft <file>` stops on, so only a `tests/scripts/` file guards it
  (TESTING.md § Macros, the H5 note).

### When a Rust unit test is preferred

- The behaviour is a pure parse-error (no runtime to verify) — use
  `code!(...).error(...)` in `tests/parse_errors.rs`, faster than
  spinning up both backends.
- You need precise control over a `Value` comparison or type — use
  `code!(...).expr(...).result(Value::Int(...))` in `tests/issues.rs`.
- The bug is in the testing harness itself.
- Cross-mode equivalence with byte-identical stdout matters (use
  `cross_mode!`).

---

## `#[ignore = "<reason>"]` conventions

An ignore is a ROUTING, never a resting place: the test still runs somewhere, or a named
condition removes it.  Two gates in `tests/doc_hygiene.rs` hold every `#[ignore]` (and
`#[cfg_attr(<cfg>, ignore = "…")]`) in `tests/*.rs` and `src/**/*.rs` to that — the full rule is
`doc/claude/TESTING.md` § Every skip:

- **The reason names the run it rides.**  `every_ignore_reason_says_how_it_runs` accepts a
  reason containing `--ignored` (run by hand — give the command), a nightly job (`miri.yml`,
  `ci.yml`), `on demand` / `manually` / `by hand`, or a platform (`Windows`).  A reason that
  only says WHY (`heavy`, `P207 — codegen bug`, `plan-14 phase 03`) fails it.  Add what ends
  the ignore as well — the issue or condition that removes it.
- **The ignore is listed.**  `ignored_tests_baseline_is_current` fails on any drift from
  `tests/ignored_tests.baseline`; regenerate it in the same commit:
  `python3 tests/dump_ignored_tests.py > tests/ignored_tests.baseline`.

```rust
#[test]
#[ignore = "lock-in for #2284, runs by hand: cargo test --test issues lock_2284 -- --ignored; un-ignore when #2284 is fixed"]
fn lock_2284_a_field_overwrite_keeps_a_frame_owned_capture() { … }
```

**A lock-in test** is the one deliberate kind: written in the same commit as a deferral that
affects user code, it asserts the post-fix behaviour of a today-broken shape and is ignored
with a reason like the one above, so the fix turns it green rather than being remembered.  When
un-ignoring, the commit message names the reason it retires.  The parked items it refers to
are indexed in `doc/claude/plans/DEFERRED.md` (every parked item) and
`doc/claude/USER_FACING.md` (the user-visible subset).

---

## Filing a bug you find while testing

Authoritative policy: `CLAUDE.md` § Bug-filing policy + `doc/claude/ISSUE_TRACKING.md`.
**Open bugs live as GitHub Issues now, not PROBLEMS.md rows** (PROBLEMS.md is the
closed/historical archive; the legacy `P###` ids survive only as references).

1. **Default is to FIX, not file.** A bug you surface while testing is the cheapest
   you'll ever fix — code paths warm, repro at hand: fix it + pin a regression.  File
   only when you are NOT fixing it now (it blocks the task, or it's M+/needs design).
2. **When you file → `gh issue create`** (the `bug_report` template): a minimal
   reproducer (expected vs observed per backend), `sev:` + `area:` labels, a
   **verified** `wa:*` workaround, a `hit-by:` label (`hit-by:loft` for your own find), and
   `silent-wrong` when the program answers wrong with nothing said.  The title names the
   target, never a measurement ([ISSUE_TRACKING.md](../../../doc/claude/ISSUE_TRACKING.md)).
   Not a PROBLEMS.md row.
3. **Do NOT file** for: clippy / formatter complaints (fix in-branch, note the commit);
   or a bug you fix in the SAME change (the
   fix + regression test ARE the record — close it with `Fixes #NNN`, don't also file).
4. **Pin every fix with a regression test.** Name it `p<NNN>_<short>` for a legacy
   P-id, or a suite cell `rules/<chapter>/<rule>/<issue>-<slug>.loft` for a GitHub issue; reference it in the
   commit (`Fixes #NNN`).

---

## Targeted regression — which suites to run

The commands are `CLAUDE.md` § Key commands: `./scripts/find_problems.sh` (the curated
default), `--changed [ref]` / `--subject <name>` for the tight loop, `--full`, and `make
after-fix` / `make after-join` for exactly what a change needs.  What that list does not say:

- **The default is curated by EXCLUSION, not inclusion** — nobody can predict which binary
  catches a bug, so the default runs everything except the `HEAVY_BINARIES` list in
  `scripts/test_subjects.sh` (slow AND few tests).  Subjects are binary-name PATTERNS there, so
  a new binary joins the subject its name matches; they are a convenience for tight loops, not
  the safety mechanism.  Current counts and timings live in that script — don't trust a copy.
- **CI runs the whole suite on every PR** (all shards required), so nothing the default skips
  can be skipped on the way to main.
- **After the targeted set:** `cargo fmt --all`.  Every PR run has both clippy legs, so neither
  is run here just to prove what that run proves (owner).  Run one while a fix is aimed at it, and
  `cargo clippy -- -D warnings` before a parser or lowering commit is handed to a PR session; the
  leg that finds lint debt in conditionally compiled paths is
  `cargo clippy --no-default-features --all-targets -- -D warnings`.

---

## When the targeted set isn't enough

For multi-subsystem changes (compiler refactors, ABI changes, big
plans crossing parser+codegen+runtime), use the background full-run:

```bash
./scripts/find_problems.sh --bg     # detached curated run; add --full for every test
./scripts/find_problems.sh --peek   # mid-run stats
./scripts/find_problems.sh --wait   # block until done
```

`/tmp/loft_problems.txt` gets a structured summary (FAILED list,
stdout blocks, SIGSEGV context, wrap-suite `--nocapture` re-run if
a crash masks a `.loft` filename).  See
[RUNNING_TESTS.md § Preferred shape](../../../doc/claude/RUNNING_TESTS.md) for the
full rationale.

---

## Naming conventions

- `p<NNN>_<short_describe>` — regression test for P<NNN>.  Lives in
  the binary that exercises the relevant code path (most often
  `issues.rs` or `parse_errors.rs`).
- `<feature>_<aspect>_<expected>` — feature tests.  E.g.
  `tuple_match_binding`, `tuple_compound_assign_rejected`.
- `e<elem>_d<dest>_<sub>` — tuple-matrix cells.  Don't reuse this
  prefix outside `tests/tuple_matrix.rs`.

The `should_panic` attribute is rare — most negative behaviour goes
through `.error()` / `.warning()` on `code!`.  Reserve `should_panic`
for runtime panics that have no diagnostic-printing path.

---

## Pre-flight checklist for a new test

- [ ] Picked the right binary (matches the failing-shape).
- [ ] Used `code!` for unit tests, `cross_mode!` for runtime + cross-backend, `expr!` for one-liner expression results.
- [ ] If `#[ignore]`, the reason follows § `#[ignore]` conventions above.
- [ ] If pinning a P-id fix, the test name starts with `p<NNN>_`.
- [ ] If un-ignoring, the commit message names the reason being retired.
- [ ] Ran the targeted-suite list, not the full suite, unless the change is multi-subsystem.
- [ ] `cargo fmt --all` applied.
- [ ] No `->` arm separators in any `match` (use `=>`).
- [ ] No `cross_mode!` body shorter than `fn test() { … }` (the harness appends `fn main`, nothing else).
- [ ] If introducing a new `tests/*.rs` binary, its name matches a subject pattern in `scripts/test_subjects.sh` (or extend one).
- [ ] If adding a `.loft` test, picked the right home: a language-suite cell (the default), `tests/docs/` (also drives HTML), or `tests/scripts/` only when something in this repo names the file.
- [ ] `tests/docs/*.loft` files have both `@NAME:` and `@TITLE:` header comments.
- [ ] The test names the `@FR-` rule it guards in its header (`suite_curate.py uncited --check` stays green).
- [ ] Every new suite cell and `tests/scripts/*.loft` records `@falsified-at:` (run `make falsify` — the doc_hygiene gate fails without it).
- [ ] `@EXPECT_ERROR:` / `@EXPECT_WARNING:` substrings do NOT include the `at file:line:col` tail.
- [ ] `@EXPECT_FAIL` placement is correct: file-level only when the comment is in the header above the first declaration; fn-level only when the comment is the line(s) immediately above the target `fn`.
- [ ] Every new defined `.loft` test passes both self-hosted halves (`python3 selfhost/bench/lil_check.py <file.loft>`); never add a new test to the shrink-only `selfhost/bench/loft_in_loft.fails.tsv` baseline.

---

## Cross-references

- [RUNNING_TESTS.md](../../../doc/claude/RUNNING_TESTS.md) — runtime debugging knobs:
  `LogConfig`, `LOFT_LOG`, dump file format, `LOFT_DUMP_DEPTH`.
- Parser tracing (`LOFT_TRACE`) — the [loft-debug skill](../loft-debug/SKILL.md) § Parser
  tracing.
- [ISSUE_TRACKING.md](../../../doc/claude/ISSUE_TRACKING.md) — where bugs
  live (open → GitHub Issues, closed → PROBLEMS.md archive) + the item
  lifecycle.  Run `gh issue list` before filing a new one.
- [DEVELOPMENT.md](../../../doc/claude/DEVELOPMENT.md) — branch policy,
  commit ordering, push gate.
- [loft-write skill](../loft-write/SKILL.md) — for the loft-source
  side of test bodies (types, syntax, error→fix table).
- `tests/testing.rs` — `code!` + `expr!` macro source.
- `tests/common/cross_mode.rs` — `cross_mode!` harness source.
- `tests/native.rs` — the C-backend script and doc runner (`run_on_c`, `run_all_on_c`).
