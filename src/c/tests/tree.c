/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The tree under a spatial collection and a trie (loft_radix.h): its nodes laid out for paging, what a
 * query on an image reads of it (loft_paged.h), and what is left when it goes. */
#include "check.h"
#include "loft_io.h"
#include "loft_image.h"
#include "loft_paged.h"
#include "loft_radix_walk.h"
#include "loft_paged_load.h"

static loft_cx *const cx = &loft_main_cx;

/* ---- collections to work on ---- */

/* A point `{ x: integer, y: integer }` and a word `{ key: text }`, each a record of its own. */
static const loft_key POINT[2] = { { 1, 0, 0 }, { 1, 8, 0 } }, WORD[1] = { { 6, 0, 0 } };
static const loft_fld WORD_FIELDS[1] = { { 0, 0, 0, 0, 0, 0xFFFF } };
/* 0 a text, 1 a word, 2 a trie of words. */
static const loft_tdesc WORDS[3] = {
    { LOFT_T_TEXT, 4, 0xFFFF, 0, 0, 0, 1, 0, 0, 0, 0, 0 },
    { LOFT_T_STRUCT, 4, 0xFFFF, 1, WORD_FIELDS, 0, 1, 0, 0, 0, 0, 0 },
    { LOFT_T_TRIE, 4, 1, 0, 0, 0, 1, WORD, 1, 0, 0, 0 },
};

static loft_store_t *in(loft_ref c) { return &cx->stores[c.store_nr]; }
static loft_ref empty(void) {
    loft_ref c;
    c.store_nr = loft_store_new(cx);
    c.rec = loft_st_claim(cx, in(c), 2);
    c.pos = 8;
    loft_set_u32(cx, in(c), c.rec, 8, 0);
    return c;
}
static uint32_t add_point(loft_ref c, int64_t x, int64_t y) {
    uint32_t r = loft_st_claim(cx, in(c), 3);
    memcpy(loft_at(cx, in(c), r, 8), &x, 8);
    memcpy(loft_at(cx, in(c), r, 16), &y, 8);
    loft_rx_add(cx, c, r, POINT, 2, 0);
    return r;
}
static uint32_t add_word(loft_ref c, const char *w) {
    uint32_t n = (uint32_t) strlen(w), t = loft_st_claim(cx, in(c), 1 + (n + 7) / 8), r = loft_st_claim(cx, in(c), 2);
    loft_set_u32(cx, in(c), t, 4, n);
    memcpy(loft_at(cx, in(c), t, 8), w, n);
    loft_set_u32(cx, in(c), r, 8, t);
    loft_rx_add(cx, c, r, WORD, 1, 1);
    return r;
}
static uint32_t find_point(loft_ref c, int64_t x, int64_t y) {
    loft_kv k[2] = { loft_kv_int(cx, x), loft_kv_int(cx, y) };
    loft_ref e = loft_rx_find(cx, c, POINT, 2, 0, k, 2);
    return e.store_nr == 0xFFFF ? 0 : e.rec;
}
static uint32_t tree_of(loft_ref c) { return loft_u32(cx, in(c), c.rec, c.pos); }
static uint32_t header(loft_ref c, uint32_t at) { return loft_u32(cx, in(c), tree_of(c), at); }

typedef struct { int64_t x, y; uint32_t rec; } point;
static point pts[2000];
static loft_ref points(uint64_t seed, int n) {
    loft_ref c = empty();
    t_seed(seed);
    for (int i = 0; i < n; i++) {
        pts[i].x = (int64_t) t_next(1000000) - 500000;
        pts[i].y = (int64_t) t_next(1000000) - 500000;
        pts[i].rec = add_point(c, pts[i].x, pts[i].y);
    }
    return c;
}

/* ---- the nodes in paging order ---- */

static void a_layout_is_every_node_once(void) {
    loft_ref c = points(1, 2000);
    loft_store_t *s = in(c);
    uint32_t t = tree_of(c), nodes = header(c, LOFT_RX_NODES);
    uint32_t *out = (uint32_t *) malloc((nodes + 2) * 4), *seen = (uint32_t *) calloc(nodes + 2, 4);
    SAME(loft_rx_dfs(cx, s, t, out), 1999);
    for (uint32_t i = 0; i < 1999; i++) {
        CHECK(out[i] >= 1 && out[i] <= nodes, "node %u", out[i]);
        SAME(seen[out[i]]++, 0);
        /* A node comes after the one above it. */
        uint32_t up = loft_rx_node_parent(cx, s, t, out[i]);
        CHECK(up == 0 || seen[up], "node %u before its parent %u", out[i], up);
    }
    free(out);
    free(seen);
    loft_free_ref(cx, c);
}

