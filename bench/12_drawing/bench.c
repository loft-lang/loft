// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 12: drawing — the C reference twin.
//
// The same two rows (`hash`, `lock`) as bench.loft, in plain C: the drawing library's seeded
// noise summed over 100,000 indices, and one hair lock (a tapered body ribbon that frays into
// three tips) rastered into a layer and shaded through a 12x48 hair brush.  The arithmetic is
// in the same order as the library's, with i64 pixels and truncating casts, so the output
// hashes are the ones bench.loft pins.  Prints the TSV rows plus the trailing "time: Xms" the
// runner parses, and checks the two hashes.
#include "../cref.h"

#include <math.h>

// A product and the sum it feeds stay two operations: a fused one rounds differently.
#ifdef __clang__
#pragma STDC FP_CONTRACT OFF
#endif

// Pinned on 2026-09-07 — see bench.loft's HASH_EXPECT/LOCK_EXPECT.
#define HASH_EXPECT 0x7698ffffLL
#define LOCK_EXPECT 0x33e56005LL

#define FNV_OFFSET 2166136261LL
#define FNV_PRIME 16777619LL
#define PI 3.141592653589793

static void *alloc(size_t count, size_t size) {
  void *p = malloc(count * size);
  if (!p) abort();
  return p;
}

static int64_t fnv(int64_t h, const int64_t *v, size_t n) {
  for (size_t i = 0; i < n; i++) {
    int64_t w = v[i] & 0xFFFFFFFFLL;
    for (int sh = 24; sh >= 0; sh -= 8) h = ((h ^ ((w >> sh) & 255)) * FNV_PRIME) & 0xFFFFFFFFLL;
  }
  return h;
}

// ── noise.loft ──────────────────────────────────────────────────────

// Every intermediate stays far inside 63 bits for the seeds and indices used here.
static double seed_hash(int64_t seed, int64_t idx, int64_t salt) {
  int64_t hx = ((seed * 73856093) ^ (idx * 19349663) ^ (salt * 83492791)) & 0xFFFFFFFFLL;
  hx = (hx ^ (hx >> 13)) & 0xFFFFFFFFLL;
  hx = (hx * 1274126177) & 0xFFFFFFFFLL;
  return ((double)hx / 4294967295.0) * 2.0 - 1.0;
}

static double seed_wave(int64_t seed, double u) {
  double p1 = seed_hash(seed, 0, 11) * PI;
  double p2 = seed_hash(seed, 0, 22) * PI;
  return 0.6 * sin(2.0 * PI * u + p1) + 0.4 * sin(4.0 * PI * u + p2);
}

// ── brush.loft: the footprint ───────────────────────────────────────

static double clampf(double v, double lo, double hi) { return v < lo ? lo : v > hi ? hi : v; }
static int64_t clampi(int64_t v, int64_t lo, int64_t hi) { return v < lo ? lo : v > hi ? hi : v; }

// Every double cast to an integer in this file is a pixel coordinate, a colour channel or a
// count: finite and well inside i64.
static int64_t floor_i(double v) {
  int64_t i = (int64_t)v;
  return (double)i > v ? i - 1 : i;
}
static int64_t ceil_i(double v) { return -floor_i(-v); }

typedef struct {
  int64_t bw, bh;
  int64_t *img;
} Brush;

static Brush hair_brush(int64_t bw, int64_t bh, int64_t seed, double gap) {
  Brush br = {bw, bh, calloc((size_t)(bw * bh), sizeof(int64_t))};
  if (!br.img) abort();
  int64_t ci = 0;
  for (int64_t x = 0; x < bw; ci++) {
    int64_t cw = 1 + (int64_t)(2.99 * (seed_hash(seed, ci, 7) + 1.0) * 0.5);
    double val = 0.72 + 0.28 * (seed_hash(seed, ci, 8) + 1.0) * 0.5;
    int split = (seed_hash(seed, ci, 9) + 1.0) * 0.5 < gap;
    for (int64_t k = 0; k < cw && x + k < bw; k++) {
      int64_t xx = x + k;
      double edge = xx == 0 || xx == bw - 1 ? 0.6 : 1.0;
      for (int64_t y = 0; y < bh; y++) {
        double u = (double)y / (double)bh;
        double v = val * (1.0 - 0.12 * (1.0 + seed_wave(seed * 3 + ci, u)) * 0.5);
        double a = edge;
        if (split) a = 0.35 * edge * clampf((seed_wave(seed * 7 + ci, u) + 0.6) / 0.6, 0.0, 1.0);
        int64_t g = (int64_t)(255.0 * v + 0.5);
        int64_t ai = (int64_t)(255.0 * a + 0.5);
        br.img[y * bw + xx] = (ai << 24) | (g << 16) | (g << 8) | g;
      }
    }
    x += cw;
  }
  return br;
}

