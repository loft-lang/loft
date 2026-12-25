// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 15: KEYED collections — the C reference twin.
//
// An open-addressing table (linear probing, a multiplicative hash, removal by shifting the
// run back) stands for loft's `hash`, a balanced search tree (an AA tree in a node pool) for
// `index`, and an array kept sorted by binary-search insert for `sorted` — the same
// contiguous layout and the same tail move on an out-of-order insert, which is the trade
// `sorted` makes on purpose (a random insert that must be fast uses `index`).  What a C
// author writes with libc alone.  Text keys are counted in the shared text-keyed table over
// borrowed keys.  Same keys, same order of work, same result per op as bench.loft — the hash
// column is the receipt.
#include "../cref.h"

static void *grow(void *data, size_t count, size_t *cap, size_t size) {
  if (count < *cap) return data;
  *cap = *cap ? *cap * 2 : 16;
  data = realloc(data, *cap * size);
  if (!data) abort();
  return data;
}

// ── a table from a 64-bit key to a 64-bit value ──────────────────────────────────────────
typedef struct {
  int64_t key, val;
} Pair;
typedef struct {
  Pair *slots;
  uint8_t *used;
  size_t cap, count;
  int shift; // 64 - log2(cap)
} IntMap;

static size_t imap_home(const IntMap *m, int64_t key) {
  return (size_t)(((uint64_t)key * 0x9E3779B97F4A7C15ULL) >> m->shift);
}
static void imap_put(IntMap *m, int64_t key, int64_t val);
static void imap_grow(IntMap *m) {
  IntMap old = *m;
  m->cap = old.cap ? old.cap * 2 : 16;
  m->shift = old.cap ? old.shift - 1 : 60;
  m->count = 0;
  m->slots = malloc(m->cap * sizeof(Pair));
  m->used = calloc(m->cap, 1);
  if (!m->slots || !m->used) abort();
  for (size_t i = 0; i < old.cap; i++)
    if (old.used[i]) imap_put(m, old.slots[i].key, old.slots[i].val);
  free(old.slots);
  free(old.used);
}
// Insert, or overwrite the value of a key the table holds.
static void imap_put(IntMap *m, int64_t key, int64_t val) {
  if (m->count * 4 >= m->cap * 3) imap_grow(m);
  size_t mask = m->cap - 1, i = imap_home(m, key);
  while (m->used[i]) {
    if (m->slots[i].key == key) {
      m->slots[i].val = val;
      return;
    }
    i = (i + 1) & mask;
  }
  m->used[i] = 1;
  m->slots[i] = (Pair){key, val};
  m->count++;
}
// The value slot for `key`, or NULL.
static int64_t *imap_get(const IntMap *m, int64_t key) {
  if (!m->cap) return NULL;
  size_t mask = m->cap - 1, i = imap_home(m, key);
  while (m->used[i]) {
    if (m->slots[i].key == key) return &m->slots[i].val;
    i = (i + 1) & mask;
  }
  return NULL;
}
// Remove `key`: close the hole by moving back each later entry of the run that may sit there.
static void imap_remove(IntMap *m, int64_t key) {
  if (!m->cap) return;
  size_t mask = m->cap - 1, hole = imap_home(m, key);
  while (m->used[hole] && m->slots[hole].key != key) hole = (hole + 1) & mask;
  if (!m->used[hole]) return;
  for (size_t j = (hole + 1) & mask; m->used[j]; j = (j + 1) & mask) {
    size_t home = imap_home(m, m->slots[j].key);
    if (((j - home) & mask) >= ((j - hole) & mask)) {
      m->slots[hole] = m->slots[j];
      hole = j;
    }
  }
  m->used[hole] = 0;
  m->count--;
}
static void imap_free(IntMap *m) {
  free(m->slots);
  free(m->used);
  *m = (IntMap){0};
}

// ── a balanced search tree (AA tree); nodes are pool indices, 0 is the empty tree ────────
typedef struct {
  int64_t key, val;
  int32_t left, right, level;
} Node;
typedef struct {
  Node *nodes;
  size_t count, cap;
  int32_t root;
} Tree;

