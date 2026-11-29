#!/bin/bash
# disk_headroom.sh — make room for a gate BEFORE it runs, so a full disk never fakes a red.
#
#   scripts/disk_headroom.sh [--min-gb N] [--floor-gb M] [--scratch DIR]
#
# A gate that starts on a nearly full disk fails as CODE: truncated object files,
# `ld: cannot find lib<dep>-<hash>.rlib`, `FAIL unknown-mode` after `low space` lines.
# Measured 2026-09-28: 71 of 5312 tests red on a 96 GB disk with 2 MB free — one run's
# fixtures (23 GB) and cargo's incremental cache (9 GB) had filled it, and every native
# compile in the run linked against files being truncated under it.  This reclaims, in the
# order of what it costs to lose, until --min-gb (20) is free, re-measuring after each step:
#
#   1. loft's own dead or aged scratch      scripts/sweep_scratch.sh — the standing rules
#                                           (RUN_BOUNDS.md § Scratch hygiene), nothing newer
#   2. cargo's incremental caches           target/*/incremental — costs a rebuild's time
#   2b. superseded cargo artefacts           `scripts/sweep_target.py` down to the newest
#                                           KEEP_GB (75, LOFT_TARGET_KEEP_GB) by last use:
#                                           a feature or flag change leaves a whole set of
#                                           test binaries under old hashes, as recent as
#                                           their replacements — costs a rebuild only if
#                                           that old configuration is built again
#   3. THIS checkout's gate scratch, whole   only when no gate of this checkout is ALIVE (the
#                                           gate's pid file and `.ci-running`, liveness-tested,
#                                           never the file's mere existence): a finished run's
#                                           fixtures are garbage and the run about to start
#                                           writes fresh ones — what is lost is the native
#                                           test cache, so this step waits its turn
#   4. aged cargo & ~/.loft artefacts        `scripts/sweep_target.py` (1-day age + ~/.loft)
#
# Bounded in TIME as well as room: the steps share LOFT_HEADROOM_SECS (300), and a step that
# would start past it is skipped and named — the gate's own budget is 20 minutes, and an
# unbounded sweep (15 minutes measured, 2026-10-31) spent it all before the first test.  Step 1
# stops as soon as --min-gb is free, between batches, so a short disk is not swept to the end
# first; step 2 runs whatever the clock says, as the cheapest room there is to take.
#
# The TEMP filesystem is checked first, on its own bar, when it is not the checkout's: on a box
# whose `/tmp` is a RAM tmpfs (a few GB) the tests' and sweeps' scratch fills it long before the
# checkout's disk notices, and the desktop warns at 5 %.  Under LOFT_TMP_MIN_GB (2) free there,
# loft's own scratch on it is swept (the standing rules, nothing newer) and the line names what
# is left; under LOFT_TMP_FLOOR_GB (0.5, in MB as LOFT_TMP_FLOOR_MB=512) it exits 1 as below.
#
# Prints one line when it acted or is still short, nothing when nothing needed doing; exits 1
# only below --floor-gb (2), so the gate stops HERE instead of running to a fiction.  Never
# another program's files, never a sibling checkout's scratch (the tag names this one).
set -u
min_gb=20; floor_gb=2; scratch=""
while [ $# -gt 0 ]; do
  case "$1" in
    --min-gb) min_gb="$2"; shift;;
    --floor-gb) floor_gb="$2"; shift;;
    --scratch) scratch="$2"; shift;;
    *) echo "usage: $0 [--min-gb N] [--floor-gb M] [--scratch DIR]" >&2; exit 2;;
  esac
  shift
done
REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$REPO_ROOT" || exit 2
# The same tag find_problems.sh names its scratch, log and pid file by.
REPO_HASH=$(printf '%s' "$REPO_ROOT" | cksum | cut -d' ' -f1)
REPO_SLUG=$(printf '%s' "$(basename "$REPO_ROOT")" | tr -c 'A-Za-z0-9._-' '_')
REPO_TAG="$REPO_SLUG.$REPO_HASH"
[ -n "$scratch" ] || scratch="/var/tmp/loft-test-scratch-$REPO_TAG"
PID_FILE="/tmp/loft_test.$REPO_TAG.pid"

# `-Pk` is POSIX (GNU and BSD df both take it); `-B1G` is GNU-only and answered nothing on
# macOS, so every comparison below failed and the guard could neither sweep nor stop a gate.
free_gb() { df -Pk "$REPO_ROOT" | awk 'NR == 2 { print int($4 / 1048576) }'; }
alive() { local p; p=$(cat "$1" 2>/dev/null); [ -n "$p" ] && kill -0 "$p" 2>/dev/null; }

