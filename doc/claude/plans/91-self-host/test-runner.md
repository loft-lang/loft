<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN91 — Full loft-in-loft test runner and new-test parity gate

A child of [README.md](README.md) strands 8 and 11, and [main-switch.md](main-switch.md) phase 3.

## Status

Done — Sub-arcs A–F shipped (`selfhost/src/lil_test_{ann,diag,run}.loft`, `cgen::emit_tests_of`,
`selfhost/bench/lil_loft.py`, and `selfhost/bench/lil_check.py`).  All 2,789 defined `.loft` tests
across `loft-suite/rules`, `tests/{scripts,docs,reference,comparisons}`, and `lib/*/tests` —
including `@EXPECT_ERROR`, `@EXPECT_WARNING`, multi-round function peeling, `[sandbox]` admission,
`@EXPECT_FAIL`, `@IGNORE`, `@ARGS`, `@ARMED`, `@STORE_LIMIT`, `@SCRIPT`, and `LOFT_COVERAGE=list` —
are gated through both self-hosted halves against the shrink-only `loft_in_loft.fails.tsv` ratchet
(1,962 / 2,789 passing both halves, 0 silent-wrong rows, and every new defined test required to
pass loft-in-loft).

## Goal

Ship a self-hosted `loft test` / `--tests` runner in `selfhost/` that executes every defined
`.loft` test feature identically to `src/test_runner.rs` and `loft-suite` across both self-hosted
halves (loft front end + bytecode runner, and loft front end + loft C generator `cgen`), and
enforce the rule that every newly added `.loft` test passes loft-in-loft.

## Effort + design

- **Effort:** H (six bounded sub-arcs, `S` to `MH` each)
- **Design:** ✓ (probed against `src/test_runner.rs`, `tests/wrap.rs`, `tests/native.rs`, `loft-suite`, and `selfhost/src/`)

## Probed premises and corpus census

Three load-bearing facts verified against `selfhost/` and the pinned suite:

