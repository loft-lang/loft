/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * A `LOFT_STRICT_STORES` build stops at a number that names no place in its store, and at a copy that
 * leaves it: memory beside a store is neither read nor written. */
#define LOFT_STRICT_STORES 1
#include "check.h"

static loft_cx *const cx = &loft_main_cx;
static loft_ref a, b;
#define OUTSIDE "Store access out of bounds"

/* Record `rec` of `a`'s store. */
static loft_ref at(uint32_t rec) { loft_ref r = a; r.rec = rec; r.pos = 0; return r; }
static uint32_t past(void) { return cx->stores[a.store_nr].size; }

static void reads_a_corrupt_record(void) { (void) loft_get_int(cx, at(UINT32_MAX - 1), 0); }
static void writes_a_corrupt_record(void) { loft_set_int(cx, at(UINT32_MAX - 1), 0, 1); }
static void reads_one_past(void) { (void) loft_get_int(cx, at(past()), 0); }
static void writes_one_past(void) { loft_set_int(cx, at(past()), 0, 1); }
static void copies_out_of_a_store(void) { loft_copy_bytes(cx, b, 0, a, 0, (size_t) past() * 8); }
static void copies_into_a_store(void) { loft_copy_bytes(cx, a, 0, b, 0, (size_t) past() * 8); }

static void a_number_that_names_no_place_stops(void) {
    STOPS(reads_a_corrupt_record, OUTSIDE);
    STOPS(writes_a_corrupt_record, OUTSIDE);
    STOPS(reads_one_past, OUTSIDE);
    STOPS(writes_one_past, OUTSIDE);
}

static void the_last_word_is_in_the_store(void) {
    loft_set_int(cx, at(past() - 1), 0, 41);
    SAME(loft_get_int(cx, at(past() - 1), 0), 41);
}

static void a_copy_that_leaves_its_store_stops(void) {
    STOPS(copies_out_of_a_store, OUTSIDE);
    STOPS(copies_into_a_store, OUTSIDE);
    size_t whole = (size_t) (past() - a.rec) * 8 - a.pos;
    loft_copy_bytes(cx, b, 0, a, 0, whole);
}

int main(void) {
    loft_ref none = { 0, 0, 8, 0 };
    a = b = none;
    a.store_nr = (uint16_t) loft_store_new(cx);
    a.rec = loft_st_claim(cx, &cx->stores[a.store_nr], 4);
    b.store_nr = (uint16_t) loft_store_new(cx);
    b.rec = loft_st_claim(cx, &cx->stores[b.store_nr], 4000);
    RUN(a_number_that_names_no_place_stops);
    RUN(the_last_word_is_in_the_store);
    RUN(a_copy_that_leaves_its_store_stops);
    loft_free_ref(cx, a);
    loft_free_ref(cx, b);
    DONE();
}
