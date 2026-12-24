// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// What every C reference twin (`bench/*/bench.c`) shares: the `--n` argument, the clock, the
// optimisation barrier, the row every lane prints (bench/README.md), and a text-keyed table.
// A twin is the program a C programmer would write for the op, built by the compiler and
// flags of the loft lane (`cc -std=c11 -O3`), so a ratio against it measures loft's C and
// nothing else (@PLN254 R5).  It prints the hash its lane must agree on.
#ifndef LOFT_BENCH_CREF_H
#define LOFT_BENCH_CREF_H

#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#if defined(__GNUC__) || defined(__clang__)
#define CREF_UNUSED __attribute__((unused))
#else
#define CREF_UNUSED
#endif

// `--n N`: how many ops the timed loop runs (the harness calibrates it per lane); at least 2.
CREF_UNUSED static int64_t cref_arg_n(int argc, char **argv, int64_t dflt) {
  int64_t n = dflt;
  for (int i = 1; i + 1 < argc; i++) {
    if (strcmp(argv[i], "--n") == 0) {
      char *end;
      long long v = strtoll(argv[i + 1], &end, 10);
      if (end != argv[i + 1] && *end == '\0') n = v;
      i++;
    }
  }
  return n < 2 ? 2 : n;
}

// Microseconds on a clock that does not step.
CREF_UNUSED static int64_t cref_now_us(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (int64_t)t.tv_sec * 1000000 + t.tv_nsec / 1000;
}

// A value the optimiser may not see through: read back from a volatile.
CREF_UNUSED static int64_t cref_black_box(int64_t v) {
  volatile int64_t x = v;
  return x;
}
CREF_UNUSED static double cref_black_box_f(double v) {
  volatile double x = v;
  return x;
}

// The sink folds every op's result, wrapping: signed overflow is undefined in C.
CREF_UNUSED static int64_t cref_wrapping_add(int64_t a, int64_t b) {
  return (int64_t)((uint64_t)a + (uint64_t)b);
}
CREF_UNUSED static int64_t cref_wrapping_mul(int64_t a, int64_t b) {
  return (int64_t)((uint64_t)a * (uint64_t)b);
}

// The table's header, once, then one row per measured routine.
CREF_UNUSED static void cref_header(void) {
  printf("routine\titers\tus\tns_op\tpx\tns_px\thash\n");
}
CREF_UNUSED static void cref_row_line(const char *name, int64_t iters, int64_t us, int64_t items, int64_t result) {
  printf("%s\t%lld\t%lld\t%lld\t%lld\t%.3f\t%llx\n", name, (long long)iters, (long long)us,
         (long long)(us * 1000 / iters), (long long)items,
         (double)(us * 1000) / (double)(iters * items), (unsigned long long)result);
}
CREF_UNUSED static void cref_time_line(int64_t us, int64_t sink) {
  printf("time: %lldms sink=%lld\n", (long long)(us / 1000), (long long)cref_black_box(sink));
}
// A program with one routine: header, row, time.
CREF_UNUSED static void cref_row(const char *name, int64_t iters, int64_t us, int64_t items, int64_t result,
                                 int64_t sink) {
  cref_header();
  cref_row_line(name, iters, us, items, result);
  cref_time_line(us, sink);
}

// A text-keyed table of 64-bit values: open addressing, linear probing, FNV-1a, grown at 7/8.
// Keys are borrowed: the caller keeps them alive for the table's life.
typedef struct {
  const char *key;
  size_t len;
  int64_t value;
} CrefSlot;
typedef struct {
  CrefSlot *slots;
  size_t cap, count;
} CrefMap;

CREF_UNUSED static uint64_t cref_fnv1a(const char *s, size_t len) {
  uint64_t h = 1469598103934665603ULL;
  for (size_t i = 0; i < len; i++) {
    h ^= (unsigned char)s[i];
    h *= 1099511628211ULL;
  }
  return h;
}
CREF_UNUSED static int64_t *cref_map_entry(CrefMap *m, const char *key, size_t len);
CREF_UNUSED static void cref_map_grow(CrefMap *m) {
  CrefMap old = *m;
  m->cap = old.cap ? old.cap * 2 : 16;
  m->count = 0;
  m->slots = calloc(m->cap, sizeof(CrefSlot));
  if (!m->slots) abort();
  for (size_t i = 0; i < old.cap; i++)
    if (old.slots[i].key) *cref_map_entry(m, old.slots[i].key, old.slots[i].len) = old.slots[i].value;
  free(old.slots);
}
// The value slot for `key`, made (0) when the key is new.
CREF_UNUSED static int64_t *cref_map_entry(CrefMap *m, const char *key, size_t len) {
  if (m->count * 8 >= m->cap * 7) cref_map_grow(m);
  size_t i = cref_fnv1a(key, len) & (m->cap - 1);
  for (;;) {
    CrefSlot *s = &m->slots[i];
    if (!s->key) {
      s->key = key;
      s->len = len;
      s->value = 0;
      m->count++;
      return &s->value;
    }
    if (s->len == len && memcmp(s->key, key, len) == 0) return &s->value;
    i = (i + 1) & (m->cap - 1);
  }
}
// The value slot for `key`, or NULL when the table does not hold it.
CREF_UNUSED static int64_t *cref_map_find(const CrefMap *m, const char *key, size_t len) {
  if (!m->cap) return NULL;
  size_t i = cref_fnv1a(key, len) & (m->cap - 1);
  for (;;) {
    CrefSlot *s = &m->slots[i];
    if (!s->key) return NULL;
    if (s->len == len && memcmp(s->key, key, len) == 0) return &s->value;
    i = (i + 1) & (m->cap - 1);
  }
}
CREF_UNUSED static void cref_map_free(CrefMap *m) {
  free(m->slots);
  m->slots = NULL;
  m->cap = m->count = 0;
}

#endif
