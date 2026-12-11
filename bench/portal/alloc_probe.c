// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// The allocation probe of bench/portal/alloc_steady.py (@PLN244 A0): linked into a bench's C
// unit with `-Wl,--wrap=malloc,calloc,realloc,free,clock_gettime`, it counts the OS heap calls
// the program makes between two readings of the monotonic clock, and keeps the call stack of
// each one.  The measured unit is the ship lane's own code: nothing in it is changed, the
// probe only stands between it and libc.
//
// An INTERVAL is the run of the program between two `clock_gettime(CLOCK_MONOTONIC)` calls;
// a bench routine's timed loop is one (`t0 = ticks(); ...; ticks() - t0`), and so is the code
// between two routines.  The reader pairs intervals with the rows the bench prints.
//
// Written at exit to the file `LOFT_ALLOC_PROBE_OUT` names:
//   I <interval> <calls> <bytes> <live blocks at its end, less at its start> <its length in
//     microseconds, as the program computes one from the same two readings> <live bytes at
//     its end, less at its start: the blocks' usable sizes, as the allocator reports them>
//   S <interval> <calls> <bytes> <return address>...     one line per distinct call stack
#define _GNU_SOURCE
#include <execinfo.h>
#include <malloc.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

// Two ways to stand before libc.  `--wrap` renames the calls the UNIT makes, so it counts the
// program's own and is the same on every machine.  With `PROBE_WHOLE_PROCESS` the probe is the
// process's `malloc` itself (glibc only), which also counts the calls libc and a shared
// library make on the program's behalf; those differ between libc versions.
#ifdef PROBE_WHOLE_PROCESS
void *__libc_malloc(size_t n);
void *__libc_calloc(size_t a, size_t b);
void *__libc_realloc(void *p, size_t n);
void __libc_free(void *p);
#define __real_malloc __libc_malloc
#define __real_calloc __libc_calloc
#define __real_realloc __libc_realloc
#define __real_free __libc_free
#define __wrap_malloc malloc
#define __wrap_calloc calloc
#define __wrap_realloc realloc
#define __wrap_free free
#else
void *__real_malloc(size_t n);
void *__real_calloc(size_t a, size_t b);
void *__real_realloc(void *p, size_t n);
void __real_free(void *p);
#endif
int __real_clock_gettime(clockid_t c, struct timespec *t);

#define MAX_INTERVALS 4096
#define DEPTH 20
#define SLOTS (1u << 16)

typedef struct {
    uint64_t calls, bytes;
    int64_t live_delta;
    int64_t us;
    int64_t live_bytes_delta;
} interval_t;

typedef struct {
    uint32_t interval, depth;
    uint64_t calls, bytes;
    void *pc[DEPTH];
} stack_t_;

static interval_t intervals[MAX_INTERVALS];
static stack_t_ stacks[SLOTS];
static uint32_t cur;
static int64_t live;
static int64_t live_at_start;
static int64_t live_bytes;
static int64_t live_bytes_at_start;
static int64_t us_at_start;
static uint64_t dropped;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static __thread int busy;
static int ready;

static void dump(void) {
    const char *path = getenv("LOFT_ALLOC_PROBE_OUT");
    if (!path) return;
    busy = 1;
    FILE *f = fopen(path, "w");
    if (!f) return;
    intervals[cur].live_delta = live - live_at_start;
    intervals[cur].live_bytes_delta = live_bytes - live_bytes_at_start;
    for (uint32_t i = 0; i <= cur; i++)
        fprintf(f, "I %u %llu %llu %lld %lld %lld\n", i, (unsigned long long) intervals[i].calls,
                (unsigned long long) intervals[i].bytes, (long long) intervals[i].live_delta,
                (long long) intervals[i].us, (long long) intervals[i].live_bytes_delta);
    for (uint32_t s = 0; s < SLOTS; s++) {
        if (!stacks[s].calls) continue;
        fprintf(f, "S %u %llu %llu", stacks[s].interval, (unsigned long long) stacks[s].calls,
                (unsigned long long) stacks[s].bytes);
        for (uint32_t d = 0; d < stacks[s].depth; d++) fprintf(f, " %p", stacks[s].pc[d]);
        fputc('\n', f);
    }
    if (dropped) fprintf(f, "D %llu\n", (unsigned long long) dropped);
    fclose(f);
}

