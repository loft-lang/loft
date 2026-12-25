// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 16: the shapes CONSUMER programs run — the C reference twin.
//
// Each routine is the same data layout and the same loop as bench.loft, written the way a C
// author writes it with libc alone: small structs returned by value, plain structs in arrays,
// a tagged union switched on, an open-addressing table on a two-integer key, a growable
// `float` buffer appended six at a time, a catalogue of records carrying heap strings rebuilt
// per call.  Same result per op; the hash column is the receipt.
#include "../cref.h"
#include <math.h>
#include <stdbool.h>

typedef struct {
  double x0, y0, x1, y1;
} Seg;

typedef struct {
  int64_t id, q, r, tq, tr, hp, energy, speed, cool, age, state, flags;
} Ent;

typedef struct {
  int64_t h_height, h_material, h_wall, h_flags;
} Hex;
typedef struct {
  int64_t cx, cy, cz;
  Hex *hexes;
} Chunk;
typedef struct {
  Chunk *chunks;
  size_t count;
} Map;

typedef struct {
  double x, y, z;
} V3;
typedef struct {
  double u, v;
} V2;
typedef struct {
  V3 pos, nrm;
  V2 uv;
} Vertex;
typedef struct {
  int64_t a, b, c;
} Tri;
typedef struct {
  Vertex *verts;
  size_t nverts, cverts;
  Tri *tris;
  size_t ntris, ctris;
} Mesh;

typedef enum { EDIT_SET_HEIGHT, EDIT_PAINT, EDIT_WALL } EditKind;
typedef struct {
  EditKind kind;
  int64_t q, r;
  union {
    int64_t h, mat, edge;
  } u;
} Edit;

typedef struct {
  int64_t id;
  char *name, *brief, *desc;
  int64_t weight, value, kind, tier;
} ItemDef;

typedef struct {
  int64_t a, b;
} Pair;

static void *xmalloc(size_t bytes) {
  void *p = malloc(bytes);
  if (!p) abort();
  return p;
}

// Room for `more` elements past `count` in a growable array: doubles when it runs out.
static void *reserve(void *items, size_t count, size_t more, size_t *cap, size_t elem) {
  if (count + more <= *cap) return items;
  size_t c = *cap ? *cap * 2 : 8;
  while (c < count + more) c *= 2;
  *cap = c;
  items = realloc(items, c * elem);
  if (!items) abort();
  return items;
}

static Seg *make_segs(int64_t count) {
  Seg *segs = xmalloc((size_t)count * sizeof(Seg));
  for (int64_t i = 0; i < count; i++) {
    double a = (double)i * 1.25;
    segs[i] = (Seg){a, (double)(i % 7) * 3.0, a + 2.5, (double)((i + 3) % 7) * 3.0};
  }
  return segs;
}

typedef struct {
  double dist;
  int64_t which;
} Nearest;

static Nearest nearest(const Seg *segs, int64_t count, double px, double py) {
  Nearest n = {1000000.0, -1};
  for (int64_t i = 0; i < count; i++) {
    const Seg *s = &segs[i];
    double dx = s->x1 - s->x0;
    double dy = s->y1 - s->y0;
    double t = ((px - s->x0) * dx + (py - s->y0) * dy) / (dx * dx + dy * dy);
    if (t < 0.0) t = 0.0;
    if (t > 1.0) t = 1.0;
    double ex = px - (s->x0 + dx * t);
    double ey = py - (s->y0 + dy * t);
    double d = sqrt(ex * ex + ey * ey);
    if (d < n.dist) {
      n.dist = d;
      n.which = i;
    }
  }
  return n;
}

static int64_t c_tuple_kernel(const Seg *segs, int64_t count, int64_t salt) {
  double acc = 0.0;
  int64_t hits = 0;
  for (int64_t c = 0; c < 1024; c++) {
    double px = (double)(c % 32) * 1.5 + (double)salt * 0.25;
    double py = (double)(c / 32) * 0.75;
    Nearest n = nearest(segs, count, px, py);
    acc += n.dist;
    hits += n.which;
  }
  return llround(acc * 16.0) + hits;
}

