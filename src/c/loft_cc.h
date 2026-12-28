/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The macro layer of loft's C runtime (@PLN200 B5): the ONLY place the emitted C names a
 * compiler.  The runtime and the generator write these macros, never a raw builtin or
 * attribute.  Three compile-time modes; a mode changes speed, never a value:
 *
 *   -DLOFT_STRICT   pure ISO C, clean under `cc -std=c11 -pedantic -Werror`: every macro
 *                   is its exact standard fallback.  Threads are the host's (POSIX, Windows),
 *                   never C11's optional `<threads.h>` or `<stdatomic.h>`; no state is a
 *                   thread-local — a thread's own is its store context (`loft_cx.h`).
 *   (default)       gcc / clang / MSVC extensions where detected, the fallback otherwise.
 *   -DLOFT_VERIFY   the default, and every PROOF the generator relied on is checked again:
 *                   a false one aborts naming its site (the C twin of LOFT_HOIST_VERIFY=1).
 *
 * Three kinds of site: SAFE HINTS (ignoring one changes speed only), PROOF SITES (emitted only
 * where a rewrite proved the fact), and SHIP SITES (@PLN201: the ship tier's dropped check,
 * wrapping through uint64_t, because a C signed overflow is undefined where Rust's
 * wrapping_add is not). */
#ifndef LOFT_CC_H
#define LOFT_CC_H


/* The OS the unit asks for (`LOFT_POSIX`, `LOFT_POSIX_HOST`) is `loft_os.h`'s, the unit's first
 * text: a request after a system header is not heard. */
#ifndef LOFT_OS_H
#error "loft_os.h precedes every other header of loft's C runtime"
#endif
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
/* `bool`, which a `#c` binding's signature may name (C99 spells it in this header). */
#include <stdbool.h>

/* A function that never returns (`exit`'s kind): C11's `_Noreturn` as gcc / clang / MSVC spell
 * it, nothing under C99. */
#if defined(LOFT_STRICT)
#define LOFT_NORETURN
#elif defined(__GNUC__) || defined(__clang__)
#define LOFT_NORETURN __attribute__((noreturn))
#elif defined(_MSC_VER)
#define LOFT_NORETURN __declspec(noreturn)
#else
#define LOFT_NORETURN
#endif

/* How the runtime ends the program with a status: every site that stops the run calls this,
 * never `exit` itself.  On Android the process belongs to the activity, and ending it under the
 * activity reads to the OS as a crash it answers by starting the app again: there the entry's
 * `loft_android_exit` records the status and returns the run to `android_main`
 * (src/c/android/loft_android_main.c). */
#if defined(LOFT_ANDROID)
LOFT_NORETURN void loft_android_exit(int code);
#define LOFT_EXIT(code) loft_android_exit(code)
#else
#define LOFT_EXIT(code) exit(code)
#endif

/* `par` and `parallel { }` on threads (@PLN203 C4, `@FR-C-Arms`): POSIX threads on a POSIX
 * host, the CRT's on Windows, the WASI libc's on a threaded page (`LOFT_PAGE_POOL`, @C3: built
 * for `wasm32-wasip1-threads`), none under `-DLOFT_NO_POSIX` or elsewhere on WASI, where a
 * `par` loop runs its rows in order — the same answer (@FR-C-Det) — and a `parallel` block its
 * arms in order.  What a thread keeps of its own is its store context (`loft_cx.h`, @PLN226),
 * made by the thread that starts it: no thread-local, so a strict build runs `par` on threads
 * as C99 too. */
#if !defined(LOFT_NO_THREADS) && (defined(LOFT_POSIX_HOST) || defined(_WIN32) || defined(LOFT_PAGE_POOL))
#define LOFT_THREADS 1
#endif

/* Whether two threads may run this unit at once: it starts threads, or it is a library whose
 * caller does (`LOFT_HOSTED`: each `par` worker of the interpreter calls into the same unit). */
#if defined(LOFT_THREADS) || defined(LOFT_HOSTED)
#define LOFT_SHARED 1
#endif

