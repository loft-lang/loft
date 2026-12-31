/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * How the collections lie in their store: a vector's room, an arena's chunks, a hash's inline table
 * and the radix tree under a spatial and a trie.  What they answer is asked in loft; this asks what
 * they hold, which only shows as memory, speed or a corrupt image. */
#include "check.h"

static loft_cx *const cx = &loft_main_cx;

static loft_store_t *store_of(loft_ref r) { return &cx->stores[r.store_nr]; }

/* A fresh store with one record of `words`, its fields zero. */
static loft_ref host(uint32_t words) {
    uint32_t nr = loft_store_new(cx);
    loft_ref r = { (uint16_t) nr, loft_st_claim(cx, &cx->stores[nr], words), 8, 0 };
    loft_zero_fill(cx, store_of(r), r.rec);
    return r;
}

/* ---- where a writer places an entry, and a reader finds it (`@FR-Col-Layouts`, loft#827) ----
 *
 * Each number here is one an image already written was filed by.  Where one changes, the token of its
 * collection (`LOFT_PL_HASH`, `LOFT_TRIE_TAG`) goes up in the same change, so that such an image is
 * refused or converted, and never read as something it is not. */

static void an_entry_is_placed_as_every_image_has_it(void) {
    /* The words of a table's head and of an arena's, and the flags that tell the layouts apart. */
    SAME(LOFT_H_LEN_FLD, 4); SAME(LOFT_H_SEED_FLD, 8); SAME(LOFT_H_STRIDE_FLD, 28); SAME(LOFT_H_BUCKET0, 32);
    SAME(LOFT_H_RESERVED, 4); SAME(LOFT_H_SLOT_BYTES, 4); SAME(LOFT_H_INLINE_LEN_FLD, 16);
    SAME(LOFT_AR_DIR_FLD, 16); SAME(LOFT_AR_NEXT_FLD, 20); SAME(LOFT_AR_FREE_FLD, 24);
    SAME(LOFT_H_SLOT_RECORD, 0x80000000u); SAME(LOFT_H_TAGGED, 0x80000000u); SAME(LOFT_H_INLINE, 0x40000000u);
    SAME(LOFT_H_DENSE, 0x20000000u); SAME(LOFT_H_NARROW, 0x10000000u); SAME(LOFT_H_STRIDE_MASK, 0xFFFFu);
    SAME(LOFT_H_TOMB, 0xFFFFFFFFu); SAME(LOFT_H_NARROW_MAX, 1u << 24); SAME(LOFT_H_COUNT_SHIFT, 16u);
    SAME(strcmp(LOFT_PL_HASH, "5"), 0);
    /* An inline table's entries, and a narrow bucket. */
    SAME(loft_h_ent0(cx, 16, 8), 160); SAME(loft_h_ent0(cx, 16, 4), 96);
    SAME(loft_h_inline_capacity(cx, 16), 8); SAME(loft_h_inline_pos(cx, 288, 3, 24), 336);
    SAME(loft_h_narrow_word(0xA1B2C3D4u, 7), 0xA1000007u);
    SAME(loft_h_bucket_seq(0xA1000007u, 1), 7); SAME(loft_h_bucket_seq(LOFT_H_TOMB, 1), LOFT_H_TOMB);
    /* An arena's entry, by its number alone. */
    SAME(LOFT_AR_BASE, 64); SAME(LOFT_AR_SLOT0, 8); SAME(LOFT_AR_DIR0, 8);
    static const uint32_t at[4][3] = { { 1, 0, 8 }, { 64, 0, 1016 }, { 65, 1, 8 }, { 193, 2, 8 } };
    for (int i = 0; i < 4; i++) {
        uint32_t k = 99, off = 99;
        loft_ar_locate(cx, at[i][0], 16, &k, &off);
        SAME(k, at[i][1]);
        SAME(off, at[i][2]);
    }
}

