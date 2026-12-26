/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The store allocator (loft_store.h): where a claim lands, what a delete merges, what the free
 * structures hold, and what a shrink cuts.  `(layout)` run with an argument prints the positions a
 * seeded run answers and the block chain after each step; run.py compares that between builds with
 * and without the wilderness and the carve in place, which may change only the structure that holds a
 * free block. */
#define LOFT_FOREIGN 1
#include "check.h"

static loft_cx *const cx = &loft_main_cx;

/* A store of `words` in use, with the lazy phase and the parked lists on or off. */
static loft_store_t *made(uint32_t words, int lazy, int park) {
    loft_store_t *s = (loft_store_t *) calloc(1, sizeof *s);
    s->buf = (uint8_t *) malloc((size_t) words * 8);
    /* A claim promises nothing about its payload, so what a store holds at first is noise. */
    memset(s->buf, 0xA7, (size_t) words * 8);
    s->size = words;
    s->live = 1;
    s->known = 0xFFFF;
    loft_st_init(cx, s);
    s->lazy = (uint8_t) lazy;
    s->no_park = (uint8_t) !park;
    return s;
}

static void gone(loft_store_t *s) {
    free(s->buf);
    free(s->claims.bits);
    free(s->referenced.bits);
    free(s->removed.bits);
    free(s->lazy_free.bits);
    free(s->parked_set.bits);
    free(s->placed);
    free(s);
}

static uint32_t claim(loft_store_t *s, uint32_t n) { return loft_st_claim(cx, s, n); }
static void drop(loft_store_t *s, uint32_t rec) { loft_st_delete(cx, s, rec); }
static int32_t head(const loft_store_t *s, uint32_t rec) { return loft_st_i32(cx, s, rec, 0); }
static loft_usage usage(const loft_store_t *s) { return loft_st_usage(cx, s); }
static int claimed(const loft_store_t *s, uint32_t r) { return loft_bits_contains(cx, &s->claims, r); }
static int lazily(const loft_store_t *s, uint32_t r) { return loft_bits_contains(cx, &s->lazy_free, r); }
static int parked(const loft_store_t *s, uint32_t r) { return loft_bits_contains(cx, &s->parked_set, r); }

/* The free tree alone, without the wilderness `loft_fl_tree_contains` also answers for. */
static int in_tree(const loft_store_t *s, uint32_t h, uint32_t r) {
    return h && (h == r || in_tree(s, loft_fl_left(cx, s, h), r) || in_tree(s, loft_fl_right(cx, s, h), r));
}

/* A left-leaning red-black tree in order of (size, position), every node a free block; answers its
 * black height. */
static uint32_t t_last_size, t_last_pos;
static uint32_t tree_holds(const loft_store_t *s, uint32_t h) {
    if (!h) return 1;
    uint32_t l = loft_fl_left(cx, s, h), r = loft_fl_right(cx, s, h);
    CHECK(head(s, h) < 0, "tree node %u is claimed", h);
    CHECK(!r || !loft_fl_red(cx, s, r), "a red right link under %u", h);
    CHECK(!loft_fl_red(cx, s, h) || !l || !loft_fl_red(cx, s, l), "two red links in a row at %u", h);
    uint32_t bl = tree_holds(s, l), size = (uint32_t) loft_fl_size(cx, s, h);
    CHECK(size > t_last_size || (size == t_last_size && h > t_last_pos), "out of order at %u", h);
    t_last_size = size;
    t_last_pos = h;
    CHECK(tree_holds(s, r) == bl, "unequal black height under %u", h);
    return bl + !loft_fl_red(cx, s, h);
}

/* What holds of every store after every step: the blocks tile it, the tree is one, the wilderness is
 * a free block ending it and no tree node, and each parked block is on the list of its size. */
static void sound(const loft_store_t *s) {
    uint32_t pos = LOFT_ST_PRIMARY, n = 0;
    while (pos < s->size) {
        int32_t h = head(s, pos);
        CHECK(h != 0, "a block of no words at %u", pos);
        if (h < 0) SAME(loft_st_i32(cx, s, pos + (uint32_t) -h - 1, 4), h);
        pos += (uint32_t) (h < 0 ? -h : h);
    }
    SAME(pos, s->size);
    t_last_size = t_last_pos = 0;
    CHECK(!s->free_root || !loft_fl_red(cx, s, s->free_root), "a red root");
    tree_holds(s, s->free_root);
    if (s->wild) {
        CHECK(head(s, s->wild) < 0 && !claimed(s, s->wild), "the wilderness is claimed");
        SAME(s->wild + (uint32_t) -head(s, s->wild), s->size);
        CHECK(!in_tree(s, s->free_root, s->wild), "the wilderness is a tree node");
    }
    for (int32_t w = 0; w <= LOFT_PARK_MAX_WORDS; w++) {
        uint32_t prev = 0;
        for (uint32_t r = s->parked_heads[w]; r; prev = r, r = loft_st_u32(cx, s, r, LOFT_PARK_NEXT)) {
            SAME(head(s, r), -w);
            SAME(loft_st_u32(cx, s, r, LOFT_PARK_PREV), prev);
            CHECK(parked(s, r) && !claimed(s, r) && r != s->wild && !in_tree(s, s->free_root, r), "parked %u", r);
            CHECK(++n <= s->parked_count, "more blocks on the lists than parked");
        }
    }
    SAME(n, s->parked_count);
    SAME(n, s->parked_set.live);
}

/* ---- the claims set ---- */

/* loft#1507: a set that kept its width made a slot made again cost the widest it ever was. */
static void a_cleared_claims_set_does_not_inherit_its_width(void) {
    static const uint32_t at[] = { 1, 64, 4096, 65536 };
    loft_bits b = { 0, 0, 0, 0 };
    for (int i = 0; i < 4; i++) loft_bits_insert(cx, &b, at[i]);
    uint32_t wide = b.nwords;
    CHECK(wide > 1024, "%u words", wide);
    loft_bits_clear(cx, &b);
    SAME(b.nwords, 0);
    CHECK(b.cap >= wide, "the allocation is kept");
    loft_bits_insert(cx, &b, 1);
    SAME(b.nwords, 1);
    free(b.bits);
}

