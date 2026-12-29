/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Differential reverse-stepping for the C runtime shim (@PLN254 Part 13.11a).
 *
 * How program stores and debugger stores are told apart:
 *   - Every store slot `nr` in `loft_main_cx.stores` carries a `loft_crt_subject_store[nr]` tag.
 *   - `loft_crt_subject_on` is 1 ONLY while creating or running the debugged `Session.s`
 *     (`open_source`, `lil_debug::go`, and user `edit` / `revert` writes) and 0 while compiling,
 *     evaluating read-only breakpoint conditions / tracepoints / `ask` expressions, or running
 *     the debugger's own data (`Engine`, `Adapter`, `Session`, `breaks`, `watches`, `asked`).
 *   - Any slot `nr` currently shadowed or referenced by any moment in the reverse ring has
 *     `loft_crt_rev_reserved[nr] = 1`, and `LOFT_STORE_SKIP(nr)` keeps non-subject allocations
 *     out of reserved slots so stepping back never collides with a store the debugger allocated
 *     at a stop.
 *
 * What the C runtime holds for the debugged program outside `s->buf`:
 *   1. Per-subject-store `loft_store_t` metadata (`size`, `live`, `known`, `pinned`, `read_only`,
 *      `serial`, `claims`, `referenced`, `removed`, `lazy_free`, `parked_set`, `released_root`,
 *      `parked_heads`, `parked_count`, `claimed_end`, `free_root`, `wild`, `dead_words`,
 *      `needs_coalesce`, `lazy`, `defined`, `no_park`, `placed`, `frame_holds`, `orphaned`,
 *      `legacy_nul`, `hgen`, `alloc_pc`, `store_perrs`).
 *   2. Store-table counters (`stores_allocated`, `hint`, `hgen_next`, `strict_floor`,
 *      `jv_sentinel`, `jv_sentinel_made`, `loft_crt_cur_pc`, `loft_crt_test_faulted`, `fail_msg`).
 *   3. Owned stack & coroutine C heap text buffers (`loft_crt_tt_buf` local `loft_text` slots and
 *      `loft_crt_own_str_buf` `stack_str_own` / `set_slot_arg` argument copies).
 *   4. Active vector/slice walks (`cx->walks`, `nwalks`, `nlive_walks`, `walk_depth`).
 *   5. Generator cursor slots (`cx->gens`, `ngens`, `active_gen_uid`, `next_gen_uid`, `gen_noted`).
 *   6. Keyed-iteration live scratches (`cx->scratches`, `nscratches`), inline-hash `h_filed`,
 *      index `bt_hints`, and `json_errors()` (`cx->jerr`, `jerr_n`). */
#ifndef LOFT_CRT_REVERSE_H
#define LOFT_CRT_REVERSE_H

#include "loft_diff256.h"

#define LOFT_REV_DEFAULT_BYTES ((size_t) 64 << 20)
#define LOFT_REV_TT_ID_BIT     0x80000000u

/* ── Owned text-argument copy ledger (`stack_str_own` / `set_slot_arg`) ── */
typedef struct loft_crt_own_str {
    char *p;
    size_t len;
    int64_t store;
    int64_t at;
    uint8_t is_arg_slot;
} loft_crt_own_str;

static loft_crt_own_str *loft_crt_own_strs = 0;
static size_t loft_crt_own_strs_n = 0;
static size_t loft_crt_own_strs_cap = 0;

static void loft_crt_own_str_add(char *p, size_t len, int64_t store, int64_t at, uint8_t is_arg_slot) {
    if (!p) return;
    if (is_arg_slot) {
        for (size_t i = 0; i < loft_crt_own_strs_n; i++) {
            if (loft_crt_own_strs[i].is_arg_slot && loft_crt_own_strs[i].store == store
                && loft_crt_own_strs[i].at == at) {
                /* `set_slot_arg` overwrote an existing argument slot without `slot_arg_free`. */
                free(loft_crt_own_strs[i].p);
                loft_crt_own_strs[i].p = p;
                loft_crt_own_strs[i].len = len;
                return;
            }
        }
    }
    if (loft_crt_own_strs_n == loft_crt_own_strs_cap) {
        size_t cap = loft_crt_own_strs_cap ? loft_crt_own_strs_cap * 2 : 16;
        loft_crt_own_strs = (loft_crt_own_str *) loft_diff_oom(
            realloc(loft_crt_own_strs, cap * sizeof *loft_crt_own_strs));
        loft_crt_own_strs_cap = cap;
    }
    loft_crt_own_str *e = &loft_crt_own_strs[loft_crt_own_strs_n++];
    e->p = p;
    e->len = len;
    e->store = store;
    e->at = at;
    e->is_arg_slot = is_arg_slot;
}

static void loft_crt_own_str_remove(const char *p) {
    if (!p) return;
    for (size_t i = loft_crt_own_strs_n; i > 0; i--) {
        if (loft_crt_own_strs[i - 1].p == p) {
            loft_crt_own_strs[i - 1] = loft_crt_own_strs[--loft_crt_own_strs_n];
            return;
        }
    }
}

/* ── Per-store metadata snapshot ── */
typedef struct loft_rev_bits {
    uint64_t *bits;
    uint32_t nwords;
    uint32_t live;
} loft_rev_bits;

typedef struct loft_rev_perrs {
    loft_text *e;
    size_t n;
    uint16_t tp;
} loft_rev_perrs;

typedef struct loft_rev_store_meta {
    uint8_t valid;
    uint32_t size;
    uint16_t known;
    uint8_t pinned;
    uint8_t read_only;
    uint64_t serial;
    loft_rev_bits claims, referenced, removed, lazy_free, parked_set;
    uint8_t released_root;
    uint32_t parked_heads[LOFT_PARK_MAX_WORDS + 1];
    uint32_t parked_count;
    uint32_t claimed_end, free_root, wild, dead_words;
    uint8_t needs_coalesce, lazy, defined, no_park;
    uint32_t *placed;
    uint32_t nplaced;
    uint32_t frame_holds;
    uint8_t orphaned, legacy_nul;
    uint64_t hgen;
    uint32_t alloc_pc;
    uintptr_t buf_addr;
    loft_rev_perrs perrs;
} loft_rev_store_meta;

static void loft_rev_bits_save(loft_rev_bits *dst, const loft_bits *src) {
    dst->nwords = src->nwords;
    dst->live = src->live;
    if (src->nwords > 0) {
        dst->bits = (uint64_t *) loft_diff_oom(malloc((size_t) src->nwords * 8));
        memcpy(dst->bits, src->bits, (size_t) src->nwords * 8);
    } else {
        dst->bits = 0;
    }
}

static void loft_rev_bits_restore(loft_bits *dst, const loft_rev_bits *src) {
    if (src->nwords > dst->cap) {
        dst->bits = (uint64_t *) loft_diff_oom(realloc(dst->bits, (size_t) src->nwords * 8));
        dst->cap = src->nwords;
    }
    if (src->nwords > 0) memcpy(dst->bits, src->bits, (size_t) src->nwords * 8);
    dst->nwords = src->nwords;
    dst->live = src->live;
}

static int loft_rev_bits_eq(const loft_bits *a, const loft_rev_bits *b) {
    if (a->live != b->live || a->nwords != b->nwords) return 0;
    if (a->nwords == 0) return 1;
    return memcmp(a->bits, b->bits, (size_t) a->nwords * 8) == 0;
}

static void loft_rev_bits_free(loft_rev_bits *b) {
    free(b->bits);
    b->bits = 0;
    b->nwords = 0;
    b->live = 0;
}

static size_t loft_rev_bits_bytes(const loft_rev_bits *b) {
    return (size_t) b->nwords * 8;
}

static void loft_rev_text_clone(loft_cx *cx, loft_text *dst, const loft_text *src) {
    memset(dst, 0, sizeof *dst);
    if (loft_text_is_null(cx, src)) {
        loft_text_set_null(cx, dst);
    } else if (src->len > 0) {
        loft_text_set(cx, dst, loft_lit(cx, src->p, src->len));
    }
}

static void loft_rev_meta_free(loft_cx *cx, loft_rev_store_meta *m) {
    if (!m->valid) return;
    loft_rev_bits_free(&m->claims);
    loft_rev_bits_free(&m->referenced);
    loft_rev_bits_free(&m->removed);
    loft_rev_bits_free(&m->lazy_free);
    loft_rev_bits_free(&m->parked_set);
    free(m->placed);
    for (size_t i = 0; i < m->perrs.n; i++) loft_text_free(cx, &m->perrs.e[i]);
    free(m->perrs.e);
    memset(m, 0, sizeof *m);
}

static void loft_rev_meta_capture(loft_cx *cx, uint32_t nr, loft_rev_store_meta *m) {
    const loft_store_t *s = &cx->stores[nr];
    loft_rev_meta_free(cx, m);
    m->valid = 1;
    m->size = s->size;
    m->known = s->known;
    m->pinned = s->pinned;
    m->read_only = s->read_only;
    m->serial = s->serial;
    loft_rev_bits_save(&m->claims, &s->claims);
    loft_rev_bits_save(&m->referenced, &s->referenced);
    loft_rev_bits_save(&m->removed, &s->removed);
    loft_rev_bits_save(&m->lazy_free, &s->lazy_free);
    loft_rev_bits_save(&m->parked_set, &s->parked_set);
    m->released_root = s->released_root;
    memcpy(m->parked_heads, s->parked_heads, sizeof m->parked_heads);
    m->parked_count = s->parked_count;
    m->claimed_end = s->claimed_end;
    m->free_root = s->free_root;
    m->wild = s->wild;
    m->dead_words = s->dead_words;
    m->needs_coalesce = s->needs_coalesce;
    m->lazy = s->lazy;
    m->defined = s->defined;
    m->no_park = s->no_park;
    m->nplaced = s->nplaced;
    if (s->nplaced > 0) {
        m->placed = (uint32_t *) loft_diff_oom(malloc((size_t) s->nplaced * 4));
        memcpy(m->placed, s->placed, (size_t) s->nplaced * 4);
    }
    m->frame_holds = s->frame_holds;
    m->orphaned = s->orphaned;
    m->legacy_nul = s->legacy_nul;
    m->hgen = s->hgen;
    m->alloc_pc = nr < loft_crt_alloc_pc_cap ? loft_crt_alloc_pc[nr] : 0;
    m->buf_addr = (uintptr_t) s->buf;
    if (nr < cx->store_nperrs && cx->store_perrs[nr].n > 0) {
        const loft_perrs *pe = &cx->store_perrs[nr];
        m->perrs.n = pe->n;
        m->perrs.tp = pe->tp;
        m->perrs.e = (loft_text *) loft_diff_oom(calloc(pe->n, sizeof(loft_text)));
        for (size_t i = 0; i < pe->n; i++) loft_rev_text_clone(cx, &m->perrs.e[i], &pe->e[i]);
    } else if (nr < cx->store_nperrs) {
        m->perrs.tp = cx->store_perrs[nr].tp;
    }
}

