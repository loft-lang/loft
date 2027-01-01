#!/usr/bin/env bash
# The native backend the tests compile through: the C, named as CI's PR gate names it (@PLN203).
export LOFT_NATIVE_BACKEND="${LOFT_NATIVE_BACKEND-c}"
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# One-pass-find-all-problems workflow (see doc/claude/RUNNING_TESTS.md).
#
# Default mode: runs the CURATED set — everything except a short, named list of
# slow-and-few binaries (scripts/test_subjects.sh).  3733 of 3833 tests in ~70s
# instead of ~370s, so a run before every commit is affordable; the full suite is
# what you reach for, not what you have to remember to avoid.  Nothing the
# curated set skips can reach main: CI's `Test (ubuntu-latest)` runs the suite
# unsharded and is a required check.
#
# Tees the raw log to /tmp/loft_test.<id>.log (or $1); the summary writes to
# /tmp/loft_problems.txt (or $2) when the run finishes.  Avoids the
# fix-one-rerun-see-next loop that pays the compile + test-startup
# cost on every iteration.
#
# `<id>` is a per-checkout tag derived from the repo root, so two
# working trees (e.g. sibling agent checkouts) can run this script
# concurrently without sharing pid/log/summary files — a shared pid
# file let one tree's --wait consume the other's run.  The summary
# keeps the documented stable path PLUS the per-checkout copy; every
# mode prints the exact paths it used.
#
# Peek mode (no compile): `./scripts/find_problems.sh --peek` inspects
# the in-flight log and prints any failures
# discovered so far.  Shows last script run before a SIGSEGV so
# wrap-suite crashes point at the specific .loft file that blew up.
#
# Usage:
#   ./scripts/find_problems.sh                         # CURATED run+wait (~70s)
#   ./scripts/find_problems.sh --preflight             # zero-compile static & audit checks (<2s)
#   ./scripts/find_problems.sh --full                  # every test (~370s)
#   ./scripts/find_problems.sh --subject store         # one subject (seconds)
#   ./scripts/find_problems.sh --changed [ref]         # the subjects the diff touches
#                                                      #   (uncommitted edits; or vs ref)
#   ./scripts/find_problems.sh --list-subjects         # subjects + what is excluded
#   ./scripts/find_problems.sh --bg                    # run in background
#   ./scripts/find_problems.sh /tmp/log /tmp/problems  # custom paths
#   ./scripts/find_problems.sh --peek                  # in-flight peek
#   ./scripts/find_problems.sh --wait                  # wait for a --bg run
#   ./scripts/find_problems.sh --stop                  # stop THIS checkout's --bg run
#   ./scripts/find_problems.sh --poison-host windows   # the selection under the emulated
#                                                      #   Windows host (LOFT_POISON_HOST): on
#                                                      #   request, never the standing gate
#
# The selection flags combine with --bg: `--full --bg`, `--subject parser --bg`.
#
# All state is keyed by the checkout (dir name + path hash), so `--stop` only ever
# touches this working tree's run — never a sibling checkout's.  Never use a broad
# `pkill -f nextest`: it reaches into other checkouts and starts a run-killing battle.
#
# Reach for this any time a refactor is expected to surface multiple
# failures (e.g. after renaming a widely-used API, touching parser
# code paths, or replacing a native's signature).  For focused work
# on ONE test family, prefer a prefix filter instead:
#   cargo test --release --test issues q3_to_json
#
# Rule: never run `cargo test --release` (the full suite) in the
# foreground.  Always go through `--bg` so the blocking run does
# not occupy the terminal for 60-90 s.  `cargo clippy` and single-
# file tests stay foreground.
#
# ⚠ That rule is for a HUMAN at a terminal, where the cost is a blocked prompt.
# An AGENT wants the opposite: run the BLOCKING form and let its harness put the
# command in the background, because the harness notifies when the process it
# started exits.  `--bg` returns in seconds, so a harness watching the command
# sees a fast exit and has nothing left to report — and the agent falls back to
# polling.  Two backgrounding mechanisms; using both cancels the notification.
#
# ⚠ And never wait on this with a `pgrep` loop: `until ! pgrep -f "cargo nextest"`
# matches the waiting shell's OWN command line and never terminates.  Use `--peek`
# (reads state, not process tables) or `--wait` (watches the recorded pid).
set -euo pipefail

# Cache clean/release rebuilds with sccache when present (no-op otherwise).
source "$(dirname "${BASH_SOURCE[0]}")/sccache_env.sh"

# Per-checkout tag: the readable dir NAME plus a hash of the full path (distinct even when two
# checkouts share a basename).  So the log / pid / output files are `/tmp/loft_test.<dir>.<hash>.…`
# — named by their checkout, so two agents in sibling checkouts (e.g. `loft` and `loft2`) never
# share a file and `--stop` only ever touches THIS checkout's run.
REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# One checkout per run: the rebuilds below `cd` to the SCRIPT's checkout while the tests run in
# the CURRENT one, so another checkout's script, run from here, rebuilt that checkout's
# `target/release/loft` under whoever was using it and tested this tree against a stale build.
HERE=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
if [[ "$(cd "$HERE" && pwd -P)" != "$(cd "$REPO_ROOT" && pwd -P)" ]]; then
  echo "find_problems.sh: this is $REPO_ROOT's script, run from $HERE — run $HERE/scripts/find_problems.sh" >&2
  exit 2
fi
REPO_HASH=$(printf '%s' "$REPO_ROOT" | cksum | cut -d' ' -f1)
REPO_SLUG=$(printf '%s' "$(basename "$REPO_ROOT")" | tr -c 'A-Za-z0-9._-' '_')
REPO_TAG="$REPO_SLUG.$REPO_HASH"
# The janitor runs beside every build this starts, detached (RUN_BOUNDS.md § Scratch hygiene).
"$REPO_ROOT/scripts/disk_janitor.sh" --background 2>/dev/null || true
# The per-checkout server-test port offset used to be computed here and exported.  It is now
# `common::checkout_port_offset`, which reproduces `(cksum(path) % 6 + 1) * 2000` in Rust — the
# SAME bands, so nothing moved, but every way of running the suite gets them: `make ci` and a
# bare `cargo test` as well as this script.  That gap was loft#1193 — two gates running at once
# collided on fixed ports and the red read as a browser bug.  Set `LOFT_TEST_PORT_OFFSET` by
# hand to pin a band.

