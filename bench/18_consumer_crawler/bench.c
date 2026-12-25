// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 18: the crawler roguelike's hot loops — the C reference twin.
//
// Each routine is the same data layout and the same loop as bench.loft, written the way a C
// author writes it with libc alone: arrays passed by pointer, an open-addressing table keyed on
// the corner's two integers (not on a formatted text — the census row's stated twin), bytes
// stored into a buffer, `snprintf` for the width specs, `fread` + two-byte little-endian
// decoding for the binary file.  Same result per op; the hash column is the receipt.
#include "../cref.h"
#include <math.h>

#define SQRT3 1.7320508075688772
#define PI 3.14159265358979323846
#define HEX_SIZE 1.0
#define TALUS_ITERS 120
#define DETAIL_CELL_M 1.46484375
#define REPOSE_TAN 0.7002
#define TREELINE 2150.0
#define HMASK 1099511627775LL

static void *xmalloc(size_t bytes) {
  void *p = malloc(bytes ? bytes : 1);
  if (!p) abort();
  return p;
}
static void *xrealloc(void *old, size_t bytes) {
  void *p = realloc(old, bytes);
  if (!p) abort();
  return p;
}
// Room for one more element in a doubling array.
#define RESERVE(arr, len, cap)                         \
  do {                                                 \
    if ((len) == (cap)) {                              \
      (cap) = (cap) ? (cap) * 2 : 64;                  \
      (arr) = xrealloc((arr), (cap) * sizeof *(arr));  \
    }                                                  \
  } while (0)

// ---- the dungeon: tiles, edge walls, visibility ----

typedef struct {
  int64_t qmin, rmin, lw, lh;
  int64_t *tiles, *walls, *vis, *seen;
} Sim;

typedef struct { int64_t q, r; } Hex;
typedef struct { double x, y; } Pt;

static Sim make_sim(int64_t salt) {
  int64_t w = 101, h = 101;
  Sim s = {salt, 0, w, h, NULL, NULL, NULL, NULL};
  size_t cells = (size_t)(w * h);
  s.tiles = xmalloc(cells * sizeof(int64_t));
  s.walls = xmalloc(cells * 3 * sizeof(int64_t));
  s.vis = xmalloc(cells * sizeof(int64_t));
  s.seen = xmalloc(cells * sizeof(int64_t));
  size_t i = 0;
  for (int64_t gr = 0; gr < h; gr++) {
    for (int64_t gq = 0; gq < w; gq++, i++) {
      int wall = (gq % 12 == 0 && gr % 10 != 5) || (gr % 10 == 0 && gq % 12 != 6) || (gq * 7 + gr * 13) % 29 == 0;
      s.tiles[i] = wall;
      for (int64_t e = 0; e < 3; e++) s.walls[i * 3 + (size_t)e] = (gq * 5 + gr * 3 + e) % 47 == 0;
      int64_t dq = gq - 50 - salt * 3, dr = gr - 50;
      s.vis[i] = dq * dq + dr * dr < 400;
      s.seen[i] = (gq + gr * 3 + salt) % 5 != 0;
    }
  }
  return s;
}
static void free_sim(Sim *s) {
  free(s->tiles);
  free(s->walls);
  free(s->vis);
  free(s->seen);
}

static int in_sim(const Sim *s, int64_t q, int64_t r) {
  return q >= s->qmin && r >= s->rmin && q < s->qmin + s->lw && r < s->rmin + s->lh;
}
static int64_t tile_at(const Sim *s, int64_t q, int64_t r) {
  return in_sim(s, q, r) ? s->tiles[(r - s->rmin) * s->lw + (q - s->qmin)] : 1;
}
static int is_wall(const Sim *s, int64_t q, int64_t r) {
  int64_t t = tile_at(s, q, r);
  return t == 1 || t == 4 || t == 5;
}
static int64_t edge_wall_raw(const Sim *s, int64_t q, int64_t r, int64_t edge) {
  return in_sim(s, q, r) ? s->walls[((r - s->rmin) * s->lw + (q - s->qmin)) * 3 + edge] : 0;
}

static Pt hex_to_px(int64_t q, int64_t r) {
  int64_t par = r & 1;
  Pt p = {HEX_SIZE * (SQRT3 * (double)q + SQRT3 / 2.0 * (double)par), HEX_SIZE * (1.5 * (double)r)};
  return p;
}

