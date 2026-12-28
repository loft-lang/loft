/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Standalone unit tests for the 256-byte differential reverse-stepping block comparator
 * (`selfhost/crt/shim/loft_diff256.h`, @PLN254 Part 13.11a):
 *   1. No difference emits zero blocks.
 *   2. First byte (offset 0) and last byte (len - 1) differing.
 *   3. Sizes that are not multiples of 256 bytes (1, 255, 257, 600 bytes; tail-block mutation).
 *   4. A store that grew and a store that shrank, reverted byte-for-byte across multiple steps. */
#ifdef LOFT_DIFF256_STANDALONE
#include <stdio.h>
#include <stdlib.h>
#define CHECK(c) do { if (!(c)) { fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #c); exit(1); } } while (0)
#define SAME(a, b) do { long long ta = (long long)(a), tb = (long long)(b); \
    if (ta != tb) { fprintf(stderr, "%s:%d: %lld != %lld\n", __FILE__, __LINE__, ta, tb); exit(1); } } while (0)
static int t_ran = 0;
#define RUN(f) do { f(); t_ran++; } while (0)
#define DONE() do { printf("%d passed\n", t_ran); return 0; } while (0)
#else
#include "check.h"
#endif

#include "../../../selfhost/crt/shim/loft_diff256.h"

static void fill_pattern(uint8_t *buf, size_t n, uint32_t seed) {
    size_t i;
    uint32_t x = seed ? seed : 1u;
    for (i = 0; i < n; i++) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        buf[i] = (uint8_t) (x & 0xFFu);
    }
}

static void no_difference_records_nothing(void) {
    uint8_t cur[1024];
    loft_diff_shadow sh;
    loft_diff_step st;
    size_t old_len = 0;
    memset(&sh, 0, sizeof sh);
    fill_pattern(cur, sizeof cur, 101u);
    loft_diff_shadow_set(&sh, cur, sizeof cur);
    loft_diff_step_init(&st);

    SAME(loft_diff256_compare(&st, 7u, cur, sizeof cur, &sh, &old_len), 0);
    SAME(old_len, sizeof cur);
    SAME(st.nchunks, 0);
    SAME(st.data_len, 0);
    loft_diff_step_seal(&st);
    CHECK(loft_diff_step_bytes(&st) <= sizeof(st));

    loft_diff_step_free(&st);
    loft_diff_shadow_free(&sh);
}

static void first_and_last_byte_differ(void) {
    uint8_t orig[1024], cur[1024];
    loft_diff_shadow sh;
    loft_diff_step st;
    size_t old_len = 0;
    memset(&sh, 0, sizeof sh);
    fill_pattern(orig, sizeof orig, 202u);
    memcpy(cur, orig, sizeof orig);
    loft_diff_shadow_set(&sh, cur, sizeof cur);

    /* Flip byte 0 (block 0: 0..256) and byte 1023 (block 3: 768..1024). */
    cur[0] ^= 0xFFu;
    cur[sizeof cur - 1] ^= 0x55u;

    loft_diff_step_init(&st);
    SAME(loft_diff256_compare(&st, 3u, cur, sizeof cur, &sh, &old_len), 2);
    SAME(old_len, sizeof cur);
    SAME(st.chunks[0].offset, 0);
    SAME(st.chunks[0].len, 256);
    SAME(st.chunks[1].offset, 768);
    SAME(st.chunks[1].len, 256);
    CHECK(memcmp(sh.buf, cur, sizeof cur) == 0);

    loft_diff_step_seal(&st);
    /* Two 256-byte blocks + headers stay well under 1 KB. */
    CHECK(loft_diff_step_bytes(&st) < 1024);

    /* Revert restores both cur and shadow byte-for-byte. */
    loft_diff256_revert(&st, 3u, cur, old_len, &sh);
    CHECK(memcmp(cur, orig, sizeof orig) == 0);
    CHECK(memcmp(sh.buf, orig, sizeof orig) == 0);

    loft_diff_step_free(&st);
    loft_diff_shadow_free(&sh);
}

