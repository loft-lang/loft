// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 17: the hot loops of the two loft GAMES, moros and dryopea — the C reference twin.
//
// Each routine is the same data layout and the same loop as bench.loft, written the way a C
// author writes it with libc alone: small structs passed by value, `const Map *` / `Map *`,
// growable arrays, buttons whose labels point at literals and a status line `snprintf`ed into
// a fixed buffer, a decimal name + a linear `strcmp` find, an open-addressing table on a
// `(q, r)` key (walked through a snapshot sorted by key, the order loft promises for a hash),
// `memmove` for the timeline, and a hand-written JSON writer and parser that produce and read
// the byte-identical text loft's `"{m:j}"` writes.  Same result per op; the hash column is the
// receipt.
#include "../cref.h"
#include <errno.h>
#include <math.h>
#include <stdbool.h>

// ── growable arrays and text ──────────────────────────────────────────────────────────
static void *xrealloc(void *p, size_t n) {
  p = realloc(p, n ? n : 1);
  if (!p) abort();
  return p;
}

#define VEC(T) \
  struct { \
    T *v; \
    size_t n, cap; \
  }
// A pointer to a new last element (not initialised).
#define VEC_PUSH(a) \
  (((a).n == (a).cap \
        ? (void)((a).cap = (a).cap ? (a).cap * 2 : 8, (a).v = xrealloc((a).v, (a).cap * sizeof *(a).v)) \
        : (void)0), \
   &(a).v[(a).n++])

static char *xstrdup(const char *s) {
  size_t n = strlen(s) + 1;
  return memcpy(xrealloc(NULL, n), s, n);
}
// "<prefix><i>", owned.
static char *name_n(const char *prefix, int64_t i) {
  char t[48];
  snprintf(t, sizeof t, "%s%lld", prefix, (long long)i);
  return xstrdup(t);
}
// A text field that was never set is NULL and reads as empty.
static int64_t slen(const char *s) { return s ? (int64_t)strlen(s) : 0; }

// Every value rounded here is small; the cast is in range.
static int64_t round_i64(double x) { return (int64_t)round(x); }

// ── moros_map types ───────────────────────────────────────────────────────────────────
typedef struct {
  int64_t ha_q, ha_r, ha_cy;
} HexAddress;

typedef struct {
  int64_t h_height, h_material, h_item, h_item_rotation, h_wall_n, h_wall_ne, h_wall_se;
} Hex;
typedef VEC(Hex) HexVec;

typedef struct {
  int64_t ck_cx, ck_cy, ck_cz;
  HexVec ck_hexes;
} Chunk;

typedef struct {
  char *md_name, *md_category, *md_stair_kind;
  int64_t md_texture, md_tint_r, md_tint_g, md_tint_b, md_walkable, md_swimmable, md_climbable, md_slippery, md_loud;
} MaterialDef;

typedef struct {
  char *wd_name, *wd_body, *wd_base;
  double wd_thickness;
  int64_t wd_texture, wd_tint_r, wd_tint_g, wd_tint_b;
} WallDef;

typedef struct {
  char *id_name, *id_kind;
  int64_t id_model, id_symmetric;
  double id_arc_radius;
} ItemDef;

typedef struct {
  HexAddress sp_hex;
  char *sp_kind;
  int64_t sp_creature, sp_npc_id, sp_count, sp_facing;
  char *sp_condition;
} SpawnPoint;

typedef struct {
  HexAddress wp_hex;
  char *wp_activity;
  int64_t wp_time_start, wp_time_end, wp_facing;
  char *wp_note;
} NpcWaypoint;
typedef VEC(NpcWaypoint) WaypointVec;

typedef struct {
  int64_t nr_npc_id;
  char *nr_name;
  int64_t nr_creature;
  WaypointVec nr_waypoints;
} NpcRoutine;

typedef VEC(Chunk) ChunkVec;
typedef VEC(MaterialDef) MaterialVec;
typedef VEC(WallDef) WallVec;
typedef VEC(ItemDef) ItemVec;
typedef VEC(SpawnPoint) SpawnVec;
typedef VEC(NpcRoutine) RoutineVec;

typedef struct {
  char *m_name;
  ChunkVec m_chunks;
  MaterialVec m_material_palette;
  WallVec m_wall_palette;
  ItemVec m_item_palette;
  SpawnVec m_spawn_points;
  RoutineVec m_npc_routines;
} Map;

// Each `*_clear` releases the elements and the array, leaving an empty one.
static void chunks_clear(ChunkVec *v) {
  for (size_t i = 0; i < v->n; i++) free(v->v[i].ck_hexes.v);
  free(v->v);
  *v = (ChunkVec){0};
}
static void materials_clear(MaterialVec *v) {
  for (size_t i = 0; i < v->n; i++) {
    free(v->v[i].md_name);
    free(v->v[i].md_category);
    free(v->v[i].md_stair_kind);
  }
  free(v->v);
  *v = (MaterialVec){0};
}
static void walls_clear(WallVec *v) {
  for (size_t i = 0; i < v->n; i++) {
    free(v->v[i].wd_name);
    free(v->v[i].wd_body);
    free(v->v[i].wd_base);
  }
  free(v->v);
  *v = (WallVec){0};
}
static void items_clear(ItemVec *v) {
  for (size_t i = 0; i < v->n; i++) {
    free(v->v[i].id_name);
    free(v->v[i].id_kind);
  }
  free(v->v);
  *v = (ItemVec){0};
}
static void spawns_clear(SpawnVec *v) {
  for (size_t i = 0; i < v->n; i++) {
    free(v->v[i].sp_kind);
    free(v->v[i].sp_condition);
  }
  free(v->v);
  *v = (SpawnVec){0};
}
static void waypoints_clear(WaypointVec *v) {
  for (size_t i = 0; i < v->n; i++) {
    free(v->v[i].wp_activity);
    free(v->v[i].wp_note);
  }
  free(v->v);
  *v = (WaypointVec){0};
}
static void routines_clear(RoutineVec *v) {
  for (size_t i = 0; i < v->n; i++) {
    free(v->v[i].nr_name);
    waypoints_clear(&v->v[i].nr_waypoints);
  }
  free(v->v);
  *v = (RoutineVec){0};
}
static void map_free(Map *m) {
  free(m->m_name);
  m->m_name = NULL;
  chunks_clear(&m->m_chunks);
  materials_clear(&m->m_material_palette);
  walls_clear(&m->m_wall_palette);
  items_clear(&m->m_item_palette);
  spawns_clear(&m->m_spawn_points);
  routines_clear(&m->m_npc_routines);
}

// ── graphics math / mesh types ────────────────────────────────────────────────────────
typedef struct {
  double x, y;
} Vec2;
typedef struct {
  double x, y, z;
} Vec3;
typedef struct {
  Vec3 pos, normal;
  Vec2 uv;
} Vertex;
typedef struct {
  int64_t a, b, c;
} Triangle;
typedef struct {
  char name[24];
  VEC(Vertex) vertices;
  VEC(Triangle) triangles;
} Mesh;
typedef VEC(Mesh) MeshVec;

static Vec2 vec2(double x, double y) { return (Vec2){x, y}; }
static Vec3 vec3(double x, double y, double z) { return (Vec3){x, y, z}; }

#define HEX_WIDTH 1.7320508
#define HEX_ROW_HEIGHT 1.5
#define HEIGHT_SCALE 0.25
#define STEP_UP_LIMIT 0.5

// ── moros_map: address helpers and hex access ─────────────────────────────────────────
static int64_t chunk_idx_32(int64_t v) {
  int64_t vr = v % 32;
  return vr < 0 ? (v - vr - 32) / 32 : (v - vr) / 32;
}

static int64_t hex_idx_32(int64_t v) {
  int64_t vr = v % 32;
  return vr < 0 ? vr + 32 : vr;
}

static Chunk *map_find_chunk(const Map *m, int64_t cx, int64_t cy, int64_t cz) {
  for (size_t i = 0; i < m->m_chunks.n; i++) {
    Chunk *c = &m->m_chunks.v[i];
    if (c->ck_cx == cx && c->ck_cy == cy && c->ck_cz == cz) return c;
  }
  return NULL;
}

static Chunk *map_ensure_chunk(Map *m, int64_t q, int64_t r, int64_t cy) {
  int64_t cx = chunk_idx_32(q), cz = chunk_idx_32(r);
  Chunk *c = map_find_chunk(m, cx, cy, cz);
  if (c) return c;
  c = VEC_PUSH(m->m_chunks);
  *c = (Chunk){.ck_cx = cx, .ck_cy = cy, .ck_cz = cz};
  c->ck_hexes.v = xrealloc(NULL, 1024 * sizeof(Hex));
  memset(c->ck_hexes.v, 0, 1024 * sizeof(Hex));
  c->ck_hexes.n = c->ck_hexes.cap = 1024;
  return c;
}

static void map_set_hex(Map *m, int64_t q, int64_t r, int64_t cy, Hex h) {
  Chunk *c = map_ensure_chunk(m, q, r, cy);
  size_t idx = (size_t)(hex_idx_32(q) * 32 + hex_idx_32(r));
  if (idx < c->ck_hexes.n) c->ck_hexes.v[idx] = h;
}

static Hex map_get_hex(const Map *m, int64_t q, int64_t r, int64_t cy) {
  const Chunk *c = map_find_chunk(m, chunk_idx_32(q), cy, chunk_idx_32(r));
  size_t idx = (size_t)(hex_idx_32(q) * 32 + hex_idx_32(r));
  if (c && idx < c->ck_hexes.n) return c->ck_hexes.v[idx];
  return (Hex){0};
}

static void map_set_height(Map *m, int64_t q, int64_t r, int64_t cy, int64_t height) {
  Hex cur = map_get_hex(m, q, r, cy);
  cur.h_height = height;
  map_set_hex(m, q, r, cy, cur);
}

static int64_t iabs64(int64_t v) { return v < 0 ? -v : v; }

static int64_t hex_distance(int64_t q1, int64_t r1, int64_t q2, int64_t r2) {
  int64_t dq = iabs64(q2 - q1), dr = iabs64(r2 - r1), ds = iabs64((q2 + r2) - (q1 + r1));
  int64_t d = dr > ds ? dr : ds;
  return dq > d ? dq : d;
}

static int64_t lerp_int(int64_t a, int64_t b, int64_t i, int64_t n) { return n == 0 ? a : a + (b - a) * i / n; }