static int loft_rev_meta_eq(const loft_cx *cx, uint32_t nr, const loft_rev_store_meta *m) {
    const loft_store_t *s = &cx->stores[nr];
    if (!m->valid) return 0;
    if (s->size != m->size || s->known != m->known || s->pinned != m->pinned
        || s->read_only != m->read_only || s->serial != m->serial
        || s->released_root != m->released_root || s->parked_count != m->parked_count
        || s->claimed_end != m->claimed_end || s->free_root != m->free_root
        || s->wild != m->wild || s->dead_words != m->dead_words
        || s->needs_coalesce != m->needs_coalesce || s->lazy != m->lazy
        || s->defined != m->defined || s->no_park != m->no_park
        || s->nplaced != m->nplaced || s->frame_holds != m->frame_holds
        || s->orphaned != m->orphaned || s->legacy_nul != m->legacy_nul
        || s->hgen != m->hgen || (uintptr_t) s->buf != m->buf_addr) return 0;
    if (memcmp(s->parked_heads, m->parked_heads, sizeof m->parked_heads) != 0) return 0;
    if (s->nplaced > 0 && memcmp(s->placed, m->placed, (size_t) s->nplaced * 4) != 0) return 0;
    if (!loft_rev_bits_eq(&s->claims, &m->claims)
        || !loft_rev_bits_eq(&s->referenced, &m->referenced)
        || !loft_rev_bits_eq(&s->removed, &m->removed)
        || !loft_rev_bits_eq(&s->lazy_free, &m->lazy_free)
        || !loft_rev_bits_eq(&s->parked_set, &m->parked_set)) return 0;
    size_t pn = nr < cx->store_nperrs ? cx->store_perrs[nr].n : 0;
    if (pn != m->perrs.n) return 0;
    return pn == 0;
}

static void loft_rev_meta_apply(loft_cx *cx, uint32_t nr, const loft_rev_store_meta *m) {
    loft_store_t *s = &cx->stores[nr];
    if (s->size != m->size || !s->buf) {
        loft_heap_moved(cx, s, s->buf ? s->size : 0, m->size);
        s->buf = (uint8_t *) loft_diff_oom(realloc(s->buf, (size_t) m->size * 8));
        s->size = m->size;
    }
    s->live = 1;
    s->known = m->known;
    s->pinned = m->pinned;
    s->read_only = m->read_only;
    s->serial = m->serial;
    loft_rev_bits_restore(&s->claims, &m->claims);
    loft_rev_bits_restore(&s->referenced, &m->referenced);
    loft_rev_bits_restore(&s->removed, &m->removed);
    loft_rev_bits_restore(&s->lazy_free, &m->lazy_free);
    loft_rev_bits_restore(&s->parked_set, &m->parked_set);
    s->released_root = m->released_root;
    memcpy(s->parked_heads, m->parked_heads, sizeof m->parked_heads);
    s->parked_count = m->parked_count;
    s->claimed_end = m->claimed_end;
    s->free_root = m->free_root;
    s->wild = m->wild;
    s->dead_words = m->dead_words;
    s->needs_coalesce = m->needs_coalesce;
    s->lazy = m->lazy;
    s->defined = m->defined;
    s->no_park = m->no_park;
    if (m->nplaced > s->placed_cap) {
        s->placed = (uint32_t *) loft_diff_oom(realloc(s->placed, (size_t) m->nplaced * 4));
        s->placed_cap = m->nplaced;
    }
    if (m->nplaced > 0) memcpy(s->placed, m->placed, (size_t) m->nplaced * 4);
    s->nplaced = m->nplaced;
    s->frame_holds = m->frame_holds;
    s->orphaned = m->orphaned;
    s->legacy_nul = m->legacy_nul;
    s->hgen = m->hgen;
    loft_crt_note_pc(nr, m->alloc_pc);
    if (nr < cx->store_nperrs || m->perrs.n > 0) {
        if (nr >= cx->store_nperrs) {
            size_t ncap = nr + 1;
            cx->store_perrs = (loft_perrs *) loft_diff_oom(
                realloc(cx->store_perrs, ncap * sizeof *cx->store_perrs));
            memset(cx->store_perrs + cx->store_nperrs, 0,
                   (ncap - cx->store_nperrs) * sizeof *cx->store_perrs);
            cx->store_nperrs = ncap;
        }
        loft_perrs *pe = &cx->store_perrs[nr];
        for (size_t i = 0; i < pe->n; i++) loft_text_free(cx, &pe->e[i]);
        free(pe->e);
        pe->e = 0;
        pe->n = m->perrs.n;
        pe->tp = m->perrs.tp;
        if (m->perrs.n > 0) {
            pe->e = (loft_text *) loft_diff_oom(calloc(m->perrs.n, sizeof(loft_text)));
            for (size_t i = 0; i < m->perrs.n; i++) loft_rev_text_clone(cx, &pe->e[i], &m->perrs.e[i]);
        }
    }
}

static size_t loft_rev_meta_extra_bytes(const loft_rev_store_meta *m) {
    size_t b = loft_rev_bits_bytes(&m->claims) + loft_rev_bits_bytes(&m->referenced)
             + loft_rev_bits_bytes(&m->removed) + loft_rev_bits_bytes(&m->lazy_free)
             + loft_rev_bits_bytes(&m->parked_set) + (size_t) m->nplaced * 4
             + m->perrs.n * sizeof(loft_text);
    for (size_t i = 0; i < m->perrs.n; i++) b += m->perrs.e[i].cap;
    return b;
}

/* ── Store & text deltas inside one step record ── */
typedef struct loft_rev_store_delta {
    uint32_t nr;
    uint8_t was_live;
    uint8_t now_live;
    uint8_t has_meta;
    loft_rev_store_meta old_meta;
} loft_rev_store_delta;

typedef struct loft_rev_tt_shadow {
    char *p;
    size_t cap;
    int64_t store;
    int64_t at;
    uint32_t uid;
    loft_diff_shadow sh;
} loft_rev_tt_shadow;

typedef struct loft_rev_tt_delta {
    uint8_t kind; /* 0 mutated in place, 1 created, 2 released */
    uint32_t uid;
    char *p;
    size_t cap;
    int64_t store;
    int64_t at;
    uint8_t *old_buf; /* owned full buffer when kind == 2 */
} loft_rev_tt_delta;

typedef struct loft_rev_own_shadow {
    char *p;
    size_t len;
    int64_t store;
    int64_t at;
    uint8_t is_arg_slot;
    uint32_t uid;
    uint8_t *copy;
} loft_rev_own_shadow;

typedef struct loft_rev_own_delta {
    uint8_t created; /* 1 created during step, 0 released during step */
    uint32_t uid;
    char *p;
    size_t len;
    int64_t store;
    int64_t at;
    uint8_t is_arg_slot;
    uint8_t *old_buf; /* owned when created == 0 */
} loft_rev_own_delta;

/* ── Non-store C runtime state snapshot ── */
typedef struct loft_rev_cx_snap {
    uint64_t stores_allocated;
    uint32_t hint;
    uint64_t hgen_next;
    uint32_t strict_floor;
    loft_ref jv_sentinel;
    int jv_sentinel_made;
    uint32_t cur_pc;
    int test_faulted;
    loft_text fail_msg;
    /* Walks */
    loft_walk_slot *walks;
    uint32_t nwalks;
    uint32_t nlive_walks;
    uint32_t walk_depth;
    /* Generators */
    loft_gen_slot *gens;
    uint32_t ngens;
    uint64_t active_gen_uid;
    uint64_t next_gen_uid;
    uint64_t gen_noted;
    /* Scratches, filed, btree hints, json errors */
    struct loft_live_scratch *scratches;
    int nscratches;
    loft_ref h_filed;
    loft_bt_hint bt_hints[LOFT_BT_HINTS];
    loft_text *jerr;
    size_t jerr_n;
} loft_rev_cx_snap;

static void loft_rev_clone_gen_rem(loft_cx *cx, loft_gen_rem *dst, const loft_gen_rem *src) {
    *dst = *src;
    if (src->kv_owned) {
        const loft_rem_kv_pack *sp = (const loft_rem_kv_pack *) src->kv_owned;
        loft_rem_kv_pack *dp = (loft_rem_kv_pack *) loft_diff_oom(calloc(1, sizeof *dp));
        for (int i = 0; i < 8; i++) {
            dp->kv[i] = sp->kv[i];
            if (sp->own[i].p || sp->own[i].len) {
                loft_rev_text_clone(cx, &dp->own[i], &sp->own[i]);
                if (dp->kv[i].kind == LOFT_KV_TEXT) dp->kv[i].s = loft_view(cx, &dp->own[i]);
            }
        }
        dst->kv_owned = dp;
        dst->free_kv = loft_free_rem_kv_pack;
    }
}

static void loft_rev_free_gen_rem_only(loft_cx *cx, loft_gen_rem *r) {
    /* Release only the cloned `kv_owned` pack, NOT `loft_walk_end` on the live `cx->walks`! */
    if (r->kv_owned) {
        if (r->free_kv) r->free_kv(cx, r->kv_owned);
        free(r->kv_owned);
    }
    memset(r, 0, sizeof *r);
}

