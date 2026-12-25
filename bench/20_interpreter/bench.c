// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// Benchmark 20: a bytecode interpreter (consumer: @PLN91's self-host, `selfhost/src/run.loft`)
// — the C reference twin.
//
// The same run loop over the same ops as bench.loft: a `switch` on an opcode enum, each op an
// `Op { code, a, b }` read out of an array, a growable value stack, the call frames in a
// growable array of records — and loft's integer semantics on it: a null operand, an overflow
// or a division by zero is null.  Null is the one value no integer op can produce, INT64_MIN.
// The `hash` column must equal the loft lanes'.
#include "../cref.h"

// Every code the self-host's lowering emits, used by these programs or not.
typedef enum {
  OP_PUSH_INT,
  OP_LOAD,
  OP_STORE,
  OP_POP,
  OP_JUMP,
  OP_JUMP_IF_FALSE,
  OP_CALL,
  OP_RET,
  OP_ADD,
  OP_SUB,
  OP_MUL,
  OP_DIV,
  OP_REM,
  OP_EQ,
  OP_NE,
  OP_LT,
  OP_LE,
  OP_GT,
  OP_GE,
  OP_BIT_AND,
  OP_BIT_OR,
  OP_BIT_XOR,
  OP_NOT,
  OP_NON_NULL,
  OP_PUSH_NULL
} Code;

typedef struct {
  Code code;
  int64_t a, b;
} Op;

typedef struct {
  const Op *ops;
  int64_t slots, params;
} Prog;

typedef struct {
  int64_t def, pc, base;
} Frame;

#define NIL INT64_MIN

static inline int64_t arith(Code code, int64_t x, int64_t y) {
  int64_t r;
  if (code == OP_EQ) return x == y;
  if (code == OP_NE) return x != y;
  if (x == NIL || y == NIL) return NIL;
  switch (code) {
    case OP_ADD: return __builtin_add_overflow(x, y, &r) ? NIL : r;
    case OP_SUB: return __builtin_sub_overflow(x, y, &r) ? NIL : r;
    case OP_MUL: return __builtin_mul_overflow(x, y, &r) ? NIL : r;
    case OP_DIV: return y == 0 ? NIL : x / y;  // x is not INT64_MIN here, so x / -1 fits
    case OP_REM: return y == 0 ? NIL : x % y;
    case OP_BIT_AND: return x & y;
    case OP_BIT_OR: return x | y;
    case OP_BIT_XOR: return x ^ y;
    case OP_LT: return x < y;
    case OP_LE: return x <= y;
    case OP_GT: return x > y;
    case OP_GE: return x >= y;
    default: return 0;
  }
}

// Room for one more value at `sp`.
static inline void reserve(int64_t **stack, int64_t *cap, int64_t sp) {
  if (sp < *cap) return;
  *cap = *cap ? *cap * 2 : 16;
  *stack = realloc(*stack, (size_t)*cap * sizeof(int64_t));
  if (!*stack) abort();
}
#define PUSH(v)                     \
  do {                              \
    reserve(&stack, &cap, sp);      \
    stack[sp++] = (v);              \
  } while (0)

