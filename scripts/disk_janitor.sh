#!/bin/bash
# disk_janitor.sh — single box-wide authority that reclaims regenerable build and test scratch.
#
#   scripts/disk_janitor.sh              # act if due (every 15 min, or now when disk/tmp is low)
#   scripts/disk_janitor.sh --background # the same, detached: returns at once
#   scripts/disk_janitor.sh --force      # act synchronously now
#   scripts/disk_janitor.sh --dry-run    # say what would be swept, remove nothing
#   scripts/disk_janitor.sh --hook       # Claude Code PreToolUse & Antigravity (agy) PreInvocation/PostToolUse hook
#
# Driven by three triggers (`make janitor-install`):
#   1. Antigravity (`~/.gemini/config/hooks.json`):
#      - `PostToolUse` (`run_command`): starts a detached sweep beside build/test commands when due
#      - `PreInvocation`: circuit-breaker before a model turn — if `/` is under FLOOR_GB (25 GB) or
#        `/tmp` is under TMP_FLOOR_MB (1024 MB), runs a synchronous sweep first and, if still below
#        floor, terminates the turn cleanly with an error message so `agy`'s SQLite/task logs never
#        hit ENOSPC.
#   2. Claude Code (`~/.claude/settings.json`): `PreToolUse` (`Bash`) detached sweep beside builds.
#   3. `systemd --user` `disk-sweep.timer` (every 15 min on Linux): catches detached background runs.
#
# Per checkout (every git worktree of ~/workspace/loft, and every ~/workspace/loft* checkout):
#   1. `scripts/sweep_target.py` (under Python non-blocking `flock` on `target/*/.cargo-lock`):
#      - drops superseded `test-*` / `bench-*` hashes (keeping newest 1 linked hash, separating
#        `.rmeta`-only clippy units, and protecting hardlinked top-level binaries)
#      - drops units unused for 3 days (1 day under LOW_GB) and `incremental/*` older than 1 day
#      - on idle checkouts (untouched > 24h, or > 2h under LOW_GB), drops `test-*` / `bench-*`
#        binaries while keeping `loft`, `libloft`, and all dependency crates warm (~80 GB -> ~1.5 GB)
#      - enforces a per-checkout ceiling (`TARGET_KEEP_GB`, default 95 GB; 60 GB under LOW_GB)
#      The `target/` of the worktrees in the agent sessions' scratch (`SCRATCH_ROOTS`, one and two
#      levels deep) is swept by the same rules.  Where a program runs, only what nothing built for
#      BUSY_HOURS goes: cargo's lock guards a build, but not the tests it built while they run.
#   2. `.loft/cache` entries under `tests/` older than 2 days
#   3. ignored working-tree scratch older than 3 days (1 under LOW_GB) via `scripts/sweep_ignored.sh`
# Box-wide:
#   4. `loft cache prune` + aged `~/.loft/{registry/*/native-auto,build-cache}` entries (> 7d, or > 2d)
#   5. orphaned `/var/tmp/loft-test-scratch-*`, `sweep_scratch.sh` (`~/.cache/loft-scratch`, `$TMPDIR`,
#      `/tmp`), headless Chromium `scoped_dir*`, aged `~/.claude/jobs/*/tmp`, aged `agy` `cli-*.log`,
#      and `~/.debug` older than 14 days.
# Under PRESSURE_GB (100 GB free) the disk is cleared until GOAL_GB (300 GB) are free: build output
# of EVERY checkout and session goes, the longest unused first (`sweep_target.py --free-to-gb`), as
# only what a build makes again is on that list — never a source, a file git does not have or the
# finished `loft`.  The limit there is MIN_AGE_HOURS (1), and BUSY_HOURS (24) where a program runs;
# when they leave too little, the log names the largest directories and whose they are.
set -u

WORKSPACE=${LOFT_JANITOR_WORKSPACE:-$HOME/workspace}
STATE="$HOME/.cache/loft-janitor"
EVERY_MIN=${LOFT_JANITOR_EVERY_MIN:-15}