static void loft_rev_cx_capture(loft_cx *cx, loft_rev_cx_snap *sn) {
    memset(sn, 0, sizeof *sn);
    sn->stores_allocated = cx->stores_allocated;
    sn->hint = cx->hint;
    sn->hgen_next = cx->hgen_next;
    sn->strict_floor = cx->strict_floor;
    sn->jv_sentinel = cx->jv_sentinel;
    sn->jv_sentinel_made = cx->jv_sentinel_made;
    sn->cur_pc = loft_crt_cur_pc;
    sn->test_faulted = loft_crt_test_faulted;
    loft_rev_text_clone(cx, &sn->fail_msg, &cx->fail_msg);

    uint32_t live_nwalks = 0;
    if (cx->nlive_walks > 0) {
        for (uint32_t i = 0; i < cx->nwalks; i++) {
            if (cx->walks[i].live) live_nwalks = i + 1;
        }
    }
    sn->nwalks = live_nwalks;
    sn->nlive_walks = cx->nlive_walks;
    sn->walk_depth = cx->walk_depth;
    if (live_nwalks > 0) {
        sn->walks = (loft_walk_slot *) loft_diff_oom(malloc((size_t) live_nwalks * sizeof *sn->walks));
        memcpy(sn->walks, cx->walks, (size_t) live_nwalks * sizeof *sn->walks);
    }

    uint32_t live_ngens = 0;
    for (uint32_t i = 0; i < cx->ngens; i++) {
        if (cx->gens[i].frame) live_ngens = i + 1;
    }
    sn->ngens = live_ngens;
    sn->active_gen_uid = cx->active_gen_uid;
    sn->next_gen_uid = cx->next_gen_uid;
    sn->gen_noted = cx->gen_noted;
    if (live_ngens > 0) {
        sn->gens = (loft_gen_slot *) loft_diff_oom(calloc(live_ngens, sizeof *sn->gens));
        for (uint32_t i = 0; i < live_ngens; i++) {
            sn->gens[i] = cx->gens[i];
            sn->gens[i].stash = 0;
            sn->gens[i].own = 0;
            if (cx->gens[i].frame) {
                loft_rev_clone_gen_rem(cx, &sn->gens[i].pending_rem, &cx->gens[i].pending_rem);
                loft_rev_clone_gen_rem(cx, &sn->gens[i].taken_rem, &cx->gens[i].taken_rem);
            } else {
                memset(&sn->gens[i].pending_rem, 0, sizeof sn->gens[i].pending_rem);
                memset(&sn->gens[i].taken_rem, 0, sizeof sn->gens[i].taken_rem);
            }
        }
    }

    sn->nscratches = cx->nscratches;
    if (cx->nscratches > 0) {
        sn->scratches = (struct loft_live_scratch *) loft_diff_oom(
            malloc((size_t) cx->nscratches * sizeof *sn->scratches));
        memcpy(sn->scratches, cx->scratches, (size_t) cx->nscratches * sizeof *sn->scratches);
    }
    sn->h_filed = cx->h_filed;
    memcpy(sn->bt_hints, cx->bt_hints, sizeof sn->bt_hints);

    sn->jerr_n = cx->jerr_n;
    if (cx->jerr_n > 0) {
        sn->jerr = (loft_text *) loft_diff_oom(calloc(cx->jerr_n, sizeof(loft_text)));
        for (size_t i = 0; i < cx->jerr_n; i++) loft_rev_text_clone(cx, &sn->jerr[i], &cx->jerr[i]);
    }
}

static void loft_rev_cx_apply(loft_cx *cx, const loft_rev_cx_snap *sn) {
    cx->stores_allocated = sn->stores_allocated;
    cx->hint = sn->hint;
    cx->hint_table = cx->stores;
    cx->hgen_next = sn->hgen_next;
    cx->strict_floor = sn->strict_floor;
    cx->jv_sentinel = sn->jv_sentinel;
    cx->jv_sentinel_made = sn->jv_sentinel_made;
    loft_crt_cur_pc = sn->cur_pc;
    loft_crt_test_faulted = sn->test_faulted;
    loft_text_free(cx, &cx->fail_msg);
    loft_rev_text_clone(cx, &cx->fail_msg, &sn->fail_msg);

    if (sn->nwalks > cx->capwalks) {
        cx->walks = (loft_walk_slot *) loft_diff_oom(
            realloc(cx->walks, (size_t) sn->nwalks * sizeof *cx->walks));
        cx->capwalks = sn->nwalks;
    }
    if (sn->nwalks > 0) memcpy(cx->walks, sn->walks, (size_t) sn->nwalks * sizeof *sn->walks);
    cx->nwalks = sn->nwalks;
    cx->nlive_walks = sn->nlive_walks;
    cx->walk_depth = sn->walk_depth;

    for (uint32_t i = 0; i < cx->ngens; i++) {
        loft_rev_free_gen_rem_only(cx, &cx->gens[i].pending_rem);
        loft_rev_free_gen_rem_only(cx, &cx->gens[i].taken_rem);
    }
    if (sn->ngens > cx->ngens) {
        cx->gens = (loft_gen_slot *) loft_diff_oom(
            realloc(cx->gens, (size_t) sn->ngens * sizeof *cx->gens));
        cx->ngens = sn->ngens;
    }
    for (uint32_t i = 0; i < sn->ngens; i++) {
        cx->gens[i] = sn->gens[i];
        if (sn->gens[i].frame) {
            loft_rev_clone_gen_rem(cx, &cx->gens[i].pending_rem, &sn->gens[i].pending_rem);
            loft_rev_clone_gen_rem(cx, &cx->gens[i].taken_rem, &sn->gens[i].taken_rem);
        } else {
            memset(&cx->gens[i].pending_rem, 0, sizeof cx->gens[i].pending_rem);
            memset(&cx->gens[i].taken_rem, 0, sizeof cx->gens[i].taken_rem);
        }
    }
    for (uint32_t i = sn->ngens; i < cx->ngens; i++) memset(&cx->gens[i], 0, sizeof cx->gens[i]);
    cx->active_gen_uid = sn->active_gen_uid;
    cx->next_gen_uid = sn->next_gen_uid;
    cx->gen_noted = sn->gen_noted;

    if (sn->nscratches > cx->scratch_cap) {
        cx->scratches = (struct loft_live_scratch *) loft_diff_oom(
            realloc(cx->scratches, (size_t) sn->nscratches * sizeof *cx->scratches));
        cx->scratch_cap = sn->nscratches;
    }
    if (sn->nscratches > 0)
        memcpy(cx->scratches, sn->scratches, (size_t) sn->nscratches * sizeof *sn->scratches);
    cx->nscratches = sn->nscratches;
    cx->h_filed = sn->h_filed;
    memcpy(cx->bt_hints, sn->bt_hints, sizeof sn->bt_hints);

    for (size_t i = 0; i < cx->jerr_n; i++) loft_text_free(cx, &cx->jerr[i]);
    if (sn->jerr_n > cx->jerr_cap) {
        cx->jerr = (loft_text *) loft_diff_oom(realloc(cx->jerr, sn->jerr_n * sizeof(loft_text)));
        cx->jerr_cap = sn->jerr_n;
    }
    for (size_t i = 0; i < sn->jerr_n; i++) loft_rev_text_clone(cx, &cx->jerr[i], &sn->jerr[i]);
    cx->jerr_n = sn->jerr_n;
}

static void loft_rev_cx_free(loft_cx *cx, loft_rev_cx_snap *sn) {
    loft_text_free(cx, &sn->fail_msg);
    free(sn->walks);
    for (uint32_t i = 0; i < sn->ngens; i++) {
        loft_rev_free_gen_rem_only(cx, &sn->gens[i].pending_rem);
        loft_rev_free_gen_rem_only(cx, &sn->gens[i].taken_rem);
    }
    free(sn->gens);
    free(sn->scratches);
    for (size_t i = 0; i < sn->jerr_n; i++) loft_text_free(cx, &sn->jerr[i]);
    free(sn->jerr);
    memset(sn, 0, sizeof *sn);
}

static size_t loft_rev_cx_bytes(const loft_rev_cx_snap *sn) {
    return sizeof(*sn) + sn->fail_msg.cap + (size_t) sn->nwalks * sizeof(loft_walk_slot)
         + (size_t) sn->ngens * sizeof(loft_gen_slot)
         + (size_t) sn->nscratches * sizeof(struct loft_live_scratch)
         + sn->jerr_n * sizeof(loft_text);
}

/* ── One reversible moment in the ring ── */
typedef struct loft_rev_moment {
    int64_t id;
    size_t bytes;
    loft_rev_cx_snap cx_snap;
    loft_diff_step diff;
    loft_rev_store_delta *stores;
    size_t nstores;
    size_t cap_stores;
    loft_rev_tt_delta *tts;
    size_t ntts;
    size_t cap_tts;
    loft_rev_own_delta *owns;
    size_t nowns;
    size_t cap_owns;
} loft_rev_moment;

static void loft_rev_moment_free(loft_cx *cx, loft_rev_moment *m) {
    loft_rev_cx_free(cx, &m->cx_snap);
    loft_diff_step_free(&m->diff);
    for (size_t i = 0; i < m->nstores; i++) loft_rev_meta_free(cx, &m->stores[i].old_meta);
    free(m->stores);
    for (size_t i = 0; i < m->ntts; i++) free(m->tts[i].old_buf);
    free(m->tts);
    for (size_t i = 0; i < m->nowns; i++) free(m->owns[i].old_buf);
    free(m->owns);
    memset(m, 0, sizeof *m);
}

static size_t loft_rev_moment_compute_bytes(const loft_rev_moment *m) {
    size_t b = sizeof(*m) + loft_rev_cx_bytes(&m->cx_snap) + loft_diff_step_bytes(&m->diff)
             + m->nstores * sizeof(loft_rev_store_delta)
             + m->ntts * sizeof(loft_rev_tt_delta)
             + m->nowns * sizeof(loft_rev_own_delta);
    for (size_t i = 0; i < m->nstores; i++) b += loft_rev_meta_extra_bytes(&m->stores[i].old_meta);
    for (size_t i = 0; i < m->ntts; i++) if (m->tts[i].old_buf) b += m->tts[i].cap;
    for (size_t i = 0; i < m->nowns; i++) if (m->owns[i].old_buf) b += m->owns[i].len + 1;
    return b;
}

typedef struct loft_rev_reloc {
    uintptr_t old_base;
    size_t old_len;
    uintptr_t new_base;
    size_t new_cap;
} loft_rev_reloc;

/* ── Global reverse-stepping engine state ── */
static struct {
    int shadows_valid;
    int pending_valid;
    int dirty_pause;
    int64_t next_id;
    size_t max_steps;
    size_t max_bytes;
    size_t ring_bytes;
    loft_diff_shadow *store_sh;
    loft_rev_store_meta *meta_sh;
    uint32_t sh_cap;
    loft_rev_tt_shadow *tt_sh;
    size_t ntt_sh;
    size_t cap_tt_sh;
    uint32_t next_tt_uid;
    uint32_t next_own_uid;
    loft_rev_own_shadow *own_sh;
    size_t nown_sh;
    size_t cap_own_sh;
    loft_rev_moment *ring;
    size_t ring_len;
    size_t ring_cap;
    loft_rev_moment pending;
    loft_rev_reloc *relocs;
    size_t nrelocs;
    size_t cap_relocs;
} loft_rev;

