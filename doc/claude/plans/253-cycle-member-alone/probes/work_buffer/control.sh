#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN253 P0: the cell where a fact crossing the `use` cycle changes a caller's C, so a byte
# comparison can fail.  The edit gives p::sum_sq a text element, so its work buffer goes.
#   1. q's unit differs between the old and the new whole build (the control can fail);
#   2. p rebuilt alone against q's header from before the edit differs from p's new cut: q's
#      header is fresh for q.loft, yet its buffer came from p's old one;
#   3. rounds of p and q against each other's latest headers keep the buffer: each member's
#      header supports the other's, so the stale fact never leaves the cycle;
#   4. the rounds again with every `@params` line of q dropped first: the buffer stays, as it
#      is a parameter of the declaration the header holds, not a key line.
# Usage: control.sh LOFT   (a binary built with ../../held/place-over-parsed.patch)
case "${1:-}" in -h|--help|"") sed -n '4,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
sedi() { e=$1; shift; for f; do sed "$e" "$f" > "$f.new" && mv "$f.new" "$f"; done; }
L=$1; here=$(cd "$(dirname "$0")" && pwd); w=$(mktemp -d); export LOFT_PLACE_OVER_PARSED=1
units=$here/../cycle_member/units.py
cp -r "$here/lib" "$here/main.loft" "$w/"; cd "$w"; mkdir hold hnew
emit() { LOFT_NO_CACHE=1 LOFT_C_UNITS=1 "$@" > /dev/null 2>&1; }
emit env LOFT_WRITE_HEADERS="$w/hold" "$L" --lib lib --native-emit "$w/old.c" main.loft
sedi 's/v: vector<integer> = \[\];/v: vector<text> = [];/; s/v += \[i \* i\];/v += ["{i * i}"];/; s/s += x;/s += len(x);/' lib/p.loft
emit env LOFT_WRITE_HEADERS="$w/hnew" "$L" --lib lib --native-emit "$w/new.c" main.loft
echo "new output: $(LOFT_NO_CACHE=1 LOFT_TIMEOUT=60 "$L" --lib lib main.loft 2>&1)"
python3 "$units" u old old.c; python3 "$units" u new new.c
cmp -s u/old.q.c u/new.q.c && echo "1. q's unit is the same in both whole builds: the control is VACUOUS" \
  || echo "1. q's unit differs between the old and new whole builds"
printf 'use q;\n\nfn main() {\n}\n' > alone_q.loft; printf 'use p;\n\nfn main() {\n}\n' > alone_p.loft
one() { tag=$1; U=$2; shift 2; rm -rf "h_$tag"; mkdir -p "h_$tag" "o_$tag"; cp "$@" "h_$tag/"
  emit env LOFT_HEADERS="$w/h_$tag" LOFT_WRITE_HEADERS="$w/o_$tag" "$L" --lib lib --native-emit "$w/$tag.c" "alone_$U.loft"
  python3 "$units" u "$tag" "$tag.c"
  n=$(diff "u/new.$U.c" "u/$tag.$U.c" | grep '^[<>]' | grep -vc 'static inline\|LOFT_HOT_INLINE')
  echo "   $tag: $U built alone, $n lines differ from its new cut (the forced-inline lines left out)"; }
echo "2. p alone against q's header from before the edit:"; one r1p p hold/q.hdr*
echo "3. the rounds:"; one r1q q o_r1p/p.hdr*; one r2p p o_r1q/q.hdr*; one r2q q o_r2p/p.hdr*
echo "4. the rounds with q's @params dropped first:"; mkdir bot; cp hold/q.hdr* bot/; sedi '/^@params /d' bot/q.hdr.keys
one b1p p bot/q.hdr*; one b1q q o_b1p/p.hdr*; one b2p p o_b1q/q.hdr*
rm -rf "$w"