static void a_cleared_set_answers_exactly_as_a_zeroed_one_did(void) {
    static const uint32_t at[] = { 1, 64, 4096, 65536 }, again[] = { 2, 63, 4096 };
    static const uint32_t probe[] = { 0, 1, 63, 64, 65, 4095, 4096, 65535, 65536, 70000 };
    loft_bits z = { 0, 0, 0, 0 }, c = { 0, 0, 0, 0 };
    for (int i = 0; i < 4; i++) { loft_bits_insert(cx, &z, at[i]); loft_bits_insert(cx, &c, at[i]); }
    memset(z.bits, 0, (size_t) z.nwords * 8);
    z.live = 0;
    loft_bits_clear(cx, &c);
    for (int round = 0; round < 2; round++) {
        for (int i = 0; i < 10; i++) {
            SAME(loft_bits_contains(cx, &c, probe[i]), loft_bits_contains(cx, &z, probe[i]));
            if (!round) SAME(loft_bits_remove(cx, &c, probe[i]), loft_bits_remove(cx, &z, probe[i]));
        }
        SAME(c.live, z.live);
        if (!round) for (int i = 0; i < 3; i++) SAME(loft_bits_insert(cx, &c, again[i]), loft_bits_insert(cx, &z, again[i]));
    }
    SAME(c.live, 3);
    free(z.bits);
    free(c.bits);
}

/* ---- reads and writes ---- */

static void read_and_write_claim_no_alignment(void) {
    loft_store_t *s = made(8, 1, 1);
    uint32_t r = claim(s, 4);
    int64_t v = -0x0123456789abcdefLL, got;
    int32_t w = -7, was;
    memcpy(loft_at(cx, s, r, 4), &v, 8);
    memcpy(loft_at(cx, s, r, 12), &w, 4);
    memcpy(&got, loft_at(cx, s, r, 4), 8);
    memcpy(&was, loft_at(cx, s, r, 12), 4);
    CHECK(got == v && was == -7);
    CHECK(!memcmp(s->buf + (size_t) r * 8 + 4, &v, 8) && !memcmp(s->buf + (size_t) r * 8 + 12, &w, 4), "each where its offset says");
    gone(s);
}

static void the_last_word_of_a_store_is_still_readable(void) {
    loft_store_t *s = made(4, 1, 1);
    int64_t v = 0x0123456789abcdefLL, got;
    SAME(claim(s, 3), 1);
    memcpy(loft_at(cx, s, 3, 0), &v, 8);
    memcpy(&got, loft_at(cx, s, 3, 0), 8);
    CHECK(got == v);
    SAME(s->size, 4);
    gone(s);
}

/* ---- what a delete merges ---- */

/* `@FR-H-FreeFooter`: a claimed block's data can spell a free block's footer and header; the exact
 * delete asks the tree and the lazy one its own set, never the footer alone. */
static void a_fake_footer_in_claimed_data_never_merges(void) {
    for (int lazy = 0; lazy < 2; lazy++) {
        loft_store_t *s = made(64, lazy, 0);
        uint32_t a = claim(s, 5), b = claim(s, 5);
        claim(s, 5);
        loft_st_set_i32(cx, s, a + 4, 4, -3);
        loft_st_set_i32(cx, s, a + 2, 0, -3);
        drop(s, b);
        SAME(head(s, a), 5);
        SAME(head(s, b), -5);
        gone(s);
    }
}

/* A backward merge takes only a predecessor its delete can confirm.  One it cannot has a true footer
 * and header; merged, it would stay on its list inside a larger block, and be handed out twice. */
static void a_backward_merge_leaves_a_parked_predecessor(void) {
    for (int lazy = 0; lazy < 2; lazy++) {
        loft_store_t *s = made(64, lazy, 1);
        uint32_t a = claim(s, 4), b = claim(s, 30);
        claim(s, 5);
        drop(s, a);
        CHECK(parked(s, a));
        drop(s, b);
        SAME(head(s, a), -4);
        SAME(head(s, b), -30);
        sound(s);
        CHECK(lazy ? lazily(s, b) : in_tree(s, s->free_root, b));
        SAME(claim(s, 4), a);
        SAME(head(s, b), -30);
        gone(s);
    }
}

static void an_exact_delete_leaves_a_lazily_freed_predecessor(void) {
    loft_store_t *s = made(128, 1, 0);
    uint32_t a = claim(s, 20), b = claim(s, LOFT_LAZY_MAX_WORDS + 16);
    claim(s, 5);
    drop(s, a);
    CHECK(lazily(s, a));
    drop(s, b);
    SAME(head(s, a), -20);
    SAME(head(s, b), -(LOFT_LAZY_MAX_WORDS + 16));
    CHECK(lazily(s, a) && !in_tree(s, s->free_root, a));
    CHECK(in_tree(s, s->free_root, b));
    sound(s);
    gone(s);
}

static void a_backward_merge_leaves_a_one_word_predecessor(void) {
    for (int lazy = 0; lazy < 2; lazy++) {
        loft_store_t *s = made(64, 0, 0);
        uint32_t x = claim(s, 6), b = claim(s, 30);
        claim(s, 5);
        drop(s, x);
        SAME(claim(s, 5), x);
        SAME(head(s, x + 5), -1);
        s->lazy = (uint8_t) lazy;
        s->needs_coalesce = 0;
        drop(s, b);
        SAME(head(s, x + 5), -1);
        SAME(head(s, b), -30);
        CHECK(s->needs_coalesce);
        gone(s);
    }
}

