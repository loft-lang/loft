#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN253: build ONE member of the `use` cycle x -> y -> z -> x alone, the other two
# placed from the headers the whole build wrote, and hold its unit against its cut BYTE FOR BYTE.
# Prints how each file was loaded (a member parsed instead of placed makes the comparison
# vacuous: the build was the whole cycle), whether the unit's bytes equal the cut, and the
# member's `@params` in both builds.
# Usage: alone.sh LOFT MEMBER [--place]
#   --place sets LOFT_PLACE_OVER_PARSED=1, which only a binary built with
#   ../../held/place-over-parsed.patch reads: a peer is placed over the parsed member, and a key
#   of the member it names gets the Unknown stub a forward reference makes.
case "${1:-}" in -h|--help|"") sed -n '4,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
set -e
L=$1; U=$2; here=$(cd "$(dirname "$0")" && pwd); w=$(mktemp -d)
[ "${3:-}" = "--place" ] && export LOFT_PLACE_OVER_PARSED=1
cp -r "$here/lib" "$here/main.loft" "$here/units.py" "$w/"; cd "$w"; mkdir hdr held out
LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_WRITE_HEADERS="$w/hdr" "$L" --lib lib --native-emit "$w/whole.c" main.loft
for f in hdr/*; do case $(basename "$f") in "$U".hdr*) ;; *) cp "$f" held/;; esac; done
printf 'use %s;\n\nfn main() {\n}\n' "$U" > alone.loft
LOFT_TRACE_HEADERS=1 LOFT_NO_CACHE=1 LOFT_C_UNITS=1 LOFT_HEADERS="$w/held" LOFT_WRITE_HEADERS="$w/out" \
  "$L" --lib lib --native-emit "$w/alone.c" alone.loft 2> trace.txt
grep -E "placed from|parsed:|stub " trace.txt | sed 's|/[^ ]*/held/|held/|' || true
python3 units.py u whole whole.c; python3 units.py u alone alone.c
if cmp -s "u/whole.$U.c" "u/alone.$U.c"; then
  echo "$U: unit byte-identical to its cut ($(wc -c < "u/whole.$U.c") bytes)"
else
  echo "$U: unit differs from its cut:"; diff "u/whole.$U.c" "u/alone.$U.c" | grep '^[<>]' | head -8
fi
echo "@params whole: $(grep -h '^@params' "hdr/$U.hdr.keys" | tr '\n' ' ')  alone: $(grep -h '^@params' "out/$U.hdr.keys" | tr '\n' ' ')"
rm -rf "$w"