static int64_t *make_tiles(int64_t w, int64_t h) {
  int64_t *tiles = xmalloc((size_t)(w * h) * sizeof(int64_t));
  for (int64_t i = 0; i < w * h; i++) tiles[i] = ((i % w) * 7 + (i / w) * 13) % 11 == 0;
  return tiles;
}

static int64_t c_fov(const int64_t *tiles, int64_t *vis, int64_t w, int64_t salt) {
  int64_t oq = 50 + salt, orr = 50, seen = 0;
  for (int64_t r = 40; r < 61; r++) {
    for (int64_t q = 40 + salt; q < 61 + salt; q++) {
      int64_t dq = q - oq, dr = r - orr;
      if (dq * dq + dr * dr > 100) continue;
      int64_t n = llabs(dq) > llabs(dr) ? llabs(dq) : llabs(dr);
      int64_t clear = 1;
      for (int64_t k = 1; k < n; k++) {
        int64_t rq = (oq * n + dq * k + n / 2) / n;
        int64_t rr = (orr * n + dr * k + n / 2) / n;
        if (tiles[rr * w + rq] == 1) {
          clear = 0;
          break;
        }
      }
      vis[r * w + q] = clear;
      seen += clear;
    }
  }
  return seen;
}

static Pair nbr(int64_t q, int64_t r, int d) {
  int64_t odd = r & 1;
  switch (d) {
    case 0: return (Pair){q + 1, r};
    case 1: return (Pair){q - 1, r};
    case 2: return (Pair){q + odd, r - 1};
    case 3: return (Pair){q + odd - 1, r - 1};
    case 4: return (Pair){q + odd, r + 1};
    default: return (Pair){q + odd - 1, r + 1};
  }
}

static int64_t c_flow(const int64_t *tiles, int64_t w, int64_t h, int64_t salt) {
  // Every cell enters the frontier at most once, so both arrays are the grid's size.
  int64_t *flow = xmalloc((size_t)(w * h) * sizeof(int64_t));
  int64_t *frontier = xmalloc((size_t)(w * h) * sizeof(int64_t));
  for (int64_t i = 0; i < w * h; i++) flow[i] = -1;
  int64_t start = 50 * w + 50 + salt;
  int64_t head = 0, tail = 0, total = 0;
  flow[start] = 0;
  frontier[tail++] = start;
  while (head < tail) {
    int64_t cur = frontier[head++];
    int64_t cd = flow[cur];
    int64_t cq = cur % w, cr = cur / w;
    for (int d = 0; d < 6; d++) {
      Pair p = nbr(cq, cr, d);
      if (p.a < 0 || p.a >= w || p.b < 0 || p.b >= h) continue;
      int64_t ni = p.b * w + p.a;
      if (tiles[ni] == 1 || flow[ni] >= 0) continue;
      flow[ni] = cd + 1;
      total += cd + 1;
      frontier[tail++] = ni;
    }
  }
  free(flow);
  free(frontier);
  return total + tail;
}

static int64_t sign(int64_t v) { return (v > 0) - (v < 0); }

static int64_t c_entity_tick(int64_t salt) {
  enum { ENTS = 60 };
  Ent ents[ENTS];
  for (int64_t i = 0; i < ENTS; i++)
    ents[i] = (Ent){.id = i, .q = (i * 7) % 40, .r = (i * 11) % 40, .tq = (i * 3 + salt) % 40, .tr = (i * 5) % 40,
                    .hp = 20, .energy = 0, .speed = 30 + i % 50, .cool = i % 4, .age = 0, .state = 0, .flags = 0};
  for (int tick = 0; tick < 50; tick++) {
    for (int i = 0; i < ENTS; i++) {
      Ent *e = &ents[i];
      e->energy += e->speed;
      if (e->cool > 0) e->cool--;
      if (e->energy >= 100) {
        e->energy -= 100;
        int64_t nq = e->q + sign(e->tq - e->q);
        int64_t nr = e->r + sign(e->tr - e->r);
        bool taken = false;
        for (int o = 0; o < ENTS; o++) {
          if (ents[o].id != e->id && ents[o].q == nq && ents[o].r == nr) {
            taken = true;
            break;
          }
        }
        if (!taken) {
          e->q = nq;
          e->r = nr;
          e->state = 1;
        } else {
          e->state = 2;
          e->flags++;
        }
      }
      e->age++;
    }
  }
  int64_t acc = 0;
  for (int i = 0; i < ENTS; i++) acc += ents[i].q * 31 + ents[i].r + ents[i].flags;
  return acc;
}

