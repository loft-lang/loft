#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# walk_census.sh LABEL FILE... — how many vector and slice walks a program REGISTERS in the
# walk table, against all of them: the IR of each file is read twice, as compiled and with
# LOFT_NO_WALK_PLAIN=1 (every walk registered), and `OpWalkBegin(` is counted in both.
# A file that imports the rest of a program counts the whole program.  LOFT names the binary.
case "${1:-}" in -h|--help) sed -n '4,7p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
L=${LOFT:-loft}; label=$1; shift; reg=0; all=0; files=0; fail=0
ulimit -v 6000000
for f in "$@"; do
  a=$(LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 LOFT_MEMORY_LIMIT=1G $L introspect "$f" 2>/dev/null); rc=$?
  if [ $rc -ne 0 ] || [ -z "$a" ]; then fail=$((fail+1)); continue; fi
  b=$(LOFT_NO_WALK_PLAIN=1 LOFT_NO_CACHE=1 LOFT_TIMEOUT=120 LOFT_MEMORY_LIMIT=1G $L introspect "$f" 2>/dev/null)
  r=$(printf '%s\n' "$a" | grep -v '^ *[0-9]*\[' | grep -c 'OpWalkBegin(')
  t=$(printf '%s\n' "$b" | grep -v '^ *[0-9]*\[' | grep -c 'OpWalkBegin(')
  [ "$t" -gt 0 ] && echo "  $r/$t $(basename "$f")"
  reg=$((reg+r)); all=$((all+t)); files=$((files+1))
done
echo "$label: files=$files failed=$fail registered=$reg of walks=$all"