static void loft_rev_drop_reloc_dest(uintptr_t freed_base) {
    if (!freed_base || loft_rev.nrelocs == 0) return;
    size_t keep = 0;
    for (size_t i = 0; i < loft_rev.nrelocs; i++) {
        if (loft_rev.relocs[i].new_base == freed_base) continue;
        if (keep != i) loft_rev.relocs[keep] = loft_rev.relocs[i];
        keep++;
    }
    loft_rev.nrelocs = keep;
}

static void loft_rev_prune_reloc(uintptr_t new_base, size_t new_len) {
    if (!new_base || loft_rev.nrelocs == 0) return;
    size_t len = new_len > 0 ? new_len : 1;
    uintptr_t new_end = new_base + len;
    size_t keep = 0;
    for (size_t i = 0; i < loft_rev.nrelocs; i++) {
        const loft_rev_reloc *r = &loft_rev.relocs[i];
        uintptr_t old_end = r->old_base + r->old_len;
        if (r->old_base < new_end && new_base < old_end) continue;
        if (keep != i) loft_rev.relocs[keep] = *r;
        keep++;
    }
    loft_rev.nrelocs = keep;
}

static void loft_rev_add_reloc(uintptr_t old_base, size_t old_len, uintptr_t new_base, size_t new_cap) {
    size_t olen = old_len > 0 ? old_len : 1;
    loft_rev_prune_reloc(new_base, new_cap);
    if (old_base == new_base && olen == new_cap) return;
    size_t keep = 0;
    for (size_t i = 0; i < loft_rev.nrelocs; i++) {
        loft_rev_reloc r = loft_rev.relocs[i];
        if (r.new_base == old_base) {
            r.new_base = new_base;
            r.new_cap = new_cap;
        }
        if (r.old_base == old_base || (r.old_base == r.new_base && r.old_len == r.new_cap)) continue;
        loft_rev.relocs[keep++] = r;
    }
    loft_rev.nrelocs = keep;
    if (loft_rev.nrelocs == loft_rev.cap_relocs) {
        size_t cap = loft_rev.cap_relocs ? loft_rev.cap_relocs * 2 : 16;
        loft_rev.relocs = (loft_rev_reloc *) loft_diff_oom(
            realloc(loft_rev.relocs, cap * sizeof *loft_rev.relocs));
        loft_rev.cap_relocs = cap;
    }
    loft_rev_reloc *r = &loft_rev.relocs[loft_rev.nrelocs++];
    r->old_base = old_base;
    r->old_len = olen;
    r->new_base = new_base;
    r->new_cap = new_cap;
}

static size_t loft_rev_read_max_bytes(loft_cx *cx) {
    const char *v = getenv("LOFT_REVERSE_BYTES");
    int ok = 0;
    if (!v || !*v) return LOFT_REV_DEFAULT_BYTES;
    uint64_t lim = loft_heap_parse_limit(cx, v, &ok);
    if (!ok || lim == 0) return LOFT_REV_DEFAULT_BYTES;
    return lim > (uint64_t) (SIZE_MAX / 2) ? (SIZE_MAX / 2) : (size_t) lim;
}

static int loft_rev_is_subject_store(uint32_t nr) {
    return nr < loft_crt_subject_cap && loft_crt_subject_store[nr] != 0;
}

static void loft_rev_reserve_slot(uint32_t nr) {
    if (nr >= loft_crt_rev_res_cap) {
        uint32_t cap = loft_crt_rev_res_cap ? loft_crt_rev_res_cap * 2 : 64;
        while (cap <= nr) cap *= 2;
        loft_crt_rev_reserved = (uint8_t *) loft_diff_oom(realloc(loft_crt_rev_reserved, cap));
        memset(loft_crt_rev_reserved + loft_crt_rev_res_cap, 0, cap - loft_crt_rev_res_cap);
        loft_crt_rev_res_cap = cap;
    }
    loft_crt_rev_reserved[nr] = 1;
}

static void loft_rev_ensure_sh_cap(uint32_t need) {
    if (need <= loft_rev.sh_cap) return;
    uint32_t cap = loft_rev.sh_cap ? loft_rev.sh_cap * 2 : 64;
    while (cap < need) cap *= 2;
    loft_rev.store_sh = (loft_diff_shadow *) loft_diff_oom(
        realloc(loft_rev.store_sh, (size_t) cap * sizeof *loft_rev.store_sh));
    memset(loft_rev.store_sh + loft_rev.sh_cap, 0, (size_t) (cap - loft_rev.sh_cap) * sizeof *loft_rev.store_sh);
    loft_rev.meta_sh = (loft_rev_store_meta *) loft_diff_oom(
        realloc(loft_rev.meta_sh, (size_t) cap * sizeof *loft_rev.meta_sh));
    memset(loft_rev.meta_sh + loft_rev.sh_cap, 0, (size_t) (cap - loft_rev.sh_cap) * sizeof *loft_rev.meta_sh);
    loft_rev.sh_cap = cap;
}

static int loft_rev_has_mapped_subject(loft_cx *cx) {
    for (uint32_t i = 0; i < cx->nstores; i++) {
        if (!cx->stores[i].live || !loft_rev_is_subject_store(i)) continue;
        if (cx->stores[i].mapped != 0) return 1;
#ifdef LOFT_FOREIGN
        if (loft_st_is_foreign(cx, &cx->stores[i])) return 1;
#endif
    }
    return 0;
}

int64_t loft_crt_rev_subject(int64_t on) {
    int64_t prev = loft_crt_subject_on;
    loft_crt_subject_on = on != 0 ? 1 : 0;
    return prev;
}

void loft_crt_rev_mark_store(int64_t nr, int64_t is_subject) {
    if (nr < 0 || nr >= 0xFFFF) return;
    loft_crt_note_subject((uint32_t) nr, is_subject != 0);
    if (is_subject && loft_rev.shadows_valid) loft_rev_reserve_slot((uint32_t) nr);
}

void loft_crt_rev_dirty_pause(void) {
    if (loft_rev.shadows_valid) loft_rev.dirty_pause = 1;
}

void loft_crt_rev_clear(void) {
    loft_cx *cx = &loft_main_cx;
    if (loft_rev.pending_valid) {
        loft_rev_moment_free(cx, &loft_rev.pending);
        loft_rev.pending_valid = 0;
    }
    for (size_t i = 0; i < loft_rev.ring_len; i++) loft_rev_moment_free(cx, &loft_rev.ring[i]);
    free(loft_rev.ring);
    loft_rev.ring = 0;
    loft_rev.ring_len = 0;
    loft_rev.ring_cap = 0;
    loft_rev.ring_bytes = 0;

    for (uint32_t i = 0; i < loft_rev.sh_cap; i++) {
        loft_diff_shadow_free(&loft_rev.store_sh[i]);
        loft_rev_meta_free(cx, &loft_rev.meta_sh[i]);
    }
    free(loft_rev.store_sh);
    free(loft_rev.meta_sh);
    loft_rev.store_sh = 0;
    loft_rev.meta_sh = 0;
    loft_rev.sh_cap = 0;

    for (size_t i = 0; i < loft_rev.ntt_sh; i++) loft_diff_shadow_free(&loft_rev.tt_sh[i].sh);
    free(loft_rev.tt_sh);
    loft_rev.tt_sh = 0;
    loft_rev.ntt_sh = 0;
    loft_rev.cap_tt_sh = 0;

    for (size_t i = 0; i < loft_rev.nown_sh; i++) free(loft_rev.own_sh[i].copy);
    free(loft_rev.own_sh);
    loft_rev.own_sh = 0;
    loft_rev.nown_sh = 0;
    loft_rev.cap_own_sh = 0;

    free(loft_rev.relocs);
    loft_rev.relocs = 0;
    loft_rev.nrelocs = 0;
    loft_rev.cap_relocs = 0;

    if (loft_crt_rev_reserved && loft_crt_rev_res_cap)
        memset(loft_crt_rev_reserved, 0, loft_crt_rev_res_cap);
    loft_rev.shadows_valid = 0;
    loft_rev.dirty_pause = 0;
}

void loft_crt_rev_reset_session(void) {
    loft_crt_rev_clear();
    if (loft_crt_subject_store && loft_crt_subject_cap)
        memset(loft_crt_subject_store, 0, loft_crt_subject_cap);
    for (size_t i = 0; i < loft_crt_own_strs_n; i++) {
        /* Session teardown: `free_state` releases live owned strings; drop any stale ledger rows. */
    }
    loft_crt_own_strs_n = 0;
    loft_crt_subject_on = 0;
}

static void loft_rev_seed_shadows(loft_cx *cx) {
    loft_rev_ensure_sh_cap(cx->nstores);
    for (uint32_t i = 0; i < cx->nstores; i++) {
        if (cx->stores[i].live && loft_rev_is_subject_store(i)) {
            loft_diff_shadow_set(&loft_rev.store_sh[i], cx->stores[i].buf, (size_t) cx->stores[i].size * 8);
            loft_rev_meta_capture(cx, i, &loft_rev.meta_sh[i]);
            loft_rev_reserve_slot(i);
        } else {
            loft_diff_shadow_free(&loft_rev.store_sh[i]);
            loft_rev_meta_free(cx, &loft_rev.meta_sh[i]);
        }
    }
    for (size_t i = 0; i < loft_rev.ntt_sh; i++) loft_diff_shadow_free(&loft_rev.tt_sh[i].sh);
    loft_rev.ntt_sh = 0;
    for (size_t i = 0; i < loft_crt_tt_n; i++) {
        const loft_crt_tt_entry *e = &loft_crt_tt_buf[i];
        if (e->store < 0 || !loft_rev_is_subject_store((uint32_t) e->store) || !e->p || !e->cap) continue;
        if (loft_rev.ntt_sh == loft_rev.cap_tt_sh) {
            size_t cap = loft_rev.cap_tt_sh ? loft_rev.cap_tt_sh * 2 : 16;
            loft_rev.tt_sh = (loft_rev_tt_shadow *) loft_diff_oom(
                realloc(loft_rev.tt_sh, cap * sizeof *loft_rev.tt_sh));
            loft_rev.cap_tt_sh = cap;
        }
        loft_rev_tt_shadow *ts = &loft_rev.tt_sh[loft_rev.ntt_sh++];
        memset(ts, 0, sizeof *ts);
        ts->p = e->p;
        ts->cap = e->cap;
        ts->store = e->store;
        ts->at = e->at;
        ts->uid = ++loft_rev.next_tt_uid;
        loft_diff_shadow_set(&ts->sh, (const uint8_t *) e->p, e->cap);
    }

    for (size_t i = 0; i < loft_rev.nown_sh; i++) free(loft_rev.own_sh[i].copy);
    loft_rev.nown_sh = 0;
    for (size_t i = 0; i < loft_crt_own_strs_n; i++) {
        const loft_crt_own_str *e = &loft_crt_own_strs[i];
        if (loft_rev.nown_sh == loft_rev.cap_own_sh) {
            size_t cap = loft_rev.cap_own_sh ? loft_rev.cap_own_sh * 2 : 16;
            loft_rev.own_sh = (loft_rev_own_shadow *) loft_diff_oom(
                realloc(loft_rev.own_sh, cap * sizeof *loft_rev.own_sh));
            loft_rev.cap_own_sh = cap;
        }
        loft_rev_own_shadow *os = &loft_rev.own_sh[loft_rev.nown_sh++];
        os->p = e->p;
        os->len = e->len;
        os->store = e->store;
        os->at = e->at;
        os->is_arg_slot = e->is_arg_slot;
        os->uid = ++loft_rev.next_own_uid;
        loft_rev_prune_reloc((uintptr_t) e->p, e->len + 1);
        os->copy = (uint8_t *) loft_diff_oom(malloc(e->len + 1));
        if (e->len) memcpy(os->copy, e->p, e->len);
        os->copy[e->len] = 0;
    }
    loft_rev.shadows_valid = 1;
    loft_rev.dirty_pause = 0;
}

