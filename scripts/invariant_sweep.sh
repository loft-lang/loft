#!/usr/bin/env bash
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
#
# Run the interpreter's tests with one of loft's own checks switched on.  `miri.yml` runs each on
# a pull request and at night, `ready-round.yml` on `integration-ready`; `miri.yml` says beside
# each job what it finds.
#
#   scripts/invariant_sweep.sh poison-claim   # a claimed slot read before it is written
#   scripts/invariant_sweep.sh verify-stack   # a frame slot nobody wrote, mistyped, or stale
#   scripts/invariant_sweep.sh debug-asserts  # loft's internal `debug_assert!`s
set -euo pipefail
interpreter="--lib --test issues --test wrap --test strings --test frame_vars"
case "${1:-}" in
  poison-claim)
    # shellcheck disable=SC2086 # the flags are words
    LOFT_POISON_CLAIM=1 exec cargo nextest run --profile ci --release $interpreter \
      --test native --test par_nested --test text_buffer_ledger --test leak --test entry_signature \
      --test callee_disturb -E 'not test(library_suite)' ;;
  verify-stack)
    # shellcheck disable=SC2086
    LOFT_VERIFY_STACK=1 exec cargo nextest run --profile ci --release $interpreter \
      -E 'not test(library_suite)' ;;
  debug-asserts)
    # shellcheck disable=SC2086
    RUSTFLAGS='-C debug-assertions=on' LOFT_STORE_GUARD=1 exec cargo test --release --no-fail-fast \
      $interpreter -- --skip library_suite ;;
  *) sed -n '5,11p' "$0" | sed 's/^# \{0,1\}//'; [ "${1:-}" = --help ] || exit 2 ;;
esac