/* A file's modification time in nanoseconds from a `struct stat` (a lazy source's pin): Darwin
 * names it `st_mtimespec` under `_DARWIN_C_SOURCE`, which the layer above always asks for on an
 * Apple host (its `st_mtimensec` is the strict-POSIX spelling, hidden then), the others
 * `st_mtim`. */
#if defined(LOFT_POSIX) && defined(__APPLE__)
#define LOFT_ST_MTIME_NS(st) ((uint64_t) (st).st_mtimespec.tv_sec * 1000000000u + (uint64_t) (st).st_mtimespec.tv_nsec)
#elif defined(LOFT_POSIX)
#define LOFT_ST_MTIME_NS(st) ((uint64_t) (st).st_mtim.tv_sec * 1000000000u + (uint64_t) (st).st_mtim.tv_nsec)
#endif

#if !defined(LOFT_STRICT) && (defined(__GNUC__) || defined(__clang__))
#define LOFT_GNU 1
#endif
#if !defined(LOFT_STRICT) && defined(_MSC_VER)
#define LOFT_MSVC 1
#endif

#if defined(LOFT_GNU) && defined(__has_builtin)
#define LOFT_HAS_BUILTIN(x) __has_builtin(x)
#elif defined(LOFT_GNU)
#define LOFT_HAS_BUILTIN(x) 1
#else
#define LOFT_HAS_BUILTIN(x) 0
#endif

/* ── Safe hints ───────────────────────────────────────────────────────────────────────── */

/* `@FR-R-Cold` in the C: a helper every element and field access goes through is inlined
 * (`LOFT_HOT_INLINE`), so a reference passed and returned by value never travels through memory,
 * and what shares a body but not its frequency — a growth arm, a refill, a fault — is outlined
 * `LOFT_COLD`. */
/* `LOFT_COLD_PATH()` opens the branch a null takes (`@FR-R-Cold`'s branch weight): an empty volatile asm, which no compiler
 * if-converts away, so a discharge stays a branch the processor predicts instead of a select
 * in the dependency chain around it (a float discharge in a division loop was a `cmov` through
 * the integer registers: 32 % of `par`'s worker).  Nothing under strict C99. */
/* `LOFT_NOINLINE`: a function kept out of its caller — the test runner's release, whose caller
 * holds a `setjmp`, so its locals stay out of that frame. */
/* `LOFT_C_SPLIT_ABOVE` (`@FR-R-CSplit`): the runtime-call sites above which a function written
 * in parts is compiled as its parts, per C compiler.  MSVC's `cl /O1` grows quadratic in time
 * above about 400; gcc and clang stay linear in time but not in memory (one 165 000-site
 * function took `cc1 -O2` past 8.8 GB), and below that a split only costs a hot function its
 * registers.  `-DLOFT_C_SPLIT_ABOVE=<n>` (or `LOFT_C_SPLIT_ABOVE=<n>` when loft writes the
 * unit) sets it, `0` never.  Speed and memory only: both forms hold the same statements. */
#ifndef LOFT_C_SPLIT_ABOVE
#if defined(_MSC_VER) && !defined(__clang__)
#define LOFT_C_SPLIT_ABOVE 300
#else
#define LOFT_C_SPLIT_ABOVE 2000
#endif
#endif
/* `-DLOFT_SIZE`: a build for a small binary (an ESP-IDF app, `--native-esp`).  The hot helpers
 * are offered for inlining rather than forced: forced, every one of a program's field and
 * element accesses carries the whole helper, one-time code included (a 30-entry key table was
 * 20 KB of code), and an `-Os` build cannot take it back.  Speed only: the answers are the
 * same. */
