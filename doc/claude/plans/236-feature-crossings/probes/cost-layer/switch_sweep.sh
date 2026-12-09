#!/bin/bash
# @PLN236 families.md § The cost layer — every probe cell that expects output, on the interpreter, once
# plainly (twice, to find noise) and once with each LOFT_NO_* switch named on the command line;
# prints, per switch, the cells whose output moved.  A both-backend switch needs no native run:
# both backends run what the parser and the scope pass produced (formal/rewrites.md (R-Switch)).
#   cost-layer/switch_sweep.sh LOFT_NO_FORMAT_APPEND LOFT_NO_WRAPPER_INLINE
case "${1:-}" in -h|--help) sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0 ;; esac
P=$(cd "$(dirname "$0")/.." && pwd); L=${LOFT:-$P/../../../../../target/debug/loft}
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT; export P L W
grep -rlE "^// EXPECT: [^e]" --include=*.loft "$P" | grep -v capabilities-routes | sort > "$W/cells"
one() { # one TAG FILE
  local lib out t; lib=$(grep -m1 -oE '^// Run: loft --lib [^ ]+' "$2" | sed 's/.*--lib //')
  out="$W/$1/$(echo "${2#$P/}" | tr '/' '_')"; t=$(mktemp -d); cd "$t" || return
  if [ "${1:0:7}" = LOFT_NO ]; then env "$1=1" LOFT_NO_CACHE=1 LOFT_TIMEOUT=60 "$L" --interpret ${lib:+--lib $(dirname "$2")/$lib} "$2" >"$out" 2>&1
  else LOFT_NO_CACHE=1 LOFT_TIMEOUT=60 "$L" --interpret ${lib:+--lib $(dirname "$2")/$lib} "$2" >"$out" 2>&1; fi
  echo "exit=$?" >>"$out"; cd /; rm -rf "$t"; }
export -f one
norm() { sed -E 's#/tmp[/][^ :`"]*#$TMP#g; s/ bc:[0-9]+/ bc:_/g; s/[0-9]+ ms/_ ms/g; s/pc=[0-9]+/pc=_/g; s/0x[0-9a-f]+/0x_/g' "$1"; }
for tag in on on2 "$@"; do mkdir -p "$W/$tag"; xargs -P "${JOBS:-4}" -I{} bash -c 'one "$0" "$1"' "$tag" {} < "$W/cells"; done
for sw in "$@"; do
  moved=$(for f in $(ls -A "$W/on"); do
    diff -q <(norm "$W/on/$f") <(norm "$W/on2/$f") >/dev/null || continue
    grep -q '^exit=13[49]' "$W/on/$f" && continue      # a crash cell: its output is the crash
    diff -q <(norm "$W/on/$f") <(norm "$W/$sw/$f") >/dev/null || echo "${f%.loft}"; done)
  echo "$sw $(echo -n "$moved" | grep -c .) ${moved//$'\n'/ }"
done