// ── drawing.loft: smoothing ─────────────────────────────────────────

typedef struct {
  double w0, w, swell, body;
  int64_t tips;
  double tipvar, spread;
  int64_t seed;
  double period;
  int64_t dark, base, lit;
  double lx, ly, lz, alpha;
  int flip;
} LockStyle;

typedef struct {
  int64_t x0, y0, lw, lh;
  int64_t *px;
} Layer;

static int64_t rgba(int64_t r, int64_t g, int64_t b, int64_t a) { return (a << 24) | (r << 16) | (g << 8) | b; }
static int64_t color_r(int64_t c) { return (c >> 16) & 255; }
static int64_t color_g(int64_t c) { return (c >> 8) & 255; }
static int64_t color_b(int64_t c) { return c & 255; }

// The centre line: its points without the repeated ones, and the length up to each.
typedef struct {
  size_t n;
  double *x, *y, *cum;
} Path;

typedef struct {
  double x, y, tx, ty;
} PathPt;

static PathPt path_at(const Path *p, double dist) {
  size_t k = p->n - 2;
  for (size_t i = 0; i + 1 < p->n; i++) {
    if (dist <= p->cum[i + 1]) {
      k = i;
      break;
    }
  }
  double seg = p->cum[k + 1] - p->cum[k];
  double u = (dist - p->cum[k]) / seg;
  double dx = p->x[k + 1] - p->x[k];
  double dy = p->y[k + 1] - p->y[k];
  return (PathPt){p->x[k] + u * dx, p->y[k] + u * dy, dx / seg, dy / seg};
}

static double lock_width(double t, double w0, double w, double swell) {
  if (swell <= 0.000000001 || t >= swell) return w;
  return w0 + (w - w0) * sin(0.5 * PI * t / swell);
}

// One station of a ribbon: where it is, its half width, the length along the lock, and how
// far the shading has moved from the body's profile to the tip's own.
typedef struct {
  double x, y, hw, al, mx;
} Station;

typedef struct {
  size_t n;
  Station *at;
  double slo, shi;
} Ribbon;

// The body ribbon and one ribbon per tip; `*count` is 0 when the path has no length.
static Ribbon *lock_ribbons(const double *xs, const double *ys, size_t points, const LockStyle *st, size_t *count) {
  *count = 0;
  Path p = {1, alloc(points, sizeof(double)), alloc(points, sizeof(double)), alloc(points, sizeof(double))};
  p.x[0] = xs[0];
  p.y[0] = ys[0];
  p.cum[0] = 0.0;
  for (size_t i = 1; i < points; i++) {
    double ddx = xs[i] - p.x[p.n - 1];
    double ddy = ys[i] - p.y[p.n - 1];
    double d = sqrt(ddx * ddx + ddy * ddy);
    if (d > 0.000001) {
      p.x[p.n] = xs[i];
      p.y[p.n] = ys[i];
      p.cum[p.n] = p.cum[p.n - 1] + d;
      p.n++;
    }
  }
  Ribbon *out = NULL;
  double *raw = NULL;
  if (p.n < 2) goto done;
  double len = p.cum[p.n - 1];
  double body = clampf(st->body, 0.05, 1.0);
  double swell = clampf(st->swell, 0.0, body);
  double ds = clampf(0.5 * st->w, 2.0, 6.0);
  int64_t nb = ceil_i(body * len / ds);
  if (nb < 2) nb = 2;
  nb += 1;
  out = alloc((size_t)(1 + (st->tips > 0 ? st->tips : 0)), sizeof(Ribbon));
  Ribbon *b = &out[(*count)++];
  *b = (Ribbon){(size_t)nb, alloc((size_t)nb, sizeof(Station)), -1.0, 1.0};
  for (int64_t j = 0; j < nb; j++) {
    double t = body * (double)j / (double)(nb - 1);
    double dist = t * len;
    PathPt q = path_at(&p, dist);
    b->at[j] = (Station){q.x, q.y, 0.5 * lock_width(t, st->w0, st->w, swell), dist, 0.0};
  }
  double hwb = 0.5 * lock_width(body, st->w0, st->w, swell);
  double tail = (1.0 - body) * len;
  if (st->tips <= 0 || tail < 1.0 || hwb < 0.3) goto done;
  raw = alloc((size_t)st->tips, sizeof(double));
  double tot = 0.0;
  for (int64_t i = 0; i < st->tips; i++) {
    raw[i] = 1.0 + 0.5 * seed_hash(st->seed, i, 41);
    tot += raw[i];
  }
  double a1 = -1.0;
  for (int64_t i = 0; i < st->tips; i++) {
    double a0 = a1;
    a1 = a0 + (2.0 * raw[i] / tot);
    double c = 0.5 * (a0 + a1);
    double hs = 0.5 * (a1 - a0);
    double ell = tail * (1.0 + st->tipvar * seed_hash(st->seed, i, 42));
    if (ell < 0.15 * tail) ell = 0.15 * tail;
    double th = st->spread * seed_hash(st->seed, i, 43) * (PI / 180.0);
    int64_t m = ceil_i(ell / ds);
    if (m < 2) m = 2;
    m += 1;
    Ribbon *s = &out[(*count)++];
    *s = (Ribbon){(size_t)m, alloc((size_t)m, sizeof(Station)), a0, a1};
    for (int64_t j = 0; j < m; j++) {
      double u = (double)j / (double)(m - 1);
      double sd = body * len + u * ell * cos(th);
      PathPt sq = path_at(&p, sd);
      double off = c * hwb + u * ell * sin(th);
      s->at[j] = (Station){sq.x + sq.ty * off, sq.y - sq.tx * off, hs * hwb * (1.0 - u * u), sd, u};
    }
  }
done:
  free(raw);
  free(p.x);
  free(p.y);
  free(p.cum);
  return out;
}

