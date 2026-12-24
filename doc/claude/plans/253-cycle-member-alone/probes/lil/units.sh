#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN253 P6: the C units and headers of one program built whole, by the Rust compiler and by
# loft in loft, compared file by file.
# Usage: units.sh LOFT LIL [PROGDIR]
#   LOFT     the Rust binary; run from the checkout root (the runtime headers are read from it)
#   LIL      the self-hosted CLI (selfhost/front/loft.loft built native), with
#            LOFT_LIL_STD_STORE naming its standard-library image
#   PROGDIR  holds main.loft and lib/ (default: ../cycle_member)
# ENVX="A=1 B=2" is added to both builds' environment.
case "${1:-}" in -h|--help|"") sed -n '4,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
set -u
L=$1; LIL=$2; here=$(cd "$(dirname "$0")" && pwd); P=${3:-$here/../cycle_member}; UP=$here/../cycle_member/units.py
w=$(mktemp -d); cp -r "$P/lib" "$P/main.loft" "$w/"
for who in rust lil; do
  [ $who = rust ] && B=$L || B=$LIL
  mkdir -p "$w/$who/hdr"
  env LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_WRITE_HEADERS="$w/$who/hdr" ${ENVX:-} "$B" --lib "$w/lib" \
    --native-emit "$w/$who/whole.c" "$w/main.loft" > "$w/$who/whole.out" 2> "$w/$who/whole.err"
  echo "$who exit $?"
  (cd "$w/$who" && python3 "$UP" u whole whole.c 2>/dev/null)
done
cd "$w" || exit 1
for f in rust/u/whole.*.c; do
  n=$(basename "$f")
  if [ ! -f "lil/u/$n" ]; then echo "$n: loft in loft wrote none"
  elif cmp -s "$f" "lil/u/$n"; then echo "$n: identical"
  else echo "$n: $(diff "$f" "lil/u/$n" | grep -c '^[<>]') lines differ"; fi
done
for h in rust/hdr/*.keys; do
  n=$(basename "$h")
  if cmp -s "$h" "lil/hdr/$n" 2>/dev/null; then echo "$n: identical"
  else echo "$n: $(diff "$h" "lil/hdr/$n" 2>&1 | grep -c '^[<>]') lines differ"; fi
done
echo "kept in $w"
