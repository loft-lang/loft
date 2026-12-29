/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * What a store image must be before any of it is believed (loft_image.h): a file somebody else
 * wrote may not make the reader hang, or read past the bytes it was given. */
#include "check.h"
#include "loft_io.h"
#include "loft_image.h"

static loft_cx *const cx = &loft_main_cx;

/* A four-word image: the signature, and the header of the block at word 1. */
static const char *refusal(uint32_t sig, int32_t block, size_t n) {
    static char why[160];
    uint8_t *b = (uint8_t *) calloc(1, n ? n : 1);
    if (n >= 4) memcpy(b, &sig, 4);
    if (n >= 12) memcpy(b + 8, &block, 4);
    const char *r = loft_image_refusal(cx, b, n, why, sizeof why, 0);
    free(b);
    return r;
}

static void a_crafted_image_is_refused(void) {
    const uint32_t sig = LOFT_ST_SIGNATURE;
    CHECK(!refusal(sig, 3, 32), "a sound image is taken: %s", refusal(sig, 3, 32));
    CHECK(!refusal(sig, -3, 32), "an empty one too");
    static const struct { uint32_t sig; int32_t block; size_t n; const char *said; } bad[] = {
        { LOFT_ST_SIGNATURE, 0, 32, "zero-size block header at record 1" },
        { LOFT_ST_SIGNATURE, 100, 32, "record 1 claims 100 words, past the 4-word store" },
        { LOFT_ST_SIGNATURE, -100, 32, "record 1 claims 100 words" },
        { LOFT_ST_SIGNATURE, INT32_MIN, 32, "record 1 claims 2147483648 words" },
        { LOFT_ST_SIGNATURE, 2, 32, "zero-size block header at record 3" },
        { 0xDEADBEEFu, 3, 32, "no store signature" },
        { LOFT_ST_SIGNATURE, 3, 30, "not whole words" },
        { LOFT_ST_SIGNATURE, 3, 8, "too small" },
        { LOFT_ST_SIGNATURE, 3, 0, "too small" },
    };
    for (size_t i = 0; i < sizeof bad / sizeof *bad; i++) {
        const char *r = refusal(bad[i].sig, bad[i].block, bad[i].n);
        CHECK(r && strstr(r, bad[i].said), "case %d: `%s`, not `%s`", (int) i, r ? r : "taken", bad[i].said);
    }
}

/* loft#2200: the length an image records is the file's, or the file was cut or added to. */
static void an_image_cut_short_is_refused(void) {
    uint32_t words[8] = { LOFT_ST_SIGNATURE, 5, (uint32_t) -3, 0, 0, 0, 0, 0 };
    char why[160];
    const char *r = loft_image_refusal(cx, (const uint8_t *) words, 32, why, sizeof why, 0);
    CHECK(r && strstr(r, "records 5 words and the file holds 4"), "%s", r ? r : "taken");
    words[1] = 4;
    CHECK(!loft_image_refusal(cx, (const uint8_t *) words, 32, why, sizeof why, 0));
}

/* A number taken for scratch work comes back: a load's compaction uses one each time. */
static void a_scratch_stores_number_is_used_again(void) {
    uint16_t first = loft_store_scratch(cx, 100);
    SAME(cx->stores[first].size, 100);
    for (int i = 0; i < 200; i++) {
        loft_store_drop(cx, first);
        SAME(loft_store_scratch(cx, 8), first);
    }
    uint16_t beside = loft_store_scratch(cx, 8);
    CHECK(beside != first, "one in use is not handed out");
    loft_store_drop(cx, first);
    SAME(loft_store_scratch(cx, 8), first);
    loft_store_drop(cx, first);
    loft_store_drop(cx, beside);
}

/* An empty store's image is one free block of the sender's size.  The receiver takes that size with it:
 * a free block that ran past its end would hand out memory it has not. */