// What the nearest ribbon left in one pixel of the layer.
typedef struct {
  double best, sb, sl, al, mx, nx, ny;
} Cell;

typedef struct {
  int64_t x0, y0, lw, lh;
  Cell *cell;
} Lay;

static void raster_segment(Lay *lay, const Station *a, const Station *b, double slo, double shi) {
  double ax = a->x, ay = a->y, bx = b->x, by = b->y;
  double dx = bx - ax;
  double dy = by - ay;
  double l2 = dx * dx + dy * dy;
  if (l2 < 0.000000001) return;
  double ln = sqrt(l2);
  double nx = dy / ln;
  double ny = -dx / ln;
  double hm = a->hw > b->hw ? a->hw : b->hw;
  int64_t x0 = floor_i((ax < bx ? ax : bx) - hm);
  if (x0 < lay->x0) x0 = lay->x0;
  int64_t x1 = ceil_i((ax > bx ? ax : bx) + hm);
  if (x1 > lay->x0 + lay->lw - 1) x1 = lay->x0 + lay->lw - 1;
  int64_t y0 = floor_i((ay < by ? ay : by) - hm);
  if (y0 < lay->y0) y0 = lay->y0;
  int64_t y1 = ceil_i((ay > by ? ay : by) + hm);
  if (y1 > lay->y0 + lay->lh - 1) y1 = lay->y0 + lay->lh - 1;
  for (int64_t yy = y0; yy <= y1; yy++) {
    double cy = (double)yy + 0.5;
    Cell *line = lay->cell + (yy - lay->y0) * lay->lw - lay->x0;
    for (int64_t xx = x0; xx <= x1; xx++) {
      double cx = (double)xx + 0.5;
      double u = clampf(((cx - ax) * dx + (cy - ay) * dy) / l2, 0.0, 1.0);
      double hw = a->hw + (b->hw - a->hw) * u;
      if (hw <= 0.01) continue;
      double dist = (cx - ax - u * dx) * nx + (cy - ay - u * dy) * ny;
      double s = dist / hw;
      double d = s >= 0.0 ? s : -s;
      if (d > 1.0) continue;
      Cell *c = &line[xx];
      if (d < c->best) {
        c->best = d;
        c->sl = s;
        c->sb = slo + (s + 1.0) * 0.5 * (shi - slo);
        c->al = a->al + (b->al - a->al) * u;
        c->mx = a->mx + (b->mx - a->mx) * u;
        c->nx = nx;
        c->ny = ny;
      }
    }
  }
}

typedef struct {
  double a, r, g, b;
} Smp;

static double chan(int64_t c, int sh) { return (double)((c >> sh) & 255); }

