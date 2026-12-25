// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 2: Integer loop (5 million steps of a loop-carried mix) — the C reference twin.
//
// One OP is 5,000,000 steps of `acc = ((acc ^ i) + (i & 7)) & 0xFFFFFF` — loop-carried, so it
// has no closed form and cannot be vectorised: the row measures the scalar loop itself.  The
// timed loop runs `--n` ops, each on an input that differs by the repetition number — in VALUE,
// never in the amount of work — and folds every result into `sink`.  The `hash` column is one
// canonical op's result: every lane must print the same one.
#include "../cref.h"

static int64_t mix(int64_t count, int64_t salt) {
  int64_t acc = salt;
  for (int64_t i = 0; i < count; i++) acc = ((acc ^ i) + (i & 7)) & 16777215;
  return acc;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  int64_t count = 5000000;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, mix(cref_black_box(count), cref_black_box(r)));
  int64_t us = cref_now_us() - t0;
  cref_row("sum_loop", n, us, count, mix(count, 0), sink);
  return 0;
}