static void a_lazy_delete_merges_backward_into_a_lazy_predecessor(void) {
    /* Three blocks fill the store, so no tail can take the claim. */
    loft_store_t *s = made(16, 1, 0);
    uint32_t a = claim(s, 5), b = claim(s, 5);
    claim(s, 5);
    drop(s, a);
    drop(s, b);
    SAME(head(s, a), -10);
    CHECK(lazily(s, a) && !lazily(s, b));
    SAME(s->dead_words, 10);
    SAME(claim(s, 10), a);
    SAME(s->dead_words, 0);
    CHECK(!lazily(s, a));
    gone(s);
}

static void one_word_frees_still_fall_to_the_lazy_sweep(void) {
    loft_store_t *s = made(64, 0, 0);
    claim(s, 4);
    uint32_t b = claim(s, 1), c = claim(s, 4);
    claim(s, 4);
    drop(s, b);
    drop(s, c);
    CHECK(usage(s).mergeable_free_pairs >= 1);
    loft_coalesce_free(cx, s);
    SAME(usage(s).mergeable_free_pairs, 0);
    sound(s);
    gone(s);
}

static void coalesce_free_merges_adjacent_and_reuses_space(void) {
    loft_store_t *s = made(64, 0, 0);
    claim(s, 5);
    uint32_t b = claim(s, 5), c = claim(s, 5), d = claim(s, 5);
    drop(s, b);
    drop(s, c);
    SAME(usage(s).mergeable_free_pairs, 0);
    uint32_t r = claim(s, 9);
    SAME(s->size, 64);
    CHECK(r >= b && r < d, "claimed at %u", r);
    gone(s);
}

/* ---- the lazy phase (`@FR-H-LazyFree`) ---- */

#if LOFT_WILDERNESS
static void a_lazy_delete_is_untracked_and_the_claim_takes_the_tail(void) {
    loft_store_t *s = made(64, LOFT_LAZY_START, 0);
    CHECK(s->lazy, "a fresh store starts the phase");
    claim(s, 5);
    uint32_t b = claim(s, 5), c = claim(s, 5), d = claim(s, 5);
    drop(s, b);
    drop(s, c);
    SAME(usage(s).mergeable_free_pairs, 0);
    CHECK(lazily(s, b) && !loft_fl_tree_contains(cx, s, b));
    SAME(s->dead_words, 10);
    SAME(usage(s).free_words, 64 - 1 - 10);
    uint32_t e = claim(s, 9);
    CHECK(e > d, "claimed at %u, not from the tail", e);
    SAME(s->size, 64);
    CHECK(s->lazy);
    /* The block that meets the wilderness folds into it. */
    drop(s, e);
    SAME(s->wild, e);
    SAME(s->dead_words, 10);
    SAME(claim(s, 9), e);
    gone(s);
}
#else
/* The tail is a tree node here, so the tree is not empty when the exact position is claimed. */
static void a_lazy_free_block_beside_a_tree_is_claimed_at_its_position(void) {
    loft_store_t *s = made(64, 1, 0);
    uint32_t a = claim(s, 5);
    claim(s, 5);
    drop(s, a);
    CHECK(s->lazy && s->free_root != 0);
    SAME(loft_st_claim_at(cx, s, a, 5), a);
    CHECK(claimed(s, a) && !lazily(s, a), "claimed, and no longer free");
    SAME(s->dead_words, 0);
    /* Past the store's end too, where a claim looks through the lazily freed blocks. */
    for (int i = 0; i < 20; i++) CHECK(claim(s, 5) != a, "a claimed block handed out");
    sound(s);
    gone(s);
}
#endif

static void below_the_floor_a_lazy_store_grows_rather_than_sweeps(void) {
    loft_store_t *s = made(64, 1, 0);
    uint32_t r[10];
    for (int i = 0; i < 10; i++) r[i] = claim(s, 5);
    for (int i = 0; i < 8; i++) drop(s, r[i]);
    SAME(s->dead_words, 40);
    claim(s, 41);
    CHECK(s->size > 64 && s->lazy);
    gone(s);
}

static void at_the_growth_bound_one_sweep_ends_the_phase(void) {
    uint32_t size = 4 * LOFT_LAZY_FLOOR_WORDS, n = 3 * size / 4 / 16, r[64];
    loft_store_t *s = made(size, 1, 0);
    CHECK(n <= 64);
    for (uint32_t i = 0; i < n; i++) r[i] = claim(s, 15);
    for (uint32_t i = 0; i + 1 < n; i++) drop(s, r[i]);
    CHECK(s->dead_words >= LOFT_LAZY_FLOOR_WORDS && s->lazy);
    uint32_t big = claim(s, size / 2);
    SAME(s->size, size);
    CHECK(big < r[n - 1], "claimed at %u", big);
    CHECK(!s->lazy);
    SAME(s->dead_words, 0);
    uint32_t x = claim(s, 5), y = claim(s, 5);
    drop(s, x);
    drop(s, y);
    SAME(usage(s).mergeable_free_pairs, 0);
    gone(s);
}

static void a_large_block_is_tracked_at_its_delete_even_in_the_phase(void) {
    loft_store_t *s = made(512, 1, 1);
    uint32_t big = claim(s, 100);
    claim(s, 5);
    drop(s, big);
    CHECK(s->lazy);
    SAME(s->dead_words, 0);
    SAME(claim(s, 100), big);
    gone(s);
}

/* @C154: a claimed block's last word may never have been written, and no delete may ask it.  Each
 * claimed payload is marked out of bounds here, so under the address checker a delete that looks for
 * a footer in one stops the run. */
