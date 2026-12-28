/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * What a program fetches over a network (loft_net.h) from a host that is busy, that has no such file,
 * and that answers more than was asked for; and the bytes the web library packs (loft_web.h). */
#define LOFT_NET 1
#define LOFT_WEB 1
#include "check.h"
#include "loft_io.h"
#include "loft_image.h"
#include "loft_sock.h"
#include "loft_https.h"
#include "loft_paged.h"
#include "loft_radix_walk.h"
#include "loft_paged_load.h"
#include "loft_net.h"
/* The component's own reading of a byte: a program's unit has one by the same name (loft_rt.h). */
#define loft_web_byte_at loft_component_byte_at
#include "loft_web.h"
#undef loft_web_byte_at

static loft_cx *const cx = &loft_main_cx;

#if defined(LOFT_POSIX)
#include <sys/mman.h>

/* ---- a host of our own: the statuses it answers, one for each request, the last ever after ---- */

static struct { int asked; } *t_seen; /* shared with the host, which counts */
static char t_url[64];
static pid_t t_host;

static void host(const int *statuses, int n, size_t body) {
    int at = socket(AF_INET, SOCK_STREAM, 0), one = 1;
    struct sockaddr_in a;
    socklen_t len = sizeof a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    CHECK(at >= 0 && setsockopt(at, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one) == 0, "a socket");
    CHECK(bind(at, (struct sockaddr *) &a, sizeof a) == 0 && listen(at, 8) == 0, "listening");
    CHECK(getsockname(at, (struct sockaddr *) &a, &len) == 0, "its port");
    snprintf(t_url, sizeof t_url, "http://127.0.0.1:%d/file", (int) ntohs(a.sin_port));
    t_seen->asked = 0;
    fflush(stdout);
    t_host = fork();
    if (t_host != 0) {
        close(at);
        return;
    }
    for (;;) {
        char in[4096], head[256];
        size_t got = 0;
        ssize_t k;
        int c = accept(at, 0, 0);
        if (c < 0) _exit(1);
        while (got + 1 < sizeof in && (k = read(c, in + got, sizeof in - 1 - got)) > 0) {
            got += (size_t) k;
            in[got] = 0;
            if (strstr(in, "\r\n\r\n")) break;
        }
        int status = statuses[t_seen->asked < n ? t_seen->asked : n - 1];
        t_seen->asked++;
        size_t send = status == 200 ? body : 0;
        int h = snprintf(head, sizeof head, "HTTP/1.1 %d X\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n", status, send);
        if (write(c, head, (size_t) h) != h) _exit(1);
        while (send > 0) {
            char piece[512];
            size_t m = send < sizeof piece ? send : sizeof piece;
            memset(piece, 'x', m);
            if ((k = write(c, piece, m)) <= 0) break;
            send -= (size_t) k;
        }
        close(c);
    }
}
static void host_gone(void) {
    kill(t_host, SIGKILL);
    waitpid(t_host, 0, 0);
}

static loft_bytes t_body;
static char t_why[512];
/* One fetch of a host that answers so: whether it brought a body. */
static int fetched(const int *statuses, int n, size_t body) {
    host(statuses, n, body);
    t_why[0] = 0;
    int ok = loft_fetch(cx, t_url, &t_body, t_why, sizeof t_why);
    host_gone();
    return ok;
}

static void a_busy_host_is_asked_again(void) {
    static const int busy_once[2] = { 503, 200 }, busy[1] = { 504 };
    CHECK(fetched(busy_once, 2, 5), "%s", t_why);
    SAME(t_body.n, 5);
    CHECK(memcmp(t_body.p, "xxxxx", 5) == 0, "the body");
    SAME(t_seen->asked, 2);
    free(t_body.p);
    /* Three times in all, and then the request failed: nothing was said of the file. */
    CHECK(!fetched(busy, 1, 5), "a busy host has no body");
    CHECK(strstr(t_why, "status code 504"), "%s", t_why);
    SAME(t_seen->asked, 3);
    SAME(cx->fetch_absent, 0);
}

