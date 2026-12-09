#!/bin/bash
# usage: run.sh <loft> <cells...>; env passes through. Prints value-ok per backend and poison verdicts.
L=$1; shift; cd "$(dirname "$0")"
for b in "$@"; do f=$b.loft; w=$(grep "^${b/k/m} " want.txt | sed 's/^[^ ]* *//')
  for mode in --interpret --native; do
    o=$(LOFT_TIMEOUT=60 $L $mode $f 2>/dev/null | head -1)
    e=$(LOFT_POISON=1 LOFT_TIMEOUT=60 $L $mode $f 2>&1 >/dev/null | grep -E 'panicked|BUG|crash|leak|error' | head -1 | cut -c1-40)
    po=$(LOFT_POISON=1 LOFT_TIMEOUT=60 $L $mode $f 2>/dev/null | head -1)
    v=$([ "$o" = "$w" ] && echo ok || echo "BAD($o)"); pv=$([ "$po" = "$w" ] && [ -z "$e" ] && echo ok || echo "BAD[$e]")
    printf '%-4s %-11s value:%-30s poison:%s\n' $b $mode "$v" "$pv"
  done; done
