#!/bin/sh
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 F7 — rerun the measurements of f7-tuple-by-value.md.
#   M3: best of three wall times per bench, interpreter and --ship (subtract Lb_empty).
#   M4: each own_* probe at N = 10^5 and 10^6; the answer and the PROGRAM's peak RSS (a native
#       build is made with --out and run alone: timing `loft --native` reads the C compiler).
# Usage: run.sh [loft-binary]   (perf wants a release build; the installed main is one)
case "${1:-}" in -h|--help) sed -n '4,8p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
L=${1:-loft}
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
for f in "$here"/Lb_*.loft; do
  for m in --interpret --ship; do
    best=
    for r in 1 2 3; do
      s=$(date +%s.%N); out=$(LOFT_TIMEOUT=600 "$L" $m "$f" 2>&1 | tail -1); e=$(date +%s.%N)
      t=$(echo "$e - $s" | bc); [ -z "$best" ] && best=$t
      best=$(echo "if ($t < $best) $t else $best" | bc)
    done
    echo "M3 $(basename "$f") $m ${best}s -> $out"
  done
done
for f in "$here"/own_*.loft; do
  for N in 100000 1000000; do
    sed "s/NNN/$N/; s/0\.\.1000000/0..$N/" "$f" > "$work/p.loft"
    i=$( { /usr/bin/time -f "RSS=%M" "$L" --interpret "$work/p.loft"; } 2>&1 | tr '\n' ' ')
    rm -rf "$work/out"; LOFT_TIMEOUT=300 "$L" --native --out "$work/out" "$work/p.loft" >/dev/null 2>&1
    b=$(find "$work/out" -maxdepth 1 -type f -executable | head -1)
    n=$( { /usr/bin/time -f "RSS=%M" "$b"; } 2>&1 | tr '\n' ' ')
    echo "M4 $(basename "$f") N=$N  interpret: $i  native: $n"
  done
done
rm -rf "$work"
