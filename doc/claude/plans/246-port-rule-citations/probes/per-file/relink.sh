#!/bin/bash
# relink.sh <dir> <libunit.c> : link placed main with given lib unit
[ "${1:-}" != --help ] || { sed -n 2p "$0"; exit 0; }
cd "$1"; D=$(grep -o '\b[nt]_[a-z_0-9]*_m[0-9a-f]\{8\}\b' u_main.c | sort -u | grep -v '^n_main' | sed 's/\(\(.*\)_m[0-9a-f]\{8\}\)$/-D\1=\2/')
cc -O1 -w -o relinked.bin $D u_main.c u_rt.c u_shared.c "$2" -lm -lpthread 2>&1 | tail -5 && ./relinked.bin; echo " rc $?"