static Hex hex_neighbor(int64_t q, int64_t r, int64_t dir) {
  static const Hex even[6] = {{1, 0}, {0, -1}, {-1, -1}, {-1, 0}, {-1, 1}, {0, 1}};
  static const Hex odd[6] = {{1, 0}, {1, -1}, {0, -1}, {-1, 0}, {0, 1}, {1, 1}};
  const Hex *d = (r & 1) == 0 ? &even[dir] : &odd[dir];
  Hex n = {q + d->q, r + d->r};
  return n;
}

static Pt hex_corner_px(int64_t q, int64_t r, int64_t i) {
  static const Pt off[6] = {{0.0, 1.0},          {-(SQRT3 / 2.0), 0.5}, {-(SQRT3 / 2.0), -0.5},
                            {0.0, -1.0},         {SQRT3 / 2.0, -0.5},   {SQRT3 / 2.0, 0.5}};
  Pt c = hex_to_px(q, r);
  Pt p = {c.x + off[i].x * HEX_SIZE, c.y + off[i].y * HEX_SIZE};
  return p;
}

// ---- build_walls: the wall graph, its corners found by their rounded position ----

typedef struct { double x, y; int64_t deg, n1, n2, anc; } WCorner;
typedef struct { int64_t a, b; } WEdge;
typedef struct { int64_t kx, ky; uint32_t idx, used; } CornerSlot;
typedef struct {
  WCorner *corners;
  size_t ncorners, ccap;
  WEdge *edges;
  size_t nedges, ecap;
  CornerSlot *slots;  // open addressing, linear probing, grown at 3/4
  size_t scap;
} WallGraph;

static size_t corner_hash(int64_t kx, int64_t ky) {
  uint64_t h = ((uint64_t)kx * 0x9E3779B97F4A7C15ULL) ^ (uint64_t)ky;
  h *= 0xD6E8FEB86659FD93ULL;
  return (size_t)(h >> 32);
}

static void lookup_grow(WallGraph *g) {
  CornerSlot *old = g->slots;
  size_t old_cap = g->scap;
  g->scap = old_cap ? old_cap * 2 : 1024;
  g->slots = calloc(g->scap, sizeof(CornerSlot));
  if (!g->slots) abort();
  for (size_t i = 0; i < old_cap; i++) {
    if (!old[i].used) continue;
    size_t j = corner_hash(old[i].kx, old[i].ky) & (g->scap - 1);
    while (g->slots[j].used) j = (j + 1) & (g->scap - 1);
    g->slots[j] = old[i];
  }
  free(old);
}

static int64_t get_or_add(WallGraph *g, double x, double y) {
  int64_t kx = (int64_t)round(x * 1000.0), ky = (int64_t)round(y * 1000.0);
  if ((g->ncorners + 1) * 4 > g->scap * 3) lookup_grow(g);
  size_t i = corner_hash(kx, ky) & (g->scap - 1);
  for (;; i = (i + 1) & (g->scap - 1)) {
    CornerSlot *s = &g->slots[i];
    if (!s->used) {
      s->kx = kx;
      s->ky = ky;
      s->idx = (uint32_t)g->ncorners;
      s->used = 1;
      RESERVE(g->corners, g->ncorners, g->ccap);
      WCorner c = {x, y, 0, -1, -1, 0};
      g->corners[g->ncorners++] = c;
      return (int64_t)s->idx;
    }
    if (s->kx == kx && s->ky == ky) return (int64_t)s->idx;
  }
}

static void add_edge(WallGraph *g, int64_t q, int64_t r, int64_t dir) {
  static const int64_t ends[6][2] = {{4, 5}, {3, 4}, {2, 3}, {1, 2}, {0, 1}, {5, 0}};
  Pt a = hex_corner_px(q, r, ends[dir][0]);
  Pt b = hex_corner_px(q, r, ends[dir][1]);
  int64_t ia = get_or_add(g, a.x, a.y);
  int64_t ib = get_or_add(g, b.x, b.y);
  RESERVE(g->edges, g->nedges, g->ecap);
  WEdge e = {ia, ib};
  g->edges[g->nedges++] = e;
}

