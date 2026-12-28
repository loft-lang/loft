/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The sidecar of a store image (loft_image.h, loft_upgrade.h): which one lets the image be read as it
 * is, and how the layout it carries is read (`@FR-S-Gate`, `@FR-S-Format`). */
#define LOFT_UPGRADE 1
#define LOFT_JSON 1
#define LOFT_PARSE 1
#include "check.h"
#include "loft_io.h"
#include "loft_image.h"
#include "loft_json.h"
#include "loft_parse.h"
#include "loft_upgrade.h"

static loft_cx *const cx = &loft_main_cx;

/* The two tables a program writes for its converter: this unit has no type to convert. */
static const loft_ptype *loft_up_ptypes(loft_cx *cx) { (void) cx; return 0; }
static const loft_tdesc *loft_parse_types(loft_cx *cx) { (void) cx; return 0; }

#define CELLS "T\tsize=8\tstruct{k@0:integer}\nh\tsize=4\thash<T>(keys=[0],elem_size=8,placement=%s)\ninteger\tsize=8\tbase\n"

static const char *own_order(void) {
    const uint16_t one = 1;
    return *(const uint8_t *) &one ? "@endian\tlittle\n" : "@endian\tbig\n";
}
static const char *other_order(void) { return strstr(own_order(), "big") ? "@endian\tlittle\n" : "@endian\tbig\n"; }

/* ---- reading a layout ---- */

static void a_list_is_split_outside_its_brackets(void) {
    static const char line[] = "a@0:byte<-128,false>, b@1:hash<X[k, j]>, c@2:fn(a, b) -> c, d@3:struct{e@0:text, f@4:text}";
    static const char *const want[4] = { "a@0:byte<-128,false>", "b@1:hash<X[k, j]>", "c@2:fn(a, b) -> c",
                                         "d@3:struct{e@0:text, f@4:text}" };
    size_t n = 0;
    loft_span *p = loft_ld_split(cx, line, strlen(line), &n);
    SAME(n, 4);
    for (int i = 0; i < 4; i++)
        CHECK(p[i].len == strlen(want[i]) && memcmp(line + p[i].at, want[i], p[i].len) == 0, "part %d is `%.*s`", i, (int) p[i].len, line + p[i].at);
    free(p);
}

/* A collection some other build filed: the layout says so, so that nothing reads it as this build's. */
static void another_builds_placement_is_carried(void) {
    static const char *const token[2] = { "9", LOFT_PL_HASH };
    for (int i = 0; i < 2; i++) {
        char dump[512];
        loft_ld d;
        loft_ub why;
        memset(&why, 0, sizeof why);
        size_t at = (size_t) snprintf(dump, sizeof dump, "%s", own_order());
        snprintf(dump + at, sizeof dump - at, CELLS, token[i]);
        CHECK(loft_ld_parse(cx, &d, dump, &why), "%s", loft_ub_str(cx, &why));
        const loft_ln *h = &d.n[loft_ld_id(cx, &d, "h", 1)];
        CHECK(strstr(dump, h->line) != 0, "its line as it was written: %s", h->line);
        if (i == 0) CHECK(h->placement && strcmp(h->placement, "9") == 0, "token 9 was %s", h->placement ? h->placement : "dropped");
        else CHECK(!h->placement, "this build's own token is called another's: %s", h->placement);
        loft_ld_free(cx, &d);
        loft_ub_free(cx, &why);
    }
}

/* ---- the gate ---- */

static char own[512], swapped[512];
static loft_sidecar mine(const char *oldest, const char *bridge) {
    loft_sidecar s;
    memset(&s, 0, sizeof s);
    s.before_slot = s.after_slot = "";
    s.hash = 77;
    s.dump = own;
    s.oldest = oldest;
    s.bridge = bridge;
    return s;
}
/* The gate's answer to a sidecar of these header lines, layout and facts. */
static int gate(const char *head, const char *dump, const char *facts, const char *oldest, const char *bridge) {
    char text[2048];
    loft_sidecar s = mine(oldest, bridge);
    snprintf(text, sizeof text, "LOFT-DSCHEMA %s--\n%s%s", head, dump, facts);
    return loft_image_gate_text(cx, "a.store", loft_up_dup_text(cx, text), &s, "test", 1);
}

static void the_same_layout_is_read_as_it_is(void) {
    SAME(gate("v3\nhash=77\nroot=T\nslot=3\nversion=2026.12.0\n", own, "--facts--\n", "", ""), 1);
    /* One from before the release, the facts and the nullable fields were written down. */
    SAME(gate("v1\nhash=77\n", own, "", "", ""), 1);
    SAME(gate("v1\nhash=77\n", own, "", "2026.12.0", ""), 1);
}

static void another_layout_is_never_read_as_it_is(void) {
    /* Written on a host of the other byte order, be its hash the same. */
    SAME(gate("v3\nhash=77\n", swapped, "--facts--\n", "", ""), 0);
    SAME(gate("v1\nhash=77\n", swapped, "", "", ""), 0);
    SAME(gate("v3\nhash=78\n", own, "--facts--\n", "", ""), 0);
    /* Nor is one that cannot be read, or was cut off. */
    SAME(gate("v3\nhash=77\n", own, "", "", ""), 0);
    SAME(gate("v4\nhash=77\n", own, "--facts--\n", "", ""), 0);
    SAME(gate("v0\nhash=77\n", own, "--facts--\n", "", ""), 0);
    SAME(gate("v3\n", own, "--facts--\n", "", ""), 0);
    SAME(gate("v3\nhash=77\nsurprise\n", own, "--facts--\n", "", ""), 0);
}

static void a_store_older_than_the_program_reads_is_refused(void) {
    static const struct { const char *version; int want; } c[7] = {
        { "1.4.0", 0 }, { "2.2.9", 0 }, { "2.3.0", 0 }, { "2.3.1", 1 }, { "2.10.0", 1 }, { "10.0.0", 1 }, { 0, 1 },
    };
    for (int i = 0; i < 7; i++) {
        char head[80] = "v3\nhash=77\n";
        if (c[i].version) snprintf(head, sizeof head, "v3\nhash=77\nversion=%s\n", c[i].version);
        SAME(gate(head, own, "--facts--\n", "2.3.1", "2.6.0"), c[i].want);
        if (i == 0) {
            CHECK(strstr(cx->pg_refusal, "written by 1.4.0") && strstr(cx->pg_refusal, "from 2.3.1 on"), "%s", cx->pg_refusal);
            CHECK(strstr(cx->pg_refusal, "open it once with 2.6.0"), "%s", cx->pg_refusal);
        }
    }
    SAME(gate("v3\nhash=77\nversion=1.4.0\n", own, "--facts--\n", "2.3.1", ""), 0);
    CHECK(strstr(cx->pg_refusal, "with a release that reads both"), "%s", cx->pg_refusal);
}

int main(void) {
    size_t at = (size_t) snprintf(own, sizeof own, "%s", own_order());
    snprintf(own + at, sizeof own - at, CELLS, LOFT_PL_HASH);
    at = (size_t) snprintf(swapped, sizeof swapped, "%s", other_order());
    snprintf(swapped + at, sizeof swapped - at, CELLS, LOFT_PL_HASH);
    RUN(a_list_is_split_outside_its_brackets);
    RUN(another_builds_placement_is_carried);
    RUN(the_same_layout_is_read_as_it_is);
    RUN(another_layout_is_never_read_as_it_is);
    RUN(a_store_older_than_the_program_reads_is_refused);
    DONE();
}
