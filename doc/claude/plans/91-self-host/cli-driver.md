<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN91 — Unified self-hosted `loft` CLI executable (`selfhost/front/loft.loft`)

A child of [README.md](README.md) strands 8, 11, and 12, [main-switch.md](main-switch.md) phase 3,
and [test-runner.md](test-runner.md) sub-arc E.

## Status

In progress — designing and landing small, safe steps directly on the single compiled loft
executable (`selfhost/front/loft.loft`), replacing the Python CLI wrapper (`selfhost/bench/lil_loft.py`
and `selfhost/bench/lil_front_driver.py`) with an in-process loft port of `src/main.rs`,
`src/c_driver.rs`, `src/per_file_build.rs`, and the CLI subcommands.

## Goal

Ship **one native executable compiled from `selfhost/front/loft.loft`** — with no Python caller or
multi-binary shell wrapper in its path — whose command-line parser, environment propagation, exit
codes (`@C200`), default native-C execution mode, per-file header/unit compilation (`@PLN249`),
test runner (`--interpret` and `--native`), introspection, formatter, code-intelligence queries,
and project/package subcommands mirror `src/main.rs` step for step.

## Single-executable invariant

1. **One `main()`, one left-to-right `argv` walk (`src/main.rs` parity):**
   `selfhost/front/loft.loft` delegates immediately to `lil_cli::run_cli(arguments())`, which
   walks `argv` in a single pass with `forward_all` (`--`, `loft#684`) and the post-script
   positional rule (`!opts.file_name.is_empty() && !a.starts_with("-")` appends to `user_args` so a
   program argument spelling `test`, `layout`, or `build` never triggers a subcommand).
2. **In-process pipeline (no Python glue, no mandatory temp `.store` round-trip):**
   Elaboration (`el*`, `el_headers`), scope analysis (`scope_check`), lints (`post_scope_lints`),
   `[sandbox]` admission (`sandbox`), `@PLN249` header writing/checking (`header_write`), IR
   closing (`ir_passes::close_program`), bytecode generation (`bgen_image`), VM execution
   (`fill_run`), and C emission (`loft_cgen`) all execute in-memory inside the same binary, passing
   `ir::Bundle` and `per_file::PlacedState` directly by reference.
3. **Subprocesses spawned natively through `lib/process` + `crt`:**
   Invoking the host C compiler (`cc` / `gcc` / `clang` / `cl`), running compiled native binaries
   and `--tests --native` test functions, and fanning out parallel per-file compilation jobs
   (`self --native-emit ...`) run directly from loft through `lib/process` (`Command.run()`,
   `Command.start()`, `Process.wait()`) and `crt` environment/path primitives.
4. **Backward compatibility with existing `selfhost/front/loft.loft` callers:**
   Legacy internal invocations (`--std-defs <dir>`, `--slots <dir> <file>`,
   `--test <dir> <file>…`, and `<default_dir> <file.loft> <fn> [int…]` when `argv[0]` is a
   directory containing `01_code.loft`) continue to dispatch unchanged before general `argv`
   parsing.

---

## Module layout (mirroring `src/`)

Every new module lives in `selfhost/src/` (or `selfhost/crt/`) under `#package` and stays well
below the 5,000-line ceiling:

| Loft module | Rust counterpart | Responsibility |
|---|---|---|
| `selfhost/front/loft.loft` | `src/main.rs` entry | Thin binary entry point linking `loft_*`, `crt`, `process`, and calling `lil_cli::run_cli(arguments())` |
| `selfhost/crt/src/crt.loft` + `shim/crt.c` | `std::env`, `platform` | `crt::set_env`, `crt::unset_env`, `crt::exe_path` (`argv[0]` / `/proc/self/exe` / `_pgmptr`), `crt::cwd` |
| `selfhost/src/lil_cli.loft` | `src/main.rs` (`CliOptions`, `print_help`, dispatch) | Left-to-right `argv` parser, `--help` / `--version` (`@C102`), `@C200` exit ranking, stdlib/runtime discovery, subcommand dispatch |
| `selfhost/src/lil_c_driver.loft` | `src/c_driver.rs`, `src/c_shim.rs` | `Tier` (`Check`, `Release`, `Production`, `Debug`), `Dialect` (`Gnu`, `Msvc`), `cc_program`, `cc_flags`, `msvc_args`, `[c]` shim build, monolithic & `/*@LOFT_UNIT` split `.o` compile + link, `.loft/cache/` binary cache, `--out <dir>`, `--tests --native` |
| `selfhost/src/lil_per_file.loft` | `src/per_file_build.rs` | `.loft/per-file/<prog>/` state & lock, `.hdr.keys` reader, `use_groups` + `in_call_cycles` Tarjan SCCs, parallel `Process` job runner (`LOFT_C_UNITS_JOBS`, `LOFT_LONE_MEMBER=1`), unit splice & link |
| `selfhost/src/lil_fmt.loft` | `src/main.rs` (`run_fmt_command`), `tools/fmt/whole.loft` | `loft fmt [--check \| --write] <file \| dir \| ->…` |
| `selfhost/src/lil_intel.loft` | `src/lsp.rs`, `src/api_surface.rs`, `src/layout_schema.rs` | `symbols`, `def`, `hover`, `refs`, `tag`, `api`, `api-surface`, `layout <accept\|check\|upgrade>`, `targets` |
| `selfhost/src/lil_fix.loft` | `src/fix_apply.rs`, `src/migrate_long.rs` | `--explain`, `--report-copies`, `loft fix [--apply] <file…>`, `--migrate-long [--dry-run] <path>` |
| `selfhost/src/lil_project.loft` | `src/build_phase.rs`, `src/cache_gc.rs`, `src/develop.rs`, `src/doc_site.rs` | `loft new`, `loft build`, project `loft check`, `loft test --deps`, `loft cache`, `loft develop`, `loft doc` |
| `selfhost/src/lil_registry.loft` | `src/install.rs`, `src/package.rs`, `src/registry*.rs`, `src/self_update.rs` | `install`, `pin`, `update`, `search`, `info`, `list-installed`, `audit`, `package`, `publish`, `yank`, `bundle`, `registry`, `build-native`, `compat`, `self-update`, `verify-self` |
| `selfhost/src/lil_targets.loft` | `src/wasm.rs`, `src/html_embed.rs`, `src/android.rs`, `src/esp_app.rs` | `--native-wasm`, `--html` (`--threads`, `--no-threads`, `--names`, `--host-provided`), `--native-android`, `--native-esp`, `--assets` |
| `selfhost/src/lil_interactive.loft` | `src/repl.rs`, `src/debugger.rs`, `src/lib_placement.rs` | `repl` / bare `loft` (`--fresh`), `debug <file>:<line>`, `--lib-worker`, `--lib-server` |

---

## Detailed designs for every missing area

### Design 1 — `CliOptions`, Environment Propagation, Stdlib Discovery & `@C200` Exit Codes

Mirrors `src/main.rs:7499-8220` and `src/exit_code.rs`:

- **`CliOptions` record (`lil_cli.loft`):**
  Holds every state variable `src/main.rs` mutates during `argv` parsing:
  - Positional & forwarding: `file_name: text`, `user_args: vector<text>`, `forward_all: boolean`
  - Roots & imports: `path_dir: text`, `path_given: boolean`, `project: text`, `lib_dirs: vector<text>`, `flag_lib_dirs: vector<text>`
  - Execution tier & mode: `native_mode: boolean` (starts `true`), `native_requested: boolean`, `native_c_named: boolean`, `ship_build: boolean`, `native_debug: boolean`, `lean: boolean`, `debug_name: text`, `has_debug_name: boolean`, `script_mode: boolean`, `check_only: boolean`, `dump_only: boolean`, `sandbox_check: boolean`
  - Native artifacts & linking: `link_static: integer` (`0` unset, `1` `--static`, `2` `--dynamic`), `dist_dir: text`, `has_dist_dir: boolean`, `install_libs: boolean`
  - Emitters: `native_emit: text`, `has_native_emit: boolean`, `emit_c: text`, `emit_c_lines: boolean`, `emit_c_bodies: text`, `emit_image: text`, `emit_run_image: text`
  - Diagnostics & runtime switches: `no_warnings: boolean`, `deny_warnings: boolean`, `error_mode: text`, `log_conf: text`, `production: boolean`, `generate_log_config: text`, `has_generate_log_config: boolean`, `width_bits: text`, `timeout_secs: integer`, `dev_soft_halt: boolean`, `report_copies: boolean`, `explain: boolean`
  - Introspection: `introspect_mode: boolean`, `introspect_sections: vector<text>`, `introspect_why: text`, `introspect_bytecode_out: text`, `introspect_slots_out: text`, `introspect_types_out: text`, `introspect_diff: text`, `introspect_json: boolean`, `introspect_trace: boolean`, `introspect_fns: vector<text>`, `introspect_all_fns: boolean`
  - Tests & dep walk: `tests_mode: boolean`, `test_subcommand: boolean`, `test_target_given: boolean`, `tests_target: text`, `test_deps: text`, `deps_lock: text`, `deps_skip: vector<text>`, `strict_deps: boolean`