static int32_t tree_skew(Node *n, int32_t t) {
  int32_t l = n[t].left;
  if (l == 0 || n[l].level != n[t].level) return t;
  n[t].left = n[l].right;
  n[l].right = t;
  return l;
}
static int32_t tree_split(Node *n, int32_t t) {
  int32_t r = n[t].right;
  if (r == 0 || n[n[r].right].level != n[t].level) return t;
  n[t].right = n[r].left;
  n[r].left = t;
  n[r].level++;
  return r;
}
static int32_t tree_insert(Tree *tr, int32_t t, int64_t key, int64_t val) {
  if (t == 0) {
    tr->nodes = grow(tr->nodes, tr->count, &tr->cap, sizeof(Node));
    tr->nodes[tr->count] = (Node){key, val, 0, 0, 1};
    return (int32_t)tr->count++;
  }
  if (key < tr->nodes[t].key) {
    int32_t c = tree_insert(tr, tr->nodes[t].left, key, val);
    tr->nodes[t].left = c;
  } else if (key > tr->nodes[t].key) {
    int32_t c = tree_insert(tr, tr->nodes[t].right, key, val);
    tr->nodes[t].right = c;
  } else {
    tr->nodes[t].val = val;
    return t;
  }
  return tree_split(tr->nodes, tree_skew(tr->nodes, t));
}
static void tree_put(Tree *tr, int64_t key, int64_t val) {
  if (tr->count == 0) { // node 0: the empty tree, level 0
    tr->nodes = grow(tr->nodes, 0, &tr->cap, sizeof(Node));
    tr->nodes[0] = (Node){0, 0, 0, 0, 0};
    tr->count = 1;
  }
  tr->root = tree_insert(tr, tr->root, key, val);
}
static const int64_t *tree_get(const Tree *tr, int64_t key) {
  for (int32_t t = tr->root; t != 0;) {
    const Node *n = &tr->nodes[t];
    if (key == n->key) return &n->val;
    t = key < n->key ? n->left : n->right;
  }
  return NULL;
}

// ── the benchmark ────────────────────────────────────────────────────────────────────────
static int64_t key_of(int64_t i, int64_t salt) { return (i * 7919 + salt) % 1000003; }

typedef struct {
  char text[24];
  size_t len;
} Word;

static Word *make_words(int64_t count) {
  Word *w = malloc((size_t)count * sizeof *w);
  if (!w) abort();
  for (int64_t i = 0; i < count; i++)
    w[i].len = (size_t)snprintf(w[i].text, sizeof w[i].text, "key-%lld-%lld", (long long)((i * 7919) % 100003),
                                (long long)(i % 7));
  return w;
}

static IntMap fill_hash(int64_t count, int64_t salt) {
  IntMap db = {0};
  for (int64_t i = 0; i < count; i++) imap_put(&db, key_of(i, salt), i);
  return db;
}

static int64_t k_hash_fill(int64_t count, int64_t salt) {
  IntMap db = fill_hash(count, salt);
  int64_t res = *imap_get(&db, key_of(count / 2, salt)) + *imap_get(&db, key_of(7, salt));
  imap_free(&db);
  return res;
}

static int64_t k_hash_find(const IntMap *db, int64_t count, int64_t salt) {
  int64_t acc = 0;
  for (int64_t i = 0; i < count; i++) {
    const int64_t *val = imap_get(db, key_of(i, 0));
    if (val) acc += *val & 1023;
    if (imap_get(db, key_of(i, 0) + 1000003 + salt)) acc += 1000000;
  }
  return acc;
}

static int64_t k_hash_update(IntMap *db, int64_t count, int64_t salt) {
  for (int64_t i = 0; i < count; i++) {
    int64_t *val = imap_get(db, key_of(i, 0));
    if (val) *val = i + salt;
  }
  return *imap_get(db, key_of(count - 1, 0)) + *imap_get(db, key_of(3, 0));
}

static int64_t k_hash_remove(int64_t count, int64_t salt) {
  IntMap db = fill_hash(count, salt);
  for (int64_t i = 0; i < count; i += 2) imap_remove(&db, key_of(i, salt));
  int64_t left = 0;
  for (int64_t i = 0; i < count; i++)
    if (imap_get(&db, key_of(i, salt))) left++;
  imap_free(&db);
  return left;
}

static int64_t k_text_keys(const Word *words, size_t count, int64_t salt) {
  CrefMap db = {0};
  for (size_t i = 0; i < count; i++) {
    size_t before = db.count;
    int64_t *c = cref_map_entry(&db, words[i].text, words[i].len);
    if (db.count != before) *c = 1 + salt;
    else *c += 1;
  }
  int64_t acc = 0;
  for (size_t i = 0; i < count; i++) acc += *cref_map_find(&db, words[i].text, words[i].len);
  cref_map_free(&db);
  return acc;
}

static int cmp_i64(const void *a, const void *b) {
  int64_t x = *(const int64_t *)a, y = *(const int64_t *)b;
  return (x > y) - (x < y);
}