#if defined(__SANITIZE_ADDRESS__) && !defined(LOFT_POISON)
#include <sanitizer/asan_interface.h>
#define SHUT(s, r) __asan_poison_memory_region((s)->buf + (size_t) (r) * 8 + 8, (size_t) (head(s, r) - 1) * 8)
#define OPEN(s, r) __asan_unpoison_memory_region((s)->buf + (size_t) (r) * 8 + 8, (size_t) (head(s, r) - 1) * 8)
#else
#define SHUT(s, r) ((void) 0)
#define OPEN(s, r) ((void) 0)
#endif
static void a_delete_never_reads_an_unwritten_claim(void) {
    for (int mode = 0; mode < 4; mode++) {
        loft_store_t *s = made(160, mode & 1, mode >> 1);
        /* 5 words park, 40 are freed lazily, 80 exactly: each has a claimed block before it. */
        uint32_t first = claim(s, 5), second = claim(s, 5), mid = claim(s, 40), wide = claim(s, 80);
        SHUT(s, first);
        SHUT(s, mid);
        drop(s, second);
        drop(s, wide);
        OPEN(s, mid);
        SHUT(s, first);
        drop(s, mid);
        OPEN(s, first);
        drop(s, first);
        sound(s);
        gone(s);
        /* A claimed block ends the store, and a claim nothing fits asks what lies there. */
        s = made(64, mode & 1, mode >> 1);
        uint32_t whole = claim(s, 63);
        SHUT(s, whole);
        uint32_t next = claim(s, 20);
        SAME(next, 64);
        OPEN(s, whole);
        sound(s);
        gone(s);
    }
}

/* ---- the usage walk ---- */

static void high_water_mark_ends_at_the_last_claimed_block(void) {
    loft_store_t *s = made(64, 1, 1);
    claim(s, 5);
    uint32_t b = claim(s, 5), c = claim(s, 5);
    drop(s, c);
    drop(s, b);
    loft_usage u = usage(s);
    CHECK(u.walk_complete);
    SAME(u.live_end_words, b);
    SAME(u.claimed_words, 5);
    SAME(u.free_words, s->size - u.live_end_words);
    gone(s);
}

static void an_incomplete_walk_leaves_a_live_record_above_the_mark(void) {
    loft_store_t *s = made(64, 1, 1);
    claim(s, 5);
    uint32_t b = claim(s, 5), c = claim(s, 5);
    CHECK(usage(s).walk_complete);
    SAME(usage(s).live_end_words, c + 5);
    loft_st_set_i32(cx, s, b, 0, 0);
    loft_usage u = usage(s);
    CHECK(!u.walk_complete);
    SAME(u.live_end_words, b);
    CHECK(!loft_st_shrink_to(cx, s, 63), "a shrink on a mark that is only a lower bound");
    gone(s);
}

static void the_report_counts_a_parked_run_as_the_block_its_flush_leaves(void) {
    loft_store_t *s = made(256, 0, 1);
    uint32_t r[6];
    for (uint32_t i = 0; i < 6; i++) r[i] = claim(s, 3 + i % 3);
    claim(s, 9);
    for (int i = 1; i < 5; i++) drop(s, r[i]);
    SAME(s->parked_count, 4);
    loft_usage was = usage(s);
    SAME(was.mergeable_free_pairs, 0);
    loft_flush_parked(cx, s);
    loft_usage now = usage(s);
    SAME(was.free_count, now.free_count);
    SAME(was.free_words, now.free_words);
    SAME(was.largest_free_words, now.largest_free_words);
    SAME(now.mergeable_free_pairs, 0);
    gone(s);
}

/* ---- a fresh store and its tail ---- */

static void a_fresh_store_never_claims_its_wilderness(void) {
    loft_store_t *s = made(64, 1, 1);
    sound(s);
    SAME(s->claims.live, 0);
    SAME(head(s, LOFT_ST_PRIMARY), -63);
    SAME(s->wild, LOFT_WILDERNESS ? LOFT_ST_PRIMARY : 0);
    SAME(s->free_root, 0);
    gone(s);
}

static void bump_tail_claims_are_the_tree_paths_layout(void) {
    loft_store_t *s = made(64, 0, 0);
    uint32_t a = claim(s, 3), b = claim(s, 5), c = claim(s, 7), tail = c + 7;
    CHECK(a == 1 && b == 4 && c == 9, "%u %u %u", a, b, c);
    CHECK(head(s, a) == 3 && head(s, b) == 5 && head(s, c) == 7);
    CHECK(claimed(s, a) && claimed(s, b) && claimed(s, c));
    SAME(LOFT_WILDERNESS ? s->wild : s->free_root, tail);
    SAME(LOFT_WILDERNESS ? s->free_root : s->wild, 0);
    SAME(-head(s, tail), s->size - tail);
    /* `@FR-H-Exact`: a claim that leaves one word takes no more than it asked, and nothing tracks
     * that word. */
    uint32_t left = s->size - tail;
    SAME(claim(s, left - 1), tail);
    SAME(head(s, tail), left - 1);
    SAME(head(s, tail + left - 1), -1);
    SAME(s->free_root, 0);
    SAME(s->wild, 0);
    gone(s);
}

/* ---- the parked lists (`@FR-H-Park`) ---- */

static void a_parked_block_is_the_next_claim_of_its_size(void) {
    loft_store_t *s = made(256, 0, 1);
    uint32_t a = claim(s, 20), b = claim(s, 3), c = claim(s, 5);
    drop(s, b);
    CHECK(parked(s, b));
    SAME(head(s, b), -3);
    drop(s, a);
    SAME(head(s, a), -20);
    CHECK(in_tree(s, s->free_root, a));
    sound(s);
    SAME(claim(s, 3), b);
    CHECK(claimed(s, b) && claimed(s, c));
    SAME(s->parked_count, 0);
    gone(s);
}

