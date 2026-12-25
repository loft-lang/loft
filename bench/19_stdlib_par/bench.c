// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 19: the standard library's `par` as a program calls it — the C reference twin.
//
// Each row is the same kernel as bench.loft, parallelised the way a C author does it with
// pthreads alone: 4 workers per region, worker t taking the contiguous range
// [t*n/4, (t+1)*n/4) — the partition loft's `parallel_workers` uses — and the main thread
// joining the workers in order.  A map row has each worker write its part of one result
// array, which is in source order by construction; a reduction row sums per worker and adds
// the partial sums in worker order (integer sums, so the order cannot change the answer).
//
// loft runs its workers on a persistent pool; this twin spawns its 4 threads per region.
// That is the plain pthread split, and on `par_small` — 256 regions per op — it charges C a
// spawn per region that loft does not pay.  Same result per op; the hash column is the
// receipt.
#include "../cref.h"
#include <math.h>
#include <pthread.h>

#define THREADS 4

typedef struct {
  double px, py, vx, vy, mass;
  int64_t id;
} Body;

// One worker's share of a region: the range [lo, hi) of it, the region's own data, and the
// worker's partial sum (a reduction's result; a map leaves it 0).
typedef struct Part Part;
typedef void (*Kernel)(Part *part);
struct Part {
  int64_t lo, hi, sum;
  Kernel kernel;
  void *region;
  pthread_t thread;
};

static void *part_run(void *arg) {
  Part *part = arg;
  part->kernel(part);
  return NULL;
}

// Run `kernel` over [0, n) on THREADS workers; the partial sums added in worker order.
static int64_t par_run(int64_t n, Kernel kernel, void *region) {
  int64_t t = n < THREADS ? (n < 1 ? 1 : n) : THREADS;
  Part parts[THREADS];
  for (int64_t k = 0; k < t; k++) {
    parts[k] = (Part){.lo = k * n / t, .hi = (k + 1) * n / t, .sum = 0, .kernel = kernel, .region = region};
    if (pthread_create(&parts[k].thread, NULL, part_run, &parts[k]) != 0) abort();
  }
  int64_t sum = 0;
  for (int64_t k = 0; k < t; k++) {
    if (pthread_join(parts[k].thread, NULL) != 0) abort();
    sum += parts[k].sum;
  }
  return sum;
}

static void *xmalloc(size_t size) {
  void *p = malloc(size);
  if (!p) abort();
  return p;
}

// ── par_map_float ────────────────────────────────────────────────────────────────────
static double fkern(double x, int64_t salt) {
  double t = x + (double)salt * 0.5;
  double acc = 0.0;
  for (int i = 0; i < 24; i++) {
    t = t * 0.5 + sqrt(t + 1.0);
    acc += t;
  }
  return acc;
}

typedef struct {
  const double *xs;
  double *out;
  int64_t salt;
} MapFloat;

static void map_float_part(Part *part) {
  MapFloat *m = part->region;
  for (int64_t i = part->lo; i < part->hi; i++) m->out[i] = fkern(m->xs[i], m->salt);
}

static int64_t c_map_float(const double *xs, int64_t n, int64_t salt) {
  MapFloat m = {xs, xmalloc((size_t)n * sizeof(double)), salt};
  par_run(n, map_float_part, &m);
  int64_t acc = 0;
  for (int64_t i = 0; i < n; i++) acc += (int64_t)llround(m.out[i] * 16.0) * ((i & 3) + 1);
  free(m.out);
  return acc;
}

// ── par_records ──────────────────────────────────────────────────────────────────────
// Each product is rounded on its own before it is added: no fused multiply-add, whatever
// the target, so every lane computes the same bits.
static int64_t body_score(const Body *b, int64_t salt) {
  double x = b->px, y = b->py, e = 0.0;
  for (int i = 0; i < 16; i++) {
    double dx = b->vx * 0.01, dy = b->vy * 0.01;
    x += dx;
    y += dy;
    double xx = x * x, yy = y * y;
    double w = b->mass * sqrt(xx + yy + 1.0);
    e += w;
  }
  return (int64_t)llround(e) + b->id * 3 + salt;
}

typedef struct {
  const Body *bodies;
  int64_t *out;
  int64_t salt;
} Records;

static void records_part(Part *part) {
  Records *m = part->region;
  for (int64_t i = part->lo; i < part->hi; i++) m->out[i] = body_score(&m->bodies[i], m->salt);
}