// The brush at (fu, fv), bilinear: clamped across, repeating along.
static Smp brush_sample(const Brush *br, double fu, double fv) {
  int64_t iu = floor_i(fu);
  double tu = fu - (double)iu;
  int64_t iv = (int64_t)fv;
  double tv = fv - (double)iv;
  int64_t u0 = clampi(iu, 0, br->bw - 1);
  int64_t u1 = clampi(iu + 1, 0, br->bw - 1);
  int64_t v0 = iv % br->bh;
  int64_t v1 = (iv + 1) % br->bh;
  int64_t c00 = br->img[v0 * br->bw + u0];
  int64_t c10 = br->img[v0 * br->bw + u1];
  int64_t c01 = br->img[v1 * br->bw + u0];
  int64_t c11 = br->img[v1 * br->bw + u1];
  double w00 = (1.0 - tu) * (1.0 - tv);
  double w10 = tu * (1.0 - tv);
  double w01 = (1.0 - tu) * tv;
  double w11 = tu * tv;
#define MIX(sh) (chan(c00, sh) * w00 + chan(c10, sh) * w10 + chan(c01, sh) * w01 + chan(c11, sh) * w11)
  return (Smp){MIX(24), MIX(16), MIX(8), MIX(0)};
#undef MIX
}

static int64_t ramp(int64_t c0, int64_t c1, double f, double v) {
  return (int64_t)(((double)c0 + (double)(c1 - c0) * f) * v / 255.0 + 0.5);
}

// The lock along (xs, ys) on a cw x ch canvas: an empty layer (`px` NULL) when nothing shows.
static Layer lock_layer(const double *xs, const double *ys, size_t points, int64_t cw, int64_t ch, const Brush *br,
                        const LockStyle *st) {
  Layer layer = {0, 0, 0, 0, NULL};
  size_t ribs;
  Ribbon *rib = lock_ribbons(xs, ys, points, st, &ribs);
  if (ribs == 0) goto done;
  double minx = 1000000000000000000.0, miny = 1000000000000000000.0;
  double maxx = -1000000000000000000.0, maxy = -1000000000000000000.0;
  for (size_t k = 0; k < ribs; k++) {
    for (size_t i = 0; i < rib[k].n; i++) {
      const Station *s = &rib[k].at[i];
      if (s->x - s->hw < minx) minx = s->x - s->hw;
      if (s->x + s->hw > maxx) maxx = s->x + s->hw;
      if (s->y - s->hw < miny) miny = s->y - s->hw;
      if (s->y + s->hw > maxy) maxy = s->y + s->hw;
    }
  }
  int64_t x0 = floor_i(minx) - 1;
  if (x0 < 0) x0 = 0;
  int64_t y0 = floor_i(miny) - 1;
  if (y0 < 0) y0 = 0;
  int64_t x1 = floor_i(maxx) + 1;
  if (x1 > cw - 1) x1 = cw - 1;
  int64_t y1 = floor_i(maxy) + 1;
  if (y1 > ch - 1) y1 = ch - 1;
  if (x1 < x0 || y1 < y0) goto done;
  int64_t lw = x1 - x0 + 1;
  int64_t lh = y1 - y0 + 1;
  size_t n = (size_t)(lw * lh);
  Lay lay = {x0, y0, lw, lh, alloc(n, sizeof(Cell))};
  for (size_t i = 0; i < n; i++) lay.cell[i] = (Cell){2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
  for (size_t k = 0; k < ribs; k++)
    for (size_t i = 0; i + 1 < rib[k].n; i++)
      raster_segment(&lay, &rib[k].at[i], &rib[k].at[i + 1], rib[k].slo, rib[k].shi);
  double lx = st->lx, ly = st->ly, lz = st->lz;
  double ll = sqrt(lx * lx + ly * ly + lz * lz);
  if (ll < 0.000000001) {
    lx = 0.0;
    ly = 0.0;
    lz = 1.0;
    ll = 1.0;
  }
  lx /= ll;
  ly /= ll;
  lz /= ll;
  double crest = clampf(lz, 0.05, 0.95);
  double period = st->period > 0.000001 ? st->period : 1.0;
  double phase = (seed_hash(st->seed, 0, 44) + 1.0) * 0.5 * period;
  double bwf = (double)br->bw;
  double bhf = (double)br->bh;
  int64_t *out = calloc(n, sizeof(int64_t));
  if (!out) abort();
  for (size_t idx = 0; idx < n; idx++) {
    const Cell *c = &lay.cell[idx];
    if (c->best > 1.5) continue;
    double s = c->sb;
    double uu = (s + 1.0) * 0.5;
    if (st->flip) uu = 1.0 - uu;
    Smp smp = brush_sample(br, uu * bwf - 0.5, ((c->al + phase) / period) * bhf - 0.5 + bhf * 4096.0);
    double ia = smp.a * st->alpha;
    if (ia < 0.5) continue;
    s = s + (c->sl - s) * c->mx;
    double nz2 = 1.0 - s * s;
    double nz = sqrt(nz2 > 0.0 ? nz2 : 0.0);
    double lit = clampf(s * c->nx * lx + s * c->ny * ly + nz * lz, 0.0, 1.0);
    int64_t c0, c1;
    double f;
    if (lit < crest) {
      c0 = st->dark;
      c1 = st->base;
      f = lit / crest;
    } else {
      c0 = st->base;
      c1 = st->lit;
      f = (lit - crest) / (1.0 - crest);
    }
    int64_t r = ramp(color_r(c0), color_r(c1), f, smp.r);
    int64_t g = ramp(color_g(c0), color_g(c1), f, smp.g);
    int64_t b = ramp(color_b(c0), color_b(c1), f, smp.b);
    out[idx] = ((int64_t)(ia + 0.5) << 24) | (clampi(r, 0, 255) << 16) | (clampi(g, 0, 255) << 8) | clampi(b, 0, 255);
  }
  free(lay.cell);
  layer = (Layer){x0, y0, lw, lh, out};
done:
  for (size_t k = 0; k < ribs; k++) free(rib[k].at);
  free(rib);
  return layer;
}

typedef struct {
  const char *name;
  int64_t iters, us, px, hash;
} Row;

static double hash_sum(void) {
  double acc = 0.0;
  for (int64_t i = 0; i < 100000; i++) acc += seed_hash(1, i, 7);
  return acc;
}

static Row bench_hash(int64_t n) {
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, (int64_t)(hash_sum() * 1000.0));
  int64_t us = cref_now_us() - t0;
  cref_black_box(sink);
  int64_t one = (int64_t)(hash_sum() * 1000000.0);
  return (Row){"hash", n, us, 100000, fnv(FNV_OFFSET, &one, 1)};
}

