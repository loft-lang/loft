// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 22: A recursive enum — arithmetic expressions as a user-built tree — the C
// reference twin: a tagged union whose children are malloc'd nodes.
//
// Five routines, each ONE OP per repetition on a complete expression of depth 10 (1,024
// numbers, 1,023 operators): its SHAPE is fixed, the salt changes which operator each node is
// and which number each leaf holds, so the work never varies with it.  Folded into `sink`:
//   expr_build     an expression built by recursion, then its size and its value
//   expr_eval      the value of a prebuilt expression (modulo 1,000,000,007), its numbers shifted
//                  by the salt
//   expr_simplify  a prebuilt expression rewritten without `x * 0`, `x * 1` and `x + 0`, then the
//                  size and the value of the result (the value must not change)
//   expr_render    a prebuilt expression rendered as fully parenthesised text, then its length
//                  and a hash of its characters
//   expr_unspan    a prebuilt tree whose every node sits under 0-2 `Span` wrappers, folded by a
//                  walk that strips the wrappers at each node with a helper answering a pointer
// The `hash` column is one canonical op's result: every lane must print the same one.
#include "../cref.h"

#define MOD 1000000007

static void *alloc(size_t size) {
  void *p = malloc(size);
  if (!p) abort();
  return p;
}

typedef enum { NUM, ADD, MUL } ExprTag;
typedef struct Expr {
  ExprTag tag;
  union {
    int64_t num;
    struct {
      struct Expr *l, *r;
    } op;
  } u;
} Expr;

static Expr *expr_num(int64_t v) {
  Expr *e = alloc(sizeof *e);
  e->tag = NUM;
  e->u.num = v;
  return e;
}
static Expr *expr_op(ExprTag tag, Expr *l, Expr *r) {
  Expr *e = alloc(sizeof *e);
  e->tag = tag;
  e->u.op.l = l;
  e->u.op.r = r;
  return e;
}
static void expr_free(Expr *e) {
  if (e->tag != NUM) {
    expr_free(e->u.op.l);
    expr_free(e->u.op.r);
  }
  free(e);
}

static int64_t key(int64_t i, int64_t salt) { return ((i * 1103515245 + 12345 + salt * 7919) % 2147483648) % 100000; }

// The complete expression of depth `d` whose root is node `i` in heap order.
static Expr *gen(int64_t d, int64_t i, int64_t salt) {
  int64_t h = key(i, salt);
  if (d == 0) return expr_num(h % 10);
  Expr *l = gen(d - 1, 2 * i + 1, salt);
  Expr *r = gen(d - 1, 2 * i + 2, salt);
  return expr_op((h / 7) % 2 == 0 ? ADD : MUL, l, r);
}

static int64_t size(const Expr *e) { return e->tag == NUM ? 1 : 1 + size(e->u.op.l) + size(e->u.op.r); }

static int64_t eval(const Expr *e, int64_t shift) {
  switch (e->tag) {
    case NUM: return e->u.num + shift;
    case ADD: return (eval(e->u.op.l, shift) + eval(e->u.op.r, shift)) % MOD;
    default: return (eval(e->u.op.l, shift) * eval(e->u.op.r, shift)) % MOD;
  }
}

static int is_num(const Expr *e, int64_t n) { return e->tag == NUM && e->u.num == n; }

// `x * 0` is 0, `x * 1` and `x + 0` are x; applied bottom-up.  The result is a new tree.
static Expr *simplify(const Expr *e) {
  if (e->tag == NUM) return expr_num(e->u.num);
  Expr *a = simplify(e->u.op.l);
  Expr *b = simplify(e->u.op.r);
  if (e->tag == ADD) {
    if (is_num(a, 0)) {
      free(a);
      return b;
    }
    if (is_num(b, 0)) {
      free(b);
      return a;
    }
    return expr_op(ADD, a, b);
  }
  if (is_num(a, 0) || is_num(b, 0)) {
    expr_free(a);
    expr_free(b);
    return expr_num(0);
  }
  if (is_num(a, 1)) {
    free(a);
    return b;
  }
  if (is_num(b, 1)) {
    free(b);
    return a;
  }
  return expr_op(MUL, a, b);
}

// A growable text buffer.
typedef struct {
  char *s;
  size_t len, cap;
} Text;

