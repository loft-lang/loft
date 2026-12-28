/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * A store bound to a file (loft_mapped.h, `@FR-S-Mapped`): what opening one does to the file's bytes. */
#include "check.h"
#include "loft_io.h"
#include "loft_mapped.h"

static loft_cx *const cx = &loft_main_cx;

static char t_path[512];

static uint8_t *bytes_of(size_t *n) {
    FILE *f = fopen(t_path, "rb");
    CHECK(f, "%s", t_path);
    fseek(f, 0, SEEK_END);
    *n = (size_t) ftell(f);
    rewind(f);
    uint8_t *b = (uint8_t *) malloc(*n);
    CHECK(fread(b, 1, *n, f) == *n);
    fclose(f);
    return b;
}

static loft_store_t *opened(int read_surface) {
    loft_store_t *s = (loft_store_t *) calloc(1, sizeof *s);
    SAME(loft_st_open_mapped(cx, s, t_path, read_surface), 1);
    return s;
}

static void closed(loft_store_t *s) {
    loft_st_close_mapped(cx, s);
    free(s->claims.bits);
    free(s->referenced.bits);
    free(s->removed.bits);
    free(s->lazy_free.bits);
    free(s->parked_set.bits);
    free(s->placed);
    free(s);
}

/* A file with free blocks between its records and one at its end. */
static void written(void) {
    const char *dir = getenv("TMPDIR");
    snprintf(t_path, sizeof t_path, "%s/loft_mapped_%ld.store", dir && *dir ? dir : ".", (long) clock());
    remove(t_path);
    loft_store_t *s = opened(0);
    uint32_t recs[24];
    for (int i = 0; i < 24; i++) recs[i] = loft_st_claim(cx, s, 6);
    for (int i = 0; i < 24; i += 2) loft_st_delete(cx, s, recs[i]);
    loft_st_delete(cx, s, recs[23]);
    closed(s);
}

/* Is the file the same after it was opened and closed? */
static int kept_by_opening(int read_surface) {
    size_t n, m;
    written();
    uint8_t *before = bytes_of(&n);
    loft_store_t *s = opened(read_surface);
    SAME(s->read_only, read_surface);
    closed(s);
    uint8_t *after = bytes_of(&m);
    int same = n == m && !memcmp(before, after, n);
    free(before);
    free(after);
    remove(t_path);
    return same;
}

/* A shared bundle is mapped by every process that loads it, so a byte written while opening reaches
 * them all: processes starting at once crashed on each other's links. */
static void a_read_surface_writes_nothing_to_its_file(void) {
    CHECK(kept_by_opening(1), "opening a read surface changed its file");
    CHECK(!kept_by_opening(0), "an ordinary open builds its free tree in the file");
}

/* What was written is there again, and the free blocks are used before the file grows. */
static void a_file_goes_on_where_it_was_left(void) {
    written();
    loft_store_t *s = opened(0);
    uint32_t size = s->size;
    loft_usage u = loft_st_usage(cx, s);
    CHECK(u.walk_complete, "the blocks tile the file");
    SAME(loft_st_claim(cx, s, 6), 1);
    SAME(s->size, size);
    closed(s);
    remove(t_path);
}

int main(void) {
    RUN(a_read_surface_writes_nothing_to_its_file);
    RUN(a_file_goes_on_where_it_was_left);
    DONE();
}