static Map make_map(int64_t salt) {
  Map m = {.m_name = xstrdup("harbour \"east\" v2")};
  for (int64_t cz = 0; cz < 2; cz++) {
    for (int64_t cx = 0; cx < 2; cx++) {
      Chunk *c = VEC_PUSH(m.m_chunks);
      *c = (Chunk){.ck_cx = cx, .ck_cy = 0, .ck_cz = cz};
      c->ck_hexes.v = xrealloc(NULL, 1024 * sizeof(Hex));
      c->ck_hexes.n = c->ck_hexes.cap = 1024;
      for (int64_t i = 0; i < 1024; i++) {
        int64_t q = cx * 32 + i / 32, r = cz * 32 + i % 32;
        c->ck_hexes.v[i] = (Hex){
            .h_height = 10 + ((q * 3 + r * 5 + salt) % 17) / 4,
            .h_material = (q + r * 3 + salt) % 10,
            .h_item = (q * 7 + r) % 5,
            .h_item_rotation = (q + r) % 24,
            .h_wall_n = (q * 5 + r * 3) % 11 == 0 ? 1 + salt : 0,
            .h_wall_ne = (q + r * 7 + salt) % 13 == 0 ? 2 : 0,
            .h_wall_se = (q * 2 + r + salt) % 17 == 0 ? 3 : 0,
        };
      }
    }
  }
  for (int64_t i = 0; i < 10; i++) {
    *VEC_PUSH(m.m_material_palette) = (MaterialDef){
        .md_name = name_n("mat", i), .md_category = xstrdup(i % 4 == 3 ? "stair" : "ground"),
        .md_stair_kind = xstrdup("none"), .md_texture = i + 1, .md_tint_r = 200 + i, .md_tint_g = 150 + i,
        .md_tint_b = 100 + i, .md_walkable = 1, .md_swimmable = i % 2, .md_climbable = 0,
        .md_slippery = i % 3 / 2, .md_loud = 0,
    };
  }
  for (int64_t i = 0; i < 5; i++) {
    *VEC_PUSH(m.m_wall_palette) = (WallDef){
        .wd_name = name_n("wall", i), .wd_body = xstrdup("SOLID"), .wd_base = xstrdup("stone"),
        .wd_thickness = 0.25 * (double)(i + 1), .wd_texture = 20 + i, .wd_tint_r = 90, .wd_tint_g = 80 + i,
        .wd_tint_b = 70,
    };
  }
  for (int64_t i = 0; i < 4; i++) {
    *VEC_PUSH(m.m_item_palette) = (ItemDef){
        .id_name = name_n("item", i), .id_kind = xstrdup("crate"), .id_model = 30 + i, .id_symmetric = i % 2,
        .id_arc_radius = 0.5 + (double)i,
    };
  }
  for (int64_t i = 0; i < 6; i++) {
    *VEC_PUSH(m.m_spawn_points) = (SpawnPoint){
        .sp_hex = {3 + i * 9, 5 + i * 7, 0}, .sp_kind = xstrdup("npc"), .sp_creature = i % 3,
        .sp_npc_id = 100 + i, .sp_count = 1 + i % 2, .sp_facing = i % 6, .sp_condition = xstrdup("day"),
    };
  }
  for (int64_t i = 0; i < 3; i++) {
    NpcRoutine *nr = VEC_PUSH(m.m_npc_routines);
    *nr = (NpcRoutine){.nr_npc_id = 100 + i, .nr_name = name_n("npc", i), .nr_creature = i};
    for (int64_t k = 0; k < 4; k++) {
      *VEC_PUSH(nr->nr_waypoints) = (NpcWaypoint){
          .wp_hex = {10 + k * 5, 20 + i * 3, 0}, .wp_activity = xstrdup("walk"), .wp_time_start = k * 60,
          .wp_time_end = k * 60 + 45, .wp_facing = k % 6, .wp_note = xstrdup(""),
      };
    }
  }
  return m;
}

// ── moros_render: world <-> hex ───────────────────────────────────────────────────────
static Vec3 hex_to_world(int64_t q, int64_t r, int64_t height) {
  double x = (double)q * HEX_WIDTH + (double)(r % 2) * (HEX_WIDTH / 2.0);
  double y = (double)height * HEIGHT_SCALE;
  double z = (double)r * HEX_ROW_HEIGHT;
  return vec3(x, y, z);
}

static HexAddress world_to_hex(double wx, double wz) {
  int64_t r_int = round_i64(wz / HEX_ROW_HEIGHT);
  double off = r_int % 2 == 0 ? 0.0 : HEX_WIDTH / 2.0;
  int64_t q = round_i64((wx - off) / HEX_WIDTH);
  return (HexAddress){q, r_int, 0};
}

// ── moros_sim collide: resolve_move ───────────────────────────────────────────────────
static int64_t edge_direction(int64_t from_q, int64_t from_r, int64_t to_q, int64_t to_r) {
  int64_t dq = to_q - from_q, dr = to_r - from_r;
  if (dq == 0 && dr == -1) return 0;
  if (dq == 1 && dr == -1) return 1;
  if (dq == 1 && dr == 0) return 2;
  if (dq == 0 && dr == 1) return 3;
  if (dq == -1 && dr == 1) return 4;
  if (dq == -1 && dr == 0) return 5;
  return -1;
}

static int64_t wall_value_on_edge(const Map *map, int64_t fq, int64_t fr, int64_t tq, int64_t tr, int64_t cy) {
  switch (edge_direction(fq, fr, tq, tr)) {
    case 0: return map_get_hex(map, fq, fr, cy).h_wall_n;
    case 1: return map_get_hex(map, fq, fr, cy).h_wall_ne;
    case 2: return map_get_hex(map, fq, fr, cy).h_wall_se;
    case 3: return map_get_hex(map, fq, fr + 1, cy).h_wall_n;
    case 4: return map_get_hex(map, fq - 1, fr + 1, cy).h_wall_ne;
    case 5: return map_get_hex(map, fq - 1, fr, cy).h_wall_se;
    default: return 0;
  }
}

static bool blocked_by_wall(const Map *map, int64_t fq, int64_t fr, int64_t tq, int64_t tr, int64_t cy) {
  return wall_value_on_edge(map, fq, fr, tq, tr, cy) != 0;
}

static double floor_y_at(const Map *map, double wx, double wz) {
  HexAddress a = world_to_hex(wx, wz);
  return (double)map_get_hex(map, a.ha_q, a.ha_r, 0).h_height * HEIGHT_SCALE;
}

static bool move_blocked(const Map *map, Vec3 fr, Vec3 to) {
  HexAddress a = world_to_hex(fr.x, fr.z);
  HexAddress b = world_to_hex(to.x, to.z);
  if (a.ha_q == b.ha_q && a.ha_r == b.ha_r) return false;
  double fy_to = floor_y_at(map, to.x, to.z);
  double fy_fr = floor_y_at(map, fr.x, fr.z);
  if ((fy_to - fy_fr) > STEP_UP_LIMIT) return true;
  return blocked_by_wall(map, a.ha_q, a.ha_r, b.ha_q, b.ha_r, 0);
}

typedef struct {
  Vec3 mr_pos;
  double mr_vel_y;
  bool mr_on_ground;
} MoveResult;

static MoveResult resolve_move(const Map *map, Vec3 from, double vel_y, Vec3 dxyz) {
  double new_x = from.x, new_y, new_z = from.z, vy = vel_y;
  bool on_ground = false;
  double cand_x = from.x + dxyz.x;
  if (!move_blocked(map, from, vec3(cand_x, from.y, from.z))) new_x = cand_x;
  double cand_z = from.z + dxyz.z;
  if (!move_blocked(map, vec3(new_x, from.y, from.z), vec3(new_x, from.y, cand_z))) new_z = cand_z;
  double cand_y = from.y + dxyz.y;
  double floor_y = floor_y_at(map, new_x, new_z);
  if (cand_y <= floor_y) {
    new_y = floor_y;
    on_ground = true;
    vy = 0.0;
  } else {
    new_y = cand_y;
  }
  return (MoveResult){vec3(new_x, new_y, new_z), vy, on_ground};
}

static int64_t c_resolve_move(const Map *map, int64_t salt) {
  int64_t state = 777 + salt, acc = 0;
  for (int i = 0; i < 10000; i++) {
    state = (state * 1103515245 + 12345) & 2147483647;
    int64_t q = 2 + (state >> 4) % 60;
    int64_t r = 2 + (state >> 12) % 60;
    Vec3 centre = hex_to_world(q, r, 0);
    double lift = (double)((state >> 18) % 5) * 0.25 - 0.25;
    Vec3 from = vec3(centre.x + 0.1, floor_y_at(map, centre.x, centre.z) + lift, centre.z - 0.1);
    Vec3 dxyz = vec3((double)((state >> 20) % 9 - 4) * 0.25, -0.3, (double)((state >> 24) % 9 - 4) * 0.25);
    double vel = (double)((state >> 8) % 7) * 0.5 - 1.5;
    MoveResult mv = resolve_move(map, from, vel, dxyz);
    acc += round_i64(mv.mr_pos.x * 16.0) + round_i64(mv.mr_pos.y * 16.0) * 3 + round_i64(mv.mr_pos.z * 16.0) * 7 +
           round_i64(mv.mr_vel_y * 16.0);
    if (mv.mr_on_ground) acc += 1;
  }
  return acc;
}

// ── moros_ui: panel_build + panel_hit_test ────────────────────────────────────────────
typedef struct {
  int64_t r_x, r_y, r_w, r_h;
} Rect;

static Rect rect(int64_t x, int64_t y, int64_t w, int64_t h) { return (Rect){x, y, w, h}; }

static bool rect_contains(const Rect *r, int64_t mx, int64_t my) {
  return mx >= r->r_x && mx < r->r_x + r->r_w && my >= r->r_y && my < r->r_y + r->r_h;
}

#define TOOLBAR_BUTTONS 6
#define LIST_MAX_ITEMS 8

typedef struct {
  int64_t btn_id;
  Rect btn_rect;
  const char *btn_label, *btn_hotkey_label;
  bool btn_selected;
} Button;
typedef struct {
  Rect lb_rect;
  const char *lb_items[LIST_MAX_ITEMS];
  int64_t lb_count, lb_selected, lb_scroll, lb_item_height;
} ListBox;
typedef struct {
  Rect ss_rect;
  char ss_text[96];
} StatusStrip;
typedef struct {
  Rect p_rect;
  Button p_toolbar[TOOLBAR_BUTTONS];
  ListBox p_list;
  StatusStrip p_status;
} Panel;