static Map make_map(void) {
  Map m = {xmalloc(16 * sizeof(Chunk)), 0};
  for (int64_t cy = 0; cy < 4; cy++) {
    for (int64_t cx = 0; cx < 4; cx++) {
      Hex *hexes = xmalloc(1024 * sizeof(Hex));
      for (int64_t i = 0; i < 1024; i++) hexes[i] = (Hex){(i * 3 + cx * 5 + cy * 7) % 17, 0, 0, 0};
      m.chunks[m.count++] = (Chunk){cx, cy, 0, hexes};
    }
  }
  return m;
}

static void map_free(Map *m) {
  for (size_t i = 0; i < m->count; i++) free(m->chunks[i].hexes);
  free(m->chunks);
}

static int64_t map_get(const Map *m, int64_t q, int64_t r) {
  int64_t cx = q / 32, cy = r / 32;
  for (size_t i = 0; i < m->count; i++) {
    const Chunk *c = &m->chunks[i];
    if (c->cx == cx && c->cy == cy && c->cz == 0) return c->hexes[(r % 32) * 32 + q % 32].h_height;
  }
  return -1;
}

static void map_set(Map *m, int64_t q, int64_t r, int64_t mat) {
  int64_t cx = q / 32, cy = r / 32;
  for (size_t i = 0; i < m->count; i++) {
    Chunk *c = &m->chunks[i];
    if (c->cx == cx && c->cy == cy && c->cz == 0) {
      c->hexes[(r % 32) * 32 + q % 32].h_material = mat;
      return;
    }
  }
}

static int64_t c_chunk_lookup(Map *m, int64_t salt) {
  int64_t acc = 0;
  int64_t state = 12345 + salt;
  for (int64_t i = 0; i < 20000; i++) {
    state = (state * 1103515245 + 12345) & 2147483647;
    int64_t q = (state >> 8) % 128;
    int64_t r = (state >> 16) % 128;
    acc += map_get(m, q, r);
    if (i % 4 == 0) map_set(m, q, r, (i + salt) & 7);
  }
  return acc;
}

static void mesh_vertex(Mesh *m, Vertex v) {
  m->verts = reserve(m->verts, m->nverts, 1, &m->cverts, sizeof(Vertex));
  m->verts[m->nverts++] = v;
}

static void mesh_tri(Mesh *m, Tri t) {
  m->tris = reserve(m->tris, m->ntris, 1, &m->ctris, sizeof(Tri));
  m->tris[m->ntris++] = t;
}

static void mesh_free(Mesh *m) {
  free(m->verts);
  free(m->tris);
}

static Mesh emit_mesh(int64_t hexes, int64_t salt) {
  static const double ox[6] = {1.0, 0.5, -0.5, -1.0, -0.5, 0.5};
  static const double oz[6] = {0.0, 0.866, 0.866, 0.0, -0.866, -0.866};
  const V3 up = {0.0, 1.0, 0.0};
  Mesh m = {0};
  for (int64_t i = 0; i < hexes; i++) {
    double bx = (double)(i % 32) * 1.5;
    double bz = (double)(i / 32) * 1.732 + (double)salt * 0.5;
    double by = (double)((i * 7) % 5) * 0.25;
    int64_t base = (int64_t)m.nverts;
    mesh_vertex(&m, (Vertex){{bx, by, bz}, up, {0.5, 0.5}});
    for (int64_t k = 0; k < 6; k++) {
      mesh_vertex(&m, (Vertex){{bx + ox[k], by, bz + oz[k]}, up, {ox[k] * 0.5 + 0.5, oz[k] * 0.5 + 0.5}});
      mesh_tri(&m, (Tri){base, base + 1 + k, base + 1 + (k + 1) % 6});
    }
  }
  return m;
}

