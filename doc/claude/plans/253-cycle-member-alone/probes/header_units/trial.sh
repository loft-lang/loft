#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# trial.sh: with LOFT (a release build), WORK (an empty directory) and the repository as the working
# directory, make every variant of the header trial and print the instructions of each row.  About four minutes.
[ "$1" = --help ] && { sed -n 4,5p "$0"; exit 0; }
set -e
P=$(cd "$(dirname "$0")" && pwd)
cp bench/18_consumer_crawler/bench.loft "$WORK"/
emit() { o=$1; shift; env "$@" "$LOFT" --path "$PWD" --ship --native-emit "$WORK/$o.c" "$WORK/bench.loft" > /dev/null 2>&1; }
OFF="LOFT_NO_INLINE_LEAF=1 LOFT_NO_WRAPPER_INLINE=1 LOFT_NO_INLINE_READER=1 LOFT_NO_GEN_INLINE=1 LOFT_NO_INLINE_APPENDER=1"
emit one A=1; emit noreader LOFT_NO_INLINE_READER=1
emit nocopy $OFF; emit nocopy_notwin $OFF LOFT_NO_CALLEE_INPUTS=1
cd "$WORK"
python3 "$P/hand.py"
python3 "$P/tick.py" one.c noreader.c nocopy.c nocopy_notwin.c h_both.c
F="-std=c11 -O3 -w -pthread"
for v in one noreader; do gcc $F $v.c -o $v.bin -lm -ldl; done
units() { # UNIT DIR full|bare LIMIT [flag]
  python3 "$P/cut.py" "$1.c" "$2" "$3" "$4" > "$2.txt"
  ( cd "$2"; for u in std grid heap read main; do
      d=-DLOFT_SPLIT_USE; [ $u = main ] && d=-DLOFT_SPLIT_OWN; gcc $F $5 $d -c $u.c -o $u.o; done
    gcc $F $5 std.o grid.o heap.o read.o main.o -o prog -lm -ldl )
}
units nocopy split60 full 60; units nocopy split60lto full 60 -flto; units nocopy split90 full 90
units nocopy control bare 60; units nocopy_notwin control2 bare 60
units h_both both full 90; units h_both bothlto full 90 -flto
bash "$P/tab.sh" one noreader split60 split60lto split90 both bothlto control control2
for b in both bothlto split60 split90 control control2 noreader; do
  cmp <(cut -f1,7 r.one) <(cut -f1,7 r.$b) || echo "$b ANSWERS OTHERWISE"
done