#if defined(LOFT_GNU)
#if defined(LOFT_SIZE)
#define LOFT_HOT_INLINE static inline
#else
#define LOFT_HOT_INLINE static inline __attribute__((always_inline))
#endif
#define LOFT_NOINLINE __attribute__((noinline))
#define LOFT_COLD __attribute__((cold))
#define LOFT_LIKELY(x) __builtin_expect(!!(x), 1)
#define LOFT_UNLIKELY(x) __builtin_expect(!!(x), 0)
#if defined(LOFT_STRICT)
#define LOFT_COLD_PATH() ((void) 0)
#else
#define LOFT_COLD_PATH() __asm__ volatile("")
#endif
#elif defined(LOFT_MSVC)
#define LOFT_HOT_INLINE static __forceinline
#define LOFT_NOINLINE __declspec(noinline)
#define LOFT_COLD
#define LOFT_LIKELY(x) (x)
#define LOFT_UNLIKELY(x) (x)
#define LOFT_COLD_PATH() ((void) 0)
#else
#define LOFT_HOT_INLINE static inline
#define LOFT_NOINLINE
#define LOFT_COLD
#define LOFT_LIKELY(x) (x)
#define LOFT_UNLIKELY(x) (x)
#define LOFT_COLD_PATH() ((void) 0)
#endif
/* `LOFT_NOIPA`: a function gcc's interprocedural passes leave alone.  gcc 15's known-bits
 * propagation (`-fipa-bit-cp`, on at -O2 and up) emptied the positional file read
 * (`loft_fh_read`, loft_io.h) once every live caller of it was a constant-specialised clone of
 * `loft_read_file_in`: the read never ran and a file answered empty under `--ship`.  The mark
 * goes on the leaf I/O functions, which make a system call each time, so it costs nothing;
 * gcc only, clang neither has nor needs it. */
#if defined(LOFT_GNU) && !defined(__clang__)
#define LOFT_NOIPA __attribute__((noipa))
#else
#define LOFT_NOIPA
#endif
/* `(R-CSplit)`: a function body over the size budget calls its parts with `LOFT_PART_CALL`, which
 * no compiler may inline, so each part is optimised as the size it was cut to.  With no
 * out-of-line mark (pure C99 under `LOFT_STRICT`, or an unknown compiler), the call goes
 * through a `volatile` function pointer: a compiler cannot know its target, so it cannot put
 * the part back into its caller.  `LOFT_PART_RET` calls a part that may return: it answers 1 when
 * the function returns, its value left in the frame. */
#if defined(LOFT_GNU) || defined(LOFT_MSVC)
#define LOFT_PART_CALL(f, fr) f(fr)
#define LOFT_PART_RET(f, fr) f(fr)
#else
#define LOFT_PART_CALL(f, fr) ((void (*volatile)(void *)){ (f) })(fr)
#define LOFT_PART_RET(f, fr) ((int (*volatile)(void *)){ (f) })(fr)
#endif

/* Is `x` a compile-time constant?  0 where the compiler cannot say, which only costs speed. */
#if defined(LOFT_GNU)
#define LOFT_CONSTANT(x) __builtin_constant_p(x)
#define LOFT_CTZ32(x) ((uint32_t) __builtin_ctz((unsigned) (x)))
#else
#define LOFT_CONSTANT(x) 0
static inline uint32_t loft_ctz32_c99(uint32_t x) {
    uint32_t c = 0;
    while ((x & 1u) == 0u) {
        x >>= 1;
        c++;
    }
    return c;
}
#define LOFT_CTZ32(x) loft_ctz32_c99((uint32_t) (x))
#endif

/* LOFT_ADD_OVF / LOFT_SUB_OVF / LOFT_MUL_OVF(a, b, r): *r = a op b, answering nonzero when the
 * exact result does not fit an int64_t.  The fallbacks compute through uint64_t, so no signed
 * overflow ever happens; the multiply divides only when an operand is past 2^31.5, below which
 * the product cannot overflow. */
static inline int loft_add_ovf_c99(int64_t a, int64_t b, int64_t *r) {
    uint64_t s = (uint64_t) a + (uint64_t) b;
    *r = (int64_t) s;
    return (a >= 0) == (b >= 0) && (*r >= 0) != (a >= 0);
}

static inline int loft_sub_ovf_c99(int64_t a, int64_t b, int64_t *r) {
    uint64_t s = (uint64_t) a - (uint64_t) b;
    *r = (int64_t) s;
    return (a >= 0) != (b >= 0) && (*r >= 0) != (a >= 0);
}