typedef enum { TOOL_NONE, TOOL_RAISE_HEX, TOOL_LOWER_HEX, TOOL_PLACE_STENCIL, TOOL_PLACE_ITEM, TOOL_PLACE_WALL } ToolKind;

typedef struct {
  ToolKind ts_current;
  int64_t ts_selected_stencil, ts_selected_item, ts_selected_wall, ts_wall_direction, ts_height_step;
} ToolState;

static ToolState tool_state_default(void) { return (ToolState){.ts_current = TOOL_NONE, .ts_height_step = 4}; }

#define PANEL_WIDTH 240
#define TOOLBAR_ROW_HEIGHT 32
#define TOOLBAR_GAP 4
#define TOOLBAR_TOP 8
#define SEPARATOR_HEIGHT 2
#define LIST_ITEM_HEIGHT 20
#define STATUS_HEIGHT 24

static const char *const WALL_PALETTE_NAMES[5] = {"none", "solid", "half", "thick_flat", "thick_curved"};
static const char *const ITEM_PALETTE_NAMES_PLACEHOLDER[4] = {"item_0", "item_1", "item_2", "item_3"};
static const char *const HEIGHT_STEP_LABELS[4] = {"1", "2", "4", "8"};

static Rect panel_rect(int64_t window_h) { return rect(0, 0, PANEL_WIDTH, window_h); }

static Rect toolbar_button_rect(int64_t idx) {
  return rect(8, TOOLBAR_TOP + idx * (TOOLBAR_ROW_HEIGHT + TOOLBAR_GAP), PANEL_WIDTH - 16, TOOLBAR_ROW_HEIGHT);
}

static Rect list_rect(int64_t window_h) {
  int64_t top = TOOLBAR_TOP + TOOLBAR_BUTTONS * (TOOLBAR_ROW_HEIGHT + TOOLBAR_GAP) + SEPARATOR_HEIGHT + 8;
  int64_t bottom = window_h - STATUS_HEIGHT - 4;
  return rect(8, top, PANEL_WIDTH - 16, bottom - top);
}

static Rect status_rect(int64_t window_h) { return rect(0, window_h - STATUS_HEIGHT, PANEL_WIDTH, STATUS_HEIGHT); }

static ToolKind tool_of_id(int64_t id) {
  switch (id) {
    case 1: return TOOL_RAISE_HEX;
    case 2: return TOOL_LOWER_HEX;
    case 3: return TOOL_PLACE_STENCIL;
    case 4: return TOOL_PLACE_ITEM;
    case 5: return TOOL_PLACE_WALL;
    default: return TOOL_NONE;
  }
}

static int64_t stencil_palette_size(void) { return 3; }

static const char *stencil_palette_name(int64_t i) {
  switch (i) {
    case 1: return "house_small";
    case 2: return "spiral_stair";
    default: return "flat";
  }
}

static void list_set(ListBox *lb, const char *const *names, int64_t n) {
  for (int64_t i = 0; i < n; i++) lb->lb_items[i] = names[i];
  lb->lb_count = n;
}

static void palette_items_for_tool(const ToolState *tools, ListBox *lb) {
  switch (tools->ts_current) {
    case TOOL_RAISE_HEX:
    case TOOL_LOWER_HEX: list_set(lb, HEIGHT_STEP_LABELS, 4); break;
    case TOOL_PLACE_STENCIL:
      lb->lb_count = stencil_palette_size();
      for (int64_t i = 0; i < lb->lb_count; i++) lb->lb_items[i] = stencil_palette_name(i);
      break;
    case TOOL_PLACE_ITEM: list_set(lb, ITEM_PALETTE_NAMES_PLACEHOLDER, 4); break;
    case TOOL_PLACE_WALL: list_set(lb, WALL_PALETTE_NAMES, 5); break;
    default: lb->lb_count = 0; break;
  }
}

static int64_t current_palette_selection(const ToolState *tools) {
  switch (tools->ts_current) {
    case TOOL_RAISE_HEX:
    case TOOL_LOWER_HEX:
      switch (tools->ts_height_step) {
        case 1: return 0;
        case 2: return 1;
        case 4: return 2;
        case 8: return 3;
        default: return -1;
      }
    case TOOL_PLACE_STENCIL: return tools->ts_selected_stencil;
    case TOOL_PLACE_ITEM: return tools->ts_selected_item;
    case TOOL_PLACE_WALL: return tools->ts_selected_wall;
    default: return -1;
  }
}

static Button make_button(int64_t id, const char *label, const char *hotkey, bool selected) {
  return (Button){id, toolbar_button_rect(id), label, hotkey, selected};
}

static void panel_build(Panel *p, const ToolState *tools, int64_t window_h, int64_t hex_q, int64_t hex_r,
                        int64_t hex_cy, double altitude, int64_t fps) {
  ToolKind cur = tools->ts_current;
  p->p_toolbar[0] = make_button(0, "None", "1", cur == TOOL_NONE);
  p->p_toolbar[1] = make_button(1, "Raise", "2", cur == TOOL_RAISE_HEX);
  p->p_toolbar[2] = make_button(2, "Lower", "3", cur == TOOL_LOWER_HEX);
  p->p_toolbar[3] = make_button(3, "Stencil", "4", cur == TOOL_PLACE_STENCIL);
  p->p_toolbar[4] = make_button(4, "Item", "5", cur == TOOL_PLACE_ITEM);
  p->p_toolbar[5] = make_button(5, "Wall", "6", cur == TOOL_PLACE_WALL);
  p->p_list.lb_rect = list_rect(window_h);
  palette_items_for_tool(tools, &p->p_list);
  p->p_list.lb_selected = current_palette_selection(tools);
  p->p_list.lb_scroll = 0;
  p->p_list.lb_item_height = LIST_ITEM_HEIGHT;
  p->p_status.ss_rect = status_rect(window_h);
  snprintf(p->p_status.ss_text, sizeof p->p_status.ss_text, "q=%lld r=%lld cy=%lld  y=%4.1f  FPS%3lld",
           (long long)hex_q, (long long)hex_r, (long long)hex_cy, altitude, (long long)fps);
  p->p_rect = panel_rect(window_h);
}

typedef struct {
  enum { UH_WORLD, UH_TOOL_BUTTON, UH_LIST_ITEM, UH_NONE } kind;
  int64_t id;  // the button's id or the list item's index
} UiHit;

static UiHit panel_hit_test(const Panel *p, int64_t mx, int64_t my) {
  if (mx >= p->p_rect.r_x + p->p_rect.r_w) return (UiHit){UH_WORLD, 0};
  for (int i = 0; i < TOOLBAR_BUTTONS; i++) {
    const Button *b = &p->p_toolbar[i];
    if (rect_contains(&b->btn_rect, mx, my)) return (UiHit){UH_TOOL_BUTTON, b->btn_id};
  }
  if (rect_contains(&p->p_list.lb_rect, mx, my)) {
    int64_t local_y = my - p->p_list.lb_rect.r_y + p->p_list.lb_scroll;
    int64_t idx = local_y / p->p_list.lb_item_height;
    if (idx >= 0 && idx < p->p_list.lb_count) return (UiHit){UH_LIST_ITEM, idx};
  }
  return (UiHit){UH_NONE, 0};
}

static int64_t c_panel_build(int64_t salt) {
  ToolState tools = tool_state_default();
  int64_t acc = 0;
  for (int64_t f = 0; f < 2000; f++) {
    tools.ts_current = tool_of_id(f % 6);
    tools.ts_selected_stencil = f % 3;
    tools.ts_selected_item = f % 4;
    tools.ts_selected_wall = f % 5;
    Panel p;
    panel_build(&p, &tools, 720, f % 64 + salt, (f * 7) % 64, 0, (double)(f % 50) * 0.37 + (double)salt, 55 + f % 10);
    UiHit hit = panel_hit_test(&p, (f * 37) % 300, (f * 53) % 720);
    switch (hit.kind) {
      case UH_WORLD: acc += 1; break;
      case UH_TOOL_BUTTON: acc += 10 + hit.id; break;
      case UH_LIST_ITEM: acc += 100 + hit.id; break;
      default: acc += 1000; break;
    }
    acc += (int64_t)strlen(p.p_status.ss_text) + p.p_list.lb_count * 3 + p.p_list.lb_selected;
  }
  return acc;
}

// ── moros_editor: slope_path_with_undo ────────────────────────────────────────────────
typedef struct {
  int64_t ue_q, ue_r, ue_cy, ue_batch_id;
  Hex ue_prev;
} UndoEntry;
typedef struct {
  VEC(UndoEntry) us_entries, us_redo;
  int64_t us_batch_id, us_next_id;
} UndoStack;

static void batch_begin(UndoStack *s) {
  if (s->us_batch_id == 0) s->us_batch_id = s->us_next_id++;
}

static void batch_end(UndoStack *s) { s->us_batch_id = 0; }

static void undo_push(UndoStack *s, const Map *m, int64_t q, int64_t r, int64_t cy) {
  *VEC_PUSH(s->us_entries) = (UndoEntry){q, r, cy, s->us_batch_id, map_get_hex(m, q, r, cy)};
  s->us_redo.n = 0;
}

static void set_height_with_undo(UndoStack *s, Map *m, int64_t q, int64_t r, int64_t cy, int64_t height) {
  undo_push(s, m, q, r, cy);
  map_set_height(m, q, r, cy, height);
}

static void slope_path_with_undo(UndoStack *s, Map *m, int64_t q1, int64_t r1, int64_t q2, int64_t r2, int64_t cy,
                                 int64_t h_start, int64_t h_end) {
  batch_begin(s);
  int64_t dist = hex_distance(q1, r1, q2, r2);
  if (dist == 0) {
    set_height_with_undo(s, m, q1, r1, cy, h_start);
    batch_end(s);
    return;
  }
  for (int64_t i = 0; i <= dist; i++) {
    set_height_with_undo(s, m, lerp_int(q1, q2, i, dist), lerp_int(r1, r2, i, dist), cy,
                         lerp_int(h_start, h_end, i, dist));
  }
  batch_end(s);
}

