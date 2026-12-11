#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 value-or-place census over the whole corpus (value-or-place.md § Measured by the
# compiler).  Usage: census_corpus.sh OUTDIR SUITE TREE...
#   OUTDIR  where programs.tsv, packages.tsv and the copies go
#   SUITE   the language suite checkout (its rules/ cells are single programs)
#   TREE    library and consumer checkouts: COPIED into OUTDIR/ws first (census_copy.sh), then
#           every loft.toml in a copy is a package, censused by its entry file
# Single programs: SUITE/rules, this repository's tests/ and doc/ (outside a package).  The
# self-host is read through its entry files.  LOFT names the binary; 4 jobs at a time.
case "${1:-}" in -h|--help|"") echo "usage: census_corpus.sh OUTDIR SUITE TREE...  (LOFT names the binary)"; exit 0;; esac
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../../../../.." && pwd)
out="$1"; suite="$2"; shift 2
export LOFT=${LOFT:-$repo/target/release/loft}
mkdir -p "$out"
# single programs: a .loft with no loft.toml in a directory above it inside its tree
{
  find "$suite/rules" -name '*.loft'
  find "$repo/tests" "$repo/doc" -name '*.loft' | while read -r f; do
    d=$(dirname "$f"); pkg=
    while [ "$d" != "$repo" ]; do [ -f "$d/loft.toml" ] && { pkg=1; break; }; d=$(dirname "$d"); done
    [ -z "$pkg" ] && echo "$f"
  done
} | sort > "$out/programs.list"
xargs -P 4 -n 1 "$here/census_run.sh" < "$out/programs.list" > "$out/programs.tsv" 2>/dev/null
# packages: every tree on a copy, this repository's lib/ too (its lock files are tracked); the
# self-host's entry files in place (`git status` after the run shows any file it wrote)
"$here/census_copy.sh" "$out/ws" "$repo/lib" "$@"
entry_of() {  # the package's entry file: [library] entry, else src/main.loft, else src/<name>.loft
  local t="$1/loft.toml" e
  e=$(sed -n 's/^entry *= *"\(.*\)".*/\1/p' "$t" | head -1)
  [ -z "$e" ] && [ -f "$1/src/main.loft" ] && e=src/main.loft
  [ -z "$e" ] && [ -f "$1/src/$(basename "$1").loft" ] && e="src/$(basename "$1").loft"
  echo "${e:-NOENTRY}"
}
{
  for t in $(find "$out/ws" -name loft.toml -not -path '*/native-auto/*' -not -path '*/.loft/*'); do
    d=$(dirname "$t"); echo "$d	$(entry_of "$d")"
  done
  for e in "$repo"/selfhost/{front,lil,compare,cover,bench}/*.loft; do
    echo "$repo/selfhost	${e#$repo/selfhost/}"
  done
} > "$out/packages.list"
tr '\t' '\n' < "$out/packages.list" | xargs -P 4 -n 2 "$here/census_pkg.sh" > "$out/packages.tsv" 2>/dev/null
python3 "$here/census_count.py" "$out/packages.tsv" > "$out/count_packages.tsv"
python3 "$here/census_count.py" "$out/programs.tsv" > "$out/count_programs.tsv"
