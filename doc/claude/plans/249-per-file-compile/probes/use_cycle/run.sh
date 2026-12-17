#!/bin/sh
# @PLN249 B15: emit the program in both `use` orders and diff the C.  Empty output = the order
# does not reach the text.  Usage: run.sh LOFT
case "${1:-}" in -h|--help) sed -n '2,3p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
set -e
L=${1:-loft}; here=$(cd "$(dirname "$0")" && pwd); w=$(mktemp -d)
cp -r "$here/lib" "$w/"; cp "$here/main.loft" "$w/a.loft"
sed '1s/use cyc_w;/use cyc_s;/;2s/use cyc_s;/use cyc_w;/' "$here/main.loft" > "$w/b.loft"
cd "$w"
LOFT_NO_CACHE=1 "$L" --native --native-emit a.c --lib lib a.loft >/dev/null
LOFT_NO_CACHE=1 "$L" --native --native-emit b.c --lib lib b.loft >/dev/null
diff a.c b.c | grep -v '^[<>] *case INT64_C' | grep '^[<>]' | grep -v 'n_make' || true
rm -rf "$w"