static int64_t c_mesh_emit(int64_t salt) {
  Mesh m = emit_mesh(1024, salt);
  int64_t result = (int64_t)m.nverts + (int64_t)m.ntris + llround(m.verts[m.nverts - 1].pos.z * 8.0) +
                   m.tris[m.ntris - 1].c;
  mesh_free(&m);
  return result;
}

static int64_t c_mesh_aabb(const Mesh *m, int64_t salt) {
  double lox = 1000000.0, hix = -1000000.0;
  double loy = 1000000.0, hiy = -1000000.0;
  double loz = 1000000.0, hiz = -1000000.0;
  for (size_t i = 0; i < m->nverts; i++) {
    const V3 *p = &m->verts[i].pos;
    if (p->x < lox) lox = p->x;
    if (p->x > hix) hix = p->x;
    if (p->y < loy) loy = p->y;
    if (p->y > hiy) hiy = p->y;
    if (p->z < loz) loz = p->z;
    if (p->z > hiz) hiz = p->z;
  }
  return llround(((hix - lox) + (hiy - loy) + (hiz - loz)) * 16.0) + salt;
}

static int64_t c_enum_match(int64_t salt) {
  enum { EDITS = 3000, CELLS = 4096 };
  Edit *edits = xmalloc(EDITS * sizeof(Edit));
  for (int64_t i = 0; i < EDITS; i++) {
    Edit *e = &edits[i];
    e->q = (i * 7 + salt) % 64;
    e->r = (i * 13) % 64;
    switch (i % 3) {
      case 0:
        e->kind = EDIT_SET_HEIGHT;
        e->u.h = i % 19;
        break;
      case 1:
        e->kind = EDIT_PAINT;
        e->u.mat = i % 5;
        break;
      default:
        e->kind = EDIT_WALL;
        e->u.edge = i % 6;
        break;
    }
  }
  int64_t *heights = calloc(CELLS, sizeof(int64_t));
  int64_t *mats = calloc(CELLS, sizeof(int64_t));
  if (!heights || !mats) abort();
  int64_t walls = 0;
  for (int64_t i = 0; i < EDITS; i++) {
    const Edit *e = &edits[i];
    switch (e->kind) {
      case EDIT_SET_HEIGHT: heights[e->r * 64 + e->q] = e->u.h; break;
      case EDIT_PAINT: mats[e->r * 64 + e->q] = e->u.mat; break;
      case EDIT_WALL: walls += e->u.edge + e->q - e->r; break;
    }
  }
  int64_t acc = walls;
  for (int i = 0; i < CELLS; i++) acc += heights[i] * 3 + mats[i];
  free(edits);
  free(heights);
  free(mats);
  return acc;
}

// A table on a two-integer key: open addressing, linear probing, grown at 3/4, and removal by
// shifting the run that follows back (no tombstones).
typedef struct {
  Pair key;
  int64_t value;
  bool used;
} PairSlot;
typedef struct {
  PairSlot *slots;
  size_t cap, count;
} PairMap;

static size_t pair_home(const PairMap *m, Pair k) {
  uint64_t h = ((uint64_t)k.a * 0x9E3779B97F4A7C15ULL) ^ (uint64_t)k.b;
  h *= 0xFF51AFD7ED558CCDULL;
  return (size_t)(h >> 32) & (m->cap - 1);
}

// The slot holding `k`, or the free one where it belongs.
static PairSlot *pair_probe(const PairMap *m, Pair k) {
  size_t i = pair_home(m, k);
  while (m->slots[i].used && (m->slots[i].key.a != k.a || m->slots[i].key.b != k.b)) i = (i + 1) & (m->cap - 1);
  return &m->slots[i];
}