# Keep native/wasm compiles OFF a small /tmp tmpfs.  The native test harness
# writes generated `.rs` + cached binaries via `scratch_dir()` (LOFT_TMPDIR,
# else temp_dir()), and rustc/rust-lld put their link intermediates under
# TMPDIR — both default to /tmp, which on this box is a ~7.5G tmpfs.  Parallel
# native compiles then exhaust it and the linker dies with SIGBUS (signal 7),
# manifesting as flaky, unrelated test failures.  Redirect both to a disk-backed
# dir, per-checkout (persistent, so the content-hash native cache survives
# run-to-run).  std::env::temp_dir() honours TMPDIR on Unix, so this one var also
# moves every `temp_dir()` user (cross_mode/exit_codes/html_wasm).  MUST live
# OUTSIDE the repo: a `target/`-relative TMPDIR breaks the package/registry tests
# (they build fixtures in temp_dir and package/extract them — anything under
# `target/` is excluded, so loft.toml goes missing).  /var/tmp is disk-backed.
#
# A sandbox, though, may not include /var/tmp in its write allow-list, so every
# test that writes via temp_dir() then fails "Read-only file system".  So VERIFY
# /var/tmp is actually writable (the dir can exist yet still be write-denied);
# if not, fall back to the INHERITED TMPDIR — a sandbox sets that to a writable,
# disk-backed scratch dir — or /tmp.  Non-sandbox machines are unaffected.
INHERITED_TMPDIR="${TMPDIR:-/tmp}"
LOFT_TEST_SCRATCH="/var/tmp/loft-test-scratch-$REPO_TAG"
if ! ( mkdir -p "$LOFT_TEST_SCRATCH" && touch "$LOFT_TEST_SCRATCH/.wtest" ) 2>/dev/null; then
	LOFT_TEST_SCRATCH="$INHERITED_TMPDIR/loft-test-scratch-$REPO_TAG"
	mkdir -p "$LOFT_TEST_SCRATCH"
fi
rm -f "$LOFT_TEST_SCRATCH/.wtest" 2>/dev/null
export TMPDIR="$LOFT_TEST_SCRATCH"
export LOFT_TMPDIR="$LOFT_TEST_SCRATCH"
# The suite-backed checks (index hygiene's decision guards, the receipts) read the suite at
# this tree's pin, not whatever ../loft-suite has checked out (scripts/suite_pin.py keeps an
# explicit LOFT_SUITE_DIR; without network it answers nothing and the default stands).
if _suite_dir=$(python3 "$(dirname "$0")/suite_pin.py" 2>/dev/null); then
	export LOFT_SUITE_DIR="$_suite_dir"
fi
LOG_DEFAULT=/tmp/loft_test.$REPO_TAG.log
OUT_DEFAULT=/tmp/loft_problems.$REPO_TAG.txt
OUT_STABLE=/tmp/loft_problems.txt
PID_FILE=/tmp/loft_test.$REPO_TAG.pid
# The hard cap: no single run passes 20 minutes (scripts/hard_cap.sh; CI_BUDGET.md).  Counted
# from this invocation or its turn for cargo, so the native-fixture rebuild is inside it.
HARD_CAP_SECS=1200
INVOKED_AT=$(date +%s)
# This run's place in the machine's waiting line, held until its last test has ended.  The cap counts
# from the turn: a wait for room is not this run's time.
take_turn() {
  LOFT_CARGO_TURN=$("$REPO_ROOT/scripts/cargo_turn.py" take --for $$ --what find_problems.sh)
  CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-$("$REPO_ROOT/scripts/cargo_turn.py" threads)}
  export LOFT_CARGO_TURN CARGO_BUILD_JOBS
  INVOKED_AT=$(date +%s)
}
# Milliseconds since the epoch.  `date +%s%N` is GNU-only: BSD date (macOS) prints a literal
# `N`, and every timing line this script wrote there was garbage.
now_ms() { perl -MTime::HiRes=time -e 'printf "%d", time * 1000'; }

# Build what the test suite runs before running it: the dev library, the
# release `loft` when a selected binary spawns it, and the library's unit
# tests.  A library's compiled part is a hosted C unit loft builds on first
# use, keyed on the loft build that asks, so nothing else is derived here.
#
# Cargo is incremental, so each step is ~free on a clean tree.  Logs
# go to /tmp/loft_cdylib.log so the test log stays focused on test
# output.  Failures here print a warning but do not stop the test run;
# the pre-existing in-test detection will surface the underlying
# problem with a specific rebuild command.
# Per-step wall-clock timings accumulate in /tmp/loft_timings.txt and
# stream live to stderr so a slow `--bg` start is visible.  Format:
#   `  release loft binary            3.4s`  (always >= 0.1s precision)
# A `=== Wall-clock timing summary ===` block prints at run/wait end.
TIMINGS_FILE=/tmp/loft_timings.$REPO_TAG.txt
# Every test's duration and status from the latest run: `status<TAB>seconds<TAB>binary<TAB>test`.
TEST_TIMES_FILE="${TIMINGS_FILE%.txt}.tests.tsv"

# Pick the test runner.  cargo-nextest parallelises at the test level
# (cargo-test only at the binary level), giving 2-3x faster wall-clock
# on the loft suite.  Falls back to plain `cargo test` if nextest
# isn't installed.  `--profile default` matches `.config/nextest.toml`'s
# fail-fast=off-by-default-flag-set / no-retries / immediate-failure
# settings.
test_runner_cmd() {
  if cargo nextest --version >/dev/null 2>&1; then
    # No `--release`: the test binaries are built in the dev/test profile, the SAME
    # profile `make ci` and CI's Test job use (@PLN159 phase B).  With `--release` here
    # a source edit cost THREE builds of the 267 test binaries — release for this loop,
    # dev for `cargo build --all-targets`, test for nextest — and none of the three was
    # reused by the next.  Now one build serves the loop and the gate.  The release
    # `loft` binary is still built by rebuild_native_cdylibs, because some tests spawn
    # target/release/loft.
    # `--status-level pass`: every test's line, with its duration, lands in the log, so each
    # run says what it spent where (`=== Slowest test binaries ===` in the summary and
    # $TEST_TIMES_FILE) — a run that hits the cap names its slow tests itself, with no second
    # run to find them (CI_BUDGET.md § the 20-minute cap).
    # Two passes in ONE run, as the gate's (`make ci`): everything but the starvation victims —
    # the networked tests a rustc storm starves — with the storm makers six wide
    # (.config/nextest.toml's default profile), then the victims alone under `ci-victims`, once
    # every storm has ended.  The set is the profile's (`ci_test_filter.py victims`).
    local base="cargo nextest run --no-fail-fast --status-level pass"
    local victims
    victims=$(python3 "$REPO_ROOT/scripts/ci_test_filter.py" victims 2>/dev/null)
    if [[ -z "$victims" ]]; then
      if [[ -n "${TEST_SELECT:-}" ]]; then echo "$base -E '$TEST_SELECT'"; else echo "$base"; fi
      return
    fi
    local sel="${TEST_SELECT:-all()}"
    # The lifetime check over the corpus, when the change can move it (`lifetime_check_due`).
    local lifetime=""
    [[ -n "${LIFETIME_DUE:-}" ]] && lifetime="; $base --no-tests=pass --run-ignored only -E 'binary(ownership_oracle) & test(records_lifetime_ratchet)'"
    echo "$base -E '($sel) & not ($victims)'; $base --no-tests=pass --profile ci-victims -E '($sel) & ($victims)'$lifetime"
  else
    # No filterset support in plain `cargo test` — it runs everything, which is
    # the safe direction to fall back in.
    echo "cargo test --no-fail-fast"
  fi
}