static void a_relayout_keeps_every_answer(void) {
    loft_ref c = points(2, 2000);
    uint32_t n, m, t = tree_of(c), size = loft_rec_words(cx, in(c), t) * 8;
    uint32_t *before = loft_rx_records(cx, c, &n);
    uint8_t *was = (uint8_t *) malloc(size), *is = (uint8_t *) malloc(size);
    memcpy(was, loft_at(cx, in(c), t, 0), size);
    CHECK(loft_rx_relayout(cx, in(c), t), "a sound tree is laid out");
    SAME(tree_of(c), t);
    CHECK(memcmp(was, loft_at(cx, in(c), t, 0), size) != 0, "the nodes moved");
    SAME(header(c, LOFT_RX_LEN), 2000);
    SAME(header(c, LOFT_RX_NODES), 1999);
    SAME(header(c, LOFT_RX_FREE), 0);
    uint32_t *after = loft_rx_records(cx, c, &m);
    SAME(m, n);
    CHECK(memcmp(before, after, n * 4) == 0, "the walk's order");
    for (int i = 0; i < 2000; i++) SAME(find_point(c, pts[i].x, pts[i].y), pts[i].rec);
    /* The order is the tree's own: a second pass changes nothing. */
    memcpy(is, loft_at(cx, in(c), t, 0), size);
    CHECK(loft_rx_relayout(cx, in(c), t), "again");
    CHECK(memcmp(is, loft_at(cx, in(c), t, 0), size) == 0, "a second pass moved nodes");
    /* It grows on from there. */
    uint32_t more = add_point(c, 700000, 700000);
    SAME(find_point(c, 700000, 700000), more);
    free(before);
    free(after);
    free(was);
    free(is);
    loft_free_ref(cx, c);
}

static void a_relayout_gives_back_what_a_removal_freed(void) {
    loft_ref c = points(3, 500);
    for (int i = 0; i < 500; i += 2) CHECK(loft_rx_remove(cx, in(c), tree_of(c), pts[i].rec, POINT, 2, 0), "point %d", i);
    CHECK(header(c, LOFT_RX_NODES) > 249 && header(c, LOFT_RX_FREE) != 0, "the removals left holes");
    CHECK(loft_rx_relayout(cx, in(c), tree_of(c)), "laid out");
    SAME(header(c, LOFT_RX_NODES), 249);
    SAME(header(c, LOFT_RX_FREE), 0);
    for (int i = 0; i < 500; i++) SAME(find_point(c, pts[i].x, pts[i].y), i % 2 ? pts[i].rec : 0);
    loft_free_ref(cx, c);
}

/* ---- what goes with it ---- */

static void a_trie_goes_with_every_record_it_holds(void) {
    loft_ref c = empty();
    uint32_t live = in(c)->claims.live;
    char w[16];
    for (int i = 0; i < 300; i++) {
        snprintf(w, sizeof w, "w%d", i * 37 % 300);
        add_word(c, w);
    }
    SAME(loft_rx_count(cx, c), 300);
    SAME(in(c)->claims.live, live + 601);
    loft_remove_claims(cx, WORDS, 2, c);
    SAME(in(c)->claims.live, live);
    SAME(tree_of(c), 0);
    loft_free_ref(cx, c);
}

/* ---- what a query on an image reads ---- */