static uint64_t digest_of(loft_kv k, const loft_kv *more) {
    loft_sip h;
    loft_sip_seeded(cx, &h, 0x0123456789abcdefull);
    loft_sip_kv(cx, &h, k);
    if (more) loft_sip_kv(cx, &h, *more);
    return loft_sip_finish(cx, &h);
}
static void the_digest_of_a_key_is_the_one_images_have(void) {
    static const struct { int64_t key; uint64_t want; } whole[4] = {
        { 0, 17666971441118593204ull }, { 1, 1462129204271929792ull },
        { -1, 16094394784318215136ull }, { INT32_MAX, 3950772723845657195ull } };
    for (int i = 0; i < 4; i++) {
        CHECK(digest_of(loft_kv_int(cx, whole[i].key), 0) == whole[i].want, "the digest of %lld", (long long) whole[i].key);
        CHECK(loft_digest_i64(cx, 0x0123456789abcdefull, whole[i].key) == whole[i].want, "its short road for %lld", (long long) whole[i].key);
    }
    loft_kv name = loft_kv_text(cx, loft_lit(cx, "loft", 4)), x = loft_kv_text(cx, loft_lit(cx, "x", 1));
    CHECK(digest_of(name, 0) == 1729413894695066270ull, "the digest of a text");
    CHECK(digest_of(loft_kv_int(cx, 7), &x) != digest_of(loft_kv_int(cx, 7), 0), "a key of two parts is placed by both");
}

/* The digests over keys of every length and at every place in a word, folded into one number a kind.
 * The numbers are those of the reference SipHash-1-3 (Rust's `DefaultHasher`), over the same keys:
 * a new one here is a new image format, and no number to renew. */
static void fold(uint64_t *a, uint64_t x) { *a = ((*a << 5 | *a >> 59) ^ x) * 0x9e3779b97f4a7c15ull; }
static uint64_t digest_of_parts(uint64_t seed, const loft_kv *k, int n) {
    loft_sip h;
    loft_sip_seeded(cx, &h, seed);
    for (int i = 0; i < n; i++) loft_sip_kv(cx, &h, k[i]);
    return loft_sip_finish(cx, &h);
}
static loft_kv said(const char *t) { return loft_kv_text(cx, loft_lit(cx, t, (uint32_t) strlen(t))); }

static void whole_numbers_digest_as_the_reference_does(void) {
    static const uint64_t seeds[6] = { 0, 1, UINT64_MAX, 0x0123456789abcdefull, 0xdeadbeef, 42 };
    static const int64_t keys[12] = { 0, 1, -1, 2, -2, 127, 128, INT32_MAX, INT32_MIN, INT64_MAX, INT64_MIN, 0x00ff00ff00ff00ffll };
    uint64_t all = 0;
    for (int s = 0; s < 6; s++) for (int i = 0; i < 12; i++) {
        loft_kv k = loft_kv_int(cx, keys[i]);
        uint64_t d = digest_of_parts(seeds[s], &k, 1);
        CHECK(loft_digest_i64(cx, seeds[s], keys[i]) == d && loft_digest_ints(cx, seeds[s], &keys[i], 1) == d, "the short roads for %lld", (long long) keys[i]);
        fold(&all, d);
    }
    CHECK(all == 12271848113719506474ull, "whole numbers");
}

static void texts_digest_as_the_reference_does(void) {
    static const char *const words[18] = { "", "a", "ab", "abc", "abcd", "abcde", "abcdef", "abcdefg", "abcdefgh", "abcdefghi",
        "abcdefghijklmno", "abcdefghijklmnop", "abcdefghijklmnopq", "kerk", "kerkweg", "lonneker",
        "\xce\xa9\xe2\x89\x88\xc3\xa7\xe2\x88\x9a\xe2\x88\xab\xcb\x9c\xc2\xb5\xe2\x89\xa4\xe2\x89\xa5\xc3\xb7",
        "\xe6\x97\xa5\xe6\x9c\xac\xe8\xaa\x9e\xe3\x81\xae\xe3\x82\xad\xe3\x83\xbc" };
    static const uint64_t seeds[3] = { 0, 7, UINT64_MAX };
    uint64_t all = 0;
    for (int s = 0; s < 3; s++) for (int i = 0; i < 18; i++) {
        loft_kv k = said(words[i]);
        fold(&all, digest_of_parts(seeds[s], &k, 1));
    }
    CHECK(all == 11611850394650356914ull, "texts");
}