static int64_t c_slope_path(Map *m, int64_t salt) {
  UndoStack st = {.us_next_id = 1};
  for (int64_t p = 0; p < 32; p++) {
    int64_t sq = 3 + (p % 8) * 7;
    slope_path_with_undo(&st, m, sq, 1, sq + 4, 62, 0, 20 + salt, 40 + p);
  }
  int64_t n = (int64_t)st.us_entries.n;
  int64_t acc = n * 1000 + st.us_next_id;
  for (int64_t i = 0; i < n; i++) {
    const UndoEntry *e = &st.us_entries.v[i];
    acc += e->ue_prev.h_height * (i % 7 + 1) + e->ue_batch_id * 3 + e->ue_q + e->ue_r * 5 + e->ue_prev.h_wall_n;
  }
  acc += map_get_hex(m, 17, 30, 0).h_height * 100000;
  for (int64_t i = n - 1; i >= 0; i--) {
    const UndoEntry *e = &st.us_entries.v[i];
    map_set_hex(m, e->ue_q, e->ue_r, e->ue_cy, e->ue_prev);
  }
  free(st.us_entries.v);
  free(st.us_redo.v);
  return acc;
}

// ── moros_render: emit_to_material + emit_hex_surface ─────────────────────────────────
static Vec2 hex_corner_offset(int64_t i) {
  double half_w = HEX_WIDTH / 2.0;
  switch (i) {
    case 0: return vec2(0.0, 1.0);
    case 1: return vec2(half_w, 0.5);
    case 2: return vec2(half_w, -0.5);
    case 3: return vec2(0.0, -1.0);
    case 4: return vec2(0.0 - half_w, -0.5);
    default: return vec2(0.0 - half_w, 0.5);
  }
}

static int64_t emit_hex_surface(Mesh *m, int64_t q, int64_t r, int64_t height) {
  Vec3 centre = hex_to_world(q, r, height);
  Vec3 up = vec3(0.0, 1.0, 0.0);
  int64_t base = (int64_t)m->vertices.n;
  *VEC_PUSH(m->vertices) = (Vertex){centre, up, vec2(0.5, 0.5)};
  for (int64_t ci = 0; ci < 6; ci++) {
    Vec2 off = hex_corner_offset(ci);
    Vec3 pos = vec3(centre.x + off.x, centre.y, centre.z + off.y);
    double u = (off.x / HEX_WIDTH) + 0.5;
    double v = (off.y / 1.0) * 0.5 + 0.5;
    *VEC_PUSH(m->vertices) = (Vertex){pos, up, vec2(u, v)};
  }
  for (int64_t ti = 0; ti < 6; ti++) {
    int64_t next = (ti + 1) % 6;
    *VEC_PUSH(m->triangles) = (Triangle){base, base + 1 + ti, base + 1 + next};
  }
  return base;
}

// The mesh of a material is found by its name, the material number in decimal.
static void emit_to_material(MeshVec *meshes, int64_t mat, int64_t q, int64_t r, int64_t height) {
  char mat_name[24];
  snprintf(mat_name, sizeof mat_name, "%lld", (long long)mat);
  for (size_t i = 0; i < meshes->n; i++) {
    if (strcmp(meshes->v[i].name, mat_name) == 0) {
      emit_hex_surface(&meshes->v[i], q, r, height);
      return;
    }
  }
  Mesh *nm = VEC_PUSH(*meshes);
  memset(nm, 0, sizeof *nm);
  memcpy(nm->name, mat_name, sizeof mat_name);
  emit_hex_surface(nm, q, r, height);
}

static int64_t c_emit_to_material(const Map *map) {
  MeshVec meshes = {0};
  for (size_t ci = 0; ci < map->m_chunks.n; ci++) {
    const Chunk *c = &map->m_chunks.v[ci];
    if (c->ck_cx != 0 || c->ck_cz != 0) continue;
    for (size_t i = 0; i < c->ck_hexes.n; i++) {
      const Hex *h = &c->ck_hexes.v[i];
      emit_to_material(&meshes, h->h_material, c->ck_cx * 32 + (int64_t)i / 32, c->ck_cz * 32 + (int64_t)i % 32,
                       h->h_height);
    }
  }
  int64_t acc = (int64_t)meshes.n * 1000000;
  for (size_t i = 0; i < meshes.n; i++) {
    Mesh *mm = &meshes.v[i];
    const Vertex *lv = &mm->vertices.v[mm->vertices.n - 1];
    acc += (int64_t)mm->vertices.n * ((int64_t)i + 1) + (int64_t)mm->triangles.n * 3 +
           (int64_t)strtoll(mm->name, NULL, 10) * 7 + round_i64(lv->pos.x * 16.0) + round_i64(lv->pos.y * 16.0) +
           round_i64(lv->uv.x * 64.0) + mm->triangles.v[mm->triangles.n - 1].c;
    free(mm->vertices.v);
    free(mm->triangles.v);
  }
  free(meshes.v);
  return acc;
}

// ── moros_map: map_to_json / map_from_json, by hand ───────────────────────────────────
static Map map_empty(void) { return (Map){.m_name = xstrdup("untitled")}; }

// A growable byte buffer; `buf_term` keeps a NUL behind the text without counting it.
typedef struct {
  char *p;
  size_t len, cap;
} Buf;

static void buf_reserve(Buf *b, size_t extra) {
  if (b->len + extra <= b->cap) return;
  size_t cap = b->cap ? b->cap * 2 : 16;
  while (cap < b->len + extra) cap *= 2;
  b->p = xrealloc(b->p, cap);
  b->cap = cap;
}
static void buf_put(Buf *b, const char *s, size_t n) {
  if (!n) return;
  buf_reserve(b, n);
  memcpy(b->p + b->len, s, n);
  b->len += n;
}
static void buf_ch(Buf *b, char c) {
  buf_reserve(b, 1);
  b->p[b->len++] = c;
}
static void buf_term(Buf *b) {
  buf_reserve(b, 1);
  b->p[b->len] = '\0';
}
static void buf_int(Buf *b, int64_t v) {
  char t[24];
  size_t i = sizeof t;
  uint64_t u = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
  do {
    t[--i] = (char)('0' + u % 10);
    u /= 10;
  } while (u);
  if (v < 0) t[--i] = '-';
  buf_put(b, t + i, sizeof t - i);
}
// The shortest decimal that reads back as the same double.
static void buf_float(Buf *b, double v) {
  char t[40];
  int n = 0;
  for (int prec = 1; prec <= 17; prec++) {
    n = snprintf(t, sizeof t, "%.*g", prec, v);
    if (strtod(t, NULL) == v) break;
  }
  buf_put(b, t, (size_t)n);
}

static void json_str(Buf *out, const char *s) {
  buf_ch(out, '"');
  for (; s && *s; s++) {
    switch (*s) {
      case '"': buf_put(out, "\\\"", 2); break;
      case '\\': buf_put(out, "\\\\", 2); break;
      case '\n': buf_put(out, "\\n", 2); break;
      case '\t': buf_put(out, "\\t", 2); break;
      case '\r': buf_put(out, "\\r", 2); break;
      default: buf_ch(out, *s); break;
    }
  }
  buf_ch(out, '"');
}

static void key(Buf *out, bool first, const char *k) {
  if (!first) buf_ch(out, ',');
  buf_ch(out, '"');
  buf_put(out, k, strlen(k));
  buf_put(out, "\":", 2);
}
static void kint(Buf *out, bool first, const char *k, int64_t v) {
  key(out, first, k);
  buf_int(out, v);
}
static void kfloat(Buf *out, bool first, const char *k, double v) {
  key(out, first, k);
  buf_float(out, v);
}
static void kstr(Buf *out, bool first, const char *k, const char *v) {
  key(out, first, k);
  json_str(out, v);
}
// Opens the array under key `k`; the caller writes the elements between `sep` calls.
static void karr(Buf *out, const char *k) {
  key(out, false, k);
  buf_ch(out, '[');
}
static void sep(Buf *out, size_t i) {
  if (i > 0) buf_ch(out, ',');
}

static void addr_json(Buf *o, const HexAddress *a) {
  buf_ch(o, '{');
  kint(o, true, "ha_q", a->ha_q);
  kint(o, false, "ha_r", a->ha_r);
  kint(o, false, "ha_cy", a->ha_cy);
  buf_ch(o, '}');
}

