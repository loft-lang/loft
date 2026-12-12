#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 value-or-place census (value-or-place.md § Measured by the compiler): one --check run of
# ONE program with LOFT_VP_CENSUS=1 (src/vp_census.rs, the kinds in its header); LOFT names the
# binary.  Prints "STATUS OK|ERR <file>", then each census line prefixed with the file.
case "${1:-}" in -h|--help|"") echo "usage: census_run.sh FILE [loft args]  (LOFT names the binary)"; exit 0;; esac
L=${LOFT:-target/release/loft}
[ -x "$L" ] || { echo "census: no loft binary at $L" >&2; exit 2; }
f="$1"; shift
out=$(cd "$(dirname "$f")" && LOFT_VP_CENSUS=1 LOFT_TIMEOUT=30 "$L" --check "$(basename "$f")" "$@" 2>&1)
rc=$?
# LOFT_TIMEOUT bounds the run; a non-zero exit (an error, a refusal, a crash) is ERR
if [ $rc -ne 0 ] || echo "$out" | grep -q "^error\|internal compiler error"; then st=ERR; else st=OK; fi
echo "STATUS	$st	$f"
echo "$out" | grep "^VPCENSUS" | sort -u | sed "s|^|$f	|"
