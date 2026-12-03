#!/bin/bash
# run_probes.sh DIR [pattern] — every probe on the configurations of the crossing pass.
# The last stdout line is compared with the text after "EXPECT: " in the probe's header.
L=${LOFT:-loft}; D=$1; PAT=${2:-*}
ulimit -v 8000000
cfg() { # name, then the command prefix
  case $1 in
    interp) LOFT_STRICT_STORES=1 LOFT_POISON=1 LOFT_TIMEOUT=120 $L --interpret "$2" ;;
    native) LOFT_TIMEOUT=240 $L --native "$2" ;;
    ship)   LOFT_TIMEOUT=300 $L --native --ship "$2" ;;
  esac
}
printf '%-22s %-10s %-10s %-10s  %s\n' probe interp native ship expect
for f in $D/$PAT.loft; do
  n=$(basename $f .loft); exp=$(grep -m1 -oE 'EXPECT: .*' $f | sed 's/^EXPECT: //')
  row=""
  for c in interp native ship; do
    out=$(cfg $c $f 2>$D/.$n.$c.err); rc=$?
    last=$(printf '%s\n' "$out" | grep -v '^$' | tail -1)
    printf '%s\n' "$out" > $D/.$n.$c.out
    if [ "$last" = "$exp" ] && [ $rc -eq 0 ]; then v=ok; elif [ $rc -ne 0 ]; then v="rc=$rc"; else v="DIFF"; fi
    row="$row $(printf '%-10s' "$v")"
  done
  printf '%-22s%s  %s\n' "$n" "$row" "$exp"
done