static void pair_grow(PairMap *m) {
  PairMap old = *m;
  m->cap = old.cap ? old.cap * 2 : 16;
  m->slots = calloc(m->cap, sizeof(PairSlot));
  if (!m->slots) abort();
  for (size_t i = 0; i < old.cap; i++)
    if (old.slots[i].used) *pair_probe(m, old.slots[i].key) = old.slots[i];
  free(old.slots);
}

// The slot for `k`; `used` is false when the key is new (the caller fills it in by pair_add).
static PairSlot *pair_entry(PairMap *m, Pair k) {
  if (m->count * 4 >= m->cap * 3) pair_grow(m);
  return pair_probe(m, k);
}

static void pair_add(PairMap *m, PairSlot *s, Pair k, int64_t value) {
  *s = (PairSlot){k, value, true};
  m->count++;
}

static const PairSlot *pair_find(const PairMap *m, Pair k) {
  if (!m->cap) return NULL;
  const PairSlot *s = pair_probe(m, k);
  return s->used ? s : NULL;
}

static void pair_remove(PairMap *m, Pair k) {
  if (!m->cap) return;
  PairSlot *s = pair_probe(m, k);
  if (!s->used) return;
  size_t mask = m->cap - 1;
  size_t hole = (size_t)(s - m->slots);
  for (size_t j = (hole + 1) & mask; m->slots[j].used; j = (j + 1) & mask) {
    size_t home = pair_home(m, m->slots[j].key);
    // Move slot j into the hole unless its home lies cyclically in (hole, j].
    if (((j - home) & mask) >= ((j - hole) & mask)) {
      m->slots[hole] = m->slots[j];
      hole = j;
    }
  }
  m->slots[hole].used = false;
  m->count--;
}

static int64_t c_composite_hash(int64_t salt) {
  PairMap painted = {0};
  for (int64_t line = 0; line < 40; line++) {
    for (int64_t s = 0; s < 50; s++) {
      Pair key = {line * 3 + s + salt, (line * 5 + s * 2) % 97};
      PairSlot *slot = pair_entry(&painted, key);
      if (slot->used)
        slot->value = (slot->value + 1) % 7;
      else
        pair_add(&painted, slot, key, (line + s) % 7);
    }
  }
  for (int64_t line = 0; line < 40; line++) {
    for (int64_t s = 0; s < 50; s++) {
      if ((line + s) % 3 == 0) pair_remove(&painted, (Pair){line * 3 + s + salt, (line * 5 + s * 2) % 97});
    }
  }
  int64_t acc = 0;
  for (int64_t line = 0; line < 40; line++) {
    for (int64_t s = 0; s < 50; s++) {
      const PairSlot *slot = pair_find(&painted, (Pair){line * 3 + s + salt, (line * 5 + s * 2) % 97});
      if (slot) acc += slot->value + 10;
    }
  }
  free(painted.slots);
  return acc;
}

static int64_t c_f32_build(int64_t salt) {
  float *buf = NULL;
  size_t len = 0, cap = 0;
  for (int64_t h = 0; h < 1024; h++) {
    float bx = (float)(h % 32);
    float bz = (float)(h / 32 + salt);
    for (int t = 0; t < 18; t++) {
      float a = (float)t * 0.125f;
      const float corners[3][6] = {
          {bx, a, bz, 0.0f, 1.0f, 0.0f},
          {bx + 1.0f, a, bz, 0.0f, 1.0f, 0.0f},
          {bx, a, bz + 1.0f, 0.0f, 1.0f, 0.0f},
      };
      for (int c = 0; c < 3; c++) {
        buf = reserve(buf, len, 6, &cap, sizeof(float));
        memcpy(buf + len, corners[c], sizeof corners[c]);
        len += 6;
      }
    }
  }
  int64_t result = (int64_t)len + llround((double)buf[len - 4] * 4.0);
  free(buf);
  return result;
}

