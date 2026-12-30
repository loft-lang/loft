/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The room a call works in and the sums that size it: the arena a mark gives back (`@FR-R-Transient`,
 * loft_rt.h), the blocks a context keeps for the next taker (loft_text.h), the step a store grows by
 * (loft_store.h), and the overflow macros (loft_cc.h).  Built as every mode of those macros and with the
 * switches that keep no block: a mode changes speed, never a value. */
#include "check.h"

static loft_cx *const cx = &loft_main_cx;

/* ---- the transient arena ---- */

static void a_mark_gives_its_room_back(void) {
    loft_ta_mark_t m = loft_ta_mark(cx);
    unsigned char *a = (unsigned char *) loft_ta_alloc(cx, 3), *b = (unsigned char *) loft_ta_alloc(cx, 10);
    CHECK(b == a + 8, "3 bytes take 8");
    CHECK(((uintptr_t) a & 7) == 0);
    memset(a, 0xAB, 3);
    memset(b, 0xCD, 10);
    loft_ta_back(cx, m);
    a[0] = 0xAB;
    unsigned char *again = (unsigned char *) loft_ta_alloc(cx, 3);
    CHECK(again == a);
    CHECK(again[0] == 0 && again[1] == 0 && again[2] == 0, "what is handed out again is zeroed");
    loft_ta_back(cx, m);
}

static void marks_within_marks_give_back_in_order(void) {
    loft_ta_mark_t outer = loft_ta_mark(cx);
    void *o = loft_ta_alloc(cx, 16);
    loft_ta_mark_t inner = loft_ta_mark(cx);
    void *i = loft_ta_alloc(cx, 16);
    loft_ta_back(cx, inner);
    CHECK(loft_ta_alloc(cx, 16) == i);
    loft_ta_back(cx, outer);
    CHECK(loft_ta_alloc(cx, 16) == o);
    loft_ta_back(cx, outer);
}

static void past_the_base_block_it_spills(void) {
    loft_ta_mark_t s0 = loft_ta_mark(cx);
    void *base = loft_ta_alloc(cx, LOFT_TA_BASE - 64);
    CHECK(cx->ta_spill == 0);
    unsigned char *sp = (unsigned char *) loft_ta_alloc(cx, 128);
    CHECK(cx->ta_spill != 0 && ((uintptr_t) sp & 7) == 0);
    loft_ta_mark_t sm = loft_ta_mark(cx);
    CHECK(loft_ta_alloc(cx, 64) == sp + 128, "the same spill block");
    loft_ta_back(cx, sm);
    CHECK(loft_ta_alloc(cx, 64) == sp + 128, "a mark in a spill block gives its top back");
    loft_ta_back(cx, sm);
    loft_ta_mark_t s1 = loft_ta_mark(cx);
    unsigned char *big = (unsigned char *) loft_ta_alloc(cx, 3 * LOFT_TA_BASE);
    big[3 * LOFT_TA_BASE - 1] = 1;
    CHECK(cx->ta_spill->cap >= 3 * LOFT_TA_BASE);
    loft_ta_back(cx, s1);
    CHECK(loft_ta_alloc(cx, 8) == sp + 128, "back in the first spill, its top kept");
    loft_ta_back(cx, s0);
    CHECK(cx->ta_spill == 0, "every spill is freed");
    CHECK(loft_ta_alloc(cx, 8) == base);
    loft_ta_back(cx, s0);
}

/* ---- the blocks a context keeps ---- */

#if defined(__SANITIZE_ADDRESS__)
#define UNDER_ASAN 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define UNDER_ASAN 1
#endif
#endif

/* Where a read of a freed buffer must be reported, a block given back is freed and not held. */
static void a_block_given_back_is_kept_only_where_no_read_of_it_is_looked_for(void) {
    size_t got = 0;
    char *a = (char *) loft_keep_take(cx, 8192, &got);
    memset(a, 'x', got);
    unsigned before = cx->keep_n;
    uintptr_t was = (uintptr_t) a;
    loft_keep_give(cx, a, got);
#if defined(UNDER_ASAN) || defined(LOFT_POISON) || defined(LOFT_NO_TEXT_POOL) || defined(LOFT_NO_KEEP)
    (void) was;
    SAME(cx->keep_n, before);
#else
    SAME(cx->keep_n, before + 1);
    char *b = (char *) loft_keep_take(cx, 8192, &got);
    CHECK((uintptr_t) b == was, "the next taker is served by it");
    loft_keep_give(cx, b, got);
#endif
    loft_keep_end(cx);
}