static int64_t c_build_walls(const Sim *s) {
  WallGraph g = {0};
  for (int64_t gr = 0; gr < s->lh; gr++) {
    for (int64_t gq = 0; gq < s->lw; gq++) {
      int64_t q = s->qmin + gq, r = s->rmin + gr;
      if (!is_wall(s, q, r)) {
        for (int64_t d = 0; d < 6; d++) {
          Hex nb = hex_neighbor(q, r, d);
          if (is_wall(s, nb.q, nb.r)) add_edge(&g, q, r, d);
        }
      }
      for (int64_t e = 0; e < 3; e++)
        if (edge_wall_raw(s, q, r, e) != 0) add_edge(&g, q, r, e);
    }
  }
  int64_t acc = (int64_t)g.ncorners * 100003 + (int64_t)g.nedges;
  for (size_t i = 0; i < g.nedges; i++) acc += g.edges[i].a * 7 + g.edges[i].b * 13;
  for (size_t i = 0; i < g.ncorners; i++)
    acc += (int64_t)round(g.corners[i].x * 8.0) + (int64_t)round(g.corners[i].y * 8.0) * 3;
  free(g.corners);
  free(g.edges);
  free(g.slots);
  return acc;
}

// ---- build_vis: the visibility texture, rebuilt whole ----

static int64_t rgba(int64_t cr, int64_t cg, int64_t cb, int64_t ca) {
  return ((ca & 255) << 24) | ((cr & 255) << 16) | ((cg & 255) << 8) | (cb & 255);
}

static int64_t sim_hex_state(const Sim *s, int64_t q, int64_t r) {
  int64_t gq = q - s->qmin, gr = r - s->rmin;
  if (gq < 0 || gq >= s->lw || gr < 0 || gr >= s->lh) return 0;
  int64_t idx = gr * s->lw + gq;
  if (s->vis[idx] != 0) return 2;
  if (s->seen[idx] != 0) return 1;
  return 0;
}

static int64_t *build_vis_texture(const Sim *s, size_t *len) {
  int64_t *pix = xmalloc((size_t)(s->lw * s->lh) * sizeof(int64_t));
  size_t n = 0;
  for (int64_t gr = 0; gr < s->lh; gr++) {
    for (int64_t gq = 0; gq < s->lw; gq++) {
      int64_t st = sim_hex_state(s, s->qmin + gq, s->rmin + gr);
      int64_t b = st == 2 ? 255 : st == 1 ? 115 : 0;
      pix[n++] = rgba(b, 0, 0, 255);
    }
  }
  *len = n;
  return pix;
}

static int64_t c_vis(const Sim *s) {
  int64_t acc = 0;
  for (size_t f = 0; f < 16; f++) {
    size_t len;
    int64_t *pix = build_vis_texture(s, &len);
    acc += (int64_t)len + (pix[f * 631] >> 16) + (pix[len - 1 - f * 97] >> 16);
    free(pix);
  }
  return acc;
}

// ---- hydro_pitfill: priority flood from the region's rim, on a binary heap ----

typedef struct {
  int64_t rgn_cols, rgn_rows;
  int64_t *hex_h;
} Region;

static Region make_region(int64_t salt) {
  int64_t cols = 80, rows = 80;
  Region rg = {cols, rows, xmalloc((size_t)(cols * rows) * sizeof(int64_t))};
  for (int64_t r = 0; r < rows; r++) {
    for (int64_t c = 0; c < cols; c++) {
      int64_t bowl = (c - 40) * (c - 40) + (r - 40) * (r - 40);
      rg.hex_h[r * cols + c] = 1200 + bowl / 4 + (((c * 7919 + r * 104729 + salt * 31) * 2654435761LL) & 1023) / 8;
    }
  }
  return rg;
}

static void heap_swap(int64_t *hk, int64_t *hv, size_t a, size_t b) {
  int64_t k = hk[a], v = hv[a];
  hk[a] = hk[b];
  hv[a] = hv[b];
  hk[b] = k;
  hv[b] = v;
}

static void heap_sift_up(int64_t *hk, int64_t *hv, size_t i) {
  while (i > 0) {
    size_t p = (i - 1) / 2;
    if (hk[p] <= hk[i]) break;
    heap_swap(hk, hv, p, i);
    i = p;
  }
}

static void heap_sift_down(int64_t *hk, int64_t *hv, size_t size) {
  size_t i = 0;
  for (;;) {
    size_t l = 2 * i + 1, r = 2 * i + 2, smallest = i;
    if (l < size && hk[l] < hk[smallest]) smallest = l;
    if (r < size && hk[r] < hk[smallest]) smallest = r;
    if (smallest == i) break;
    heap_swap(hk, hv, i, smallest);
    i = smallest;
  }
}

