// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 10: Insertion sort of 3,000 integers — the C reference twin.
//
// One OP fills an array from a linear congruence, sorts it by insertion, checks the order and
// answers the sum of the first, last and middle elements.  The timed loop runs `--n` ops, the
// salt alternating 0 and 1 — a different VALUE, the same work to within a few moves — and
// folds every result into `sink`.  The `hash` column is one canonical op's result: every lane
// must print the same one.
#include "../cref.h"

static void insertion_sort(int64_t *arr, size_t len) {
  for (size_t i = 1; i < len; i++) {
    int64_t key = arr[i];
    size_t j = i;
    while (j > 0 && arr[j - 1] > key) {
      arr[j] = arr[j - 1];
      j--;
    }
    arr[j] = key;
  }
}

static int64_t sorted_sum(int64_t total, int64_t salt) {
  size_t t = (size_t)total;
  int64_t *data = malloc(t * sizeof(int64_t));
  if (!data) abort();
  for (int64_t i = 0; i < total; i++) data[i] = (i * 31337 + 17 + salt) % 100000;
  insertion_sort(data, t);
  int64_t result = data[0] + data[t - 1] + data[t / 2];
  for (size_t i = 1; i < t; i++)
    if (data[i] < data[i - 1]) result = -1;
  free(data);
  return result;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  int64_t total = 3000;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, sorted_sum(cref_black_box(total), cref_black_box(r & 1)));
  int64_t us = cref_now_us() - t0;
  cref_row("sort", n, us, total, sorted_sum(total, 0), sink);
  return 0;
}
