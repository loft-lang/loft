#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# tab.sh NAME...: in WORK, run each build twice and print the least instructions per row beside the first's.
# NAME is NAME.bin or NAME/prog, built after tick.py.
[ "$1" = --help ] && { sed -n 4,5p "$0"; exit 0; }
cd "$WORK" || exit 1
l=; r="routine"
for b in "$@"; do x=$b/prog; [ -x $x ] || x=$b.bin; ./$x > r.$b; ./$x > r2.$b; paste r.$b r2.$b | awk -F'\t' 'NR>1&&NF>6{m=($3<$10)?$3:$10; print $1"\t"m}' > c.$b; l="$l c.$b"; r="$r $b"; done
echo $r; paste $l | awk -F'\t' '{printf "%-15s %8d", $1, $2; t[2]+=$2; for(i=4;i<=NF;i+=2){printf " %8d %+6.1f%%", $i, ($i/$2-1)*100; t[i]+=$i} print ""} END{printf "%-15s %8d","sum",t[2]; for(i=4;i<=NF;i+=2)printf " %8d %+6.1f%%", t[i],(t[i]/t[2]-1)*100; print ""}'