static void a_flush_merges_parked_neighbours_into_one_block(void) {
    loft_store_t *s = made(256, 0, 1);
    uint32_t a = claim(s, 4), b = claim(s, 7), c = claim(s, 4), d = claim(s, 9);
    drop(s, c);
    drop(s, a);
    drop(s, b);
    sound(s);
    SAME(s->parked_count, 3);
    loft_flush_parked(cx, s);
    SAME(s->parked_count, 0);
    SAME(head(s, a), -15);
    CHECK(in_tree(s, s->free_root, a) && claimed(s, d));
    gone(s);
    /* A claim of a size no list holds flushes before it grows. */
    s = made(256, 0, 1);
    a = claim(s, 4);
    b = claim(s, 7);
    c = claim(s, 4);
    claim(s, s->size - 1 - 15 - 2);
    drop(s, b);
    drop(s, a);
    drop(s, c);
    SAME(claim(s, 15), a);
    SAME(s->size, 256);
    gone(s);
}

static void parking_keeps_every_live_record_and_its_bytes(void) {
    static uint32_t rec[800], tag[800];
    for (int lazy = 0; lazy < 2; lazy++) {
        for (uint32_t seed = 1; seed <= 24; seed++) {
            loft_store_t *s = made(256, lazy, 1);
            uint32_t n = 0;
            t_seed(seed);
            for (uint32_t step = 0; step < 800; step++) {
                uint32_t op = t_next(10), i;
                if (op < 5 || !n) {
                    uint32_t bound = t_next(4) == 0 ? 60 : 14;
                    i = n++;
                    rec[i] = claim(s, 1 + t_next(bound));
                    tag[i] = seed << 16 | step;
                } else if (op < 8) {
                    i = t_next(n);
                    drop(s, rec[i]);
                    n--;
                    rec[i] = rec[n];
                    tag[i] = tag[n];
                    i = n;
                } else {
                    i = t_next(n);
                    uint32_t was = (uint32_t) head(s, rec[i]);
                    rec[i] = loft_st_resize(cx, s, rec[i], was + 1 + t_next(8));
                    for (uint32_t w = 1; w < was; w++) SAME(loft_st_u32(cx, s, rec[i], w * 8), tag[i] ^ w);
                }
                if (i < n) for (uint32_t w = 1; w < (uint32_t) head(s, rec[i]); w++) loft_st_set_u32(cx, s, rec[i], w * 8, tag[i] ^ w);
                for (uint32_t k = 0; k < n; k++) {
                    CHECK(claimed(s, rec[k]), "seed %u step %u: %u", seed, step, rec[k]);
                    for (uint32_t w = 1; w < (uint32_t) head(s, rec[k]); w++) SAME(loft_st_u32(cx, s, rec[k], w * 8), tag[k] ^ w);
                }
                SAME(s->claims.live, n);
                sound(s);
            }
            gone(s);
        }
    }
}

/* ---- the scan (`@FR-H-ScanIndex`) ---- */

static int tree_fits(const loft_store_t *s, int32_t req) {
    uint32_t h = s->free_root;
    while (h && loft_fl_right(cx, s, h)) h = loft_fl_right(cx, s, h);
    return h && loft_fl_size(cx, s, h) >= req;
}

static void the_indexed_scan_takes_the_block_the_walk_takes(void) {
    static uint32_t live[800];
    uint32_t found = 0, free_tail = 0, claimed_tail = 0;
    for (uint32_t seed = 1; seed <= 24; seed++) {
        loft_store_t *s = made(64, 1, 0);
        uint32_t n = 0;
        t_seed(seed);
        for (int step = 0; step < 800; step++) {
            uint32_t op = t_next(10);
            if (op < 5 || !n) {
                uint32_t bound = t_next(4) == 0 ? 60 : 12, size = 1 + t_next(bound), p, l, wp, wl;
                int32_t c, wc;
                if (!tree_fits(s, (int32_t) size) && !(s->wild && loft_fl_size(cx, s, s->wild) >= (int32_t) size)
                    && loft_indexed_scan(cx, s, (int32_t) size, &p, &l, &c)) {
                    loft_walk_scan(cx, s, (int32_t) size, &wp, &wl, &wc);
                    if (p < s->size) {
                        SAME(p, wp);
                        found++;
                    } else {
                        CHECK(wp >= s->size, "the walk found %u", wp);
                        if (c < 0) {
                            SAME(l, wl);
                            SAME(c, wc);
                            free_tail++;
                        } else {
                            CHECK(wc >= 0, "the walk ends on a free tail");
                            claimed_tail++;
                        }
                    }
                }
                live[n++] = claim(s, size);
            } else if (op < 8) {
                uint32_t i = t_next(n);
                drop(s, live[i]);
                live[i] = live[--n];
            } else {
                uint32_t i = t_next(n);
                live[i] = loft_st_resize(cx, s, live[i], (uint32_t) head(s, live[i]) + 1 + t_next(8));
            }
        }
        gone(s);
    }
    CHECK(found > 50 && free_tail > 20 && claimed_tail > 0, "%u %u %u", found, free_tail, claimed_tail);
    /* A claimed tail is known from the claims: its last word may still spell the free block it was. */
    loft_store_t *s = made(64, 1, 1);
    uint32_t p, l, whole = claim(s, 63);
    int32_t c;
    CHECK(!s->wild && !s->free_root);
    loft_st_set_i32(cx, s, 63, 4, -63);
    CHECK(loft_indexed_scan(cx, s, 5, &p, &l, &c));
    CHECK(p == 64 && c > 0, "%u %d", p, c);
    loft_walk_scan(cx, s, 5, &p, &l, &c);
    CHECK(p == 64 && l == whole && c >= 0, "%u %u %d", p, l, c);
    gone(s);
}

/* ---- shrinking ---- */

static void shrink_to_the_mark_keeps_every_record(void) {
    loft_store_t *s = made(64, 1, 1);
    uint32_t a = claim(s, 5), b = claim(s, 5), c = claim(s, 5);
    loft_st_set_u32(cx, s, a, 8, 0x1111);
    loft_st_set_u32(cx, s, b, 8, 0x2222);
    drop(s, c);
    SAME(usage(s).live_end_words, c);
    CHECK(loft_st_shrink_to(cx, s, c));
    SAME(s->size, c);
    SAME(loft_st_u32(cx, s, a, 8), 0x1111);
    SAME(loft_st_u32(cx, s, b, 8), 0x2222);
    loft_usage u = usage(s);
    CHECK(u.walk_complete);
    SAME(u.claimed_words, 10);
    SAME(u.free_words, 0);
    sound(s);
    CHECK(claim(s, 4) >= c);
    SAME(loft_st_u32(cx, s, b, 8), 0x2222);
    gone(s);
}

