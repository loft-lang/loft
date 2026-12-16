#!/bin/bash
# run_p6.sh GROUP [pattern] — every P6 probe on the configurations of the crossing pass.
# EXPECT: the last stdout line; one that starts with `error:` is a halt or a refusal, looked
# for in stderr with a non-zero exit.  WARNS: how many narrowing warnings the compile must
# give (`is stored into`, `may be zero|negative`, `may be out of`) — a proof that holds gives
# none, a proof that must end gives one; a probe with no WARNS line is not counted (`-`).  `records` is the static store checker's verdict
# (LOFT_OWN_ORACLE=check-records): the count of RED findings, `ok` for none.
case "${1:-}" in -h|--help) sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
L=${LOFT:-loft}; D=${1%/}; PAT=${2:-*}
ulimit -v 8000000
cfg() { # name, then the probe
  case $1 in
    interp) LOFT_NO_CACHE=1 LOFT_STRICT_STORES=1 LOFT_POISON=1 LOFT_TIMEOUT=120 $L --interpret "$2" ;;
    native) LOFT_NO_CACHE=1 LOFT_TIMEOUT=240 $L --native "$2" ;;
    ship)   LOFT_NO_CACHE=1 LOFT_TIMEOUT=300 $L --native --ship "$2" ;;
  esac
}
printf '%-36s %-8s %-8s %-8s %-8s %-9s %s\n' probe interp native ship records warns expect
for f in $D/$PAT.loft; do
  n=$(basename $f .loft); exp=$(grep -m1 -oE 'EXPECT: .*' $f | sed 's/^EXPECT: //')
  want=$(grep -m1 -oE 'WARNS: [0-9]+' $f | sed 's/^WARNS: //')
  row=""
  for c in interp native ship; do
    out=$(cfg $c $f 2>$D/.$n.$c.err); rc=$?
    printf '%s\n' "$out" > $D/.$n.$c.out
    last=$(printf '%s\n' "$out" | grep -v '^$' | tail -1)
    case $exp in
      error:*) if grep -qF -- "${exp#error: }" $D/.$n.$c.err && [ $rc -ne 0 ]; then v=ok; else v=DIFF; fi ;;
      *) if [ "$last" = "$exp" ] && [ $rc -eq 0 ]; then v=ok; elif [ $rc -ne 0 ]; then v="rc=$rc"; else v=DIFF; fi ;;
    esac
    row="$row $(printf '%-8s' "$v")"
  done
  red=$(LOFT_OWN_ORACLE=check-records LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 $L --interpret "$f" 2>&1 >/dev/null | grep -c '^RED ')
  [ "$red" = 0 ] && red=ok || red="RED=$red"
  w=$(grep -cE "is stored into|may be (zero|negative)|may be out of" $D/.$n.interp.err)
  if [ -z "$want" ]; then wv="-($w)"; elif [ "$w" = "$want" ]; then wv="ok($w)"; else wv="W=$w/$want"; fi
  printf '%-36s%s %-8s %-9s %s\n' "$n" "$row" "$red" "$wv" "$exp"
done
