<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Testing loft

Where a test of the loft interpreter goes, and how to write it: the Rust harness, the `.loft`
suites, the generated and matrix tests, and the gates every test passes through.

| Question | Doc |
|---|---|
| How do I run the suite, and read what failed? | [RUNNING_TESTS.md](RUNNING_TESTS.md) |
| Does my guard actually catch the defect it names? (`make falsify`) | [GUARDS.md](GUARDS.md) |
| What stops a run that loops, grows or reads out of bounds? | [RUN_BOUNDS.md](RUN_BOUNDS.md) |
| How do I run the tests that need a database server, valgrind, a display or a browser? | [TEST_ENVIRONMENTS.md](TEST_ENVIRONMENTS.md) |
| How does a loft user test their own program (`loft test`)? | [LOFT_TEST.md](LOFT_TEST.md) |
| Which diagnostics may a test's `--deny-warnings` fail on? | [DIAGNOSTICS.md § Diagnostic tiers](DIAGNOSTICS.md#diagnostic-tiers--what---deny-warnings-may-fail-on) |
| What was measured and decided before (the record) | [TESTING-history.md](TESTING-history.md) |

## Overview

The suite has three homes for a test, in the order to reach for them:

1. **A cell in the language suite** (`loft-lang/loft-suite`, checked out beside this tree):
   a self-contained loft program under the formal rule it exercises,
   `rules/<chapter>/<rule>/<file>.loft`, run on both backends through `loft --tests` by
   `make suite` here and by the required `Language suite` check on every PR (@PLN193).  The
   default home for a new language test.  **`tests/scripts/*.loft`** keeps only the programs
   something in this repository names ([§ `tests/scripts/`](#testsscripts--the-programs-this-repository-names)).
2. **`tests/docs/*.loft`** — the user documentation: each file is a page and a runnable
   program.
3. **`tests/*.rs`** — Rust integration tests, for what a script cannot express: an exact
   diagnostic set, a Rust API, a compiler internal, a process-level fixture.

A Rust `code!` test also writes `tests/generated/<file>_<name>.rs`, the native Rust the code
generator emits for that snippet.  It is an inspection artefact that codegen tests read, not
a test that anything compiles ([§ Generated Test Files](#generated-test-files-testsgenerated)).

---

## Entry Points

### `tests/*.rs` — interpreter test files

Each file directly in `tests/` is its own Cargo integration-test binary (more than 350 of
them); `./scripts/find_problems.sh --list-subjects` groups them by subject.  A new Rust test
joins an existing binary of its subject ([§ Design intent and growth policy](#design-intent-and-growth-policy)).
The files every other test builds on:

| File | Contents |
|---|---|
| `testing.rs` | The `code!` / `expr!` framework; a module, not a runnable target |
| `wrap.rs` | Runs `tests/docs/`, `tests/scripts/`, `tests/comparisons/` and the library suites on the interpreter |
| `native.rs` | The same corpora under `--native` |
| `common/cross_mode.rs` | The `cross_mode!` harness: one cell, both backends, identical stdout |
| `parse_errors.rs` | Diagnostic fixtures that assert an exact error set |
| `issues.rs` | Minimal reproducers for issues (see [PROBLEMS.md](PROBLEMS.md)) |

A file that uses the framework includes `mod testing;`.

### Leak gate (`run_test` in `wrap.rs`)

After running a `.loft` file's functions, `run_test` calls
`state.collect_store_leaks()` and **hard-fails** if any heap store is unfreed at
program exit — making the `tests/scripts/` + `tests/docs/` corpus a leak
regression net (a new scope-free leak in any covered file breaks CI).  The allow
list, `SCRIPTS_LEAK_ALLOW`, is empty: a file that legitimately leaks at program end goes there
with a one-line rationale, and any other leak is a missing free to fix.  The complementary **native** leak gate runs generated
binaries with `LOFT_NATIVE_LEAK_CHECK=1` (`tests/leak_cases.rs`,
`tests/common/cross_mode.rs`); the dedicated shape corpus lives in
`tests/leak.rs`.

**`loft --tests <file>` warns, unarmed (#3204).**  Every function that returns cleanly is asked
about its stores, on both backends, and a residue prints `Warning: <fn>: N stores not freed at
program exit: …` while the test still passes.  `LOFT_LEAK_CHECK=1` (interpreter) and the
native child's `LOFT_NATIVE_LEAK_CHECK=1`, which the runner always sets, make the residue FAIL the
test: that armed form is the gate.  A leak regression guard
that must fail on a leak is still checked with `LOFT_LEAK_CHECK=1 loft --tests <file>` or
`cargo test --test wrap`, since an unarmed `ok` now says only that the leak is a warning.

---

## The Testing Framework (`tests/testing.rs`)

### Macros

```rust
code!("loft source code")   // parse and run a block of loft code
expr!("loft expression")    // shorthand: wraps the expression in a test() fn
```

Both macros call into `testing_code` / `testing_expr`, which construct a `Test` struct and capture the Rust function name via `stdext::function_name!()`. The function name is parsed to extract:

- **`self.name`** — the short function name (e.g. `define_enum`)
- **`self.file`** — the containing module name (e.g. `enums`)

These two strings name the generated file and the dump.

⚠ **A `code!` snippet is parsed as STDLIB SOURCE, and some behaviour is gated on that.**  The
macro parses against the cached stdlib `Data`, so the snippet's source IS `STD_SOURCE`, and any
feature whose gate reads `source != STD_SOURCE` is OFF inside it (`e2_rewrite_enabled` is one:
a nullable element such as `vector<Color?>` is refused in `code!` and compiles as a user file).
Which half a question falls in is not visible from the snippet, so a cell whose subject is a
nullable ELEMENT belongs in `tests/scripts/`, and **a `code!` cell about nullability is run
against the pre-fix build before it is trusted**.

⚠ **A `code!` snippet skips the two-pass check (H5).**  `Parser::parse_str` runs both passes
without `assert_pass2_def_attr_stable`, so a definition minted on pass 2 alone — which `loft
<file>` stops on as an internal compiler error — passes a `code!` test.  A feature whose
compiler path synthesises a definition (a wrapper, a dispatcher, an instance) is guarded from
a `tests/scripts/` file, which goes through `Parser::parse` and so through the check.

### The `Test` struct

```rust
pub struct Test {
    name: String,         // short test name
    file: String,         // module / file name
    expr: String,         // loft expression to evaluate
    code: String,         // loft code block (may be empty)
    warnings: Vec<String>,
    advice: Vec<String>,
    errors: Vec<String>,
    fatal: Vec<String>,
    sizes: HashMap<String, u32>,
    result: Value,        // expected interpreter result
    tp: Type,             // expected type (when needed)
    expected_slots: Option<String>,  // the stack-slot layout `.slots()` pins
}
```

### Builder methods

Tests are configured with a fluent builder API before the `Test` is dropped:

| Method | Purpose |
|---|---|
| `.result(Value::...)` | Assert the `test()` function returns this value |
| `.tp(Type::...)` | Override the inferred result type (needed for booleans, enums) |
| `.expr("...")` | Set the loft expression (shorthand for a `test()` routine) |
| `.error("...")` | Expect a specific parse/type error (repeatable) |
| `.fatal("...")` | Expect a fatal parse error |
| `.warning("...")` | Expect a specific warning (repeatable) |
| `.advice("...")` | Expect a specific advice (repeatable); asserts the tier, not only the text |
| `.slots("...")` | Pin the stack-slot layout of `n_test`; `.slots("")` panics with the computed layout to paste back |

The diagnostic set must match EXACTLY: a warning the snippet emits and the test does not
name fails it.

### Execution model — `Drop`

**All test logic runs inside `impl Drop for Test`.** There is no explicit `.run()` call; the test executes automatically when the `Test` value goes out of scope at the end of the `#[test]` function.

The `drop` implementation:

1. Constructs a `Parser` from the cached default library (`default/`).
2. Appends a synthesised `test()` function (see below) when `.expr()` or `.result()` was set.
3. Parses the combined loft source via `p.parse_str(...)`.
4. Validates struct sizes against any `.sizes` entries.
5. Calls `assert_diagnostics` — panics if the actual warnings/advice/errors do not exactly
   match the expected set — and stops if parsing failed.
6. Runs `scopes::check` (scope/type analysis).
7. Calls `generate_code` (writes `tests/generated/`), in every build profile.
8. Runs `byte_code`, checks `.slots()` when set, and executes `test`.
9. **Debug builds only:** logs bytecode and execution trace to `tests/dumps/<file>_<name>.txt`.

With `--features emit-repro`, the assembled source is also written to
`/tmp/loft-repro/<test>.loft` before parsing, so a failing test replays standalone.

### Synthesised `test()` function

When `.expr("...")` and `.result(...)` are both set, the framework generates a loft snippet:

```loft
pub fn test() {
    test_value = { <expr> };
    assert(
        test_value == <result>,
        "Test failed {test_value} != <result>"
    );
}
```

When `.result()` is `Value::Null` with a non-unknown type (i.e. testing that the expression returns null), it generates:

```loft
pub fn test() {
    <expr>;
}
```

---

## Validation matrices (`tests/{tuple,template,…}_matrix.rs`)

A **validation matrix** is a test binary that systematically covers
a 2-axis grid of language-feature interactions, with every cell
running under both backends (interp + `--native`) via the
`cross_mode!` harness in `tests/common/cross_mode.rs`.

The family is `ls tests/*_matrix.rs`; two of them, as examples of the shape:

| Binary | Plan | Axes | Cells |
|---|---|---|---|
| `tests/tuple_matrix.rs` | @PLAN14 | element type × destructure shape | tuple bug surface |
| `tests/template_matrix.rs` | @PLAN17 | T-parameter usage × bound shape | bounded-generic / interface surface |

### Pattern

- **Every cell runs by default** (@PLN114).  A whole matrix takes seconds; an `#[ignore]`d
  cell is a cell nobody runs, and the defects the matrices exist to find sat behind that
  attribute until the set was run by hand.
- **Cell name encodes the matrix coordinate** so the test name
  identifies the cell at-a-glance (e.g. `u3_b1a_addable_inline_pair_with_sum`
  = T-usage U3 × bound B1 Addable × specific shape).  Naming
  conventions are per-plan (@PLAN14 `e<E>_d<D>`, @PLAN17
  `u<U>_b<B>_…`) to avoid cross-binary collision.
- **PASS / FIX / CLOSED** — every cell is one of three states.
  PASS = cell is covered by a passing test; FIX = cell needs
  implementation work, tracked as a `#[ignore]`d test that's
  expected to start passing once the fix lands; CLOSED = design
  decision (no cell test; reason recorded in `DESIGN_DECISIONS.md`).
- **Bug yield is the headline metric.**  Each filed issue blocks plan acceptance; each PASS
  cell becomes a regression net.

Run a whole matrix:
```bash
cargo test --release --test template_matrix
```

A single cell:
```bash
cargo test --release --test template_matrix u3_b1a_addable_inline_pair_with_sum
```

The `cross_mode!` macro (heavy-by-default) is documented in detail
in [`.claude/skills/loft-test/SKILL.md`](../../.claude/skills/loft-test/SKILL.md)
§ "The `cross_mode!` macro" — read that before authoring matrix
cells.

The historical per-plan matrix definitions and bug-discovery records are in the closed plans
[`plans/finished/14-tuple-validation/`](plans/finished/14-tuple-validation) and
[`plans/finished/17-template-validation/`](plans/finished/17-template-validation).

---

### The slot matrix — a new operator or keyword adds a row

`scripts/slot_matrix.py` (@PLN221) is a third kind of matrix: it is generated, not written.
`scripts/syntax_slots.tsv` lists every operand position of the syntax and
`scripts/syntax_fillers.tsv` the forms of expression that go into one.  Each cell is one
statement with one counted operand, checked on the interpreter and the C backend for how
often the operand ran, the order, the result against the same statement with the operand
bound to a local first, and leaks.

What a change owes it:

- **New syntax** — an operator, a keyword, a `#` attribute — adds the slot row for the
  operand it takes, or a line in `scripts/syntax_outside.tsv` saying why it takes none.
  `doc_hygiene`'s `every_lexeme_has_an_operand_slot_or_a_reason` fails until it does.
- **A new slot row** adds its line to `scripts/syntax_expect.tsv`: the fields the plain
  statement must leave changed, computed BY HAND.  `slot_matrix.py expect --propose` prints
  what the compiler answers, as a proposal to check and never as the expectation.
- **A fix** that makes listed cells pass removes their lines from
  `scripts/slot_matrix.baseline` (`slot_matrix.py gate --update`, then read the diff: it
  must only remove lines; the update is a full run, every cell on both backends, where
  the tests compile only a sample).  `tests/slot_matrix.rs` fails on a failing cell that is not listed,
  and on a listed cell that passes again; its output says which of the two it is.

`make slot-matrix` runs the rows; `slot_matrix.py cell` and `expr` try a shape without
touching a table.  The method is [STABILITY_METHOD.md § The slot
matrix](STABILITY_METHOD.md#the-slot-matrix--the-walk-that-is-generated), the reference
[SLOT_MATRIX.md](SLOT_MATRIX.md).

### The return matrix — a new way of returning adds a row

`scripts/return_matrix.py` (@PLN236) is generated the same way, for one question: does a
function that answers `T?` answer the same value whichever way it hands it back?  Its cells
are kind of result × where a hit's value comes from × way of returning, each read at two
use sites, and the expected answer comes from a model written from the world's definition
(`@FR-F-Ret`, `@FR-N-Road`).  Each program first prints the world with no function return
involved; a run whose world differs from the model fails as a whole.

- **A new way to leave a function**, or a new kind of value a function can answer, adds its
  entry to `WAYS` or `KINDS` in the script, with the model of what it prints.
- **A fix** removes its lines from `scripts/return_matrix.baseline` (`return_matrix.py gate
  --update`, then read the diff).

`return_matrix.py run --backend both` is the whole matrix (minutes, the C backend the slow
half); `cell <kind.origin.way>` prints one cell's program and runs it alone; `selftest`
proves a run can fail.

## Generated Test Files (`tests/generated/`)

`Test::generate_code`, called from `Drop::drop`, writes these in every build profile, so a
codegen-inspection test can read them under `cargo test --release`.  They are git-ignored,
cleared by `make test`, and compiled by nothing: a `tests/` subdirectory is not a Cargo
test target.

### `tests/generated/<file>_<name>.rs`

Written only when a test has a non-null `.result` or a non-unknown `.tp`, named after the Rust
module and the test function: `call_with_null` in `tests/expressions.rs` writes
`tests/generated/expressions_call_with_null.rs`.  It holds the crate-level `#![allow]`s, the `use loft::…`
imports, an `init` that rebuilds the whole type schema (default library plus the test's own
types), the functions reachable from `n_test` (`output_native_reachable`), and a
`#[test] fn code_<name>()` that calls `init` and `n_test`.

---

## The drop gate (`tests/ownership_drop_gate.rs`)

**What it checks.** `formal/heap.md (H-Drop)`: a droppable resource is released exactly once,
at the death of the record that owns it; and `(H-Drop-Not)`: the places that rule names release
nothing.  The free-side instruments — `LOFT_POISON`, the leak check, the store records' free checks —
cannot see a drop: each is clean on a program that runs a hook twice or never.  So this gate
scores the release itself.

**How a cell reports.**  Each cell is a small generated program.  Its resource type prints
`M<id>` when a resource is minted, `D<id>` when the hook runs and `R<id>` when the program
reads it; `X<id>` marks a resource `(H-Drop-Not)` leaves to the author.  A copy keeps the id,
so one id names one resource across all of its copies.  `score` turns the trace into findings:

| kind | meaning |
|---|---|
| `DOUBLE` | released more than once |
| `LOST` | never released |
| `EARLY` | released, then read again |
| `LATE` | released after its cell returned |
| `UNMINTED` | released an id that was never minted — the hook read freed memory |
| `RELEASED_NOT` | released a resource marked `X` |
| `REFUSED` / `CRASHED` | did not compile, or stopped inside the cell — never scored as clean |
| `EMPTY` / `REMINT` | a fault in the harness: the cell minted nothing, or two resources share an id |

The generator never states an expectation — the trace does — so a new cell needs no expected
value.  A new axis is a row in `SOURCES`, `DESTS` or a `COAL_*` table; a hand-written shape goes
in `pilot_cells`.

**Every cell runs in its own process.**  A doubled release corrupts what later code in the same
process sees: a cell that is clean on its own loses its release when it runs after a doubling
one.  So a batch result is not a measurement of any one cell.  On Linux an interpreter cell runs
under a 2 GiB address-space limit, because `LOFT_MEMORY_LIMIT` ([RUN_BOUNDS.md § Store-memory ceiling](RUN_BOUNDS.md#store-memory-ceiling-loft_memory_limit)) is armed only under
`loft test`, and a corrupt length can allocate without bound.

**The baselines.**  `tests/ownership_drop_gate.baseline` (interpreter) and
`tests/ownership_drop_gate.native.baseline` list every cell that is not clean, as
`cell KIND,KIND`.  A line is an open defect registered in `formal/heap.md` (`D-heap-1`,
`D-heap-7`; the entries are in `formal/heap-history.md`) — not accepted behaviour.  The test fails on a NEW line (a cell that now releases
wrongly, or differently) and on a GONE line (a fix: retire the line in the same commit).  A
missing baseline fails; it is never written on first sight.  Each run also prints every cell
where the two backends disagree.

```bash
cargo test --test ownership_drop_gate                            # both legs, dev profile
LOFT_BLESS_DROP_GATE=1 cargo test --test ownership_drop_gate     # only after reading the diff
```

The native leg is sixteen tests (`every_cell_releases_each_resource_once_on_native_0..15`, every 16th
cell from each offset) so no test outgrows the per-test duration gate.  Each checks, and under
`LOFT_BLESS_DROP_GATE=1` rewrites, only its own cells' lines of the one native baseline — a merge
under a lock file, so the bless command is unchanged and parallel chunks cannot clobber each other.

⚠ **A second instrument records the same fact.**  `tests/double_move.rs` also runs its cells with
the refusal off and hard-codes each one's release and `double-move` warning counts, so a change
that moves a release decider moves BOTH.  Re-blessing the drop gate while leaving it unmeasured
ships its reds to whoever joins next.  Run `--test double_move` beside the gate, and re-measure its counts from the
program's own `DROP:` lines, not from the assertion that failed first.

**The lease verdicts.**  `formal/heap.md`'s copy-lease rules give every cell a verdict
(`lease_verdict`): `Once` (every copy is a move, a view or a fresh value) or `Refused` (a copy
whose value is still used), or `Open` naming the plan's
question that decides it.  `every_cell_disagreeing_with_the_lease_rules_names_its_open_deviation`
reads both baselines and requires each `Once` cell that releases wrongly to be listed under
exactly one OPEN deviation (`LEASE_DEVIATIONS`), and each listed cell to still fail — so a fix
retires its cell from the list in the same commit, and a deviation closed in the register while a
cell still measures it fails.  `the_census_names_the_copy_each_cell_makes` runs
`LOFT_DROP_COPY_CENSUS` over every cell: a copied structure is reported from its root, a view
reports nothing, a program with no hook reports `0 sites`, and each of the census's two verdict
columns is held to its own hand-derived oracle.  `lease=` — the rule read off the line — refuses in
exactly the cells `lease_verdict` refuses (201 of 276) and in no `Once` cell; `liveness=` — whether
the copied value is used afterwards, kept for `(H-Elide)` — refuses in exactly the cells
`liveness_verdict` refuses and never reports `unreached`.  An `item` site (a droppable placed in a
tuple literal) is a placement the rule judges, not an emitted copy, so it is not held to a root.
`every_emitted_copy_of_a_droppable_has_a_lease_verdict` compiles every cell with the census and
`LOFT_COPY_MANIFEST` on, through the interpreter and the native generator, and requires every copy
of a droppable a generator EMITS to carry a census verdict — the copies the IR never shows are
where a refusal built on the IR alone would leak.

**It can fail.**  `the_scorer_names_each_kind_of_wrong_release` feeds a hand-written trace for
each kind, and `every_cell_is_distinct_and_mints` rejects a cell that could only ever be clean.
Against the compiler, a change to a release hand-off moves exactly the cells that ride it,
on each backend — a move in a cell nobody expected is the finding.

## `tests/wrap.rs` — shared runner for docs and scripts tests

`run_test(path, debug)` is the core of every test in `tests/wrap.rs`:

1. Creates a `Parser`, loads the default library, parses the given `.loft` file.
2. Checks diagnostics against `// #warn`, `@EXPECT_ERROR`, and `@EXPECT_WARNING`
   annotations.  An unexpected error or an unclaimed warning fails the test.
3. If the file has `@EXPECT_ERROR` annotations, the Rust suite attributes each error to its
   enclosing function, blanks that cell and re-parses (loft#1242), so a refusing cell and a
   running cell share a file and both are checked.

   ⚠ **The CLI does not do that peel.** `loft --tests <file>` on a mixed file runs the
   refusal cells and SKIPS every running one, silently — a deliberately broken assertion
   in such a file still reports `ok`.  So verify a mixed guard through
   `cargo nextest --test wrap loft_suite`, or **keep the two kinds in separate files**,
   which is what the two `the-reference-par-…` guards do and why they are a pair.
4. Runs `scopes::check` and `byte_code` inside `catch_unwind`.  If the compiler
   panics and the file has `@EXPECT_FAIL` annotations, the panic is tolerated.
5. Discovers every zero-parameter user function and calls each inside `catch_unwind`
   (`main` included), so a failing assert in one does not stop the rest.  Functions
   annotated `@EXPECT_FAIL` tolerate panics.

   **The CLI runner's rule is not this one** (loft#1010).  `loft --tests` / `loft test`
   run only the `#test` functions of a file that marks any (`@FR-F-Test`; a name means
   nothing); a file that marks none has every zero-parameter function run and counted,
   `main` included
   ([LOFT_TEST.md § Writing tests](LOFT_TEST.md#writing-tests)).  The two rules are not
   interchangeable, which is why loft#1010 is a decision rather than a patch.
6. In debug builds, writes a bytecode dump to `tests/dumps/<filename>.txt` first.
   If `debug = true`, also writes an execution trace using `execute_log`.

### Annotations supported by `wrap.rs`

| Annotation | Scope | Effect |
|---|---|---|
| `// #warn <text>` | File | Warning must appear; missing → fail |
| `// @EXPECT_ERROR: <text>` | Per-function or file header | Parse error containing `<text>` must appear; missing → fail |
| `// @EXPECT_WARNING: <text>` | Per-function or file header | Warning containing `<text>` must appear; missing → fail |
| `// @EXPECT_FAIL: <text>` | Per-function (before `fn`) or file header | Runtime panic is tolerated |

**Every expectation must match.**  An `@EXPECT_ERROR` or `@EXPECT_WARNING` whose diagnostic
does not appear fails the file (loft#929), and the check runs even when the file produced NO
diagnostics at all.  **One diagnostic answers one expectation**, in both harnesses: two cells
expecting the same text need two reports, and under `loft test` a cell's expectation first
takes a report located in its own function, so a failure names the cell that went quiet
(`tests/expectation_credit.rs`).

**An expectation claims only what it names.**  Under `loft test` / `--tests` — the path a
library's CI takes, with `LOFT_DENY_WARNINGS=1` — an `@EXPECT_WARNING` quiets the warnings
containing its text and nothing else: every OTHER warning in the file is printed and fails
`--deny-warnings` exactly as in a file with no expectation (@C123;
`tests/post_scope_lints_under_tests.rs`,
`an_expected_warning_does_not_exempt_the_other_warnings_in_its_file`).

The rule is per ANNOTATION, not per file, and that distinction is the whole of it.  An
annotation written above a `fn` binds to that function; only one written ahead of every
`fn`/`struct`/`enum` is file-level.  Both kinds are scored by the same predicate — the
declared substring must appear in some error the file produced.  Asking instead whether the
file produced *any* error would credit every annotation in a file that errs anywhere.

Two directions have to hold, and only together do they mean anything:

* **every ERROR is claimed** by some annotation — this is what catches a diagnostic that
  was reworded, since the new text matches nothing and is reported as unexpected;
* **every ANNOTATION is matched** by some error — this is what catches a refusal that
  stopped being emitted at all.  Nothing else can: the annotation goes unmatched while
  every error present is still claimed, so the file looks exactly like one that passed.

The second is the one worth the machinery.  A guarantee lapses, the annotation asserting it
survives, and a suite checking only the first direction goes on reporting that the
guarantee holds.  `tests/expectation_credit.rs` pins both, and its control row pins that a
file whose expectations are genuine is still green — without which a harness that refused
every annotated file would satisfy the rest.

### An error fixture asserts ONE pass, never both

`Parser::parse` runs pass 2 only when pass 1 finished without an error:

```rust
let lvl = self.lexer.diagnostics().level();
if lvl != Level::Error && lvl != Level::Fatal { /* pass 2 */ }
```

A large share of loft's diagnostics are emitted by `!first_pass` code — `Unknown variable`,
the const/`&` checks, match exhaustiveness, the @PLN25 N-Store family, the type-mismatch
messages.  **One pass-1 error therefore silences every pass-2 diagnostic in the same
file**, and an `@EXPECT_ERROR` for one of those can never match, however correct its
wording.

So a fixture holds pass-1 errors OR pass-2 errors.  The split is visible in the naming:

| Pass 2 (needs a clean pass 1) | Pass 1 (aborts before pass 2) |
|---|---|
| `102-expected-errors.loft` | `102b-pass1-expected-errors.loft` |
| `36-parse-errors.loft` | `36b-pass1-parse-errors.loft` |
| `35b-format-errors-unknown-var.loft` | `35-format-errors.loft` |

Pass 1 emits the lexer's own errors (`Misplaced '_' in number literal`), the definition
and type checks (name conflicts, camel-case, `Undefined type`), and everything
`typedef::fill_all` reports (type cycles, the reserved-`key` hash guard).  When a new
`@EXPECT_ERROR` does not fire, check which half it landed in before rewording it.

### Whole-program lints run here too

`warn_dead_stores`, `warn_double_move` and `warn_lost_temp_writes` run in `run_test` in the
same window `src/main.rs` uses — after `Parser::parse`, before `scopes::check`.  So this
suite confirms their warnings and catches their false positives, as the CLI does (loft#929).

**Annotation placement rules** (same as `test_runner.rs`):
- An annotation directly before a `fn` line (no blank lines between) binds to that function.
- An annotation in the file header (before any `fn`/`struct`/`enum`) is file-level.
- A blank line between the annotation and the `fn` clears the pending annotation.

`LOFT_LOG` is respected: `LogConfig::from_env()` is called in `run_test` exactly as in `testing.rs`.

Named test entrypoints in `tests/wrap.rs`:

| Test name | What it runs | Notes |
|---|---|---|
| `dir` | All `tests/docs/*.loft` files + HTML doc regeneration | Skips files listed in `SUITE_SKIP` |
| `comparisons` | All `tests/comparisons/*.loft` files | The comparison pages' claims |
| `loft_suite_00` … `loft_suite_15` | `tests/scripts/*.loft`, split in sixteen chunks, each held to a 220 s CPU budget (`common::timing::Suite`) | Skips files in `ignored_scripts()`; `loft_suite_chunks_cover_the_corpus` pins the count |
| `loft_suite_whole_corpus` | The whole corpus in ONE process, in order | `#[ignore]`d — the nightly release-gate job; `LOFT_SCRIPT_FIRST` / `LOFT_SCRIPT_LAST` bisect over it |
| `library_suite` | The library packages' own tests | Skips per `LIB_PKGS_SKIP` / `LIB_TESTS_SKIP` |
| one per topic file | `integers` → `01-integers.loft`, `files` → `19-files.loft`, … | The `script_test!` list in `tests/wrap.rs` |
| `last` | `tests/docs/16-parser.loft` | — |
| `threading` / `logging` | `tests/docs/19-threading.loft` / `20-logging.loft` | — |
| `file_debug` | `tests/docs/13-file.loft` with execution trace | — |
| `parser_debug` | `tests/docs/16-parser.loft` with execution trace | — |

Run one topic file with `cargo test --test wrap <name>`, e.g. `cargo test --test wrap files`.

### WRAP_LOCK — serialisation guard

All `#[test]` functions in `wrap.rs` acquire a process-wide `static Mutex<()>` (`WRAP_LOCK`)
before calling `run_test`. This prevents two tests from executing the same script concurrently
when Cargo runs the test binary with multiple threads (the default). Without this guard,
for example, `loft_suite` and `files` would both execute `19-files.loft` at the same time,
causing filesystem races.

The lock is poisoning-tolerant (`unwrap_or_else(|e| e.into_inner())`): a panicking test
releases the lock and the next test can proceed.

`WRAP_LOCK` only covers one process, and nextest runs every test in a process of its own. Each
program runs from the repository root, so a file it writes by a relative name is shared by
every harness that runs it. `wrap::dir` (the interpreter) and `native::native_dir` (the compiled
binary) run the same `tests/docs` pages at the same time, and `13-file.loft`'s `test.bin` was
read back by the other one (loft#1724). So each RUN also holds `common::source_run_lock(path)`,
a cross-process `flock` keyed by the program's absolute path. It serialises only runs of the
same file, and never across two checkouts. `wrap::run_test` and `native::run_native_job` take
it. The wasm runner does not: `wasmtime` gets no preopened directory, so it cannot write any.

### Every skip says why, how it runs instead, and when it ends

An ignore or a skip is a ROUTING, never a resting place: the test still runs somewhere, or a
named condition removes the entry. Each class has one home and a guard.

- **`#[ignore = "…"]` and `#[cfg_attr(<cfg>, ignore = "…")]`** — every one in `tests/*.rs`
  and `src/**/*.rs` is listed in `tests/ignored_tests.baseline`
  (`doc_hygiene::ignored_tests_baseline_is_current` fails on any drift; regenerate with
  `python3 tests/dump_ignored_tests.py > tests/ignored_tests.baseline`), and every reason
  names the run it rides — `doc_hygiene::every_ignore_reason_says_how_it_runs` accepts
  `--ignored` (by hand, with the command), a nightly job (`miri.yml`'s `release-gate-sweeps`,
  `ci.yml`'s `test` job step "Differential oracle"), `on demand` / `manually`, or a platform
  (`Windows`: the `cfg_attr` ignores whose guard is the resource cap the platform lacks).
  `make release-checklist`'s `A-ignores` reads the same file. A reason that only says WHY
  (`heavy`, `a measurement`) fails the guard until it also says where the test runs.
- **Suite skip lists** — `wrap.rs::{SUITE_SKIP, LIB_PKGS_SKIP, LIB_TESTS_SKIP}`,
  `native.rs::{NATIVE_SKIP, SCRIPTS_NATIVE_SKIP, LIB_PKGS_NATIVE_SKIP, LIB_TESTS_NATIVE_SKIP}`,
  `html_wasm.rs::{LIB_PKGS_WASM_SKIP, LIB_TESTS_WASM_SKIP, LIB_PKGS_NODE_SKIP,
  LIB_PKGS_WASMTIME_SKIP}`. An entry carries the open issue that explains it and the
  condition that removes it.  A test that fails on one backend and passes on the other is
  never simplified, split or rephrased to pass: the failure is the signal of the backend's
  gap, so the backend is fixed or the test takes a skip entry. The live entries are two: `75-native-stub.loft` in
  `SCRIPTS_NATIVE_SKIP` (the native generator refuses a whole file for one `#native` function
  with no library; a limit of that generator by design, ended when it answers per function),
  and `process/{run,start,lines}.loft` in `LIB_TESTS_WASM_SKIP` (a browser page and a WASI
  guest have no processes — the platform's limit, with no end condition).
  **Check an entry's blocker STATE before trusting it**: an entry outlives its blocker
  silently, and an inert entry reads exactly like an open gap.
- **`tests-network/`** — the `web` fixture keeps its live-network tests
  (`tests/fixtures/libs/web/tests-network/http.loft` and the `ws_*.loft` echo regressions) in
  a directory no suite walks, because they need a reachable host. Run them by hand against
  the echo server in `tools/zt-c-web-staging/README.md` § Verification, from a copy OUTSIDE
  the lib tree (inside it, `--lib` auto-discovery double-resolves). The class ends when CI
  gains a network leg.

### LOFT_DUMP — controlling debug output in docs/scripts tests

In debug builds, `run_test` (called by `dir`, `loft_suite`, `threading`, etc.) normally
writes a bytecode dump to `tests/dumps/<filename>.txt`. Set `LOFT_DUMP=1` in the environment
to enable this write for non-debug (`debug=false`) test runs:

```bash
LOFT_DUMP=1 cargo test --test wrap dir   # writes bytecode dumps for every docs file
```

Without `LOFT_DUMP=1`, the dump is suppressed for the normal `dir`/`loft_suite` tests
(only written when `debug=true`, i.e. for `file_debug` and `parser_debug`). This avoids
writing ~20 large files during a routine `cargo test` run.


---

## Curating the suite — every rule, thoroughly

The suite grew one cell per defect, so a rule's tests are often many, scattered over chapters,
the attic and `tests/scripts/`, and overlapping.  The goal is a **small set per rule that still
covers it totally**, reached by a pass over EVERY defined rule, steadily, with the position
recorded: `index/suite_curation.tsv` holds one row per rule (all of them, from
`rule_tags.py list`), and `scripts/suite_curate.py` works it.

```bash
scripts/suite_curate.py status            # how far, per state and chapter
scripts/suite_curate.py next 3            # the next rules, in the fixed order (chapter, rule)
scripts/suite_curate.py plan <rule>       # its cells, what they cover, a proposed core
scripts/suite_curate.py related <rule> '<regex>'   # every test home's programs for the construct,
                                          #   cited or not, and the code sites that enforce it
scripts/suite_curate.py merge <new> <intro> <cell>…  # one clause's cells into one (gate E verdicts equal)
scripts/suite_curate.py verify <cell>…    # interpreter + C, leak-checked and strict + poison
scripts/suite_curate.py vacuity <cell>…   # break one expectation per test, and corrupt each
                                          #   @EXPECT_ERROR / @EXPECT_WARNING alone: each must fail
scripts/suite_curate.py switches <cell>…  # which LOFT_NO_* cure switches move each cell (receipts)
scripts/suite_curate.py land <rule> <chapter/dir> <new> <msg-file | msg text> <old>…
                                          # retire merged cells: refuses on unstaged or foreign
                                          #   staged changes and on anything lost (named); then
                                          #   repoints every reference, commits, gate E rows, pin
scripts/suite_curate.py done <rule> [--part <part>] '<note>'   # record it, after the commit
```

**Curation is weekly work, not one pass.**  A defect adds a cell, so a curated rule grows again.
Every week at least three grown rules are taken through a pass
([CI_BUDGET.md § The weekly work](CI_BUDGET.md#the-weekly-work)).  `suite_curate.py week` picks them, most
grown first, with what overlaps in each and the `done` line that closes it.  A rule with more than
25 cells goes in parts, the cells where it meets one other rule; each part counts as a pass, and a
cell that was read does not come back.  Two more views feed a pass:

```bash
scripts/suite_curate.py uncited [--list]  # the test programs that cite no rule, per home
scripts/suite_curate.py attribute         # for each not yet read: the rules it most likely tests
scripts/suite_curate.py verdict <program> link <Rule>… | new-rule <Name> | attic  <why>
scripts/suite_curate.py verdicts          # how far the reading is
scripts/suite_curate.py dups [<rule>]     # programs whose code sits mostly inside another one
```

**No test runs without a link to a rule** (owner).  Every test program in `tests/scripts`,
`tests/docs` and `selfhost/front/cells` cites the `@FR-` rule it tests; a test of a language rule
belongs in the suite under that rule.  `index/uncited_tests.baseline` holds the count of those
that do not, per home, and `every_test_program_names_its_rule` fails when one rises: lower it with
`uncited --write-baseline` in the commit that links a program, until it is zero.  A
`tests/docs` page cites in its header, one `// @FR-<Rule>: …` line per rule, which the
documentation generator keeps off every rendered page ([DOC.md](DOC.md)).

A link is GOOD when breaking the rule would make the program's assertions or expected output
fail; a program that merely touches the construct is not linked to it, and a link names the one
to three rules the program pins, never every rule it passes through.

A program that cites no rule is READ before anything moves: it may test a rule whose link was
missed, or describe behaviour no rule states yet.  `attribute` gives the leads (the rules of the
rule-citing programs it most resembles; for a defect's regression, the rules its `Fixes #N`
commit cites), and `verdict` records what the reading found in `index/attribution.tsv`:

- `link <Rule>…` — it tests that rule: name it in the program's header.
- `new-rule <Name>` — it describes behaviour no rule states.  A rule is more than its text: it is
  written in `formal/`, its enforcing code sites cite it (`rule_tags.py sites`), and this program
  is its first guard, falsified ([STABILITY_METHOD.md § The rule-led walk](STABILITY_METHOD.md#the-rule-led-walk--the-standing-practice)).
- `attic` — read, and no rule describes it.  Only this verdict moves a program: to the suite's
  `attic/`, which is still tested, nightly on both backends as a report (`attic` in `miri.yml`),
  and which it leaves only when a rule claims it.

`dups` is evidence for a fold, not a verdict: read the part a program does not share.  It leaves
out, and counts, what stands apart on purpose: a file others `use`, a program run with other
switches or arguments, a refusal, and a pair under `@FR-F-Order` that differs in order.
**Combined programs keep what they proved**: `land` refuses unless the new cell runs as the old ones
did, holds each assertion, expectation and receipt, and still fails with every `@catches` switch.
What a more general case covers is named in the message: `Replaced: <assertion or function> — <case>`.

**"Covers totally"** is measured, never assumed: every composition-axis value the rule's cells
reach today (`rule_axes.tsv`, `matrix_axes.census`) and every defect a cell names stays covered.
`plan` proposes the fewest cells that keep all of it.

**A rule's pass is thorough, not mechanical:**

1. **Read the rule** in `formal/` — its clauses, its examples, its deviation history — and write
   down what a complete test of it must show: each clause, each axis value the chapter names,
   each defect it has had.
2. **Gather every test of it**, wherever it lives: `plan` for the citing cells, `related` with a
   regex written from the rule's construct for the rest (other chapters, the suite's attic,
   `tests/scripts/`, `tests/docs/`, Rust `code!` tests, the libraries).  Read each one.
3. **Decide the set**: keep the best-matching cells; where the coverage is scattered over many
   small files, write a better cell that states the rule's clauses as cases, with hand-computed
   values (the `loft-test` skill); add a case for every clause or axis value nothing reaches.
4. **Retire with proof only**: a cell with a `@falsified-by` patch goes once a kept cell
   re-scores `falsified` against that patch (`scripts/falsify.sh <cell> --patch <patch>`); one
   without moves its cases into a kept cell instead.  Cases are never silently lost.  An attic
   program the new set covers leaves the attic the same way.  Merging cells into one keeps every
   case verbatim, each receipt as its own labelled block (a file holds ONE patch receipt, so a
   patch-receipt cell merges only once a kept cell re-scores against its patch), and every
   defect the merged headers named: `plan`'s feature count before and after must be equal — a
   header reworded in the merge drops a `loft#N` silently.  What loft in loft covers does not fall:
   `land` checks the merged cell with `lil_check.py`, and refuses it unless it agrees in each half
   an old one agreed in and has at least as many passing test functions and assertions as the old
   ones together, less what a `Replaced:` line names.  Gate E's count of agreeing programs then
   falls by the cells retired, in the same commit, and in no other way.
   A cell with no receipt, or `@falsified-at: none`, is asked whether it CAN fail: try the cure
   switches that touch its rule (`src/keys.rs`), and when none moves it, read whether its values
   can tell the right answer from the stale one at all — a view of the LAST element across a
   removal reads the right value from the slot's leftover bytes, where a MIDDLE element reads
   the neighbour that shifted in.  A case that can fail is added, and its switch receipt recorded.
5. **Verify** the rule's cells on both backends (`make suite ARGS="@FR-<rule> --mode both-c"`),
   falsify every new cell (`make falsify`), and run the whole suite memory-capped before the suite
   commit.  A probe that turns up a defect is fixed (CLAUDE.md § Bug-filing policy) — the pass is
   also a bug hunt.
6. **Record**: `done <rule> '<what was kept, written, retired>'` in the loft commit that pins
   the suite commit.  Every pin move moves the `suite <sha>` line of
   `selfhost/front/elab_gate.baseline.tsv` with it — gate E's `--check` refuses a baseline
   written against another suite commit; `land` does both, a pin made by hand must too.

A rule guarded by Rust unit tests instead — a heap layout or an image's bytes, which no loft
program observes (the allocator chapter) — is weighed the same way, by breaking it: each clause's
cure is broken in the source, one at a time, its tests run, and the source restored by the
inverse edit (never git).  A break nothing catches is a missing cell; write it, and break the
cure again to prove it fails.

A rule no cell names is marked `needs-cell` and gets its first guard from the rule-led walk
(`rule_tags.py worklist`, [STABILITY_METHOD.md § The rule-led walk](STABILITY_METHOD.md)).
A rule guarded only by Rust tests gets its first suite cell when the walk reaches it — in ledger
order, since a cell-less rule is mostly one that never broke — written from the formal text,
every clause, not copied from the Rust twins; each expectation is shown met only by its own
refusal (corrupt it alone).  A rule about how the compiler is organised — one routine, what an
analysis declares, how a query's reach is chosen — that no program can observe is recorded
`done <rule> --structural <why>`, the reason naming what exercises its answers instead; a rule
the code does not keep at all is a deviation entry in its chapter, not a cell.

---

## `tests/docs/` — end-to-end loft files

**Purpose: user documentation.** Each file produces one HTML page via `@NAME`/`@TITLE` headers and `//`-comment prose. They are also valid runnable loft programs, so `dir` both regenerates HTML docs and validates the language features shown in each page.

Not connected to the `Test` builder API. The `last` test runs only the final file for fast iteration.

Docs files, `00`–`38`.  The table below covers `00`–`22`; the rest are
listed by `ls tests/docs`, which is the only count that cannot go stale.  A library's
getting-started page is NOT here: it lives in the library, under its own `docs/`, and is
run by that package's CI (@PLN149 step 9).

| File | Topic |
|---|---|
| `00-general.loft` | General language features |
| `01-keywords.loft` | Keyword coverage |
| `02-text.loft` | Text operations |
| `03-integer.loft` | Integer arithmetic |
| `04-boolean.loft` | Boolean logic |
| `05-float.loft` | Floating-point |
| `06-function.loft` | Functions, defaults, recursion |
| `07-vector.loft` | Vectors |
| `08-struct.loft` | Structs |
| `09-enum.loft` | Enums |
| `10-sorted.loft` | Sorted collections |
| `11-index.loft` | B-tree index |
| `12-hash.loft` | Hash collections |
| `13-file.loft` | File I/O |
| `15-lexer.loft` | Lexer/parser library use |
| `16-parser.loft` | Parser library use |
| `17-libraries.loft` | Library imports and extension methods |
| `18-locks.loft` | Store locking and `const` parameters |
| `19-threading.loft` | Parallel execution (`par(b=worker, threads)` for-loop clause) |
| `20-logging.loft` | Runtime logging (`log_info`, `log_warn`, `log_error`, `log_fatal`) |
| `22-time.loft` | Time functions (`now`, `ticks`) |

---

## File Layout Summary

```
tests/
  *.rs                    # one Cargo test binary each (more than 350)
  testing.rs              # the code!/expr! framework (a module, not a target)
  wrap.rs  native.rs      # the corpus runners: interpreter / --native
  *_matrix.rs             # validation matrices (cross_mode!, both backends)
  common/cross_mode.rs    # the both-backend harness
  scripts/                # the language corpus, one loft program per file; wordlist.txt
  docs/                   # the user documentation, runnable (00-…loft through 38-…loft)
  comparisons/            # the comparison pages' claims as programs
  fixtures/  lib/         # fixture packages and libraries the suites load
  generated/              # codegen output per code! test (git-ignored, compiled by nothing)
  dumps/                  # bytecode + trace dumps (debug builds, git-ignored)
```

---

## The compiled backend a test runs on

The C backend is the one compiled backend (`@C170`): `--native` compiles through the C in
`make`, `find_problems.sh` and CI alike, and `--native-rust` / `LOFT_NATIVE_BACKEND=rust` are
refused.  The C's coverage is what makes it stable, so a test:

- **compiles a program through the C** — `--native`, or `--native-c`.  A browser page builds
  through the C too (`--native-c --html`, its wasm through clang — [C_BACKEND.md](C_BACKEND.md)).
- **is never skipped because the C fails it.**  A program the C
  refuses or answers wrongly is a C backend defect: fix it (or file it, by the bug-filing
  policy), and keep the test on the C.

---

## Key Constraints

- **Test order within a binary is not deterministic** — Cargo runs tests in parallel.
  `make test` passes `--test-threads=1` to run them in order and capture their output into
  `result.txt`.
- **`tests/generated/` is output, not tests.**  Nothing compiles it; the `generated/`
  review workspace the Makefile's `generate` and `gtest` targets name does not exist in the
  tree.
- **A test is short unless its length is the point** (owner).  Every program runs on every
  backend and platform, the C sweep included, so a long one costs every leg every night.  A
  long test is written only when the property needs scale (a cost that grows with N, a limit
  reached at N), and its header says so and names the smallest N that still fails on the
  build with the defect.

---

## `tests/scripts/` — the programs this repository names

**The comprehensive language suite lives OUTSIDE this repository** (@PLN193):
`loft-lang/loft-suite`, one cell per program under the formal rule it cites
(`rules/<chapter>/<rule>/<file>.loft`), with the inherited unclaimed corpus in its `attic/`.
Every cell is a self-contained loft program — its `fn main()` or its `#test` functions
assert correct behaviour, no HTML generation, no `@NAME`/`@TITLE` headers — run through
`loft --tests` on both backends, with the leak gate armed (`LOFT_LEAK_CHECK=1`).  It runs
here by `make suite ARGS="@FR-B-Copy --mode both"` against the checkout beside this tree,
and on every PR as the required `Language suite` check, at the suite commit
`tests/loft-suite.pin` names.  `make index` and `./scripts/idx tag:@FR-…` list a rule's
cells there beside the code sites here.

`tests/scripts/` keeps the programs that cannot leave: **a program stays here when something
in this repository names it** — a Rust test (`tests/windows_rules.rs`'s table, `wrap.rs`'s
per-file rows, `leak.rs`'s parses, a `workspace_root().join("tests/scripts/…")`), a script,
a Makefile target, a workflow, a `@ARGS --lib`/`--project` line that needs this tree, or the
documentation's worked-example registry (`examples-index.tsv`: the `@AAA-###` tags the
stdlib's `// Example:` lines and the feature catalogue resolve).  Everything else is a cell.
**The gate:** `scripts/scripts_named.py check`, run by `tests/doc_hygiene.rs`, fails a
`tests/scripts/` file nothing names unless `tests/scripts_unpinned.baseline` lists it — the
backlog to move into the suite, a ratchet that only shrinks (`make scripts-named` lists,
`make scripts-named-bless` re-records after a move).  A receipt, a dump or a plan page does not
name a script: they are written from it.  The weekly read carries the count beside the suite's
cells added ([STABILITY_METHOD.md § The weekly read](STABILITY_METHOD.md#the-weekly-read--make-stability-read)).
It still runs through `tests/wrap.rs` (the `loft_suite_*` chunks) and `tests/native.rs`.

### Design intent and growth policy

A new language test is a CELL: written against ONE rule, placed under it in the suite, run
against that rule before it is committed (`make suite ARGS="@FR-<rule>"`), and landed as a
suite PR whose commit the loft PR pins.  Extend `tests/scripts/` only for a program the list
above pins here, and never add a Rust `.rs` test for what a loft program can express.

**Write a cell when:**
- Testing language semantics: operators, control flow, type coercion, collections, formatting, etc.
- Testing standard-library functions.
- Covering an edge case in correct (non-error) code.
- Writing a regression test for a runtime bug fix.

**Add to `tests/*.rs` only when the scenario cannot be expressed as a loft script:**
- The test asserts the EXACT diagnostic set, or a diagnostic's tier (`code!` with `.error` /
  `.warning` / `.advice`).  A script pins that one diagnostic appears with `@EXPECT_ERROR` /
  `@EXPECT_WARNING`.
- The test calls Rust APIs directly (`threading.rs` low-level `run_parallel_int`/`run_parallel_raw`
  tests, `data_structures.rs`, `log_config.rs`).
- The test exercises compiler internals that only surface via the Rust test framework
  (`.slots()` layouts, `.sizes`).

**Prefer a suite cell over `code!()` in `.rs` files.**  If a test can be written as plain
loft code with `assert()`, it is a cell under its rule in the language suite — never wrapped in
`code!(r#"..."#)` inside a `.rs` file, and in `tests/scripts/` only when this repository names
it (above).  The `code!()` macro exists for cases that need Rust assertions on compiler output,
not as a convenience wrapper for loft code.  A cell runs on both backends by construction.

**When a `.rs` test and a script test cover the same behaviour**, the `.rs` test should be removed
— the script is the authoritative version.

**What grows the gate is binaries and compile-spawning tests, not tests** (@PLN159).  A corpus
file costs ~5 ms to run and nothing to build; a new `tests/*.rs` binary is a compile plus a link in
every build (dev/test, release, clippy `--all-targets`); and a test that spawns a C compile, a cargo
build or a wasm build is 10–60 s of CPU that does not parallelise and starves every test beside
it.  So a new Rust test joins an existing binary of its subject unless it needs its own
process-level fixture, and a test that needs a compiled artifact shares ONE fixture per binary
(build once behind a `OnceLock`, or through the content-keyed cache the corpus runner uses —
`native_cache_key`) rather than compiling per test.

**Naming a bug regression: use the GitHub issue number.**  A regression for a fixed bug is
`tests/scripts/<issue>-<slug>.loft` — e.g. `366-native-abib-scalar-literal-arg.loft` guards #366,
`368-nullable-struct-return-heap-param.loft` guards #368.  This makes the test greppable from the
issue and back: the issue's `fixed-pending-merge` comment names the file, the file's header cites
`#<issue>`.  Don't reuse a feature/era number for a bug (a fix for #366 filed under `304-…` is a
mis-file — rename it).  The original topic suites (`01-integers`, `05-enums`, …) keep their
sequential feature numbers; those predate the issue-number convention and are not renamed.

The topic files keep their sequential feature numbers (`01-integers.loft`, `05-enums.loft`,
…); everything since is named by issue number.  `ls tests/scripts` is the list (about 440
files, the rest being cells of the suite); `wordlist.txt` holds the edge-case keys
`37-stress.loft` reads.

Run with:

```bash
cargo test --release --test wrap loft_suite   # every chunk, interpreter
./target/release/loft --tests tests/scripts/06-structs.loft   # one file
```

The `cargo test` path uses `run_test` from `tests/wrap.rs` (§ [`tests/wrap.rs`](#testswraprs--shared-runner-for-docs-and-scripts-tests)):
an unexpected error or an unclaimed warning fails the file, and a failing `assert` panics
with its message, naming the function.

### Self-hosted test runner gate

Every defined `.loft` test of the pinned language suite, `tests/{scripts,docs,reference,comparisons,c_tail,armed}`,
`lib/*/tests`, `selfhost/tests` and `selfhost/crt/tests`, whatever its header tags (an `@ARMED` line
is a run, under the switches it names), is gated through both self-hosted halves by
`selfhost/bench/lil_check.py` (`.github/workflows/loft-in-loft.yml`):

- **Interpreter half:** `selfhost/bench/run_front.loft` (`lil_test_run.loft`) elaborates from
  source, verifies diagnostics, error peeling, and `[sandbox]` admission, lowers to bytecode,
  and executes every discovered test function with store-leak checking and `LOFT_COVERAGE=list`.
- **Compiler half:** `run_front --emit-image` writes the closed `ir::Bundle`, `selfhost/front/cgen.loft`
  emits the C program or `--tests` dispatcher (`cgen::emit_tests_of`), and `cc` compiles and runs
  each native-eligible test function (cached by emitted-C hash under `LOFT_NATIVE_CACHE_DIR`).

**A new or changed test lands only when it runs correctly on loft-in-loft** (owner): both
halves pass it — `python3 selfhost/bench/lil_check.py <file.loft>` — before it is committed,
in this repo, the language suite or a library.  Where the self-hosted code fails it, the
author of the test writes the self-hosted code that makes it pass (`selfhost/`, `lib/loft_*`),
in the same change; the test never joins the holdouts.  A CHANGED test that is a holdout
passes too, and leaves the list (`--write`).  Suite chapters run directly through the
self-hosted CLI wrapper (`selfhost/bench/lil_loft.py`):
`loft-suite run --loft selfhost/bench/lil_loft.py --mode both-c`.  The holdouts that predate
the rule live in `selfhost/bench/loft_in_loft.fails.tsv`, enforced as a shrink-only ceiling by
`tests/doc_hygiene.rs`.  The Rust ORACLE both halves are compared with is `target/release/loft`
unless `--loft <binary>` names another: after a front-end change, pass the binary that has it
(`--loft target/debug/loft`), or a new diagnostic or check reads as a self-host defect.

**What the port cites is held against the Rust it answers for** (@PLN246):
`scripts/port_citations.py check` (the same hygiene test runs it) reads one register per Rust
file in `selfhost/citations/` — the port files that answer for it, the citations they do not
carry with a reason, and the pinned count still to judge — or its line in `NONE.tsv`.  A new
Rust file gets a register or a line; a pin only falls (`table` ranks them, `file <rust>` lists
one).

**The verdict cache** (`selfhost/bench/verdict_cache.py`) answers a program whose stages saw
the same inputs before.  By default every record is keyed on the Rust binary, so a Rust rebuild
re-runs the whole corpus.  A program's own inputs are its file, its `--lib` directories and the
package each lies in: that package's sources and its `loft.lock`, which pins its registry copies.  `--keep-stages` keys the self-hosted stages' records on what they
read instead: their `.loft` sources, `default/`, `src/c/`, the stdlib image, and Rust's own run
of the program (a defined program's `--tests` output; a legacy-plain program's images and
`--interpret` output).  After a rebuild only Rust's runs, the tool builds and the legacy C
generator's runs repeat.  The assumption it opts into: a Rust change outside `default/` and
`src/c/` changes no self-hosted stage's answer.  `--cache-report` prints per stage what was
carried from an earlier run, filled this run, or ran, and the key field that moved
(`--cache-report-tsv FILE`: one line per program and stage).  `--cache-audit N` re-checks every
Nth cached answer with the cache off; any difference fails the run.

**Where a run's time goes.**  An uncached program spends most of its time in the two stage
tools, `lil_elab --batch-tests` and `lil_middle --batch-close`; Rust's own runs are a small
share.  Any edit under `selfhost/` or `lib/loft_*` changes those tools, so the next run is
uncached: iterate on the cells a change is about (`lil_check.py <file.loft>…`, `--changed
[BASE]`, `--shard K/N`), and run the whole corpus once, at the end, with `--write`.  The tools
build at the semantics tier (`-O1`, named frames), except in a `--write` run, which builds them
at the shipped tier (`-O3`): several times longer to build, a shard well over a third faster,
which pays for a whole-corpus run and not for a handful of cells.
`LOFT_LIL_STAGE_TOOL_BUILD` overrides either way (`ship` or `semantics`).

### Known language quirks affecting test authoring

The following behaviours differ from what one might naively expect:

| Behaviour | Correct approach |
|---|---|
| `empty = []` is a compile error (`Variable 'empty' has unknown type`) | Give it a type: `empty: vector<integer> = [];` |
| `#index` in `for i in 10..14` is the loop variable (10–13), not a 0-based count | Use `#count` for 0-based counting |
| An omitted integer struct field is `0`, not null | Assert `== 0`; `== null` is a `redundant-null-check` warning |

### The order twin — the same answer in every declaration order

`scripts/order_twin.py` runs each program of `tests/scripts` beside twins whose functions are
declared in another order: reversed over every slot (`all`), and reversed inside each run of
adjacent functions (`runs`).  It compares, by name, what `@FR-F-Order` says no order changes:
the output and exit code on both backends, the diagnostics, and each function's final-walk
state and ownership rows.  A difference is `refused`, `value`, `diagnostic` or `lowering`.
`index/order_twin.tsv` is the ratchet: per kind the count may fall and may not rise, and no
program gains a row.  `--write` records it; `--list FILE…` prints rows without the ratchet.
@PLN251's probes run first as controls, and one that reads the wrong kind fails the run.

---

## See also
- [PROBLEMS.md](PROBLEMS.md) — Known bugs, limitations, workarounds, and fix plans
- [CLAUDE.md](../../CLAUDE.md) — Project orientation: execution path, key data structures, branch policy, documentation index
- [../DEVELOPERS.md](../DEVELOPERS.md) — Debugging strategy (LOFT_LOG presets, scope bugs, slot conflicts), working with Claude

## Open work

| Item | Section | Status |
|---|---|---|
| **Fenced examples in API doc comments are not executed** — an example in a `pub` item's doc comment is not run or asserted, so a doc can disagree with its code.  The mechanism is designed (@PLN121: extract → run both backends → gate → ship only what ran), but the **domain is empty**: measured 2026-08-25, **6 fenced examples in 1962 `pub` items** across the stdlib and all 8 library repos, none in a published package.  Building an extractor, runner, gate and registry field for six examples would be five mechanisms serving one file. | — | 🔕 Deliberately not built.  **Trigger to revisit: re-run the count** — if a package starts writing fenced examples, @PLN121's steps 3–7 are still the plan.  The assert-less half shipped (`tests/doc_hygiene.rs::every_doc_page_asserts_something`). |

---

