#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# switch_ab.sh — the falsifier of a rewrite BOTH backends run: every corpus program with the
# rewrite ON and with it OFF, and every output difference reported as a defect.
#
#   scripts/switch_ab.sh LOFT_NO_LAZY_BUFFER                 # the tests/scripts corpus
#   scripts/switch_ab.sh LOFT_NO_LAZY_BUFFER --consumer DIR   # + a consumer package's suite
#   JOBS=4 LOFT=target/release/loft scripts/switch_ab.sh LOFT_NO_CARVE_IN_PLACE
#   ONLY='1647-*' LOFT=<control>/loft LOFT_ARGS="--path $PWD/" scripts/switch_ab.sh …   # a subset
#
# Why it exists (formal/rewrites.md, (R-Switch)'s both-backend clause): a rewrite the
# parser, the scope pass or the runtime applies gives the interpreter and native the SAME
# answer, right or wrong, so their agreement proves nothing, and LOFT_STRICT_STORES /
# LOFT_POISON catch a leak or a double free, not a stale value.  The switch is the only
# second answer, and @C122 makes it a complete one: a rewrite is free exactly where its
# conditions hold, so wherever the program's output moves with the switch, the rewrite
# changed a meaning.  loft#1647 read a loop's first pass on both backends for six days;
# `LOFT_NO_LAZY_BUFFER=1` told the difference at once.
#
# A program whose output differs between two runs with the rewrite ON is nondeterministic
# (time, randomness) and is reported as NOISE, never as a defect — so a NOISE program is
# one the A/B does not check, and each is a finding to remove, not a state to keep.  A
# file name in the temporary directory is masked before the comparison (see `semantic`).
# Exit 1 when any defect is found, 0 otherwise.
#
# The comparison is of SEMANTICS (formal/rewrites.md (R-Escape)): how many copies a value
# takes and where the code that allocates it sits are the compiler's to change.  So two
# things are removed from both outputs before they are compared — an `advice[avoidable-copy]`
# block (it reports whether a copy could be moved, which is exactly what a rewrite decides)
# with the `note: N diagnostics above` count it feeds, and a store dump's `bc:N` (the
# bytecode offset of the allocating site, which moves with any change to the emitted code).
# Every other diagnostic is compared: a refusal, a warning, or a copy notice that says a
# view was materialised is a meaning.
#
# A consumer package runs once per mode in a FRESH COPY of its directory, beside links to
# its siblings so a `path = "../dep"` still resolves.  A suite writes files — dryopea's saves
# into tests/actual/, and its cold-start test asserts there is no save yet — so a second run
# in the same directory read the first run's file and failed under EVERY switch.  The copy
# also means the harness never writes into the consumer's own checkout.
#
# A program whose output MEASURES what a switch changes — a hash table's byte size under
# LOFT_NO_HALF_LOAD (a writer's sizing policy no reader assumes), a store's occupancy — moves
# with that switch without any meaning moving.  It says so in its header with
# `// @observes: LOFT_NO_<REWRITE>`, and the difference is reported as OBSERVED, not as a
# defect.  The annotation names ONE switch: under every other switch the same program is
# compared as usual.
#
# Some listed switches belong to a CURE, not a rewrite: their off form is the defect the cure
# removed, kept as the first bisect step for it (LOFT_NO_OWNER_WITNESS emits the pre-witness
# form).  No such switch can be A/B-clean, and its falsifier is the opposite question — do
# the programs written to catch that defect still catch it?  Such a program says so with
# `// @catches: LOFT_NO_<CURE>`: its output MUST move with that switch, and is reported as
# CAUGHT.  One that no longer moves is VACUOUS — the guard has stopped seeing the defect its
# switch restores — and counts as a defect.  A `@catches` program runs with LOFT_STRICT_STORES,
# LOFT_POISON and LOFT_LEAK_CHECK armed on both legs, so a restored early release shows as a
# fault wherever the allocator puts the next block, and a restored leak as a failed check.  A `@catches` program with `fn test…` and no `main` also
# runs its tests (`--tests`).  Every program without the header is compared as usual under the
# cure's switch too.  A plain run of a file with no `main` runs its `test_*` functions and
# reports each one that fails (`FAIL <name>`), so a program whose tests fail with a switch off
# moves its output: under a rewrite's switch that is a defect, under a cure's it is the defect
# the cure removed, and the program says so with `@catches`.  A `@catches` line that joins several cures with
# `+` (`LOFT_NO_A+LOFT_NO_B`: each cure removes the defect alone) claims none of them singly, so a
# run of one of them neither counts it CAUGHT nor VACUOUS; `catches_records.py` sets them all.
set -uo pipefail
if [ $# -lt 1 ] || [[ "$1" != LOFT_NO_* ]]; then
  echo "usage: $0 LOFT_NO_<REWRITE> [--consumer DIR]..." >&2
  exit 2
fi
SWITCH="$1"; shift
CONSUMERS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --consumer) CONSUMERS+=("$2"); shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOFT="${LOFT:-$ROOT/target/release/loft}"
[ -x "$LOFT" ] || { echo "no loft binary at $LOFT — cargo build --release --bin loft" >&2; exit 2; }
JOBS="${JOBS:-$(nproc 2>/dev/null || echo 4)}"
# The scratch parent is created first: a fresh CI runner has no `~/.cache`, `mktemp -d` then
# fails, `WORK` is empty, and every run wrote to `/on/<file>.out` — which the comparison below
# read as 1706 "noisy" programs, a failed harness reported as a finding on every leg.  A
# harness that cannot write its outputs has measured nothing, so it stops.
scratch="${XDG_CACHE_HOME:-$HOME/.cache}"
mkdir -p "$scratch" && WORK="$(mktemp -d "$scratch/loft-switch-ab.XXXXXX")" && [ -n "$WORK" ] \
  || { echo "cannot create a scratch directory under $scratch" >&2; exit 2; }