static void loft_rev_push_store_delta(loft_rev_moment *m, uint32_t nr, uint8_t was_live,
                                      uint8_t now_live, loft_rev_store_meta *old_meta) {
    if (m->nstores == m->cap_stores) {
        size_t cap = m->cap_stores ? m->cap_stores * 2 : 8;
        m->stores = (loft_rev_store_delta *) loft_diff_oom(
            realloc(m->stores, cap * sizeof *m->stores));
        m->cap_stores = cap;
    }
    loft_rev_store_delta *d = &m->stores[m->nstores++];
    d->nr = nr;
    d->was_live = was_live;
    d->now_live = now_live;
    if (old_meta) {
        d->has_meta = 1;
        d->old_meta = *old_meta;
        memset(old_meta, 0, sizeof *old_meta);
    } else {
        d->has_meta = 0;
        memset(&d->old_meta, 0, sizeof d->old_meta);
    }
}

static void loft_rev_push_tt_delta(loft_rev_moment *m, uint8_t kind, uint32_t uid, char *p,
                                   size_t cap, int64_t store, int64_t at, uint8_t *old_buf) {
    if (m->ntts == m->cap_tts) {
        size_t c = m->cap_tts ? m->cap_tts * 2 : 8;
        m->tts = (loft_rev_tt_delta *) loft_diff_oom(realloc(m->tts, c * sizeof *m->tts));
        m->cap_tts = c;
    }
    loft_rev_tt_delta *d = &m->tts[m->ntts++];
    d->kind = kind;
    d->uid = uid;
    d->p = p;
    d->cap = cap;
    d->store = store;
    d->at = at;
    d->old_buf = old_buf;
}

static void loft_rev_push_own_delta(loft_rev_moment *m, uint8_t created, uint32_t uid, char *p,
                                    size_t len, int64_t store, int64_t at, uint8_t is_arg_slot,
                                    uint8_t *old_buf) {
    if (m->nowns == m->cap_owns) {
        size_t c = m->cap_owns ? m->cap_owns * 2 : 4;
        m->owns = (loft_rev_own_delta *) loft_diff_oom(realloc(m->owns, c * sizeof *m->owns));
        m->cap_owns = c;
    }
    loft_rev_own_delta *d = &m->owns[m->nowns++];
    d->created = created;
    d->uid = uid;
    d->p = p;
    d->len = len;
    d->store = store;
    d->at = at;
    d->is_arg_slot = is_arg_slot;
    d->old_buf = old_buf;
}

/* Diff current live subject stores and owned text buffers against shadows into `m` and advance
 * shadows to the current state. */
static void loft_rev_record_deltas_into(loft_cx *cx, loft_rev_moment *m) {
    uint32_t limit = cx->nstores > loft_rev.sh_cap ? cx->nstores : loft_rev.sh_cap;
    loft_rev_ensure_sh_cap(limit);

    for (uint32_t nr = 0; nr < limit; nr++) {
        uint8_t was_live = loft_rev.store_sh[nr].live;
        uint8_t now_live = (nr < cx->nstores && cx->stores[nr].live && loft_rev_is_subject_store(nr)) ? 1 : 0;
        if (!was_live && !now_live) continue;
        loft_rev_reserve_slot(nr);

        if (was_live && now_live) {
            const loft_store_t *s = &cx->stores[nr];
            size_t old_len = 0;
            size_t chunks = loft_diff256_compare(&m->diff, nr, s->buf, (size_t) s->size * 8,
                                                 &loft_rev.store_sh[nr], &old_len);
            if ((size_t) s->size * 8 != old_len || !loft_rev_meta_eq(cx, nr, &loft_rev.meta_sh[nr])) {
                if ((uintptr_t) s->buf != loft_rev.meta_sh[nr].buf_addr)
                    loft_rev_prune_reloc((uintptr_t) s->buf, (size_t) s->size * 8);
                loft_rev_push_store_delta(m, nr, 1, 1, &loft_rev.meta_sh[nr]);
                loft_rev_meta_capture(cx, nr, &loft_rev.meta_sh[nr]);
            } else if (chunks > 0) {
                loft_rev_push_store_delta(m, nr, 1, 1, 0);
            }
        } else if (!was_live && now_live) {
            const loft_store_t *s = &cx->stores[nr];
            loft_rev_prune_reloc((uintptr_t) s->buf, (size_t) s->size * 8);
            loft_diff_shadow_set(&loft_rev.store_sh[nr], s->buf, (size_t) s->size * 8);
            loft_rev_meta_capture(cx, nr, &loft_rev.meta_sh[nr]);
            loft_rev_push_store_delta(m, nr, 0, 1, 0);
        } else {
            /* Released during step: move full pre-step buffer into `m->diff` and drop shadow. */
            loft_diff_step_push(&m->diff, nr, 0, loft_rev.store_sh[nr].buf, loft_rev.store_sh[nr].len);
            loft_diff_shadow_free(&loft_rev.store_sh[nr]);
            loft_rev_push_store_delta(m, nr, 1, 0, &loft_rev.meta_sh[nr]);
        }
    }

    /* Diff `loft_crt_tt_buf` subject entries against `loft_rev.tt_sh`. */
    uint8_t *tt_matched = loft_crt_tt_n ? (uint8_t *) loft_diff_oom(calloc(loft_crt_tt_n, 1)) : 0;
    size_t keep_tt = 0;
    for (size_t i = 0; i < loft_rev.ntt_sh; i++) {
        loft_rev_tt_shadow *ts = &loft_rev.tt_sh[i];
        int64_t found = -1;
        for (size_t j = 0; j < loft_crt_tt_n; j++) {
            if (!tt_matched[j] && loft_crt_tt_buf[j].p == ts->p && loft_crt_tt_buf[j].cap == ts->cap
                && loft_crt_tt_buf[j].store == ts->store) {
                found = (int64_t) j;
                break;
            }
        }
        if (found >= 0) {
            tt_matched[found] = 1;
            ts->at = loft_crt_tt_buf[found].at;
            size_t chunks = loft_diff256_compare(&m->diff, LOFT_REV_TT_ID_BIT | ts->uid,
                                                 (const uint8_t *) ts->p, ts->cap, &ts->sh, 0);
            if (chunks > 0) loft_rev_push_tt_delta(m, 0, ts->uid, ts->p, ts->cap, ts->store, ts->at, 0);
            if (keep_tt != i) loft_rev.tt_sh[keep_tt] = *ts;
            keep_tt++;
        } else {
            uint8_t *old_buf = (uint8_t *) loft_diff_oom(malloc(ts->cap));
            memcpy(old_buf, ts->sh.buf, ts->cap);
            loft_rev_push_tt_delta(m, 2, ts->uid, ts->p, ts->cap, ts->store, ts->at, old_buf);
            loft_diff_shadow_free(&ts->sh);
        }
    }
    loft_rev.ntt_sh = keep_tt;
    for (size_t j = 0; j < loft_crt_tt_n; j++) {
        if (tt_matched[j]) continue;
        const loft_crt_tt_entry *e = &loft_crt_tt_buf[j];
        if (e->store < 0 || !loft_rev_is_subject_store((uint32_t) e->store) || !e->p || !e->cap) continue;
        if (loft_rev.ntt_sh == loft_rev.cap_tt_sh) {
            size_t cap = loft_rev.cap_tt_sh ? loft_rev.cap_tt_sh * 2 : 16;
            loft_rev.tt_sh = (loft_rev_tt_shadow *) loft_diff_oom(
                realloc(loft_rev.tt_sh, cap * sizeof *loft_rev.tt_sh));
            loft_rev.cap_tt_sh = cap;
        }
        loft_rev_tt_shadow *ts = &loft_rev.tt_sh[loft_rev.ntt_sh++];
        memset(ts, 0, sizeof *ts);
        ts->p = e->p;
        ts->cap = e->cap;
        ts->store = e->store;
        ts->at = e->at;
        ts->uid = ++loft_rev.next_tt_uid;
        loft_rev_prune_reloc((uintptr_t) e->p, e->cap);
        loft_diff_shadow_set(&ts->sh, (const uint8_t *) e->p, e->cap);
        loft_rev_push_tt_delta(m, 1, ts->uid, e->p, e->cap, e->store, e->at, 0);
    }
    free(tt_matched);

    /* Diff `loft_crt_own_strs` against `loft_rev.own_sh`. */
    uint8_t *own_matched = loft_crt_own_strs_n ? (uint8_t *) loft_diff_oom(calloc(loft_crt_own_strs_n, 1)) : 0;
    size_t keep_own = 0;
    for (size_t i = 0; i < loft_rev.nown_sh; i++) {
        loft_rev_own_shadow *os = &loft_rev.own_sh[i];
        int64_t found = -1;
        for (size_t j = 0; j < loft_crt_own_strs_n; j++) {
            if (!own_matched[j] && loft_crt_own_strs[j].p == os->p && loft_crt_own_strs[j].len == os->len) {
                found = (int64_t) j;
                break;
            }
        }
        if (found >= 0) {
            own_matched[found] = 1;
            if (keep_own != i) loft_rev.own_sh[keep_own] = *os;
            keep_own++;
        } else {
            loft_rev_push_own_delta(m, 0, os->uid, os->p, os->len, os->store, os->at, os->is_arg_slot, os->copy);
            os->copy = 0;
        }
    }
    loft_rev.nown_sh = keep_own;
    for (size_t j = 0; j < loft_crt_own_strs_n; j++) {
        if (own_matched[j]) continue;
        const loft_crt_own_str *e = &loft_crt_own_strs[j];
        if (loft_rev.nown_sh == loft_rev.cap_own_sh) {
            size_t cap = loft_rev.cap_own_sh ? loft_rev.cap_own_sh * 2 : 16;
            loft_rev.own_sh = (loft_rev_own_shadow *) loft_diff_oom(
                realloc(loft_rev.own_sh, cap * sizeof *loft_rev.own_sh));
            loft_rev.cap_own_sh = cap;
        }
        loft_rev_own_shadow *os = &loft_rev.own_sh[loft_rev.nown_sh++];
        os->p = e->p;
        os->len = e->len;
        os->store = e->store;
        os->at = e->at;
        os->is_arg_slot = e->is_arg_slot;
        os->uid = ++loft_rev.next_own_uid;
        loft_rev_prune_reloc((uintptr_t) e->p, e->len + 1);
        os->copy = (uint8_t *) loft_diff_oom(malloc(e->len + 1));
        if (e->len) memcpy(os->copy, e->p, e->len);
        os->copy[e->len] = 0;
        loft_rev_push_own_delta(m, 1, os->uid, e->p, e->len, e->store, e->at, e->is_arg_slot, 0);
    }
    free(own_matched);
}

