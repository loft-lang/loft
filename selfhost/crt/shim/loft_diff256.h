/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Differential store reverse-stepping (@PLN254 Part 13.11a): one 256-byte block comparison
 * routine in plain C99.  Beside each live store of a debugged program stands one shadow copy as
 * it was at the last stop; at the next stop the two are compared in 256-byte blocks, each block
 * that differs is recorded with its old bytes, and the shadow takes the new bytes.  Stepping
 * back writes the recorded chunks back into both the live store and its shadow. */
#ifndef LOFT_DIFF256_H
#define LOFT_DIFF256_H

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LOFT_DIFF_BLOCK 256u

typedef struct loft_diff_shadow {
    uint8_t *buf;
    size_t len;
    size_t cap;
    uint8_t live;
} loft_diff_shadow;

typedef struct loft_diff_chunk {
    uint32_t id;
    size_t offset;
    size_t len;
    size_t data_off;
} loft_diff_chunk;

typedef struct loft_diff_step {
    loft_diff_chunk *chunks;
    size_t nchunks;
    size_t cap_chunks;
    uint8_t *data;
    size_t data_len;
    size_t data_cap;
} loft_diff_step;

static void *loft_diff_oom(void *p) {
    if (!p) {
        fputs("loft: out of memory\n", stderr);
        abort();
    }
    return p;
}

static void loft_diff_shadow_reserve(loft_diff_shadow *sh, size_t need) {
    if (need <= sh->cap) return;
    size_t cap = sh->cap ? sh->cap * 2 : (need < LOFT_DIFF_BLOCK ? LOFT_DIFF_BLOCK : need);
    while (cap < need) cap *= 2;
    sh->buf = (uint8_t *) loft_diff_oom(realloc(sh->buf, cap));
    sh->cap = cap;
}

static void loft_diff_shadow_set(loft_diff_shadow *sh, const uint8_t *src, size_t len) {
    if (len > 0) {
        loft_diff_shadow_reserve(sh, len);
        memcpy(sh->buf, src, len);
    }
    sh->len = len;
    sh->live = 1;
}

static void loft_diff_shadow_free(loft_diff_shadow *sh) {
    free(sh->buf);
    sh->buf = 0;
    sh->len = 0;
    sh->cap = 0;
    sh->live = 0;
}

static void loft_diff_step_init(loft_diff_step *st) {
    memset(st, 0, sizeof *st);
}

static void loft_diff_step_free(loft_diff_step *st) {
    free(st->chunks);
    free(st->data);
    memset(st, 0, sizeof *st);
}

static size_t loft_diff_step_push_bytes(loft_diff_step *st, const uint8_t *bytes, size_t len) {
    size_t off = st->data_len;
    if (len == 0) return off;
    if (off + len > st->data_cap) {
        size_t cap = st->data_cap ? st->data_cap * 2 : (len < LOFT_DIFF_BLOCK ? LOFT_DIFF_BLOCK : len);
        while (cap < off + len) cap *= 2;
        st->data = (uint8_t *) loft_diff_oom(realloc(st->data, cap));
        st->data_cap = cap;
    }
    memcpy(st->data + off, bytes, len);
    st->data_len = off + len;
    return off;
}

static void loft_diff_step_push(loft_diff_step *st, uint32_t id, size_t offset, const uint8_t *old_bytes, size_t len) {
    if (len == 0) return;
    if (st->nchunks == st->cap_chunks) {
        size_t cap = st->cap_chunks ? st->cap_chunks * 2 : 4;
        st->chunks = (loft_diff_chunk *) loft_diff_oom(realloc(st->chunks, cap * sizeof *st->chunks));
        st->cap_chunks = cap;
    }
    size_t data_off = loft_diff_step_push_bytes(st, old_bytes, len);
    loft_diff_chunk *c = &st->chunks[st->nchunks++];
    c->id = id;
    c->offset = offset;
    c->len = len;
    c->data_off = data_off;
}