static void shrink_to_above_the_mark_leaves_a_usable_free_tail(void) {
    loft_store_t *s = made(64, 1, 1);
    claim(s, 5);
    drop(s, claim(s, 5));
    uint32_t mark = usage(s).live_end_words;
    CHECK(loft_st_shrink_to(cx, s, mark + 4));
    SAME(s->size, mark + 4);
    loft_usage u = usage(s);
    CHECK(u.walk_complete);
    SAME(u.free_count, 1);
    SAME(u.free_words, 4);
    sound(s);
    SAME(claim(s, 3), mark);
    SAME(s->size, mark + 4);
    gone(s);
}

static void shrink_to_refuses_anything_that_would_cut_or_grow(void) {
    loft_store_t *s = made(64, 1, 1);
    claim(s, 5);
    uint32_t b = claim(s, 5);
    loft_st_set_u32(cx, s, b, 8, 0x2222);
    uint32_t mark = usage(s).live_end_words;
    CHECK(!loft_st_shrink_to(cx, s, mark - 1));
    CHECK(!loft_st_shrink_to(cx, s, 0));
    CHECK(!loft_st_shrink_to(cx, s, 64));
    CHECK(!loft_st_shrink_to(cx, s, 74));
    SAME(s->size, 64);
    SAME(loft_st_u32(cx, s, b, 8), 0x2222);
    s->read_only = 1;
    CHECK(!loft_st_shrink_to(cx, s, mark), "a locked store");
    gone(s);
}

static loft_store_t *fragmented(uint32_t *r) {
    loft_store_t *s = made(256, 0, 0);
    for (int i = 0; i < 21; i++) r[i] = claim(s, 5);
    for (int i = 0; i < 18; i += 3) { drop(s, r[i]); drop(s, r[i + 1]); }
    return s;
}

/* The end of the last record and an eighth: cut to the bare mark, the next claim grows the store by
 * seven thirds (loft#727). */
static void reclaim_tail_returns_the_tail_and_merges_the_interior(void) {
    uint32_t r[21];
    loft_store_t *s = fragmented(r);
    uint32_t mark = r[20] + 5, want = mark + mark / 8;
    SAME(usage(s).mergeable_free_pairs, 0);
    SAME(loft_st_reclaim_tail(cx, s), 256 - want);
    SAME(s->size, want);
    CHECK(usage(s).walk_complete);
    SAME(usage(s).mergeable_free_pairs, 0);
    sound(s);
    claim(s, 4);
    SAME(s->size, want);
    gone(s);
    s = fragmented(r);
    loft_coalesce_free(cx, s);
    SAME(loft_st_reclaim_tail(cx, s), 256 - want);
    gone(s);
}

static void reclaim_tail_reports_zero_when_there_is_no_tail(void) {
    loft_store_t *s = made(64, 1, 1);
    while (s->size == 64) claim(s, 5);
    CHECK(loft_st_shrink_to(cx, s, usage(s).live_end_words));
    uint32_t was = s->size;
    SAME(loft_st_reclaim_tail(cx, s), 0);
    SAME(s->size, was);
    gone(s);
}

/* ---- resizing and growing ---- */

static void resize_in_place_keeps_its_own_bytes(void) {
    loft_store_t *s = made(64, 0, 0);
    uint32_t a = claim(s, 4), b = claim(s, 16);
    claim(s, 5);
    for (uint32_t w = 1; w < 4; w++) loft_st_set_u32(cx, s, a, w * 8, 0x5000 + w);
    drop(s, b);
    SAME(loft_st_resize(cx, s, a, 12), a);
    SAME(head(s, a), 12);
    for (uint32_t w = 1; w < 4; w++) SAME(loft_st_u32(cx, s, a, w * 8), 0x5000 + w);
    sound(s);
    gone(s);
}

/* `@FR-H-TailGrow`: moved past its own old block, a doubling record would leave a hole at each step. */
static void a_tail_record_grows_where_it_is(void) {
    loft_store_t *s = made(16, 1, 1);
    claim(s, 3);
    uint32_t r = claim(s, 4);
    for (uint32_t w = 1; w < 4; w++) loft_st_set_u32(cx, s, r, w * 8, 0x7000 + w);
    for (uint32_t size = 8; size <= 4096; size *= 2) {
        SAME(loft_st_resize(cx, s, r, size), r);
        SAME(head(s, r), size);
        for (uint32_t w = 1; w < size / 2; w++) SAME(loft_st_u32(cx, s, r, w * 8), 0x7000 + w);
        for (uint32_t w = size / 2; w < size; w++) loft_st_set_u32(cx, s, r, w * 8, 0x7000 + w);
        loft_usage u = usage(s);
        CHECK(u.walk_complete && u.free_count <= 1, "%u free blocks at %u words", u.free_count, size);
    }
    CHECK(s->size < 4096 * 3, "%u words", s->size);
    gone(s);
}

static void past_the_limit(void) {
    loft_store_t *s = made(16, 1, 1);
    loft_resize_store(cx, s, (uint32_t) INT32_MAX + 1);
}
static void resize_store_exceeds_max_panics(void) { STOPS(past_the_limit, "store offset overflow"); }

/* ---- the foreign store (`@PLN174`) ---- */

static uint32_t t_released;
static void counted(void *bytes, size_t n) {
    (void) n;
    free(bytes);
    t_released++;
}

static uint32_t empty_root(loft_store_t *s) {
    uint32_t r = claim(s, 4);
    loft_st_set_u32(cx, s, r, 8, 0);
    return r;
}

