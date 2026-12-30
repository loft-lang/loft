/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * A `LOFT_STORE_REPORT` build tells of each store made and given back, by a name no other store ever has, and
 * where the program was; and gives a freed number out again, or never (doc/claude/DEBUG_STORES.md).
 * A `LOFT_ASSERT_TRACE` build keeps the place of each assert that ran.  A `LOFT_POISON_CLAIM` build fills what
 * it claims with poison, when it is asked to. */
#define LOFT_STORE_REPORT 1
#define LOFT_ASSERT_TRACE 1
static int poison = 0;
#define LOFT_POISON_CLAIM 1
#define LOFT_POISON_CLAIM_ON poison
#include "check.h"

static loft_cx *const cx = &loft_main_cx;

static loft_ref made(void) {
    loft_ref r = { 0, 0, 8, 0 };
    r.store_nr = (uint16_t) loft_store_new(cx);
    r.rec = loft_st_claim(cx, &cx->stores[r.store_nr], 1);
    return r;
}

/* `a` is given back while `b` lives, and a third is made. */
static void one_freed_between(int mode, int db, int no_reuse) {
    loft_told_mode = mode;
    loft_told_db = db;
    loft_told_no_reuse = no_reuse;
    loft_frame_push(cx, "f", "p.loft", 3);
    loft_ref a = made(), b = made(), c;
    loft_free_ref(cx, a);
    c = made();
    loft_free_ref(cx, c);
    loft_free_ref(cx, b);
    loft_told_end(cx, mode == 't' && no_reuse);
    exit(3);
}

static void timeline(void) { one_freed_between('t', 0, 0); }
static void a_leak(void) { one_freed_between('t', 0, 1); }
static void frees(void) { one_freed_between(0, 1, 0); }
static void a_log(void) { one_freed_between('l', 0, 0); }
static void nothing(void) { one_freed_between(0, 0, 0); }
static void many(void) {
    loft_told_mode = 'w';
    for (int i = 0; i < 31; i++) (void) made();
    exit(3);
}

static void a_number_given_out_again_is_another_store(void) {
    STOPS(timeline, "[timeline] alloc #0.0  \xc2\xb7              live=1 size=100 at=p.loft:3 in=f\n"
                    "[timeline] alloc #1.1  \xc2\xb7              live=2 size=100 at=p.loft:3 in=f\n"
                    "[timeline] free  #0.0  \xc2\xb7              live=1 at=p.loft:3 in=f\n"
                    "[timeline] alloc #0.2  \xc2\xb7              live=2 size=100 at=p.loft:3 in=f\n"
                    "[timeline] free  #0.2  \xc2\xb7              live=1 at=p.loft:3 in=f\n"
                    "[timeline] free  #1.1  \xc2\xb7              live=0 at=p.loft:3 in=f\n"
                    "[timeline] SUMMARY: 3 allocs, 3 frees, peak 2 concurrently-live (working set) \xe2\x80\x94 NO leak (every user store freed)\n");
}

static void a_number_is_kept_when_asked(void) {
    STOPS(a_leak, "[timeline] alloc #2.2  ");
    STOPS(a_leak, "peak 2 concurrently-live (working set) \xe2\x80\x94 1 user store(s) LEAKED \xe2\x80\x94 see the leak warning for which\n");
}

static void each_free_asked_for_is_told(void) {
    STOPS(frees, "[db] free #0 name= at=p.loft:3 in=f already_free=false\n"
                 "[db] free #0 name= at=p.loft:3 in=f already_free=false\n"
                 "[db] free #1 name= at=p.loft:3 in=f already_free=false\n");
}

static void a_log_has_the_stores_alive(void) {
    STOPS(a_log, "[store] + alloc #1              | active=2    max=2    size=100\n"
                 "[store] - free   #0              | active=2    max=2\n");
}

static void many_alive_is_told(void) {
    STOPS(many, "[store] WARNING: 31 active stores (max=31) \xe2\x80\x94 possible leak at alloc #30\n");
}

static void freed_twice(void) {
    loft_frame_push(cx, "f", "p.loft", 3);
    loft_ref a = made();
    loft_free_ref(cx, a);
    loft_frame_push(cx, "g", "p.loft", 9);
    loft_free_ref(cx, a);
}

static void a_second_free_names_both(void) {
    STOPS(freed_twice, "a store was freed twice: store #0 freed `f` p.loft line 3, freed again `g` p.loft line 9 (a defect in the loft compiler");
}

static void nothing_is_told_unasked(void) {
    STOPS(nothing, "");
    CHECK(!*t_said);
}

static void each_assert_that_ran_is_kept(void) {
    char path[] = "told-XXXXXX", got[64] = "";
    int fd = mkstemp(path);
    loft_str why = { "why", 3 }, at = { "p.loft", 6 };
    CHECK(fd >= 0);
    setenv("LOFT_TRACE_ASSERTS", path, 1);
    loft_assert(cx, 1, why, at, 3);
    loft_assert(cx, 1, why, at, 12);
    unsetenv("LOFT_TRACE_ASSERTS");
    loft_assert(cx, 1, why, at, 13);
    SAME(read(fd, got, sizeof got - 1), 19);
    close(fd);
    unlink(path);
    CHECK(!strcmp(got, "p.loft:3\np.loft:12\n"));
}

static void a_claim_is_poisoned_when_asked(void) {
    for (poison = 0; poison < 2; poison++) {
        loft_ref r = made();
        const uint8_t *at = cx->stores[r.store_nr].buf + (size_t) r.rec * 8 + 4;
        uint32_t got;
        memcpy(&got, at, 4);
        CHECK((got == 0xDEADBEEFu) == (poison == 1));
        loft_free_ref(cx, r);
    }
    poison = 0;
}

int main(void) {
    RUN(a_number_given_out_again_is_another_store);
    RUN(a_number_is_kept_when_asked);
    RUN(each_free_asked_for_is_told);
    RUN(a_log_has_the_stores_alive);
    RUN(many_alive_is_told);
    RUN(a_second_free_names_both);
    RUN(nothing_is_told_unasked);
    RUN(each_assert_that_ran_is_kept);
    RUN(a_claim_is_poisoned_when_asked);
    DONE();
}