/* Trim unused growth slack once a step record is complete so a four-byte mutation keeps under 1 KB. */
static void loft_diff_step_seal(loft_diff_step *st) {
    if (st->nchunks == 0) {
        free(st->chunks);
        st->chunks = 0;
        st->cap_chunks = 0;
    } else if (st->cap_chunks > st->nchunks) {
        loft_diff_chunk *c = (loft_diff_chunk *) realloc(st->chunks, st->nchunks * sizeof *c);
        if (c) {
            st->chunks = c;
            st->cap_chunks = st->nchunks;
        }
    }
    if (st->data_len == 0) {
        free(st->data);
        st->data = 0;
        st->data_cap = 0;
    } else if (st->data_cap > st->data_len) {
        uint8_t *d = (uint8_t *) realloc(st->data, st->data_len);
        if (d) {
            st->data = d;
            st->data_cap = st->data_len;
        }
    }
}

static size_t loft_diff_step_bytes(const loft_diff_step *st) {
    return sizeof(*st) + st->cap_chunks * sizeof(loft_diff_chunk) + st->data_cap;
}

/* Compare `cur` (`cur_len` bytes) against `sh` in 256-byte blocks:
 *   - Every differing block in `0 .. min(cur_len, sh->len)` appends `(id, off, blk, old_bytes)`
 *     to `st` and copies the new bytes into `sh->buf`.
 *   - If `cur_len < sh->len` (shrank), appends the removed tail `(id, cur_len, sh->len - cur_len)`
 *     and updates `sh->len = cur_len`.
 *   - If `cur_len > sh->len` (grew), extends `sh->buf` with `cur[sh->len .. cur_len]` and updates
 *     `sh->len = cur_len`.
 * Writes the pre-step length into `*out_old_len` when non-null and answers how many chunks were
 * recorded for `id`. */
static size_t loft_diff256_compare(loft_diff_step *st, uint32_t id, const uint8_t *cur, size_t cur_len,
                                   loft_diff_shadow *sh, size_t *out_old_len) {
    size_t old_len = sh->len;
    size_t common = cur_len < old_len ? cur_len : old_len;
    size_t before = st->nchunks;
    size_t off;
    if (out_old_len) *out_old_len = old_len;
    for (off = 0; off < common; off += LOFT_DIFF_BLOCK) {
        size_t blk = common - off < LOFT_DIFF_BLOCK ? common - off : LOFT_DIFF_BLOCK;
        if (memcmp(cur + off, sh->buf + off, blk) != 0) {
            loft_diff_step_push(st, id, off, sh->buf + off, blk);
            memcpy(sh->buf + off, cur + off, blk);
        }
    }
    if (cur_len < old_len) {
        loft_diff_step_push(st, id, cur_len, sh->buf + cur_len, old_len - cur_len);
        sh->len = cur_len;
    } else if (cur_len > old_len) {
        loft_diff_shadow_reserve(sh, cur_len);
        memcpy(sh->buf + old_len, cur + old_len, cur_len - old_len);
        sh->len = cur_len;
    }
    sh->live = 1;
    return st->nchunks - before;
}

/* Write all recorded chunks for `id` back into `cur` (already sized to at least `old_len` bytes)
 * and into `sh` in reverse chunk order, restoring both to `old_len` bytes. */
static void loft_diff256_revert(const loft_diff_step *st, uint32_t id, uint8_t *cur, size_t old_len,
                                loft_diff_shadow *sh) {
    size_t i;
    if (old_len > sh->cap) loft_diff_shadow_reserve(sh, old_len);
    sh->len = old_len;
    sh->live = 1;
    for (i = st->nchunks; i > 0; i--) {
        const loft_diff_chunk *c = &st->chunks[i - 1];
        if (c->id != id) continue;
        if (c->offset + c->len > old_len) continue;
        const uint8_t *old_bytes = st->data + c->data_off;
        memcpy(cur + c->offset, old_bytes, c->len);
        memcpy(sh->buf + c->offset, old_bytes, c->len);
    }
}

#endif