# The temp filesystem, when it is a different one (a RAM tmpfs `/tmp`).
tmp_dir=${TMPDIR:-/tmp}
mount_of() { df -Pk "$1" 2>/dev/null | awk 'NR == 2 { print $6 }'; }
free_mb_of() { df -Pk "$1" 2>/dev/null | awk 'NR == 2 { print int($4 / 1024) }'; }
if [ -d "$tmp_dir" ] && [ "$(mount_of "$tmp_dir")" != "$(mount_of "$REPO_ROOT")" ]; then
  tmp_min_mb=$(( ${LOFT_TMP_MIN_GB:-2} * 1024 )); tmp_floor_mb=${LOFT_TMP_FLOOR_MB:-512}
  tmp_start=$(free_mb_of "$tmp_dir")
  if [ "$tmp_start" -lt "$tmp_min_mb" ]; then
    scripts/sweep_scratch.sh --sessions --enough-gb "${LOFT_TMP_MIN_GB:-2}" --on "$tmp_dir" \
      "$tmp_dir" >/dev/null 2>&1
    tmp_end=$(free_mb_of "$tmp_dir")
    tmp_line="temp ($tmp_dir): ${tmp_end} MB free (was ${tmp_start} MB; loft scratch swept)"
    if [ "$tmp_end" -lt "$tmp_floor_mb" ]; then
      echo "$tmp_line — below ${tmp_floor_mb} MB, a run writing scratch there would fail; what is left:" >&2
      du -sh "$tmp_dir"/* "$tmp_dir"/claude-*/* 2>/dev/null | sort -rh | head -5 | sed 's/^/  /' >&2
      exit 1
    fi
    [ "$tmp_end" -lt "$tmp_min_mb" ] && tmp_line="$tmp_line — still under ${LOFT_TMP_MIN_GB:-2} GB"
    echo "$tmp_line"
  fi
fi

start=$(free_gb)
[ "$start" -ge "$min_gb" ] && exit 0
deadline=$(( $(date +%s) + ${LOFT_HEADROOM_SECS:-300} ))
late() { [ "$(date +%s)" -ge "$deadline" ]; }
steps=()
# 1. the standing rules: dead pids, aged entries, the session prune — until there is room.
scripts/sweep_scratch.sh --sessions --enough-gb "$min_gb" --on "$REPO_ROOT" --deadline "$deadline" \
  "$scratch" "${TMPDIR:-$HOME/.cache/tmp}" /tmp >/dev/null 2>&1
steps+=("scratch swept")
if [ "$(free_gb)" -lt "$min_gb" ]; then
  # 2. incremental caches: a rebuild's time, nothing else.
  for d in target/*/incremental; do [ -d "$d" ] && rm -rf "$d"; done
  steps+=("incremental caches dropped")
fi
if [ "$(free_gb)" -lt "$min_gb" ] && late; then
  steps+=("out of time after ${LOFT_HEADROOM_SECS:-300} s")
elif [ "$(free_gb)" -lt "$min_gb" ] && [ -f scripts/sweep_target.py ]; then
  # 2b. superseded artefacts: drop replaced hashes and cap target/ at KEEP_GB.
  python3 scripts/sweep_target.py --days 3 --idle-hours 12 --max-gb "${LOFT_TARGET_KEEP_GB:-75}" "$REPO_ROOT" >/dev/null 2>&1 || true
  steps+=("superseded cargo artefacts swept")
fi
if [ "$(free_gb)" -lt "$min_gb" ] && [ -d "$scratch" ] && ! late; then
  # 3. this checkout's gate scratch, whole — only with no gate of this checkout alive.
  if alive "$PID_FILE" || alive .ci-running; then
    steps+=("gate scratch kept: a gate of this checkout is running")
  else
    find "$scratch" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null
    steps+=("gate scratch emptied")
  fi
fi
if [ "$(free_gb)" -lt "$min_gb" ] && ! late && [ -f scripts/sweep_target.py ]; then
  # 4. tighter 1-day sweep + ~/.loft native-auto/build-cache entries.
  python3 scripts/sweep_target.py --days 1 --idle-hours 1 --max-gb 40 --loft-home "$HOME/.loft" --loft-home-days 2 "$REPO_ROOT" >/dev/null 2>&1 || true
  steps+=("cargo and loft caches swept")
fi
end=$(free_gb)
line="disk: ${end} GB free (was ${start} GB; $(IFS=,; echo "${steps[*]}"))"
if [ "$end" -lt "$floor_gb" ]; then
  echo "$line — below ${floor_gb} GB, the gate would fake failures; free room by hand:" >&2
  echo "  make sweep-target (stale cargo artefacts), \`loft cache prune\` (the native build cache)," >&2
  echo "  and \`du -sh target /var/tmp/loft-test-scratch-* ~/.loft\` for what is left" >&2
  exit 1
fi
[ "$end" -lt "$min_gb" ] && line="$line — still under ${min_gb} GB"
echo "$line"
exit 0