static void keys_of_several_parts_digest_as_the_reference_does(void) {
    static const char *const words[5] = { "", "a", "abcdefg", "abcdefgh", "abcdefghi" };
    static const int64_t whole[3] = { 0, -1, INT64_MAX };
    uint64_t all = 0;
    for (int a = 0; a < 5; a++) {
        for (int b = 0; b < 5; b++) {
            loft_kv k[2] = { said(words[a]), said(words[b]) };
            fold(&all, digest_of_parts(9, k, 2));
        }
        for (int i = 0; i < 3; i++) {
            loft_kv k[2] = { said(words[a]), loft_kv_int(cx, whole[i]) }, turned[2] = { k[1], k[0] };
            fold(&all, digest_of_parts(9, k, 2));
            fold(&all, digest_of_parts(9, turned, 2));
        }
    }
    loft_kv three[3] = { loft_kv_int(cx, 7), said("abcde"), loft_kv_int(cx, -9) };
    fold(&all, digest_of_parts(3, three, 3));
    CHECK(all == 13337131732509526471ull, "keys of several parts");
}

static void long_texts_digest_as_the_reference_does(void) {
    static const uint32_t len[16] = { 0, 1, 7, 8, 9, 15, 16, 17, 63, 64, 65, 127, 128, 129, 255, 256 };
    char t[256];
    for (int i = 0; i < 256; i++) t[i] = (char) ('a' + i % 26);
    uint64_t all = 0;
    for (int i = 0; i < 16; i++) {
        loft_kv k = loft_kv_text(cx, loft_lit(cx, t, len[i]));
        fold(&all, digest_of_parts(11, &k, 1));
    }
    CHECK(all == 5891602189926393214ull, "long texts");
}

static void bytes_digest_as_the_reference_does_wherever_they_are_cut(void) {
    uint8_t b[256];
    for (int i = 0; i < 256; i++) b[i] = (uint8_t) i;
    uint64_t all = 0;
    for (size_t n = 0; n <= 256; n++) {
        loft_sip h;
        loft_sip_init(cx, &h);
        loft_sip_write(cx, &h, b, n);
        fold(&all, loft_sip_finish(cx, &h));
    }
    for (size_t at = 0; at <= 32; at++) {
        loft_sip h;
        loft_sip_init(cx, &h);
        loft_sip_write(cx, &h, b, at);
        loft_sip_write(cx, &h, b + at, 64 - at);
        fold(&all, loft_sip_finish(cx, &h));
    }
    CHECK(all == 5148886887997202377ull, "bytes");
}

/* ---- vectors (`@FR-Col-Capacity`) ---- */

static uint32_t room(loft_ref v) {
    loft_store_t *s = store_of(v);
    return loft_rec_words(cx, s, loft_u32(cx, s, v.rec, v.pos));
}
static void push(loft_ref v, uint32_t size) {
    loft_ref e = loft_vec_append(cx, v, size);
    CHECK(e.rec != 0);
    memset(loft_at(cx, store_of(e), e.rec, e.pos), 1, size);
    loft_vec_finish(cx, v);
}

static void the_start_room_is_88_bytes_of_elements(void) {
    static const uint32_t want[][2] = { { 8, 12 }, { 200, 51 }, { 1, 12 } };
    for (int i = 0; i < 3; i++) {
        loft_ref v = host(2);
        push(v, want[i][0]);
        SAME(room(v), want[i][1]);
        loft_free_ref(cx, v);
    }
}

static void a_full_vector_grows_to_twice_what_it_needs(void) {
    loft_ref v = host(2);
    for (int i = 1; i <= 25; i++) {
        push(v, 8);
        SAME(room(v), i <= 11 ? 12 : i <= 24 ? 25 : 51);
        SAME(loft_vec_len(cx, v), i);
    }
    loft_free_ref(cx, v);
}

static void an_insert_takes_the_same_growth_step(void) {
    loft_ref v = host(2);
    for (int i = 1; i <= 12; i++) {
        loft_ref e = loft_vec_insert(cx, v, 8, 0);
        int64_t x = i;
        memcpy(loft_at(cx, store_of(e), e.rec, e.pos), &x, 8);
        SAME(room(v), i <= 11 ? 12 : 25);
        SAME(loft_vec_len(cx, v), i);
    }
    for (int i = 0; i < 12; i++) {
        loft_ref e = loft_vec_get(cx, v, 8, i);
        int64_t x;
        memcpy(&x, loft_at(cx, store_of(e), e.rec, e.pos), 8);
        SAME(x, 12 - i);
    }
    loft_free_ref(cx, v);
}

static void a_known_count_is_reserved_exactly(void) {
    static const uint32_t want[][2] = { { 3, 4 }, { 5, 6 }, { 9, 10 }, { 2, 10 } };
    loft_ref v = host(2);
    for (int i = 0; i < 4; i++) {
        loft_vec_reserve(cx, v, want[i][0], 8);
        SAME(room(v), want[i][1]);
        SAME(loft_vec_len(cx, v), 0);
    }
    loft_free_ref(cx, v);
}

