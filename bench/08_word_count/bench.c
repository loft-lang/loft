// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 8: Word frequency — 300,000 tallies into a text-keyed table — the C reference twin.
//
// One OP tallies 300,000 words drawn from a list of 18 (11 distinct) into a table keyed by
// the word, then reads two counts back.  The timed loop runs `--n` ops, the start of the walk
// through the list alternating — a different VALUE, the same work — and folds every result
// into `sink`.  The `hash` column is one canonical op's result: every lane must print the
// same one.  The table is `cref.h`'s: open addressing over FNV-1a, what a C program would use.
#include "../cref.h"

static const char *const WORDS[18] = {"the", "quick", "brown", "fox", "jumps", "over", "the", "lazy", "dog",
                                      "the", "fox",   "and",   "the", "dog",   "are",  "friends", "the", "end"};

static int64_t tally(int64_t ops, int64_t salt) {
  CrefMap freq = {0};
  for (int64_t i = 0; i < ops; i++) {
    const char *w = WORDS[(i + salt) % 18];
    *cref_map_entry(&freq, w, strlen(w)) += 1;
  }
  int64_t result = *cref_map_find(&freq, "the", 3) * 100 + *cref_map_find(&freq, "end", 3);
  cref_map_free(&freq);
  return result;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 10);
  int64_t ops = 300000;
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, tally(cref_black_box(ops), cref_black_box(r & 1)));
  int64_t us = cref_now_us() - t0;
  cref_row("word_count", n, us, ops, tally(ops, 0), sink);
  return 0;
}