static char image[512];
static void written(loft_ref c) {
    const uint32_t sig = LOFT_ST_SIGNATURE;
    FILE *f = fopen(image, "wb");
    CHECK(f != 0, "%s", image);
    fwrite(&sig, 1, 4, f);
    fwrite(in(c)->buf + 4, 1, (size_t) in(c)->size * 8 - 4, f);
    fclose(f);
}
/* A reader of the image with pages of `psize` bytes, on the collection's tree. */
static uint32_t opened(loft_pg *r, loft_ref c, uint64_t psize) {
    char err[256];
    CHECK(loft_pg_open(cx, r, image, err, sizeof err), "%s", err);
    free(r->pages);
    r->psize = psize;
    r->npages = (r->size + psize - 1) / psize;
    r->pages = (uint8_t **) calloc((size_t) r->npages, sizeof(uint8_t *));
    return loft_pg_tree(cx, r, c.rec, c.pos);
}
static size_t box(loft_ref c, int64_t x, int64_t y, int64_t radius, size_t cap, uint64_t *requests) {
    loft_pg r;
    int64_t from[2] = { x - radius, y - radius }, till[2] = { x + radius, y + radius };
    uint64_t lo[LOFT_RX_MAX_AXES] = { 0, 0, 0 }, hi[LOFT_RX_MAX_AXES] = { 0, 0, 0 };
    uint32_t t = opened(&r, c, 512);
    loft_u32s found = loft_u32s_new(cx, 16);
    loft_rx_corners(cx, 2, from, till, lo, hi);
    loft_prx_box_walk(cx, &r, t, POINT, 2, lo, hi, cap, &found);
    for (size_t i = 0; i < found.n; i++) {
        int in_it = 0;
        for (int p = 0; p < 2000; p++)
            in_it |= pts[p].rec == found.p[i] && llabs(pts[p].x - x) <= radius && llabs(pts[p].y - y) <= radius;
        CHECK(in_it, "record %u is not in the box", found.p[i]);
    }
    *requests = r.requests;
    free(found.p);
    loft_pg_close(cx, &r);
    return found.n;
}
static void a_box_reads_a_small_part_of_its_image(void) {
    uint64_t whole, small, capped;
    loft_ref c = points(4, 2000);
    CHECK(loft_rx_relayout(cx, in(c), tree_of(c)), "laid out");
    written(c);
    SAME(box(c, 0, 0, 1000000, SIZE_MAX, &whole), 2000);
    CHECK(box(c, pts[7].x, pts[7].y, 25000, 8, &small) > 0, "the box holds the point it stands on");
    CHECK(small * 3 <= whole, "a small box asked %llu times, all of it %llu", (unsigned long long) small, (unsigned long long) whole);
    /* Across the middle the box's first and last point are the tree's far ends: the gap is jumped. */
    CHECK(box(c, 0, 0, 25000, SIZE_MAX, &small) > 0, "there is a point near the middle");
    CHECK(small * 3 <= whole, "across the middle it asked %llu times, all of it %llu", (unsigned long long) small, (unsigned long long) whole);
    /* A cap ends the walk, not only its answer. */
    SAME(box(c, 0, 0, 1000000, 4, &capped), 4);
    CHECK(capped * 4 <= whole, "four of all asked %llu times, all of it %llu", (unsigned long long) capped, (unsigned long long) whole);
    loft_free_ref(cx, c);
}

static uint32_t kerst;
static loft_ref words(void) {
    static const char *const start[12] = { "ke", "kera", "amst", "lo", "loft", "kerst", "de", "waal", "maas", "rijn", "delft", "z" };
    char w[40];
    loft_ref c = empty();
    t_seed(5);
    kerst = add_word(c, "kerst");
    for (int i = 0; i < 1700; i++) {
        snprintf(w, sizeof w, "%s%c%c%d", start[i % 12], 'a' + t_next(26), 'a' + t_next(26), i);
        add_word(c, w);
    }
    CHECK(loft_rx_relayout(cx, in(c), tree_of(c)), "laid out");
    written(c);
    return c;
}
static loft_u32s starting(loft_pg *r, uint32_t t, const char *pre, size_t cap) {
    loft_u32s found = loft_u32s_new(cx, 16);
    loft_prx_prefix_walk(cx, r, t, WORD, loft_lit(cx, pre, strlen(pre)), cap, &found);
    return found;
}
static void a_word_and_a_prefix_read_a_small_part_of_the_image(void) {
    static const char *const ask[4] = { "ke", "amst", "lo", "kerst" };
    loft_pg r;
    loft_ref c = words();
    loft_u32s found = starting(&r, opened(&r, c, 512), "", SIZE_MAX);
    uint64_t whole = r.requests;
    SAME(found.n, 1701);
    free(found.p);
    loft_pg_close(cx, &r);
    opened(&r, c, 512);
    SAME(loft_pg_trie_find(cx, &r, c.rec, c.pos, loft_lit(cx, "kerst", 5), WORD), kerst);
    CHECK(r.requests * 20 < whole, "one word asked %llu times, all of them %llu", (unsigned long long) r.requests, (unsigned long long) whole);
    loft_pg_close(cx, &r);
    for (int i = 0; i < 4; i++) {
        found = starting(&r, opened(&r, c, 512), ask[i], 20);
        SAME(found.n, 20);
        CHECK(r.requests * 5 < whole, "`%s` asked %llu times, all of them %llu", ask[i], (unsigned long long) r.requests, (unsigned long long) whole);
        free(found.p);
        loft_pg_close(cx, &r);
    }
    /* A run shorter than its cap ends where the words stop starting so. */
    found = starting(&r, opened(&r, c, 512), "kerstq", 20);
    CHECK(found.n > 0 && found.n < 20, "%zu words", found.n);
    CHECK(r.requests * 5 < whole, "a short run asked %llu times, all of them %llu", (unsigned long long) r.requests, (unsigned long long) whole);
    free(found.p);
    loft_pg_close(cx, &r);
    loft_free_ref(cx, c);
}