static void loft_rev_release_subject_store_now(loft_cx *cx, uint32_t nr) {
    if (nr >= cx->nstores) return;
    loft_store_t *s = &cx->stores[nr];
    s->live = 0;
    s->pinned = 0;
    s->read_only = 0;
    s->frame_holds = 0;
    s->orphaned = 0;
    if (s->buf) {
        loft_heap_moved(cx, s, s->size, 0);
        free(s->buf);
        s->buf = 0;
        s->size = 0;
    }
    if (nr < cx->store_nperrs) {
        for (size_t i = 0; i < cx->store_perrs[nr].n; i++) loft_text_free(cx, &cx->store_perrs[nr].e[i]);
        free(cx->store_perrs[nr].e);
        cx->store_perrs[nr].e = 0;
        cx->store_perrs[nr].n = 0;
    }
    loft_store_freed(cx, nr);
}

/* Revert any un-committed mutations made during a pause (e.g. `ask` scratch writes above
 * `stack_pos`, or an `edit` followed immediately by `stepBack`) so the live state matches
 * `store_sh` / `tt_sh` / `own_sh` before popping `ring[ring_len - 1]`. */
static void loft_rev_sync_live_to_shadows(loft_cx *cx) {
    uint32_t limit = cx->nstores > loft_rev.sh_cap ? cx->nstores : loft_rev.sh_cap;
    for (uint32_t nr = 0; nr < limit; nr++) {
        uint8_t sh_live = nr < loft_rev.sh_cap && loft_rev.store_sh[nr].live;
        uint8_t cur_live = nr < cx->nstores && cx->stores[nr].live && loft_rev_is_subject_store(nr);
        if (!sh_live && cur_live) {
            loft_rev_release_subject_store_now(cx, nr);
        } else if (sh_live) {
            const loft_rev_store_meta *m = &loft_rev.meta_sh[nr];
            const loft_diff_shadow *sh = &loft_rev.store_sh[nr];
            if (!cur_live || !loft_rev_meta_eq(cx, nr, m)) {
                loft_rev_meta_apply(cx, nr, m);
            }
            if (sh->len > 0 && memcmp(cx->stores[nr].buf, sh->buf, sh->len) != 0)
                memcpy(cx->stores[nr].buf, sh->buf, sh->len);
        }
    }
    /* Sync `loft_crt_tt_buf` subject entries to `tt_sh`. */
    for (size_t j = loft_crt_tt_n; j > 0; j--) {
        loft_crt_tt_entry *e = &loft_crt_tt_buf[j - 1];
        if (e->store < 0 || !loft_rev_is_subject_store((uint32_t) e->store)) continue;
        int in_sh = 0;
        for (size_t i = 0; i < loft_rev.ntt_sh; i++) {
            if (loft_rev.tt_sh[i].p == e->p && loft_rev.tt_sh[i].cap == e->cap) { in_sh = 1; break; }
        }
        if (!in_sh) {
            char *p = e->p;
            size_t cap = e->cap;
            (void) loft_crt_tt_remove(p);
            loft_tp_give(cx, p, cap);
        }
    }
    for (size_t i = 0; i < loft_rev.ntt_sh; i++) {
        loft_rev_tt_shadow *ts = &loft_rev.tt_sh[i];
        int alive = 0;
        for (size_t j = 0; j < loft_crt_tt_n; j++) {
            if (loft_crt_tt_buf[j].p == ts->p && loft_crt_tt_buf[j].cap == ts->cap) { alive = 1; break; }
        }
        if (alive) {
            if (memcmp(ts->p, ts->sh.buf, ts->cap) != 0) memcpy(ts->p, ts->sh.buf, ts->cap);
        } else {
            size_t got = ts->cap;
            char *np = loft_tp_take(cx, ts->cap, &got);
            memcpy(np, ts->sh.buf, ts->cap);
            loft_crt_tt_upsert(ts->store, ts->at, np, got);
            loft_rev_add_reloc((uintptr_t) ts->p, ts->cap, (uintptr_t) np, got);
            ts->p = np;
            ts->cap = got;
            loft_diff_shadow_set(&ts->sh, (const uint8_t *) np, got);
        }
    }
    /* Sync `loft_crt_own_strs` to `own_sh`. */
    for (size_t j = loft_crt_own_strs_n; j > 0; j--) {
        char *p = loft_crt_own_strs[j - 1].p;
        int in_sh = 0;
        for (size_t i = 0; i < loft_rev.nown_sh; i++) {
            if (loft_rev.own_sh[i].p == p) { in_sh = 1; break; }
        }
        if (!in_sh) {
            loft_crt_own_str_remove(p);
            free(p);
        }
    }
    for (size_t i = 0; i < loft_rev.nown_sh; i++) {
        loft_rev_own_shadow *os = &loft_rev.own_sh[i];
        int alive = 0;
        for (size_t j = 0; j < loft_crt_own_strs_n; j++) {
            if (loft_crt_own_strs[j].p == os->p) { alive = 1; break; }
        }
        if (!alive) {
            char *np = (char *) loft_diff_oom(malloc(os->len + 1));
            memcpy(np, os->copy, os->len + 1);
            loft_crt_own_str_add(np, os->len, os->store, os->at, os->is_arg_slot);
            loft_rev_add_reloc((uintptr_t) os->p, os->len + 1, (uintptr_t) np, os->len + 1);
            os->p = np;
        }
    }
    loft_rev.dirty_pause = 0;
}

int64_t loft_crt_rev_begin_moment(int64_t max_steps) {
    loft_cx *cx = &loft_main_cx;
    if (loft_rev.pending_valid) {
        loft_rev_moment_free(cx, &loft_rev.pending);
        loft_rev.pending_valid = 0;
    }
    if (max_steps <= 0 || loft_rev_has_mapped_subject(cx)) {
        loft_crt_rev_clear();
        return 0;
    }
    loft_rev.max_steps = (size_t) max_steps;
    loft_rev.max_bytes = loft_rev_read_max_bytes(cx);
    if (!loft_rev.shadows_valid) {
        loft_rev_seed_shadows(cx);
    } else if (loft_rev.dirty_pause) {
        if (loft_rev.ring_len > 0) {
            /* Fold pause-time edits onto a fresh sub-delta merged into the top moment, or re-seed
             * if ring is empty.  Re-seeding when ring_len == 0 costs nothing; when ring_len > 0,
             * appending deltas onto ring[ring_len - 1] preserves earlier moments. */
            loft_rev_moment *top = &loft_rev.ring[loft_rev.ring_len - 1];
            loft_rev.ring_bytes -= top->bytes;
            /* Record any store/text changes made during the pause into a temporary moment and
             * apply its chunks on step_back; simplest & exact: re-capture any block differences
             * into top->diff (applied in reverse order on step_back!). */
            loft_rev_moment pause_m;
            memset(&pause_m, 0, sizeof pause_m);
            loft_rev_record_deltas_into(cx, &pause_m);
            /* Merge `pause_m` into `top`: pre-existing `top` stores hold the pre-top metadata, so
             * only stores newly touched in `pause_m` need their `old_meta` appended to `top`. */
            for (size_t i = 0; i < pause_m.diff.nchunks; i++) {
                const loft_diff_chunk *c = &pause_m.diff.chunks[i];
                loft_diff_step_push(&top->diff, c->id, c->offset, pause_m.diff.data + c->data_off, c->len);
            }
            for (size_t i = 0; i < pause_m.nstores; i++) {
                loft_rev_store_delta *pd = &pause_m.stores[i];
                int seen = 0;
                for (size_t j = 0; j < top->nstores; j++) {
                    if (top->stores[j].nr == pd->nr) {
                        top->stores[j].now_live = pd->now_live;
                        if (!top->stores[j].has_meta && pd->has_meta) {
                            top->stores[j].has_meta = 1;
                            top->stores[j].old_meta = pd->old_meta;
                            memset(&pd->old_meta, 0, sizeof pd->old_meta);
                        }
                        seen = 1;
                        break;
                    }
                }
                if (!seen) {
                    loft_rev_push_store_delta(top, pd->nr, pd->was_live, pd->now_live,
                                              pd->has_meta ? &pd->old_meta : 0);
                }
            }
            for (size_t i = 0; i < pause_m.ntts; i++) {
                loft_rev_tt_delta *pt = &pause_m.tts[i];
                loft_rev_push_tt_delta(top, pt->kind, pt->uid, pt->p, pt->cap, pt->store, pt->at, pt->old_buf);
                pt->old_buf = 0;
            }
            for (size_t i = 0; i < pause_m.nowns; i++) {
                loft_rev_own_delta *po = &pause_m.owns[i];
                loft_rev_push_own_delta(top, po->created, po->uid, po->p, po->len, po->store, po->at,
                                        po->is_arg_slot, po->old_buf);
                po->old_buf = 0;
            }
            loft_rev_moment_free(cx, &pause_m);
            top->bytes = loft_rev_moment_compute_bytes(top);
            loft_rev.ring_bytes += top->bytes;
            loft_rev.dirty_pause = 0;
        } else {
            loft_rev_seed_shadows(cx);
        }
    }

    memset(&loft_rev.pending, 0, sizeof loft_rev.pending);
    loft_rev.pending.id = ++loft_rev.next_id;
    loft_diff_step_init(&loft_rev.pending.diff);
    loft_rev_cx_capture(cx, &loft_rev.pending.cx_snap);
    loft_rev.pending_valid = 1;
    return loft_rev.pending.id;
}

