/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * What an undo log over a store rests on: a history of claims and deletes gives one layout, and can be
 * played backwards and forwards by position (`loft_st_claim_at`), every byte back.  And what a delete, a
 * clearing and a release leave alone. */
#define LOFT_FOREIGN 1
#include "check.h"

static loft_cx *const cx = &loft_main_cx;
#include "store_made.h"

/* ---- one history, one layout ---- */

static void claim_is_deterministic_from_history(void) {
    uint32_t seen[2][9];
    for (int k = 0; k < 2; k++) {
        loft_store_t *s = made(64, 0, 0);
        uint32_t *p = seen[k];
        /* (Other bytes in the store at first: a layout that read any of them would differ.) */
        if (k) memset(s->buf + 40 * 8, 0x31, 20 * 8);
        p[0] = claim(s, 4);
        p[1] = claim(s, 2);
        p[2] = claim(s, 8);
        drop(s, p[1]);
        p[3] = claim(s, 2); /* the hole */
        drop(s, p[0]);
        drop(s, p[2]);
        p[4] = claim(s, 6);
        p[5] = claim(s, 40);
        p[6] = claim(s, 40); /* past the first 64 words */
        p[7] = claim(s, 1);
        p[8] = claim(s, 3);
        CHECK(s->size > 64, "the store never grew");
        sound(s);
        gone(s);
    }
    SAME(seen[0][3], seen[0][1]);
    for (int i = 0; i < 9; i++) SAME(seen[0][i], seen[1][i]);
}

/* A freed block's links stand where its first words were, so there is no reading it back.  (An interior
 * block above the small ones: those wait for a sweep, and the tail joins the wilderness.) */
static void a_freed_block_holds_the_trees_links_at_once(void) {
    loft_store_t *s = made(1024, 1, 1);
    uint32_t rec = claim(s, 80);
    claim(s, 80);
    loft_st_set_u32(cx, s, rec, 4, 0xDEADBEEF);
    loft_st_set_u32(cx, s, rec, 8, 0x0BADF00D);
    drop(s, rec);
    CHECK(loft_st_u32(cx, s, rec, 4) != 0xDEADBEEF, "the length word is still there");
    CHECK(loft_st_u32(cx, s, rec, 8) != 0x0BADF00D, "the first element is still there");
    CHECK(in_tree(s, s->free_root, rec), "a tree node");
    gone(s);
}

/* ---- a claim at a position ---- */

/* `b` lies in the middle of free space: three neighbours merged into one block, or parked apart. */
static void claim_at_carves_out_of_the_middle(void) {
    for (int park = 0; park < 2; park++) {
        loft_store_t *s = made(64, 0, park);
        uint32_t a = claim(s, 3), b = claim(s, 4), c = claim(s, 5), d = claim(s, 2);
        SAME(b, a + 3);
        SAME(c, b + 4);
        SAME(d, c + 5);
        drop(s, c);
        drop(s, b);
        drop(s, a);
        if (LOFT_PARKS && park) {
            SAME(head(s, a), -3);
            SAME(head(s, b), -4);
            SAME(head(s, c), -5);
        } else {
            SAME(head(s, a), -(int32_t) (d - a));
        }
        SAME(loft_st_claim_at(cx, s, b, 4), b);
        SAME(head(s, a), -3);
        SAME(head(s, b), 4);
        SAME(head(s, b + 4), -5);
        CHECK(claimed(s, b) && !claimed(s, a) && !claimed(s, c), "b alone is claimed");
        for (uint32_t w = 1; w < 4; w++) loft_st_set_u32(cx, s, b, w * 8, 0xB0B000FF);
        sound(s);
        gone(s);
    }
}

static loft_store_t *held;
static void at_a_claimed_block(void) { loft_st_claim_at(cx, held, 1, 2); }
static void into_a_claimed_block(void) { loft_st_claim_at(cx, held, 5, 6); }
static void past_the_end(void) { loft_st_claim_at(cx, held, 4000, 2); }
static void claim_at_takes_nothing_that_is_in_use(void) {
    held = made(64, 0, 0);
    uint32_t a = claim(held, 4), b = claim(held, 4), c = claim(held, 4);
    SAME(a, 1);
    SAME(b, 5);
    SAME(c, 9);
    drop(held, b);
    STOPS(at_a_claimed_block, "claim_at on a claimed block");
    STOPS(into_a_claimed_block, "claim_at runs into a claimed block");
    STOPS(past_the_end, "claim_at past the store's end");
    gone(held);
}

