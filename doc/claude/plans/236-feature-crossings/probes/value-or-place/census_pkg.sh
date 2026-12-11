#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 value-or-place census (value-or-place.md § Measured by the compiler): one --check run
# with LOFT_VP_CENSUS=1 on a build carrying vp_census.patch; LOFT names the binary.
case "$1" in -h|--help) echo "usage: census_pkg.sh <package dir> <entry|NOENTRY> [loft args]: one --check run of a package with LOFT_VP_CENSUS=1"; exit 0 ;; esac
L=${LOFT:-target/release/loft}
pkg="$1"; entry="$2"; shift 2
[ "$entry" = NOENTRY ] && { echo "STATUS	NOENTRY	$pkg"; exit 0; }
out=$(cd "$pkg" && LOFT_VP_CENSUS=1 LOFT_TIMEOUT=600 timeout 660 $L --check "$entry" "$@" 2>&1)
if echo "$out" | grep -q "^error"; then st=ERR; else st=OK; fi
echo "STATUS	$st	$pkg	$(echo "$out" | grep -m1 '^error' | cut -c1-120)"
echo "$out" | grep "^VPCENSUS" | sort -u | sed "s|^|$pkg	|"
echo "$out" | grep -A2 "slow-reference-parameter" | grep -- "-->" | sort -u | sed "s|^|$pkg	SLOWREF	|"