#define LOFT_SQRT_MAX INT64_C(3037000499) /* floor(sqrt(INT64_MAX)) */

static inline int loft_mul_ovf_c99(int64_t a, int64_t b, int64_t *r) {
    *r = (int64_t) ((uint64_t) a * (uint64_t) b);
    if (a > -LOFT_SQRT_MAX && a < LOFT_SQRT_MAX && b > -LOFT_SQRT_MAX && b < LOFT_SQRT_MAX) return 0;
    if (a == 0 || b == 0) return 0;
    if (a > 0) {
        if (b > 0) return a > INT64_MAX / b;
        return b < INT64_MIN / a;
    }
    if (b > 0) return a < INT64_MIN / b;
    return a < INT64_MAX / b;
}

#if LOFT_HAS_BUILTIN(__builtin_add_overflow)
#define LOFT_ADD_OVF(a, b, r) __builtin_add_overflow(a, b, r)
#define LOFT_SUB_OVF(a, b, r) __builtin_sub_overflow(a, b, r)
#define LOFT_MUL_OVF(a, b, r) __builtin_mul_overflow(a, b, r)
#else
#define LOFT_ADD_OVF(a, b, r) loft_add_ovf_c99(a, b, r)
#define LOFT_SUB_OVF(a, b, r) loft_sub_ovf_c99(a, b, r)
#define LOFT_MUL_OVF(a, b, r) loft_mul_ovf_c99(a, b, r)
#endif

/* ── Fills ────────────────────────────────────────────────────────────────────────────── */

/* `n` copies of an 8-, 4- or 2-byte value written from `dst`, at any alignment
 * (`@FR-R-Fill`, a vector grown by a run of one value).  Through a typed, unaligned, aliasing
 * pointer where the compiler offers one: gcc and clang vectorise that loop, and leave a loop
 * of one `memcpy` per element scalar (a 1280x720 clear ran four times as long).  The loop is
 * chosen by length.  A fill of `LOFT_FILL_LONG` bytes or more writes its elements singly up to
 * the next 64-byte boundary, so the vector stores never straddle a cache line, and gcc unrolls
 * the rest: a whole-canvas fill.  A shorter one is one plain loop: most fills are a row's span,
 * a few to a few hundred elements, where the head and the unroll cost more than they save.
 * Elsewhere a doubling `memcpy`: the first copy, then the written prefix copied onto what
 * follows it. */
#if !defined(LOFT_STRICT) && (defined(__GNUC__) || defined(__clang__))
typedef uint64_t loft_u64u __attribute__((aligned(1), may_alias));
typedef uint32_t loft_u32u __attribute__((aligned(1), may_alias));
typedef uint16_t loft_u16u __attribute__((aligned(1), may_alias));
/* The bytes from which a fill takes the aligned, unrolled loop, kept out of line: inlined
 * beside the plain loop it made clang compile a triangle's spans 60 % slower even where no
 * span reached it.  At 1 KiB a polygon's and a triangle's spans took it and ran 13-16 % longer
 * under gcc; at 4 KiB they do not. */
#define LOFT_FILL_LONG 4096
/* The elements of width 1 << `shift` from `dst` up to its next 64-byte boundary. */
#define LOFT_FILL_HEAD(dst, shift) ((((size_t) 64 - ((uintptr_t) (dst) & 63)) & 63) >> (shift))
#if defined(__clang__)
#define LOFT_FILL_UNROLL
#else
#define LOFT_FILL_UNROLL _Pragma("GCC unroll 4")
#endif
#define LOFT_FILL_TYPED(name, T, U, shift)                                                     \
    static LOFT_NOINLINE void name##_long(U *p, T v, size_t n) {                               \
        size_t i = 0, head = LOFT_FILL_HEAD(p, shift);                                         \
        for (; i < head; i++) p[i] = v;                                                        \
        LOFT_FILL_UNROLL                                                                       \
        for (; i < n; i++) p[i] = v;                                                           \
    }                                                                                          \
    static inline void name(uint8_t *dst, T v, size_t n) {                                     \
        U *p = (U *) (void *) dst;                                                             \
        if (LOFT_UNLIKELY(n >= (LOFT_FILL_LONG >> (shift)))) {                                 \
            name##_long(p, v, n);                                                              \
            return;                                                                            \
        }                                                                                      \
        for (size_t i = 0; i < n; i++) p[i] = v;                                               \
    }