static void text_reserve(Text *t, size_t more) {
  if (t->len + more <= t->cap) return;
  while (t->len + more > t->cap) t->cap = t->cap ? t->cap * 2 : 64;
  t->s = realloc(t->s, t->cap);
  if (!t->s) abort();
}
static void text_char(Text *t, char c) {
  text_reserve(t, 1);
  t->s[t->len++] = c;
}
static void text_int(Text *t, int64_t v) {
  char digits[24];
  int n = snprintf(digits, sizeof digits, "%lld", (long long)v);
  text_reserve(t, (size_t)n);
  memcpy(t->s + t->len, digits, (size_t)n);
  t->len += (size_t)n;
}

static void render(const Expr *e, Text *out) {
  if (e->tag == NUM) {
    text_int(out, e->u.num);
    return;
  }
  text_char(out, '(');
  render(e->u.op.l, out);
  text_char(out, e->tag == ADD ? '+' : '*');
  render(e->u.op.r, out);
  text_char(out, ')');
}

typedef enum { LEAF, PAIR, SPAN } NodeTag;
typedef struct Node {
  NodeTag tag;
  union {
    int64_t leaf;
    struct {
      struct Node *l, *r;
    } pair;
    struct Node *span;
  } u;
} Node;

// The complete tree of depth `d` rooted at node `i`, each node under 0-2 `Span` wrappers.
static Node *sgen(int64_t d, int64_t i, int64_t salt) {
  int64_t h = key(i, salt);
  Node *n = alloc(sizeof *n);
  if (d == 0) {
    n->tag = LEAF;
    n->u.leaf = h % 10;
  } else {
    n->tag = PAIR;
    n->u.pair.l = sgen(d - 1, 2 * i + 1, salt);
    n->u.pair.r = sgen(d - 1, 2 * i + 2, salt);
  }
  for (int64_t k = 0; k < (h / 3) % 3; k++) {
    Node *w = alloc(sizeof *w);
    w->tag = SPAN;
    w->u.span = n;
    n = w;
  }
  return n;
}
static void node_free(Node *n) {
  if (n->tag == PAIR) {
    node_free(n->u.pair.l);
    node_free(n->u.pair.r);
  } else if (n->tag == SPAN) {
    node_free(n->u.span);
  }
  free(n);
}

// The node under every wrapper of `n`.
static const Node *unspan(const Node *n) {
  while (n->tag == SPAN) n = n->u.span;
  return n;
}

// An order-sensitive fold over the unwrapped tree.
static int64_t fold(const Node *n) {
  n = unspan(n);
  if (n->tag == LEAF) return n->u.leaf;
  return (fold(n->u.pair.l) * 31 + fold(n->u.pair.r)) % MOD;
}

static int64_t expr_build(int64_t salt) {
  Expr *e = gen(10, 0, salt);
  int64_t result = size(e) * 1000003 + eval(e, 0);
  expr_free(e);
  return result;
}

static int64_t expr_eval(const Expr *e, int64_t salt) { return eval(e, salt); }

static int64_t expr_simplify(const Expr *e) {
  Expr *s = simplify(e);
  int64_t result = size(s) * 1000003 + eval(s, 0);
  expr_free(s);
  return result;
}

static int64_t expr_render(const Expr *e) {
  Text s = {0};
  render(e, &s);
  int64_t h = 0;
  for (size_t i = 0; i < s.len; i++) h = (h * 31 + (unsigned char)s.s[i]) % MOD;
  int64_t result = (int64_t)s.len * 1000003 + h;
  free(s.s);
  return result;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 10);
  int64_t t0 = cref_now_us();
  int64_t sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, expr_build(cref_black_box(r & 1)));
  cref_row("expr_build", n, cref_now_us() - t0, 2047, expr_build(0), sink);

  Expr *e[2] = {gen(10, 0, 0), gen(10, 0, 1)};
  t0 = cref_now_us();
  sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, expr_eval(e[cref_black_box(r & 1)], r & 1));
  cref_row("expr_eval", n, cref_now_us() - t0, 2047, expr_eval(e[0], 0), sink);

  t0 = cref_now_us();
  sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, expr_simplify(e[cref_black_box(r & 1)]));
  cref_row("expr_simplify", n, cref_now_us() - t0, 2047, expr_simplify(e[0]), sink);

  t0 = cref_now_us();
  sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, expr_render(e[cref_black_box(r & 1)]));
  cref_row("expr_render", n, cref_now_us() - t0, 2047, expr_render(e[0]), sink);

  Node *s[2] = {sgen(10, 0, 0), sgen(10, 0, 1)};
  t0 = cref_now_us();
  sink = 0;
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, fold(s[cref_black_box(r & 1)]));
  cref_row("expr_unspan", n, cref_now_us() - t0, 2047, fold(s[0]), sink);

  for (int i = 0; i < 2; i++) {
    expr_free(e[i]);
    node_free(s[i]);
  }
  return 0;
}