// The filled heights, `cols * rows` of them, for the caller to free.
static int64_t *hydro_pitfill(const Region *rgn) {
  int64_t cols = rgn->rgn_cols, rows = rgn->rgn_rows;
  size_t n = (size_t)(cols * rows);
  int64_t *filled = xmalloc(n * sizeof(int64_t));
  memcpy(filled, rgn->hex_h, n * sizeof(int64_t));
  unsigned char *seen = calloc(n, 1);
  int64_t *hk = xmalloc(n * sizeof(int64_t));
  int64_t *hv = xmalloc(n * sizeof(int64_t));
  if (!seen) abort();
  size_t size = 0;
  for (int64_t c = 0; c < cols; c++) {
    for (int64_t r = 0; r < rows; r++) {
      if (c == 0 || c == cols - 1 || r == 0 || r == rows - 1) {
        int64_t i = r * cols + c;
        hk[size] = filled[i];
        hv[size] = i;
        seen[i] = 1;
        heap_sift_up(hk, hv, size);
        size++;
      }
    }
  }
  while (size > 0) {
    int64_t lvl = hk[0], idx = hv[0];
    size--;
    if (size > 0) {
      hk[0] = hk[size];
      hv[0] = hv[size];
      heap_sift_down(hk, hv, size);
    }
    int64_t cr = idx / cols, cc = idx - cr * cols;
    for (int64_t d = 0; d < 6; d++) {
      Hex nb = hex_neighbor(cc, cr, d);
      if (nb.q >= 0 && nb.q < cols && nb.r >= 0 && nb.r < rows) {
        int64_t ni = nb.r * cols + nb.q;
        if (!seen[ni]) {
          int64_t new_f = rgn->hex_h[ni] > lvl + 1 ? rgn->hex_h[ni] : lvl + 1;
          filled[ni] = new_f;
          seen[ni] = 1;
          hk[size] = new_f;
          hv[size] = ni;
          heap_sift_up(hk, hv, size);
          size++;
        }
      }
    }
  }
  free(seen);
  free(hk);
  free(hv);
  return filled;
}

static int64_t c_pitfill(const Region *rgn) {
  int64_t *filled = hydro_pitfill(rgn);
  int64_t n = rgn->rgn_cols * rgn->rgn_rows, acc = 0;
  for (int64_t i = 0; i < n; i++) acc += filled[i] * ((i & 7) + 1);
  free(filled);
  return acc;
}

// ---- talus_relax: rubble sheds downhill until it rests at the angle of repose ----

#define BED_G 40

static double *make_bed(int64_t salt) {
  double *bed = xmalloc(BED_G * BED_G * sizeof(double));
  for (int64_t gz = 0; gz < BED_G; gz++) {
    for (int64_t gx = 0; gx < BED_G; gx++) {
      double dx = (double)(gx - 20), dz = (double)(gz - 18);
      bed[gz * BED_G + gx] =
          2600.0 - sqrt(dx * dx + dz * dz) * 14.0 + (double)((gx * 7 + gz * 13 + salt * 5) % 11) * 0.75;
    }
  }
  return bed;
}

static double weather_rub(double h) {
  double t = (h - TREELINE) / 300.0;
  t = t < 0.0 ? 0.0 : t > 1.0 ? 1.0 : t;
  return 0.5 + 4.0 * t;
}

static double shed(const double *bed, double *rub, size_t ri, size_t nj, double sr) {
  double d = (bed[ri] + rub[ri]) - (bed[nj] + rub[nj]);
  if (d <= sr) return 0.0;
  double cur = rub[ri];
  double m = (d - sr) / 2.0;
  if (cur < m) m = cur;
  rub[ri] = cur - m;
  rub[nj] += m;
  return m;
}

static int64_t talus_relax(const double *bed, double *rub, size_t g) {
  double sr = REPOSE_TAN * DETAIL_CELL_M;
  int64_t it = 0, sweeps = 0;
  while (it < TALUS_ITERS) {
    double moved = 0.0;
    for (size_t r = 0; r < g; r++) {
      for (size_t c = 0; c < g; c++) {
        size_t ri = r * g + c;
        if (rub[ri] > 0.0) {
          if (c + 1 < g) moved += shed(bed, rub, ri, ri + 1, sr);
          if (c > 0) moved += shed(bed, rub, ri, ri - 1, sr);
          if (r + 1 < g) moved += shed(bed, rub, ri, ri + g, sr);
          if (r > 0) moved += shed(bed, rub, ri, ri - g, sr);
        }
      }
    }
    sweeps++;
    if (moved < 0.001) it = TALUS_ITERS; else it++;
  }
  return sweeps;
}