static LockStyle lock_style(double w, int64_t tips, int64_t seed) {
  return (LockStyle){
      .w0 = 6.0, .w = w, .swell = 0.3, .body = 0.8, .tips = tips, .tipvar = 0.35, .spread = 8.0, .seed = seed,
      .period = 144.0, .dark = rgba(60, 40, 20, 255), .base = rgba(120, 80, 40, 255),
      .lit = rgba(167, 141, 115, 255), .lx = -0.5, .ly = -0.8, .lz = 0.6, .alpha = 1.0, .flip = 0,
  };
}

static Row bench_lock(int64_t n) {
  Brush br = hair_brush(12, 48, 1, 0.35);
  LockStyle st = lock_style(60.0, 3, 1);
  const double xs[2] = {18.0, 342.0};
  const double ys[2] = {90.0, 90.0};
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++) {
    Layer l = lock_layer(xs, ys, 2, 360, 180, &br, &st);
    sink = cref_wrapping_add(sink, l.lw);
    free(l.px);
  }
  int64_t us = cref_now_us() - t0;
  cref_black_box(sink);
  Layer one = lock_layer(xs, ys, 2, 360, 180, &br, &st);
  Row row = {"lock", n, us, one.lw * one.lh, fnv(FNV_OFFSET, one.px, (size_t)(one.lw * one.lh))};
  free(one.px);
  free(br.img);
  return row;
}

int main(int argc, char **argv) {
  int64_t t0 = cref_now_us();
  // This program's `--n` defaults to 5 and may be 1, and its last line carries no sink.
  int64_t n = 5;
  for (int i = 1; i + 1 < argc; i++) {
    if (strcmp(argv[i], "--n") == 0) {
      char *end;
      long long v = strtoll(argv[i + 1], &end, 10);
      n = end != argv[i + 1] && *end == '\0' ? v : 5;
      i++;
    }
  }
  if (n < 1) n = 1;
  cref_header();
  Row h = bench_hash(n);
  cref_row_line(h.name, h.iters, h.us, h.px, h.hash);
  Row l = bench_lock(n);
  cref_row_line(l.name, l.iters, l.us, l.px, l.hash);
  if (h.hash != HASH_EXPECT) {
    fprintf(stderr, "hash row: got %llx, want %llx\n", (unsigned long long)h.hash, (unsigned long long)HASH_EXPECT);
    return 1;
  }
  if (l.hash != LOCK_EXPECT) {
    fprintf(stderr, "lock row: got %llx, want %llx\n", (unsigned long long)l.hash, (unsigned long long)LOCK_EXPECT);
    return 1;
  }
  printf("time: %lldms\n", (long long)((cref_now_us() - t0) / 1000));
  return 0;
}