// A formatted string on the heap.
static char *text(const char *fmt, int64_t a, int64_t b) {
  char buf[64];
  int len = snprintf(buf, sizeof buf, fmt, (long long)a, (long long)b);
  char *s = xmalloc((size_t)len + 1);
  memcpy(s, buf, (size_t)len + 1);
  return s;
}

enum { ITEMS = 64 };

static ItemDef *game_items(int64_t salt) {
  ItemDef *items = xmalloc(ITEMS * sizeof(ItemDef));
  for (int64_t i = 0; i < ITEMS; i++)
    items[i] = (ItemDef){.id = i, .name = text("item-%lld", i + salt, 0), .brief = text("i%lld", i, 0),
                         .desc = text("A thing numbered %lld of tier %lld", i, i % 5),
                         .weight = i % 9, .value = i * 3 + salt, .kind = i % 4, .tier = i % 5};
  return items;
}

static void items_free(ItemDef *items) {
  for (int i = 0; i < ITEMS; i++) {
    free(items[i].name);
    free(items[i].brief);
    free(items[i].desc);
  }
  free(items);
}

static int64_t c_catalog(int64_t salt) {
  int64_t acc = 0;
  for (int d = 0; d < ITEMS; d++) {
    ItemDef *items = game_items(salt);
    acc += (int64_t)strlen(items[d].brief) + items[d].value;
    items_free(items);
  }
  return acc;
}

// Time `n` repetitions of `op` (which may use `salt`, the repetition's parity) into `sink`,
// then print the routine's row: `hash` is `canon`.
#define MEASURE(name, items, op, canon)                     \
  do {                                                      \
    int64_t t0 = cref_now_us(), s = 0;                      \
    for (int64_t r = 0; r < n; r++) {                       \
      int64_t salt = cref_black_box(r) & 1;                 \
      s = cref_wrapping_add(s, op);                         \
    }                                                       \
    int64_t us = cref_now_us() - t0;                        \
    sink = cref_wrapping_add(sink, s);                      \
    cref_row_line(name, n, us, items, canon);               \
  } while (0)

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 40);
  enum { SEGS = 40, W = 101, H = 101 };
  Seg *segs = make_segs(SEGS);
  int64_t *tiles = make_tiles(W, H);
  int64_t *vis = calloc(W * H, sizeof(int64_t));
  if (!vis) abort();
  Map map = make_map();
  Mesh mesh = emit_mesh(1024, 0);
  cref_header();
  int64_t sink = 0;

  MEASURE("tuple_kernel", 1024, c_tuple_kernel(segs, SEGS, salt), c_tuple_kernel(segs, SEGS, 0));
  MEASURE("fov_rays", 441, c_fov(tiles, vis, W, salt), c_fov(tiles, vis, W, 0));
  MEASURE("bfs_flow", 10201, c_flow(tiles, W, H, salt), c_flow(tiles, W, H, 0));
  MEASURE("entity_tick", 3000, c_entity_tick(salt), c_entity_tick(0));
  MEASURE("chunk_lookup", 20000, c_chunk_lookup(&map, salt), c_chunk_lookup(&map, 0));
  MEASURE("mesh_emit", 1024, c_mesh_emit(salt), c_mesh_emit(0));
  MEASURE("mesh_aabb", 7168, c_mesh_aabb(&mesh, salt), c_mesh_aabb(&mesh, 0));
  MEASURE("enum_match", 3000, c_enum_match(salt), c_enum_match(0));
  MEASURE("composite_hash", 2000, c_composite_hash(salt), c_composite_hash(0));
  MEASURE("f32_build", 1024 * 18 * 18, c_f32_build(salt), c_f32_build(0));
  MEASURE("catalog_churn", 64, c_catalog(salt), c_catalog(0));

  cref_time_line(0, sink);
  free(segs);
  free(tiles);
  free(vis);
  map_free(&map);
  mesh_free(&mesh);
  return 0;
}