/* The null reference, and a field that holds no vector: neither touches a store. */
static void mutators_on_null_are_safe_noops(void) {
    loft_ref none = loft_ref_null(cx);
    SAME(loft_vec_append(cx, none, 8).rec, 0);
    SAME(loft_vec_insert(cx, none, 8, 0).rec, 0);
    CHECK(!loft_vec_remove(cx, none, 8, 0));
    loft_vec_clear(cx, none);
    loft_vec_sort(cx, none, 8, 0, 0, 0);
    loft_vec_reverse(cx, none, 8);
    loft_vec_reserve(cx, none, 9, 8);
    SAME(loft_vec_len(cx, none), 0);
    static const int64_t at[] = { 0, 5, -1, INT64_MAX, INT64_MIN };
    for (int i = 0; i < 5; i++) SAME(loft_vec_get(cx, none, 8, at[i]).rec, 0);
}

static void an_extreme_index_names_no_element(void) {
    loft_ref v = host(2);
    for (int i = 0; i < 3; i++) push(v, 8);
    static const int64_t at[] = { INT64_MIN, INT64_MAX, INT64_MIN + 1, 4294967295LL, -4294967295LL, 4294967296LL, 3, -4 };
    for (int i = 0; i < 8; i++) SAME(loft_vec_get(cx, v, 8, at[i]).rec, 0);
    CHECK(loft_vec_get(cx, v, 8, 2).rec != 0 && loft_vec_get(cx, v, 8, -3).rec != 0);
    SAME(loft_vec_get(cx, v, 8, -3).pos, 8);
    loft_free_ref(cx, v);
}

/* ---- an arena's chunks ---- */

static void every_index_lands_in_exactly_one_slot(void) {
    uint32_t index = 1, k, off;
    for (uint32_t chunk = 0; chunk < 12; chunk++) {
        uint32_t slots = chunk < 7 ? 64u << chunk : 8192;
        SAME(loft_ar_chunk_slots(cx, chunk), slots);
        for (uint32_t at = 0; at < slots; at++, index++) {
            loft_ar_locate(cx, index, 24, &k, &off);
            if (k != chunk || off != LOFT_AR_SLOT0 + at * 24) CHECK(0, "entry %u: chunk %u offset %u", index, k, off);
        }
    }
}

static void chunk_starts_are_the_running_total(void) {
    uint32_t total = 0;
    for (uint32_t k = 0; k < 16; k++) {
        SAME(loft_ar_first_index_of(cx, k), total);
        total += loft_ar_chunk_slots(cx, k);
    }
}

static void slots_fit_inside_their_chunk(void) {
    static const uint32_t strides[] = { 8, 16, 24, 64 };
    for (int i = 0; i < 4; i++)
        for (uint32_t k = 0; k < 10; k++) {
            uint32_t chunk, off, last = loft_ar_first_index_of(cx, k + 1);
            loft_ar_locate(cx, last, strides[i], &chunk, &off);
            SAME(chunk, k);
            CHECK(off + strides[i] <= loft_ar_chunk_words(cx, k, strides[i]) * 8, "stride %u, chunk %u", strides[i], k);
            loft_ar_locate(cx, loft_ar_first_index_of(cx, k) + 1, strides[i], &chunk, &off);
            SAME(off, LOFT_AR_SLOT0);
        }
}

static uint32_t arena(loft_ref r) {
    uint32_t t = loft_st_claim(cx, store_of(r), 16);
    loft_zero_fill(cx, store_of(r), t);
    return t;
}

static void every_chunk_carries_the_owner(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    uint32_t t = arena(r), rec, off;
    for (int i = 1; i <= 500; i++) SAME(loft_ar_alloc_at(cx, s, t, 16, 77, &rec, &off), i);
    uint32_t dir = loft_u32(cx, s, t, LOFT_AR_DIR_FLD);
    for (uint32_t k = 0; k <= loft_ar_chunk_of(cx, 499); k++) {
        uint32_t c = loft_ar_chunk_rec(cx, s, dir, k);
        CHECK(c != 0, "chunk %u", k);
        SAME(loft_u32(cx, s, c, LOFT_AR_OWNER_FLD), 77);
    }
    loft_free_ref(cx, r);
}