__attribute__((constructor)) static void probe_start(void) {
    // The unwinder's first call loads its tables with a malloc of its own: pay it here.
    void *warm[4];
    busy = 1;
    backtrace(warm, 4);
    busy = 0;
    atexit(dump);
    ready = 1;
}

static void record(size_t bytes) {
    if (!ready || busy) return;
    busy = 1;
    void *pc[DEPTH + 2];
    int n = backtrace(pc, DEPTH + 2);
    // Frames 0 and 1 are this function and the wrapper that called it.
    int depth = n > 2 ? n - 2 : 0;
    pthread_mutex_lock(&lock);
    intervals[cur].calls++;
    intervals[cur].bytes += bytes;
    uint64_t h = 1469598103934665603ull ^ cur;
    for (int d = 0; d < depth; d++) h = (h ^ (uintptr_t) pc[d + 2]) * 1099511628211ull;
    uint32_t s = (uint32_t) (h >> 20) & (SLOTS - 1);
    for (uint32_t tries = 0; tries < 64; tries++, s = (s + 1) & (SLOTS - 1)) {
        stack_t_ *e = &stacks[s];
        if (!e->calls) {
            e->interval = cur;
            e->depth = (uint32_t) depth;
            memcpy(e->pc, pc + 2, (size_t) depth * sizeof(void *));
        } else if (e->interval != cur || e->depth != (uint32_t) depth
                   || memcmp(e->pc, pc + 2, (size_t) depth * sizeof(void *)) != 0) {
            continue;
        }
        e->calls++;
        e->bytes += bytes;
        goto done;
    }
    dropped++;
done:
    pthread_mutex_unlock(&lock);
    busy = 0;
}

static void live_add(void *p) {
    __atomic_add_fetch(&live, 1, __ATOMIC_RELAXED);
    __atomic_add_fetch(&live_bytes, (int64_t) malloc_usable_size(p), __ATOMIC_RELAXED);
}

void *__wrap_malloc(size_t n) {
    void *p = __real_malloc(n);
    if (p) live_add(p);
    record(n);
    return p;
}

void *__wrap_calloc(size_t a, size_t b) {
    void *p = __real_calloc(a, b);
    if (p) live_add(p);
    record(a * b);
    return p;
}

void *__wrap_realloc(void *old, size_t n) {
    int64_t was = old ? (int64_t) malloc_usable_size(old) : 0;
    void *p = __real_realloc(old, n);
    if (!old && p) __atomic_add_fetch(&live, 1, __ATOMIC_RELAXED);
    if (p) __atomic_add_fetch(&live_bytes, (int64_t) malloc_usable_size(p) - was, __ATOMIC_RELAXED);
    record(n);
    return p;
}

void __wrap_free(void *p) {
    if (p) {
        __atomic_sub_fetch(&live, 1, __ATOMIC_RELAXED);
        __atomic_sub_fetch(&live_bytes, (int64_t) malloc_usable_size(p), __ATOMIC_RELAXED);
    }
    __real_free(p);
}

// The program's monotonic clock advances by a fixed step per reading, not with the wall
// clock.  A bench prints each routine's elapsed time, and the length of that text decides
// what the text pool and the kept blocks hold when the next routine starts: on a loaded box
// a longer number moved one call of `slice_shrink` into its loop.  A fixed step makes every
// run print the same texts, so the counts depend on the program alone.
#define PROBE_STEP_US 1000

int __wrap_clock_gettime(clockid_t c, struct timespec *t) {
    int r = __real_clock_gettime(c, t);
    if (c == CLOCK_MONOTONIC) {
        static int64_t clock_us;
        int64_t now = __atomic_add_fetch(&clock_us, PROBE_STEP_US, __ATOMIC_RELAXED);
        t->tv_sec = now / 1000000;
        t->tv_nsec = (now % 1000000) * 1000;
    }
    if (c == CLOCK_MONOTONIC && ready && !busy) {
        // The reading as the runtime's `loft_now_us` turns it into microseconds.
        int64_t us = (int64_t) t->tv_sec * 1000000 + t->tv_nsec / 1000;
        pthread_mutex_lock(&lock);
        intervals[cur].live_delta = live - live_at_start;
        intervals[cur].us = us - us_at_start;
        intervals[cur].live_bytes_delta = live_bytes - live_bytes_at_start;
        if (cur + 1 < MAX_INTERVALS) cur++;
        live_at_start = live;
        live_bytes_at_start = live_bytes;
        us_at_start = us;
        pthread_mutex_unlock(&lock);
    }
    return r;
}
