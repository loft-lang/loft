// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 9: Dot product of two vectors of 2,000,000 floats — the C reference twin.
//
// One OP is the dot product of the two vectors from an offset, rounded.  The timed loop runs
// `--n` ops, the offset alternating 0 and 1 — a different VALUE, the same work to within one
// element — and folds every result into `sink`.  The sum is taken in index order: a float sum
// is not associative, so no lane may reorder it.  The `hash` column is one canonical op's
// result: every lane must print the same one.
#include "../cref.h"
#include <math.h>

static int64_t dot(const double *xs, const double *ys, size_t size, size_t from) {
  double acc = 0.0;
  for (size_t i = from; i < size; i++) acc += xs[i] * ys[i];
  return (int64_t)round(acc);
}

// The vectors behind a pointer the optimiser cannot see through.
static const double *hide(const double *p) {
  const double *volatile v = p;
  return v;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  size_t size = 2000000;
  double *xs = malloc(size * sizeof(double));
  double *ys = malloc(size * sizeof(double));
  if (!xs || !ys) abort();
  for (size_t i = 0; i < size; i++) {
    xs[i] = (double)i / 1000.0;
    ys[i] = (double)(size - i) / 1000.0;
  }
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, dot(hide(xs), hide(ys), size, (size_t)cref_black_box(r & 1)));
  int64_t us = cref_now_us() - t0;
  cref_row("dot_product", n, us, (int64_t)size, dot(xs, ys, size, 0), sink);
  free(xs);
  free(ys);
  return 0;
}
