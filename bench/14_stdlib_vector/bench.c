// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 14: VECTORS and RECORDS — the C reference twin.
//
// Each routine is what a C author writes for the same job with libc alone: a growable array
// that doubles through `realloc` for the appends, one `malloc` where the size is known,
// plain loops for reads and writes, `memcpy` for a copy, `memmove` to close the gap a removed
// first element leaves, an array of row pointers for the grid, and an array of plain structs
// for the records.  Same inputs, same results per op as bench.loft.
#include "../cref.h"
#include <math.h>

typedef struct {
  double x, y;
  int64_t id;
} P;

static void *xmalloc(size_t size) {
  void *p = malloc(size);
  if (!p) abort();
  return p;
}

// Room for one more element of `size` bytes in a growable array.
static void *grow(void *data, size_t count, size_t *cap, size_t size) {
  if (count < *cap) return data;
  *cap = *cap ? *cap * 2 : 8;
  data = realloc(data, *cap * size);
  if (!data) abort();
  return data;
}

static int64_t *make_ints(int64_t count, int64_t salt) {
  int64_t *v = xmalloc((size_t)count * sizeof *v);
  for (int64_t i = 0; i < count; i++) v[i] = (i * 7919 + salt) % 100003;
  return v;
}

static P *make_points(int64_t count, int64_t salt) {
  P *v = xmalloc((size_t)count * sizeof *v);
  for (int64_t i = 0; i < count; i++) v[i] = (P){(double)(i % 97) * 0.5, (double)((i + salt) % 13), i};
  return v;
}

static int64_t v_push(int64_t count, int64_t salt) {
  int64_t *v = NULL;
  size_t len = 0, cap = 0;
  for (int64_t i = 0; i < count; i++) {
    v = grow(v, len, &cap, sizeof *v);
    v[len++] = i * 3 + salt;
  }
  int64_t res = v[count / 2] + (int64_t)len;
  free(v);
  return res;
}

static int64_t v_comprehend(int64_t count, int64_t salt) {
  int64_t *v = xmalloc((size_t)count * sizeof *v);
  for (int64_t i = 0; i < count; i++) v[i] = i * i + salt;
  int64_t res = v[count - 1] + count;
  free(v);
  return res;
}

static int64_t v_read(const int64_t *v, size_t len) {
  int64_t acc = 0;
  for (size_t i = 0; i < len; i++) acc = ((acc ^ v[i]) + (v[i] & 7)) & 16777215;
  return acc;
}

static int64_t v_sum(const int64_t *v, size_t len) {
  int64_t acc = 0;
  for (size_t i = 0; i < len; i++) acc += v[i];
  return acc;
}

static int64_t v_minmax(const int64_t *v, size_t len) {
  if (len == 0) return 0;
  int64_t hi = v[0], lo = v[0];
  for (size_t i = 1; i < len; i++)
    if (v[i] > hi) hi = v[i];
  for (size_t i = 1; i < len; i++)
    if (v[i] < lo) lo = v[i];
  return hi - lo;
}

// `single` element writes from another vector's elements (`s_scale` in bench.loft).
static int64_t s_scale(const float *src, float *dst, size_t len, int64_t salt) {
  float k = (float)salt;
  for (size_t i = 0; i < len; i++) dst[i] = src[i] * 0.5f + k;
  return (int64_t)(dst[len / 2] * 8.0f) + (int64_t)(dst[len - 1] * 8.0f);
}

static int64_t v_write(int64_t *v, size_t len, int64_t salt) {
  for (size_t i = 0; i < len; i++) v[i] = ((int64_t)i * 7 + salt) & 1023;
  return v[len / 2] + v[len - 1];
}

static int64_t v_copy(const int64_t *v, size_t len, int64_t salt) {
  int64_t *w = xmalloc(len * sizeof *w);
  memcpy(w, v, len * sizeof *w);
  w[0] = salt;
  int64_t res = (int64_t)len + w[0] + w[len - 1];
  free(w);
  return res;
}

static int64_t v_drain(int64_t count, int64_t salt) {
  int64_t *v = xmalloc((size_t)count * sizeof *v);
  size_t len = (size_t)count;
  for (int64_t i = 0; i < count; i++) v[i] = i + salt;
  int64_t acc = 0;
  for (int64_t i = 0; i < count; i++) {
    acc += v[0];
    len--;
    memmove(v, v + 1, len * sizeof *v);
  }
  free(v);
  return acc + (int64_t)len;
}