static int64_t c_talus(const double *bed) {
  size_t cells = BED_G * BED_G;
  double *rub = xmalloc(cells * sizeof(double));
  for (size_t i = 0; i < cells; i++) rub[i] = weather_rub(bed[i]);
  int64_t sweeps = talus_relax(bed, rub, BED_G);
  int64_t acc = sweeps * 1000003;
  for (size_t i = 0; i < cells; i++) acc += (int64_t)round(rub[i] * 1000.0) * ((int64_t)(i % 13) + 1);
  free(rub);
  return acc;
}

// ---- texts: a list of owned strings with their lengths ----

typedef struct { char *s; size_t len; } Text;
typedef struct { Text *v; size_t n; } Texts;

static Texts texts_new(size_t n) {
  Texts t = {xmalloc(n * sizeof(Text)), n};
  return t;
}
static void text_set(Text *t, const char *s) {
  t->len = strlen(s);
  t->s = xmalloc(t->len + 1);
  memcpy(t->s, s, t->len + 1);
}
static void texts_free(Texts *t) {
  for (size_t i = 0; i < t->n; i++) free(t->v[i].s);
  free(t->v);
}

// ---- slice_shrink: fit a name to a width by dropping its tail; cut an id out of a line ----

static double glyph_w(char ch) {
  switch (ch) {
    case 'i': case 'l': case '.': case ' ': return 3.0;
    case 'm': case 'w': case 'M': case 'W': return 11.0;
    default: return ch >= 'A' && ch <= 'Z' ? 9.0 : 7.0;
  }
}

static double measure_text(const char *s, size_t len) {
  double w = 0.0;
  for (size_t i = 0; i < len; i++) w += glyph_w(s[i]);
  return w;
}

#define ELLIPSIS "\xE2\x80\xA6"  // U+2026, three bytes, one glyph of the default width
#define ELLIPSIS_W 7.0
#define FIT_MAX 124

// `s` as it fits in `max_w`, into `out` (FIT_MAX bytes): whole, or a prefix and an ellipsis.
// Returns the bytes written and sets `chars` to the characters they hold.
static size_t fit_text(const char *s, size_t len, double max_w, char *out, size_t *chars) {
  if (len > FIT_MAX - 4) len = FIT_MAX - 4;
  if (measure_text(s, len) <= max_w) {
    memcpy(out, s, len);
    *chars = len;
    return len;
  }
  while (len > 1 && measure_text(s, len) + ELLIPSIS_W > max_w) len--;
  memcpy(out, s, len);
  memcpy(out + len, ELLIPSIS, 3);
  *chars = len + 1;
  return len + 3;
}

static Texts make_names(void) {
  static const char *words[16] = {"Potion", "Cure",     "Light", "Wounds", "Scroll",     "Magic",
                                  "Mapping", "Ring",    "Protection", "Wand", "Stinking", "Cloud",
                                  "Amulet", "Slow",     "Digestion",  "Resist"};
  Texts t = texts_new(3000);
  char buf[128];
  for (size_t i = 0; i < t.n; i++) {
    snprintf(buf, sizeof buf, "%s of %s %s #%zu", words[i % 16], words[(i * 7 + 3) % 16], words[(i * 11 + 5) % 16], i);
    text_set(&t.v[i], buf);
  }
  return t;
}

static Texts make_source_lines(void) {
  Texts t = texts_new(20000);
  char buf[128];
  for (size_t k = 0; k < t.n; k++) {
    long long i = (long long)k;
    switch (i % 4) {
      case 0: snprintf(buf, sizeof buf, "  pub fn fx_bolt_%lld(s: Sim, caster: integer, tgt: integer) {", i); break;
      case 1: snprintf(buf, sizeof buf, "    dmg = roll(s, %lld, 6);", i % 9 + 1); break;
      case 2: snprintf(buf, sizeof buf, "pub fn fx_(s: Sim)"); break;
      default: snprintf(buf, sizeof buf, "fn helper_%lld(s: Sim) -> integer { %lld }", i, i); break;
    }
    text_set(&t.v[k], buf);
  }
  return t;
}

static int is_space(char c) { return c == ' ' || (c >= '\t' && c <= '\r'); }

typedef struct { const char *s; size_t len; } Slice;

