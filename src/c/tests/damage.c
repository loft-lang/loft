/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Collections copied and released where something is odd about them: a slot that holds nothing, a
 * gap larger than what goes into it, a reference to nothing, a number that names no record. */
#include "check.h"
#include "loft_image.h"

static loft_cx *const cx = &loft_main_cx;

/* `Cell { k: integer, v: integer }`, a hash of cells by `k`, a list of cells each a record of its
 * own, and `Holder { h: hash }`. */
static const loft_key K[1] = { { 1, 0, 0 } };
static const loft_fld CELL[2] = { { 0, 0, 0, 0, 0, 0xFFFF }, { 8, 0, 0, 0, 0, 0xFFFF } }, HOLDER[1] = { { 0, 2, 0, 0, 0, 0xFFFF } };
static const loft_tdesc T[5] = {
    { LOFT_T_SCALAR, 8, 0xFFFF, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
    { LOFT_T_STRUCT, 16, 0xFFFF, 2, CELL, 0, 0, 0, 0, 1, 0, 0 },
    { LOFT_T_HASH, 4, 1, 0, 0, 0, 1, K, 1, 0, 0, 0 },
    { LOFT_T_ORDERED, 4, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0 },
    { LOFT_T_STRUCT, 4, 0xFFFF, 1, HOLDER, 0, 1, 0, 0, 0, 0, 0 },
};

static loft_store_t *in(loft_ref r) { return &cx->stores[r.store_nr]; }
static uint32_t word(loft_ref r) { return loft_u32(cx, in(r), r.rec, r.pos); }
/* A store minted as `known` whose first record is that type's value, empty. */
static loft_ref empty(uint16_t known) {
    loft_ref r = { (uint16_t) loft_store_new(cx), 0, 8, 0 };
    r.rec = loft_st_claim(cx, in(r), 2);
    LOFT_SET_KNOWN(*in(r), known);
    loft_set_u32(cx, in(r), r.rec, 8, 0);
    return r;
}
static void set_cell(loft_ref e, int64_t k, int64_t v) {
    memcpy(loft_at(cx, in(e), e.rec, e.pos), &k, 8);
    memcpy(loft_at(cx, in(e), e.rec, e.pos + 8), &v, 8);
}
static void cells(loft_ref c, int n) {
    for (int k = 0; k < n; k++) {
        loft_ref e = loft_hash_entry(cx, c, 16, 0);
        set_cell(e, k, k + 1000);
        loft_h_add(cx, c, e, K, 1);
    }
}

/* ---- a number that names no record ---- */

static void a_dangling_root_is_reported(void) {
    loft_ref c = empty(4);
    cells(c, 5);
    CHECK(loft_store_verify(cx, T, 5, c), "a hash that is as it should be");
    uint32_t table = word(c);
    static const uint32_t wrong[2] = { 99999, 0xFFFFFFF0u };
    for (int i = 0; i < 2; i++) {
        loft_set_u32(cx, in(c), c.rec, c.pos, wrong[i]);
        CHECK(!loft_store_verify(cx, T, 5, c), "a root at %u", wrong[i]);
    }
    /* One inside the store that starts no block. */
    loft_set_u32(cx, in(c), c.rec, c.pos, table + 1);
    CHECK(!loft_store_verify(cx, T, 5, c), "a root in the middle of a block");
    loft_set_u32(cx, in(c), c.rec, c.pos, table);
    CHECK(loft_store_verify(cx, T, 5, c), "put back");
    loft_free_ref(cx, c);
}

/* ---- a free block a little too large: a claim takes what it asked for, and the table reads its size
 * off that (`@FR-H-Exact`) ---- */

static void a_copy_into_an_odd_gap_finds_every_key(void) {
    for (uint32_t more = 1; more <= 24; more++) {
        loft_ref from = empty(4), to = empty(4);
        cells(from, 14);
        uint32_t want = loft_rec_words(cx, in(from), word(from));
        /* A claim takes the free block that fits best: the table's first form one of its own size, and
         * the grown table one a little too large. */
        uint32_t first = loft_st_claim(cx, in(to), loft_h_inline_words(cx, 16, 16, 8));
        loft_st_claim(cx, in(to), 400);
        uint32_t gap = loft_st_claim(cx, in(to), want + more);
        loft_st_claim(cx, in(to), 400);
        in(to)->lazy = 0;
        in(to)->no_park = 1;
        loft_st_delete(cx, in(to), first);
        loft_st_delete(cx, in(to), gap);
        loft_copy_claims(cx, T, 2, from, to);
        SAME(word(to), gap);
        CHECK(loft_rec_words(cx, in(to), gap) < want + more, "the table took the whole gap");
        SAME(loft_hash_len(cx, to), 14);
        for (int k = 0; k < 14; k++) {
            loft_kv kv = loft_kv_int(cx, k);
            loft_ref e = loft_h_find(cx, to, K, &kv, 1);
            int64_t v = 0;
            CHECK(e.store_nr == to.store_nr && e.rec != 0, "key %d, %u words more", k, more);
            memcpy(&v, loft_at(cx, in(e), e.rec, e.pos + 8), 8);
            SAME(v, k + 1000);
        }
        CHECK(loft_store_verify(cx, T, 5, to), "%u words more", more);
        loft_free_ref(cx, from);
        loft_free_ref(cx, to);
    }
}

/* ---- a reference to nothing ---- */

static void nothing_is_released_of_a_null_reference(void) {
    loft_ref none = loft_ref_null(cx), c = empty(4);
    cells(c, 3);
    uint32_t live = in(c)->claims.live;
    for (uint16_t t = 0; t < 5; t++) loft_remove_claims(cx, T, t, none);
    loft_free_ref(cx, none);
    SAME(in(c)->claims.live, live);
    SAME(loft_hash_len(cx, c), 3);
    CHECK(in(c)->live, "the store beside it is still there");
    loft_free_ref(cx, c);
}

/* ---- a slot that holds nothing ---- */

static void an_empty_slot_is_copied_empty_and_not_released(void) {
    loft_ref from = empty(3), to = empty(3);
    uint32_t list = loft_st_claim(cx, in(from), 2), elem = loft_st_claim(cx, in(from), 3);
    loft_ref e = { from.store_nr, elem, 8, 0 };
    set_cell(e, 7, 8);
    loft_set_u32(cx, in(from), list, 4, 2);
    loft_set_u32(cx, in(from), list, 8, elem);
    loft_set_u32(cx, in(from), list, 12, 0);
    loft_set_u32(cx, in(from), from.rec, from.pos, list);
    uint32_t signature = loft_u32(cx, in(from), 0, 0);
    loft_copy_claims(cx, T, 3, from, to);
    SAME(loft_u32(cx, in(to), word(to), 4), 2);
    SAME(loft_u32(cx, in(to), word(to), 12), 0);
    e.store_nr = to.store_nr;
    e.rec = loft_u32(cx, in(to), word(to), 8);
    int64_t k = 0;
    memcpy(&k, loft_at(cx, in(e), e.rec, 8), 8);
    SAME(k, 7);
    /* The list's own record is all that is left of each. */
    loft_remove_claims(cx, T, 3, from);
    loft_remove_claims(cx, T, 3, to);
    SAME(in(from)->claims.live, 1);
    SAME(in(to)->claims.live, 1);
    SAME(word(from), 0);
    SAME(loft_u32(cx, in(from), 0, 0), signature);
    loft_free_ref(cx, from);
    loft_free_ref(cx, to);
}

/* ---- a record that says it has no size ---- */

static loft_ref sizeless;
static void clears_it(void) { loft_zero_fill(cx, in(sizeless), sizeless.rec); }
static void a_record_without_a_size_is_not_cleared(void) {
    sizeless = empty(1);
    loft_set_u32(cx, in(sizeless), sizeless.rec, 8, 7);
    clears_it();
    SAME(loft_u32(cx, in(sizeless), sizeless.rec, 8), 0);
    uint32_t size = loft_u32(cx, in(sizeless), sizeless.rec, 0);
    loft_set_u32(cx, in(sizeless), sizeless.rec, 0, 0);
    STOPS(clears_it, "claims size 0");
    loft_set_u32(cx, in(sizeless), sizeless.rec, 0, size);
    loft_free_ref(cx, sizeless);
}

int main(void) {
    RUN(a_dangling_root_is_reported);
    RUN(a_copy_into_an_odd_gap_finds_every_key);
    RUN(nothing_is_released_of_a_null_reference);
    RUN(an_empty_slot_is_copied_empty_and_not_released);
    RUN(a_record_without_a_size_is_not_cleared);
    DONE();
}