static int64_t run(const Prog *progs, int64_t entry, const int64_t *args, int64_t nargs) {
  int64_t *stack = NULL, cap = 0, sp = 0;
  Frame *frames = NULL;
  int64_t fcap = 0, fp = 0;
  for (int64_t i = 0; i < nargs; i++) PUSH(args[i]);
  for (int64_t i = nargs; i < progs[entry].slots; i++) PUSH(0);
  int64_t def = entry, pc = 0, base = 0;
  const Op *ops = progs[entry].ops;
  for (;;) {
    Op op = ops[pc++];
    switch (op.code) {
      case OP_PUSH_INT: PUSH(op.a); break;
      case OP_LOAD: {
        int64_t v = stack[base + op.a];
        PUSH(v);
        break;
      }
      case OP_STORE:
        sp--;
        stack[base + op.a] = stack[sp];
        break;
      case OP_POP: sp--; break;
      case OP_JUMP: pc = op.a; break;
      case OP_JUMP_IF_FALSE:
        if (stack[--sp] == 0) pc = op.a;
        break;
      case OP_CALL:
        if (fp == fcap) {
          fcap = fcap ? fcap * 2 : 16;
          frames = realloc(frames, (size_t)fcap * sizeof(Frame));
          if (!frames) abort();
        }
        frames[fp++] = (Frame){def, pc, base};
        def = op.a;
        pc = 0;
        base = sp - op.b;
        for (int64_t i = op.b; i < progs[def].slots; i++) PUSH(0);
        ops = progs[def].ops;
        break;
      case OP_RET: {
        int64_t v = stack[--sp];
        if (fp == 0) {
          free(stack);
          free(frames);
          return v;
        }
        sp = base;
        fp--;
        def = frames[fp].def;
        pc = frames[fp].pc;
        base = frames[fp].base;
        ops = progs[def].ops;
        PUSH(v);
        break;
      }
      case OP_PUSH_NULL: PUSH(NIL); break;
      case OP_NOT: stack[sp - 1] = stack[sp - 1] == 1 ? 0 : 1; break;
      case OP_NON_NULL: stack[sp - 1] = stack[sp - 1] != NIL; break;
      default: {
        int64_t y = stack[--sp];
        int64_t x = stack[--sp];
        stack[sp++] = arith(op.code, x, y);
        break;
      }
    }
  }
}

static const Op fib_ops[] = {
    {OP_LOAD, 0, 0}, {OP_PUSH_INT, 1, 0}, {OP_LE, 0, 0}, {OP_JUMP_IF_FALSE, 6, 0},
    {OP_LOAD, 0, 0}, {OP_RET, 0, 0},
    {OP_LOAD, 0, 0}, {OP_PUSH_INT, 1, 0}, {OP_SUB, 0, 0}, {OP_CALL, 0, 1},
    {OP_LOAD, 0, 0}, {OP_PUSH_INT, 2, 0}, {OP_SUB, 0, 0}, {OP_CALL, 0, 1},
    {OP_ADD, 0, 0}, {OP_RET, 0, 0},
};
static const Op mix_ops[] = {
    {OP_LOAD, 1, 0}, {OP_STORE, 2, 0}, {OP_PUSH_INT, 0, 0}, {OP_STORE, 3, 0},
    {OP_LOAD, 3, 0}, {OP_LOAD, 0, 0}, {OP_LT, 0, 0}, {OP_JUMP_IF_FALSE, 23, 0},
    {OP_LOAD, 2, 0}, {OP_LOAD, 3, 0}, {OP_BIT_XOR, 0, 0},
    {OP_LOAD, 3, 0}, {OP_PUSH_INT, 7, 0}, {OP_BIT_AND, 0, 0},
    {OP_ADD, 0, 0}, {OP_PUSH_INT, 16777215, 0}, {OP_BIT_AND, 0, 0}, {OP_STORE, 2, 0},
    {OP_LOAD, 3, 0}, {OP_PUSH_INT, 1, 0}, {OP_ADD, 0, 0}, {OP_STORE, 3, 0}, {OP_JUMP, 4, 0},
    {OP_LOAD, 2, 0}, {OP_RET, 0, 0},
};
static const Op collatz_ops[] = {
    {OP_LOAD, 0, 0}, {OP_STORE, 1, 0}, {OP_PUSH_INT, 1, 0}, {OP_STORE, 2, 0},
    {OP_PUSH_INT, 0, 0}, {OP_STORE, 3, 0},
    {OP_LOAD, 3, 0}, {OP_PUSH_INT, 10000000, 0}, {OP_LT, 0, 0}, {OP_JUMP_IF_FALSE, 41, 0},
    {OP_LOAD, 1, 0}, {OP_PUSH_INT, 1, 0}, {OP_EQ, 0, 0}, {OP_JUMP_IF_FALSE, 15, 0}, {OP_JUMP, 41, 0},
    {OP_LOAD, 1, 0}, {OP_PUSH_INT, 2, 0}, {OP_REM, 0, 0}, {OP_PUSH_INT, 0, 0}, {OP_EQ, 0, 0},
    {OP_JUMP_IF_FALSE, 26, 0},
    {OP_LOAD, 1, 0}, {OP_PUSH_INT, 2, 0}, {OP_DIV, 0, 0}, {OP_STORE, 1, 0}, {OP_JUMP, 32, 0},
    {OP_PUSH_INT, 3, 0}, {OP_LOAD, 1, 0}, {OP_MUL, 0, 0}, {OP_PUSH_INT, 1, 0}, {OP_ADD, 0, 0},
    {OP_STORE, 1, 0},
    {OP_LOAD, 2, 0}, {OP_PUSH_INT, 1, 0}, {OP_ADD, 0, 0}, {OP_STORE, 2, 0},
    {OP_LOAD, 3, 0}, {OP_PUSH_INT, 1, 0}, {OP_ADD, 0, 0}, {OP_STORE, 3, 0}, {OP_JUMP, 6, 0},
    {OP_LOAD, 2, 0}, {OP_RET, 0, 0},
};
static const Op longest_ops[] = {
    {OP_PUSH_INT, 0, 0}, {OP_STORE, 2, 0}, {OP_PUSH_INT, 0, 0}, {OP_STORE, 3, 0},
    {OP_LOAD, 0, 0}, {OP_STORE, 4, 0},
    {OP_LOAD, 4, 0}, {OP_LOAD, 1, 0}, {OP_LT, 0, 0}, {OP_JUMP_IF_FALSE, 26, 0},
    {OP_LOAD, 4, 0}, {OP_CALL, 2, 1}, {OP_STORE, 5, 0},
    {OP_LOAD, 5, 0}, {OP_LOAD, 2, 0}, {OP_GT, 0, 0}, {OP_JUMP_IF_FALSE, 21, 0},
    {OP_LOAD, 5, 0}, {OP_STORE, 2, 0}, {OP_LOAD, 4, 0}, {OP_STORE, 3, 0},
    {OP_LOAD, 4, 0}, {OP_PUSH_INT, 1, 0}, {OP_ADD, 0, 0}, {OP_STORE, 4, 0}, {OP_JUMP, 6, 0},
    {OP_LOAD, 3, 0}, {OP_PUSH_INT, 1000, 0}, {OP_MUL, 0, 0}, {OP_LOAD, 2, 0}, {OP_ADD, 0, 0},
    {OP_RET, 0, 0},
};