static void a_cdylib_block_is_read_in_place_and_released_once_with_the_last_store(void) {
    uint8_t *bytes = (uint8_t *) malloc(40);
    for (int i = 0; i < 40; i++) bytes[i] = (uint8_t) (i * 7 + 3);
    size_t got;
    loft_fowner *o = (loft_fowner *) loft_tp_take(cx, LOFT_FOWNER_CAP, &got);
    o->refs = 1;
    o->bytes = bytes;
    o->n = 40;
    o->release = counted;
    loft_fspan sp = { bytes, 40, 1, o };
    loft_store_t *handle = made(8, 1, 1), *view = made(8, 1, 1);
    t_released = 0;
    loft_st_make_foreign(cx, handle, empty_root(handle), 8, sp);
    CHECK(loft_elem_base(cx, handle, LOFT_FOREIGN_REC) == bytes, "the bytes themselves");
    SAME(loft_u32(cx, handle, LOFT_FOREIGN_REC, 4), 40);
    loft_st_make_foreign(cx, view, empty_root(view), 8, loft_st_foreign_span(cx, handle, 10, 20));
    SAME(loft_u32(cx, view, LOFT_FOREIGN_REC, 4), 10);
    loft_st_release_foreign(cx, handle);
    SAME(t_released, 0);
    CHECK(!handle->read_only && !loft_st_is_foreign(cx, handle));
    SAME(*loft_at(cx, view, LOFT_FOREIGN_REC, 8 + 3), bytes[13]);
    loft_st_release_foreign(cx, view);
    SAME(t_released, 1);
    loft_st_release_foreign(cx, view);
    SAME(t_released, 1);
    gone(handle);
    gone(view);
}

/* ---- texts, and stores in their table ---- */

static loft_ref root_of(uint32_t nr, uint32_t words) {
    loft_store_t *s = &cx->stores[nr];
    s->lazy = 0;
    loft_ref r = { (uint16_t) nr, claim(s, words), 8, 0 };
    return r;
}

/* The value lies in the store it is written into, and the write grows — and so moves — that store.
 * The address checker, and a LOFT_POISON build, make a read of the buffer left behind loud. */
static void a_text_from_its_own_store_survives_the_claim_that_moves_it(void) {
    for (int how = 0; how < 3; how++) {
        loft_text want = { 0, 0, 0 };
        for (int i = 0; i < 40; i++) loft_push(cx, &want, "the quick brown fox jumps over the lazy dog ", 44);
        loft_ref r = root_of(loft_store_new(cx), 4);
        loft_store_t *s = &cx->stores[r.store_nr];
        loft_st_set_u32(cx, s, r.rec, 8, 0);
        loft_st_set_u32(cx, s, r.rec, 12, 0);
        loft_set_text(cx, r, 0, loft_view(cx, &want));
        claim(s, 5);
        CHECK(loft_st_shrink_to(cx, s, usage(s).live_end_words), "no room is left");
        uint32_t old = s->size;
        loft_str v = loft_get_text(cx, r, 0);
        size_t n = v.len;
        if (how == 2) { v.p += 4; v.len -= 4; }
        if (how) loft_refill_text(cx, r, 4, v);
        else loft_set_text(cx, r, 4, v);
        CHECK(s->size > old, "the claim grew the store");
        loft_str got = loft_get_text(cx, r, 4);
        SAME(got.len, how == 2 ? n - 4 : n);
        CHECK(!memcmp(got.p, want.p + (how == 2 ? 4 : 0), got.len), "case %d reads other bytes", how);
        loft_free_ref(cx, r);
        loft_text_free(cx, &want);
    }
}

/* `@FR-H-TextReplace`: a text that fits is written over the block its field holds; one that does not
 * gives that block back, so a field refilled a thousand times holds one block. */
static void a_refilled_text_keeps_one_block(void) {
    loft_ref r = root_of(loft_store_new(cx), 2);
    loft_store_t *s = &cx->stores[r.store_nr];
    loft_st_set_u32(cx, s, r.rec, 8, 0);
    uint32_t base = s->claims.live;
    loft_refill_text(cx, r, 0, loft_lit(cx, "abcd", 4));
    uint32_t first = loft_st_u32(cx, s, r.rec, 8);
    CHECK(first != 0);
    static const char *const fits[] = { "xy", "12345678", "" };
    for (int i = 0; i < 3; i++) {
        loft_refill_text(cx, r, 0, loft_lit(cx, fits[i], strlen(fits[i])));
        SAME(loft_st_u32(cx, s, r.rec, 8), first);
        SAME(loft_get_text(cx, r, 0).len, strlen(fits[i]));
    }
    for (int i = 0; i < 1000; i++) {
        const char *v = i % 3 ? "s" : "a much longer text than the others";
        loft_refill_text(cx, r, 0, loft_lit(cx, v, strlen(v)));
        loft_str got = loft_get_text(cx, r, 0);
        CHECK(got.len == strlen(v) && !memcmp(got.p, v, got.len));
        SAME(s->claims.live, base + 1);
    }
    sound(s);
    loft_free_ref(cx, r);
}

/* `@FR-H-SwapIn`, loft#2031: the parked blocks are content.  Left behind at an exchange, the set
 * named a live record of the received content, whose delete parked it twice, and a flush never ended. */