total_gb() { df -Pk "$HOME" 2>/dev/null | awk 'NR == 2 { print int($2 / 1048576) }'; }
free_gb() { df -Pk "$HOME" 2>/dev/null | awk 'NR == 2 { print int($4 / 1048576) }'; }
free_mb_of() { df -Pk "$1" 2>/dev/null | awk 'NR == 2 { print int($4 / 1024) }'; }
mount_of() { df -Pk "$1" 2>/dev/null | awk 'NR == 2 { print $6 }'; }

tot=$(total_gb)
default_low=200
[ "${tot:-0}" -gt 0 ] && [ $((tot / 4)) -lt "$default_low" ] && default_low=$((tot / 4))
[ "$default_low" -lt 20 ] && default_low=20
default_floor=25
[ "${tot:-0}" -gt 0 ] && [ $((tot / 10)) -lt "$default_floor" ] && default_floor=$((tot / 10))
[ "$default_floor" -lt 5 ] && default_floor=5

LOW_GB=${LOFT_JANITOR_LOW_GB:-$default_low}
FLOOR_GB=${LOFT_JANITOR_FLOOR_GB:-$default_floor}
CRIT_GB=${LOFT_JANITOR_CRIT_GB:-$FLOOR_GB}
TMP_FLOOR_MB=${LOFT_JANITOR_TMP_FLOOR_MB:-1024}
TARGET_KEEP_GB=${LOFT_JANITOR_TARGET_KEEP_GB:-95}
# Room on a full disk: under PRESSURE_GB free, clear until GOAL_GB (a small disk: an eighth, a quarter).
default_pressure=100; default_goal=300
if [ "${tot:-0}" -gt 0 ]; then
  [ $((tot / 8)) -lt "$default_pressure" ] && default_pressure=$((tot / 8))
  [ $((tot / 4)) -lt "$default_goal" ] && default_goal=$((tot / 4))