static int64_t c_slice_shrink(const Texts *names, const Texts *lines, size_t salt) {
  int64_t acc = 0;
  char fitted[FIT_MAX];
  for (size_t k = 0; k < names->n; k++) {
    const Text *nm = &names->v[(k + salt) % names->n];
    size_t chars;
    size_t len = fit_text(nm->s, nm->len, 120.0, fitted, &chars);
    acc = (acc * 31 + (int64_t)chars + (unsigned char)fitted[len - 4]) & HMASK;
  }
  Slice *fx_id = NULL;
  size_t nid = 0, idcap = 0;
  for (size_t k = 0; k < lines->n; k++) {
    const Text *line = &lines->v[(k + salt) % lines->n];
    const char *ln = line->s;
    size_t len = line->len;
    while (len > 0 && is_space(ln[0])) ln++, len--;
    while (len > 0 && is_space(ln[len - 1])) len--;
    if (len >= 10 && memcmp(ln, "pub fn fx_", 10) == 0) {
      const char *par = memchr(ln, '(', len);
      if (par && par - ln > 10) {
        RESERVE(fx_id, nid, idcap);
        Slice id = {ln + 10, (size_t)(par - ln) - 10};
        fx_id[nid++] = id;
      }
    }
  }
  for (size_t i = 0; i < nid; i++)
    acc = (acc * 31 + (int64_t)fx_id[i].len + (unsigned char)fx_id[i].s[fx_id[i].len - 1]) & HMASK;
  free(fx_id);
  return acc;
}

// ---- char_roundtrip: a name upper-cased one character at a time ----

static Texts make_region_names(void) {
  static const char *parts[8] = {"ortler", "wales", "cairngorm", "dolomiti", "vercors", "tatra", "snowdon", "jotunheimen"};
  Texts t = texts_new(20000);
  char buf[128];
  for (size_t i = 0; i < t.n; i++) {
    snprintf(buf, sizeof buf, "%s_%s_%zu", parts[i % 8], parts[(i * 5 + 1) % 8], i);
    text_set(&t.v[i], buf);
  }
  return t;
}

static int64_t c_char_roundtrip(const Texts *names, size_t salt) {
  int64_t acc = 0;
  char *big = NULL;
  size_t cap = 0;
  for (size_t k = 0; k < names->n; k++) {
    const Text *nm = &names->v[(k + salt) % names->n];
    if (nm->len > cap) {
      cap = nm->len * 2;
      big = xrealloc(big, cap);
    }
    for (size_t i = 0; i < nm->len; i++) {
      unsigned code = (unsigned char)nm->s[i];
      if (code >= 97 && code <= 122) code -= 32;
      big[i] = (char)code;
    }
    acc = (acc * 31 + (int64_t)nm->len + (unsigned char)big[0] + (int64_t)(unsigned char)big[nm->len - 1] * 3) & HMASK;
  }
  free(big);
  return acc;
}

// ---- quadratic_out: a long literal body appended to piece by piece ----

#define NFLOATS 160000

static double *make_floats(int64_t salt) {
  double *v = xmalloc(NFLOATS * sizeof(double));
  for (int64_t i = 0; i < NFLOATS; i++)
    v[i] = 100.0 + (double)((i * 7919) % 1000) * 0.1 + (double)salt * 0.25 + (double)(i % 97) * 0.0078125;
  return v;
}

// The values at nine decimals, comma separated, for the caller to free.
static char *lit_float_body(const double *vs, size_t n, size_t *out_len) {
  size_t len = 0, cap = 4096;
  char *out = xmalloc(cap);
  for (size_t i = 0; i < n; i++) {
    if (cap - len < 400) {  // a double at nine decimals is at most 320 bytes
      cap *= 2;
      out = xrealloc(out, cap);
    }
    if (i > 0) out[len++] = ',';
    len += (size_t)snprintf(out + len, cap - len, "%.9f", vs[i]);
  }
  *out_len = len;
  return out;
}

static int64_t c_quadratic_out(const double *vs) {
  size_t len;
  char *out = lit_float_body(vs, NFLOATS, &len);
  int64_t acc = (int64_t)len;
  for (size_t p = 0; p < len; p += 997) acc = (acc * 31 + (unsigned char)out[p]) & HMASK;
  free(out);
  return acc;
}

// ---- binary_read / binary_map: 16-bit little-endian samples off a file ----

