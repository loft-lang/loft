/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The harness of the C runtime's own tests (@PLN254 R17): what no loft program can see of `src/c`
 * — where a block lies, a capacity, a count — is asked here, in C, of the headers themselves.  A
 * test file includes this first; `python3 src/c/tests/run.py` builds each with the C compiler alone
 * and runs it.  A failed CHECK names its line and ends the run of that file with 1. */
#ifndef LOFT_TESTS_CHECK_H
#define LOFT_TESTS_CHECK_H
#ifdef TEST_WHOLE_UNIT
#include "unit.h"
#else
#include "loft_crt.h"
#endif
#include <stdarg.h>

static const char *t_name = "";
static int t_ran = 0;

static void t_fail(const char *file, int line, const char *what, const char *fmt, ...) {
    va_list a;
    fflush(stdout);
    fprintf(stderr, "%s:%d: %s: %s", file, line, t_name, what);
    if (*fmt) {
        fputs(" -- ", stderr);
        va_start(a, fmt);
        vfprintf(stderr, fmt, a);
        va_end(a);
    }
    fputc('\n', stderr);
    exit(1);
}
#define CHECK(c, ...) do { if (!(c)) t_fail(__FILE__, __LINE__, #c, "" __VA_ARGS__); } while (0)
#define SAME(a, b) do { long long t_a = (long long) (a), t_b = (long long) (b); \
    if (t_a != t_b) t_fail(__FILE__, __LINE__, #a " == " #b, "%lld, not %lld", t_a, t_b); } while (0)
/* `LOFT_TEST_ONLY=<name>` runs that test alone. */
#define RUN(f) do { const char *t_only = getenv("LOFT_TEST_ONLY"); \
    if (!t_only || !*t_only || !strcmp(t_only, #f)) { t_name = #f; f(); t_ran++; } } while (0)
#define DONE() do { printf("%d passed\n", t_ran); return 0; } while (0)

/* The seeded sequence every churn here is driven by (xorshift): the same on every machine. */
static uint64_t t_state;
static void t_seed(uint64_t seed) { t_state = seed * UINT64_C(0x9E3779B97F4A7C15) | 1; }
static uint32_t t_next(uint32_t n) {
    t_state ^= t_state << 13;
    t_state ^= t_state >> 7;
    t_state ^= t_state << 17;
    return (uint32_t) (t_state % n);
}

#if defined(LOFT_POSIX)
#include <sys/wait.h>
/* `f` stops the process, saying `said` on standard error: run in a child, so the rest goes on.
 * `t_said` is all it said. */
static char t_said[4096];
static void t_stops(const char *file, int line, void (*f)(void), const char *said) {
    int p[2], st = 0;
    size_t n = 0;
    ssize_t k;
    fflush(stdout);
    fflush(stderr);
    if (pipe(p)) t_fail(file, line, "pipe", "");
    pid_t pid = fork();
    if (pid == 0) {
        dup2(p[1], 2);
        close(p[0]);
        close(p[1]);
        f();
        _exit(0);
    }
    close(p[1]);
    while (n + 1 < sizeof t_said && (k = read(p[0], t_said + n, sizeof t_said - 1 - n)) > 0) n += (size_t) k;
    t_said[n] = 0;
    close(p[0]);
    waitpid(pid, &st, 0);
    if (WIFEXITED(st) && WEXITSTATUS(st) == 0) t_fail(file, line, "it goes on", "`%s` was expected", said);
    if (!strstr(t_said, said)) t_fail(file, line, "it stops", "saying `%s`, not `%s`", t_said, said);
}
#define STOPS(f, said) t_stops(__FILE__, __LINE__, f, said)
#else
static char t_said[1];
#define STOPS(f, said) ((void) (f))
#endif
#endif