/* ---- the step a store grows by ---- */

static void a_store_grows_to_seven_thirds_or_what_is_asked(void) {
    const uint64_t wide = (uint64_t) INT64_MAX, narrow = UINT32_MAX / 2;
    const uint32_t fits = (UINT32_MAX / 2) / 8;
    SAME(loft_growth_step(100, 101, wide), 233);
    SAME(loft_growth_step(100, 500, wide), 500);
    /* (7/3 of the store passes the word limit, and then a 32-bit number.) */
    SAME(loft_growth_step(600000000, 600000001, wide), 1400000000);
    SAME(loft_growth_step(1000000000, 1000000001, wide), 1431655765);
    SAME(loft_growth_step(2000000000, 2000000001, wide), 2000000001);
    /* (0: no store of that size has an address on such a machine; 2^29 words are 2^32 bytes.) */
    SAME(loft_growth_step(100, fits, narrow), fits);
    SAME(loft_growth_step(100, fits + 1, narrow), 0);
    SAME(loft_growth_step(100, 1u << 29, narrow), 0);
    SAME(loft_growth_step(200000000, 200000001, narrow), 0);
}

static void past_the_word_count(void) {
    loft_store_t s;
    memset(&s, 0, sizeof s);
    s.size = 0xF0000000u;
    loft_claim_grow(cx, &s, 0x20000000u, 0, 0);
}
static void a_growth_past_the_word_count_stops(void) {
    STOPS(past_the_word_count, "store size limit exceeded: 4563402752 words");
}

/* ---- the overflow macros ---- */

/* Does `v`, a sum or product of two 64-bit numbers, fit one? */
#ifdef __SIZEOF_INT128__
__extension__ typedef __int128 wide;
static int64_t edges[64];
static int n_edges = 0;
static void edge(int64_t e) { edges[n_edges++] = e; }

static void same_sum(int64_t a, int64_t b, char op, int over, int64_t r) {
    wide v = op == '+' ? (wide) a + b : op == '-' ? (wide) a - b : (wide) a * b;
    int out = v > INT64_MAX || v < INT64_MIN;
    CHECK(!!over == out && (out || r == (int64_t) v), "%lld %c %lld: %d %lld", (long long) a, op, (long long) b, over, (long long) r);
}

static void the_overflow_macros_answer_as_wider_numbers_do(void) {
    static const int64_t about[] = { 0, 1, 2, 3, 3037000499, 3037000500, 4294967296 };
    for (int i = 0; i < 7; i++) {
        edge(about[i]);
        edge(-about[i]);
        edge(about[i] + 1);
        edge(-about[i] - 1);
    }
    edge(INT64_MAX);
    edge(INT64_MAX - 1);
    edge(INT64_MIN);
    edge(INT64_MIN + 1);
    edge(INT64_MAX / 2);
    edge(INT64_MIN / 2);
    for (int i = 0; i < n_edges; i++) for (int j = 0; j < n_edges; j++) {
        int64_t a = edges[i], b = edges[j], r = 0;
        int o = LOFT_ADD_OVF(a, b, &r);
        same_sum(a, b, '+', o, r);
        o = LOFT_SUB_OVF(a, b, &r);
        same_sum(a, b, '-', o, r);
        o = LOFT_MUL_OVF(a, b, &r);
        same_sum(a, b, '*', o, r);
    }
}
#else
static void the_overflow_macros_answer_as_wider_numbers_do(void) {}
#endif

int main(void) {
    RUN(a_mark_gives_its_room_back);
    RUN(marks_within_marks_give_back_in_order);
    RUN(past_the_base_block_it_spills);
    RUN(a_block_given_back_is_kept_only_where_no_read_of_it_is_looked_for);
    RUN(a_store_grows_to_seven_thirds_or_what_is_asked);
    RUN(a_growth_past_the_word_count_stops);
    RUN(the_overflow_macros_answer_as_wider_numbers_do);
    DONE();
}