static void a_freed_slot_is_reused_and_cleared(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    uint32_t t = arena(r), rec[4], off[4], again, at;
    for (uint32_t i = 1; i <= 3; i++) {
        SAME(loft_ar_alloc_at(cx, s, t, 24, 9, &rec[i], &off[i]), i);
        memset(loft_at(cx, s, rec[i], off[i]), 0x5A, 24);
    }
    loft_ar_free(cx, s, t, 2, 24);
    SAME(loft_ar_alloc_at(cx, s, t, 24, 9, &again, &at), 2);
    CHECK(again == rec[2] && at == off[2]);
    const uint8_t *b = (const uint8_t *) loft_at(cx, s, again, at);
    for (int i = 0; i < 24; i++) SAME(b[i], 0);
    SAME(*(const uint8_t *) loft_at(cx, s, rec[1], off[1]), 0x5A);
    SAME(*(const uint8_t *) loft_at(cx, s, rec[3], off[3]), 0x5A);
    SAME(loft_ar_alloc_at(cx, s, t, 24, 9, &again, &at), 4);
    loft_free_ref(cx, r);
}

static void appending_a_chunk_never_moves_an_existing_slot(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    uint32_t t = arena(r), rec[3000], off[3000];
    for (uint32_t i = 0; i < 3000; i++) {
        loft_ar_alloc_at(cx, s, t, 8, 1, &rec[i], &off[i]);
        loft_set_u32(cx, s, rec[i], off[i], i);
    }
    for (uint32_t i = 0; i < 3000; i++) {
        SAME(loft_u32(cx, s, rec[i], off[i]), i);
        SAME(loft_ar_index_of(cx, s, t, rec[i], off[i], 8), i + 1);
    }
    loft_free_ref(cx, r);
}

/* An image copies whole records, so a byte the table did not write would carry an old value out. */
static void a_new_inline_table_holds_no_byte_it_did_not_write(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    uint32_t old = loft_st_claim(cx, s, 400);
    (void) loft_st_claim(cx, s, 2);
    memset(loft_at(cx, s, old, 4), 0xEE, 400 * 8 - 4);
    loft_st_delete(cx, s, old);
    uint32_t t = loft_h_inline_create(cx, s, 16, 24, r.rec);
    CHECK(t >= old && t < old + 400, "the table lies where the old bytes were");
    for (uint32_t b = LOFT_H_RESERVED * 8; b < loft_rec_words(cx, s, t) * 8; b += 4)
        if (loft_u32(cx, s, t, b) != 0) CHECK(0, "byte %u holds %08x", b, loft_u32(cx, s, t, b));
    loft_free_ref(cx, r);
}

/* A hash that grew claims what one that never grew does: the table it left behind goes back (@PLN135).  With
 * entries in records of their own that is the holder, the table and a record per entry; with entries in the
 * table, the holder and the table. */
static uint32_t claims_after(int inline_table, int64_t n) {
    static const loft_key key[] = { { 1, 0, 0 } };
    loft_ref c = host(2);
    loft_store_t *s = store_of(c);
    if (inline_table) loft_set_u32(cx, s, c.rec, c.pos, loft_h_inline_create(cx, s, 16, 8, c.rec));
    for (int64_t i = 0; i < n; i++) {
        loft_ref e = { c.store_nr, loft_st_claim(cx, s, 2), 8, 0 };
        loft_zero_fill(cx, s, e.rec);
        memcpy(loft_at(cx, s, e.rec, 8), &i, 8);
        if (inline_table) loft_set_u32(cx, s, e.rec, 4, LOFT_H_STAGE_MARK);
        loft_h_add(cx, c, e, key, 1);
    }
    for (int64_t i = 0; i < n; i++) {
        loft_kv kv = loft_kv_int(cx, i);
        CHECK(loft_h_find(cx, c, key, &kv, 1).rec != 0, "key %d of %d is lost", (int) i, (int) n);
    }
    uint32_t live = s->claims.live;
    loft_free_ref(cx, c);
    return live;
}
static void a_hash_that_grew_gives_back_the_table_it_left(void) {
    SAME(claims_after(0, 6), 2 + 6);
    SAME(claims_after(0, 2000), 2 + 2000);
    SAME(claims_after(1, 6), 2);
    SAME(claims_after(1, 2000), 2);
}

/* ---- the radix tree ---- */

static const loft_key axis[] = { { 1, 0, 0 } }, plane[] = { { 1, 0, 0 }, { 1, 8, 0 } }, word[] = { { 6, 0, 0 } };