# Sweep the disk-backed fixture scratch before a full run: tests write
# fixtures (and their .loft/cache native binaries) under target/test-tmp —
# per-run artifacts that otherwise accumulate run over run.  Owned by THIS
# repo's tests only, so the sweep can be unconditional.  Then make sure the
# disk has room for the run (scripts/disk_headroom.sh): a run that starts on
# a full disk reports truncated objects and missing artefacts as test failures —
# 71 of them in one run, 2026-09-28 — and the reclaim escalates only as far as
# the shortfall needs, this checkout's own scratch included when no gate is
# alive.  Below its floor it refuses, and so does the run: `set -e` is off in
# the callers' subshells, so the refusal is made explicit here.
sweep_test_tmp() {
  rm -rf "$(dirname "$0")/../target/test-tmp" 2>/dev/null || true
  "$(dirname "$0")/disk_headroom.sh" --scratch "$LOFT_TEST_SCRATCH" >&2 || {
    echo "refusing to run on a full disk" >&2
    exit 1
  }
}

# Run all rebuilds in parallel.  Each cargo invocation has fixed
# startup overhead (~0.05–0.7 s on a no-op rebuild); doing them in
# parallel collapses the serial 1.5–2 s wall-clock to whatever the
# slowest single rebuild costs.  When something genuinely needs
# rebuilding the wins are larger (10s of seconds).
#
# Per-step timings are written to per-PID files and concatenated
# back into TIMINGS_FILE in submission order so the summary stays
# stable.
rebuild_one() {
  local label="$1" dir="$2" cmd="$3" log="$4" timing_file="$5"
  local start_ns end_ns elapsed_ms
  start_ns=$(now_ms)
  if ! bash -c "$cmd" >> "$log" 2>&1; then
    echo "warning: rebuild of $dir failed — see $log" >&2
  fi
  end_ns=$(now_ms)
  elapsed_ms=$(( end_ns - start_ns ))
  printf '  %-44s %6d.%03ds\n' "$label" \
    "$(( elapsed_ms / 1000 ))" "$(( elapsed_ms % 1000 ))" \
    > "$timing_file"
}

# @PLN159 phase I — what the current selection needs beyond the dev build.
# Sets NEED_RELEASE (a selected binary spawns `target/release/loft`) and NEED_LIB_TESTS (whether
# the selection runs crate-internal `--lib` unit tests, which `subject:*` and `changed:*` filter
# out by naming `tests/*.rs` integration binaries).  The full and the curated run need both.
# A `--subject` / `--changed` selection checks `NEED_RELEASE` by READING the selected sources,
# not by guessing from the subject's name.
NEED_RELEASE=1
NEED_LIB_TESTS=1
selection_needs() {
  NEED_RELEASE=1
  NEED_LIB_TESTS=1
  case "${SELECT_LABEL:-curated}" in
    subject:*|changed:*) NEED_LIB_TESTS=0 ;;
    *) return 0 ;;
  esac
  local b src
  NEED_RELEASE=0
  for b in $(grep -oE 'binary\([a-z0-9_]+\)' <<<"${TEST_SELECT:-}" | sed -E 's/binary\((.*)\)/\1/' | sort -u); do
    src="$REPO_ROOT/tests/$b.rs"
    [[ -f "$src" ]] || { NEED_RELEASE=1; return 0; }
    # A SPAWN of the release binary — `join("target/release/loft")` or a
    # `harness_command(…release/loft…)` (or `Command::new`) on a non-comment line.  `parse_errors`,
    # `testing` and `exit_codes` only NAME the path in a comment or a string.
    grep -vE '^[[:space:]]*//' "$src" | grep -qE 'join\("target/release/loft"\)|(Command::new|harness_command)\([^)]*release/loft' && NEED_RELEASE=1
  done
  return 0
}

