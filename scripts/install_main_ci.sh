#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# Install `origin/main`'s loft from the runtime its daily build shipped
# (`.github/workflows/daily-build.yml`, `scripts/runtime_bundle.sh`) instead of compiling it:
# the binary and the standard library (`--native` compiles through the machine's C compiler).
# `make install-main` tries this first and builds locally when it answers 3.  The runtime comes
# from the public pre-release `daily` (`scripts/daily_release.py`), without a login, where that
# holds main's commit: until the second merge of a day.  Else it is the artifact of that commit's
# run, through `gh`.
#
#   scripts/install_main_ci.sh            # into $PREFIX (default ~/.local)
#   LOFT_DAILY_RUN=<run id> scripts/install_main_ci.sh   # that run's runtime (a branch's)
#
# Exit 0 installed; 3 not available here (no run for main's commit yet, no artifact for this
# host, no `gh` where it is needed); anything else is a failure.
set -euo pipefail
if [ "${1:-}" = "--help" ]; then
  sed -n '5,16p' "$0" | sed 's/^# \{0,1\}//'
  exit 0
fi
PREFIX=${PREFIX:-$HOME/.local}
unavailable() { echo "install_main_ci: $1 — building locally instead" >&2; exit 3; }
command -v rustc >/dev/null || unavailable "no rustc"
sum() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
cd "$(dirname "$0")/.."
triple=$(rustc -vV | sed -n 's/^host: //p')
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/dl"
base=${LOFT_DAILY_BASE:-https://github.com/loft-lang/loft/releases/download/daily}
# Whether the pre-release holds this host's runtime of commit $1; it is then in $tmp/dl.  Its files
# are replaced one by one, so the checksum decides.
from_prerelease() {
  local file="loft-runtime-$triple.tar.gz"
  curl -fsSL -o "$tmp/daily.txt" "$base/loft-$triple.txt" 2>/dev/null || return 1
  grep -qx "commit: $1" "$tmp/daily.txt" || return 1
  curl -fsSL -o "$tmp/dl/$file" "$base/$file" 2>/dev/null || return 1
  grep -qx "sha256: $(sum "$tmp/dl/$file" | cut -d' ' -f1)  $file" "$tmp/daily.txt"
}
if [ -n "${LOFT_DAILY_RUN:-}" ]; then
  # One named run (a branch's, to try a runtime before its PR merges); its commit is stamped.
  command -v gh >/dev/null || unavailable "no gh"
  run=$LOFT_DAILY_RUN
  sha=$(gh run view "$run" --json headSha -q .headSha)
else
  sha=$(git ls-remote origin refs/heads/main | cut -f1)
  [ -n "$sha" ] || unavailable "origin/main not reachable"
fi
if [ -n "${LOFT_DAILY_RUN:-}" ]; then
  :
elif from_prerelease "$sha"; then
  run=""
else
  command -v gh >/dev/null || unavailable "the daily build holds another commit than main ${sha:0:9}, and no gh"
  # This host's LEG must have passed, not the whole run: another platform's red leg does not
  # make this one's runtime unusable.
  run=""
  for r in $(gh run list --workflow daily-build.yml --branch main --event push --limit 30 \
               --json databaseId,headSha -q ".[] | select(.headSha == \"$sha\") | .databaseId"); do
    leg=$(gh run view "$r" --json jobs -q ".jobs[] | select(.name == \"$triple\") | .conclusion")
    if [ "$leg" = success ]; then run=$r; break; fi
  done
  [ -n "$run" ] || unavailable "no finished $triple daily build for main ${sha:0:9} yet"
fi
if [ -n "$run" ]; then
  rm -rf "$tmp/dl"
  gh run download "$run" -n "loft-daily-runtime-$triple" -D "$tmp/dl" >/dev/null 2>&1 \
    || unavailable "run $run has no runtime for $triple"
fi
mkdir -p "$tmp/x"
tar -C "$tmp/x" -xzf "$tmp"/dl/loft-runtime-"$triple".tar.gz
root="$tmp/x/loft-runtime-$triple"
(cd "$root" && while read -r h f; do
   [ "$(sum "$f" | cut -d' ' -f1)" = "$h" ] || { echo "install_main_ci: $f does not match SHA256SUMS" >&2; exit 1; }
 done < SHA256SUMS)
exe=loft
case "$triple" in *windows*) exe=loft.exe ;; esac
mkdir -p "$PREFIX/bin" "$PREFIX/share/loft"
# A runtime library an older install left (the retired rustc route linked it) goes too.
rm -rf "$PREFIX/share/loft/default" "$PREFIX/share/loft/deps"
rm -f "$PREFIX/share/loft/libloft.rlib" "$PREFIX/share/loft/libloft.rmeta" "$PREFIX/share/loft/RUSTC"
cp -r "$root/share/loft/." "$PREFIX/share/loft/"
install -m 755 "$root/bin/$exe" "$PREFIX/bin/$exe"
printf '%s clean\n' "$sha" > "$PREFIX/share/loft/SOURCE"
# Both halves, as `make install` checks the interpreter half: a runtime that cannot link a
# program is the one failure the download exists to avoid.
smoke="$tmp/smoke.loft"
printf 'fn main() {\n    println("install-main smoke ok")\n}\n' > "$smoke"
for mode in --interpret --native; do
  out=$(LOFT_TIMEOUT=300 "$PREFIX/bin/$exe" "$mode" "$smoke" 2>&1) || true
  [ "$out" = "install-main smoke ok" ] || { echo "install_main_ci: $mode smoke failed:" >&2; echo "$out" | tail -5 >&2; exit 1; }
done
echo "install_main_ci: $PREFIX/bin/$exe is $sha clean (daily build${run:+ run $run}, $triple)"
