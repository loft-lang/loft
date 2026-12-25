// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 5: Mandelbrot on a 200x200 grid, 256 iterations at most — the C reference twin.
//
// One OP is the escape count of every point of the grid, summed.  The timed loop runs `--n`
// ops, the grid nudged by 1e-7 on odd repetitions — a different VALUE, the same work to within
// a few iterations — and folds every sum into `sink`.  The `hash` column is one canonical op's
// result: every lane must print the same one.
#include "../cref.h"

static int64_t mandelbrot(double cx, double cy) {
  double zx = 0.0, zy = 0.0;
  for (int64_t i = 0; i < 256; i++) {
    if (zx * zx + zy * zy > 4.0) return i;
    double tmp = zx * zx - zy * zy + cx;
    zy = 2.0 * zx * zy + cy;
    zx = tmp;
  }
  return 256;
}

static int64_t grid(int64_t size, double nudge) {
  int64_t total = 0;
  for (int64_t y = 0; y < size; y++) {
    for (int64_t x = 0; x < size; x++) {
      double cx = ((double)x / (double)size) * 3.5 - 2.5 + nudge;
      double cy = ((double)y / (double)size) * 2.0 - 1.0;
      total += mandelbrot(cx, cy);
    }
  }
  return total;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  int64_t size = 200;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, grid(cref_black_box(size), cref_black_box_f((double)(r & 1) * 0.0000001)));
  int64_t us = cref_now_us() - t0;
  cref_row("mandelbrot", n, us, size * size, grid(size, 0.0), sink);
  return 0;
}
