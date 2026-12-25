// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 23: An LRU cache — the C reference twin: a pool of entries allocated once, the
// recency list threaded through them as an intrusive doubly linked list, and an open-addressing
// table (linear probing, backward-shift deletion) from key to entry.
//
// One routine, ONE OP per repetition, on keys that differ by the salt in VALUE, never in the
// amount of work, folded into `sink`:
//   lru_mixed  a fresh cache of 500 entries given 4,000 accesses over 1,000 keys: a hit moves the
//              entry to the front, a miss inserts it there and evicts the least recently used
//              one when full; then the hits, the sum of the values read and a walk of the list
// The `hash` column is one canonical op's result: every lane must print the same one.
#include "../cref.h"

typedef struct Node {
  int64_t key, val;
  struct Node *prev, *next;
} Node;

typedef struct {
  Node *pool;       // `cap` entries; the first `len` are in use
  Node **slots;     // the table: NULL is an empty slot
  size_t mask;      // slot count - 1, a power of two at least twice `cap`
  Node *head, *tail;
  size_t len, cap;
} Lru;

static int64_t key(int64_t i, int64_t salt) {
  return ((i * 1103515245 + 12345 + salt * 7919) % 2147483648LL) % 100000;
}

static size_t slot_of(const Lru *c, int64_t k) {
  return (size_t)(((uint64_t)k * 0x9E3779B97F4A7C15ULL) >> 32) & c->mask;
}

static void lru_init(Lru *c, size_t cap) {
  size_t slots = 16;
  while (slots < cap * 2) slots *= 2;
  c->pool = malloc(cap * sizeof(Node));
  c->slots = calloc(slots, sizeof(Node *));
  if (!c->pool || !c->slots) abort();
  c->mask = slots - 1;
  c->head = c->tail = NULL;
  c->len = 0;
  c->cap = cap;
}

static void lru_free(Lru *c) {
  free(c->pool);
  free(c->slots);
}

static Node *table_find(const Lru *c, int64_t k) {
  for (size_t i = slot_of(c, k);; i = (i + 1) & c->mask) {
    Node *n = c->slots[i];
    if (!n || n->key == k) return n;
  }
}

static void table_insert(Lru *c, Node *n) {
  size_t i = slot_of(c, n->key);
  while (c->slots[i]) i = (i + 1) & c->mask;
  c->slots[i] = n;
}

// Take `k` out and close the gap: every entry after it in the run moves back when its own
// slot lies at or before the hole.
static void table_remove(Lru *c, int64_t k) {
  size_t i = slot_of(c, k);
  while (c->slots[i]->key != k) i = (i + 1) & c->mask;
  for (size_t j = (i + 1) & c->mask; c->slots[j]; j = (j + 1) & c->mask) {
    size_t home = slot_of(c, c->slots[j]->key);
    if (((j - home) & c->mask) >= ((j - i) & c->mask)) {
      c->slots[i] = c->slots[j];
      i = j;
    }
  }
  c->slots[i] = NULL;
}

static void unlink_node(Lru *c, Node *n) {
  if (n->prev) n->prev->next = n->next; else c->head = n->next;
  if (n->next) n->next->prev = n->prev; else c->tail = n->prev;
  n->prev = n->next = NULL;
}

static void push_front(Lru *c, Node *n) {
  n->next = c->head;
  if (c->head) c->head->prev = n; else c->tail = n;
  c->head = n;
}

// The value under `k`, -1 when absent; a hit becomes the most recently used entry.
static int64_t lru_get(Lru *c, int64_t k) {
  Node *n = table_find(c, k);
  if (!n) return -1;
  if (c->head != n) {
    unlink_node(c, n);
    push_front(c, n);
  }
  return n->val;
}

// Store `v` under `k` as the most recently used entry, evicting the least recently used one
// (whose entry is reused) when the cache is full.
static void lru_put(Lru *c, int64_t k, int64_t v) {
  Node *n = table_find(c, k);
  if (n) {
    n->val = v;
    unlink_node(c, n);
    push_front(c, n);
    return;
  }
  if (c->len >= c->cap && c->tail) {
    n = c->tail;
    unlink_node(c, n);
    table_remove(c, n->key);
  } else {
    n = &c->pool[c->len++];
  }
  n->key = k;
  n->val = v;
  n->prev = n->next = NULL;
  table_insert(c, n);
  push_front(c, n);
}

static int64_t lru_mixed(int64_t total, int64_t salt) {
  Lru c;
  lru_init(&c, 500);
  int64_t hits = 0, sum = 0;
  for (int64_t i = 0; i < total; i++) {
    int64_t k = key(i, salt) % 1000;
    int64_t v = lru_get(&c, k);
    if (v < 0) {
      lru_put(&c, k, i);
    } else {
      hits++;
      sum = (sum + v) % 1000000007;
    }
  }
  int64_t walk = 0;
  for (const Node *p = c.head; p; p = p->next) walk = (walk * 31 + p->key) % 1000000007;
  lru_free(&c);
  return hits * 1000003 + (sum + walk) % 1000000007;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 10);
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++)
    sink = cref_wrapping_add(sink, lru_mixed(cref_black_box(4000), cref_black_box(r & 1)));
  int64_t us = cref_now_us() - t0;
  cref_row("lru_mixed", n, us, 4000, lru_mixed(4000, 0), sink);
  return 0;
}