// The walk in key order: the table has none, so the keys are collected and sorted first,
// which is the work loft's `for e in h` does per pass.
static int64_t k_hash_walk(const IntMap *db, int64_t salt) {
  int64_t *keys = malloc((db->count ? db->count : 1) * sizeof *keys);
  if (!keys) abort();
  size_t len = 0;
  for (size_t i = 0; i < db->cap; i++)
    if (db->used[i]) keys[len++] = db->slots[i].key;
  qsort(keys, len, sizeof *keys, cmp_i64);
  int64_t acc = 0, prev = -1;
  for (size_t i = 0; i < len; i++) {
    int64_t id = keys[i];
    if (id < prev) {
      acc = -1;
      break;
    }
    prev = id;
    acc = ((acc ^ *imap_get(db, id)) + (id & 7) + salt) & 16777215;
  }
  free(keys);
  return acc;
}

// A sorted array: find the slot by binary search, shift the tail, write.  An equal key takes
// the older record's slot (latest insert wins), as loft's `sorted` does.
static int64_t k_sorted(int64_t count, int64_t salt) {
  Pair *db = NULL;
  size_t len = 0, cap = 0;
  for (int64_t i = 0; i < count; i++) {
    int64_t id = key_of(i, salt);
    size_t lo = 0, hi = len;
    while (lo < hi) {
      size_t mid = lo + (hi - lo) / 2;
      if (db[mid].key < id) lo = mid + 1;
      else hi = mid;
    }
    if (lo < len && db[lo].key == id) {
      db[lo].val = i;
      continue;
    }
    db = grow(db, len, &cap, sizeof *db);
    memmove(db + lo + 1, db + lo, (len - lo) * sizeof *db);
    db[lo] = (Pair){id, i};
    len++;
  }
  int64_t acc = 0, prev = -1;
  for (size_t i = 0; i < len; i++) {
    if (db[i].key < prev) {
      acc = -1;
      break;
    }
    prev = db[i].key;
    acc = ((acc ^ db[i].val) + (db[i].key & 7)) & 16777215;
  }
  free(db);
  return acc;
}

static int64_t k_index(int64_t count, int64_t salt) {
  Tree db = {0};
  for (int64_t i = 0; i < count; i++) tree_put(&db, key_of(i, salt), i);
  int64_t acc = 0;
  for (int64_t i = 0; i < count; i++) {
    const int64_t *val = tree_get(&db, key_of(i, salt));
    if (val) acc += *val & 255;
  }
  free(db.nodes);
  return acc;
}

// The consumer's group: one record set reached by position and by key.
typedef struct {
  int64_t val;
} G;

static int64_t k_grouped(int64_t count, int64_t salt) {
  G *all = NULL;
  size_t len = 0, cap = 0;
  IntMap by_id = {0};
  for (int64_t i = 0; i < count; i++) {
    imap_put(&by_id, key_of(i, salt), (int64_t)len);
    all = grow(all, len, &cap, sizeof *all);
    all[len++] = (G){i};
  }
  int64_t acc = 0;
  for (int64_t i = 0; i < count; i++) {
    const int64_t *at = imap_get(&by_id, key_of(i, salt));
    if (at) acc += all[*at].val & 255;
  }
  acc += (int64_t)len;
  imap_free(&by_id);
  free(all);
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
  int64_t n = cref_arg_n(argc, argv, 40);
  const int64_t count = 5000;
  IntMap standing = fill_hash(count, 0);
  Word *words = make_words(2000);
  cref_header();
  int64_t sink = 0;

  TIMED("hash_fill", count, k_hash_fill(cref_black_box(count), r & 1), k_hash_fill(count, 0));
  TIMED("hash_find", count * 2, k_hash_find(&standing, count, r & 1), k_hash_find(&standing, count, 0));
  TIMED("hash_update", count, k_hash_update(&standing, count, r & 1), k_hash_update(&standing, count, 0));
  TIMED("hash_remove", count, k_hash_remove(cref_black_box(count), r & 1), k_hash_remove(count, 0));
  TIMED("hash_text_keys", 2000, k_text_keys(words, 2000, r & 1), k_text_keys(words, 2000, 0));
  TIMED("hash_walk", count, k_hash_walk(&standing, r & 1), k_hash_walk(&standing, 0));
  TIMED("sorted_fill_walk", count, k_sorted(cref_black_box(count), r & 1), k_sorted(count, 0));
  TIMED("index_fill_find", count, k_index(cref_black_box(count), r & 1), k_index(count, 0));
  TIMED("grouped_fill_find", count, k_grouped(cref_black_box(count), r & 1), k_grouped(count, 0));

  cref_time_line(0, sink);
  imap_free(&standing);
  free(words);
  return 0;
}