trap 'rm -rf "$WORK"' EXIT

# One program, one mode: output to $WORK/<mode>/<file>.out.  The `@ARGS:` annotation is the
# runner's own (test_runner.rs); both modes pass it alike, so the comparison is fair.
run_one() {
  local mode="$1" file="$2" base args
  base="$(basename "$file" .loft)"
  args="$(sed -n 's#^// @ARGS: *##p' "$file" | head -1)"
  # A program that catches a cure's defect runs with the store checks armed on every leg:
  # LOFT_STRICT_STORES for a whole store released early, LOFT_POISON for a block released
  # inside one, LOFT_LEAK_CHECK for a store never released.  A release of the wrong store is
  # then a fault the output shows, instead of a value that moves only when a later allocation
  # happens to reuse the freed memory, and a cure whose defect is a leak (LOFT_NO_OWNER_WITNESS
  # leaves a minted store behind) moves the output at all.  (All three arm on presence, so
  # every other program runs with them unset.)
  # `env` takes its `-u` options before any assignment, so the unsets come first.
  local unset=(-u LOFT_POISON -u LOFT_STRICT_STORES -u LOFT_LEAK_CHECK) set=() catches=0
  grep -qE "^// @catches:.*\b$SWITCH\b" "$file" && { unset=(); set=(LOFT_POISON=1 LOFT_STRICT_STORES=1 LOFT_LEAK_CHECK=1); catches=1; }
  if [ "$mode" = off ]; then set+=("$SWITCH=1"); else unset+=(-u "$SWITCH"); fi
  env "${unset[@]}" "${set[@]}" LOFT_TIMEOUT="$AB_TIMEOUT" "$LOFT" $LOFT_ARGS --interpret $args "$file" >"$WORK/$mode/$base.out" 2>&1
  echo "exit=$?" >>"$WORK/$mode/$base.out"
  # A run executes `main` alone, so a program without one shows only its diagnostics.  A
  # catching program's assertions are its catch: one with tests and no `main` runs them too,
  # as the runner does, after the plain run whose diagnostics it already compares.
  if [ "$catches" = 1 ] && ! grep -q '^fn main\b' "$file" && grep -q '^fn test' "$file"; then
    env "${unset[@]}" "${set[@]}" LOFT_TIMEOUT="$AB_TIMEOUT" "$LOFT" $LOFT_ARGS --interpret --tests "$file" >>"$WORK/$mode/$base.out" 2>&1
    echo "tests-exit=$?" >>"$WORK/$mode/$base.out"
  fi
}
export -f run_one

# The output with what (R-Escape) leaves to the compiler removed — see the header — and a
# panic's thread id, which changes from run to run: a crash on every run is a crash, not noise.
# A path in the temporary directory is spelled with its digits masked: a program that writes
# there names its file after the clock (`loft_2174_{now()}_{ticks()}.store`) so that two runs
# at once never share one, and a refusal the runtime logs for that file quotes it.  The rest
# of such a path, and every other line, is compared — a refusal is a meaning.
TMP_ROOT="${TMPDIR:-/tmp}"; TMP_ROOT="${TMP_ROOT%/}"
semantic() {
  awk -v tmp="$TMP_ROOT/" -v q="'" '/^advice\[avoidable-copy\]/ { skip = 1; next }
       skip && /^$/ { skip = 0; next }
       skip { next }
       /^note: [0-9]+ diagnostics? above suggests? / { next }
       { gsub(/ bc:[0-9]+/, " bc:_"); gsub(/thread .[^ ]*. \([0-9]+\)/, "thread _")
         out = ""
         while ((at = index($0, tmp)) > 0) {
           rest = substr($0, at + length(tmp))
           n = match(rest, "[ \t`\"" q "]") ? RSTART - 1 : length(rest)
           name = substr(rest, 1, n); gsub(/[0-9]+/, "#", name)
           out = out substr($0, 1, at - 1) "$TMP/" name
           $0 = substr(rest, n + 1)
         }
         print out $0 }' "$1"
}