rebuild_native_cdylibs() {
  local repo_root
  repo_root=$(cd "$(dirname "$0")/.." && pwd)
  local log=/tmp/loft_cdylib.$REPO_TAG.log
  : > "$log"
  : > "$TIMINGS_FILE"
  local timing_dir
  timing_dir=$(mktemp -d /tmp/loft_timings.XXXXXX)
  local rebuild_start_ns
  rebuild_start_ns=$(now_ms)

  if [[ "${LOFT_PARALLEL_REBUILD:-0}" == 1 ]]; then
    echo "=== rebuild_native_cdylibs (parallel; per-step timings) ===" >&2
  else
    echo "=== rebuild_native_cdylibs (serial; per-step timings) ===" >&2
  fi

  local jobs=()
  local timing_files=()
  local idx=0

  # SERIAL by default (`LOFT_PARALLEL_REBUILD=1` restores the fan-out), and the honest
  # reason is NOT speed — measured head-to-head on this 14-core box, same four builds each
  # forced cold: **serial 109 s, parallel 89 s**.  The fan-out is ~20 % faster.
  #
  # What serial buys is PREDICTABILITY on a shared machine.  Each of these is a `cargo
  # build` that already parallelises across every core, so four at once do not get four
  # times the hardware — they divide it, and they divide it with whatever else the box is
  # doing (an editor, a browser, an agent running benchmarks).  The observed spread on this
  # block across today's runs was 30.8 s to 112.7 s, with the release step alone going 30 s
  # → 112 s.  ⚠ Both of those were PARALLEL runs, so that spread measures LOAD, not
  # scheduling — it is the argument for a steadier build, not evidence that serial is
  # faster, and an earlier version of this comment got that wrong.
  #
  # THE REGIME THIS IS CHOSEN FOR IS THREE OR FOUR AGENTS ON ONE BOX, which is the normal
  # case here; a box running a single gate is the exception (a perf-test machine).  Measured
  # above, one cargo build averages ~3.5 of 14 cores, so the arithmetic is:
  #
  #   1 agent,  parallel:  4 builds x 3.5 = 14 cores  -> saturates exactly, 20 % faster
  #   4 agents, parallel: 16 builds x 3.5 = 56 cores  -> 4x oversubscribed, everyone thrashes
  #   4 agents, serial:    4 builds x 3.5 = 14 cores  -> saturated, nobody oversubscribed
  #
  # Per-agent parallelism MULTIPLIES across agents, so the fan-out that wins alone is the
  # one that destroys a shared box.  Serial gives up 20 % in the rare case to stay at
  # capacity in the common one.  Set LOFT_PARALLEL_REBUILD=1 when the box really is yours.
  schedule() {
    local label="$1" dir="$2" cmd="$3"
    local tf="$timing_dir/$idx"
    timing_files+=("$tf")
    idx=$(( idx + 1 ))
    if [[ "${LOFT_PARALLEL_REBUILD:-0}" == 1 ]]; then
      rebuild_one "$label" "$dir" "$cmd" "$log" "$tf" &
      jobs+=($!)
    else
      rebuild_one "$label" "$dir" "$cmd" "$log" "$tf"
    fi
  }

  # @PLN159 phase I — build only what the SELECTION needs.  Measured: after a
  # one-file edit, `--subject parser` spent 158 s here before 13 s of tests, and a
  # parser test spawns no release binary.  The loft the tests spawn is the
  # test-profile binary (`CARGO_BIN_EXE_loft`); the release build serves only the
  # binaries that spawn `target/release/loft`.  `selection_needs` reads the selected
  # binaries' sources for that fact; the curated and the full run need it.
  selection_needs

  # 1. The dev library, alone.  `[profile.dev]` and `[profile.test]` share artifacts
  #    (@PLN159 phase A), so this is the compile nextest is about to do, done first so
  #    it does not overlap the two test builds of step 3 (~1 s when current).
  echo "== rebuild the dev library ==" >> "$log"
  schedule "dev library" "$repo_root" \
    "cd '$repo_root' && cargo build --lib -q"

  # 2. target/release/loft — only for a selection that spawns the release binary (the
  #    html/browser/engine_host suites and a few CLI ones), so under the loop those tests
  #    do not measure whatever `make ci` last built.  The release profile is not
  #    incremental: this is the 90–160 s step the selection skips when it can.
  if [[ "$NEED_RELEASE" == 1 ]]; then
    echo "== rebuild release loft ==" >> "$log"
    schedule "release loft binary" "$repo_root" \
      "cd '$repo_root' && cargo build --release --bin loft -q"
  else
    printf '  %-44s %s\n' "release loft binary" "skipped — no selected binary spawns target/release/loft" >&2
  fi

  # Wait for any parallel rebuilds (none unless LOFT_PARALLEL_REBUILD=1, in which case
  # `wait` exits after the slowest).  Serial builds have already finished.
  for pid in ${jobs[@]+"${jobs[@]}"}; do wait "$pid"; done

  # 3. The library's own unit tests, ALONE, after every rebuild above (also under
  #    LOFT_PARALLEL_REBUILD=1).  Three compiles of the whole crate size each take 4–6 GB:
  #    the library (step 1), its `cfg(test)` build, and the `loft` binary's test build.
  #    Cargo starts a dependent as soon as the library's metadata exists, so left to the
  #    runner the last two overlapped each other (and, while the library rebuilt on every
  #    command in a worktree, the library too): a 14 GiB box fell to 0.5 GB available and
  #    the run was killed.  Built here, the runner meets only the binary's test build and
  #    the small integration tests.  Same command shape as the runner, so the same unit.
  if [[ "$NEED_LIB_TESTS" == 1 ]] && cargo nextest --version >/dev/null 2>&1; then
    echo "== build the library's unit tests ==" >> "$log"
    local tf="$timing_dir/$idx"
    timing_files+=("$tf")
    idx=$(( idx + 1 ))
    rebuild_one "library unit tests" "$repo_root" \
      "cd '$repo_root' && cargo nextest run --no-run --lib" "$log" "$tf"
  elif [[ "$NEED_LIB_TESTS" == 0 ]]; then
    printf '  %-44s %s\n' "library unit tests" "skipped — selection targets integration binaries only" >&2
  fi

  # Collect timings — one file per scheduled job.  Concatenate in
  # scheduled order so the summary table reads top-to-bottom by
  # submission, even though jobs finished in arbitrary order.
  for tf in "${timing_files[@]}"; do
    if [[ -f "$tf" ]]; then
      cat "$tf" >> "$TIMINGS_FILE"
      cat "$tf" >&2
    fi
  done
  rm -rf "$timing_dir"

  local rebuild_end_ns
  rebuild_end_ns=$(now_ms)
  local rebuild_ms=$(( rebuild_end_ns - rebuild_start_ns ))
  printf '  %-44s %6d.%03ds\n' \
    "(rebuild_native_cdylibs total wall-clock)" \
    "$(( rebuild_ms / 1000 ))" "$(( rebuild_ms % 1000 ))" \
    | tee -a "$TIMINGS_FILE" >&2
}

# Extract a compact failure summary from the raw log.
# $1: log path, $2: output path
summarise() {
  local log="$1" out="$2"
  do_summarise "$log" "$out"
  # Keep the documented stable path readable too (last writer wins when
  # several checkouts run concurrently; the per-checkout file is the
  # authoritative one and every mode prints its exact path).
  if [[ "$out" != "$OUT_STABLE" ]]; then
    cp -f "$out" "$OUT_STABLE" 2>/dev/null || true
  fi
}

# The tests' shared C-build cache keeps only what a run used (`scripts/native_cache_prune.py`,
# `c_driver::shared_cache`): pruned after a run that selected every test and finished, never
# after a partial one, which would remove what the tests it left out ask for.
prune_native_cache() {
  local log="$1"
  [[ -z "${TEST_SELECT:-}" ]] || return 0
  grep -aq "^HARD CAP: " "$log" && return 0
  grep -aqE "tests were not run|Cancelling" "$log" && return 0
  python3 "$REPO_ROOT/scripts/native_cache_prune.py" "$REPO_ROOT/target/debug/native-cache" || true
}