static uint32_t point(loft_store_t *s, int64_t x, int64_t y) {
    uint32_t r = loft_st_claim(cx, s, 3);
    memcpy(loft_at(cx, s, r, 8), &x, 8);
    memcpy(loft_at(cx, s, r, 16), &y, 8);
    return r;
}
static int64_t x_of(loft_store_t *s, uint32_t r) {
    int64_t x;
    memcpy(&x, loft_at(cx, s, r, 8), 8);
    return x;
}
static uint32_t probe_x(loft_store_t *s, uint32_t t, int64_t x) {
    loft_kv kv = loft_kv_int(cx, x);
    loft_rx_key p = loft_rx_probe(cx, axis, 1, 0, &kv, 1);
    return loft_rx_get(cx, s, t, &p);
}

/* The nodes below `c`, whose parent is `parent` and splits on `bit`; its records counted in *recs. */
static uint32_t below(loft_store_t *s, uint32_t t, int32_t c, uint32_t parent, int64_t bit, uint32_t *recs) {
    CHECK(c != 0, "node %u has an empty child", parent);
    if (LOFT_RX_REC(c)) {
        CHECK(loft_rec_words(cx, s, (uint32_t) c) > 0, "record %d is not claimed", c);
        ++*recs;
        return 0;
    }
    uint32_t n = LOFT_RX_NODE_ID(c);
    CHECK(n <= loft_u32(cx, s, t, LOFT_RX_NODES), "node %u was never made", n);
    SAME(loft_rx_node_parent(cx, s, t, n), parent);
    CHECK((int64_t) loft_rx_node_bit(cx, s, t, n) > bit, "node %u splits no later than its parent", n);
    bit = loft_rx_node_bit(cx, s, t, n);
    return 1 + below(s, t, loft_rx_child(cx, s, t, n, 0), n, bit, recs) + below(s, t, loft_rx_child(cx, s, t, n, 1), n, bit, recs);
}

/* One node fewer than records, each splitting later than its parent and naming it, every record
 * reached once and in key order. */
static void well_formed(loft_store_t *s, uint32_t t, const loft_key *keys, int nk, int text, uint32_t want) {
    uint32_t recs = 0, nodes, seen = 0, prev = 0, bit;
    int first;
    SAME(loft_rx_len(cx, s, t), want);
    if (want == 0) {
        SAME(loft_rx_top(cx, s, t), 0);
        return;
    }
    nodes = below(s, t, loft_rx_top(cx, s, t), 0, -1, &recs);
    SAME(recs, want);
    SAME(nodes, want - 1);
    loft_rx_iter it = loft_rx_straight(cx, s, t, 0);
    for (uint32_t r = it.rec; r != 0; r = loft_rx_step(cx, s, t, &it, 1)) {
        if (prev) {
            loft_rx_key a = loft_rx_rec_key(cx, s, keys, nk, text, prev), b = loft_rx_rec_key(cx, s, keys, nk, text, r);
            CHECK(loft_rx_first_diff(cx, &a, &b, &bit, &first) && !first, "record %u walks after %u", r, prev);
        }
        prev = r;
        seen++;
    }
    SAME(seen, want);
}

static void a_thousand_inserts_keep_the_tree_well_formed(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    uint32_t t = loft_rx_init(cx, s, 0);
    t_seed(1);
    well_formed(s, t, axis, 1, 0, 0);
    for (uint32_t i = 1; i <= 1000; i++) {
        t = loft_rx_insert(cx, s, t, point(s, (int64_t) t_next(UINT32_MAX) - 2000000000, 0), axis, 1, 0);
        well_formed(s, t, axis, 1, 0, i);
    }
    loft_free_ref(cx, r);
}

static void inserting_a_held_record_again_changes_nothing(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    uint32_t t = loft_rx_init(cx, s, 0), a = point(s, 5, 0), b = point(s, -9, 0);
    /* A tree of one record has no node to tell the two apart by. */
    t = loft_rx_insert(cx, s, t, a, axis, 1, 0);
    t = loft_rx_insert(cx, s, t, a, axis, 1, 0);
    well_formed(s, t, axis, 1, 0, 1);
    t = loft_rx_insert(cx, s, t, b, axis, 1, 0);
    t = loft_rx_insert(cx, s, t, a, axis, 1, 0);
    t = loft_rx_insert(cx, s, t, b, axis, 1, 0);
    well_formed(s, t, axis, 1, 0, 2);
    loft_free_ref(cx, r);
}