LOFT_FILL_TYPED(loft_fill8, uint64_t, loft_u64u, 3)
LOFT_FILL_TYPED(loft_fill4, uint32_t, loft_u32u, 2)
LOFT_FILL_TYPED(loft_fill2, uint16_t, loft_u16u, 1)
#undef LOFT_FILL_TYPED
#else
static void loft_fill_doubling(uint8_t *dst, const void *v, size_t w, size_t n) {
    size_t total = w * n, done = w;
    if (n == 0) return;
    memcpy(dst, v, w);
    while (done < total) {
        size_t c = done < total - done ? done : total - done;
        memcpy(dst + done, dst, c);
        done += c;
    }
}
static inline void loft_fill8(uint8_t *dst, uint64_t v, size_t n) { loft_fill_doubling(dst, &v, 8, n); }
static inline void loft_fill4(uint8_t *dst, uint32_t v, size_t n) { loft_fill_doubling(dst, &v, 4, n); }
static inline void loft_fill2(uint8_t *dst, uint16_t v, size_t n) { loft_fill_doubling(dst, &v, 2, n); }
#endif

/* ── Proof sites ──────────────────────────────────────────────────────────────────────── */

/* A fact a rewrite proved, at `site`: nothing in the default modes, checked under LOFT_VERIFY. */
#if defined(LOFT_VERIFY)
LOFT_COLD static void loft_proof_failed(const char *site) {
    fprintf(stderr, "loft: a proof the C generator relied on is false at %s\n", site);
    abort();
}
#define LOFT_PROVED(cond, site) ((cond) ? (void) 0 : loft_proof_failed(site))
#else
/* The condition is never evaluated (`0 &&` short-circuits it), but what it names counts as read:
 * a parameter only a proof reads is no unused one. */
#define LOFT_PROVED(cond, site) ((void) (0 && (cond)))
#endif

/* `@FR-R-Range`'s index clause: an element index the range proof shows non-negative.  The C
 * compiler is told so, and folds the accessor's from-the-end wrap away; under LOFT_VERIFY the
 * claim is checked at `site` instead. */
#if defined(LOFT_VERIFY)
static inline loft_int loft_nonneg(loft_int x, const char *site) {
    if (x < 0) loft_proof_failed(site);
    return x;
}
#else
static inline loft_int loft_nonneg(loft_int x, const char *site) {
    (void) site;
#if defined(__GNUC__) || defined(__clang__)
    if (x < 0) __builtin_unreachable();
#elif defined(_MSC_VER)
    __assume(x >= 0);
#endif
    return x;
}
#endif

/* `@FR-R-Range`'s plain operators, where the range proof showed the checked operator cannot
 * fault: the plain SIGNED C operator, which the compiler may reason about (a counted loop's step
 * through a wrapping or checked form is a loop GCC does not count).  Under LOFT_VERIFY each
 * checks the proof's claim — no overflow, no division by zero or of INT64_MIN by -1, and a
 * result that is not the null sentinel, the answers the checked operator gives null for —
 * and aborts naming its site, the C twin of native's `ops::range_verify`. */