/* ---- a log, played backwards and forwards ---- */

typedef struct { int insert; uint32_t pos, words; uint8_t *bytes; } entry;
static entry t_log[700];
static uint32_t t_logged;

static uint8_t *copy_of(const loft_store_t *s, uint32_t rec, uint32_t words) {
    uint8_t *b = (uint8_t *) malloc((size_t) words * 8);
    memcpy(b, s->buf + (size_t) rec * 8, (size_t) words * 8);
    return b;
}
static void put_back(loft_store_t *s, const entry *e) {
    SAME(loft_st_claim_at(cx, s, e->pos, e->words), e->pos);
    memcpy(s->buf + (size_t) e->pos * 8, e->bytes, (size_t) e->words * 8);
}
static int same_bytes(const loft_store_t *s, const entry *e) {
    return memcmp(s->buf + (size_t) e->pos * 8, e->bytes, (size_t) e->words * 8) == 0;
}
static uint32_t t_tag;
static uint32_t filled(loft_store_t *s, uint32_t words) {
    uint32_t p = claim(s, words), got = (uint32_t) head(s, p);
    t_tag++;
    loft_st_set_u32(cx, s, p, 4, t_tag);
    for (uint32_t w = 1; w < got; w++) {
        loft_st_set_u32(cx, s, p, w * 8, (t_tag << 12) ^ w);
        loft_st_set_u32(cx, s, p, w * 8 + 4, (t_tag << 12) ^ 0x800 ^ w);
    }
    return p;
}
static entry taken(const loft_store_t *s, int insert, uint32_t p) {
    entry e = { insert, p, (uint32_t) head(s, p), 0 };
    e.bytes = copy_of(s, p, e.words);
    return e;
}
static uint32_t logged_claim(loft_store_t *s, uint32_t words) {
    uint32_t p = filled(s, words);
    t_log[t_logged++] = taken(s, 1, p);
    return p;
}
static void logged_drop(loft_store_t *s, uint32_t p) {
    t_log[t_logged++] = taken(s, 0, p);
    drop(s, p);
}
static void backwards(loft_store_t *s) {
    for (uint32_t i = t_logged; i-- > 0;) {
        if (t_log[i].insert) drop(s, t_log[i].pos);
        else put_back(s, &t_log[i]);
    }
}
static void forwards(loft_store_t *s) {
    for (uint32_t i = 0; i < t_logged; i++) {
        if (t_log[i].insert) put_back(s, &t_log[i]);
        else drop(s, t_log[i].pos);
    }
}
static void forgotten(void) {
    for (uint32_t i = 0; i < t_logged; i++) free(t_log[i].bytes);
    t_logged = 0;
}

static void an_edit_is_undone_and_redone_byte_for_byte(void) {
    for (int park = 0; park < 2; park++) {
        loft_store_t *s = made(64, 0, park);
        static const uint32_t sizes[5] = { 2, 3, 2, 4, 2 };
        entry base[5];
        for (int i = 0; i < 5; i++) base[i] = taken(s, 1, filled(s, sizes[i]));
        logged_drop(s, base[1].pos);
        logged_drop(s, base[2].pos);
        uint32_t reused = logged_claim(s, 4);
        logged_drop(s, base[3].pos);
        logged_claim(s, 1);
        logged_claim(s, 3);
        if (!park) SAME(reused, base[1].pos); /* the two merged */
        backwards(s);
        for (int i = 0; i < 5; i++) CHECK(same_bytes(s, &base[i]), "record %d after the undo", i);
        SAME(s->claims.live, 5);
        sound(s);
        forwards(s);
        for (uint32_t i = 0; i < t_logged; i++) if (t_log[i].insert) CHECK(same_bytes(s, &t_log[i]), "entry %u after the redo", i);
        sound(s);
        forgotten();
        for (int i = 0; i < 5; i++) free(base[i].bytes);
        gone(s);
    }
}