static void write_region_bin(const char *path, int64_t salt, int64_t n) {
  unsigned char *bytes = xmalloc((size_t)n * 2);
  for (int64_t i = 0; i < n; i++) {
    int64_t v = ((i * 7919 + salt * 131) & 65535) - 32768;
    bytes[2 * i] = (unsigned char)(v & 255);
    bytes[2 * i + 1] = (unsigned char)((v >> 8) & 255);
  }
  FILE *f = fopen(path, "wb");
  if (!f || fwrite(bytes, 1, (size_t)n * 2, f) != (size_t)n * 2 || fclose(f) != 0) abort();
  free(bytes);
}

// The whole file, for the caller to free.
static unsigned char *read_file(const char *path, size_t *len) {
  FILE *f = fopen(path, "rb");
  if (!f || fseek(f, 0, SEEK_END) != 0) abort();
  long size = ftell(f);
  if (size < 0) abort();
  rewind(f);
  unsigned char *bytes = xmalloc((size_t)size);
  if (fread(bytes, 1, (size_t)size, f) != (size_t)size) abort();
  fclose(f);
  *len = (size_t)size;
  return bytes;
}

static int64_t c_binary_read(const char *path, size_t n) {
  size_t len;
  unsigned char *bytes = read_file(path, &len);
  if (len / 2 < n) n = len / 2;
  int64_t *vals = xmalloc(n * sizeof(int64_t));
  for (size_t i = 0; i < n; i++) vals[i] = (int16_t)(uint16_t)(bytes[2 * i] | bytes[2 * i + 1] << 8);
  int64_t acc = (int64_t)n;
  for (size_t i = 0; i < n; i++) acc = (acc * 31 + vals[i] + 32768) & HMASK;
  free(vals);
  free(bytes);
  return acc;
}

// The same read by index off the whole file's bytes (@PLN174 F3's twin: the reference reads
// the file into memory; loft maps it).
static int64_t c_binary_map(const char *path, size_t n) {
  size_t len;
  unsigned char *m = read_file(path, &len);
  if (len < 2 * n) abort();
  int64_t *vals = xmalloc(n * sizeof(int64_t));
  for (size_t i = 0; i < n; i++) {
    int64_t lo = m[2 * i], hi = m[2 * i + 1];
    int64_t v = lo + hi * 256;
    if (v >= 32768) v -= 65536;
    vals[i] = v;
  }
  int64_t acc = (int64_t)n;
  for (size_t i = 0; i < n; i++) acc = (acc * 31 + vals[i] + 32768) & HMASK;
  free(vals);
  free(m);
  return acc;
}

// ---- sort_floats: a polygon's crossings of each pixel row, selection-sorted ----

#define STAR_N 128

static void sort_floats(const double *v, size_t n, double *out) {
  unsigned char used[STAR_N] = {0};
  for (size_t k = 0; k < n; k++) {
    size_t best = n;
    double bestv = 0.0;
    for (size_t i = 0; i < n; i++) {
      if (!used[i] && (best == n || v[i] < bestv)) {
        best = i;
        bestv = v[i];
      }
    }
    out[k] = bestv;
    used[best] = 1;
  }
}

// The sorted crossings into `out` (room for `n`); returns how many.
static size_t row_crossings(const double *xs, const double *ys, size_t n, double yc, double *out) {
  double xcs[STAR_N];
  size_t count = 0, j = n - 1;
  for (size_t i = 0; i < n; i++) {
    double ax = xs[i], ay = ys[i], bx = xs[j], by = ys[j];
    if ((ay <= yc && by > yc) || (by <= yc && ay > yc)) {
      double t = (yc - ay) / (by - ay);
      xcs[count++] = ax + t * (bx - ax);
    }
    j = i;
  }
  sort_floats(xcs, count, out);
  return count;
}

static void star_xs(int64_t salt, double *xs) {
  for (int64_t k = 0; k < STAR_N; k++)
    xs[k] = 220.0 + (double)salt + (k % 2 == 0 ? 200.0 : 60.0) * cos((double)k * PI / 64.0);
}
static void star_ys(double *ys) {
  for (int64_t k = 0; k < STAR_N; k++) ys[k] = 220.0 + (k % 2 == 0 ? 200.0 : 60.0) * sin((double)k * PI / 64.0);
}

static int64_t c_sort_floats(const double *xs, const double *ys) {
  int64_t acc = 0;
  double sorted[STAR_N];
  for (int64_t py = 20; py < 420; py++) {
    size_t count = row_crossings(xs, ys, STAR_N, (double)py + 0.5, sorted);
    for (size_t i = 0; i < count; i++) acc = (acc * 31 + (int64_t)round(sorted[i] * 16.0) * ((int64_t)i + 1)) & HMASK;
  }
  return acc;
}