# The run's per-test durations (nextest's status lines) into $TEST_TIMES_FILE, and the slowest
# binaries and tests as a block of the summary — with how many of the selected tests the run
# reached, so a run cut by the cap says how much it left and where the time went.
test_times() {
  local log="$1"
  # `LC_ALL=C`: a locale with a decimal comma reads `243.2` as 243 and prints `243,0`.
  LC_ALL=C awk '
    match($0, /^[[:space:]]+(PASS|FAIL|SIGTERM|SIGKILL|SIGSEGV|TIMEOUT|LEAK|SLOW)[[:space:]]+\[[[:space:]]*[0-9.]+s\]/) {
      st = $1; t = $0; sub(/^[^[]*\[[[:space:]]*/, "", t); sub(/s\].*/, "", t)
      rest = $0; sub(/^.*\][[:space:]]+(\([^)]*\)[[:space:]]+)?/, "", rest)
      n = split(rest, w, /[[:space:]]+/); id = w[1]; test = w[2]
      bin = id; sub(/^[^:]*::/, "", bin)
      if (st != "SLOW") printf "%s\t%s\t%s\t%s\n", st, t, bin, test
    }' "$log" > "$TEST_TIMES_FILE" 2>/dev/null || true
  local started reached
  # Summed over the passes: the main one and the starvation victims' (test_runner_cmd).
  started=$(grep -aoE "Starting [0-9]+ tests" "$log" | grep -oE "[0-9]+" | awk '{s+=$1} END{if (NR) print s}')
  reached=$(wc -l < "$TEST_TIMES_FILE" 2>/dev/null || echo 0)
  echo "=== Slowest test binaries (this run; every test in $TEST_TIMES_FILE) ==="
  echo "reached ${reached:-0} of ${started:-?} selected tests"
  LC_ALL=C awk -F'\t' '{ s[$3] += $2; n[$3]++ } END { for (b in s) printf "%8.1f s  %5d tests  %s\n", s[b], n[b], b }' \
    "$TEST_TIMES_FILE" 2>/dev/null | LC_ALL=C sort -rn | awk 'NR <= 15'
  echo "slowest tests:"
  # The cut READS everything: under `pipefail` a `head` that stops early kills `sort` with
  # SIGPIPE once the list outgrows a pipe buffer (a full run), and the summary — and this
  # script's verdict — ends here, red, over a run where every test passed.
  LC_ALL=C sort -t$'\t' -k2 -rn "$TEST_TIMES_FILE" 2>/dev/null | awk 'NR <= 10' \
    | LC_ALL=C awk -F'\t' '{ printf "%8.1f s  %-7s %s::%s\n", $2, $1, $3, $4 }'
}

do_summarise() {
  local log="$1" out="$2"
  {
    # A run the cap ended says so first: every test after the cut is missing, not passed.
    if grep -aq "^HARD CAP: " "$log"; then
      grep -a -A3 "^HARD CAP: " "$log"
      echo
    fi
    test_times "$log"
    echo
    echo "=== Test binaries that reported FAILED ==="
    # Both runner formats: cargo test ("test ... FAILED") and nextest
    # ("        FAIL [   0.040s] (2256/2332) loft::wrap stack_trace_script"
    # + the closing "Summary [...] N failed") — the summary previously
    # missed every nextest failure and reported a failing run as clean.
    grep -a -E "^test .* FAILED$|^[[:space:]]*FAIL \[|failed;|[0-9]+ failed" "$log" \
      | grep -av " 0 failed" || echo "(none)"
    echo
    echo "=== Test stdout blocks for FAILED tests ==="
    grep -a -B1 -A10 "^---- " "$log" || echo "(none)"
    echo
    echo "=== SIGSEGV / signal crashes (with last context) ==="
    # For each SIGSEGV line, include the last 15 lines of context
    # before it — typically captures the last `run "tests/scripts/..."`
    # line so crashes point at a specific .loft file.
    if grep -aq "signal:" "$log"; then
      awk '
        /signal:/ {
          for (i = NR - 15; i < NR; i++) if (i > 0 && buf[i]) print buf[i]
          print "    *** " $0
          print "    ---"
        }
        { buf[NR] = $0 }
      ' "$log"
    else
      echo "(none)"
    fi
    echo
    echo "=== cargo-level target failures (compile or link) ==="
    grep -a -B1 -A3 "error: test failed\|error: .* target\(s\) failed\|error: could not compile" "$log" || echo "(none)"
    echo
    echo "=== panic! / thread panics (inline) ==="
    grep -a -B1 -A3 "thread .* panicked at" "$log" | awk 'NR <= 80' || echo "(none)"
    # If a wrap-suite test SIGSEGV'd, cargo captured its stdout
    # into the void — re-run wrap with --nocapture to recover
    # the last `run "tests/scripts/..."` print before the crash.
    if grep -aq "wrap.* signal:" "$log" || grep -aq "test failed.*--test wrap" "$log"; then
      echo
      echo "=== wrap-suite SIGSEGV rerun with --nocapture ==="
      echo "(to recover the crashing script name)"
      cargo test --test wrap loft_suite -- --nocapture --test-threads=1 2>&1 \
        | grep -E '^(run |thread |test |error:|Caused|  process|Warning: [0-9]+ stores)' \
        | tail -50 || echo "(rerun failed)"
    fi
  } > "$out"
}

# `--peek`: look at the in-flight log without starting a run.
# ── What this run selects ───────────────────────────────────────────────────
# The DEFAULT is the curated set, and the full suite is what you reach for.  That
# way round because the expensive thing should cost a keystroke to ask for, not
# a keystroke to avoid: at 367s a full run is something you skip, and a check you
# skip is not a check.  The curated set is 3733 of 3833 tests in 67s, and it is
# built by EXCLUSION — see scripts/test_subjects.sh for what it drops and why.
source "$(dirname "${BASH_SOURCE[0]}")/test_subjects.sh"