static void non_multiple_of_block_sizes(void) {
    static const size_t sizes[5] = { 1u, 255u, 257u, 511u, 600u };
    size_t k;
    for (k = 0; k < 5; k++) {
        size_t n = sizes[k];
        uint8_t *orig = (uint8_t *) malloc(n);
        uint8_t *cur = (uint8_t *) malloc(n);
        loft_diff_shadow sh;
        loft_diff_step st0, st1;
        size_t old0 = 0, old1 = 0;
        CHECK(orig != 0 && cur != 0);
        memset(&sh, 0, sizeof sh);
        fill_pattern(orig, n, (uint32_t) (300u + k));
        memcpy(cur, orig, n);
        loft_diff_shadow_set(&sh, cur, n);

        /* Unchanged non-multiple size emits 0 chunks. */
        loft_diff_step_init(&st0);
        SAME(loft_diff256_compare(&st0, 1u, cur, n, &sh, &old0), 0);
        SAME(old0, n);

        /* Mutate the very last byte (inside the partial tail block) and byte 0. */
        cur[n - 1] ^= 0xAAu;
        if (n > 256u) cur[0] ^= 0x33u;
        loft_diff_step_init(&st1);
        SAME(loft_diff256_compare(&st1, 1u, cur, n, &sh, &old1), n > 256u ? 2 : 1);
        if (n > 256u) {
            SAME(st1.chunks[0].offset, 0);
            SAME(st1.chunks[0].len, 256);
            SAME(st1.chunks[1].offset, (n - 1) & ~(size_t) 255u);
            SAME(st1.chunks[1].len, n - ((n - 1) & ~(size_t) 255u));
        } else {
            SAME(st1.chunks[0].offset, 0);
            SAME(st1.chunks[0].len, n);
        }
        CHECK(memcmp(sh.buf, cur, n) == 0);

        loft_diff256_revert(&st1, 1u, cur, old1, &sh);
        CHECK(memcmp(cur, orig, n) == 0);
        CHECK(memcmp(sh.buf, orig, n) == 0);

        loft_diff_step_free(&st0);
        loft_diff_step_free(&st1);
        loft_diff_shadow_free(&sh);
        free(orig);
        free(cur);
    }
}

static void store_grows_and_shrinks_across_steps(void) {
    /* Step 0: 300 bytes -> Step 1: grows to 900 bytes + mutates byte 10 and byte 299 ->
     * Step 2: shrinks to 200 bytes + mutates byte 50 -> revert Step 2 -> revert Step 1. */
    uint8_t s0[300], s1[900], s2[200];
    uint8_t *cur = (uint8_t *) malloc(900);
    loft_diff_shadow sh;
    loft_diff_step step1, step2;
    size_t old1 = 0, old2 = 0;
    CHECK(cur != 0);
    memset(&sh, 0, sizeof sh);

    fill_pattern(s0, sizeof s0, 401u);
    memcpy(cur, s0, sizeof s0);
    loft_diff_shadow_set(&sh, cur, sizeof s0);

    /* Build s1 (grew from 300 to 900, mutated prefix + tail of old 300). */
    memcpy(s1, s0, sizeof s0);
    fill_pattern(s1 + sizeof s0, sizeof s1 - sizeof s0, 402u);
    s1[10] ^= 0x77u;
    s1[299] ^= 0x11u;
    memcpy(cur, s1, sizeof s1);

    loft_diff_step_init(&step1);
    /* Block 0 (0..256) and partial block 1 (256..300) changed; 300..900 is pure growth. */
    SAME(loft_diff256_compare(&step1, 9u, cur, sizeof s1, &sh, &old1), 2);
    SAME(old1, sizeof s0);
    SAME(step1.chunks[0].len, 256);
    SAME(step1.chunks[1].offset, 256);
    SAME(step1.chunks[1].len, 44);
    SAME(sh.len, sizeof s1);
    CHECK(memcmp(sh.buf, s1, sizeof s1) == 0);

    /* Build s2 (shrank from 900 to 200, mutated byte 50). */
    memcpy(s2, s1, sizeof s2);
    s2[50] ^= 0xEEu;
    memcpy(cur, s2, sizeof s2);

    loft_diff_step_init(&step2);
    /* Block 0 (0..200) changed + removed tail (200..900) recorded = 2 chunks. */
    SAME(loft_diff256_compare(&step2, 9u, cur, sizeof s2, &sh, &old2), 2);
    SAME(old2, sizeof s1);
    SAME(sh.len, sizeof s2);
    CHECK(memcmp(sh.buf, s2, sizeof s2) == 0);

    /* Revert Step 2 -> back to s1 (900 bytes). */
    loft_diff256_revert(&step2, 9u, cur, old2, &sh);
    SAME(sh.len, sizeof s1);
    CHECK(memcmp(cur, s1, sizeof s1) == 0);
    CHECK(memcmp(sh.buf, s1, sizeof s1) == 0);

    /* Revert Step 1 -> back to s0 (300 bytes). */
    loft_diff256_revert(&step1, 9u, cur, old1, &sh);
    SAME(sh.len, sizeof s0);
    CHECK(memcmp(cur, s0, sizeof s0) == 0);
    CHECK(memcmp(sh.buf, s0, sizeof s0) == 0);

    loft_diff_step_free(&step1);
    loft_diff_step_free(&step2);
    loft_diff_shadow_free(&sh);
    free(cur);
}

int main(void) {
    RUN(no_difference_records_nothing);
    RUN(first_and_last_byte_differ);
    RUN(non_multiple_of_block_sizes);
    RUN(store_grows_and_shrinks_across_steps);
    DONE();
}