static Buf map_to_json(const Map *m) {
  Buf buf = {0};
  Buf *o = &buf;
  buf_reserve(o, (size_t)1 << 19);
  buf_ch(o, '{');
  kstr(o, true, "m_name", m->m_name);
  karr(o, "m_chunks");
  for (size_t i = 0; i < m->m_chunks.n; i++) {
    const Chunk *c = &m->m_chunks.v[i];
    sep(o, i);
    buf_ch(o, '{');
    kint(o, true, "ck_cx", c->ck_cx);
    kint(o, false, "ck_cy", c->ck_cy);
    kint(o, false, "ck_cz", c->ck_cz);
    karr(o, "ck_hexes");
    for (size_t j = 0; j < c->ck_hexes.n; j++) {
      const Hex *h = &c->ck_hexes.v[j];
      sep(o, j);
      buf_ch(o, '{');
      kint(o, true, "h_height", h->h_height);
      kint(o, false, "h_material", h->h_material);
      kint(o, false, "h_item", h->h_item);
      kint(o, false, "h_item_rotation", h->h_item_rotation);
      kint(o, false, "h_wall_n", h->h_wall_n);
      kint(o, false, "h_wall_ne", h->h_wall_ne);
      kint(o, false, "h_wall_se", h->h_wall_se);
      buf_ch(o, '}');
    }
    buf_put(o, "]}", 2);
  }
  buf_ch(o, ']');
  karr(o, "m_material_palette");
  for (size_t i = 0; i < m->m_material_palette.n; i++) {
    const MaterialDef *d = &m->m_material_palette.v[i];
    sep(o, i);
    buf_ch(o, '{');
    kstr(o, true, "md_name", d->md_name);
    kstr(o, false, "md_category", d->md_category);
    kstr(o, false, "md_stair_kind", d->md_stair_kind);
    kint(o, false, "md_texture", d->md_texture);
    kint(o, false, "md_tint_r", d->md_tint_r);
    kint(o, false, "md_tint_g", d->md_tint_g);
    kint(o, false, "md_tint_b", d->md_tint_b);
    kint(o, false, "md_walkable", d->md_walkable);
    kint(o, false, "md_swimmable", d->md_swimmable);
    kint(o, false, "md_climbable", d->md_climbable);
    kint(o, false, "md_slippery", d->md_slippery);
    kint(o, false, "md_loud", d->md_loud);
    buf_ch(o, '}');
  }
  buf_ch(o, ']');
  karr(o, "m_wall_palette");
  for (size_t i = 0; i < m->m_wall_palette.n; i++) {
    const WallDef *d = &m->m_wall_palette.v[i];
    sep(o, i);
    buf_ch(o, '{');
    kstr(o, true, "wd_name", d->wd_name);
    kstr(o, false, "wd_body", d->wd_body);
    kstr(o, false, "wd_base", d->wd_base);
    kfloat(o, false, "wd_thickness", d->wd_thickness);
    kint(o, false, "wd_texture", d->wd_texture);
    kint(o, false, "wd_tint_r", d->wd_tint_r);
    kint(o, false, "wd_tint_g", d->wd_tint_g);
    kint(o, false, "wd_tint_b", d->wd_tint_b);
    buf_ch(o, '}');
  }
  buf_ch(o, ']');
  karr(o, "m_item_palette");
  for (size_t i = 0; i < m->m_item_palette.n; i++) {
    const ItemDef *d = &m->m_item_palette.v[i];
    sep(o, i);
    buf_ch(o, '{');
    kstr(o, true, "id_name", d->id_name);
    kstr(o, false, "id_kind", d->id_kind);
    kint(o, false, "id_model", d->id_model);
    kint(o, false, "id_symmetric", d->id_symmetric);
    kfloat(o, false, "id_arc_radius", d->id_arc_radius);
    buf_ch(o, '}');
  }
  buf_ch(o, ']');
  karr(o, "m_spawn_points");
  for (size_t i = 0; i < m->m_spawn_points.n; i++) {
    const SpawnPoint *s = &m->m_spawn_points.v[i];
    sep(o, i);
    buf_ch(o, '{');
    key(o, true, "sp_hex");
    addr_json(o, &s->sp_hex);
    kstr(o, false, "sp_kind", s->sp_kind);
    kint(o, false, "sp_creature", s->sp_creature);
    kint(o, false, "sp_npc_id", s->sp_npc_id);
    kint(o, false, "sp_count", s->sp_count);
    kint(o, false, "sp_facing", s->sp_facing);
    kstr(o, false, "sp_condition", s->sp_condition);
    buf_ch(o, '}');
  }
  buf_ch(o, ']');
  karr(o, "m_npc_routines");
  for (size_t i = 0; i < m->m_npc_routines.n; i++) {
    const NpcRoutine *r = &m->m_npc_routines.v[i];
    sep(o, i);
    buf_ch(o, '{');
    kint(o, true, "nr_npc_id", r->nr_npc_id);
    kstr(o, false, "nr_name", r->nr_name);
    kint(o, false, "nr_creature", r->nr_creature);
    karr(o, "nr_waypoints");
    for (size_t j = 0; j < r->nr_waypoints.n; j++) {
      const NpcWaypoint *w = &r->nr_waypoints.v[j];
      sep(o, j);
      buf_ch(o, '{');
      key(o, true, "wp_hex");
      addr_json(o, &w->wp_hex);
      kstr(o, false, "wp_activity", w->wp_activity);
      kint(o, false, "wp_time_start", w->wp_time_start);
      kint(o, false, "wp_time_end", w->wp_time_end);
      kint(o, false, "wp_facing", w->wp_facing);
      kstr(o, false, "wp_note", w->wp_note);
      buf_ch(o, '}');
    }
    buf_put(o, "]}", 2);
  }
  buf_put(o, "]}", 2);
  buf_term(o);
  return buf;
}

// The parser reads a NUL-terminated text.  Every function returns false on malformed input;
// what was built so far stays owned by the map under construction, which the caller releases.
typedef struct {
  const char *p, *end;
  Buf key;  // the current object key; read before the field's value is parsed
} Parser;
typedef bool (*FieldFn)(Parser *p, const char *k, void *dst);
typedef bool (*ElemFn)(Parser *p, void *dst);

static void p_ws(Parser *p) {
  while (p->p < p->end && (*p->p == ' ' || *p->p == '\n' || *p->p == '\r' || *p->p == '\t')) p->p++;
}
static bool p_eat(Parser *p, char c) {
  p_ws(p);
  if (p->p < p->end && *p->p == c) {
    p->p++;
    return true;
  }
  return false;
}
static char p_peek(Parser *p) {
  p_ws(p);
  return p->p < p->end ? *p->p : '\0';
}
static int hex_digit(char c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  return -1;
}
// Appends the string's text to `out`.
static bool p_string(Parser *p, Buf *out) {
  if (!p_eat(p, '"')) return false;
  for (;;) {
    const char *start = p->p;
    while (p->p < p->end && *p->p != '"' && *p->p != '\\') p->p++;
    buf_put(out, start, (size_t)(p->p - start));
    if (p->p >= p->end) return false;
    if (*p->p == '"') {
      p->p++;
      return true;
    }
    p->p++;
    if (p->p >= p->end) return false;
    switch (*p->p++) {
      case '"': buf_ch(out, '"'); break;
      case '\\': buf_ch(out, '\\'); break;
      case '/': buf_ch(out, '/'); break;
      case 'n': buf_ch(out, '\n'); break;
      case 't': buf_ch(out, '\t'); break;
      case 'r': buf_ch(out, '\r'); break;
      case 'b': buf_ch(out, '\b'); break;
      case 'f': buf_ch(out, '\f'); break;
      case 'u': {
        if (p->end - p->p < 4) return false;
        unsigned cp = 0;
        for (int i = 0; i < 4; i++) {
          int d = hex_digit(p->p[i]);
          if (d < 0) return false;
          cp = cp * 16 + (unsigned)d;
        }
        if (cp >= 0xD800 && cp <= 0xDFFF) return false;
        if (cp < 0x80) {
          buf_ch(out, (char)cp);
        } else if (cp < 0x800) {
          buf_ch(out, (char)(0xC0 | (cp >> 6)));
          buf_ch(out, (char)(0x80 | (cp & 0x3F)));
        } else {
          buf_ch(out, (char)(0xE0 | (cp >> 12)));
          buf_ch(out, (char)(0x80 | ((cp >> 6) & 0x3F)));
          buf_ch(out, (char)(0x80 | (cp & 0x3F)));
        }
        p->p += 4;
        break;
      }
      default: return false;
    }
  }
}
// A string value: `*dst` is replaced by an owned copy.
static bool p_text(Parser *p, char **dst) {
  Buf b = {0};
  if (!p_string(p, &b)) {
    free(b.p);
    return false;
  }
  buf_term(&b);
  free(*dst);
  *dst = b.p;
  return true;
}
static void p_number(Parser *p, const char **start, const char **stop) {
  p_ws(p);
  *start = p->p;
  while (p->p < p->end &&
         (*p->p == '-' || *p->p == '+' || *p->p == '.' || *p->p == 'e' || *p->p == 'E' || (*p->p >= '0' && *p->p <= '9')))
    p->p++;
  *stop = p->p;
}
static bool p_int(Parser *p, int64_t *dst) {
  const char *s, *e;
  p_number(p, &s, &e);
  if (s == e) return false;
  bool neg = *s == '-';
  if (*s == '-' || *s == '+') s++;
  if (s == e) return false;
  uint64_t v = 0, limit = neg ? (uint64_t)INT64_MAX + 1 : (uint64_t)INT64_MAX;
  for (; s < e; s++) {
    if (*s < '0' || *s > '9') return false;
    uint64_t d = (uint64_t)(*s - '0');
    if (v > (limit - d) / 10) return false;
    v = v * 10 + d;
  }
  *dst = (int64_t)(neg ? 0 - v : v);
  return true;
}
static bool p_float(Parser *p, double *dst) {
  const char *s, *e;
  p_number(p, &s, &e);
  if (s == e) return false;
  char *stop;
  *dst = strtod(s, &stop);
  return stop == e;
}
static bool p_object(Parser *p, FieldFn field, void *dst) {
  if (!p_eat(p, '{')) return false;
  if (p_peek(p) == '}') {
    p->p++;
    return true;
  }
  for (;;) {
    p->key.len = 0;
    if (!p_string(p, &p->key)) return false;
    buf_term(&p->key);
    if (!p_eat(p, ':')) return false;
    if (!field(p, p->key.p, dst)) return false;
    if (p_peek(p) == ',') {
      p->p++;
      continue;
    }
    return p_eat(p, '}');
  }
}
static bool p_array(Parser *p, ElemFn elem, void *dst) {
  if (!p_eat(p, '[')) return false;
  if (p_peek(p) == ']') {
    p->p++;
    return true;
  }
  for (;;) {
    if (!elem(p, dst)) return false;
    if (p_peek(p) == ',') {
      p->p++;
      continue;
    }
    return p_eat(p, ']');
  }
}
static bool p_skip(Parser *p);
static bool skip_field(Parser *p, const char *k, void *dst) {
  (void)k;
  (void)dst;
  return p_skip(p);
}
static bool skip_elem(Parser *p, void *dst) {
  (void)dst;
  return p_skip(p);
}
static bool p_skip(Parser *p) {
  switch (p_peek(p)) {
    case '"': {
      Buf b = {0};
      bool ok = p_string(p, &b);
      free(b.p);
      return ok;
    }
    case '{': return p_object(p, skip_field, NULL);
    case '[': return p_array(p, skip_elem, NULL);
    case 't':
    case 'f':
    case 'n':
      while (p->p < p->end && ((*p->p >= 'a' && *p->p <= 'z') || (*p->p >= 'A' && *p->p <= 'Z'))) p->p++;
      return true;
    default: {
      const char *s, *e;
      p_number(p, &s, &e);
      return true;
    }
  }
}

#define IS(name) (strcmp(k, name) == 0)

