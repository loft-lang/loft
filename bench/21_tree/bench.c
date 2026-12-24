// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 21: Linked records — the C reference twin.  A binary search tree and a linked list
// built of records that point at records of their own type: `malloc`ed nodes, NULL for "none".
//
// Each routine is ONE OP per repetition, each on keys that differ by the repetition number in
// VALUE, never in the amount of work, folded into `sink`:
//   tree_insert  2,000 distinct keys inserted into a fresh search tree, then its height and an
//                in-order checksum
//   tree_query   4,000 lookups (half of them misses) in a 2,000-key tree built once, an in-order
//                walk and the height
//   tree_delete  a fresh 1,200-key tree, every third key deleted (a node with two children
//                takes its successor's key), then an in-order checksum that also checks the order
//   list_ops     2,000 pushes to the front of a list, 500 inserts after its head, a reversal into
//                a second list, a walk of each, and the first popped empty
//   build_rec    the 2,000-key tree built by the textbook recursive insert
//   enum_list    a 2,000-cell list built, reversed into a second, both walked and freed
//   lookup_copy  the tree_query op again (the loft lane reaches the tree another way)
// The `hash` column is one canonical op's result: every lane must print the same one.
#include "../cref.h"
#include <stdbool.h>

#define MODULUS 1000000007

typedef struct Tree {
  int64_t k;
  struct Tree *left, *right;
} Tree;

typedef struct Node {
  int64_t v;
  struct Node *next;
} Node;

static int64_t key(int64_t i, int64_t salt) { return ((i * 1103515245 + 12345 + salt * 7919) % 2147483648) % 100000; }

static Tree *leaf(int64_t k) {
  Tree *t = malloc(sizeof *t);
  if (!t) abort();
  t->k = k;
  t->left = t->right = NULL;
  return t;
}

static void tree_free(Tree *t) {
  if (!t) return;
  tree_free(t->left);
  tree_free(t->right);
  free(t);
}

static bool insert(Tree *t, int64_t k) {
  for (;;) {
    if (k == t->k) return false;
    Tree **side = k < t->k ? &t->left : &t->right;
    if (!*side) {
      *side = leaf(k);
      return true;
    }
    t = *side;
  }
}

static bool find(const Tree *t, int64_t k) {
  while (t) {
    if (k == t->k) return true;
    t = k < t->k ? t->left : t->right;
  }
  return false;
}

static int64_t height(const Tree *t) {
  if (!t) return 0;
  int64_t l = height(t->left), r = height(t->right);
  return 1 + (l > r ? l : r);
}

// In-order: a weighted sum, -1 when a key is out of order.  `prev` is the key last visited.
static int64_t walk(const Tree *t, int64_t *prev, int64_t acc) {
  if (!t) return acc;
  int64_t a = walk(t->left, prev, acc);
  int64_t p = *prev;
  *prev = t->k;
  if (a < 0 || t->k <= p) return -1;
  return walk(t->right, prev, (a * 31 + t->k) % MODULUS);
}

static int64_t checksum(const Tree *t) {
  int64_t prev = -1;
  return walk(t, &prev, 7);
}

static Tree *build(int64_t total, int64_t salt) {
  Tree *t = leaf(key(0, salt));
  for (int64_t i = 1; i < total; i++) insert(t, key(i, salt));
  return t;
}

// Remove the leftmost node of a non-empty subtree and answer its key.
static int64_t take_min(Tree **slot) {
  while ((*slot)->left) slot = &(*slot)->left;
  Tree *node = *slot;
  int64_t k = node->k;
  *slot = node->right;
  free(node);
  return k;
}

// Delete `k` below the root (the root itself is never asked for); true when found.
static bool remove_key(Tree *t, int64_t k) {
  Tree **slot = k < t->k ? &t->left : &t->right;
  while (*slot && (*slot)->k != k) slot = k < (*slot)->k ? &(*slot)->left : &(*slot)->right;
  Tree *node = *slot;
  if (!node) return false;
  if (node->left && node->right) {
    node->k = take_min(&node->right);
  } else {
    *slot = node->left ? node->left : node->right;
    free(node);
  }
  return true;
}

static int64_t tree_insert(int64_t total, int64_t salt) {
  Tree *t = build(total, salt);
  int64_t result = height(t) * 1000003 + checksum(t);
  tree_free(t);
  return result;
}

static int64_t tree_query(const Tree *t, int64_t total, int64_t salt) {
  int64_t hits = 0;
  for (int64_t i = 0; i < total * 2; i++)
    if (find(t, key(i, salt))) hits++;
  return hits * 1000003 + checksum(t) + height(t);
}