fi
PRESSURE_GB=${LOFT_JANITOR_PRESSURE_GB:-$default_pressure}
GOAL_GB=${LOFT_JANITOR_GOAL_GB:-$default_goal}
MIN_AGE_HOURS=${LOFT_JANITOR_MIN_AGE_HOURS:-1}
BUSY_HOURS=${LOFT_JANITOR_BUSY_HOURS:-24}
# The agent sessions' scratch directories, a glob.
SCRATCH_ROOTS=${LOFT_JANITOR_SCRATCH_ROOTS:-$HOME/.cache/tmp/claude-$(id -u)/s/*/scratchpad}

mode=run; force=0; dry=0; background=0
for a in "$@"; do
  case "$a" in
    --hook) mode=hook;;
    --background) background=1;;
    --force) force=1;;
    --dry-run) dry=1; force=1;;
    *) echo "usage: $0 [--background] [--hook] [--force] [--dry-run]" >&2; exit 2;;
  esac
done

top_consumers() {
  du -xsh "$WORKSPACE"/* "$HOME"/.cache/* "$HOME"/.loft/* 2>/dev/null | sort -hr | head -4 | awk '{printf "%s %s; ", $1, $2}'
}

tmp_below_floor() {
  local d
  for d in /tmp "${TMPDIR:-}"; do
    [ -n "$d" ] && [ -d "$d" ] || continue
    if [ "$(free_mb_of "$d")" -lt "$TMP_FLOOR_MB" ]; then
      return 0
    fi
  done
  return 1
}

if [ "$mode" = hook ]; then
  payload=$(cat 2>/dev/null || true)
  event=$(printf '%s' "$payload" | jq -r '.hookEventName // empty' 2>/dev/null || true)
  if [ "$event" = "PreInvocation" ]; then
    # Antigravity (agy) turn-start circuit breaker: never touch tool permissions; only act if
    # free space is dangerously close to ENOSPC, or start a detached sweep when due.
    if [ "$(free_gb)" -lt "$FLOOR_GB" ] || tmp_below_floor; then
      LOFT_JANITOR_DETACHED=1 "$0" --force >/dev/null 2>&1 || true
      if [ "$(free_gb)" -lt "$FLOOR_GB" ] || tmp_below_floor; then
        msg="Disk headroom critically low ($(free_gb) GB free on /, $(free_mb_of /tmp) MB free on /tmp; floor is ${FLOOR_GB} GB / ${TMP_FLOOR_MB} MB) even after emergency sweep. Stopping turn so session logs and SQLite state do not hit ENOSPC. Largest dirs: $(top_consumers)"
        jq -nc --arg m "$msg" '{"injectSteps":[{"errorMessage":{"userMessage":$m}}],"terminationBehavior":"terminate"}'
        exit 0
      fi
    elif [ "$(free_gb)" -lt "$LOW_GB" ] || [ -z "$(find "$STATE/stamp" -mmin "-$EVERY_MIN" 2>/dev/null)" ]; then
      LOFT_JANITOR_DETACHED=1 setsid "$0" </dev/null >/dev/null 2>&1 &
    fi
    echo '{}'
    exit 0
  fi

  cmd=$(printf '%s' "$payload" | jq -r '.toolCall.args.CommandLine // .tool_input.command // empty' 2>/dev/null || true)
  if printf '%s' "$cmd" | grep -Eq '(^|[;&|(]|\s)(cargo|make|nextest|find_problems\.sh|ci-run\.sh|stats\.py|falsify\.sh|loft)(\s|$)' \
     || [ "$(free_gb)" -lt "$LOW_GB" ]; then
    LOFT_JANITOR_DETACHED=1 setsid "$0" </dev/null >/dev/null 2>&1 &
  fi
  # Antigravity PostToolUse expects `{}` on stdout; Claude Code PreToolUse expects empty stdout.
  [ -n "$event" ] && echo '{}'
  exit 0
fi

if [ "$background" = 1 ] && [ -z "${LOFT_JANITOR_DETACHED:-}" ]; then
  args=(); [ "$force" = 1 ] && args+=(--force)
  LOFT_JANITOR_DETACHED=1 setsid "$0" ${args[@]+"${args[@]}"} </dev/null >/dev/null 2>&1 &
  exit 0
fi

mkdir -p "$STATE"
free=$(free_gb)
stamp="$STATE/stamp"
due=$force
[ "$free" -lt "$LOW_GB" ] && due=1
tmp_below_floor && due=1
[ -n "$(find "$stamp" -mmin "-$EVERY_MIN" 2>/dev/null)" ] || due=1
[ "$due" = 1 ] || exit 0

exec 9>"$STATE/lock"
flock -n 9 || exit 0
[ "$dry" = 1 ] || touch "$stamp"

checkouts() {
  {
    git -C "$WORKSPACE/loft" worktree list --porcelain 2>/dev/null | sed -n 's/^worktree //p'
    for d in "$WORKSPACE"/loft*/ "$HOME/.cache/loft-main/"; do
      [ -d "$d/.git" ] || [ -f "$d/.git" ] && echo "${d%/}"
    done
  } | awk '!seen[$0]++' | while read -r d; do [ -f "$d/Cargo.toml" ] && echo "$d"; done
}

# Shells, TUI agents (`claude`, `agy`, `antigravity*`, `language_server*`), editors, and language
# servers sit inside a checkout at rest without building anything; treat them as idle so their
# checkout can still be swept.
idle_command() {
  case "$1" in
    bash|sh|zsh|dash|fish|claude|agy|antigravity*|language_server*|node|git|less|vim|nvim|code|tmux|sleep|flock|disk_janitor.sh|loft-disk-janit*) return 0;;
    rust-analyzer*|find|readlink|cat|grep|sed|awk|cut|sort|uniq|head|tail|tr|wc|du|df|jq|ps|xargs|tee|lsof) return 0;;
  esac
  return 1
}