static bool addr_field(Parser *p, const char *k, void *dst) {
  HexAddress *a = dst;
  if (IS("ha_q")) return p_int(p, &a->ha_q);
  if (IS("ha_r")) return p_int(p, &a->ha_r);
  if (IS("ha_cy")) return p_int(p, &a->ha_cy);
  return p_skip(p);
}
static bool p_addr(Parser *p, HexAddress *a) {
  *a = (HexAddress){0};
  return p_object(p, addr_field, a);
}
static bool hex_field(Parser *p, const char *k, void *dst) {
  Hex *h = dst;
  if (IS("h_height")) return p_int(p, &h->h_height);
  if (IS("h_material")) return p_int(p, &h->h_material);
  if (IS("h_item")) return p_int(p, &h->h_item);
  if (IS("h_item_rotation")) return p_int(p, &h->h_item_rotation);
  if (IS("h_wall_n")) return p_int(p, &h->h_wall_n);
  if (IS("h_wall_ne")) return p_int(p, &h->h_wall_ne);
  if (IS("h_wall_se")) return p_int(p, &h->h_wall_se);
  return p_skip(p);
}
static bool hex_elem(Parser *p, void *dst) {
  HexVec *v = dst;
  Hex *h = VEC_PUSH(*v);
  *h = (Hex){0};
  return p_object(p, hex_field, h);
}
static bool chunk_field(Parser *p, const char *k, void *dst) {
  Chunk *c = dst;
  if (IS("ck_cx")) return p_int(p, &c->ck_cx);
  if (IS("ck_cy")) return p_int(p, &c->ck_cy);
  if (IS("ck_cz")) return p_int(p, &c->ck_cz);
  if (IS("ck_hexes")) {
    c->ck_hexes.n = 0;
    return p_array(p, hex_elem, &c->ck_hexes);
  }
  return p_skip(p);
}
static bool chunk_elem(Parser *p, void *dst) {
  ChunkVec *v = dst;
  Chunk *c = VEC_PUSH(*v);
  *c = (Chunk){0};
  return p_object(p, chunk_field, c);
}
static bool material_field(Parser *p, const char *k, void *dst) {
  MaterialDef *d = dst;
  if (IS("md_name")) return p_text(p, &d->md_name);
  if (IS("md_category")) return p_text(p, &d->md_category);
  if (IS("md_stair_kind")) return p_text(p, &d->md_stair_kind);
  if (IS("md_texture")) return p_int(p, &d->md_texture);
  if (IS("md_tint_r")) return p_int(p, &d->md_tint_r);
  if (IS("md_tint_g")) return p_int(p, &d->md_tint_g);
  if (IS("md_tint_b")) return p_int(p, &d->md_tint_b);
  if (IS("md_walkable")) return p_int(p, &d->md_walkable);
  if (IS("md_swimmable")) return p_int(p, &d->md_swimmable);
  if (IS("md_climbable")) return p_int(p, &d->md_climbable);
  if (IS("md_slippery")) return p_int(p, &d->md_slippery);
  if (IS("md_loud")) return p_int(p, &d->md_loud);
  return p_skip(p);
}
static bool material_elem(Parser *p, void *dst) {
  MaterialVec *v = dst;
  MaterialDef *d = VEC_PUSH(*v);
  *d = (MaterialDef){0};
  return p_object(p, material_field, d);
}
static bool wall_field(Parser *p, const char *k, void *dst) {
  WallDef *d = dst;
  if (IS("wd_name")) return p_text(p, &d->wd_name);
  if (IS("wd_body")) return p_text(p, &d->wd_body);
  if (IS("wd_base")) return p_text(p, &d->wd_base);
  if (IS("wd_thickness")) return p_float(p, &d->wd_thickness);
  if (IS("wd_texture")) return p_int(p, &d->wd_texture);
  if (IS("wd_tint_r")) return p_int(p, &d->wd_tint_r);
  if (IS("wd_tint_g")) return p_int(p, &d->wd_tint_g);
  if (IS("wd_tint_b")) return p_int(p, &d->wd_tint_b);
  return p_skip(p);
}
static bool wall_elem(Parser *p, void *dst) {
  WallVec *v = dst;
  WallDef *d = VEC_PUSH(*v);
  *d = (WallDef){0};
  return p_object(p, wall_field, d);
}
static bool item_field(Parser *p, const char *k, void *dst) {
  ItemDef *d = dst;
  if (IS("id_name")) return p_text(p, &d->id_name);
  if (IS("id_kind")) return p_text(p, &d->id_kind);
  if (IS("id_model")) return p_int(p, &d->id_model);
  if (IS("id_symmetric")) return p_int(p, &d->id_symmetric);
  if (IS("id_arc_radius")) return p_float(p, &d->id_arc_radius);
  return p_skip(p);
}
static bool item_elem(Parser *p, void *dst) {
  ItemVec *v = dst;
  ItemDef *d = VEC_PUSH(*v);
  *d = (ItemDef){0};
  return p_object(p, item_field, d);
}
static bool spawn_field(Parser *p, const char *k, void *dst) {
  SpawnPoint *s = dst;
  if (IS("sp_hex")) return p_addr(p, &s->sp_hex);
  if (IS("sp_kind")) return p_text(p, &s->sp_kind);
  if (IS("sp_creature")) return p_int(p, &s->sp_creature);
  if (IS("sp_npc_id")) return p_int(p, &s->sp_npc_id);
  if (IS("sp_count")) return p_int(p, &s->sp_count);
  if (IS("sp_facing")) return p_int(p, &s->sp_facing);
  if (IS("sp_condition")) return p_text(p, &s->sp_condition);
  return p_skip(p);
}
static bool spawn_elem(Parser *p, void *dst) {
  SpawnVec *v = dst;
  SpawnPoint *s = VEC_PUSH(*v);
  *s = (SpawnPoint){0};
  return p_object(p, spawn_field, s);
}
static bool waypoint_field(Parser *p, const char *k, void *dst) {
  NpcWaypoint *w = dst;
  if (IS("wp_hex")) return p_addr(p, &w->wp_hex);
  if (IS("wp_activity")) return p_text(p, &w->wp_activity);
  if (IS("wp_time_start")) return p_int(p, &w->wp_time_start);
  if (IS("wp_time_end")) return p_int(p, &w->wp_time_end);
  if (IS("wp_facing")) return p_int(p, &w->wp_facing);
  if (IS("wp_note")) return p_text(p, &w->wp_note);
  return p_skip(p);
}
static bool waypoint_elem(Parser *p, void *dst) {
  WaypointVec *v = dst;
  NpcWaypoint *w = VEC_PUSH(*v);
  *w = (NpcWaypoint){0};
  return p_object(p, waypoint_field, w);
}
static bool routine_field(Parser *p, const char *k, void *dst) {
  NpcRoutine *r = dst;
  if (IS("nr_npc_id")) return p_int(p, &r->nr_npc_id);
  if (IS("nr_name")) return p_text(p, &r->nr_name);
  if (IS("nr_creature")) return p_int(p, &r->nr_creature);
  if (IS("nr_waypoints")) {
    waypoints_clear(&r->nr_waypoints);
    return p_array(p, waypoint_elem, &r->nr_waypoints);
  }
  return p_skip(p);
}
static bool routine_elem(Parser *p, void *dst) {
  RoutineVec *v = dst;
  NpcRoutine *r = VEC_PUSH(*v);
  *r = (NpcRoutine){0};
  return p_object(p, routine_field, r);
}
// A key met twice replaces what the first one read.
static bool map_field(Parser *p, const char *k, void *dst) {
  Map *m = dst;
  if (IS("m_name")) return p_text(p, &m->m_name);
  if (IS("m_chunks")) {
    chunks_clear(&m->m_chunks);
    return p_array(p, chunk_elem, &m->m_chunks);
  }
  if (IS("m_material_palette")) {
    materials_clear(&m->m_material_palette);
    return p_array(p, material_elem, &m->m_material_palette);
  }
  if (IS("m_wall_palette")) {
    walls_clear(&m->m_wall_palette);
    return p_array(p, wall_elem, &m->m_wall_palette);
  }
  if (IS("m_item_palette")) {
    items_clear(&m->m_item_palette);
    return p_array(p, item_elem, &m->m_item_palette);
  }
  if (IS("m_spawn_points")) {
    spawns_clear(&m->m_spawn_points);
    return p_array(p, spawn_elem, &m->m_spawn_points);
  }
  if (IS("m_npc_routines")) {
    routines_clear(&m->m_npc_routines);
    return p_array(p, routine_elem, &m->m_npc_routines);
  }
  return p_skip(p);
}
#undef IS

static Map map_from_json(const char *json, size_t len) {
  if (len == 0) return map_empty();
  Parser p = {.p = json, .end = json + len};
  Map m = {0};
  bool ok = p_object(&p, map_field, &m);
  free(p.key.p);
  if (!ok) {
    map_free(&m);
    return map_empty();
  }
  return m;
}

static int64_t c_map_json(const Map *m) {
  Buf js = map_to_json(m);
  Map m2 = map_from_json(js.p, js.len);
  int64_t acc = (int64_t)js.len * 1000;
  for (size_t i = 0; i < m2.m_chunks.n; i++) {
    const Chunk *c = &m2.m_chunks.v[i];
    for (size_t j = 0; j < c->ck_hexes.n; j++) {
      const Hex *h = &c->ck_hexes.v[j];
      acc += h->h_height + h->h_material * 3 + h->h_item * 5 + h->h_item_rotation * 7 + h->h_wall_n * 11 +
             h->h_wall_ne * 13 + h->h_wall_se * 17 + c->ck_cx * 19 + c->ck_cz * 23;
    }
  }
  for (size_t i = 0; i < m2.m_material_palette.n; i++) {
    const MaterialDef *d = &m2.m_material_palette.v[i];
    acc += slen(d->md_name) + slen(d->md_category) + d->md_tint_g + d->md_slippery;
  }
  for (size_t i = 0; i < m2.m_wall_palette.n; i++) {
    const WallDef *d = &m2.m_wall_palette.v[i];
    acc += round_i64(d->wd_thickness * 100.0) + d->wd_tint_g;
  }
  for (size_t i = 0; i < m2.m_item_palette.n; i++) {
    const ItemDef *d = &m2.m_item_palette.v[i];
    acc += round_i64(d->id_arc_radius * 10.0) + d->id_model;
  }
  for (size_t i = 0; i < m2.m_spawn_points.n; i++) {
    const SpawnPoint *s = &m2.m_spawn_points.v[i];
    acc += s->sp_hex.ha_q * 3 + s->sp_hex.ha_r + s->sp_npc_id + slen(s->sp_condition);
  }
  for (size_t i = 0; i < m2.m_npc_routines.n; i++) {
    const NpcRoutine *r = &m2.m_npc_routines.v[i];
    acc += r->nr_npc_id + slen(r->nr_name);
    for (size_t j = 0; j < r->nr_waypoints.n; j++) {
      const NpcWaypoint *w = &r->nr_waypoints.v[j];
      acc += w->wp_hex.ha_q + w->wp_time_end + slen(w->wp_activity);
    }
  }
  acc += slen(m2.m_name);
  map_free(&m2);
  free(js.p);
  return acc;
}

