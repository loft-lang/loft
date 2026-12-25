#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN253 P6: one member of the cycle x -> y -> z -> x built ALONE as the per-file driver
# starts a lone job (LOFT_LONE_MEMBER, LOFT_UNIT_USE, LOFT_PLACE_OVER_PARSED), by the Rust
# compiler and by loft in loft: each unit against its own whole build's cut, and the two lone
# units against each other.  `placed 0` makes a line vacuous: the job parsed the cycle.
# Usage: alone.sh LOFT LIL MEMBER      (run from the checkout root; see units.sh for LIL)
case "${1:-}" in -h|--help|"") sed -n '4,9p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
set -u
L=$1; LIL=$2; U=$3; here=$(cd "$(dirname "$0")" && pwd); P=$here/../cycle_member; UP=$P/units.py
w=$(mktemp -d); cp -r "$P/lib" "$P/main.loft" "$w/"
printf 'use per_file_unit_0;\n\nfn main() {\n}\n' > "$w/alone.loft"
for who in rust lil; do
  [ $who = rust ] && B=$L || B=$LIL
  mkdir -p "$w/$who/hdr" "$w/$who/held"
  env LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_WRITE_HEADERS="$w/$who/hdr" ${ENVX:-} "$B" --lib "$w/lib" \
    --native-emit "$w/$who/whole.c" "$w/main.loft" > "$w/$who/whole.out" 2> "$w/$who/whole.err"
  echo "$who whole exit $?"
  for f in "$w/$who"/hdr/*; do case $(basename "$f") in "$U".hdr*) ;; *) cp "$f" "$w/$who/held/";; esac; done
  env LOFT_PLACE_OVER_PARSED=1 LOFT_LONE_MEMBER=1 LOFT_UNIT_USE="per_file_unit_0=$U=$w/lib/$U.loft" \
    LOFT_TRACE_HEADERS=1 LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_HEADERS="$w/$who/held" ${ENVX:-} "$B" --lib "$w/lib" \
    --native-emit "$w/$who/alone.c" "$w/alone.loft" > "$w/$who/alone.out" 2> "$w/$who/alone.err"
  echo "$who alone exit $? placed $(grep -c 'placed' "$w/$who/alone.err")"
  (cd "$w/$who" && python3 "$UP" u whole whole.c 2>/dev/null; python3 "$UP" u alone alone.c 2>/dev/null)
done
cd "$w" || exit 1
c() { if [ ! -f "$1" ] || [ ! -f "$2" ]; then echo "$3: a unit is missing"
  elif cmp -s "$1" "$2"; then echo "$3: identical"
  else echo "$3: $(diff "$1" "$2" | grep -c '^[<>]') lines differ"; fi; }
c "rust/u/whole.$U.c" "rust/u/alone.$U.c" "$U, Rust, cut against alone"
c "lil/u/whole.$U.c" "lil/u/alone.$U.c" "$U, loft in loft, cut against alone"
c "rust/u/alone.$U.c" "lil/u/alone.$U.c" "$U alone, Rust against loft in loft"
echo "kept in $w"