SELECT_LABEL="curated"
TEST_SELECT="$(curated_filter)"
_args=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --full)
      SELECT_LABEL="full"; TEST_SELECT=""; shift ;;
    --subject)
      shift
      [[ $# -gt 0 ]] || { echo "--subject needs a name; try --list-subjects" >&2; exit 2; }
      if ! TEST_SELECT="$(subject_filter "$1")"; then
        echo "unknown subject '$1'.  Known: $(subject_names | tr '\n' ' ')" >&2
        exit 2
      fi
      SELECT_LABEL="subject:$1"; shift ;;
    --changed)
      # @PLN159 phase D — the subjects the diff touches (see changed_filter in
      # test_subjects.sh).  An optional ref widens the diff to a whole branch:
      # `--changed origin/main`.  Falls back to the curated set, saying why, when the
      # diff touches something every binary depends on.
      shift
      _ref="HEAD"
      if [[ $# -gt 0 && "$1" != --* && "$1" != /* ]]; then _ref="$1"; shift; fi
      if TEST_SELECT="$(changed_filter "$_ref")"; then
        SELECT_LABEL="changed:$_ref"
        lifetime_check_due "$_ref" && export LIFETIME_DUE=1
      elif [[ $? -eq 2 ]]; then
        # Nothing differs: nothing to select.  The curated set is for a diff that reaches
        # every binary, and it does not fit the run's cap.  A committed branch is
        # `--changed origin/main`.
        echo "nothing to run: nothing differs from $_ref (a committed branch: --changed origin/main)"
        exit 0
      else
        SELECT_LABEL="curated"; TEST_SELECT="$(curated_filter)"
      fi ;;
    --poison-host)
      # @PLN184 Track W — every selected test meets Windows' rules over this file system.
      shift
      [[ "${1:-}" == windows ]] || { echo "--poison-host takes: windows" >&2; exit 2; }
      export LOFT_POISON_HOST=windows
      shift ;;
    --list-subjects)
      echo "subjects (use: --subject <name>):"
      for s in $(subject_names); do
        f="$(subject_filter "$s" 2>/dev/null)" || continue
        printf '  %-10s %2d binaries\n' "$s" "$(grep -o 'binary(' <<<"$f" | wc -l)"
      done
      echo
      echo "default (no flag) runs everything EXCEPT these, which are slow-and-few"
      echo "and covered by CI's unsharded Test job:"
      printf '  %s\n' "${HEAVY_BINARIES[@]}"
      un="$(unmatched_binaries | tr '\n' ' ')"
      [[ -n "${un// /}" ]] && { echo; echo "matched by no subject (still in the default run): $un"; }
      exit 0 ;;
    --preflight)
      # Zero-compile preflight (<2s): catches formatting, @FR-* citations, @FR-O-Proxy tags,
      # optional_ratchet.json + QUALITY.md walker-audit rows, doc_lint, slot_matrix, and new
      # guard receipts BEFORE paying a 45-60s test-binary compile.  Runs every check (--no-fail-fast).
      shift
      _pf_rc=0
      echo "=== preflight (zero-compile static & audit gates) ==="
      cargo fmt --check || _pf_rc=1
      python3 "$REPO_ROOT/scripts/rule_tags.py" check || _pf_rc=1
      python3 "$REPO_ROOT/scripts/o_proxy_check.py" || _pf_rc=1
      python3 "$REPO_ROOT/scripts/ir_walker_audit.py" optional --check-ratchet || _pf_rc=1
      python3 - "$REPO_ROOT" <<'PY' || _pf_rc=1
import subprocess, sys
from pathlib import Path

root = Path(sys.argv[1])
doc_lines = (root / "doc/claude/QUALITY.md").read_text(encoding="utf-8").splitlines()
checks = [
    ("optional", "| opaque to a wrapped shape", 4, 3),
    ("unspan", "| sites a `Span` hides the shape from", 3, 2),
    ("spellings", "| functions ALSO handling the `TupleGet` spelling", 3, 1),
]
bad = False
for mode, header_prefix, take_n, idx in checks:
    out = subprocess.run(
        ["python3", str(root / "scripts/ir_walker_audit.py"), mode],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    nums = []
    for line in out.splitlines():
        if ":" in line:
            tail = line.rsplit(":", 1)[1].strip()
            if tail.isdigit():
                nums.append(int(tail))
                if len(nums) == take_n:
                    break
    h = next((i for i, l in enumerate(doc_lines) if l.startswith(header_prefix)), None)
    if h is None or h + 2 >= len(doc_lines):
        print(f"QUALITY.md: missing table header `{header_prefix}`", file=sys.stderr)
        bad = True
        continue
    cells = [
        int(c.strip().strip("*"))
        for c in doc_lines[h + 2].split("|")
        if c.strip().strip("*").isdigit()
    ]
    if cells != [nums[idx]]:
        print(
            f"QUALITY.md `{mode}` row says {cells} while `ir_walker_audit.py {mode}` reports [{nums[idx]}] — update QUALITY.md",
            file=sys.stderr,
        )
        bad = True

# Check newly added / untracked tests/scripts/*.loft guards for @falsified-at: and HOLDS:
added = set()
for cmd in (
    ["git", "diff", "--name-only", "--diff-filter=A", "HEAD", "--", "tests/scripts"],
    ["git", "ls-files", "--others", "--exclude-standard", "tests/scripts"],
):
    res = subprocess.run(cmd, cwd=root, capture_output=True, text=True)
    for p in res.stdout.splitlines():
        if p.endswith(".loft"):
            added.add(p)
for rel in sorted(added):
    txt = (root / rel).read_text(encoding="utf-8", errors="replace")
    if "@falsified-at:" not in txt:
        print(f"{rel}: missing `// @falsified-at:` control receipt (`make falsify GUARD={rel}`)", file=sys.stderr)
        bad = True
    if "HOLDS:" not in txt:
        print(f"{rel}: missing `// HOLDS:` scoring command", file=sys.stderr)
        bad = True

sys.exit(1 if bad else 0)
PY
      python3 "$REPO_ROOT/scripts/doc_lint.py" --since HEAD || _pf_rc=1
      python3 "$REPO_ROOT/scripts/slot_matrix.py" check || _pf_rc=1
      python3 "$REPO_ROOT/scripts/ci_shards.py" proof || _pf_rc=1
      if [[ "$_pf_rc" -eq 0 ]]; then
        echo "preflight: ok"
      else
        echo "preflight: FAILED (fix the static/audit items above before compiling test binaries)" >&2
      fi
      exit "$_pf_rc" ;;
    -h|--help)
      sed -n '/^# Usage:/,/^# The selection flags/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0 ;;
    # The run modes, read below from the positional list.
    --peek|--stop|--wait|--bg) _args+=("$1"); shift ;;
    # Any other flag is a typo or a flag this script does not have.  It used to fall
    # through to the positional list and become the LOG PATH — `--help` started a curated
    # run teeing into a file named `--help` — so it is refused instead.
    -*) echo "find_problems.sh: unknown flag '$1' (try --help)" >&2; exit 2 ;;
    *) _args+=("$1"); shift ;;
  esac