static void a_removed_node_is_the_next_one_made(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    uint32_t t = loft_rx_init(cx, s, 0), recs[64];
    t_seed(6);
    for (int i = 0; i < 64; i++) t = loft_rx_insert(cx, s, t, recs[i] = point(s, t_next(100000), 0), axis, 1, 0);
    uint32_t made = loft_u32(cx, s, t, LOFT_RX_NODES);
    for (int i = 0; i < 2000; i++) {
        uint32_t at = t_next(64);
        CHECK(loft_rx_remove(cx, s, t, recs[at], axis, 1, 0));
        CHECK(!loft_rx_remove(cx, s, t, recs[at], axis, 1, 0), "a record it does not hold");
        int64_t x = t_next(100000);
        memcpy(loft_at(cx, s, recs[at], 8), &x, 8);
        t = loft_rx_insert(cx, s, t, recs[at], axis, 1, 0);
        SAME(loft_u32(cx, s, t, LOFT_RX_NODES), made);
        SAME(probe_x(s, t, x) != 0, 1);
    }
    well_formed(s, t, axis, 1, 0, 64);
    loft_free_ref(cx, r);
}

/* The order is the key's, never the record number's: `ab` is below `abc` where its own number is the
 * larger, and records of one key lie together in number order. */
static void a_text_key_orders_before_its_extension_whatever_the_records(void) {
    loft_rx_key ab, abc;
    memset(&ab, 0, sizeof ab);
    ab.keys = word;
    ab.nk = ab.text = 1;
    abc = ab;
    ab.bytes = (const uint8_t *) "ab";
    ab.len = 2;
    ab.id = 0x70000001;
    abc.bytes = (const uint8_t *) "abc";
    abc.len = 3;
    abc.id = 0x70000002;
    loft_rx_text_bits(cx, &ab, 1);
    loft_rx_text_bits(cx, &abc, 1);
    uint32_t bit;
    int first;
    CHECK(loft_rx_first_diff(cx, &ab, &abc, &bit, &first) && first == 0, "`ab` comes first");
    CHECK(loft_rx_first_diff(cx, &abc, &ab, &bit, &first) && first == 1);
}

static void records_of_one_text_key_lie_together(void) {
    loft_ref r = host(2);
    loft_store_t *s = store_of(r);
    static const char *const texts[] = { "abc", "ab", "ab" };
    uint32_t t = loft_rx_init(cx, s, 0), recs[3];
    for (int i = 0; i < 3; i++) {
        recs[i] = loft_st_claim(cx, s, 2);
        loft_zero_fill(cx, s, recs[i]);
        loft_ref f = { r.store_nr, recs[i], 8, 0 };
        loft_set_text(cx, f, 0, loft_lit(cx, texts[i], strlen(texts[i])));
        t = loft_rx_insert(cx, s, t, recs[i], word, 1, 1);
    }
    well_formed(s, t, word, 1, 1, 3);
    uint32_t low = recs[1] < recs[2] ? recs[1] : recs[2], high = recs[1] ^ recs[2] ^ low;
    loft_rx_iter it = loft_rx_straight(cx, s, t, 0);
    SAME(it.rec, low);
    SAME(loft_rx_step(cx, s, t, &it, 1), high);
    SAME(loft_rx_step(cx, s, t, &it, 1), recs[0]);
    loft_kv kv = loft_kv_text(cx, loft_lit(cx, "ab", 2));
    loft_rx_key p = loft_rx_probe(cx, word, 1, 1, &kv, 1);
    SAME(loft_rx_get(cx, s, t, &p), low);
    loft_free_ref(cx, r);
}

/* Every point of a box has a key between those of its corners: a key never falls when an axis grows. */
static void the_spatial_key_grows_with_each_axis(void) {
    t_seed(3);
    for (int i = 0; i < 20000; i++) {
        uint64_t a[2] = { loft_rx_coord(cx, (int64_t) t_next(4000) - 2000), loft_rx_coord(cx, (int64_t) t_next(4000) - 2000) };
        uint64_t b[2] = { a[0], a[1] }, ca[2], cb[2];
        b[i & 1] += 1 + t_next(3000);
        loft_rx_morton(cx, 2, a, ca);
        loft_rx_morton(cx, 2, b, cb);
        CHECK(loft_rx_code_gt(cx, cb, ca, 2), "step %d", i);
    }
}