- **Immediate `crt::set_env` propagation:**
  Exactly like `src/main.rs:7728,7741,7953,7963,7973,8169`, `--log-conf` sets `LOFT_LOG_CONF` (resolved to an absolute path), `--production` sets `LOFT_PRODUCTION=1`, `--dev-soft-halt` sets `LOFT_DEV_SOFT_HALT=1`, `--report-copies` sets `LOFT_REPORT_COPIES=1`, `--explain` sets `LOFT_EXPLAIN=1`, `--width 32|64` sets `LOFT_WIDTH` (and unsets `LOFT_WIDTH_IMPLIED_BY`), and `--errors=compact|pretty` sets `LOFT_ERRORS`.
- **Self-contained standard-library and runtime discovery (`resolve_roots`):**
  1. If `--path <dir>` is given, require `<dir>/default/01_code.loft` (exiting 2 on a missing directory per `loft#1801`).
  2. Otherwise check `LOFT_LIL_STD_STORE`; if unset, locate `<root>/default/` and `<root>/src/c/` by climbing from `crt::exe_path()` (and `crt::cwd()` in a dev checkout).
  3. Elaborate `default/01_code.loft` .. `default/07_reflect.loft` on cold start via `frontend::standard_library`, caching the resulting bundle in `<cache_dir>/loft-lil-std-<stamp>.store` so warm invocations load in milliseconds without external env vars.
- **Exit-code ranking (`@C200`):**
  `0` clean, `1` runtime/test failure, `2` CLI usage / missing input file, `3` compile/parse/admission error, `4` `--deny-warnings`, `124` timeout, `101` internal compiler fault; `worse_exit` ranks `101 > 3 > 4 > 124 > 2 > 1 > 0`.

### Design 2 — In-Process Check, Script Mode, Sandbox Check & Image/Bodies Emitters

Mirrors `src/main.rs:138-216`, `7756-7826`, `9980-10812`, and `src/c/bodies.rs`:

- **`compile_with_placed` in `lil_test_run.loft`:**
  Threads `force_script: boolean` (`--script`), `open_world: boolean` (true when shipping live tier or `e.placed.per_file`, false under `--interpret`, `--lean`, `--ship`), and `placed_out: &per_file::PlacedState` through `compile_bundle_with_diags`, running:
  - `el_headers::refuse_lone_cycles(e)` after pass-2 elaboration (`per_file::LONE_REFUSED`)
  - `scope_check::check(b, upto)` (`e.placed.scoped = true`)
  - `header_write::write_or_check_headers(b, e.placed)` when `per_file::write_dir() != ""` or `LOFT_CHECK_HEADERS` is set
  - `ir_passes::close_program(b)` and `sandbox::run_admission(...)`
- **`--check` and `loft check <file.loft>`:**
  Runs `compile_with_placed`. On diagnostics errors exits `3`; on `--deny-warnings` with warnings exits `4`. When `!opts.native_requested`, prints `ok` and exits `0` (`src/main.rs:10809`). When `opts.native_requested` (`--check --native`), emits C and compiles with `cc` without executing, then prints `ok` and exits `0`.