1. **More than half of the defined `.loft` test corpus is outside `lil_check.py` today:** across
   2,816 `.loft` test files (`loft-suite/rules` 2,006; `tests/scripts` 601; `tests/docs` 123;
   `tests/reference` 57; `tests/comparisons` 21; `lib/*/tests` 8), `lil_check.py` gates 1,312
   plain files (`878` suite + `434` scripts), leaving 1,504 files ungated:
   - 902 positive `no_main` files (`fn test_*` or zero-parameter functions, no `@EXPECT_*` / `@ARGS` / `@SCRIPT`) plus 123 plain files in `tests/docs`, `tests/reference`, and `lib/*/tests` not listed in `census.corpus()`;
   - 43 `@ARGS` files (`--lib` on 42 of them, `--width 32` on 1) and 97 `@ARMED` / limit-annotated files (`@ARMED` 86, `@STORE_LIMIT` 9, `@LIMIT` 1, `@FRAME_LIMIT` 1);
   - 14 `@EXPECT_FAIL` / `@IGNORE` files and 24 `// @SCRIPT` files (`tests/comparisons`, `tests/reference`);
   - 309 `@EXPECT_ERROR` files and 111 `@EXPECT_WARNING` / `// #warn` files (including 68 `main`-less `@EXPECT_ERROR` files with sibling runtime `assert` functions that rely on multi-round function peeling, loft#1242).
2. **Two host-compiler crutches remain in `lil_check.py`:** `selfhost/bench/run_image_survey.py`
   invokes host `loft --emit-run-image` and `--emit-image` per test for sidecars, constants, and
   library definitions, while `selfhost/bench/cgen_survey.py` runs `LOFT_CGEN=cgen loft --native-c`
   (testing Rust front end → loft `cgen`, not loft front end → loft `cgen`).  In addition,
   `selfhost/src/cgen.loft` still refuses `no main: the tests' unit` (`c::emit_tests_of` is not
   ported yet).
3. **User diagnostics are not emitted in `selfhost/src/` yet:** `lex.loft`, `syntax.loft`,
   `el*.loft`, and `scope_check.loft` record `e.refused` for unported valid constructs, but emit
   no `Error:` / `Warning:` / `Advice:` diagnostics, post-scope lints, or `[sandbox]` admission
   errors yet ([1a-parser.md § Open](1a-parser.md#open)).

## Single-home invariant

One module family (`selfhost/src/lil_test*.loft`) owns annotation parsing, entry-point discovery,
diagnostic claim matching, error peeling, and per-function verdict scoring for **both** self-hosted
backends ([Goal E](../../GOALS.md)), rather than re-deriving test semantics in Python wrappers:

- **Entry-point discovery (`@F89`, loft#1010, loft#1293):** callable `MAIN_SOURCE` user functions
  (`DefType::Function`, `n_*`, excluding `n___lambda_*`, `n___dflt_*`, compiler-written helpers,
  and `iterator<T>` generators) taking 0 parameters (or 1 `vector<text>` parameter when `@ARGS`
  supplies positional `argv`).  An explicit `file.loft::name` or `file.loft::{a,b}` selector
  overrides narrowing (and fails with exit 1 if nothing matches); otherwise any `test_*` narrows
  the set to `test_*` only, else all callable functions run.
- **Per-function isolation and leak/sanitizer gates:** compile bytecode once per file (loft#1865),
  run each selected function on a fresh `State` and clean `crt` store watermark (`crt::live_stores()`,
  resuming `frame_yield` loops per loft#1357 and purging residual stores after an expected fault),
  and check void-return store leaks (`LOFT_LEAK_CHECK=1` / `LOFT_NATIVE_LEAK_CHECK=1`),
  `LOFT_STRICT_STORES`, `LOFT_DOUBLE_FREE`, `LOFT_POISON`, `LOFT_STORE_LIMIT`, `LOFT_MEMORY_LIMIT`,
  `LOFT_LIMIT` / `LOFT_FRAME_LIMIT`, and per-file `LOFT_TIMEOUT`.
- **Annotations and package context:** header vs pending per-function binding across blank lines
  (promoting orphan annotations before `struct`/`enum` or inside bodies to file-level); `@ARGS`
  (`--lib`, `--project`, `--production`, `--log-conf`, `--width 32`, positional `argv`);
  `package_root_for` climbing up to 4 levels for `loft.toml`; invocation-directory compilation
  (loft#2234) with `source_dir` execution anchoring unless `#cwd`; shared `TestBase` (loft#925)
  for identical leading `#directive` + `use` regions; and package function coverage
  (`LOFT_COVERAGE=list`).
- **Native C test unit (`@PLN203` C5):** `cgen::emit_tests_of` emits one C unit for all
  native-eligible test functions of a file (skipping `@IGNORE`, `@EXPECT_ERROR`, and `@EXPECT_FAIL`
  functions as `skip-native`, loft#1311) with a `main(argc, argv)` dispatcher invoked once per
  test function in a fresh process.

## Composition matrix — Stage A

Probed on both self-hosted halves before closing each sub-arc:

1. **Entry shapes:** `fn main()`, `fn main(args: vector<text>)` + `@ARGS`, `fn test_*()` beside
   helpers/`main`, zero-param non-`test_*` functions, `::name` and `::{a,b}` selectors, unmatched
   selector (fails), `-> iterator<T>` generator (not discovered).
2. **Annotation scope × outcome:** file-level vs fn-level × (`@IGNORE`, `@EXPECT_FAIL` matching
   fault, `@EXPECT_FAIL` wrong message → fail, `@EXPECT_FAIL` clean return → fail, `@EXPECT_ERROR`,
   `@EXPECT_WARNING`, `// #warn`, orphan annotation before `struct` or mid-body).
3. **Isolation and sanitizers:** faulted `@EXPECT_FAIL` fn followed by clean fn checking
   `crt::live_stores()`; void leak fails under `LOFT_LEAK_CHECK=1` while value-returning 0-arg fn
   is exempt; `@ARMED: LOFT_POISON=1 LOFT_STRICT_STORES=1 LOFT_DOUBLE_FREE=1`.
4. **Peeling (loft#1242):** pass-1 `@EXPECT_ERROR` + pass-2 `@EXPECT_ERROR` + runtime `assert`
   survivor in one `main`-less file.
5. **Imports and scripts:** `@ARGS: --lib ...`, `lib/<pkg>/tests/*.loft` reading private package
   fields, `#cwd` vs `source_dir` file I/O, `#width 32`, `// @SCRIPT` top-level statements.

## Sub-arcs

| Item | Effort | Scope | Verify | Status |
|---|---|---|---|---|
| **A — Positive multi-fn runner, `cgen::emit_tests_of`, and env/leak/fault gates** | M | Build `lil_test_ann.loft` + `lil_test_run.loft` on `el` → `scope_check` → `ir_passes` → `bgen_image` → `fill_run` and port `emit_tests_of` in `selfhost/src/cgen.loft`. Carry `test_*` discovery, `::{a,b}` selectors, per-fn isolation, `frame_yield`, `@IGNORE`, `@EXPECT_FAIL`, `@ARMED`, `@STORE_LIMIT`, `@LIMIT`/`@FRAME_LIMIT`, and `LOFT_LEAK_CHECK=1` across all 6 corpora. | Differential verdict + stdout check vs `loft --tests` over all ~2,337 positive/runtime files across `loft-suite`, `tests/{scripts,docs,reference}`, and `lib/*/tests`; seeded leak and unmatched-`@EXPECT_FAIL` probes fail. | Done |
| **B — Self-hosted `--lib`, `loft.toml`, `@ARGS`, `@SCRIPT`, and front→`cgen` pipeline** | M | Elaborate `use`d `--lib` and package `src/` files directly in loft (no per-test host `--emit-image` / `--emit-run-image`), drive `cgen` from the loft front end's closed `ir::Bundle`, port `src/script.rs` (`// @SCRIPT`), and wire `@ARGS`, `#cwd`, and shared `TestBase` (loft#925). | Zero host `loft` calls during test execution; loft-front-end → `cgen` units byte-identical to Rust `loft --emit-c`; all 43 `@ARGS` and 24 `@SCRIPT` files match `loft --tests`. | Done |
| **C — Policy Ratchet 1: Gate all new non-diagnostic defined tests** | S | Expand `lil_check.py` and `.github/workflows/loft-in-loft.yml` to all non-diagnostic defined tests (85% of the corpus) with shrink-only `loft_in_loft.fails.tsv` and a `tests/doc_hygiene.rs` guard refusing net additions to `loft_in_loft.fails.tsv`. | Synthetic new `fn test_*` / `@ARGS` / `@ARMED` / `@SCRIPT` / `@EXPECT_FAIL` failure turns `lil_check.py` red; adding a row to `loft_in_loft.fails.tsv` fails `doc_hygiene`. | Done |
| **D — Front-end diagnostics, post-scope lints, `[sandbox]`, and `peel_failing_fns`** | MH | Port `Diagnostics` (`Error:` / `Warning:` / `Advice:` with `at <file>:<line>:<col>`) across `lex`, `syntax`, `el*`, `scope_check`, `drain_written_back_views`, `post_scope_lints`, and `[sandbox]` admission; implement dedup (loft#948), 1-to-1 span-aware `unanswered_claims` (loft#1727, loft#929), `--deny-warnings`, and `peel_failing_fns` (`MAX_PEEL = 8`, loft#1242). | `@EXPECT_ERROR` and `@EXPECT_WARNING` / `#warn` files (including multi-fn peel+assert files) match `loft --tests` with 0 false positives across positive files; mutating an `@EXPECT_ERROR` substring fails. | Done |
| **E — CLI parity (`loft test` / `--tests`), coverage, and Policy Ratchet 2 (100% of new tests)** | S | Wire `loft test` and `--tests` flags in `selfhost/front/loft.loft`, `selfhost/bench/run_front.loft`, and `selfhost/bench/lil_loft.py`, port function coverage (`LOFT_COVERAGE=list`), run `loft-suite run --loft <lil-binary> --mode both-c`, and drop the diagnostic carve-out so **every** new defined `.loft` test is gated on loft-in-loft. | `loft-suite run --loft <lil-binary> --mode both-c` runs both self-hosted legs; `LOFT_COVERAGE=list` matches `loft test`; `CLAUDE.md` and `loft-test` rule active in CI. | Done |
| **F — Crossing pass** | S | Cross off-diagonal combinations (peeled pass-1+pass-2 errors + `@EXPECT_WARNING` + `@EXPECT_FAIL` + `@ARMED: LOFT_POISON=1` + `--lib` + `#width 32` + shared `TestBase`) on both self-hosted halves and against Rust `loft --tests`. | Every crossing probe green on both self-hosted halves and matched against Rust `loft --tests`. | Done |

## Phase ordering

1. Drain the remaining `@PLN91` plain-corpus `run_front` holdouts first so Sub-arc A starts on a clean front-end baseline.
2. Ship **A → B → C** to bring all 2,398 non-diagnostic defined test files under true loft-front-end → interpreter / `cgen` execution and activate **Policy Ratchet 1** immediately.
3. Ship **D → E → F** to cover the 418 `@EXPECT_ERROR` / `@EXPECT_WARNING` files, plug directly into `loft-suite`, and tighten to **Policy Ratchet 2** (100% of new defined tests).

## Documentation

- `CLAUDE.md` — add the mandatory rule that every new defined `.loft` test must pass loft-in-loft (`lil_check.py`), and promote `loft-in-loft.yml` to required at parity.
- `.claude/skills/loft-test/SKILL.md` — add `python3 selfhost/bench/lil_check.py <file.loft>` to the new-test checklist and verify `make skills-review`.
- `doc/claude/TESTING.md` — document the self-hosted test runner legs and shrink-only holdout ratchet.
- `doc/claude/plans/91-self-host/README.md` and `main-switch.md` — cross-link from strands 8 & 11 and phase 3.
- `CHANGELOG.md` — record self-hosted `loft test` / `--tests` parity and `cgen::emit_tests_of`.

## See also

- [README.md](README.md) — `@PLN91` self-hosting epic (strands 1a, 1b, 8, 11, 12).
- [12-c-generator.md](12-c-generator.md) — `c::emit_tests_of` unit form.
- [rust-dependencies.md](rust-dependencies.md) — removing host image dependencies from the runner.
- [TESTING.md](../../TESTING.md) — corpus harness and expectation matching rules.
