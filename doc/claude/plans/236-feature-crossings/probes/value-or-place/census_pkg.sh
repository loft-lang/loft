#!/bin/bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
# @PLN236 value-or-place census (value-or-place.md § Measured by the compiler): one --check run of
# a PACKAGE's entry file with LOFT_VP_CENSUS=1; LOFT names the binary.
# `loft --check` resolves dependencies and rewrites loft.lock files, so a package of another
# project is censused on a COPY (census_copy.sh), never in its own tree (CLAUDE.md § Dogfood loop).
case "${1:-}" in -h|--help|"") echo "usage: census_pkg.sh PKGDIR ENTRY|NOENTRY [loft args]  (LOFT names the binary)"; exit 0;; esac
L=${LOFT:-target/release/loft}
[ -x "$L" ] || { echo "census: no loft binary at $L" >&2; exit 2; }
pkg="$1"; entry="$2"; shift 2
[ "$entry" = NOENTRY ] && { echo "STATUS	NOENTRY	$pkg"; exit 0; }
out=$(cd "$pkg" && LOFT_VP_CENSUS=1 LOFT_TIMEOUT=600 "$L" --check "$entry" "$@" 2>&1)
rc=$?
# LOFT_TIMEOUT bounds the run; a non-zero exit (an error, a refusal, a crash) is ERR
if [ $rc -ne 0 ] || echo "$out" | grep -q "^error\|internal compiler error"; then st=ERR; else st=OK; fi
echo "STATUS	$st	$pkg	$(echo "$out" | grep -m1 '^error\|internal compiler error' | cut -c1-120)"
echo "$out" | grep "^VPCENSUS" | sort -u | sed "s|^|$pkg	|"
