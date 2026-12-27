#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN253 census, as the per-file driver starts a lone job (LOFT_LONE_MEMBER, LOFT_UNIT_USE): one file of a `use` cycle built ALONE against the whole build's headers, every
# other file placed, its unit held against its cut.  Writes OUT/<file>/res.txt: exit, time and
# peak, the files placed and parsed, stubs, the unit by kind of difference (unitdiff.py) and
# the file's diagnostics against the whole build's (diags.py).
# Usage: member.sh LOFT TREE WHOLE OUT FILE [LIB_ARGS…]
#   TREE   the checkout the program lives in (the alone program is written beside PROGRAM's
#          entry, selfhost/bench, so a function's C name hashes the same file name)
#   WHOLE  a directory holding the whole build: hdr/ (LOFT_WRITE_HEADERS), u/ (its units,
#          ../cycle_member/units.py u whole whole.c) and whole.err (its stderr)
#   FILE   the header's name without `.hdr`, as `selfhost.el_ex_place` or `loft_cgen.cgen`
# Needs a binary built with ../../held/place-over-parsed.patch.
# A header names its files relative to its own directory, so the copies lie beside WHOLE/hdr.
case "${1:-}" in -h|--help|"") sed -n '4,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
L=$1; W=$2; WH=$3; OUT=$4; U=$5; shift 5; here=$(cd "$(dirname "$0")" && pwd)
short=${U#*.}; O=$OUT/$U; rm -rf "$O"; H=$WH/held.$short; rm -rf "$H"; mkdir -p "$O" "$H"; export LOFT_PLACE_OVER_PARSED=1
for f in "$WH"/hdr/*; do case $(basename "$f") in "$U".hdr*) ;; *) ln "$f" "$H/";; esac; done
case $U in selfhost.*) F=$W/selfhost/src/$short.loft;; *) F=$W/lib/${U%%.*}/src/$short.loft;; esac
E=$W/selfhost/bench/_alone_$short.loft; export LOFT_LONE_MEMBER=1 LOFT_UNIT_USE="per_file_unit_0=$U=$F"
printf 'use per_file_unit_0;\n\nfn main() {\n}\n' > "$E"
cd "$W"
LOFT_TRACE_HEADERS=1 LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_HEADERS="$H" /usr/bin/time -f "TIME %e %U %M" \
  "$L" "$@" --native-emit "$O/alone.c" "$E" > "$O/out.txt" 2> "$O/alone.err"
ex=$?
{
  echo "exit $ex"
  grep "^TIME" "$O/alone.err"
  echo "placed $(grep -c 'placed from' "$O/alone.err") parsed $(grep 'parsed:' "$O/alone.err" | sed 's/^\[headers\] //; s/ parsed:.*//' | sort -u | tr '\n' ' ')"
  echo "stubs $(grep -c 'stub ' "$O/alone.err")"
} > "$O/res.txt"
if [ -s "$O/alone.c" ]; then
  python3 "$here/../cycle_member/units.py" "$O/u" alone "$O/alone.c"
  rm -f "$O/alone.c"; find "$O/u" -type f ! -name "alone.$short.c" -delete
  python3 "$here/unitdiff.py" "$WH/u/whole.$short.c" "$O/u/alone.$short.c" >> "$O/res.txt"
fi
python3 "$here/diags.py" "$WH/whole.err" "$O/alone.err" "$short" >> "$O/res.txt"
rm -rf "$H" "$E"
echo DONE >> "$O/res.txt"