static int64_t c_records(const Body *bodies, int64_t n, int64_t salt) {
  Records m = {bodies, xmalloc((size_t)n * sizeof(int64_t)), salt};
  par_run(n, records_part, &m);
  int64_t acc = 0;
  for (int64_t i = 0; i < n; i++) acc += m.out[i] * ((i & 3) + 1);
  free(m.out);
  return acc;
}

// ── par_reduce ───────────────────────────────────────────────────────────────────────
static int64_t mix(int64_t i, int64_t salt) {
  int64_t h = (i * 2654435761 + salt) & 2147483647;
  for (int k = 0; k < 48; k++) {
    h = (h * 1103515245 + 12345) & 2147483647;
    h ^= h >> 13;
  }
  return h & 1023;
}

static void reduce_part(Part *part) {
  int64_t salt = *(const int64_t *)part->region, sum = 0;
  for (int64_t i = part->lo; i < part->hi; i++) sum += mix(i, salt);
  part->sum = sum;
}

static int64_t c_reduce(int64_t count, int64_t salt) { return par_run(count, reduce_part, &salt); }

// ── par_text ─────────────────────────────────────────────────────────────────────────
// A formatted number is at most 25 bytes ("n" + 7 digits + ":" + 9 + "/" + 6 hex digits), so
// the result is one array of fixed-size slots, each with its length.
typedef struct {
  char text[28];
  int32_t len;
} Num;

static void fmt_num(Num *out, int64_t i, int64_t salt) {
  int64_t v = i * 37 + salt;
  double f = (double)v / 7.0;
  out->len = snprintf(out->text, sizeof out->text, "n%lld:%.2f/%llx", (long long)v, f, (unsigned long long)v);
}

typedef struct {
  Num *out;
  int64_t salt;
} Text;

static void text_part(Part *part) {
  Text *m = part->region;
  for (int64_t i = part->lo; i < part->hi; i++) fmt_num(&m->out[i], i, m->salt);
}

static int64_t c_text(int64_t count, int64_t salt) {
  Text m = {xmalloc((size_t)count * sizeof(Num)), salt};
  par_run(count, text_part, &m);
  int64_t acc = 0;
  for (int64_t i = 0; i < count; i++) {
    const Num *s = &m.out[i];
    acc += (int64_t)s->len * ((i & 3) + 1) + (unsigned char)s->text[s->len - 2];
  }
  free(m.out);
  return acc;
}

// ── par_small ────────────────────────────────────────────────────────────────────────
static int64_t tiny(int64_t x, int64_t salt) { return x * 3 + salt; }

typedef struct {
  const int64_t *vals;
  int64_t salt;
} Small;

static void small_part(Part *part) {
  Small *m = part->region;
  int64_t sum = 0;
  for (int64_t i = part->lo; i < part->hi; i++) sum += tiny(m->vals[i], m->salt);
  part->sum = sum;
}

static int64_t c_small(const int64_t *vals, int64_t n, int64_t salt) {
  int64_t acc = 0;
  for (int64_t call = 0; call < 256; call++) {
    Small m = {vals, salt + call};
    acc += par_run(n, small_part, &m) * (call + 1);
  }
  return acc;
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
  int64_t n = cref_arg_n(argc, argv, 20);
  enum { XS = 200000, BODIES = 100000, VALS = 64 };
  double *xs = xmalloc(XS * sizeof *xs);
  for (int64_t i = 0; i < XS; i++) xs[i] = (double)(i % 1000) * 0.125;
  Body *bodies = xmalloc(BODIES * sizeof *bodies);
  for (int64_t i = 0; i < BODIES; i++)
    bodies[i] = (Body){(double)(i % 97) * 1.5,       (double)(i % 89) * 0.75,  (double)((i * 7) % 13 - 6),
                       (double)((i * 11) % 17 - 8), 1.0 + (double)(i % 5),    i};
  int64_t vals[VALS];
  for (int64_t i = 0; i < VALS; i++) vals[i] = i * 5 + 1;
  cref_header();
  int64_t sink = c_small(vals, VALS, 0);

  TIMED("par_map_float", XS, c_map_float(xs, cref_black_box(XS), r & 1), c_map_float(xs, XS, 0));
  TIMED("par_records", BODIES, c_records(bodies, cref_black_box(BODIES), r & 1), c_records(bodies, BODIES, 0));
  TIMED("par_reduce", 200000, c_reduce(cref_black_box(200000), r & 1), c_reduce(200000, 0));
  TIMED("par_text", 100000, c_text(cref_black_box(100000), r & 1), c_text(100000, 0));
  TIMED("par_small", 256, c_small(vals, cref_black_box(VALS), r & 1), c_small(vals, VALS, 0));

  cref_time_line(0, sink);
  free(xs);
  free(bodies);
  return 0;
}