// ── dryopea: painted / marker worlds ──────────────────────────────────────────────────
// Both worlds are a table on the `(q, r)` key: open addressing, linear probing, grown at 3/4.
// A painted hex uses `kind`; a marker uses `kind` and `direction`.
typedef struct {
  int64_t q, r;
  uint8_t kind, direction;
  bool used;
} Cell;
typedef struct {
  Cell *cells;
  size_t cap, count;
} HexTable;

static size_t cell_home(const HexTable *t, int64_t q, int64_t r) {
  uint64_t h = (uint64_t)q * 0x9E3779B97F4A7C15ULL + (uint64_t)r * 0xC2B2AE3D27D4EB4FULL;
  h ^= h >> 29;
  return (size_t)h & (t->cap - 1);
}
static Cell *table_find(const HexTable *t, int64_t q, int64_t r) {
  if (!t->cap) return NULL;
  for (size_t i = cell_home(t, q, r);; i = (i + 1) & (t->cap - 1)) {
    Cell *c = &t->cells[i];
    if (!c->used) return NULL;
    if (c->q == q && c->r == r) return c;
  }
}
static void table_put(HexTable *t, Cell e);
static void table_grow(HexTable *t) {
  HexTable old = *t;
  t->cap = old.cap ? old.cap * 2 : 64;
  t->count = 0;
  t->cells = calloc(t->cap, sizeof(Cell));
  if (!t->cells) abort();
  for (size_t i = 0; i < old.cap; i++)
    if (old.cells[i].used) table_put(t, old.cells[i]);
  free(old.cells);
}
// Inserts `e`, or replaces the entry on its key.
static void table_put(HexTable *t, Cell e) {
  if (t->count * 4 >= t->cap * 3) table_grow(t);
  e.used = true;
  for (size_t i = cell_home(t, e.q, e.r);; i = (i + 1) & (t->cap - 1)) {
    Cell *c = &t->cells[i];
    if (!c->used) {
      *c = e;
      t->count++;
      return;
    }
    if (c->q == e.q && c->r == e.r) {
      *c = e;
      return;
    }
  }
}
// Removes the entry on `(q, r)`, closing the gap in its probe run.
static void table_remove(HexTable *t, int64_t q, int64_t r) {
  Cell *c = table_find(t, q, r);
  if (!c) return;
  size_t mask = t->cap - 1, i = (size_t)(c - t->cells), j = i;
  for (;;) {
    j = (j + 1) & mask;
    if (!t->cells[j].used) break;
    size_t k = cell_home(t, t->cells[j].q, t->cells[j].r);
    if (i <= j ? (i < k && k <= j) : (i < k || k <= j)) continue;
    t->cells[i] = t->cells[j];
    i = j;
  }
  t->cells[i].used = false;
  t->count--;
}
static void table_free(HexTable *t) {
  free(t->cells);
  *t = (HexTable){0};
}

static bool cell_before(const Cell *x, const Cell *y) {
  return (x->q < y->q) | ((x->q == y->q) & (x->r < y->r));
}
static void ref_swap(const Cell **x, const Cell **y) {
  const Cell *t = *x;
  *x = *y;
  *y = t;
}
// Sorts `v[0..n)` by key (keys are distinct): quicksort on a median of three with a partition
// that does not branch on the comparison, insertion sort for short runs.
static void cells_sort(const Cell **v, size_t n) {
  while (n > 16) {
    const Cell **a = &v[0], **b = &v[n / 2], **c = &v[n - 1];
    const Cell **mid = cell_before(*a, *b) ? (cell_before(*b, *c) ? b : cell_before(*a, *c) ? c : a)
                                           : (cell_before(*a, *c) ? a : cell_before(*b, *c) ? c : b);
    ref_swap(mid, c);
    Cell pivot = **c;
    size_t left = 0;
    for (size_t i = 0; i + 1 < n; i++) {
      bool before = cell_before(v[i], &pivot);
      ref_swap(&v[i], &v[left]);
      left += before;
    }
    ref_swap(&v[left], c);
    // v[0..left) < pivot = v[left] < v[left+1..n): recurse into the shorter side, loop on the longer
    size_t right = n - left - 1;
    if (left < right) {
      cells_sort(v, left);
      v += left + 1;
      n = right;
    } else {
      cells_sort(v + left + 1, right);
      n = left;
    }
  }
  for (size_t i = 1; i < n; i++) {
    const Cell *t = v[i];
    size_t j = i;
    for (; j > 0 && cell_before(t, v[j - 1]); j--) v[j] = v[j - 1];
    v[j] = t;
  }
}
// The entries of a table in KEY order, as loft walks a `hash<T[k…]>`: a sorted snapshot of
// references, taken when the walk starts and freed by the caller.  Every walk of a table that
// stands for a loft hash goes through this, so the twin pays the order the language promises.
static const Cell **by_key(const HexTable *t) {
  const Cell **v = xrealloc(NULL, t->count * sizeof *v);
  size_t n = 0;
  for (size_t i = 0; i < t->cap; i++)
    if (t->cells[i].used) v[n++] = &t->cells[i];
  cells_sort(v, n);
  return v;
}

static void paint(HexTable *w, int64_t q, int64_t r, uint8_t kind) {
  if (kind == 0) table_remove(w, q, r);
  else table_put(w, (Cell){.q = q, .r = r, .kind = kind});
}

static uint8_t lookup_painted(const HexTable *w, int64_t q, int64_t r) {
  const Cell *c = table_find(w, q, r);
  return c ? c->kind : 0;
}

#define MARKER_KIND_SPAWN 0
#define MARKER_KIND_TARGET 1

static void place_spawn(HexTable *w, int64_t q, int64_t r, uint8_t direction) {
  table_put(w, (Cell){.q = q, .r = r, .kind = MARKER_KIND_SPAWN, .direction = direction});
}

static void place_target(HexTable *w, int64_t q, int64_t r) {
  table_put(w, (Cell){.q = q, .r = r, .kind = MARKER_KIND_TARGET, .direction = 0});
}

static bool has_marker(const HexTable *w, int64_t q, int64_t r) { return table_find(w, q, r) != NULL; }
static int64_t marker_kind(const HexTable *w, int64_t q, int64_t r) {
  const Cell *c = table_find(w, q, r);
  return c ? c->kind : -1;
}
static uint8_t marker_direction(const HexTable *w, int64_t q, int64_t r) {
  const Cell *c = table_find(w, q, r);
  return c ? c->direction : 0;
}

// ── dryopea history: the timeline ─────────────────────────────────────────────────────
typedef struct {
  int64_t q, r, old_kind, new_kind;
} PaintedDelta;
typedef struct {
  int64_t q, r;
  bool old_present;
  int64_t old_kind, old_direction;
  bool new_present;
  int64_t new_kind, new_direction;
} MarkerDelta;
typedef struct {
  VEC(PaintedDelta) painted;
  VEC(MarkerDelta) markers;
} Stroke;
typedef struct {
  VEC(Stroke) entries;
  int64_t cursor;
} Timeline;

#define HISTORY_MAX_DEPTH 50

static void stroke_free(Stroke *s) {
  free(s->painted.v);
  free(s->markers.v);
}
static void timeline_free(Timeline *h) {
  for (size_t i = 0; i < h->entries.n; i++) stroke_free(&h->entries.v[i]);
  free(h->entries.v);
}

static void truncate_to(Timeline *h, int64_t n) {
  if (n >= (int64_t)h->entries.n) return;
  for (size_t i = (size_t)n; i < h->entries.n; i++) stroke_free(&h->entries.v[i]);
  h->entries.n = (size_t)n;
}

static void drop_oldest(Timeline *h, int64_t n) {
  if (n <= 0 || n > (int64_t)h->entries.n) return;
  for (int64_t i = 0; i < n; i++) stroke_free(&h->entries.v[i]);
  memmove(h->entries.v, h->entries.v + n, (h->entries.n - (size_t)n) * sizeof(Stroke));
  h->entries.n -= (size_t)n;
  h->cursor = h->cursor - n > 0 ? h->cursor - n : 0;
}

// Takes the stroke over.
static void history_push(Timeline *h, Stroke e) {
  if (e.painted.n == 0 && e.markers.n == 0) {
    stroke_free(&e);
    return;
  }
  truncate_to(h, h->cursor);
  *VEC_PUSH(h->entries) = e;
  h->cursor += 1;
  if ((int64_t)h->entries.n > HISTORY_MAX_DEPTH) drop_oldest(h, (int64_t)h->entries.n - HISTORY_MAX_DEPTH);
}

static void reload_and_record(const HexTable *pw_cur, const HexTable *mw_cur, const HexTable *pw_ld,
                              const HexTable *mw_ld, Timeline *history) {
  Stroke e = {0};
  const Cell **walk = by_key(pw_cur);
  for (size_t i = 0; i < pw_cur->count; i++) {
    const Cell *cp = walk[i];
    uint8_t lk = lookup_painted(pw_ld, cp->q, cp->r);
    if (lk != cp->kind) *VEC_PUSH(e.painted) = (PaintedDelta){cp->q, cp->r, cp->kind, lk};
  }
  free(walk);
  walk = by_key(pw_ld);
  for (size_t i = 0; i < pw_ld->count; i++) {
    const Cell *lp = walk[i];
    if (lookup_painted(pw_cur, lp->q, lp->r) == 0) *VEC_PUSH(e.painted) = (PaintedDelta){lp->q, lp->r, 0, lp->kind};
  }
  free(walk);
  walk = by_key(mw_cur);
  for (size_t i = 0; i < mw_cur->count; i++) {
    const Cell *cm = walk[i];
    if (has_marker(mw_ld, cm->q, cm->r)) {
      int64_t lk = marker_kind(mw_ld, cm->q, cm->r);
      uint8_t ld = marker_direction(mw_ld, cm->q, cm->r);
      if (lk != cm->kind || ld != cm->direction)
        *VEC_PUSH(e.markers) = (MarkerDelta){cm->q, cm->r, true, cm->kind, cm->direction, true, lk, ld};
    } else {
      *VEC_PUSH(e.markers) = (MarkerDelta){cm->q, cm->r, true, cm->kind, cm->direction, false, 0, 0};
    }
  }
  free(walk);
  walk = by_key(mw_ld);
  for (size_t i = 0; i < mw_ld->count; i++) {
    const Cell *lm = walk[i];
    if (!has_marker(mw_cur, lm->q, lm->r))
      *VEC_PUSH(e.markers) = (MarkerDelta){lm->q, lm->r, false, 0, 0, true, lm->kind, lm->direction};
  }
  free(walk);
  history_push(history, e);
}