#if defined(LOFT_VERIFY)
static inline int64_t loft_plain_ovf(int ovf, int64_t r, const char *site) {
    if (ovf || r == INT64_MIN) loft_proof_failed(site);
    return r;
}
static inline int64_t loft_plain_add_v(int64_t a, int64_t b, const char *site) {
    int64_t r; int o = LOFT_ADD_OVF(a, b, &r); return loft_plain_ovf(o, r, site);
}
static inline int64_t loft_plain_sub_v(int64_t a, int64_t b, const char *site) {
    int64_t r; int o = LOFT_SUB_OVF(a, b, &r); return loft_plain_ovf(o, r, site);
}
static inline int64_t loft_plain_mul_v(int64_t a, int64_t b, const char *site) {
    int64_t r; int o = LOFT_MUL_OVF(a, b, &r); return loft_plain_ovf(o, r, site);
}
static inline int64_t loft_plain_div_v(int64_t a, int64_t b, int rem, const char *site) {
    if (b == 0 || (a == INT64_MIN && b == -1)) loft_proof_failed(site);
    return loft_plain_ovf(0, rem ? a % b : a / b, site);
}
#define LOFT_PLAIN_ADD(a, b, site) loft_plain_add_v((a), (b), (site))
#define LOFT_PLAIN_SUB(a, b, site) loft_plain_sub_v((a), (b), (site))
#define LOFT_PLAIN_MUL(a, b, site) loft_plain_mul_v((a), (b), (site))
#define LOFT_PLAIN_DIV(a, b, site) loft_plain_div_v((a), (b), 0, (site))
#define LOFT_PLAIN_REM(a, b, site) loft_plain_div_v((a), (b), 1, (site))
#define LOFT_PLAIN_NEG(a, site) loft_plain_sub_v(0, (a), (site))
#else
#define LOFT_PLAIN_ADD(a, b, site) ((a) + (b))
#define LOFT_PLAIN_SUB(a, b, site) ((a) - (b))
#define LOFT_PLAIN_MUL(a, b, site) ((a) * (b))
#define LOFT_PLAIN_DIV(a, b, site) ((a) / (b))
#define LOFT_PLAIN_REM(a, b, site) ((a) % (b))
#define LOFT_PLAIN_NEG(a, site) (-(a))
#endif

/* ── Ship sites (@PLN201) ─────────────────────────────────────────────────────────────── */

/* The ship tier's operator where the ledger licensed dropping its check: wrapping through
 * uint64_t, never a plain signed operator. */
#define LOFT_SHIP_ADD(a, b) ((int64_t) ((uint64_t) (a) + (uint64_t) (b)))
#define LOFT_SHIP_SUB(a, b) ((int64_t) ((uint64_t) (a) - (uint64_t) (b)))
#define LOFT_SHIP_MUL(a, b) ((int64_t) ((uint64_t) (a) * (uint64_t) (b)))
#define LOFT_SHIP_NEG(a) ((int64_t) (0 - (uint64_t) (a)))
#define LOFT_SHIP_SHL(a, b) ((int64_t) ((uint64_t) (a) << ((b) & 63)))


/* ── Published data (`@FR-C-Publish`) ──────────────────────────────────────────────────────
 * Data more than one thread may write: a value set lazily by whichever thread asks first (a
 * flag read from the environment, a resolved symbol), a program-wide flag or counter, a log file
 * opened on first use.  Each read and write goes through these: the compiler's atomics where this
 * layer found them, one program-wide lock otherwise, and plain access in a unit only one thread runs.
 * A lazily set value is computed by whichever threads arrive first, each the same answer, and
 * published once seen; anything longer than one word is set under `loft_pub_lock`. */
#if !defined(LOFT_SHARED)
static inline void loft_pub_lock(void) {}
static inline void loft_pub_unlock(void) {}
#elif defined(LOFT_GNU) || defined(LOFT_MSVC)
#if defined(LOFT_GNU)
LOFT_STATE volatile int loft_pub_spin LOFT_INIT(0);
static inline void loft_pub_lock(void) {
    while (__atomic_exchange_n(&loft_pub_spin, 1, __ATOMIC_ACQUIRE)) {
    }
}
static inline void loft_pub_unlock(void) { __atomic_store_n(&loft_pub_spin, 0, __ATOMIC_RELEASE); }
#else
#include <intrin.h>
LOFT_STATE volatile long loft_pub_spin LOFT_INIT(0);
static inline void loft_pub_lock(void) {
    while (_InterlockedExchange(&loft_pub_spin, 1)) {
    }
}
static inline void loft_pub_unlock(void) { _InterlockedExchange(&loft_pub_spin, 0); }
#endif
#elif defined(_WIN32)
/* A strict build (no LOFT_GNU / LOFT_MSVC) on Windows: the lock is an SRWLOCK.  Lean, as every
 * other runtime header brings `windows.h` in: the full one includes the old `winsock.h`, and a
 * unit with sockets then meets `winsock2.h` after it (mingw: an error under -Werror). */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN 1