static const Prog progs[] = {
    {fib_ops, 1, 1},
    {mix_ops, 4, 2},
    {collatz_ops, 4, 1},
    {longest_ops, 6, 2},
};

static int64_t or_zero(int64_t v) { return v == NIL ? 0 : v; }

static int64_t interp_fib(int64_t salt) {
  int64_t args[] = {cref_black_box(20)};
  return or_zero(run(progs, 0, args, 1)) + salt;
}

static int64_t interp_mix(int64_t salt) {
  int64_t args[] = {cref_black_box(50000), salt};
  return or_zero(run(progs, 1, args, 2));
}

static int64_t interp_collatz(int64_t salt) {
  int64_t args[] = {cref_black_box(1), cref_black_box(300)};
  return or_zero(run(progs, 3, args, 2)) + salt;
}

int main(int argc, char **argv) {
  int64_t n = cref_arg_n(argc, argv, 20);
  cref_header();
  int64_t sink = 0;
  int64_t t0 = cref_now_us();
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, interp_fib(cref_black_box(r & 1)));
  cref_row_line("interp_fib", n, cref_now_us() - t0, 21891, interp_fib(0));
  t0 = cref_now_us();
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, interp_mix(cref_black_box(r)));
  cref_row_line("interp_mix", n, cref_now_us() - t0, 50000, interp_mix(1));
  t0 = cref_now_us();
  for (int64_t r = 0; r < n; r++) sink = cref_wrapping_add(sink, interp_collatz(cref_black_box(r & 1)));
  cref_row_line("interp_collatz", n, cref_now_us() - t0, 299, interp_collatz(0));
  printf("time: sink=%lld\n", (long long)cref_black_box(sink));
  return 0;
}