- **`loft sandbox-check <file.loft>` (`@PLN86 F12`):**
  Loads `loft.toml`'s `[sandbox]` policy, runs `compile_with_placed` + `sandbox::run_admission`, prints `Admitted` (exit `0`) or `Rejected` + admission diagnostics (exit `3`), never executing code.
- **`--emit-image <out.store>` & `--emit-run-image <out.store>` & `--emit-c-bodies <out.c>`:**
  - `--emit-image`: saves `b` via `load::save(b, out)` (and `per_file::save_placed` when `placed.per_file`) and exits `0` without running.
  - `--emit-run-image`: runs `bgen_image::stream` + `bgen_image::install` into `ir::RunImage`, saves via `load::save_run(img, out)`, and exits `0`.
  - `--emit-c-bodies`: emits the compiled stdlib function bodies fragment (`COMPILED_STDLIB_NAMES`, `loft_shared_std__*` wrappers matching `src/c/bodies.rs`) to `<out.c>` and exits `0`.

### Design 3 — In-Process Native C Driver (`lil_c_driver.loft`) & Per-File Build (`lil_per_file.loft`)

Mirrors `src/c_driver.rs`, `src/c_shim.rs`, `src/per_file_build.rs`, and `src/test_runner.rs`:

- **Compiler & tier selection (`lil_c_driver.loft`):**
  - `cc_program()`: `LOFT_CC`, else `CC`, else probes `cc`, `gcc`, `clang`, `cl` via `lib/process`.
  - `native_toolchain()` (`@C102`): runs `<cc> --version` (or `cl`) and formats the first summary line for `loft --version`; when no C compiler is present, bare `loft <file.loft>` falls back cleanly to `--interpret` (refusing only if `--native` / `--native-c` was explicitly requested).
  - `Tier`:
    - `Release` (`--ship`): `-std=c11 -w -O3` (and disables `@FR-R-CSplit` function splitting)
    - `Production` (`--production`): `-std=c11 -w -O2` (keeps named frames for logged faults)
    - `Debug` (`--native-debug`): `-std=c11 -w -O0 -g` (plus `#line` directives in `cgen`)
    - `Check` (default `--native`): `-std=c11 -w -O1`
  - `msvc_args(gnu)`: exact 1-to-1 flag translation matching `src/c_driver.rs:71-98` (`/std:c11`, `/W0`, `/Od`, `/O1`, `/O2`, `/Z7`, `/D...`, `<lib>.lib`).
- **`--emit-c <out.c>`, `--emit-c-lines`, `--native-emit [out.c]`:**
  - `--native-emit` with no path defaults to `<dir_of_script>/.loft/<stem>.c` (`mkdir_all` first).
  - Calls `cgen::emit_program_placed(b, placed, runtime)` in-memory and writes `<out.c>` directly (writing `<out.c>.refused` and exiting `3` on refusal when `placed.per_file`).
- **Monolithic & split-unit compilation + caching + `--out <dir>`:**
  - Computes a content digest over the emitted C bytes, runtime headers, `[c]` package shims, `cc` identity, and `cc_flags`.
  - Looks up `<cache_dir>/native-c-<key>` (skipped under `LOFT_NO_CACHE=1`).
  - If `c_code.starts_with("/*@LOFT_UNIT ")`, splits each `/*@LOFT_UNIT <role>*/` chunk into `<stage>/u_<i>.c`, compiles `"shared"` / `"runtime"` with `-DLOFT_SPLIT_OWN` and `"file ..."` with `-DLOFT_SPLIT_USE` in parallel via `Process.start()` / `wait()`, compiles any package `[c]` shims (`loft.toml`), and links all `.o` files with `-lm -lpthread -ldl` (or MSVC equivalents) into `<tmp_exe>`, publishing atomically.
  - If `--out <dir>` is set: copies the executable (named `<stem>`) and any dynamic library artifacts into `<dir>` and returns `0` without running.
  - Otherwise executes the binary via `lib/process` with `user_args`, anchoring `LOFT_SOURCE_DIR` / cwd (`#cwd`), streaming stdout/stderr, and returning its exit status.
