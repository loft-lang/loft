#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# Run the tests of one CI leg, as `ci.yml` and the checks on `integration-ready` (`ready-checks.yml`) do.
#
#   scripts/ci_test_leg.sh <event> "<cargo target flags>"
#
# <event> is the GitHub event, which chooses the exclusions (`scripts/ci_test_filter.py`);
# `pull_request` is the set of a change.  The flags are the binaries the leg built, so the build
# and the run select one set; `--all-targets` runs every binary.
#
# Every run drains the whole set: fail-fast surfaces at most ONE break per shard per run, so a
# change with several breaks is fixed one push at a time while the rest sit unrun behind the first.
#
# Two passes, as `make ci` runs them: the main pass without the starvation victims (the
# rustc-storm makers run wide in the `ci` profile), then the victims ALONE in `ci-victims`, after
# every storm has ended.  On a leg that holds none of them that pass selects nothing.  Its junit
# lands in target/nextest/ci-victims/, so the main pass's report stays as it is.
set -uo pipefail
if [ "${1:-}" = --help ]; then sed -n '5,8p' "$0"; exit 0; fi

filter="$(python3 scripts/ci_test_filter.py "$1")" || exit 2
victims="$(python3 scripts/ci_test_filter.py victims)" || exit 2
targets=${2:-}
[ "$targets" = "--all-targets" ] && targets=""
echo "nextest filter: $filter (--no-fail-fast)"
echo "nextest targets: ${targets:-(all)}"
rc=0
# shellcheck disable=SC2086 # the flags are words
cargo nextest run --profile ci --no-fail-fast $targets -E "($filter) - ($victims)" || rc=$?
# shellcheck disable=SC2086
cargo nextest run --profile ci-victims --no-fail-fast --no-tests=pass $targets -E "($filter) & ($victims)" || rc=$((rc + $?))
exit "$rc"
