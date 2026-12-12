#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# @PLN244 coding-standard-build.md step 1 — the coding standard's census over code bases.
#
#   cs_census_run.sh LOFT OUT ROOT…
#
# Runs `LOFT_CS_CENSUS=1 loft --check` on every `.loft` file under each ROOT (`.loft/` caches,
# `native-auto/` and `target/` apart), from the file's package root (the nearest directory
# with a `loft.toml`, else the file's own).  A part of a package does not compile alone, so
# the files under `tests/` are compiled too, as the entries that pull their package in; the
# sites inside a test file are dropped.  A file pulls in what it uses, so one site is reported
# by every compile that reaches it, and a dependency outside the ROOTs (an installed package)
# is reported too: OUT/sites.tsv keeps each site once, by kind, file and line, and only those in
# a non-test file under a ROOT; two parameters of one routine share its line and differ in detail.
#
# Coverage: the census names every file it counted (`cs-file`).  OUT/unreached.txt lists the
# non-test files under the ROOTs that no compile reached; their sites are missing.
#
# LOFT_ARGS is given to every compile (the self-hosted sources need their `--lib` directories).
# A file the compiler refuses is still counted on what its second pass read; one refused in the
# first pass is not, and stays unreached unless another compile reaches it.
#
# Compiling writes caches beside a package, so run it on COPIES of other projects' trees, never
# on the trees themselves.
set -u
if [ $# -lt 3 ] || [ "$1" = --help ] || [ "$1" = -h ]; then
  sed -n '5,/^set -u/p' "$0" | sed '$d'
  exit 0
fi
LOFT=$1; OUT=$2; shift 2
mkdir -p "$OUT"
: > "$OUT/raw.tsv"; : > "$OUT/failed.txt"; rm -rf "${OUT:?}/parts"
JOBS=${JOBS:-6}
roots=()
for root in "$@"; do roots+=("$(realpath "$root")"); done
all=$(mktemp)
for root in "${roots[@]}"; do
  find "$root" -name '*.loft' -type f -not -path '*/.loft/*' -not -path '*/native-auto/*' \
    -not -path '*/target/*' | sort
done > "$all"
one() {
  f=$1
  d=$(dirname "$f")
  while [ "$d" != / ] && [ ! -f "$d/loft.toml" ]; do d=$(dirname "$d"); done
  [ "$d" = / ] && d=$(dirname "$f")
  # shellcheck disable=SC2086
  out=$( cd "$d" && LOFT_CS_CENSUS=1 LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 "$LOFT" --check ${LOFT_ARGS:-} "$f" 2>&1 )
  rc=$?
  # One file per compile: parallel appends to one file tear a long report's lines apart.
  printf '%s\n' "$out" | grep -E $'^cs(-file)?\t' > "$(mktemp "$OUT/parts/XXXXXX")" || true
  [ $rc -ne 0 ] && echo "FAILED $f" >&2
  return 0
}
export -f one; export LOFT LOFT_ARGS OUT
mkdir -p "$OUT/parts"
xargs -a "$all" -P "$JOBS" -I{} bash -c 'one "$@"' _ {} 2>> "$OUT/failed.txt"
find "$OUT/parts" -type f -exec cat {} + > "$OUT/raw.tsv"
bad=$(awk -F'\t' '$1 == "cs" && (NF != 5 || $3 !~ /:[0-9]+$/)' "$OUT/raw.tsv" | wc -l)
[ "$bad" -eq 0 ] || { echo "$bad malformed census line(s) in $OUT/raw.tsv" >&2; exit 1; }
in_roots() { # stdin: paths in column $1 → only those under a ROOT and outside tests/
  awk -F'\t' -v col="$1" -v roots="$(printf '%s\n' "${roots[@]}")" '
    BEGIN { n = split(roots, r, "\n") }
    { p = $col; sub(/:[0-9]+$/, "", p)
      if (p ~ /\/tests\//) next
      for (i = 1; i <= n; i++) if (r[i] != "" && index(p, r[i] "/") == 1) { print; next } }'
}
grep -E $'^cs\t' "$OUT/raw.tsv" | in_roots 3 | sort -u -t$'\t' -k2,3 -k5,5 > "$OUT/sites.tsv"
grep -E $'^cs-file\t' "$OUT/raw.tsv" | cut -f2 | sort -u > "$OUT/reached.txt"
grep -v '/tests/' "$all" | sort > "$OUT/sources.txt"
comm -23 "$OUT/sources.txt" "$OUT/reached.txt" > "$OUT/unreached.txt"
echo "$(wc -l < "$OUT/sources.txt") source files, $(wc -l < "$OUT/unreached.txt") unreached;" \
  "$(grep -c FAILED "$OUT/failed.txt") compiles failed of $(wc -l < "$all");" \
  "$(wc -l < "$OUT/sites.tsv") sites"
rm -f "$all"
