// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 1: Fibonacci (recursive) — the C reference twin.
//
// One OP is `fib(30)` or `fib(31)`, alternating.  The timed loop runs `--n` ops, each on an
// input that differs by the repetition number — in VALUE, never in the amount of work — so no
// optimiser can hoist or collapse the kernel across repetitions, and folds every result into
// `sink`.  The `hash` column is one canonical op's result: every lane must print the same one.
#include "../cref.h"

static int64_t fib(int64_t n) { return n <= 1 ? n : fib(n - 1) + fib(n - 2); }

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, fib(cref_black_box(30 + (r & 1))));
  int64_t us = cref_now_us() - t0;
  cref_row("fibonacci", n, us, 1, fib(30), sink);
  return 0;
}