- **`loft test --native` / `--tests --native`:**
  - Per test file, compiles in-memory with `compile_with_placed`; pure `@EXPECT_ERROR` files finish after diagnostic verification; remaining native-eligible test functions emit one C test unit via `cgen::emit_tests_of_placed`, compile through `lil_c_driver::compile_c_unit`, and run each discovered function `<bin> <fn_name>` in its own child process, aggregating `@C200` verdicts and the `[ran on native only ...]` summary identically to `src/test_runner.rs`.
- **Automatic per-file driver (`lil_per_file.loft`, `@PLN249` B10d + B18):**
  - Enabled on semantics-tier `--native` builds unless `LOFT_PER_FILE=0` or `--ship`.
  - Maintains `<prog_dir>/.loft/per-file/<stem>/{hdr,units,jobs,main.uses}`.
  - Reads `@use`, `@reaches`, `@api`, `@bodied`, and `@calls` from `hdr/*.hdr.keys`, computes `use_groups` and `in_call_cycles` (Tarjan SCC), and spawns dirty library jobs in topological levels using `crt::exe_path()` (`--native-emit <job>/unit.c <job>/root.loft`, setting `LOFT_LONE_MEMBER=1` when a single cycle member outside cross-file call cycles moved).
  - Parses the main file with all libraries placed from `hdr/`, emits `c::link` + main unit, compiles only changed `.c` units to `.o`, and links.

### Design 4 — Introspection Completion, Formatter, Code Intelligence & Diagnostic Fixers

Mirrors `src/interp/introspect.rs`, `tools/fmt/whole.loft`, `src/lsp.rs`, and `src/fix_apply.rs`:

- **Introspection completion (`debug_log.loft` + `lil_cli.loft`):**
  - Retire `--show-rust` and `--rust-out` with `src/main.rs:7839`'s exact message and exit `2` (`@C170`).
  - Support `--bytecode-out <path>`, `--slots-out <path>`, `--types-out <path>` (writing each section to disk instead of stdout, as `tests/selfhost.rs:288` uses!).
  - Support `--bc-roundtrip`, `--show-resolution` + `--why <name>`, `--diff <other.loft>`, and `--trace`.
- **Built-in formatter (`loft fmt [--check | --write] <file | dir | ->…`, `lil_fmt.loft`):**
  - Packages `tools/fmt/whole.loft` as `lil_fmt::run_fmt(args)`: formats `.loft` files or recursive directories (skipping `.loft/` and `target/`) or `-` (stdin); prints formatted output by default, rewrites changed files under `--write`, or exits `1` naming unformatted files under `--check`.
- **Code-intelligence & schema subcommands (`lil_intel.loft`):**
  - `loft symbols <file> [--json]`: outlines top-level `fn`, `struct`, `enum`, `type`, `const` with 1-based line/col and doc summary from `syntax::parse_file`.
  - `loft def <name> [file] [--json]`: resolves free definitions and `Type.method` signatures + doc comments across the file / package / stdlib.
  - `loft hover <file> <ln> <col> [--json]`: token + elaborated definition/type at 1-based `(ln, col)`.
  - `loft refs <name> [root] [--json]`: lexes all `.loft` files under `root` (default `.`) and prints `file:line:col` (or JSON array) for identifier matches.
  - `loft tag <@TAG> [--json]`: reads `index/tags.json` + `index/features.json` via `default/06_json.loft` (`json_parse`) and renders markdown or JSON (`src/main.rs:7377`).
  - `loft api [name | --registry [--refresh]]` & `loft api-surface <file | --diff a b> [--json]`: prints public signatures + doc comments with bodies stripped.
  - `loft layout <accept | check | upgrade> <file> [store…]`: compares/writes `.dschema` layout baselines and runs store layout upgrades.
  - `loft targets [<target>]` & `--generate-log-config [path]` & retired `loft generate` (`@PLN225` exit `1`).
- **Diagnostic explain & mechanical fixes (`lil_fix.loft`):**
  - `--explain` (`LOFT_EXPLAIN=1`) appends fix hints registered on diagnostics; `--report-copies` (`LOFT_REPORT_COPIES=1`) emits unbound structure copy notices.
  - `loft fix [--apply] <file…>` applies candidate mechanical fixes in memory, re-runs `compile_with_placed` to verify diagnostics drop without new errors, and writes verified edits when `--apply` is given.
  - `--migrate-long [--dry-run] <path>` rewrites legacy `long` / `0l` tokens via `lex`.

