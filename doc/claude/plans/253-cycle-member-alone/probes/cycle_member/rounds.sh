#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN253: after an edit of one cycle member, rebuild the cycle's files ONE AT A
# TIME, each against the others' latest headers, until a round changes no `@params`/`@fact`
# line; compare each round's unit and the final facts with the whole build of the edited
# sources.  The headers start as the whole build of the unedited sources wrote them, so a fact
# the edit removed starts stale.  Prints each round's `@params` per file.
# Usage: rounds.sh LOFT [EDIT] [--bottom]   EDIT: remove (default: z's whole write goes) or add
#   --bottom drops every `@params` line of the cycle's headers before round 1: the cycle restarts
#   from "nothing proven", so the rounds can only climb to the least fixpoint; --bottom-all
#   drops every `@fact` line too; --bottom-may drops the may-facts (a write, a disturbance)
#   and keeps the must-facts (`sub_rule_pure`, `appends_only`), whose restart value is "holds".
# Needs a binary built with ../../held/place-over-parsed.patch: without it every member is
# parsed with its peers, and the rounds compare the whole cycle with itself.
case "${1:-}" in -h|--help|"") sed -n '4,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
sedi() { e=$1; shift; for f; do sed "$e" "$f" > "$f.new" && mv "$f.new" "$f"; done; }
set -e
L=$1; edit=${2:-remove}; here=$(cd "$(dirname "$0")" && pwd); w=$(mktemp -d)
export LOFT_PLACE_OVER_PARSED=1
whole_write='    a = x::Acc { items: [n], total: 100 };'
field_write='    a.total = 100;'
cp -r "$here/lib" "$here/main.loft" "$here/units.py" "$w/"; cd "$w"; mkdir hdr ref
if [ "$edit" = add ]; then
  python3 -c "import sys; p='lib/z.loft'; s=open(p).read(); open(p,'w').write(s.replace(sys.argv[1], sys.argv[2]))" "$whole_write" "$field_write"
fi
emit() { LOFT_NO_CACHE=1 LOFT_C_UNITS=1 "$@"; }
emit env LOFT_WRITE_HEADERS="$w/hdr" "$L" --lib lib --native-emit "$w/old.c" main.loft
if [ "$edit" = add ]; then from=$field_write; to=$whole_write; else from=$whole_write; to=$field_write; fi
python3 -c "import sys; p='lib/z.loft'; s=open(p).read(); assert sys.argv[1] in s; open(p,'w').write(s.replace(sys.argv[1], sys.argv[2]))" "$from" "$to"
emit env LOFT_WRITE_HEADERS="$w/ref" "$L" --lib lib --native-emit "$w/ref.c" main.loft
python3 units.py u ref ref.c
cp -r hdr cur
if [ "${3:-}" = "--bottom" ]; then sedi '/^@params /d' cur/*.hdr.keys; fi
if [ "${3:-}" = "--bottom-all" ]; then sedi '/^@params /d; /^@fact /d' cur/*.hdr.keys; fi
if [ "${3:-}" = "--bottom-may" ]; then
  sedi '/^@params /d; /^@fact [0-9]* \(disturbs\|whole_ref\|vector_writes\|walk_effects\|par_write\) /d' cur/*.hdr.keys
fi
for r in 1 2 3 4 5 6; do
  changed=0
  for U in z x y; do
    rm -rf held out; mkdir held out
    for f in cur/*; do case $(basename "$f") in "$U".hdr*) ;; *) cp "$f" held/;; esac; done
    printf 'use %s;\n\nfn main() {\n}\n' "$U" > alone.loft
    emit env LOFT_HEADERS="$w/held" LOFT_WRITE_HEADERS="$w/out" "$L" --lib lib --native-emit "$w/r.c" alone.loft
    python3 units.py u "r$r" r.c
    [ "$(grep -h '^@params\|^@fact' "out/$U.hdr.keys" | sort)" != "$(grep -h '^@params\|^@fact' "cur/$U.hdr.keys" | sort)" ] && changed=1
    cp out/"$U".hdr* cur/
    same=$(cmp -s "u/ref.$U.c" "u/r$r.$U.c" && echo "unit = new cut" || echo "unit != new cut")
    echo "round $r $U: $same; @params $(grep -h '^@params' "out/$U.hdr.keys" | tr '\n' ' ')"
  done
  [ $changed = 0 ] && break
done
for U in x y z; do
  if [ "$(grep -h '^@params\|^@fact' "ref/$U.hdr.keys" | sort)" = "$(grep -h '^@params\|^@fact' "cur/$U.hdr.keys" | sort)" ]; then
    echo "$U: final facts = the new whole build's"
  else
    echo "$U: final facts DIFFER from the new whole build's:"
    diff <(grep -h '^@params\|^@fact' "ref/$U.hdr.keys" | sort) <(grep -h '^@params\|^@fact' "cur/$U.hdr.keys" | sort) | grep '^[<>]' | sed 's/^</  new whole build:/; s/^>/  per file:       /' | head -6
  fi
done
rm -rf "$w"
