// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 3: Primes by trial division below 300,000 — the C reference twin.
//
// One OP counts the primes in `lo..limit`, each number tested by trial division up to its
// root.  The timed loop runs `--n` ops, the lower bound alternating 0 and 1 — a different
// VALUE, the same work — and folds every count into `sink`.  The `hash` column is one
// canonical op's result: every lane must print the same one.
#include "../cref.h"
#include <stdbool.h>

static bool is_prime(int64_t n) {
  if (n < 2) return false;
  if (n == 2) return true;
  if (n % 2 == 0) return false;
  for (int64_t i = 3; i * i <= n; i += 2)
    if (n % i == 0) return false;
  return true;
}

static int64_t count_primes(int64_t lo, int64_t limit) {
  int64_t count = 0;
  for (int64_t n = lo; n < limit; n++)
    if (is_prime(n)) count++;
  return count;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  int64_t limit = 300000;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, count_primes(cref_black_box(r & 1), cref_black_box(limit)));
  int64_t us = cref_now_us() - t0;
  cref_row("sieve", n, us, limit, count_primes(0, limit), sink);
  return 0;
}