### Design 5 — Project Workflow (`new`, `build`, `check`, `test --deps`, `cache`, `develop`, `doc`) & Registry

Mirrors `src/build_phase.rs`, `src/cache_gc.rs`, `src/develop.rs`, `src/doc_site.rs`, and `src/install.rs`:

- **`loft new <name> [--native] [--chunk]`:** validates package name (`@C101` reserved-name refusal), scaffolds `loft.toml`, `src/<name>.loft`, `tests/basic.loft`, `README.md`, plus `c/<name>.c` (`--native`) and `.github/workflows/library-ci.yml` (`--chunk`).
- **`loft cache <status | prune [--all] | warm>`:** inspects/prunes `~/.loft/` and `.loft/` native/header/stdlib caches.
- **`loft build [target…] [--force|--fresh] [--install]` & project `loft check [target…]`:** parses `loft.toml` (`[package]`, `[build]`, `[[test]]`), builds requested targets into `dist/` (and `~/.loft/lib/` under `--install`), and runs `[[test]]` gates for `loft check`.
- **`loft test --deps[=direct|=transitive] [--lock=PATH] [--skip=a,b] [--strict-deps]`:** walks `[dependencies]` in `loft.toml` (path deps, sibling dirs, `loft.lock` pins in `~/.loft/registry`), running the test runner across each non-skipped dependency and combining `@C200` exit codes.
- **`loft doc [path|library] [-o dir]` & `loft develop [--done] <name> [--path <dir>]`:** generates package HTML docs into `<pkg>/doc/` (or `-o <dir>`), and toggles local editable `lib/<name>` overrides.
- **Registry & packaging (`lil_registry.loft`):** `install` (local `.` / `/path` + registry fetch), `pin`, `update`, `search`, `info`, `list-installed`, `audit`, `package [--tarball-only]`, `publish`, `yank`, `bundle export|import`, `registry sync|check|list`, `build-native`, `compat`, `self-update`, `verify-self`.

### Design 6 — Cross-Targets, Interactive REPL/Debugger & Process Placement

Mirrors `src/wasm.rs`, `src/html_embed.rs`, `src/android.rs`, `src/esp_app.rs`, `src/repl.rs`, `src/debugger.rs`, and `src/lib_placement.rs`:

- **Cross-targets (`lil_targets.loft`):** reuses `cgen` C output compiled through `clang --target=wasm32-wasi` (`--native-wasm`), WebGL2/JS single-page bundler (`--html`, `--threads`/`--no-threads`, `--names`, `--host-provided`, `--assets`), Android NDK clang + APK packager (`--native-android`), and ESP-IDF 32-bit project emitter (`--native-esp` implying `LOFT_WIDTH=32`).
- **Interactive REPL & debugger (`lil_interactive.loft`):** `loft repl` / bare `loft` (`--fresh`) evaluates lines incrementally via `script.loft` + `fill_run`, persisting session history; `loft debug <file>:<line>` arms a line breakpoint in `debug_log::run_def_logged` with `:step`, `:next`, `:print`, `:bt`, `:continue`.
- **Out-of-process placement:** `--lib-worker` and `--lib-server` over POSIX sockets / shared memory (`crt`).

---

## Small, Safe Implementation Steps

Each step lands as a small, reviewable unit on `selfhost/front/loft.loft` (+ its helper module),
compiles the single native `loft` executable, and verifies behavior directly against
`target/release/loft` before moving to the next step:

1. **Step 1 — `crt` env/exe primitives & `lib/process` dependency (`S`):**
   Add `crt::set_env`, `crt::unset_env`, and `crt::exe_path` in `selfhost/crt/`, add
   `process = { path = "../lib/process" }` to `selfhost/loft.toml`, and verify `tests/selfhost.rs`
   and `crate_layers.py check` stay green.