static int64_t tree_delete(int64_t total, int64_t salt) {
  Tree *t = build(total, salt);
  int64_t gone = 0;
  for (int64_t i = 1; i < total; i++)
    if (i % 3 == 0 && remove_key(t, key(i, salt))) gone++;
  int64_t result = gone * 1000003 + checksum(t);
  tree_free(t);
  return result;
}

static Node *cons(int64_t v, Node *next) {
  Node *n = malloc(sizeof *n);
  if (!n) abort();
  n->v = v;
  n->next = next;
  return n;
}

// Free a list one node at a time; answers how many there were.
static int64_t list_free(Node *l) {
  int64_t n = 0;
  while (l) {
    Node *next = l->next;
    free(l);
    l = next;
    n++;
  }
  return n;
}

static int64_t list_ops(int64_t total, int64_t salt) {
  Node *h = cons(salt, NULL);
  for (int64_t i = 1; i < total; i++) h = cons(key(i, salt), h);
  for (int64_t i = 0; i < total / 4; i++) h->next = cons(i, h->next);
  Node *r = NULL;
  int64_t sum = 0;
  for (const Node *c = h; c; c = c->next) {
    sum = (sum * 31 + c->v) % MODULUS;
    r = cons(c->v, r);
  }
  int64_t back = 0;
  for (const Node *c = r; c; c = c->next) back = (back * 17 + c->v) % MODULUS;
  int64_t n = list_free(h);
  list_free(r);
  return (sum + back) % MODULUS + n;
}

// Insert `k` by the textbook recursion: the subtree is passed in and handed back.
static Tree *insert_rec(Tree *t, int64_t k) {
  if (!t) return leaf(k);
  if (k < t->k)
    t->left = insert_rec(t->left, k);
  else if (k > t->k)
    t->right = insert_rec(t->right, k);
  return t;
}

static int64_t build_rec(int64_t total, int64_t salt) {
  Tree *t = NULL;
  for (int64_t i = 0; i < total; i++) t = insert_rec(t, key(i, salt));
  int64_t result = height(t) * 1000003 + checksum(t);
  tree_free(t);
  return result;
}

// The list the other lanes write as a sum type (nil | cons): in C that is the NULL-ended list.
static int64_t enum_list(int64_t total, int64_t salt) {
  Node *l = NULL;
  for (int64_t i = 0; i < total; i++) l = cons(key(i, salt), l);
  int64_t sum = 0;
  Node *r = NULL;
  for (const Node *c = l; c; c = c->next) {
    sum = (sum * 31 + c->v) % MODULUS;
    r = cons(c->v, r);
  }
  int64_t back = 0, n = 0;
  for (const Node *c = r; c; c = c->next) {
    back = (back * 17 + c->v) % MODULUS;
    n++;
  }
  list_free(l);
  list_free(r);
  return (sum + back) % MODULUS + n;
}

static int64_t lookup_copy(const Tree *t, int64_t total, int64_t salt) {
  int64_t hits = 0;
  for (int64_t i = 0; i < total * 2; i++)
    if (find(t, key(i, salt))) hits++;
  return hits * 1000003 + checksum(t) + height(t);
}

// Time `n` repetitions of `op` (which may use `r`), then print its table: `hash` is `canon`.
#define MEASURE(name, items, op, canon)                               \
  do {                                                                \
    int64_t t0 = cref_now_us(), sink = 0;                             \
    for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, op); \
    int64_t us = cref_now_us() - t0;                                  \
    cref_row(name, n, us, items, canon, sink);                        \
  } while (0)

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 10);
  MEASURE("tree_insert", 2000, tree_insert(cref_black_box(2000), cref_black_box(r & 1)), tree_insert(2000, 0));
  Tree *q = build(2000, 0);
  MEASURE("tree_query", 4000, tree_query(q, cref_black_box(2000), cref_black_box(r & 1)), tree_query(q, 2000, 0));
  MEASURE("tree_delete", 1200, tree_delete(cref_black_box(1200), cref_black_box(r & 1)), tree_delete(1200, 0));
  MEASURE("list_ops", 2000, list_ops(cref_black_box(2000), cref_black_box(r & 1)), list_ops(2000, 0));
  MEASURE("build_rec", 2000, build_rec(cref_black_box(2000), cref_black_box(r & 1)), build_rec(2000, 0));
  MEASURE("enum_list", 2000, enum_list(cref_black_box(2000), cref_black_box(r & 1)), enum_list(2000, 0));
  MEASURE("lookup_copy", 4000, lookup_copy(q, cref_black_box(2000), cref_black_box(r & 1)), lookup_copy(q, 2000, 0));
  tree_free(q);
  return 0;
}
