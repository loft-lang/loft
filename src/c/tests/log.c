/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The log of a running program (loft_log.h): the record each kind of fault leaves in a production run,
 * and the limit on what one place may write in a minute. */
#define LOFT_MAX_CALL_DEPTH 10000
#define LOFT_STACK_OVERFLOW_HELP "help: fewer calls"
#include "check.h"
#include "loft_io.h"
#include "loft_log.h"

static loft_cx *const cx = &loft_main_cx;

/* ---- a log of its own for each test ---- */

static char t_dir[512], t_conf[560], t_log[560];

static void write_conf(const char *text) {
    FILE *f = fopen(t_conf, "wb");
    CHECK(f != 0, "%s", t_conf);
    fputs(text, f);
    fclose(f);
}

/* The settings are read from `conf` below `[log]`. */
static void logging(const char *conf) {
    char text[1024];
    loft_log_forget(cx);
    remove(t_log);
    snprintf(text, sizeof text, "[log]\nfile = \"%s\"\n%s", t_log, conf);
    write_conf(text);
    setenv("LOFT_LOG_CONF", t_conf, 1);
    cx->in_test = 0;
    loft_fault_logger = loft_log_production_fault;
    loft_warn_logger = loft_log_warn;
    LOFT_PUB_SET(loft_had_fatal, 0);
}

static char t_text[1 << 16];
static const char *logged(void) {
    FILE *f = fopen(t_log, "rb");
    size_t n = f ? fread(t_text, 1, sizeof t_text - 1, f) : 0;
    t_text[n] = 0;
    if (f) fclose(f);
    return t_text;
}
static int times(const char *what) {
    int n = 0;
    for (const char *p = logged(); (p = strstr(p, what)) != 0; p += strlen(what)) n++;
    return n;
}
/* One record: `<utc> <SEV>  <file>:<line>  <message>`. */
#define RECORD(line) CHECK(times(line "\n") == 1, "`%s` in\n%s", line, logged())
static loft_str str(const char *s) { return loft_lit(cx, s, strlen(s)); }

#define PRODUCTION "level = info\nproduction = true\n"

/* ---- the kinds of fault ---- */

static void a_panic_is_fatal_and_the_run_goes_on(void) {
    logging(PRODUCTION);
    loft_panic(cx, str("boom"), str("game.loft"), 7);
    RECORD("Z FATAL  game.loft:7  [user_panic] panic: boom");
    SAME(loft_had_fatal, 1);
}

static void a_failed_assertion_is_an_error(void) {
    logging(PRODUCTION);
    loft_assert(cx, 1, str("holds"), str("game.loft"), 8);
    SAME(times("holds"), 0);
    SAME(loft_had_fatal, 0);
    loft_assert(cx, 0, str("x == 5"), str("game.loft"), 9);
    RECORD("Z ERROR  game.loft:9  [assertion_failed] assertion failed: x == 5");
    SAME(loft_had_fatal, 1);
}

/* A fault that answers null is a warning, and no fault of the run (`@C80`). */
static void a_fault_that_answers_null_is_a_warning(void) {
    logging(PRODUCTION);
    SAME(loft_div_at(cx, 10, 0, "game.loft", 11), LOFT_NULL);
    loft_index_miss(cx, 5, 3, "game.loft", 12);
    loft_index_miss(cx, -7, 3, "game.loft", 13);
    RECORD("Z WARN   game.loft:11  [divide_by_zero] divide by zero");
    RECORD("Z WARN   game.loft:12  [index_out_of_bounds] index 5 out of bounds for length 3");
    RECORD("Z WARN   game.loft:13  [negative_index] negative index -7");
    SAME(loft_had_fatal, 0);
}

static void a_call_too_many(void) { loft_stack_overflow(cx, "game.loft", 20); }
/* The refused call has no answer: the run stops, its record written (loft#3146). */
static void a_call_too_many_is_logged_and_stops(void) {
#if defined(LOFT_POSIX)
    logging(PRODUCTION);
    STOPS(a_call_too_many, "error: call stack overflow");
    SAME(times("Z FATAL  game.loft:20  [stack_overflow] call stack overflow"), 1);
    logging("level = info\n");
    STOPS(a_call_too_many, "error: call stack overflow");
    SAME(strlen(logged()), 0);
#else
    (void) a_call_too_many;
#endif
}

static void a_place_nobody_knows_is_logged_all_the_same(void) {
    logging(PRODUCTION);
    loft_panic(cx, str("somewhere"), str(""), 0);
    RECORD("Z FATAL  :0  [user_panic] panic: somewhere");
}

/* ---- outside production ---- */