2. **Step 2 — Unified `CliOptions` parser, `--`, `--help`, `--version` (`@C102`), `@C200`, and env-flag forwarding (`S`):**
   Create `selfhost/src/lil_cli.loft` mirroring `src/main.rs`'s single-pass `argv` loop (`--`,
   post-file `user_args`, `--width`, `--production`, `--log-conf`, `--dev-soft-halt`, `--errors`,
   `--explain`, `--report-copies`, `--no-warnings`, `--deny-warnings`, `--timeout`, retired
   `--show-rust` / `generate` refusals) + self-contained stdlib/runtime discovery (`--path` +
   `exe_path` fallback), while keeping legacy `--std-defs` / `--slots` / `--test` working.
3. **Step 3 — In-process `--interpret`, `--script`, `--check` / `check <file>`, `sandbox-check`, and `--emit-image` / `--emit-run-image` (`S`):**
   Thread `@PLN249` `PlacedState`, `force_script`, and `open_world` through `lil_test_run.loft`,
   and wire `--interpret`, `--script`, `--check` / `check <file.loft>`, `sandbox-check`,
   `--emit-image`, and `--emit-run-image` directly in `lil_cli.loft`.
4. **Step 4 — In-process `--emit-c`, `--emit-c-lines`, `--native-emit [out.c]`, and `--emit-c-bodies` (`S`):**
   Link `loft_cgen` into `selfhost/front/loft.loft` and emit monolithic and `@PLN249` split/placed
   C units (including default `.loft/<stem>.c` and `#line` debug mode) directly in-process.
5. **Step 5 — In-process Native C Driver (`lil_c_driver.loft`): `--native`, default native run, `--ship`, `--native-debug`, `--out <dir>`, and `--check --native` (`M`):**
   Compile monolithic and `/*@LOFT_UNIT` split C units + `[c]` shims via `lib/process` (`cc` /
   `msvc_args`) with `.loft/cache/` caching, `--out <dir>` distribution output, and automatic
   fallback to `--interpret` when no C compiler is installed.
6. **Step 6 — In-process `loft test --native` / `--tests --native` (`S`):**
   Wire `cgen::emit_tests_of_placed` + `lil_c_driver` per-function execution into `loft.loft` so
   `loft test --native` runs with no Python driver.
7. **Step 7 — Complete `introspect` (`--bytecode-out`, `--slots-out`, `--types-out`, `--bc-roundtrip`, `--why`, `--diff`, `--trace`), `targets`, and `--generate-log-config` (`S`):**
   Finish every `introspect` flag and static query subcommand in `loft.loft`.
8. **Step 8 — In-process `loft fmt [--check|--write]` (`S`):**
   Wire the loft-written formatter (`lil_fmt.loft`) directly into `loft.loft`.
9. **Step 9 — Code-intelligence & schema subcommands (`symbols`, `def`, `hover`, `refs`, `tag`, `api`, `api-surface`, `layout`) (`M`):**
   Land `lil_intel.loft` over `loft_syntax`, `el`, `ir`, and `06_json.loft`.
10. **Step 10 — Automatic per-file build driver (`lil_per_file.loft`, `@PLN249` B10d + B18) (`M`):**
    Drive `.loft/per-file/<prog>/` incremental parallel rebuilds from `loft.loft` spawning itself.
11. **Step 11 — Diagnostic `--explain`, `--report-copies`, `loft fix [--apply]`, and `--migrate-long` (`M`):**
    Land `lil_fix.loft`.
12. **Step 12 — Project & cache workflow (`new`, `cache`, `build`, project `check`, `test --deps`, `develop`, `doc`) (`M`):**
    Land `lil_project.loft`.
13. **Step 13 — Package & registry subcommands (`install`, `pin`, `update`, `search`, `info`, `list-installed`, `audit`, `package`, `publish`, `yank`, `bundle`, `registry`, `build-native`, `compat`, `self-update`, `verify-self`) (`MH`):**
    Land `lil_registry.loft`.
14. **Step 14 — Cross-targets (`--native-wasm`, `--html`, `--native-android`, `--native-esp`) and interactive/placement modes (`repl`, `debug`, `--lib-worker`, `--lib-server`) (`H`):**
    Land `lil_targets.loft` and `lil_interactive.loft`, completing full binary switch parity.
