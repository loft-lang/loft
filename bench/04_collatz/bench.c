// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 4: Collatz — the longest chain below 200,000 — the C reference twin.
//
// One OP finds the start in `lo..limit` with the longest Collatz chain.  The timed loop runs
// `--n` ops, the lower bound alternating 1 and 2 — a different VALUE, the same work to within
// one chain — and folds every result into `sink`.  The `hash` column is one canonical op's
// result: every lane must print the same one.
#include "../cref.h"

static int64_t collatz_len(int64_t start) {
  int64_t cur = start, steps = 1;
  while (cur != 1) {
    if (cur % 2 == 0) cur /= 2;
    else cur = 3 * cur + 1;
    steps++;
  }
  return steps;
}

static int64_t longest(int64_t lo, int64_t limit) {
  int64_t max_steps = 0, max_n = 0;
  for (int64_t i = lo; i < limit; i++) {
    int64_t s = collatz_len(i);
    if (s > max_steps) {
      max_steps = s;
      max_n = i;
    }
  }
  return max_n * 1000 + max_steps;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 10);
  int64_t limit = 200000;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, longest(cref_black_box(1 + (r & 1)), cref_black_box(limit)));
  int64_t us = cref_now_us() - t0;
  cref_row("collatz", n, us, limit, longest(1, limit), sink);
  return 0;
}