void loft_crt_rev_abort_moment(void) {
    if (!loft_rev.pending_valid) return;
    loft_rev_moment_free(&loft_main_cx, &loft_rev.pending);
    loft_rev.pending_valid = 0;
}

/* Commit the pending moment after the forward step stops.  Answers the oldest `id` retained in
 * the ring (`> 0`), or `-1` when no moment could be kept (mapped store or byte ceiling). */
int64_t loft_crt_rev_commit_moment(void) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_rev.pending_valid || !loft_rev.shadows_valid) return -1;
    if (loft_rev_has_mapped_subject(cx)) {
        loft_crt_rev_clear();
        return -1;
    }
    loft_rev_moment m = loft_rev.pending;
    memset(&loft_rev.pending, 0, sizeof loft_rev.pending);
    loft_rev.pending_valid = 0;

    loft_rev_record_deltas_into(cx, &m);
    loft_diff_step_seal(&m.diff);
    m.bytes = loft_rev_moment_compute_bytes(&m);

    /* Evict oldest moments while past either `max_steps` or `max_bytes`. */
    while (loft_rev.ring_len > 0
           && (loft_rev.ring_len >= loft_rev.max_steps
               || loft_rev.ring_bytes + m.bytes > loft_rev.max_bytes)) {
        loft_rev.ring_bytes -= loft_rev.ring[0].bytes;
        loft_rev_moment_free(cx, &loft_rev.ring[0]);
        loft_rev.ring_len--;
        if (loft_rev.ring_len > 0)
            memmove(loft_rev.ring, loft_rev.ring + 1, loft_rev.ring_len * sizeof *loft_rev.ring);
    }
    if (m.bytes > loft_rev.max_bytes) {
        loft_rev_moment_free(cx, &m);
        return -1;
    }
    if (loft_rev.ring_len == loft_rev.ring_cap) {
        size_t cap = loft_rev.ring_cap ? loft_rev.ring_cap * 2 : 32;
        loft_rev.ring = (loft_rev_moment *) loft_diff_oom(
            realloc(loft_rev.ring, cap * sizeof *loft_rev.ring));
        loft_rev.ring_cap = cap;
    }
    loft_rev.ring[loft_rev.ring_len++] = m;
    loft_rev.ring_bytes += m.bytes;
    return loft_rev.ring[0].id;
}

static void loft_rev_patch_ptr_region(uint8_t *buf, uint8_t *shadow_buf, size_t byte_len) {
    if (loft_rev.nrelocs == 0 || byte_len < sizeof(uintptr_t)) return;
    /* Loft frame slots are 4-byte aligned (`stack_pos` starts at 4, `DbRef` is 12 bytes, and
     * `return_pc` is 4 bytes), so scan every 4-byte boundary. */
    for (size_t off = 0; off + sizeof(loft_str) <= byte_len; off += 4) {
        loft_str v;
        memcpy(&v, buf + off, sizeof v);
        if (!v.p) continue;
        uintptr_t p = (uintptr_t) v.p;
        for (size_t r = 0; r < loft_rev.nrelocs; r++) {
            const loft_rev_reloc *rl = &loft_rev.relocs[r];
            if (p == rl->old_base && v.len <= rl->old_len) {
                if (off + sizeof(loft_text) <= byte_len) {
                    loft_text t;
                    memcpy(&t, buf + off, sizeof t);
                    if (t.cap == rl->old_len) {
                        t.p = (char *) rl->new_base;
                        t.cap = rl->new_cap;
                        memcpy(buf + off, &t, sizeof t);
                        if (shadow_buf) memcpy(shadow_buf + off, &t, sizeof t);
                        off += sizeof(loft_text) - 4;
                        break;
                    }
                }
                v.p = (const char *) rl->new_base;
                memcpy(buf + off, &v, sizeof v);
                if (shadow_buf) memcpy(shadow_buf + off, &v, sizeof v);
                off += sizeof(loft_str) - 4;
                break;
            }
        }
    }
}

int64_t loft_crt_rev_step_back(int64_t stk_store, int64_t restored_sp) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_rev.shadows_valid || loft_rev.ring_len == 0) return 0;
    if (loft_rev.pending_valid) loft_crt_rev_abort_moment();

    /* First discard any uncommitted pause-time writes so live state == current shadows. */
    loft_rev_sync_live_to_shadows(cx);

    loft_rev_moment m = loft_rev.ring[--loft_rev.ring_len];
    loft_rev.ring_bytes -= m.bytes;

    /* 1. Revert store deltas. */
    for (size_t i = m.nstores; i > 0; i--) {
        const loft_rev_store_delta *d = &m.stores[i - 1];
        uint32_t nr = d->nr;
        loft_rev_ensure_sh_cap(nr + 1);
        if (!d->was_live && d->now_live) {
            loft_rev_release_subject_store_now(cx, nr);
            loft_diff_shadow_free(&loft_rev.store_sh[nr]);
            loft_rev_meta_free(cx, &loft_rev.meta_sh[nr]);
        } else if (d->was_live && !d->now_live) {
            loft_crt_note_subject(nr, 1);
            loft_rev_meta_apply(cx, nr, &d->old_meta);
            size_t old_bytes = (size_t) d->old_meta.size * 8;
            loft_diff256_revert(&m.diff, nr, cx->stores[nr].buf, old_bytes, &loft_rev.store_sh[nr]);
            loft_rev_meta_free(cx, &loft_rev.meta_sh[nr]);
            loft_rev_meta_capture(cx, nr, &loft_rev.meta_sh[nr]);
        } else if (d->was_live && d->now_live) {
            if (d->has_meta) {
                loft_rev_meta_apply(cx, nr, &d->old_meta);
                size_t old_bytes = (size_t) d->old_meta.size * 8;
                loft_diff256_revert(&m.diff, nr, cx->stores[nr].buf, old_bytes, &loft_rev.store_sh[nr]);
                loft_rev_meta_free(cx, &loft_rev.meta_sh[nr]);
                loft_rev_meta_capture(cx, nr, &loft_rev.meta_sh[nr]);
            } else {
                size_t cur_bytes = (size_t) cx->stores[nr].size * 8;
                loft_diff256_revert(&m.diff, nr, cx->stores[nr].buf, cur_bytes, &loft_rev.store_sh[nr]);
            }
        }
    }

    /* 2. Revert `loft_crt_tt_buf` deltas in LIFO order. */
    for (size_t i = m.ntts; i > 0; i--) {
        const loft_rev_tt_delta *td = &m.tts[i - 1];
        if (td->kind == 1) {
            /* Created during step: look up its current live buffer by `uid` (which may have been
             * relocated by a later release+step_back), remove from `loft_crt_tt_buf` and `tt_sh`,
             * and return to the pool. */
            char *cur_p = td->p;
            size_t cur_cap = td->cap;
            for (size_t k = 0; k < loft_rev.ntt_sh; k++) {
                if (loft_rev.tt_sh[k].uid == td->uid) {
                    cur_p = loft_rev.tt_sh[k].p;
                    cur_cap = loft_rev.tt_sh[k].cap;
                    loft_diff_shadow_free(&loft_rev.tt_sh[k].sh);
                    loft_rev.tt_sh[k] = loft_rev.tt_sh[--loft_rev.ntt_sh];
                    break;
                }
            }
            (void) loft_crt_tt_remove(cur_p);
            loft_rev_drop_reloc_dest((uintptr_t) cur_p);
            loft_tp_give(cx, cur_p, cur_cap);
        } else if (td->kind == 0) {
            /* Mutated in place: find in `tt_sh` by `uid` and revert chunks. */
            for (size_t k = 0; k < loft_rev.ntt_sh; k++) {
                if (loft_rev.tt_sh[k].uid == td->uid) {
                    loft_diff256_revert(&m.diff, LOFT_REV_TT_ID_BIT | td->uid,
                                        (uint8_t *) loft_rev.tt_sh[k].p,
                                        loft_rev.tt_sh[k].cap, &loft_rev.tt_sh[k].sh);
                    break;
                }
            }
        } else if (td->kind == 2) {
            /* Released during step: allocate fresh buffer, restore bytes, record relocation. */
            size_t got = td->cap;
            char *np = loft_tp_take(cx, td->cap, &got);
            memcpy(np, td->old_buf, td->cap);
            loft_crt_tt_upsert(td->store, td->at, np, got);
            if (loft_rev.ntt_sh == loft_rev.cap_tt_sh) {
                size_t cap = loft_rev.cap_tt_sh ? loft_rev.cap_tt_sh * 2 : 16;
                loft_rev.tt_sh = (loft_rev_tt_shadow *) loft_diff_oom(
                    realloc(loft_rev.tt_sh, cap * sizeof *loft_rev.tt_sh));
                loft_rev.cap_tt_sh = cap;
            }
            loft_rev_tt_shadow *ts = &loft_rev.tt_sh[loft_rev.ntt_sh++];
            memset(ts, 0, sizeof *ts);
            ts->p = np;
            ts->cap = got;
            ts->store = td->store;
            ts->at = td->at;
            ts->uid = td->uid;
            loft_diff_shadow_set(&ts->sh, (const uint8_t *) np, got);
            loft_rev_add_reloc((uintptr_t) td->p, td->cap, (uintptr_t) np, got);
        }
    }

    /* 3. Revert `loft_crt_own_strs` deltas in LIFO order. */
    for (size_t i = m.nowns; i > 0; i--) {
        const loft_rev_own_delta *od = &m.owns[i - 1];
        if (od->created) {
            char *cur_p = od->p;
            for (size_t k = 0; k < loft_rev.nown_sh; k++) {
                if (loft_rev.own_sh[k].uid == od->uid) {
                    cur_p = loft_rev.own_sh[k].p;
                    free(loft_rev.own_sh[k].copy);
                    loft_rev.own_sh[k] = loft_rev.own_sh[--loft_rev.nown_sh];
                    break;
                }
            }
            loft_crt_own_str_remove(cur_p);
            loft_rev_drop_reloc_dest((uintptr_t) cur_p);
            free(cur_p);
        } else {
            char *np = (char *) loft_diff_oom(malloc(od->len + 1));
            memcpy(np, od->old_buf, od->len + 1);
            loft_crt_own_str_add(np, od->len, od->store, od->at, od->is_arg_slot);
            if (loft_rev.nown_sh == loft_rev.cap_own_sh) {
                size_t cap = loft_rev.cap_own_sh ? loft_rev.cap_own_sh * 2 : 16;
                loft_rev.own_sh = (loft_rev_own_shadow *) loft_diff_oom(
                    realloc(loft_rev.own_sh, cap * sizeof *loft_rev.own_sh));
                loft_rev.cap_own_sh = cap;
            }
            loft_rev_own_shadow *os = &loft_rev.own_sh[loft_rev.nown_sh++];
            os->p = np;
            os->len = od->len;
            os->store = od->store;
            os->at = od->at;
            os->is_arg_slot = od->is_arg_slot;
            os->uid = od->uid;
            os->copy = (uint8_t *) loft_diff_oom(malloc(od->len + 1));
            memcpy(os->copy, np, od->len + 1);
            loft_rev_add_reloc((uintptr_t) od->p, od->len + 1, (uintptr_t) np, od->len + 1);
        }
    }

    /* 4. Restore non-store C runtime state. */
    loft_rev_cx_apply(cx, &m.cx_snap);

    /* 5. Apply any pointer relocations to the stack store and its shadow. */
    if (loft_rev.nrelocs > 0 && stk_store >= 0 && (uint32_t) stk_store < cx->nstores
        && cx->stores[stk_store].live) {
        size_t stk_total = (size_t) cx->stores[stk_store].size * 8;
        size_t hdr = (size_t) LOFT_ST_PRIMARY * 8 + 8;
        if (stk_total > hdr) {
            size_t frame_max = stk_total - hdr;
            size_t want = restored_sp > 0 ? (size_t) restored_sp + 65536u : frame_max;
            if (want > frame_max) want = frame_max;
            uint8_t *sh_p = ((uint32_t) stk_store < loft_rev.sh_cap && loft_rev.store_sh[stk_store].live)
                ? loft_rev.store_sh[stk_store].buf + hdr : 0;
            loft_rev_patch_ptr_region(cx->stores[stk_store].buf + hdr, sh_p, want);
        }
    }

    int64_t restored_id = m.id;
    loft_rev_moment_free(cx, &m);
    return restored_id;
}