static void long_sessions_are_undone_and_redone(void) {
    for (uint32_t seed = 1; seed <= 12; seed++) {
        loft_store_t *s = made(48, 0, seed % 2);
        entry base[6], last[700];
        uint32_t live[700], n = 0;
        t_seed(seed);
        for (int i = 0; i < 6; i++) {
            base[i] = taken(s, 1, filled(s, 1 + t_next(5)));
            live[n++] = base[i].pos;
        }
        for (int step = 0; step < 600; step++) {
            if (n < 3 || t_next(100) < 55) live[n++] = logged_claim(s, 1 + t_next(6));
            else {
                uint32_t i = t_next(n);
                logged_drop(s, live[i]);
                live[i] = live[--n];
            }
        }
        sound(s);
        for (uint32_t i = 0; i < n; i++) last[i] = taken(s, 1, live[i]);
        for (int round = 0; round < 2; round++) {
            backwards(s);
            sound(s);
            SAME(s->claims.live, 6);
            for (int i = 0; i < 6; i++) CHECK(claimed(s, base[i].pos) && same_bytes(s, &base[i]), "seed %u: record %d after the undo", seed, i);
            forwards(s);
            sound(s);
            SAME(s->claims.live, n);
            for (uint32_t i = 0; i < n; i++) CHECK(claimed(s, last[i].pos) && same_bytes(s, &last[i]), "seed %u: record at %u after the redo", seed, last[i].pos);
        }
        forgotten();
        for (uint32_t i = 0; i < n; i++) free(last[i].bytes);
        for (int i = 0; i < 6; i++) free(base[i].bytes);
        gone(s);
    }
}

/* ---- what is left alone ---- */

/* The size word stands before the payload: cleared with it, the block had no length. */
static void a_cleared_record_keeps_its_size(void) {
    loft_store_t *s = made(64, 0, 0);
    uint32_t a = filled(s, 5), b = filled(s, 3);
    entry beside = taken(s, 1, b);
    int32_t words = head(s, a);
    loft_zero_fill(cx, s, a);
    SAME(head(s, a), words);
    for (uint32_t at = 4; at < (uint32_t) words * 8; at++) SAME(s->buf[a * 8 + at], 0);
    CHECK(same_bytes(s, &beside), "the record beside it");
    free(beside.bytes);
    gone(s);
}

#if defined(LOFT_VERIFY)
/* (`@FR-H-WriteLocked`: a release build carries no test for it.) */
static loft_store_t *locked;
static uint32_t locked_rec;
static void drop_in_a_locked_store(void) { loft_st_delete(cx, locked, locked_rec); }
static int t_told;
static int told(loft_cx *c, const char *msg) { (void) c; (void) msg; t_told++; return 1; }
static void a_locked_store_refuses_a_delete(void) {
    locked = made(64, 0, 0);
    locked_rec = claim(locked, 4);
    entry before = taken(locked, 1, locked_rec);
    locked->read_only = 1;
    STOPS(drop_in_a_locked_store, "error: ");
    /* A program that logs its faults goes on, with nothing changed. */
    loft_locked_logger = told;
    drop_in_a_locked_store();
    loft_locked_logger = 0;
    SAME(t_told, 1);
    CHECK(claimed(locked, locked_rec) && same_bytes(locked, &before), "the record as it was");
    locked->read_only = 0;
    drop_in_a_locked_store();
    CHECK(!claimed(locked, locked_rec), "unlocked, it goes");
    free(before.bytes);
    gone(locked);
}
#endif

int main(void) {
    RUN(claim_is_deterministic_from_history);
    RUN(a_freed_block_holds_the_trees_links_at_once);
    RUN(claim_at_carves_out_of_the_middle);
    RUN(claim_at_takes_nothing_that_is_in_use);
    RUN(an_edit_is_undone_and_redone_byte_for_byte);
    RUN(long_sessions_are_undone_and_redone);
    RUN(a_cleared_record_keeps_its_size);
#if defined(LOFT_VERIFY)
    RUN(a_locked_store_refuses_a_delete);
#endif
    DONE();
}
