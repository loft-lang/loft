#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 value-or-place census (value-or-place.md § Measured by the compiler): one --check run
# with LOFT_VP_CENSUS=1 on a build carrying vp_census.patch; LOFT names the binary.
# one file: compile-check with the census on; prints "OK|ERR <file>" and the census lines
case "$1" in -h|--help) echo "usage: census_run.sh <file.loft> [loft args]: one --check run of a file with LOFT_VP_CENSUS=1"; exit 0 ;; esac
L=${LOFT:-target/release/loft}
f="$1"; shift
out=$(cd "$(dirname "$f")" && LOFT_VP_CENSUS=1 LOFT_TIMEOUT=30 timeout 40 $L --check "$(basename "$f")" "$@" 2>&1)
rc=$?
if echo "$out" | grep -q "^error"; then st=ERR; else st=OK; fi
echo "STATUS	$st	$f"
echo "$out" | grep "^VPCENSUS" | sort -u | sed "s|^|$f	|"
echo "$out" | grep -c "slow-reference-parameter" | sed "s|^|$f	SLOWREF	|"
echo "$out" | grep "has & but is never modified" | sed "s|^|$f	NEVERMOD	|"