// A vector of vectors: each row its own allocation.
static int64_t v_grid(int64_t side, int64_t salt) {
  int64_t **g = xmalloc((size_t)side * sizeof *g);
  for (int64_t y = 0; y < side; y++) {
    g[y] = xmalloc((size_t)side * sizeof **g);
    for (int64_t x = 0; x < side; x++) g[y][x] = x * y + salt;
  }
  int64_t acc = 0;
  for (int64_t d = 0; d < side; d++) acc += g[d][d];
  for (int64_t y = 0; y < side; y++) free(g[y]);
  free(g);
  return acc;
}

static int64_t r_build(int64_t count, int64_t salt) {
  P *v = NULL;
  size_t len = 0, cap = 0;
  for (int64_t i = 0; i < count; i++) {
    v = grow(v, len, &cap, sizeof *v);
    v[len++] = (P){(double)i * 0.5, (double)salt, i};
  }
  int64_t res = (int64_t)len + v[count - 1].id + (int64_t)llround(v[count / 2].x + v[1].y);
  free(v);
  return res;
}

static int64_t r_walk(const P *v, size_t len) {
  double acc = 0.0;
  for (size_t i = 0; i < len; i++) acc += v[i].x * v[i].y + (double)v[i].id;
  return (int64_t)llround(acc);
}

static int64_t r_update(P *v, size_t len, int64_t salt) {
  for (size_t i = 0; i < len; i++) v[i].x = v[i].y + (double)((int64_t)i + salt);
  return (int64_t)llround(v[len / 2].x + v[len - 1].x);
}

// Time `n` ops of OP, which sees the repetition number `r`, fold them into the sink and
// print the routine's row with the canonical op's result.
#define TIMED(NAME, ITEMS, OP, CANON)                          \
  do {                                                         \
    int64_t t0_ = cref_now_us(), s_ = 0;                       \
    for (int64_t i_ = 0; i_ < n; i_++) {                       \
      int64_t r = cref_black_box(i_);                          \
      s_ = cref_wrapping_add(s_, (OP));                        \
    }                                                          \
    int64_t us_ = cref_now_us() - t0_;                         \
    sink = cref_wrapping_add(sink, s_);                        \
    cref_row_line(NAME, n, us_, ITEMS, CANON);                 \
  } while (0)

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 100);
  const int64_t count = 20000;
  const size_t len = (size_t)count;
  int64_t *ints[2] = {make_ints(count, 0), make_ints(count, 1)};
  int64_t *work = make_ints(count, 0);
  P *points[2] = {make_points(count, 0), make_points(count, 1)};
  P *pw = make_points(count, 0);
  float *sa = xmalloc(len * sizeof *sa);
  for (int64_t i = 0; i < count; i++) sa[i] = (float)((i * 7919) % 1024);
  float *sw = calloc(len, sizeof *sw);
  if (!sw) abort();
  cref_header();
  int64_t sink = 0;

  TIMED("push", count, v_push(cref_black_box(count), r & 1), v_push(count, 0));
  TIMED("comprehension", count, v_comprehend(cref_black_box(count), r & 1), v_comprehend(count, 0));
  TIMED("index_read", count, v_read(ints[r & 1], len), v_read(ints[0], len));
  TIMED("sum", count, v_sum(ints[r & 1], len), v_sum(ints[0], len));
  TIMED("min_max_of", count, v_minmax(ints[r & 1], len), v_minmax(ints[0], len));
  TIMED("index_write", count, v_write(work, len, r & 1), v_write(work, len, 0));
  TIMED("copy", count, v_copy(ints[0], len, r & 1), v_copy(ints[0], len, 0));
  TIMED("remove_front", 1024, v_drain(cref_black_box(1024), r & 1), v_drain(1024, 0));
  TIMED("grid", 128 * 128, v_grid(cref_black_box(128), r & 1), v_grid(128, 0));
  TIMED("record_append", count, r_build(cref_black_box(count), r & 1), r_build(count, 0));
  TIMED("record_walk", count, r_walk(points[r & 1], len), r_walk(points[0], len));
  TIMED("record_update", count, r_update(pw, len, r & 1), r_update(pw, len, 0));
  TIMED("single_scale", count, s_scale(sa, sw, len, r & 1), s_scale(sa, sw, len, 0));

  cref_time_line(0, sink);
  free(ints[0]);
  free(ints[1]);
  free(work);
  free(points[0]);
  free(points[1]);
  free(pw);
  free(sa);
  free(sw);
  return 0;
}