static void panics(void) { loft_panic(cx, str("oops"), str("game.loft"), 7); }
static void fails(void) { loft_assert(cx, 0, str("x == 5"), str("game.loft"), 8); }
static void fails_somewhere(void) { loft_assert(cx, 0, str("x == 5"), str(""), 0); }
static void a_halt_says_what_and_where(void) {
#if defined(LOFT_POSIX)
    logging("level = info\n");
    STOPS(panics, "error: panic: oops\n");
    CHECK(strstr(t_said, "--> game.loft:7:1"), "%s", t_said);
    STOPS(fails, "error: assertion failed: x == 5\n");
    CHECK(strstr(t_said, "--> game.loft:8:1"), "%s", t_said);
    STOPS(fails_somewhere, "error: assertion failed: x == 5\n");
    CHECK(!strstr(t_said, "-->"), "%s", t_said);
    SAME(strlen(logged()), 0);
#else
    (void) panics;
    (void) fails;
    (void) fails_somewhere;
#endif
}

/* ---- what one place may write ---- */

static void their_window_is_over(loft_cx *c) {
    for (uint32_t i = 0; i < c->log_counts.cap; i++)
        if (c->log_counts.at[i].file) c->log_counts.at[i].window_us -= LOFT_LOG_WINDOW_US + 1000000;
}
static void warned(loft_cx *c, const char *m, int line) { loft_log_record(c, LOFT_SEV_WARN, str(m), str("a.loft"), line); }
#define LIMITED(n) logging("level = info\n[rotation]\ndaily = false\n[rate_limit]\nper_site = " #n "\n")

static void a_repeated_fault_is_held_to_its_limit(void) {
    logging(PRODUCTION "[rate_limit]\nper_site = 2\n");
    for (int i = 0; i < 5; i++) loft_div_at(cx, 10, 0, "game.loft", 11);
    SAME(times("[divide_by_zero]"), 2);
    loft_div_at(cx, 10, 0, "game.loft", 12);
    SAME(times("[divide_by_zero]"), 3);
}

/* A run that logs from ever new places keeps no more of them than one window saw. */
static void the_places_of_an_old_window_are_dropped(void) {
    uint32_t most = 0;
    LIMITED(2);
    for (int line = 0; line < 20000; line++) {
        warned(cx, "m", line);
        their_window_is_over(cx);
        if (cx->log_counts.cap > most) most = cx->log_counts.cap;
    }
    CHECK(most < 100, "the table grew to %u", most);
}

static void a_dropped_place_says_what_it_held_back(void) {
    LIMITED(2);
    for (int i = 0; i < 5; i++) loft_log_record(cx, LOFT_SEV_ERROR, str("m"), str("a.loft"), 1);
    their_window_is_over(cx);
    for (int line = 2; line < 100; line++) warned(cx, "m", line);
    SAME(times("ERROR  a.loft:1  [suppressed 3 identical messages"), 1);
}

static const loft_log_rate *at_line(loft_cx *c, loft_word line) {
    return loft_log_slot(c, &c->log_counts, loft_log_hash(c, "a.loft", line), "a.loft", line);
}
static void a_join_adds_only_what_the_worker_logged(void) {
    static loft_cx worker[3];
    LIMITED(5);
    memset(worker, 0, sizeof worker);
    for (int i = 0; i < 3; i++) warned(cx, "m", 1);
    for (int w = 0; w < 2; w++) loft_log_counts_start(cx, &worker[w]);
    for (int w = 0; w < 2; w++)
        for (int i = 0; i < 4; i++) warned(&worker[w], "m", 1);
    for (int w = 0; w < 2; w++) {
        loft_log_counts_join(cx, &worker[w].log_counts);
        loft_log_end(&worker[w]);
    }
    /* 3 of its own, 2 of each worker, 2 held back in each. */
    SAME(at_line(cx, 1)->count, 7);
    SAME(at_line(cx, 1)->suppressed, 4);
    SAME(times("  m\n"), 7);
    /* A place whose window is over is not handed to a worker. */
    their_window_is_over(cx);
    loft_log_counts_start(cx, &worker[2]);
    SAME(worker[2].log_counts.n, 0);
    /* The worker opens the next window: the notice of the one before is written at the join. */
    warned(&worker[2], "next", 1);
    SAME(times("[suppressed"), 0);
    loft_log_counts_join(cx, &worker[2].log_counts);
    loft_log_end(&worker[2]);
    SAME(at_line(cx, 1)->count, 1);
    SAME(at_line(cx, 1)->suppressed, 0);
    SAME(times("[suppressed 4 identical messages"), 1);
}

/* ---- the settings ---- */

