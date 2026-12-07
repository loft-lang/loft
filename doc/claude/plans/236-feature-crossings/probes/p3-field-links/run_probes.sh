#!/bin/bash
# run_probes.sh DIR [pattern] — every probe on the configurations of the crossing pass.
# The last stdout line is compared with the text after "EXPECT: " in the probe's header; an
# expectation that starts with `error:` or `warning` is a diagnostic, looked for in stderr.
# `records` is the static store checker's verdict (LOFT_OWN_ORACLE=check-records): the count
# of RED findings, `ok` for none — a store fault it reports needs no run to be seen.
# A `// Run: loft --lib <dir> …` header passes that library directory, relative to the probe.
case "${1:-}" in -h|--help) sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
L=${LOFT:-loft}; D=$1; PAT=${2:-*}
ulimit -v 8000000
cfg() { # name, then the probe
  case $1 in
    interp) LOFT_STRICT_STORES=1 LOFT_POISON=1 LOFT_TIMEOUT=120 $L --interpret $LIB "$2" ;;
    native) LOFT_TIMEOUT=240 $L --native $LIB "$2" ;;
    ship)   LOFT_TIMEOUT=300 $L --native --ship $LIB "$2" ;;
  esac
}
printf '%-22s %-10s %-10s %-10s %-8s  %s\n' probe interp native ship records expect
for f in $D/$PAT.loft; do
  n=$(basename $f .loft); exp=$(grep -m1 -oE 'EXPECT: .*' $f | sed 's/^EXPECT: //')
  lib=$(grep -m1 -oE '^// Run: loft --lib [^ ]+' $f | sed 's/.*--lib //'); LIB=${lib:+--lib $(dirname $f)/$lib}
  row=""
  for c in interp native ship; do
    out=$(cfg $c $f 2>$D/.$n.$c.err); rc=$?
    last=$(printf '%s\n' "$out" | grep -v '^$' | tail -1)
    printf '%s\n' "$out" > $D/.$n.$c.out
    case $exp in
      error:*|error\[*|warning*)   # the expectation is a diagnostic: it must be among the messages
        if grep -qF -- "$exp" $D/.$n.$c.err; then v=ok; elif [ $rc -ne 0 ]; then v="rc=$rc"; else v="DIFF"; fi ;;
      *)
        if [ "$last" = "$exp" ] && [ $rc -eq 0 ]; then v=ok; elif [ $rc -ne 0 ]; then v="rc=$rc"; else v="DIFF"; fi ;;
    esac
    row="$row $(printf '%-10s' "$v")"
  done
  red=$(LOFT_OWN_ORACLE=check-records LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 $L --interpret $LIB "$f" 2>&1 >/dev/null | grep -c '^RED ')
  [ "$red" = 0 ] && red=ok || red="RED=$red"
  printf '%-22s%s %-8s  %s\n' "$n" "$row" "$red" "$exp"
done