static void a_capped_prefix_stops_at_its_cap(void) {
    loft_pg some, all;
    loft_ref c = words();
    loft_u32s few = starting(&some, opened(&some, c, 64), "ke", 4), run = starting(&all, opened(&all, c, 64), "ke", SIZE_MAX);
    SAME(few.n, 4);
    CHECK(run.n > 40, "a long run: %zu", run.n);
    CHECK(memcmp(few.p, run.p, 16) == 0, "the same first four");
    CHECK(some.requests * 4 < all.requests, "%llu capped, %llu not", (unsigned long long) some.requests, (unsigned long long) all.requests);
    free(few.p);
    free(run.p);
    loft_pg_close(cx, &some);
    loft_pg_close(cx, &all);
    loft_free_ref(cx, c);
}

/* An image is a file: a child that names its own parent makes a walk end, not spin. */
static void a_circle_in_an_image_ends_the_walk(void) {
    loft_pg r;
    loft_ref c = words();
    int32_t itself = -1;
    FILE *f = fopen(image, "r+b");
    CHECK(f != 0, "%s", image);
    fseek(f, (long) tree_of(c) * 8 + (long) loft_rx_child_off(cx, 1, 0), SEEK_SET);
    fwrite(&itself, 1, 4, f);
    fclose(f);
    opened(&r, c, 4096);
    uint32_t one = loft_pg_trie_find(cx, &r, c.rec, c.pos, loft_lit(cx, "kera", 4), WORD);
    loft_u32s run = starting(&r, loft_pg_tree(cx, &r, c.rec, c.pos), "ke", SIZE_MAX);
    CHECK(one == 0 && run.n <= 1, "%u and a run of %zu", one, run.n);
    free(run.p);
    loft_pg_close(cx, &r);
    loft_free_ref(cx, c);
}

/* A run of pages that are not there yet is one request; one that is there splits it in two. */
static void absent_pages_beside_each_other_are_one_request(void) {
    loft_pg r;
    uint8_t want[1000], got[1000];
    const uint32_t sig = LOFT_ST_SIGNATURE;
    loft_ref none = loft_ref_null(cx);
    FILE *f = fopen(image, "wb");
    CHECK(f != 0, "%s", image);
    for (int i = 0; i < 1000; i++) want[i] = (uint8_t) (i * 7);
    memcpy(want, &sig, 4);
    fwrite(want, 1, sizeof want, f);
    fclose(f);
    none.rec = 0;
    opened(&r, none, 16);
    uint64_t at = r.requests, held = 0;
    for (uint64_t p = 0; p < r.npages; p++) held += r.pages[p] != 0;
    loft_pg_read(cx, &r, 320, got, 160);
    SAME(r.requests, at + 1);
    CHECK(memcmp(got, want + 320, 160) == 0, "the bytes");
    loft_pg_read(cx, &r, 320, got, 160);
    SAME(r.requests, at + 1);
    /* Pages 40..60 with page 50 there: two. */
    loft_pg_read(cx, &r, 800, got, 1);
    SAME(r.requests, at + 2);
    loft_pg_read(cx, &r, 640, got, 320);
    SAME(r.requests, at + 4);
    CHECK(memcmp(got, want + 640, 320) == 0, "the bytes around it");
    /* Past the end is zero, and nothing is asked for it. */
    loft_pg_read(cx, &r, 992, got, 64);
    CHECK(memcmp(got, want + 992, 8) == 0, "the last bytes");
    for (int i = 8; i < 64; i++) SAME(got[i], 0);
    SAME(r.requests, at + 5);
    CHECK(held <= 2, "%llu pages at the start", (unsigned long long) held);
    loft_pg_close(cx, &r);
}

int main(void) {
    const char *tmp = getenv("TMPDIR");
    snprintf(image, sizeof image, "%s/loft_tree_%ld.store", tmp && *tmp ? tmp : "/tmp", (long) getpid());
    RUN(a_layout_is_every_node_once);
    RUN(a_relayout_keeps_every_answer);
    RUN(a_relayout_gives_back_what_a_removal_freed);
    RUN(a_trie_goes_with_every_record_it_holds);
    RUN(a_box_reads_a_small_part_of_its_image);
    RUN(a_word_and_a_prefix_read_a_small_part_of_the_image);
    RUN(a_capped_prefix_stops_at_its_cap);
    RUN(a_circle_in_an_image_ends_the_walk);
    RUN(absent_pages_beside_each_other_are_one_request);
    remove(image);
    DONE();
}