/* A box query jumps the stretches of the walk that lie outside it.  Two crowds stand at the far
 * corners of a wide box's key range: reading them would show as steps, which the budget of a walk
 * counts, so the box is asked of a tree whose stated length leaves no room for them. */
static void a_box_walk_skips_the_gaps(void) {
    loft_ref c = host(3);
    loft_store_t *s = store_of(c);
    uint32_t inside = 0, n;
    t_seed(11);
    for (int i = 0; i < 4000; i++) {
        /* A band along the lower edge and one far above it, the box between them nearly empty. */
        int64_t x = t_next(1024), y = i % 200 == 0 ? 500 + (int64_t) t_next(8) : (i & 1 ? (int64_t) t_next(300) : 700 + (int64_t) t_next(300));
        loft_rx_add(cx, c, point(s, x, y), plane, 2, 0);
        inside += y >= 490 && y <= 515;
    }
    int64_t from[] = { 0, 490 }, till[] = { 1023, 515 };
    uint32_t *recs = loft_rx_box(cx, c, plane, 2, from, till, 5000, &n);
    SAME(n, inside);
    CHECK(n >= 20);
    free(recs);
    /* The walk may take four steps more than the tree's stated length. */
    uint32_t t = loft_rx_tree(cx, c), real = loft_rx_len(cx, s, t);
    loft_set_u32(cx, s, t, LOFT_RX_LEN, 12 * n);
    recs = loft_rx_box(cx, c, plane, 2, from, till, 5000, &n);
    SAME(n, inside);
    free(recs);
    loft_set_u32(cx, s, t, LOFT_RX_LEN, real);
    loft_free_ref(cx, c);
}

static void records_at_one_point_are_all_kept(void) {
    loft_ref c = host(3);
    loft_store_t *s = store_of(c);
    static const int64_t at[][2] = { { 5, 7 }, { 1, 1 }, { 5, 7 }, { 9, 9 }, { 5, 7 } };
    uint32_t n, run = 0;
    for (int i = 0; i < 5; i++) loft_rx_add(cx, c, point(s, at[i][0], at[i][1]), plane, 2, 0);
    SAME(loft_rx_count(cx, c), 5);
    uint32_t *recs = loft_rx_records(cx, c, &n);
    SAME(n, 5);
    for (uint32_t i = 0; i < n; i++) run += x_of(s, recs[i]) == 5 && (i == 1 || i == 2 || i == 3);
    SAME(run, 3);
    free(recs);
    loft_free_ref(cx, c);
}

int main(void) {
    RUN(an_entry_is_placed_as_every_image_has_it);
    RUN(the_digest_of_a_key_is_the_one_images_have);
    RUN(whole_numbers_digest_as_the_reference_does);
    RUN(texts_digest_as_the_reference_does);
    RUN(keys_of_several_parts_digest_as_the_reference_does);
    RUN(long_texts_digest_as_the_reference_does);
    RUN(bytes_digest_as_the_reference_does_wherever_they_are_cut);
    RUN(the_start_room_is_88_bytes_of_elements);
    RUN(a_full_vector_grows_to_twice_what_it_needs);
    RUN(an_insert_takes_the_same_growth_step);
    RUN(a_known_count_is_reserved_exactly);
    RUN(mutators_on_null_are_safe_noops);
    RUN(an_extreme_index_names_no_element);
    RUN(every_index_lands_in_exactly_one_slot);
    RUN(chunk_starts_are_the_running_total);
    RUN(slots_fit_inside_their_chunk);
    RUN(every_chunk_carries_the_owner);
    RUN(a_freed_slot_is_reused_and_cleared);
    RUN(appending_a_chunk_never_moves_an_existing_slot);
    RUN(a_new_inline_table_holds_no_byte_it_did_not_write);
    RUN(a_hash_that_grew_gives_back_the_table_it_left);
    RUN(a_thousand_inserts_keep_the_tree_well_formed);
    RUN(inserting_a_held_record_again_changes_nothing);
    RUN(a_removed_node_is_the_next_one_made);
    RUN(a_text_key_orders_before_its_extension_whatever_the_records);
    RUN(records_of_one_text_key_lie_together);
    RUN(the_spatial_key_grows_with_each_axis);
    RUN(a_box_walk_skips_the_gaps);
    RUN(records_at_one_point_are_all_kept);
    DONE();
}