# A fresh copy of consumer DIR for one mode; prints the copy's path.  Its siblings are
# linked, not copied, so relative dependencies resolve and nothing of theirs is written.
consumer_copy() {
  local dir="$1" mode="$2" parent name dest s
  dir="$(cd "$dir" && pwd)"; parent="$(dirname "$dir")"; name="$(basename "$dir")"
  dest="$WORK/consumer-$mode/$(printf '%s' "$dir" | cksum | cut -d' ' -f1)"
  mkdir -p "$dest" || return 1
  for s in "$parent"/* "$parent"/.[!.]*; do
    [ -e "$s" ] && [ "$(basename "$s")" != "$name" ] && ln -s "$s" "$dest/"
  done
  cp -a "$dir" "$dest/$name" || return 1
  printf '%s\n' "$dest/$name"
}
LOFT_ARGS="${LOFT_ARGS:-}"
# A program cut off by the watchdog stops at a point that depends on the load, so it is
# never compared: it is reported as TIMEOUT.  The corpus's slowest program runs ~80 s.
AB_TIMEOUT="${AB_TIMEOUT:-300}"
export SWITCH LOFT WORK LOFT_ARGS AB_TIMEOUT

mkdir -p "$WORK/on" "$WORK/on2" "$WORK/off" || { echo "cannot create $WORK/{on,on2,off}" >&2; exit 2; }
cd "$ROOT"
# The programs here and every program of the language suite beside the tree (@PLN193), or
# the one `ONLY` names.
if [ -n "${ONLY:-}" ]; then files=(tests/scripts/$ONLY.loft); else mapfile -t files < <(scripts/corpus_files.sh --no-docs); fi
for mode in on off; do
  printf '%s\n' "${files[@]}" | xargs -P "$JOBS" -I{} bash -c "run_one $mode {}"
done

defects=0; noise=0; timeouts=0; observed=0; caught=0
for f in "${files[@]}"; do
  base="$(basename "$f" .loft)"
  if grep -q '^\[timeout\] deadline reached' "$WORK/on/$base.out" "$WORK/off/$base.out"; then
    timeouts=$((timeouts + 1))
    echo "TIMEOUT $f (cut off after ${AB_TIMEOUT}s — not compared)"
    continue
  fi
  if ! cmp -s <(semantic "$WORK/on/$base.out") <(semantic "$WORK/off/$base.out"); then
    run_one on2 "$f"
    if ! cmp -s <(semantic "$WORK/on/$base.out") <(semantic "$WORK/on2/$base.out"); then
      noise=$((noise + 1))
      echo "NOISE   $f (differs between two runs with the rewrite on)"
    elif grep -qE "^// @catches: $SWITCH([^+A-Z0-9_]|$)" "$f"; then
      caught=$((caught + 1))
      echo "CAUGHT  $f (the defect $SWITCH restores, which this program declares it catches)"
    elif grep -qE "^// @observes:.*\b$SWITCH\b" "$f"; then
      observed=$((observed + 1))
      echo "OBSERVED $f (its output measures what $SWITCH changes, as its header declares)"
    else
      defects=$((defects + 1))
      echo "DEFECT  $f — output moves with $SWITCH:"
      diff <(semantic "$WORK/on/$base.out") <(semantic "$WORK/off/$base.out") | head -12 | sed 's/^/    /'
    fi
  elif grep -qE "^// @catches: $SWITCH([^+A-Z0-9_]|$)" "$f"; then
    defects=$((defects + 1))
    echo "VACUOUS $f — declares it catches what $SWITCH restores, and its output does not move"
  fi
done

# A consumer package: its suite on the interpreter, the per-test PASS/FAIL lines compared.
for dir in "${CONSUMERS[@]}"; do
  [ -f "$dir/loft.toml" ] || { echo "SKIP    $dir (no loft.toml)"; continue; }
  on_dir="$(consumer_copy "$dir" on)" && off_dir="$(consumer_copy "$dir" off)" \
    || { echo "cannot copy $dir into $WORK" >&2; exit 2; }
  on="$(cd "$on_dir" && env -u "$SWITCH" LOFT_TIMEOUT=600 "$LOFT" test --interpret 2>&1 | grep -E 'FAIL|test result' | sort)"
  off="$(cd "$off_dir" && env "$SWITCH=1" LOFT_TIMEOUT=600 "$LOFT" test --interpret 2>&1 | grep -E 'FAIL|test result' | sort)"
  if [ "$on" != "$off" ]; then
    defects=$((defects + 1))
    echo "DEFECT  consumer $dir — its suite moves with $SWITCH:"
    diff <(echo "$on") <(echo "$off") | head -12 | sed 's/^/    /'
  fi
done

echo "$SWITCH: ${#files[@]} programs, $defects defect(s), $observed observed, $caught caught, $noise noisy, $timeouts timed out"
[ "$defects" -eq 0 ]
