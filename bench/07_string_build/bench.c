// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 7: Building a text from 200,000 formatted pieces — the C reference twin.
//
// One OP appends `item-<i + salt>;` for every i below `count` to one growing buffer and
// answers its length.  The timed loop runs `--n` ops, the salt alternating 0 and 1 — a
// different VALUE, the same work to within a few bytes — and folds every length into `sink`.
// The `hash` column is one canonical op's result: every lane must print the same one.
#include "../cref.h"

static int64_t build(int64_t count, int64_t salt) {
  size_t cap = 64, len = 0;
  char *s = malloc(cap);
  if (!s) abort();
  for (int64_t i = 0; i < count; i++) {
    // "item-" + at most 20 digits and a sign + ";" + the terminator snprintf writes.
    if (cap - len < 32) {
      cap *= 2;
      s = realloc(s, cap);
      if (!s) abort();
    }
    len += (size_t)snprintf(s + len, cap - len, "item-%lld;", (long long)(i + salt));
  }
  free(s);
  return (int64_t)len;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 10);
  int64_t count = 200000;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, build(cref_black_box(count), cref_black_box(r & 1)));
  int64_t us = cref_now_us() - t0;
  cref_row("string_build", n, us, count, build(count, 0), sink);
  return 0;
}