static void an_empty_image_from_a_larger_store_is_taken_whole(void) {
    uint16_t from = loft_store_scratch(cx, 4096), to = loft_store_scratch(cx, 1024);
    loft_store_t *a = &cx->stores[from], *b = &cx->stores[to];
    LOFT_SET_KNOWN(*b, 0xFFFF);
    uint32_t held = loft_st_claim(cx, b, 3);
    CHECK(held, "the receiver holds a record of its own");
    size_t n = (size_t) a->size * 8;
    uint8_t *bytes = (uint8_t *) malloc(n);
    memcpy(bytes, a->buf, n);
    loft_ref r = { to, LOFT_ST_PRIMARY, 8, 0 };
    SAME(loft_image_adopt(cx, r, bytes, n, 0, -1, "image", "test"), 1);
    b = &cx->stores[to];
    SAME(b->size, 4096);
    loft_usage u = loft_st_usage(cx, b);
    CHECK(u.walk_complete, "the blocks tile the store");
    SAME(u.claimed_words, 0);
    SAME(loft_st_i32(cx, b, 1, 0), -(int32_t) (b->size - 1));
    SAME(loft_st_claim(cx, b, 5), 1);
    loft_store_drop(cx, from);
    loft_store_drop(cx, to);
}

/* Part 8 row 31: a store read back whose interior free space (or intra-record slack) exceeds an
 * eighth of `live_end_words` is rebuilt densely in place, returning the freed words, while a
 * dense store declines without copying. */
static void a_sparse_store_compacts_in_place_and_a_dense_one_declines(void) {
    static const loft_fld root_fields[] = { { 0, 1, 0, 0, 0, 0xFFFF } };
    static const loft_tdesc T[] = {
        { .kind = LOFT_T_SCALAR, .size = 8 },
        { .kind = LOFT_T_VECTOR, .size = 4, .elem = 0, .owns_heap = 1 },
        { .kind = LOFT_T_STRUCT, .size = 4, .n = 1, .fields = root_fields, .owns_heap = 1 },
    };
    uint16_t slot = loft_store_scratch(cx, 16);
    loft_store_t *s = &cx->stores[slot];
    LOFT_SET_KNOWN(*s, 2);
    SAME(loft_st_claim(cx, s, 2), LOFT_ST_PRIMARY);
    uint32_t hole = loft_st_claim(cx, s, 7000);
    uint32_t vrec = loft_st_claim(cx, s, 65);
    s = &cx->stores[slot];
    loft_set_u32(cx, s, LOFT_ST_PRIMARY, 8, vrec);
    loft_set_u32(cx, s, vrec, 4, 64);
    for (uint32_t i = 0; i < 64; i++) {
        uint64_t val = (uint64_t) (i * 17u + 99u);
        memcpy(loft_at(cx, s, vrec, 8 + i * 8), &val, 8);
    }
    /* Free the 7,000-word interior block so > 7/8 of `live_end_words` is free space. */
    loft_st_delete(cx, s, hole);
    uint64_t heap_before = cx->heap_total;
    uint32_t cap_before = cx->stores[slot].size;
    const char *why = 0;
    uint32_t saved = loft_compact_slot(cx, T, 3, slot, &why);
    CHECK(!why, "compaction ran: %s", why ? why : "ok");
    CHECK(saved > 6000, "returned %u words", (unsigned) saved);
    s = &cx->stores[slot];
    SAME(s->size, cap_before - saved);
    SAME(cx->heap_total, heap_before - (uint64_t) saved * 8u);
    loft_usage u = loft_st_usage(cx, s);
    CHECK(u.walk_complete, "compacted store tiles cleanly");
    uint32_t new_vrec = loft_u32(cx, s, LOFT_ST_PRIMARY, 8);
    SAME(loft_u32(cx, s, new_vrec, 4), 64);
    for (uint32_t i = 0; i < 64; i++) {
        uint64_t val = 0;
        memcpy(&val, loft_at(cx, s, new_vrec, 8 + i * 8), 8);
        SAME(val, (uint64_t) (i * 17u + 99u));
    }
    /* Running compaction again on the now-dense store declines cleanly. */
    why = 0;
    SAME(loft_compact_slot(cx, T, 3, slot, &why), 0);
    CHECK(why != 0, "dense store declines");
    loft_store_drop(cx, slot);
}

int main(void) {
    RUN(a_crafted_image_is_refused);
    RUN(an_image_cut_short_is_refused);
    RUN(an_empty_image_from_a_larger_store_is_taken_whole);
    RUN(a_scratch_stores_number_is_used_again);
    RUN(a_sparse_store_compacts_in_place_and_a_dense_one_declines);
    DONE();
}
