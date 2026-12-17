#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 P5 — one.sh PROBE — one probe in configuration $MODE (interp|w32|native|ship|records|html)
# against its `// EXPECT:` header; LOFT names the binary.  Every cell of a batch:
#   ls */*.loft | MODE=native xargs -P 3 -n 1 ./one.sh | sort -k2
case ${1:-} in ""|-h|--help) sed -n 4,6p "$0"; exit 0 ;; esac
f=$(realpath "$1"); here=$(dirname "$(realpath "$0")"); L=${LOFT:-$here/../../../../../../target/debug/loft}; MODE=${MODE:-interp}
exp=$(grep -m1 -oE 'EXPECT: .*' "$f" | sed 's/^EXPECT: //')
lib=$(grep -m1 -oE '^// Run: loft --lib [^ ]+' "$f" | sed 's/.*--lib //'); LIB=${lib:+--lib $(dirname "$f")/$lib}
name="$(basename "$(dirname "$f")")/$(basename "$f" .loft)"
t=$(mktemp -d); cd "$t" || exit 1; [ "$MODE" = html ] || ulimit -v 8000000   # chromium needs its address space
case $MODE in
  interp) out=$(LOFT_STRICT_STORES=1 LOFT_POISON=1 LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 $L --interpret $LIB "$f" 2>err); rc=$? ;;
  w32)    out=$(LOFT_STRICT_STORES=1 LOFT_POISON=1 LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 $L --interpret --width 32 $LIB "$f" 2>err); rc=$? ;;
  native) out=$(LOFT_NO_CACHE=1 LOFT_TIMEOUT=240 $L --native $LIB "$f" 2>err); rc=$? ;;
  ship)   out=$(LOFT_NO_CACHE=1 LOFT_TIMEOUT=300 $L --native --ship $LIB "$f" 2>err); rc=$? ;;
  records) red=$(LOFT_OWN_ORACLE=check-records LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 $L --interpret $LIB "$f" 2>&1 >/dev/null | grep -c '^RED ')
          [ "$red" = 0 ] && echo "ok $name" || echo "RED=$red $name"; rm -rf "$t"; exit 0 ;;
  html)   LOFT_NO_CACHE=1 LOFT_TIMEOUT=300 $L --html page.html $LIB "$f" > /dev/null 2>err; rc=$?
          pg=$(ls page.html .loft/page.html 2>/dev/null | head -1)
          # the browser logs a `print` without a line end as a line of its own: compare the lines joined
          [ -n "$pg" ] && out=$(timeout 60 node "$here/../p3-field-links/html_run.js" "$pg" 2>&1 | tr -d '\n') ;;
esac
last=$(printf '%s\n' "$out" | grep -v '^$' | tail -1)
# the joined page output holds every line before the last too (a cost cell's timings): its end is the last line
[ "$MODE" = html ] && [ -n "$exp" ] && case $out in *"$exp") last=$exp ;; esac
case $exp in
  error:*|error\[*|warning*) if grep -qF -- "$exp" err; then v=ok; elif [ $rc -ne 0 ]; then v="rc=$rc"; else v=DIFF; fi ;;
  *) if [ "$last" = "$exp" ] && [ $rc -eq 0 ]; then v=ok; elif [ $rc -ne 0 ]; then v="rc=$rc"; else v=DIFF; fi ;;
esac
echo "$v $name | got[$(echo "$last" | cut -c1-70)] exp[$(echo "$exp" | cut -c1-50)] $(grep -m1 -E '^(error|Error)|panicked|^warning' err | cut -c1-200)"
rm -rf "$t"
