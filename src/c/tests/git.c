/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * lib/git's questions (loft_process.h): which words reach git, and which of them a caller has a say
 * in.  The git asked here is our own, first on the path: it answers the words it was given. */
#define LOFT_PROCESS 1
#include "check.h"
#include "loft_io.h"
#include "loft_process.h"

static loft_cx *const cx = &loft_main_cx;

#if defined(LOFT_POSIX) && defined(LOFT_PROC_HOST)
#include <sys/stat.h>

static loft_text said;
static loft_str lit(const char *s) { return loft_lit(cx, s, strlen(s)); }
/* The words of query `kind`, one on each line. */
static int64_t ask(int64_t kind, const char *a, const char *b, int64_t n) {
    int64_t code = loft_git_query(cx, kind, lit(a), lit(b), n, lit(""), &said);
    loft_push(cx, &said, "", 1);
    return code;
}
/* Which line is `word`: 0 when none is. */
static int line(const char *word) {
    size_t len = strlen(word);
    int n = 0;
    for (const char *p = said.p; *p; p = strchr(p, '\n') + 1) {
        n++;
        if (strncmp(p, word, len) == 0 && p[len] == '\n') return n;
    }
    return 0;
}

static void a_value_is_never_an_option(void) {
    static const char *const paths[2] = { "--upload-pack=evil", "-weird-name" };
    static const char *const refs[2] = { "--exec-path=/tmp", "-c" };
    static const char *const plain[4] = { "main", "HEAD~3", "v1.0", "feature/x" };
    static const int with_ref[8] = { 3, 4, 5, 8, 9, 10, 12, 12 };
    for (int i = 0; i < 2; i++) {
        SAME(ask(8, "main", paths[i], 0), 0);
        CHECK(line("--") > 0 && line(paths[i]) > line("--"), "a path follows `--`: %s", said.p);
    }
    for (int k = 0; k < 8; k++) {
        for (int i = 0; i < 2; i++) {
            SAME(ask(with_ref[k], refs[i], "", 0), -1);
            CHECK(strstr(said.p, "cannot be a git ref"), "query %d of `%s`: %s", with_ref[k], refs[i], said.p);
        }
        for (int i = 0; i < 4; i++) {
            SAME(ask(with_ref[k], plain[i], "", 0), 0);
            CHECK(strstr(said.p, plain[i]), "query %d of `%s`: %s", with_ref[k], plain[i], said.p);
        }
    }
}

static void a_caller_chooses_no_command_and_no_setting(void) {
    static const char *const reads[7] = { "rev-parse", "log", "diff", "status", "show", "rev-list", "ls-files" };
    int64_t kinds = 0;
    while (kinds < 256 && ask(kinds, "main", "some/path", 20) == 0) {
        int known = 0;
        for (int i = 0; i < 7; i++) known |= line(reads[i]) == 1;
        CHECK(known, "query %d runs `git %s", (int) kinds, said.p);
        CHECK(!line("-c") && !strstr(said.p, "--exec-path"), "query %d: %s", (int) kinds, said.p);
        kinds++;
    }
    SAME(kinds, 14);
    /* Past the last question nothing is run. */
    static const int64_t none[4] = { 14, 256, INT64_MAX, -1 };
    for (int i = 0; i < 4; i++) {
        SAME(ask(none[i], "main", "some/path", 20), -1);
        CHECK(strstr(said.p, "does not know git query"), "%s", said.p);
    }
}

static void a_count_is_a_number_in_bounds(void) {
    static const struct { int64_t given; const char *want; } c[4] = {
        { 0, "-1" }, { -5, "-1" }, { 20, "-20" }, { (int64_t) 1 << 40, "-100000" },
    };
    for (int i = 0; i < 4; i++) {
        SAME(ask(6, "", "", c[i].given), 0);
        SAME(line(c[i].want), 2);
        SAME(ask(11, "", "", c[i].given), 0);
        SAME(line(c[i].want), 2);
    }
}
#endif

int main(void) {
#if defined(LOFT_POSIX) && defined(LOFT_PROC_HOST)
    char dir[] = "/tmp/loft_git_XXXXXX", git[64], path[8192];
    CHECK(mkdtemp(dir) != 0, "a directory");
    snprintf(git, sizeof git, "%s/git", dir);
    FILE *f = fopen(git, "w");
    CHECK(f != 0, "%s", git);
    fputs("#!/bin/sh\nfor w in \"$@\"; do printf '%s\\n' \"$w\"; done\n", f);
    fclose(f);
    CHECK(chmod(git, 0755) == 0, "%s", git);
    snprintf(path, sizeof path, "%s:%s", dir, getenv("PATH") ? getenv("PATH") : "/bin:/usr/bin");
    setenv("PATH", path, 1);
    RUN(a_value_is_never_an_option);
    RUN(a_caller_chooses_no_command_and_no_setting);
    RUN(a_count_is_a_number_in_bounds);
    remove(git);
    rmdir(dir);
#endif
    DONE();
}