done
set -- "${_args[@]+"${_args[@]}"}"

# Announced only by the modes that actually RUN something.  `--peek`/`--wait`/
# `--stop` inspect an existing run, and telling them which selection they would
# have used is noise about a decision they are not making.
announce_selection() { echo "selection: $SELECT_LABEL${LOFT_POISON_HOST:+ under LOFT_POISON_HOST=$LOFT_POISON_HOST}"; }

# A run of the curated or full set links every test binary — 382 of them, 16 GB under
# `target/debug` (2026-09-28) — and a disk that cannot hold that ends the run in the
# LINKER (`ld terminated with signal 7 [Bus error]`, `No space left on device`) with a
# log that carries no verdict, which is worse than no run because it looks like one.  So
# the headroom is read before anything is built, against a floor the set's own footprint
# sets, and a run that would not fit says what fits instead.  A subject run links tens of
# binaries, not hundreds, and passes under the floor.  `LOFT_GATE_MIN_FREE_GB` moves the
# floor; `0` switches the guard off.  CI_BUDGET.md § A cloud session.
disk_guard() {
  local floor="${LOFT_GATE_MIN_FREE_GB:-20}"
  [[ "$floor" == "0" ]] && return 0
  case "$SELECT_LABEL" in subject:*|changed:*) return 0 ;; esac
  local where="${CARGO_TARGET_DIR:-target}"
  [[ -d "$where" ]] || where="."
  local free_gb
  free_gb="$(df -Pk "$where" 2>/dev/null | awk 'NR==2 {printf "%d", $4 / 1048576}')"
  [[ -n "$free_gb" && "$free_gb" -lt "$floor" ]] || return 0
  cat >&2 <<MSG
find_problems.sh: ${free_gb} GB free where the ${SELECT_LABEL} set needs about ${floor} GB
  (every test binary is linked; short of that the run dies in the linker with no verdict).
  Run one area instead:  ./scripts/find_problems.sh --subject <name>   (--list-subjects)
  Reclaim space:         make sweep-target · make sweep-scratch · rm -rf target/debug/incremental
  Or run the same gate on GitHub against the pushed commit
  (CI_BUDGET.md § When the local gate is unreliable):
                         gh workflow run ci.yml --ref <branch> -f os=ubuntu-latest
  LOFT_GATE_MIN_FREE_GB=<n> moves this floor; 0 switches it off.
MSG
  exit 2
}
case "${1:-}" in --peek|--wait|--stop) ;; *) disk_guard ;; esac

if [[ "${1:-}" == "--peek" ]]; then
  LOG="${2:-$LOG_DEFAULT}"
  if [[ ! -f "$LOG" ]]; then
    echo "no log at $LOG yet — run without --peek to start a fresh pass" >&2
    exit 1
  fi
  running="no"
  if [[ -f "$PID_FILE" ]] && kill -0 "$(cat "$PID_FILE")" 2>/dev/null; then
    running="yes (pid $(cat "$PID_FILE"))"
  fi
  echo "=== in-flight peek (log: $LOG, $(wc -l < "$LOG") lines, running=$running) ==="
  failures=$(grep -a -E "^test .* FAILED$|^[[:space:]]*FAIL \[" "$LOG" || true)
  segfaults=$(grep -a "signal:" "$LOG" || true)
  if [[ -z "$failures" && -z "$segfaults" ]]; then
    echo "no failures yet"
    echo "current tail:"
    tail -5 "$LOG"
    exit 0
  fi
  if [[ -n "$failures" ]]; then
    echo "$failures"
    echo
    grep -a -B1 -A10 "^---- " "$LOG" || true
  fi
  if [[ -n "$segfaults" ]]; then
    echo
    echo "SIGSEGV detected — last context before crash:"
    awk '
      /signal:/ {
        for (i = NR - 15; i < NR; i++) if (i > 0 && buf[i]) print buf[i]
        print "    *** " $0
      }
      { buf[NR] = $0 }
    ' "$LOG"
  fi
  exit 0
fi

# `--stop`: stop THIS checkout's background run (its wrapper + the nextest/rustc tree it
# spawned), scoped by PID file — never a broad `pkill -f nextest`, which would kill a sibling
# checkout's run and start a battle.
if [[ "${1:-}" == "--stop" ]]; then
  if [[ ! -f "$PID_FILE" ]] || ! kill -0 "$(cat "$PID_FILE")" 2>/dev/null; then
    echo "no background run for $REPO_ROOT (nothing to stop)"
    rm -f "$PID_FILE"
    exit 0
  fi
  pid=$(cat "$PID_FILE")
  # Recursively signal the whole descendant tree rooted at THIS wrapper pid (wrapper →
  # cargo-nextest → nextest runner → test procs), leaves first.  Scoped by pid, so a sibling
  # checkout's run is never touched — no broad `pkill -f nextest`.
  kill_tree() {
    local p=$1 sig=$2 c
    for c in $(pgrep -P "$p" 2>/dev/null); do kill_tree "$c" "$sig"; done
    kill "-$sig" "$p" 2>/dev/null || true
  }
  kill_tree "$pid" TERM
  for _ in 1 2 3; do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
  kill_tree "$pid" KILL
  rm -f "$PID_FILE"
  echo "stopped background run (pid $pid) for $REPO_ROOT"
  exit 0
fi

# `--wait`: wait for a background run to finish, then summarise.
if [[ "${1:-}" == "--wait" ]]; then
  LOG="${2:-$LOG_DEFAULT}"
  OUT="${3:-$OUT_DEFAULT}"
  # A run that has ALREADY finished is a success, not an error.  The pid file is
  # removed by the background subshell the moment it is done, so a `--wait` that
  # starts a second late used to exit 1 with "no background run found" and lose a
  # completed result — the failure mode is worst exactly when the run was fastest.
  # Summarise whatever the log holds instead, and say which case this was.
  if [[ ! -f "$PID_FILE" ]]; then
    if [[ -f "$LOG" ]]; then
      echo "no run in flight — summarising the completed log at $LOG"
    else
      echo "no background run found (expected $PID_FILE) and no log at $LOG" >&2
      exit 1
    fi
  else
    pid=$(cat "$PID_FILE")
    echo "waiting for cargo test pid $pid..."
    while kill -0 "$pid" 2>/dev/null; do sleep 2; done
    rm -f "$PID_FILE"
  fi
  summarise "$LOG" "$OUT"
  echo
  echo "=== Wall-clock timing summary ==="
  if [[ -f "$TIMINGS_FILE" ]]; then
    cat "$TIMINGS_FILE"
  else
    echo "(no timings recorded — older log)"
  fi
  echo "wrote problems summary to $OUT"
  wc -l "$OUT"
  exit 0