#endif
#ifndef NOMINMAX
#define NOMINMAX 1
#endif
#include <windows.h>
LOFT_STATE SRWLOCK loft_pub_srw LOFT_INIT(SRWLOCK_INIT);
static inline void loft_pub_lock(void) { AcquireSRWLockExclusive(&loft_pub_srw); }
static inline void loft_pub_unlock(void) { ReleaseSRWLockExclusive(&loft_pub_srw); }
#else
#include <pthread.h>
LOFT_STATE pthread_mutex_t loft_pub_mutex LOFT_INIT(PTHREAD_MUTEX_INITIALIZER);
static inline void loft_pub_lock(void) { pthread_mutex_lock(&loft_pub_mutex); }
static inline void loft_pub_unlock(void) { pthread_mutex_unlock(&loft_pub_mutex); }
#endif

/* LOFT_PUB_GET(slot, out): read `slot` into `out`; LOFT_PUB_SET(slot, v): publish `v`;
 * LOFT_PUB_SWAP(slot, v, out): publish `v`, `out` the value it replaced; LOFT_PUB_ADD(slot, d,
 * out): add `d`, `out` the sum; LOFT_PUB_CAS(slot, expect, v): `v` when `slot` holds `expect`,
 * true when it did (else `expect` reads what it held).  Without the compiler's atomics each is
 * the lock around one word (doc/claude/LOCKS.md), and what it is given is worked out inside: a
 * value a function answers is taken before, as that function may want the lock itself
 * (`loft_now_us` on Windows). */
#if defined(LOFT_SHARED) && defined(LOFT_GNU)
#define LOFT_PUB_CAS(slot, expect, v) \
    __atomic_compare_exchange_n(&(slot), &(expect), (v), 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)
#define LOFT_PUB_GET(slot, out) ((out) = __atomic_load_n(&(slot), __ATOMIC_ACQUIRE))
#define LOFT_PUB_SET(slot, v) __atomic_store_n(&(slot), (v), __ATOMIC_RELEASE)
#define LOFT_PUB_SWAP(slot, v, out) ((out) = __atomic_exchange_n(&(slot), (v), __ATOMIC_SEQ_CST))
#define LOFT_PUB_ADD(slot, d, out) ((out) = __atomic_add_fetch(&(slot), (d), __ATOMIC_SEQ_CST))
#else
#define LOFT_PUB_CAS(slot, expect, v) \
    (loft_pub_lock(), ((slot) == (expect) ? ((slot) = (v), loft_pub_unlock(), 1) \
                                         : ((expect) = (slot), loft_pub_unlock(), 0)))
#define LOFT_PUB_GET(slot, out) (loft_pub_lock(), (out) = (slot), loft_pub_unlock())
#define LOFT_PUB_SET(slot, v) (loft_pub_lock(), (slot) = (v), loft_pub_unlock())
#define LOFT_PUB_SWAP(slot, v, out) (loft_pub_lock(), (out) = (slot), (slot) = (v), loft_pub_unlock())
#define LOFT_PUB_ADD(slot, d, out) (loft_pub_lock(), (out) = ((slot) += (d)), loft_pub_unlock())
#endif

/* A value set once, by the first thread that asks (Rust's `OnceLock`): `loft_once_begin` answers
 * 1 to the one thread that is to set it, which then calls `loft_once_end`; every other thread
 * waits until that set is published, and any thread after it passes at once.  The wait happens at
 * most once per value and program; nothing is held afterwards. */
static inline int loft_once_begin(int *state) {
    int seen;
    LOFT_PUB_GET(*state, seen);
    if (seen == 2) return 0;
    int expect = 0;
    if (LOFT_PUB_CAS(*state, expect, 1)) return 1;
    do {
        LOFT_PUB_GET(*state, seen);
    } while (seen != 2);
    return 0;
}
static inline void loft_once_end(int *state) { LOFT_PUB_SET(*state, 2); }

#endif
