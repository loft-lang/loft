#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN253, claim 7 of function-rows.md: the front end of one file of a program ALONE, every other
# file placed from the whole build's headers, before an edit or with a commit's change undone.
# Usage: alone.sh LOFT TREE HDR NAME FILE PATCH|- [LIB_ARGS…]
#   TREE   a COPY of the checkout: FILE is changed in it and put back, so run one at a time in it
#   HDR    the headers of a whole build of TREE (LOFT_WRITE_HEADERS); the new ones come beside it
#          in new_NAME, since a header names its files relative to its own directory
#   FILE   as selfhost/src/el_ex_loop.loft;  PATCH  a `git diff` to undo in it, `-` for none
# Then reach.py TREE HDR new_BEFORE new_AFTER EDITED STEM counts what moved; EDITED is new_NAME/edited.
case "${1:-}" in -h|--help|"") sed -n '4,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
set -u
L=$1; T=$(cd "$2" && pwd); H=$(cd "$3" && pwd); N=$4; F=$5; P=$6; shift 6
[ "$P" = - ] || P=$(realpath "$P")
up=$(dirname "$H"); new=$up/new_$N; held=$up/held_$N; b=$(basename "$F" .loft); mkdir -p "$new" "$held"
stem=""; for h in "$H"/*."$b".hdr; do stem=$(basename "$h" .hdr); done
[ -f "$H/$stem.hdr" ] || { echo "no header of $F in $H"; exit 1; }
for h in "$H"/*; do case $(basename "$h") in "$stem".hdr*) ;; *) ln -f "$h" "$held/";; esac; done
cd "$T" || exit 1
cp "$F" "$new/was"; E=selfhost/bench/_alone_$N.loft
printf 'use per_file_unit_0;\n\nfn main() {\n}\n' > "$E"
ok=0; [ "$P" = - ] || patch -s -R -p1 < "$P" || ok=1
if [ $ok = 0 ]; then
  LOFT_LONE_MEMBER=1 LOFT_PLACE_OVER_PARSED=1 LOFT_UNIT_USE="per_file_unit_0=$stem=$T/$F" LOFT_HEADERS=$held \
    LOFT_WRITE_HEADERS=$new LOFT_PER_FILE=0 LOFT_TRACE_HEADERS=1 LOFT_NO_WARNINGS=1 LOFT_NO_CACHE=1 \
    "$L" --path "$T" --check "$@" "$E" > "$new/log" 2>&1
  ok=$?
fi
cp "$F" "$new/edited"; cp "$new/was" "$F"
echo "$N $stem exit $ok placed $(grep -c 'placed from' "$new/log") errors $(grep -c '^error' "$new/log")"
exit $ok
