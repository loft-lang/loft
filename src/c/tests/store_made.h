/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * A store of its own for a test of the allocator, and what holds of it after every step. */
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

/* What holds of every store after every step: the blocks tile it, a free one is found by a claim, the tree is one, the wilderness is
 * a free block ending it and no tree node, and each parked block is on the list of its size. */
static void sound(const loft_store_t *s) {
    uint32_t pos = LOFT_ST_PRIMARY, n = 0;
    while (pos < s->size) {
        int32_t h = head(s, pos);
        CHECK(h != 0, "a block of no words at %u", pos);
        if (h < 0) SAME(loft_st_i32(cx, s, pos + (uint32_t) -h - 1, 4), h);
        if (-h >= LOFT_MIN_FREE_TREE && !s->lazy) {
            CHECK(pos == s->wild || parked(s, pos) || lazily(s, pos) || in_tree(s, s->free_root, pos), "no claim can find the free block at %u", pos);
        }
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