int64_t loft_crt_rev_reloc_count(void) {
    return (int64_t) loft_rev.nrelocs;
}

void loft_crt_rev_patch_owned(int64_t *owned, int64_t n) {
    if (loft_rev.nrelocs == 0 || !owned || n <= 0) return;
    for (int64_t i = 0; i < n; i++) {
        uintptr_t p = (uintptr_t) owned[i];
        for (size_t r = 0; r < loft_rev.nrelocs; r++) {
            if (p == loft_rev.relocs[r].old_base) {
                owned[i] = (int64_t) loft_rev.relocs[r].new_base;
                break;
            }
        }
    }
}

void loft_crt_rev_patch_bytes(uint8_t *bytes, int64_t n, int64_t at, int64_t kind) {
    if (loft_rev.nrelocs == 0 || !bytes || n <= 0) return;
    if (kind == 24) {
        /* Exact 24-byte `loft_text` slot at `at`. */
        if (at < 0 || at + (int64_t) sizeof(loft_text) > n) return;
        loft_text t;
        memcpy(&t, bytes + at, sizeof t);
        if (!t.p || !t.cap) return;
        uintptr_t p = (uintptr_t) t.p;
        for (size_t r = 0; r < loft_rev.nrelocs; r++) {
            if (p == loft_rev.relocs[r].old_base) {
                t.p = (char *) loft_rev.relocs[r].new_base;
                t.cap = loft_rev.relocs[r].new_cap;
                memcpy(bytes + at, &t, sizeof t);
                break;
            }
        }
    } else if (kind == 16) {
        /* Exact 16-byte `loft_str` slot at `at`. */
        if (at < 0 || at + (int64_t) sizeof(loft_str) > n) return;
        loft_str v;
        memcpy(&v, bytes + at, sizeof v);
        if (!v.p) return;
        uintptr_t p = (uintptr_t) v.p;
        for (size_t r = 0; r < loft_rev.nrelocs; r++) {
            const loft_rev_reloc *rl = &loft_rev.relocs[r];
            if (p == rl->old_base && v.len <= rl->old_len) {
                v.p = (const char *) rl->new_base;
                memcpy(bytes + at, &v, sizeof v);
                break;
            }
        }
    } else {
        /* Scan 8-byte aligned slots in `bytes[0..n]` (e.g. `CoFrame.stash`). */
        loft_rev_patch_ptr_region(bytes, 0, (size_t) n);
    }
}

int64_t loft_crt_rev_ring_bytes(void) {
    return (int64_t) loft_rev.ring_bytes;
}

int64_t loft_crt_rev_ring_len(void) {
    return (int64_t) loft_rev.ring_len;
}

/* Serialize a whole-memory image of every live subject heap store (`nr != stk_store`) — its
 * slot number, allocator metadata, and all `size * 8` raw bytes of `s->buf` — plus the active
 * stack frame region and live owned text contents, so a proof test can compare every stop on
 * the way forward with every stop on the way back byte-for-byte. */
static void loft_rev_snap_put(char *out, int64_t cap, int64_t *pos, const void *src, size_t n) {
    if (*pos + (int64_t) n <= cap && out && n > 0) memcpy(out + *pos, src, n);
    *pos += (int64_t) n;
}

int64_t loft_crt_rev_subject_snapshot(char *out, int64_t cap, int64_t stk_store, int64_t sp) {
    loft_cx *cx = &loft_main_cx;
    int64_t pos = 0;
    for (uint32_t nr = 0; nr < cx->nstores; nr++) {
        const loft_store_t *s = &cx->stores[nr];
        if (!s->live || !loft_rev_is_subject_store(nr)) continue;
        if ((int64_t) nr == stk_store) {
            /* Stack store: active frame bytes `0 .. sp`, with any owned `loft_text` / `own_str`
             * raw C heap address normalized to its logical length + bytes so relocated malloc
             * addresses compare by exact content while all scalar/ref bytes compare raw. */
            uint32_t tag = 0x53544B00u | (nr & 0xFFu);
            uint32_t active = sp > 0 ? (uint32_t) sp : 0;
            size_t hdr = (size_t) LOFT_ST_PRIMARY * 8 + 8;
            size_t max_b = (size_t) s->size * 8 > hdr ? (size_t) s->size * 8 - hdr : 0;
            if (active > max_b) active = (uint32_t) max_b;
            loft_rev_snap_put(out, cap, &pos, &tag, 4);
            loft_rev_snap_put(out, cap, &pos, &active, 4);
            const uint8_t *base = s->buf + hdr;
            uint32_t off = 0;
            while (off < active) {
                if (off + sizeof(loft_text) <= active && (off & 3u) == 0) {
                    loft_text t;
                    memcpy(&t, base + off, sizeof t);
                    int is_tt = 0;
                    for (size_t k = 0; k < loft_crt_tt_n; k++) {
                        if (loft_crt_tt_buf[k].store == stk_store && loft_crt_tt_buf[k].p == t.p
                            && loft_crt_tt_buf[k].cap == t.cap && t.cap > 0) {
                            is_tt = 1;
                            break;
                        }
                    }
                    if (is_tt) {
                        uint64_t marker = UINT64_C(0x54455854534C4F54);
                        uint64_t tlen = t.len;
                        loft_rev_snap_put(out, cap, &pos, &marker, 8);
                        loft_rev_snap_put(out, cap, &pos, &tlen, 8);
                        if (t.len > 0 && t.len <= t.cap) loft_rev_snap_put(out, cap, &pos, t.p, t.len);
                        off += (uint32_t) sizeof(loft_text);
                        continue;
                    }
                }
                if (off + sizeof(loft_str) <= active && (off & 3u) == 0) {
                    loft_str v;
                    memcpy(&v, base + off, sizeof v);
                    int is_view_into_heap_text = 0;
                    if (v.p) {
                        uintptr_t vp = (uintptr_t) v.p;
                        for (size_t k = 0; k < loft_crt_tt_n; k++) {
                            uintptr_t bp = (uintptr_t) loft_crt_tt_buf[k].p;
                            size_t bc = loft_crt_tt_buf[k].cap;
                            if (bp && vp >= bp && vp < bp + bc && v.len <= bc - (size_t) (vp - bp)) {
                                is_view_into_heap_text = 1;
                                break;
                            }
                        }
                        for (size_t k = 0; !is_view_into_heap_text && k < loft_crt_own_strs_n; k++) {
                            uintptr_t bp = (uintptr_t) loft_crt_own_strs[k].p;
                            size_t bc = loft_crt_own_strs[k].len + 1;
                            if (bp && vp >= bp && vp < bp + bc && v.len <= bc - (size_t) (vp - bp)) {
                                is_view_into_heap_text = 1;
                                break;
                            }
                        }
                    }
                    if (is_view_into_heap_text) {
                        uint64_t marker = UINT64_C(0x5354525649455700);
                        uint64_t vlen = v.len;
                        loft_rev_snap_put(out, cap, &pos, &marker, 8);
                        loft_rev_snap_put(out, cap, &pos, &vlen, 8);
                        if (v.len > 0) loft_rev_snap_put(out, cap, &pos, v.p, v.len);
                        off += (uint32_t) sizeof(loft_str);
                        continue;
                    }
                }
                loft_rev_snap_put(out, cap, &pos, base + off, 1);
                off++;
            }
            continue;
        }
        uint32_t meta[11];
        meta[0] = nr;
        meta[1] = s->size;
        meta[2] = ((uint32_t) s->known << 16) | ((uint32_t) s->read_only << 8) | s->released_root;
        meta[3] = s->claims.live;
        meta[4] = s->referenced.live;
        meta[5] = s->removed.live;
        meta[6] = s->lazy_free.live;
        meta[7] = s->parked_count;
        meta[8] = s->free_root;
        meta[9] = s->wild;
        meta[10] = s->frame_holds;
        loft_rev_snap_put(out, cap, &pos, meta, sizeof meta);
        loft_rev_snap_put(out, cap, &pos, s->buf, (size_t) s->size * 8);
    }
    return pos;
}

#endif