fi

# `--bg`: start the run in the background and return immediately.
if [[ "${1:-}" == "--bg" ]]; then
  LOG="${2:-$LOG_DEFAULT}"
  OUT="${3:-$OUT_DEFAULT}"
  if [[ -f "$PID_FILE" ]] && kill -0 "$(cat "$PID_FILE")" 2>/dev/null; then
    echo "a background run is already in flight (pid $(cat "$PID_FILE"))" >&2
    echo "use --peek to inspect or --wait to block until it finishes" >&2
    exit 1
  fi
  # Remove stale bytecode caches so tests always compile fresh.
  find tests/ -name '*.loftc' -delete 2>/dev/null || true
  find /tmp -maxdepth 1 -name '*.loftc' -delete 2>/dev/null || true
  take_turn
  # Build what the run needs before forking; see rebuild_native_cdylibs
  # for the rationale.  Runs in the foreground so the caller sees build
  # errors immediately, not 90 s later inside the test log.
  rebuild_native_cdylibs
  announce_selection
  # Tee via a subshell so the script returns after backgrounding.
  # `|| true` after the runner so summarise still fires when tests
  # fail (cargo's non-zero exit would otherwise short-circuit `set -e`
  # in the subshell, leaving /tmp/loft_problems.txt unwritten).
  RUNNER="$(sweep_test_tmp; test_runner_cmd)"
  echo "test runner: $RUNNER"
  # The summary of an EARLIER run goes now: its name is this checkout's, not this run's, so a
  # caller waiting for "the summary file exists" read the last run's verdict as this one's.
  rm -f "$OUT"
  # The log is written in APPEND mode by every writer: the cap appends its line to it while the
  # runner writes, and a runner holding a truncating descriptor writes over that line at its own
  # offset — a capped run then reads as one killed from outside.
  : > "$LOG"
  (
    # The cap ends this subshell too (`--stop-run`), as it ends the foreground shell: the
    # runner is several steps (the main pass, then the victims), and a step started after the
    # cap fired would run with no cap at all.  Bash runs the trap once the killed step exits.
    trap 'summarise "$LOG" "$OUT"; rm -f "$PID_FILE"; exit 124' TERM
    run_start=$(date +%s)
    eval "$RUNNER" >> "$LOG" 2>&1 || true
    printf '  %-44s %6ds\n' "$RUNNER" "$(( $(date +%s) - run_start ))" >> "$TIMINGS_FILE"
    summarise "$LOG" "$OUT"
    prune_native_cache "$LOG" >> "$LOG" 2>&1
    rm -f "$PID_FILE"
  ) > /dev/null 2>&1 &
  run_pid=$!
  scripts/cargo_turn.py pass --to "$run_pid"
  # The hard cap: the run ends at HARD_CAP_SECS from this invocation's start (hard_cap.sh).
  scripts/hard_cap.sh "$run_pid" "$(( HARD_CAP_SECS - ($(date +%s) - INVOKED_AT) ))" "$LOG" \
    --stop-run > /dev/null 2>&1 &
  # ^ stdio detached: the subshell writes only to files, but an inherited
  #   stdout keeps a caller's pipe (`--bg | tail`) open until the whole
  #   suite ends — silently serialising the "background" run.
  echo "$run_pid" > "$PID_FILE"
  echo "background run started (pid $run_pid), log: $LOG, summary on finish: $OUT"
  echo "use --peek to inspect in flight, --wait to block until done"
  exit 0
fi

# Default: foreground run — stream output AND write summary.
LOG="${1:-$LOG_DEFAULT}"
OUT="${2:-$OUT_DEFAULT}"
: > "$LOG"
take_turn
# The cap ends the running step AND this shell (`--stop-run`): this shell runs more steps after
# the one it stops, and a step started after the cap fired would run with no cap at all.  The
# trap reports what finished and exits.
on_hard_cap() {
  summarise "$LOG" "$OUT" 2>/dev/null || true
  echo
  echo "=== Wall-clock timing summary ==="
  cat "$TIMINGS_FILE" 2>/dev/null || true
  exit 124
}
trap on_hard_cap TERM
scripts/hard_cap.sh "$$" "$(( HARD_CAP_SECS - ($(date +%s) - INVOKED_AT) ))" "$LOG" --stop-run &
find tests/ -name '*.loftc' -delete 2>/dev/null || true
find /tmp -maxdepth 1 -name '*.loftc' -delete 2>/dev/null || true
rebuild_native_cdylibs
announce_selection
RUNNER="$(sweep_test_tmp; test_runner_cmd)"
echo "test runner: $RUNNER"
fg_start=$(date +%s)
# `|| true` so test failures don't short-circuit `set -e` and skip
# the post-run summary block.  The cap was armed at the start of this invocation; when it fires,
# `on_hard_cap` reports what finished.
eval "$RUNNER" 2>&1 | tee -a "$LOG" || true
printf '  %-44s %6ds\n' "$RUNNER" "$(( $(date +%s) - fg_start ))" >> "$TIMINGS_FILE"
summarise "$LOG" "$OUT"
prune_native_cache "$LOG"
echo
echo "=== Wall-clock timing summary ==="
cat "$TIMINGS_FILE"
echo "wrote problems summary to $OUT"
wc -l "$OUT"
# The exit status says what the run found, so a caller that judges it — `ci-run.sh recheck`'s
# `changed` step — cannot report a pass over a failure: 1 when any failure block in the summary
# is non-empty or the hard cap ended the run before everything ran.  (The runner's own status is
# swallowed above so the summary is always written.)
if awk '/^=== (Test binaries that reported FAILED|SIGSEGV \/ signal crashes|cargo-level target failures|panic! \/ thread panics)/ { if (getline > 0 && $0 != "(none)") bad = 1 } END { exit (bad ? 0 : 1) }' "$OUT" || grep -aq "^HARD CAP: " "$LOG"; then
  exit 1
fi