static void a_host_that_has_no_such_file_is_asked_once(void) {
    static const int none[3] = { 404, 403, 410 }, broken[1] = { 500 };
    for (int i = 0; i < 3; i++) {
        CHECK(!fetched(none + i, 1, 0), "no body");
        SAME(cx->fetch_absent, 1);
        SAME(t_seen->asked, 1);
    }
    CHECK(!fetched(broken, 1, 0), "no body");
    SAME(cx->fetch_absent, 0);
    SAME(t_seen->asked, 1);
}

static void a_body_past_the_limit_is_refused_whole(void) {
    static const int ok[1] = { 200 };
    setenv("LOFT_MAX_DOWNLOAD", "1000", 1);
    CHECK(fetched(ok, 1, 1000), "a body at the limit: %s", t_why);
    SAME(t_body.n, 1000);
    free(t_body.p);
    CHECK(!fetched(ok, 1, 1001), "one byte past the limit");
    SAME(t_body.n, 0);
    CHECK(strstr(t_why, "larger than the 1000 B download ceiling") && strstr(t_why, "LOFT_MAX_DOWNLOAD"), "%s", t_why);
    setenv("LOFT_MAX_DOWNLOAD", "1K", 1);
    CHECK(fetched(ok, 1, 1024), "%s", t_why);
    free(t_body.p);
    CHECK(!fetched(ok, 1, 200000), "far past it");
    /* 0 is no limit, and what is no size leaves the standard one. */
    setenv("LOFT_MAX_DOWNLOAD", "0", 1);
    CHECK(fetched(ok, 1, 200000), "%s", t_why);
    SAME(t_body.n, 200000);
    free(t_body.p);
    setenv("LOFT_MAX_DOWNLOAD", "a lot", 1);
    SAME(loft_max_body(cx), (uint64_t) 512 << 20);
    unsetenv("LOFT_MAX_DOWNLOAD");
    SAME(loft_max_body(cx), (uint64_t) 512 << 20);
}
#endif

/* ---- bytes built and read by the web library ---- */

/* In a program's unit and in the component, which hold a buffer each. */
static void a_packed_buffer_keeps_its_bytes(void) {
    static const uint8_t want[8] = { 0, 0xFF, 2, 1, 0xFF, 0xFF, 0xFF, 0xFF };
    loft_text t[2], none[2];
    loft_web_pack_reset(cx);
    loft_web_pack_u8(cx, 0);
    loft_web_pack_u8(cx, 0x1FF);
    loft_web_pack_u16_le(cx, 0x0102);
    loft_web_pack_u32_le(cx, -1);
    loft_pack_u8(cx, 0);
    loft_pack_u8(cx, 0x1FF);
    loft_pack_u16_le(cx, 0x0102);
    loft_pack_u32_le(cx, -1);
    t[0] = loft_web_pack_take(cx);
    t[1] = loft_pack_take(cx);
    none[0] = loft_web_pack_take(cx);
    none[1] = loft_pack_take(cx);
    for (int k = 0; k < 2; k++) {
        loft_str s = loft_lit(cx, t[k].p, t[k].len);
        SAME(s.len, 8);
        for (int i = 0; i < 8; i++) {
            SAME(loft_web_byte_at(cx, i, s), want[i]);
            SAME(loft_component_byte_at(cx, i, s), want[i]);
        }
        /* Past either end there is no byte. */
        SAME(loft_web_byte_at(cx, 8, s), -1);
        SAME(loft_web_byte_at(cx, -1, s), -1);
        SAME(loft_component_byte_at(cx, 8, s), -1);
        SAME(loft_component_byte_at(cx, -1, s), -1);
        SAME(none[k].len, 0);
        free(t[k].p);
        free(none[k].p);
    }
}

int main(void) {
#if defined(LOFT_POSIX)
    t_seen = mmap(0, sizeof *t_seen, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    CHECK(t_seen != MAP_FAILED, "memory to count in");
    RUN(a_busy_host_is_asked_again);
    RUN(a_host_that_has_no_such_file_is_asked_once);
    RUN(a_body_past_the_limit_is_refused_whole);
    RUN(a_packed_buffer_keeps_its_bytes);
#endif
    DONE();
}