static HexTable make_painted(int64_t lo, int64_t twist) {
  HexTable w = {0};
  for (int64_t i = lo; i < lo + 5000; i++) paint(&w, i % 100, i / 100, (uint8_t)((1 + (i * 7 + (i / 3) * twist) % 10) & 15));
  return w;
}

static HexTable make_markers(int64_t lo, int64_t twist) {
  HexTable w = {0};
  for (int64_t i = lo; i < lo + 300; i++) {
    if ((i + twist) % 4 == 0) place_target(&w, (i * 13) % 100, (i * 7) % 50);
    else place_spawn(&w, (i * 13) % 100, (i * 7) % 50, (uint8_t)(((i + twist) % 6) & 7));
  }
  return w;
}

static int64_t delta_sum(const Timeline *h) {
  int64_t acc = (int64_t)h->entries.n * 1000000 + h->cursor * 100000;
  for (size_t i = 0; i < h->entries.n; i++) {
    const Stroke *e = &h->entries.v[i];
    for (size_t j = 0; j < e->painted.n; j++) {
      const PaintedDelta *d = &e->painted.v[j];
      acc += d->q * 7 + d->r * 13 + d->old_kind * 101 + d->new_kind * 1009;
    }
    for (size_t j = 0; j < e->markers.n; j++) {
      const MarkerDelta *d = &e->markers.v[j];
      acc += d->q * 3 + d->r * 5 + d->old_kind * 17 + d->old_direction * 19 + d->new_kind * 23 + d->new_direction * 29;
      if (d->old_present) acc += 31;
      if (d->new_present) acc += 37;
    }
  }
  return acc;
}

static int64_t c_reload_and_record(const HexTable *pa, const HexTable *ma, const HexTable *pb, const HexTable *mb) {
  Timeline hist = {0};
  reload_and_record(pa, ma, pb, mb, &hist);
  int64_t acc = delta_sum(&hist);
  timeline_free(&hist);
  return acc;
}

// ── dryopea save: mapfile_to_painted ──────────────────────────────────────────────────
typedef struct {
  int64_t q, r;
  char kind[16];
} GroundEntry;
typedef struct {
  int64_t version;
  const char *name;
  int64_t cam_q, cam_r, cam_zoom;
  GroundEntry *ground;
  size_t ground_n;
} MapFile;
typedef struct {
  const char *name, *color, *sub_palette;
  int64_t slope, drop;
  bool drainage, walk_ground, walk_vehicle, buildable;
  const char *extrusion_kind;
  double height_override;
} GroundType;

#define PALETTE_SIZE 16

static int64_t palette_index_of(const GroundType *palette, const char *name) {
  for (int64_t i = 0; i < PALETTE_SIZE; i++)
    if (strcmp(palette[i].name, name) == 0) return i;
  return -1;
}

static HexTable mapfile_to_painted(const MapFile *m, const GroundType *palette) {
  HexTable out = {0};
  for (size_t i = 0; i < m->ground_n; i++) {
    const GroundEntry *e = &m->ground[i];
    int64_t k = palette_index_of(palette, e->kind);
    if (k > 0) paint(&out, e->q, e->r, (uint8_t)k);
  }
  return out;
}

static const char *const GROUND_NAMES[PALETTE_SIZE] = {"sea",  "water",      "rapids", "waterfall", "sand", "grass",
                                                       "hill", "rock",       "steep_rock", "wall",  "wall_high",
                                                       "lava", "ice",        "mud",    "snow",      "road"};

static void make_palette(GroundType *pal) {
  for (int64_t gi = 0; gi < PALETTE_SIZE; gi++) {
    pal[gi] = (GroundType){
        .name = GROUND_NAMES[gi], .color = "#0a2c5e", .sub_palette = gi < 4 ? "water" : "land", .slope = gi % 3,
        .drop = 0, .drainage = gi < 4, .walk_ground = gi >= 4, .walk_vehicle = gi != 9, .buildable = gi == 5,
        .extrusion_kind = "flat", .height_override = 0.0,
    };
  }
}

static MapFile make_mapfile(const GroundType *pal, int64_t salt) {
  MapFile mf = {.version = 1, .name = "exit", .cam_zoom = 1, .ground_n = 5000};
  mf.ground = xrealloc(NULL, mf.ground_n * sizeof(GroundEntry));
  for (int64_t i = 0; i < 5000; i++) {
    int64_t j = salt == 0 ? i : 4999 - i;
    GroundEntry *e = &mf.ground[i];
    e->q = i % 100 - 50;
    e->r = i / 100 - 25;
    snprintf(e->kind, sizeof e->kind, "%s", pal[(j * 7 + j / 13) % 16].name);
  }
  return mf;
}

static int64_t c_mapfile_to_painted(const MapFile *mf, const GroundType *pal) {
  HexTable pw = mapfile_to_painted(mf, pal);
  int64_t acc = (int64_t)pw.count * 1000000;
  const Cell **walk = by_key(&pw);
  for (size_t i = 0; i < pw.count; i++) {
    const Cell *ph = walk[i];
    acc += (ph->q + 50) * 31 + (ph->r + 25) * 17 + (int64_t)ph->kind * (ph->q + 101);
  }
  free(walk);
  table_free(&pw);
  return acc;
}

// ── dryopea history: truncate_to / drop_oldest through history_push ───────────────────
static int64_t c_truncate_to(int64_t salt) {
  Timeline tl = {0};
  for (int64_t k = 0; k < 300; k++) {
    if (k % 10 == 9 && tl.cursor >= 3) tl.cursor -= 3;
    Stroke e = {0};
    for (int64_t j = 0; j < 3; j++)
      *VEC_PUSH(e.painted) = (PaintedDelta){k + j, salt + j * 2, (k + j) % 11, (k * 3 + j) % 11};
    *VEC_PUSH(e.markers) = (MarkerDelta){k, salt, k % 2 == 0, k % 2, k % 6, true, (k + 1) % 2, (k + salt) % 6};
    history_push(&tl, e);
  }
  int64_t acc = (int64_t)tl.entries.n * 1000000 + tl.cursor * 10000;
  for (size_t i = 0; i < tl.entries.n; i++) {
    const Stroke *te = &tl.entries.v[i];
    int64_t w = (int64_t)i + 1;
    for (size_t j = 0; j < te->painted.n; j++) {
      const PaintedDelta *pd = &te->painted.v[j];
      acc += w * (pd->q * 3 + pd->r + pd->old_kind * 7 + pd->new_kind * 11);
    }
    for (size_t j = 0; j < te->markers.n; j++) {
      const MarkerDelta *md = &te->markers.v[j];
      acc += w * (md->q + md->new_direction * 5 + md->old_kind * 13);
    }
  }
  timeline_free(&tl);
  return acc;
}

// Runs `expr` once per repetition `r` (a value the optimiser cannot see through), folds the
// results into `sink` and leaves the elapsed microseconds in `us`.
#define TIMED(expr) \
  do { \
    int64_t t0_ = cref_now_us(), s_ = 0; \
    for (int64_t i_ = 0; i_ < n; i_++) { \
      int64_t r = cref_black_box(i_); \
      s_ = cref_wrapping_add(s_, (expr)); \
    } \
    us = cref_now_us() - t0_; \
    sink = cref_wrapping_add(sink, s_); \
  } while (0)

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  Map maps[2] = {make_map(0), make_map(1)};
  Map smap = make_map(0);
  HexTable pa = make_painted(0, 0), pb = make_painted(1000, 1);
  HexTable ma = make_markers(0, 0), mb = make_markers(100, 1);
  GroundType pal[PALETTE_SIZE];
  make_palette(pal);
  MapFile mfs[2] = {make_mapfile(pal, 0), make_mapfile(pal, 1)};
  if (getenv("BENCH17_DUMP_JSON")) {
    Buf js = map_to_json(&maps[0]);
    fwrite(js.p, 1, js.len, stdout);
    free(js.p);
  } else {
    cref_header();
    int64_t sink = 0, us;

    TIMED(c_resolve_move(&maps[0], r & 1));
    cref_row_line("resolve_move", n, us, 10000, c_resolve_move(&maps[0], 0));
    TIMED(c_panel_build(r & 1));
    cref_row_line("panel_build", n, us, 2000, c_panel_build(0));
    TIMED(c_slope_path(&smap, r & 1));
    cref_row_line("slope_path_with_undo", n, us, 2112, c_slope_path(&smap, 0));
    TIMED(c_emit_to_material(&maps[r & 1]));
    cref_row_line("emit_to_material", n, us, 1024, c_emit_to_material(&maps[0]));
    TIMED(c_map_json(&maps[r & 1]));
    cref_row_line("map_json", n, us, 4096, c_map_json(&maps[0]));
    TIMED((r & 1) == 0 ? c_reload_and_record(&pa, &ma, &pb, &mb) : c_reload_and_record(&pb, &mb, &pa, &ma));
    cref_row_line("reload_and_record", n, us, 10000, c_reload_and_record(&pa, &ma, &pb, &mb));
    TIMED(c_mapfile_to_painted(&mfs[r & 1], pal));
    cref_row_line("mapfile_to_painted", n, us, 5000, c_mapfile_to_painted(&mfs[0], pal));
    TIMED(c_truncate_to(r & 1));
    cref_row_line("truncate_to", n, us, 300, c_truncate_to(0));

    cref_time_line(0, sink);
  }
  map_free(&maps[0]);
  map_free(&maps[1]);
  map_free(&smap);
  table_free(&pa);
  table_free(&pb);
  table_free(&ma);
  table_free(&mb);
  free(mfs[0].ground);
  free(mfs[1].ground);
  return 0;
}
