// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 6: Newton's square root, 50 steps, for 100,000 inputs — the C reference twin.
//
// One OP sums the roots of `1 + salt ..= calls + salt` and rounds the sum.  The timed loop
// runs `--n` ops, the salt alternating 0 and 1 — a different VALUE, the same work — and folds
// every result into `sink`.  The `hash` column is one canonical op's result: every lane must
// print the same one.
#include "../cref.h"
#include <math.h>

static double newton_sqrt(double x) {
  double guess = x / 2.0;
  for (int i = 0; i < 50; i++) guess = (guess + x / guess) / 2.0;
  return guess;
}

static int64_t roots(int64_t calls, int64_t salt) {
  double acc = 0.0;
  for (int64_t j = 0; j < calls; j++) acc += newton_sqrt((double)(j + 1 + salt));
  return (int64_t)round(acc);
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 10);
  int64_t calls = 100000;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, roots(cref_black_box(calls), cref_black_box(r & 1)));
  int64_t us = cref_now_us() - t0;
  cref_row("newton_sqrt", n, us, calls, roots(calls, 0), sink);
  return 0;
}