static void at_every_level(void) {
    loft_log_record(cx, LOFT_SEV_INFO, str("an info"), str("a.loft"), 1);
    loft_log_record(cx, LOFT_SEV_WARN, str("a warn"), str("a.loft"), 2);
    loft_log_record(cx, LOFT_SEV_ERROR, str("an error"), str("a.loft"), 3);
    loft_log_record(cx, LOFT_SEV_FATAL, str("a fatal"), str("a.loft"), 4);
}

/* A message below the level is left out; the others name their own. */
static void a_level_leaves_out_what_is_below_it(void) {
    static const char *const LEVEL[4] = { "info", "warn", "error", "fatal" };
    static const char *const LINE[4] = { "INFO   a.loft:1  an info", "WARN   a.loft:2  a warn",
                                         "ERROR  a.loft:3  an error", "FATAL  a.loft:4  a fatal" };
    for (int level = 0; level < 4; level++) {
        char conf[64];
        snprintf(conf, sizeof conf, "level = %s\n", LEVEL[level]);
        logging(conf);
        at_every_level();
        for (int i = 0; i < 4; i++) CHECK(times(LINE[i]) == (i >= level), "level %s, `%s` in\n%s", LEVEL[level], LINE[i], logged());
    }
}

/* The log as large as its limit goes aside as `log.1.txt`, the one before it as `log.2.txt`, and the
 * oldest goes: with three files there are the log and two archives. */
static void a_full_log_goes_aside(void) {
    char aside[3][600], text[64];
    for (int i = 0; i < 3; i++) snprintf(aside[i], sizeof aside[i], "%s/log.%d.txt", t_dir, i + 1);
    logging("level = info\n[rotation]\ndaily = false\nmax_files = 3\n[rate_limit]\nper_site = 0\n");
    warned(cx, "message 0", 1);
    loft_log_settings(cx)->max_size = 10;
    for (int i = 1; i < 5; i++) {
        snprintf(text, sizeof text, "message %d", i);
        warned(cx, text, 1);
    }
    SAME(times("message"), 1);
    SAME(times("message 4"), 1);
    for (int i = 0; i < 3; i++) {
        FILE *f = fopen(aside[i], "rb");
        size_t n = f ? fread(t_text, 1, sizeof t_text - 1, f) : 0;
        t_text[n] = 0;
        if (f) fclose(f);
        snprintf(text, sizeof text, "message %d", 3 - i);
        if (i < 2) CHECK(strstr(t_text, text) != 0, "%s holds\n%s", aside[i], t_text);
        else CHECK(f == 0, "a third archive, %s", aside[i]);
        remove(aside[i]);
    }
}

/* Without settings the log is `.loft/log.txt` beside the program, from a warning up; the settings named
 * and not there are no others. */
static void without_settings_the_log_is_beside_the_program(void) {
    char place[600], keep[560];
    const char *was = loft_anchor;
    logging("");
    remove(t_conf);
    loft_anchor = t_dir;
    snprintf(place, sizeof place, "%s/.loft", t_dir);
    mkdir(place, 0700);
    snprintf(place, sizeof place, "%s/.loft/log.txt", t_dir);
    snprintf(keep, sizeof keep, "%s", t_log);
    snprintf(t_log, sizeof t_log, "%s", place);
    at_every_level();
    SAME(times("a.loft:"), 3);
    SAME(times("an info"), 0);
    loft_log_forget(cx);
    remove(place);
    snprintf(place, sizeof place, "%s/.loft", t_dir);
    rmdir(place);
    snprintf(t_log, sizeof t_log, "%s", keep);
    loft_anchor = was;
}

int main(void) {
    const char *tmp = getenv("TMPDIR");
    snprintf(t_dir, sizeof t_dir, "%s/loft_log_%ld", tmp && *tmp ? tmp : "/tmp", (long) getpid());
    mkdir(t_dir, 0700);
    snprintf(t_conf, sizeof t_conf, "%s/log.conf", t_dir);
    snprintf(t_log, sizeof t_log, "%s/log.txt", t_dir);
    RUN(a_panic_is_fatal_and_the_run_goes_on);
    RUN(a_failed_assertion_is_an_error);
    RUN(a_fault_that_answers_null_is_a_warning);
    RUN(a_call_too_many_is_logged_and_stops);
    RUN(a_place_nobody_knows_is_logged_all_the_same);
    RUN(a_halt_says_what_and_where);
    RUN(a_repeated_fault_is_held_to_its_limit);
    RUN(the_places_of_an_old_window_are_dropped);
    RUN(a_dropped_place_says_what_it_held_back);
    RUN(a_join_adds_only_what_the_worker_logged);
    RUN(a_level_leaves_out_what_is_below_it);
    RUN(a_full_log_goes_aside);
    RUN(without_settings_the_log_is_beside_the_program);
    loft_log_forget(cx);
    remove(t_log);
    remove(t_conf);
    rmdir(t_dir);
    DONE();
}
