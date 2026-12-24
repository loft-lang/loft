// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 11: A parallel map — Newton's square root of 100,000 inputs on 4 threads — the C
// reference twin.
//
// One OP splits the inputs over 4 threads, each filling its part of the result, then sums the
// results in index order (a float sum is not associative, so the order is fixed) and rounds.
// Every op is the same pass: the cost measured is the threads' start, the work and the join.
// The `hash` column is one pass's result: every lane must print the same one.
#include "../cref.h"
#include <math.h>
#include <pthread.h>

#define WORKERS 4

static double newton_sqrt(double x) {
  double g = x / 2.0;
  for (int i = 0; i < 50; i++) g = (g + x / g) / 2.0;
  return g;
}

typedef struct {
  int64_t lo, hi;
  double *out;
} Chunk;

static void *chunk(void *arg) {
  Chunk *c = arg;
  for (int64_t i = c->lo; i < c->hi; i++) c->out[i] = newton_sqrt((double)(i + 1));
  return NULL;
}

static int64_t pass(int64_t count) {
  double *out = malloc((size_t)count * sizeof(double));
  if (!out) abort();
  pthread_t threads[WORKERS];
  Chunk chunks[WORKERS];
  int64_t part = count / WORKERS;
  for (int t = 0; t < WORKERS; t++) {
    chunks[t].lo = t * part;
    chunks[t].hi = t == WORKERS - 1 ? count : chunks[t].lo + part;
    chunks[t].out = out;
    if (pthread_create(&threads[t], NULL, chunk, &chunks[t]) != 0) abort();
  }
  for (int t = 0; t < WORKERS; t++) pthread_join(threads[t], NULL);
  double sum = 0.0;
  for (int64_t i = 0; i < count; i++) sum += out[i];
  free(out);
  return (int64_t)round(sum);
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  int64_t count = 100000;
  int64_t warm = pass(count);
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, pass(cref_black_box(count)));
  int64_t us = cref_now_us() - t0;
  cref_row("par", n, us, count, warm, sink);
  return 0;
}