working=()
if [ ! -d /proc ]; then
  pids=
  while read -r pid comm; do
    idle_command "${comm##*/}" || pids="${pids:+$pids,}$pid"
  done < <(ps -axo pid=,ucomm= 2>/dev/null)
  if [ -n "$pids" ]; then
    while read -r line; do
      case "$line" in n/*) working+=("${line#n}/");; esac
    done < <(lsof -a -d cwd -Fn -p "$pids" 2>/dev/null)
  fi
else
  for p in /proc/[0-9]*; do
    [ -r "$p/comm" ] || continue
    read -r comm < "$p/comm" 2>/dev/null || continue
    idle_command "$comm" && continue
    cwd=$(readlink "$p/cwd" 2>/dev/null) && working+=("$cwd/")
  done
fi

busy() {
  local cwd
  for cwd in ${working[@]+"${working[@]}"}; do
    case "$cwd" in "$1"/*) return 0;; esac
  done
  return 1
}
run() { if [ "$dry" = 1 ]; then echo "would: $*"; else "$@"; fi; }

sweep_days=3
idle_hours=24
loft_home_days=7
max_gb=$TARGET_KEEP_GB
if [ "$free" -lt "$LOW_GB" ]; then
  sweep_days=1
  idle_hours=2
  loft_home_days=2
  [ "$max_gb" -gt 60 ] && max_gb=60
fi

self_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# Locate helper scripts (installed copy in ~/.local/bin, this checkout's scripts/, or ~/workspace/loft/scripts/)
target_sweeper=""
for cand in "$self_dir/sweep_target.py" "$HOME/.local/bin/loft-sweep-target" "$WORKSPACE/loft3/scripts/sweep_target.py" "$WORKSPACE/loft/scripts/sweep_target.py"; do
  if [ -f "$cand" ]; then target_sweeper="$cand"; break; fi
done

tools="$self_dir"
[ -x "$tools/sweep_ignored.sh" ] || tools="$WORKSPACE/loft/scripts"
[ -x "$tools/sweep_ignored.sh" ] || tools="$WORKSPACE/loft3/scripts"

sweep_ignored() { # <checkout> [--keep <file>]
  [ -x "$tools/sweep_ignored.sh" ] || return 0
  local co=$1; shift
  if [ "$dry" = 1 ]; then
    "$tools/sweep_ignored.sh" --dry-run --days "$sweep_days" "$@" "$co"
  else
    "$tools/sweep_ignored.sh" --days "$sweep_days" --log "$STATE/removed.log" "$@" "$co" >/dev/null 2>&1
  fi
}

scratch_roots=()
for d in $SCRATCH_ROOTS; do [ -d "$d" ] && scratch_roots+=("$d"); done
scratch_targets() { # the checkouts of a session's scratch that have a build directory
  local r c
  for r in ${scratch_roots[@]+"${scratch_roots[@]}"}; do
    for c in "$r"/*/ "$r"/*/*/; do
      c=${c%/}
      [ -d "$c/target" ] && [ ! -L "$c/target" ] && [ -f "$c/Cargo.toml" ] && echo "$c"
    done
  done
}

kept=()
sweep_target_of() { # <checkout>
  local t_args=(--days "$sweep_days" --idle-hours "$idle_hours" --max-gb "$max_gb" --min-age-hours "$MIN_AGE_HOURS")
  busy "$1" && t_args=(--days "$sweep_days" --idle-hours 0 --max-gb "$max_gb" --min-age-hours "$BUSY_HOURS")
  if [ "$dry" = 1 ]; then
    python3 "$target_sweeper" "${t_args[@]}" --dry-run "$1" || kept+=("$(basename "$1")")
  else
    python3 "$target_sweeper" "${t_args[@]}" "$1" >> "$STATE/removed.log" 2>/dev/null || kept+=("$(basename "$1")")
  fi
}
loft_checkouts=$(checkouts)
while read -r co; do
  [ -n "$co" ] || continue
  working_here=0; busy "$co" && working_here=1
  if [ -d "$co/target" ] && [ -n "$target_sweeper" ]; then
    sweep_target_of "$co"
  fi
  [ -d "$co/tests" ] && run find "$co/tests" -xdev -path '*/.loft/cache/*' -mindepth 1 -mtime +2 -delete 2>/dev/null
  if [ "$working_here" = 0 ]; then
    if [ -f "$co/scripts/janitor_keep.txt" ] || [ -f "$co/.janitor-keep" ]; then
      sweep_ignored "$co"
    elif [ -f "$tools/janitor_keep.txt" ]; then
      sweep_ignored "$co" --keep "$tools/janitor_keep.txt"
    fi
    [ "$dry" = 0 ] && git -C "$co" worktree prune 2>/dev/null || true
  fi