static void a_content_swap_carries_the_parked_blocks(void) {
    uint32_t na = loft_store_new(cx), nb = loft_store_new(cx);
    loft_ref a = root_of(na, 20), b = root_of(nb, 3);
    LOFT_SET_KNOWN(cx->stores[na], 7);
    LOFT_SET_KNOWN(cx->stores[nb], 7);
    uint32_t a2 = claim(&cx->stores[na], 3), a3 = claim(&cx->stores[na], 5);
    drop(&cx->stores[na], a2);
    CHECK(parked(&cx->stores[na], a2));
    CHECK(loft_swap_in(cx, 7, a, b, 1));
    loft_store_t *s = &cx->stores[nb];
    CHECK(parked(s, a2) && s->parked_count == 1 && claimed(s, a3));
    sound(s);
    SAME(claim(s, 3), a2);
    SAME(s->parked_count, 0);
    /* The giver is released, and the store made in its slot next parks nothing it does not hold. */
    CHECK(!cx->stores[na].live);
    SAME(loft_store_new(cx), na);
    s = &cx->stores[na];
    SAME(s->parked_count, 0);
    SAME(s->parked_set.live, 0);
    sound(s);
    loft_ref again = root_of(na, 3);
    loft_free_ref(cx, again);
    loft_free_ref(cx, b);
}

static void freed_sentinel_is_free(void) {
    loft_ref r = root_of(loft_store_new(cx), 90);
    loft_free_ref(cx, r);
    CHECK(!cx->stores[r.store_nr].live);
    SAME(loft_store_new(cx), r.store_nr);
    CHECK(cx->stores[r.store_nr].live);
    SAME(cx->stores[r.store_nr].claims.live, 0);
    sound(&cx->stores[r.store_nr]);
    loft_free_ref(cx, r);
}

static void freed_twice(void) {
    loft_ref r = root_of(loft_store_new(cx), 4);
    loft_free_ref(cx, r);
    loft_free_ref(cx, r);
}
static void a_store_freed_twice_stops_the_run(void) { STOPS(freed_twice, "a store was freed twice"); }

/* ---- the same layout, whatever holds a free block ---- */

static void layout(void) {
    static uint32_t live[600];
    for (uint32_t seed = 1; seed <= 24; seed++) {
        loft_store_t *s = made(64, 0, 0);
        uint32_t n = 0;
        t_seed(seed);
        for (int step = 0; step < 600; step++) {
            uint32_t op = t_next(10), i = 0;
            if (op < 5 || !n) {
                uint32_t bound = t_next(4) == 0 ? 60 : 12;
                i = n++;
                live[i] = claim(s, 1 + t_next(bound));
                printf("c%u", live[i]);
            } else if (op < 8) {
                i = t_next(n);
                drop(s, live[i]);
                live[i] = live[--n];
            } else {
                i = t_next(n);
                live[i] = loft_st_resize(cx, s, live[i], (uint32_t) head(s, live[i]) + 1 + t_next(8));
                printf("r%u", live[i]);
            }
            uint64_t h = 1469598103934665603u;
            for (uint32_t p = 1; p < s->size; p += (uint32_t) abs(head(s, p))) h = (h ^ (uint32_t) head(s, p)) * 1099511628211u;
            printf(" %u %016llx\n", s->size, (unsigned long long) h);
            sound(s);
            for (uint32_t k = 0; k < n; k++) CHECK(claimed(s, live[k]));
        }
        CHECK(s->size > 64, "seed %u never grew the store", seed);
        gone(s);
    }
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "layout")) { layout(); return 0; }
    RUN(a_cleared_claims_set_does_not_inherit_its_width);
    RUN(a_cleared_set_answers_exactly_as_a_zeroed_one_did);
    RUN(read_and_write_claim_no_alignment);
    RUN(the_last_word_of_a_store_is_still_readable);
    RUN(a_fake_footer_in_claimed_data_never_merges);
    RUN(a_backward_merge_leaves_a_parked_predecessor);
    RUN(an_exact_delete_leaves_a_lazily_freed_predecessor);
    RUN(a_backward_merge_leaves_a_one_word_predecessor);
    RUN(a_lazy_delete_merges_backward_into_a_lazy_predecessor);
    RUN(one_word_frees_still_fall_to_the_lazy_sweep);
    RUN(coalesce_free_merges_adjacent_and_reuses_space);
#if LOFT_WILDERNESS
    RUN(a_lazy_delete_is_untracked_and_the_claim_takes_the_tail);
#else
    RUN(a_lazy_free_block_beside_a_tree_is_claimed_at_its_position);
#endif
    RUN(below_the_floor_a_lazy_store_grows_rather_than_sweeps);
    RUN(at_the_growth_bound_one_sweep_ends_the_phase);
    RUN(a_large_block_is_tracked_at_its_delete_even_in_the_phase);
    RUN(a_delete_never_reads_an_unwritten_claim);
    RUN(high_water_mark_ends_at_the_last_claimed_block);
    RUN(an_incomplete_walk_leaves_a_live_record_above_the_mark);
    RUN(the_report_counts_a_parked_run_as_the_block_its_flush_leaves);
    RUN(a_fresh_store_never_claims_its_wilderness);
    RUN(bump_tail_claims_are_the_tree_paths_layout);
    RUN(a_parked_block_is_the_next_claim_of_its_size);
    RUN(a_flush_merges_parked_neighbours_into_one_block);
    RUN(parking_keeps_every_live_record_and_its_bytes);
    RUN(the_indexed_scan_takes_the_block_the_walk_takes);
    RUN(shrink_to_the_mark_keeps_every_record);
    RUN(shrink_to_above_the_mark_leaves_a_usable_free_tail);
    RUN(shrink_to_refuses_anything_that_would_cut_or_grow);
    RUN(reclaim_tail_returns_the_tail_and_merges_the_interior);
    RUN(reclaim_tail_reports_zero_when_there_is_no_tail);
    RUN(resize_in_place_keeps_its_own_bytes);
    RUN(a_tail_record_grows_where_it_is);
    RUN(resize_store_exceeds_max_panics);
    RUN(a_cdylib_block_is_read_in_place_and_released_once_with_the_last_store);
    RUN(a_text_from_its_own_store_survives_the_claim_that_moves_it);
    RUN(a_refilled_text_keeps_one_block);
    RUN(a_content_swap_carries_the_parked_blocks);
    RUN(freed_sentinel_is_free);
    RUN(a_store_freed_twice_stops_the_run);
    DONE();
}