// ---- format_specs: width and precision, and upper-case hex ----

static int64_t c_format_specs(int64_t salt) {
  int64_t acc = 0;
  char s[64], m[32];
  for (int64_t f = 0; f < 20000; f++) {
    double altitude = 100.0 + (double)(f % 400) * 0.37 + (double)salt * 0.25;
    long long fps = 30 + f % 90;
    long long magic = 0x314E4752 + f * 17 + salt;
    int sl = snprintf(s, sizeof s, "%4.1f  FPS%3lld", altitude, fps);
    int ml = snprintf(m, sizeof m, "0x%llX", (unsigned long long)magic);
    acc = (acc * 31 + sl + s[2] + (int64_t)s[4] * 3 + (int64_t)s[sl - 1] * 5 + ml + (int64_t)m[ml - 1] * 7) & HMASK;
  }
  return acc;
}

// One routine: `n` timed ops on the input picked by the repetition's low bit `b`, folded into
// the program's sink, then its row with the canonical op's result.
#define ROUTINE(name, items, op, canonical)                                 \
  do {                                                                      \
    int64_t t0 = cref_now_us(), s = 0;                                      \
    for (int64_t r = 0; r < n; r++) {                                       \
      int64_t b = cref_black_box(r) & 1;                                    \
      s = cref_wrapping_add(s, (op));                                       \
    }                                                                       \
    int64_t us = cref_now_us() - t0;                                        \
    sink = cref_wrapping_add(sink, s);                                      \
    cref_row_line((name), n, us, (items), (canonical));                     \
  } while (0)

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  Sim sims[2] = {make_sim(0), make_sim(1)};
  Region rgns[2] = {make_region(0), make_region(1)};
  double *beds[2] = {make_bed(0), make_bed(1)};
  Texts names = make_names();
  Texts lines = make_source_lines();
  Texts rnames = make_region_names();
  double *fls[2] = {make_floats(0), make_floats(1)};
  size_t nbin = 150000;
  const char *tmp = getenv("TMPDIR");
  if (!tmp || !*tmp) tmp = "/tmp";
  char bins[2][4096];
  for (int i = 0; i < 2; i++) {
    snprintf(bins[i], sizeof bins[i], "%s/loft_bench18_region%d_c.bin", tmp, i);
    write_region_bin(bins[i], i, (int64_t)nbin);
  }
  double xss[2][STAR_N], ys[STAR_N];
  star_xs(0, xss[0]);
  star_xs(1, xss[1]);
  star_ys(ys);
  cref_header();
  int64_t sink = 0;

  ROUTINE("build_walls", 10201, c_build_walls(&sims[b]), c_build_walls(&sims[0]));
  ROUTINE("build_vis", 16 * 10201, c_vis(&sims[b]), c_vis(&sims[0]));
  ROUTINE("hydro_pitfill", 6400, c_pitfill(&rgns[b]), c_pitfill(&rgns[0]));
  ROUTINE("talus_relax", 1600, c_talus(beds[b]), c_talus(beds[0]));
  ROUTINE("slice_shrink", 3000, c_slice_shrink(&names, &lines, (size_t)b), c_slice_shrink(&names, &lines, 0));
  ROUTINE("char_roundtrip", 20000, c_char_roundtrip(&rnames, (size_t)b), c_char_roundtrip(&rnames, 0));
  ROUTINE("quadratic_out", NFLOATS, c_quadratic_out(fls[b]), c_quadratic_out(fls[0]));
  ROUTINE("binary_read", (int64_t)nbin, c_binary_read(bins[b], nbin), c_binary_read(bins[0], nbin));
  ROUTINE("binary_map", (int64_t)nbin, c_binary_map(bins[b], nbin), c_binary_map(bins[0], nbin));
  ROUTINE("sort_floats", 400, c_sort_floats(xss[b], ys), c_sort_floats(xss[0], ys));
  ROUTINE("format_specs", 20000, c_format_specs(b), c_format_specs(0));

  // The twins print no total here: the rows carry the times.
  printf("time: 0ms sink=%lld\n", (long long)cref_black_box(sink));

  for (int i = 0; i < 2; i++) {
    remove(bins[i]);
    free_sim(&sims[i]);
    free(rgns[i].hex_h);
    free(beds[i]);
    free(fls[i]);
  }
  texts_free(&names);
  texts_free(&lines);
  texts_free(&rnames);
  return 0;
}