done <<< "$loft_checkouts"

while read -r co; do
  [ -n "$co" ] && [ -n "$target_sweeper" ] || continue
  printf '%s\n' "$loft_checkouts" | grep -qxF -- "$co" || sweep_target_of "$co"
done <<< "$(scratch_targets)"

# Other workspace projects that opt in via `.janitor-keep`.
for d in "$WORKSPACE"/*/; do
  d=${d%/}
  [ -f "$d/.janitor-keep" ] || continue
  printf '%s\n' "$loft_checkouts" | grep -qxF -- "$d" && continue
  busy "$d" || sweep_ignored "$d"
done

# ~/.loft caches: dead compiler generations via `loft cache prune` + aged native-auto/build-cache entries.
if command -v loft >/dev/null 2>&1; then
  if [ "$dry" = 1 ]; then
    loft cache status 2>/dev/null | grep -E 'reclaimable' | tail -1 || true
  else
    loft cache prune >/dev/null 2>&1 || true
  fi
fi
if [ -n "$target_sweeper" ] && [ -d "$HOME/.loft" ]; then
  if [ "$dry" = 1 ]; then
    python3 "$target_sweeper" --dry-run --loft-home "$HOME/.loft" --loft-home-days "$loft_home_days"
  else
    python3 "$target_sweeper" --loft-home "$HOME/.loft" --loft-home-days "$loft_home_days" >> "$STATE/removed.log" 2>/dev/null || true
  fi
fi

# Orphaned gate scratch directories in /var/tmp.
pid_dir=/tmp
for gs in /var/tmp/loft-test-scratch-*; do
  [ -d "$gs" ] || continue
  tag=${gs#/var/tmp/loft-test-scratch-}
  pid=$(cat "${pid_dir}/loft_test.$tag.pid" 2>/dev/null)
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && continue
  [ -n "$(find "$gs" -mindepth 1 -mtime "-$sweep_days" -print -quit 2>/dev/null)" ] && continue
  run find "$gs" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null
done

# Box-wide temp scratch.
sweeper="$tools/sweep_scratch.sh"
own_scratch="$HOME/.cache/tmp/loft-$(id -u)" # where loft itself writes (`platform::scratch_dir`)
if [ -x "$sweeper" ]; then
  if [ "$dry" = 1 ]; then
    echo "would: $sweeper --sessions $HOME/.cache/loft-scratch ${TMPDIR:-$HOME/.cache/tmp} $HOME/.cache/tmp $own_scratch /tmp"
  else
    "$sweeper" --sessions "$HOME/.cache/loft-scratch" "${TMPDIR:-$HOME/.cache/tmp}" "$HOME/.cache/tmp" "$own_scratch" /tmp >/dev/null 2>&1
  fi
fi
# Top-level $TMPDIR/.loft/cache aged entries.
for td in "${TMPDIR:-}" "$HOME/.cache/tmp" /tmp; do
  [ -n "$td" ] && [ -d "$td/.loft/cache" ] || continue
  run find "$td/.loft/cache" -mindepth 1 -maxdepth 1 -mtime "+$sweep_days" -exec rm -rf {} + 2>/dev/null
done

# Headless Chromium profiles left behind when no headless Chromium is running.
chrom_dir="$HOME/snap/chromium/common/chromium-headless"
if [ -d "$chrom_dir" ] && ! ps -eo args 2>/dev/null | grep -q '[/]chrome.*--headless'; then
  run find "$chrom_dir" -mindepth 1 -maxdepth 1 -name 'scoped_dir*' -mtime +1 -exec rm -rf {} + 2>/dev/null
fi

# Finished background-job scratch (~/.claude/jobs/*/tmp) and aged agy CLI logs (never active cli.log).
if [ -d "$HOME/.claude/jobs" ]; then
  for jd in "$HOME"/.claude/jobs/*/tmp; do
    [ -d "$jd" ] || continue
    [ -n "$(find "$jd" -type f -mtime "-$loft_home_days" -print -quit 2>/dev/null)" ] && continue
    run rm -rf -- "$jd" 2>/dev/null
  done
fi
agy_log_dir="$HOME/.gemini/antigravity-cli/log"
if [ -d "$agy_log_dir" ]; then
  active_log=$(readlink -f "$HOME/.gemini/antigravity-cli/cli.log" 2>/dev/null || true)
  while IFS= read -r -d '' lf; do
    [ -n "$active_log" ] && [ "$(readlink -f "$lf" 2>/dev/null)" = "$active_log" ] && continue
    run rm -f -- "$lf" 2>/dev/null
  done < <(find "$agy_log_dir" -maxdepth 1 -type f -name 'cli-*.log' -mtime +7 -print0 2>/dev/null)
fi

command -v loft-tmp-cleanup >/dev/null 2>&1 && run loft-tmp-cleanup -q >/dev/null 2>&1
[ -d "$HOME/.debug" ] && run find "$HOME/.debug" -type f -mtime +14 -delete 2>/dev/null

# Room on a full disk, after everything that is stale by itself.
short=""
if [ "$free" -lt "$PRESSURE_GB" ] && [ "$(free_gb)" -lt "$GOAL_GB" ] && [ -n "$target_sweeper" ]; then
  room=(--free-to-gb "$GOAL_GB" --on "$HOME" --min-age-hours "$MIN_AGE_HOURS" --busy-hours "$BUSY_HOURS")
  for d in ${scratch_roots[@]+"${scratch_roots[@]}"}; do room+=(--scratch "$d"); done
  while read -r co; do [ -n "$co" ] && room+=("$co"); done <<< "$loft_checkouts"
  if [ "$dry" = 1 ]; then
    python3 "$target_sweeper" --dry-run "${room[@]}"
  else
    python3 "$target_sweeper" "${room[@]}" >> "$STATE/removed.log" 2>/dev/null
    if [ "$(free_gb)" -lt "$GOAL_GB" ]; then
      # Measuring every directory takes minutes, so the names are read at most once an hour.
      if [ -z "$(find "$STATE/largest" -mmin -60 2>/dev/null)" ]; then
        places=()
        for r in ${scratch_roots[@]+"${scratch_roots[@]}"}; do
          for d in "$r"/*/; do [ -d "$d" ] && [ ! -L "${d%/}" ] && places+=("${d%/}"); done
        done
        for d in "$WORKSPACE"/*/ "$HOME"/.cache/*/ "$HOME"/.loft/*/; do
          d=${d%/}; [ "$d" = "$HOME/.cache/tmp" ] || [ ! -d "$d" ] || places+=("$d")
        done
        python3 "$target_sweeper" --largest 8 ${places[@]+"${places[@]}"} > "$STATE/largest" 2>/dev/null
      fi
      short="of the ${GOAL_GB} GB wanted; the rest is in use or cannot be built again.  Largest:
$(cat "$STATE/largest" 2>/dev/null)"
    fi
  fi
fi

if [ "$dry" = 1 ]; then
  [ ${#kept[@]} -gt 0 ] && echo "kept the targets of: ${kept[*]} (a build is running there)"
  exit 0
fi
after=$(free_gb)
line="disk janitor: ${after} GB free (was ${free} GB)"
[ ${#kept[@]} -gt 0 ] && line="$line; kept the targets of ${kept[*]} (a build is running there)"
[ -n "$short" ] && line="$line $short"
{ [ "$after" -gt "$free" ] || [ -n "$short" ]; } && echo "$(date '+%F %T') $line" >> "$STATE/log"
if [ -n "$short" ] && [ "$after" -lt "$PRESSURE_GB" ] && command -v notify-send >/dev/null 2>&1; then
  notify-send -u critical "Disk still under ${PRESSURE_GB} GB free" "$line" 2>/dev/null
fi
if [ "$after" -lt "$CRIT_GB" ]; then
  msg="$line — still under ${CRIT_GB} GB. Largest: $(top_consumers)"
  echo "$(date '+%F %T') $msg" >> "$STATE/log"
  command -v notify-send >/dev/null 2>&1 && notify-send -u critical "Disk nearly full" "$msg" 2>/dev/null
  [ -t 2 ] && echo "$msg" >&2
elif [ "$after" -gt "$free" ] && [ -t 1 ]; then
  echo "$line"
fi
exit 0
