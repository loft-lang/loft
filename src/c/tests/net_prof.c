/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Standalone C99 unit tests for `LOFT_NET_PROFILE` in `src/c/loft_text.h` (Part 13.11c). */
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../loft_os.h"
#include "../loft_width.h"
#include "../loft_cc.h"
#include "../loft_cx.h"
#include "../loft_text.h"

static int g_passed = 0;
static int g_failed = 0;

#define CHECK(cond, msg) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: %s (%s)\n", __FILE__, __LINE__, msg, #cond); \
        g_failed++; \
    } else { \
        g_passed++; \
    } \
} while (0)

static void set_np_env(const char *val) {
#if defined(_WIN32)
    _putenv_s("LOFT_NET_PROFILE", val ? val : "");
#else
    if (val) setenv("LOFT_NET_PROFILE", val, 1);
    else unsetenv("LOFT_NET_PROFILE");
#endif
    loft_net_prof_clear_all();
}

static FILE *open_mem_sink(char *path_out, size_t cap) {
    static int seq = 0;
    const char *td = getenv("LOFT_TMPDIR");
    if (!td || !*td) td = getenv("TMPDIR");
    if (!td || !*td) td = getenv("TEMP");
    if (!td || !*td) td = ".";
    snprintf(path_out, cap, "%s/loft_np_c_test_%d.txt", td, ++seq);
    return fopen(path_out, "w+b");
}

static size_t read_sink(FILE *f, char *buf, size_t cap) {
    fflush(f);
    fseek(f, 0, SEEK_SET);
    size_t n = fread(buf, 1, cap - 1, f);
    buf[n] = '\0';
    return n;
}

static void test_unarmed_is_silent(void) {
    char p[512], buf[4096];
    set_np_env(0);
    CHECK(!loft_net_prof_enabled(), "unarmed when unset");
    loft_net_prof_record("test/send", 4000, LOFT_NP_OK, 20000, 1500);
    FILE *f = open_mem_sink(p, sizeof p);
    CHECK(f != 0, "open sink");
    loft_net_prof_report_to(f);
    CHECK(read_sink(f, buf, sizeof buf) == 0, "unarmed emits nothing");
    fclose(f);
    remove(p);
}

static void test_armed_empty_notice_prints_once(void) {
    char p[512], buf[4096];
    set_np_env("1");
    CHECK(loft_net_prof_enabled(), "armed when set to 1");
    FILE *f = open_mem_sink(p, sizeof p);
    CHECK(f != 0, "open sink");
    loft_net_prof_report_to(f);
    size_t first = read_sink(f, buf, sizeof buf);
    CHECK(strstr(buf, "[net-profile] armed, and no socket operation was recorded.") != 0, "empty banner");
    CHECK(strstr(buf, "the sockets the RUNTIME owns") != 0, "names runtime reach");
    CHECK(strstr(buf, "net_profile::time") != 0, "names library hook");
    loft_net_prof_report_to(f);
    size_t second = read_sink(f, buf, sizeof buf);
    CHECK(second == first, "empty banner printed at most once");
    fclose(f);
    remove(p);
}

static void test_stamps_volume_and_near_miss(void) {
    char p[512], tp[512], buf[4096], tbuf[4096];
    set_np_env("trace");
    CHECK(loft_net_prof_mode() == 2, "trace mode");
    FILE *tf = open_mem_sink(tp, sizeof tp);
    CHECK(tf != 0, "open trace sink");
    loft_np_trace_stream = tf;

    uint64_t m0 = loft_net_prof_mono_us();
    uint64_t before = loft_net_prof_wall_us();
    loft_net_prof_record("test/send", 4000, LOFT_NP_OK, 20000, 1500);
    loft_net_prof_record("test/near", 19000, LOFT_NP_OK, 20000, 8);
    loft_net_prof_record("test/accept", 500, LOFT_NP_OK, 0, 0);
    loft_net_prof_record("test/near", 20000, LOFT_NP_TIMED_OUT, 20000, 0);
    uint64_t after = loft_net_prof_wall_us();
    uint64_t m1 = loft_net_prof_mono_us();
    loft_np_trace_stream = 0;

    CHECK(m1 >= m0, "monotonic clock non-decreasing");
    CHECK(after >= before && before > 1500000000000000ull, "wall clock is Unix epoch microseconds");
    read_sink(tf, tbuf, sizeof tbuf);
    CHECK(strstr(tbuf, "dur=4000us test/send Ok budget=20000us bytes=1500\n") != 0, "trace line send");
    CHECK(strstr(tbuf, "dur=19000us test/near Ok budget=20000us bytes=8\n") != 0, "trace line near");
    CHECK(strstr(tbuf, "dur=500us test/accept Ok\n") != 0, "trace line accept without budget/bytes");
    CHECK(strstr(tbuf, "dur=20000us test/near TimedOut budget=20000us\n") != 0, "trace line timeout");
    fclose(tf);
    remove(tp);

    FILE *f = open_mem_sink(p, sizeof p);
    CHECK(f != 0, "open report sink");
    loft_net_prof_report_to(f);
    read_sink(f, buf, sizeof buf);
    CHECK(strstr(buf, "[net-profile] socket operations by site") != 0, "summary header");
    const char *a = strstr(buf, "test/accept");
    const char *n = strstr(buf, "test/near");
    const char *s = strstr(buf, "test/send");
    CHECK(a && n && s && a < n && n < s, "sites sorted alphabetically");
    CHECK(strstr(buf, "1 /20000us") != 0, "19ms of 20ms flagged as 1 near miss (timeout not counted as near miss)");
    CHECK(strstr(buf, "0 /20000us") != 0, "4ms of 20ms has 0 near misses");
    CHECK(strstr(buf, "1 site(s) completed within 50% of a deadline") != 0, "near-miss warning footer");
    fclose(f);
    remove(p);
    set_np_env(0);
}

int main(void) {
    test_unarmed_is_silent();
    test_armed_empty_notice_prints_once();
    test_stamps_volume_and_near_miss();
    if (g_failed) {
        printf("FAILED net_prof: %d failed, %d passed\n", g_failed, g_passed);
        return 1;
    }
    printf("%d passed\n", g_passed);
    return 0;
}
