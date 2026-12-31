/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Bytes the runtime exchanges with something that is not loft — a browser, a game client, a shell, a
 * file another program wrote — against published vectors and hand-written wrong input. */
#define TEST_WHOLE_UNIT 1
#define LOFT_WEB 1
#define LOFT_ENGINE 1
#define LOFT_LEDGER 1
#define LOFT_PROCESS 1
#define LOFT_UPGRADE 1
#define LOFT_PARSE 1
#define LOFT_JSON 1
/* Each directory the runtime opens is counted. */
#include "loft_os.h"
#include <dirent.h>
static int dirs_opened;
static DIR *counted_opendir(const char *path) {
    dirs_opened++;
    return opendir(path);
}
#define opendir counted_opendir
#include "check.h"

static loft_cx *const cx = &loft_main_cx;

static const char *hex(const uint8_t *b, size_t n) {
    static char out[200];
    for (size_t i = 0; i < n; i++) sprintf(out + 2 * i, "%02x", b[i]);
    return out;
}
#define TEXT_IS(a, b) do { const char *t_a = (a); CHECK(strcmp(t_a, b) == 0, "`%s`, not `%s`", t_a, b); } while (0)

/* A file of this run's own, gone at the end. */
static char dir[200];
static const char *file(const char *name, const void *bytes, size_t n) {
    static char path[300];
    snprintf(path, sizeof path, "%s/%s", dir, name);
    FILE *f = fopen(path, "wb");
    CHECK(f != 0, "%s", path);
    fwrite(bytes, 1, n, f);
    fclose(f);
    return path;
}

/* ---- digests ---- */

static void sha1_known_vectors(void) {
    uint8_t d[20];
    loft_ws_sha1(cx, (const uint8_t *) "abc", 3, d);
    TEXT_IS(hex(d, 20), "a9993e364706816aba3e25717850c26c9cd0d89d");
    loft_ws_sha1(cx, (const uint8_t *) "", 0, d);
    TEXT_IS(hex(d, 20), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    /* Two blocks, the length in the second (RFC 3174 test 2). */
    loft_ws_sha1(cx, (const uint8_t *) "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq", 56, d);
    TEXT_IS(hex(d, 20), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
}

static void ws_accept_rfc6455_example(void) {
    char out[29];
    loft_ws_accept_key(cx, "dGhlIHNhbXBsZSBub25jZQ==", 24, out);
    TEXT_IS(out, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

/* The tag's own HMAC takes a 32-byte key and a direction byte ahead of the body, so RFC 4231's case 1
 * (a 20-byte key, which HMAC pads with zeros) is asked with `H` as the direction. */
static void hmac_sha256_matches_rfc_4231(void) {
    uint8_t key[LOFT_EH_KEY] = { 0 }, tag[LOFT_EH_TAG];
    memset(key, 0x0b, 20);
    loft_eh_tag(cx, key, 'H', (const uint8_t *) "i There", 7, tag);
    TEXT_IS(hex(tag, 16), "b0344c61d8db38535ca8afceaf0bf12b");
}

/* ---- WebSocket frames ---- */

static void frame_len_forms(void) {
    static const struct { size_t n, head; uint8_t want[10]; } forms[] = {
        { 5, 2, { 0x81, 5 } },
        { 125, 2, { 0x81, 125 } },
        { 126, 4, { 0x81, 126, 0, 126 } },
        { 200, 4, { 0x81, 126, 0, 200 } },
        { 65535, 4, { 0x81, 126, 0xFF, 0xFF } },
        { 65536, 10, { 0x81, 127, 0, 0, 0, 0, 0, 1, 0, 0 } },
    };
    for (int i = 0; i < 6; i++) {
        int sv[2];
        CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
        char *body = (char *) malloc(forms[i].n);
        memset(body, 'a', forms[i].n);
        pid_t pid = fork();
        if (pid == 0) {
            loft_stream s = { sv[0], 0 };
            _exit(loft_ws_write_frame(cx, &s, 1, body, forms[i].n, 0) ? 0 : 1);
        }
        close(sv[0]);
        size_t got = 0, all = forms[i].head + forms[i].n;
        uint8_t *in = (uint8_t *) malloc(all + 1);
        ssize_t k;
        while ((k = read(sv[1], in + got, all + 1 - got)) > 0) got += (size_t) k;
        SAME(got, all);
        CHECK(!memcmp(in, forms[i].want, forms[i].head), "length %zu begins %s", forms[i].n, hex(in, forms[i].head));
        CHECK(in[all - 1] == 'a');
        close(sv[1]);
        waitpid(pid, 0, 0);
        free(in);
        free(body);
    }
}

/* One frame of the given bytes, read as a server or a client reads it: the answer of the read. */
static int read_frame(const void *bytes, size_t n, uint64_t cap, int from_client, int *opcode, loft_text *out) {
    int sv[2];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    SAME(write(sv[0], bytes, n), n);
    close(sv[0]);
    loft_stream s = { sv[1], 0 };
    int ok = loft_ws_read_frame(cx, &s, opcode, out, cap, from_client);
    close(sv[1]);
    return ok;
}

static void read_masked_text_frame(void) {
    static const uint8_t masked[] = { 0x81, 0x82, 1, 2, 3, 4, 'h' ^ 1, 'i' ^ 2 }, plain[] = { 0x81, 2, 'h', 'i' };
    int op = 0;
    loft_text t = { 0, 0, 0 };
    CHECK(read_frame(masked, 8, 100, 1, &op, &t));
    CHECK(op == 1 && t.len == 2 && !memcmp(t.p, "hi", 2));
    CHECK(!read_frame(plain, 4, 100, 1, &op, &t), "a client's frame is masked, or refused");
    CHECK(read_frame(plain, 4, 100, 0, &op, &t) && t.len == 2);
    CHECK(!read_frame(masked, 7, 100, 1, &op, &t), "a frame cut short");
    CHECK(!read_frame(masked, 8, 1, 1, &op, &t), "a whole frame longer than the cap");
    static const uint8_t huge[] = { 0x82, 0xFF, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0 };
    CHECK(!read_frame(huge, sizeof huge, 1 << 20, 1, &op, &t), "a length past the cap");
    loft_text_free(cx, &t);
}

/* ---- the sealed datagrams of the engine host ---- */

static void a_sealed_datagram_opens_only_under_its_key_and_direction(void) {
    uint8_t key[LOFT_EH_KEY], other[LOFT_EH_KEY], kind = 0;
    for (int i = 0; i < LOFT_EH_KEY; i++) other[i] = key[i] = (uint8_t) (i * 7);
    other[31] ^= 1;
    loft_text d = { 0, 0, 0 };
    loft_word seq = 0;
    const char *body = 0;
    size_t bl = 0;
    uint32_t cid = 0;
    loft_eh_seal(cx, key, 'c', 'M', 0x01020304, 77, "hello", 5, &d);
    SAME(d.len, LOFT_EH_SEAL + 5);
    uint8_t *p = (uint8_t *) d.p;
    CHECK(loft_eh_cid_of(cx, p, d.len, &cid) && cid == 0x01020304);
    CHECK(loft_eh_open(cx, key, 'c', p, d.len, &kind, &seq, &body, &bl));
    CHECK(kind == 'M' && seq == 77 && bl == 5 && !memcmp(body, "hello", 5));
    CHECK(!loft_eh_open(cx, key, 's', p, d.len, &kind, &seq, &body, &bl), "reflected");
    CHECK(!loft_eh_open(cx, other, 'c', p, d.len, &kind, &seq, &body, &bl), "another key");
    CHECK(!loft_eh_open(cx, key, 'c', p, d.len - 1, &kind, &seq, &body, &bl), "a cut tag");
    CHECK(!loft_eh_open(cx, key, 'c', p, LOFT_EH_SEAL - 1, &kind, &seq, &body, &bl), "a runt");
    for (size_t i = 0; i < d.len; i++) {
        p[i] ^= 4;
        CHECK(!loft_eh_open(cx, key, 'c', p, d.len, &kind, &seq, &body, &bl), "byte %zu changed", i);
        p[i] ^= 4;
    }
    d.len = 0;
    loft_eh_seal(cx, key, 'c', 'M', 1, 0, "", 0, &d);
    CHECK(!loft_eh_open(cx, key, 'c', (uint8_t *) d.p, d.len, &kind, &seq, &body, &bl), "a sequence starts at 1");
    loft_text_free(cx, &d);
}

static void the_replay_window_takes_each_seq_once(void) {
    static const int want[][2] = { { 5, 2 }, { 5, 0 }, { 3, 1 }, { 3, 0 }, { 200, 2 }, { 136, 0 }, { 137, 1 }, { 137, 0 }, { 201, 2 }, { 137, 0 }, { 138, 1 } };
    loft_eh_replay r = { 0, 0 };
    for (int i = 0; i < 11; i++) {
        int got = loft_eh_admit(cx, &r, want[i][0]);
        CHECK(got == want[i][1], "step %d, seq %d: %d", i, want[i][0], got);
    }
    /* A jump of more than the window forgets what lay in it. */
    CHECK(loft_eh_admit(cx, &r, 266) == 2 && loft_eh_admit(cx, &r, 265) == 1);
}

static void an_offer_round_trips(void) {
    uint8_t key[LOFT_EH_KEY], back[LOFT_EH_KEY];
    char v[96];
    uint32_t cid = 0;
    CHECK(loft_eh_offer(cx, 12, key, v));
    CHECK(loft_eh_parse_offer(cx, v, strlen(v), &cid, back) && cid == 12 && !memcmp(key, back, LOFT_EH_KEY), "%s", v);
    char bad[8][120];
    memset(bad, 0, sizeof bad);
    strcpy(bad[0], "0123456789abcdef");
    strcpy(bad[1], v + 2);                             /* no cid */
    strcpy(bad[2], v);
    bad[2][strlen(v) - 1] = 0;                         /* one digit short */
    strcpy(bad[3], v);
    bad[3][20] = 'g';
    snprintf(bad[4], sizeof bad[4], "4294967296%s", v + 2); /* past 32 bits */
    snprintf(bad[5], sizeof bad[5], "-1%s", v + 2);
    snprintf(bad[6], sizeof bad[6], "%s0", v);
    for (int i = 0; i < 8; i++) CHECK(!loft_eh_parse_offer(cx, bad[i], strlen(bad[i]), &cid, back), "case %d: %s", i, bad[i]);
    snprintf(bad[4], sizeof bad[4], "4294967295%s", v + 2);
    CHECK(loft_eh_parse_offer(cx, bad[4], strlen(bad[4]), &cid, back) && cid == 4294967295u);
}

/* The read must end when the message's time is up, with the peer still sending. */
static void a_message_that_trickles_in_runs_out_of_budget(void) {
    int sv[2];
    char buf[50];
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    pid_t pid = fork();
    if (pid == 0) {
        close(sv[1]);
        for (int i = 0; i < 50; i++) {
            struct timespec t = { 0, 20000000 };
            if (write(sv[0], "x", 1) != 1) break;
            nanosleep(&t, 0);
        }
        _exit(0);
    }
    close(sv[0]);
    loft_word start = loft_now_us(cx);
    cx->eh_by = start + 100000;
    CHECK(!loft_eh_read_exact(cx, sv[1], buf, 50), "given up on");
    CHECK(loft_now_us(cx) - start < 600000);
    cx->eh_by = 0;
    close(sv[1]);
    kill(pid, SIGKILL);
    waitpid(pid, 0, 0);
    CHECK(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    memset(buf, 7, 50);
    SAME(write(sv[0], buf, 50), 50);
    memset(buf, 0, 50);
    cx->eh_by = loft_now_us(cx) + 5000000;
    CHECK(loft_eh_read_exact(cx, sv[1], buf, 50) && buf[0] == 7 && buf[49] == 7);
    cx->eh_by = 0;
    close(sv[0]);
    close(sv[1]);
}

/* A hot swap binds the new build's port while the old build serves it. */
static void a_second_bind_is_shared_on_unix(void) {
    static const int types[] = { SOCK_STREAM, SOCK_DGRAM };
    for (int i = 0; i < 2; i++) {
        int a = loft_eh_bind(cx, 0, types[i]);
        struct sockaddr_in at;
        socklen_t n = sizeof at;
        CHECK(a >= 0 && getsockname(a, (struct sockaddr *) &at, &n) == 0);
        int b = loft_eh_bind(cx, ntohs(at.sin_port), types[i]);
        CHECK(b >= 0, "port %d is bound twice", ntohs(at.sin_port));
        CHECK(fcntl(a, F_GETFD) & FD_CLOEXEC, "a child does not keep the port");
        close(a);
        close(b);
    }
}

/* ---- the debug token (`@C172`) ---- */

#define TOKEN "0123456789abcdef0123456789abcdef"
static int admits(const char *head) { return loft_eh_admits(cx, head, strlen(head)); }

static void only_the_runs_token_admits(void) {
    setenv("LOFT_DEBUG_TOKEN", "0123456789ABCDEF0123456789abcdef", 1);
    loft_eh_tok_state = -1;
    TEXT_IS(loft_eh_debug_token(cx), TOKEN);
    CHECK(admits("GET /ws?t=" TOKEN " HTTP/1.1\r\n\r\n"));
    CHECK(admits("GET /ws?a=1&t=" TOKEN "&b=2 HTTP/1.1\r\n\r\n"));
    static const char *const refused[] = {
        "GET /ws HTTP/1.1\r\n\r\n", "GET /ws?a=1 HTTP/1.1\r\n\r\n", "GET /ws?t= HTTP/1.1\r\n\r\n",
        "GET /ws?t=0123456789abcdef0123456789abcde HTTP/1.1\r\n\r\n",
        "GET /ws?t=0123456789abcdef0123456789abcdee HTTP/1.1\r\n\r\n",
        "GET /ws?t=" TOKEN "0 HTTP/1.1\r\n\r\n", "GET /ws?xt=" TOKEN " HTTP/1.1\r\n\r\n",
        "GET /ws/t=" TOKEN " HTTP/1.1\r\n\r\n",
        /* Only the first line's target counts. */
        "GET\r\nX: /ws?t=" TOKEN "\r\n\r\n", "GET /ws HTTP/1.1\r\nReferer: /?t=" TOKEN "\r\n\r\n", "", " ",
    };
    for (size_t i = 0; i < sizeof refused / sizeof *refused; i++) CHECK(!admits(refused[i]), "case %d", (int) i);
}

static void a_handed_on_token_is_hex_of_at_least_128_bits(void) {
    static const char *const poor[] = { "0123456789abcdef0123456789abcd", TOKEN "g", "", "0123456789abcdef 123456789abcdef" };
    char first[129] = "", big[140];
    for (int i = 0; i < 5; i++) {
        memset(big, 'a', 129);
        big[129] = 0;
        setenv("LOFT_DEBUG_TOKEN", i < 4 ? poor[i] : big, 1);
        loft_eh_tok_state = -1;
        const char *t = loft_eh_debug_token(cx);
        CHECK(t && strlen(t) == 32 && strspn(t, "0123456789abcdef") == 32, "case %d: %s", i, t ? t : "none");
        CHECK(strcmp(t, first) != 0, "a fresh one each time");
        strcpy(first, t);
    }
    unsetenv("LOFT_DEBUG_TOKEN");
}

/* ---- the test ledger ---- */

static void a_file_that_is_not_a_ledger_is_refused(void) {
    static const struct { const char *text; long n; } cases[] = {
        { "", 0 },
        { LOFT_LG_HEADER "\n", 0 },
        { LOFT_LG_HEADER "\nf\t1f\t0\tadd\t3\t1\n", 1 },
        { "hello\n", -1 },
        { LOFT_LG_HEADER "\nf\tzz\t0\tadd\t3\t1\n", -1 },
        { LOFT_LG_HEADER "\nf\t1f\t0\tadd\t3\n", -1 },
        { LOFT_LG_HEADER "\nf\t1f\t0\tadd\t3\t1\t9\n", -1 },
        { LOFT_LG_HEADER "\nf\t1f\t\tadd\t3\t1\n", -1 },
    };
    for (size_t i = 0; i < sizeof cases / sizeof *cases; i++) {
        loft_lg_entry *e = 0;
        char why[128] = "";
        long n = loft_lg_read(file("ledger", cases[i].text, strlen(cases[i].text)), &e, why, sizeof why);
        CHECK(n == cases[i].n, "case %d: %ld, %s", (int) i, n, why);
        CHECK((n < 0) == (*why != 0), "a refusal says why");
        for (long k = 0; k < n; k++) free(e[k].function);
        free(e);
    }
}

static void a_merge_adds_runs_and_faults_per_site_and_renders_sorted(void) {
    static const loft_lg_site sites[] = { { "beta", 0x2f, 1, 0 }, { "beta", 0x2f, 0, 2 }, { "alpha", 0x10, 0, 3 } };
    uint64_t runs[] = { 5, 1, 2 }, faults[] = { 1, 0, 2 };
    static const char *const before = LOFT_LG_HEADER "\nbeta\t2f\t1\tadd\t10\t4\ngamma\t9\t0\tneg\t7\t0\n";
    const char *path = file("merged", before, strlen(before));
    char got[1000];
    loft_lg_sites = sites;
    loft_lg_count = 3;
    loft_lg_runs = runs;
    loft_lg_faults = faults;
    loft_lg_path = path;
    loft_lg_flush();
    loft_lg_runs = 0;
    FILE *f = fopen(path, "rb");
    got[fread(got, 1, sizeof got - 1, f)] = 0;
    fclose(f);
    char body[4][20];
    snprintf(body[0], 20, "%016llx", 0x10ull);
    TEXT_IS(got, LOFT_LG_HEADER "\n"
                 "alpha\t0000000000000010\t0\tdiv\t2\t2\n"
                 "beta\t000000000000002f\t0\tmul\t1\t0\n"
                 "beta\t000000000000002f\t1\tadd\t15\t5\n"
                 "gamma\t0000000000000009\t0\tneg\t7\t0\n");
    loft_lg_entry *e = 0;
    char why[128];
    SAME(loft_lg_read(path, &e, why, sizeof why), 4);
    for (int i = 0; i < 4; i++) free(e[i].function);
    free(e);
}

/* ---- the memory limit ---- */

static void a_memory_limit_is_read_as_a_person_writes_it(void) {
    static const struct { const char *t; uint64_t v; int ok; } cases[] = {
        { "1024", 1024, 1 }, { "4k", 4096, 1 }, { "4K", 4096, 1 }, { "512M", UINT64_C(512) << 20, 1 }, { "2G", UINT64_C(2) << 30, 1 },
        { "8GB", UINT64_C(8) << 30, 1 }, { "8gb", UINT64_C(8) << 30, 1 }, { " 16B ", 16, 1 }, { "0", 0, 1 },
        { "plenty", 0, 0 }, { "", 0, 0 }, { "G", 0, 0 }, { "-1", 0, 0 }, { "1.5G", 0, 0 }, { "4T", 0, 0 },
        { "99999999999999999999", 0, 0 }, { "18446744073709551G", 0, 0 },
    };
    for (size_t i = 0; i < sizeof cases / sizeof *cases; i++) {
        int ok = 7;
        uint64_t v = loft_heap_parse_limit(cx, cases[i].t, &ok);
        CHECK(ok == cases[i].ok && v == cases[i].v, "`%s`: %llu, %d", cases[i].t, (unsigned long long) v, ok);
    }
}

static void sizes_read_at_a_glance(void) {
    static const struct { uint64_t b; const char *t; } cases[] = {
        { 512, "512 B" }, { 1023, "1023 B" }, { 1024, "1.0 KiB" }, { UINT64_C(180) << 20, "180.0 MiB" }, { UINT64_C(2) << 30, "2.0 GiB" },
        { UINT64_C(3) << 29, "1.5 GiB" },
    };
    char out[40];
    for (int i = 0; i < 6; i++) {
        loft_heap_human(cx, out, cases[i].b);
        TEXT_IS(out, cases[i].t);
    }
}

static void releasing_more_than_was_added_stops_at_zero(void) {
    loft_store_t s;
    memset(&s, 0, sizeof s);
    s.known = 0xFFFF;
    uint64_t was = cx->heap_total;
    cx->heap_total = 800;
    loft_heap_moved(cx, &s, 50, 0);
    SAME(cx->heap_total, 400);
    loft_heap_moved(cx, &s, 100, 0);
    SAME(cx->heap_total, 0);
    loft_heap_limit = 1000;
    loft_heap_moved(cx, &s, 0, 100);
    SAME(cx->heap_total, 800);
    loft_heap_limit = 0;
    cx->heap_total = was;
}

/* What the refusal lists: the most first, equal ones by their number, eight at most and the rest summed. */
static void the_heap_is_listed_by_type(void) {
    static const char *const names[12] = { "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l" };
    loft_store_t *was = cx->stores, made[13];
    uint32_t n = cx->nstores;
    uint64_t total = cx->heap_total;
    loft_text out = { 0 };
    memset(made, 0, sizeof made);
    for (int i = 0; i < 12; i++) {
        made[i].live = 1;
        made[i].known = (uint16_t) (11 - i);
        made[i].size = i == 6 ? 1000 : 10;
    }
    made[12] = made[3]; /* a second one of `i` */
    made[4].live = 0;   /* `h` was freed */
    cx->stores = made;
    cx->nstores = 13;
    cx->heap_total = 8000 + 11 * 80;
    loft_tn = names;
    loft_ntn = 12;
    loft_heap_breakdown(cx, &out);
    cx->stores = was;
    cx->nstores = n;
    cx->heap_total = total;
    loft_tn = 0;
    loft_ntn = 0;
    loft_push(cx, &out, "", 1);
    static const char *const want = "    f                        kt=5         7.8 KiB  in 1 store\n"
                                    "    i                        kt=8           160 B  in 2 stores\n"
                                    "    a                        kt=0            80 B  in 1 store\n"
                                    "    b                        kt=1            80 B  in 1 store\n"
                                    "    c                        kt=2            80 B  in 1 store\n"
                                    "    d                        kt=3            80 B  in 1 store\n"
                                    "    e                        kt=4            80 B  in 1 store\n"
                                    "    g                        kt=6            80 B  in 1 store\n"
                                    "    \xe2\x80\xa6 and 3 more types holding 240 B\n";
    CHECK(!strcmp((const char *) out.p, want), "%s", (const char *) out.p);
    loft_text_free(cx, &out);
}

/* ---- small texts ---- */

static void an_argv_decodes_word_for_word_or_not_at_all(void) {
    loft_words w;
    CHECK(loft_words_decode(cx, "3:git3:log0:4:a:b ", 18, &w));
    SAME(w.n, 4);
    static const char *const want[] = { "git", "log", "", "a:b " };
    for (int i = 0; i < 4; i++) TEXT_IS(w.v[i], want[i]);
    CHECK(w.v[4] == 0, "an argv ends with a null pointer");
    loft_words_free(cx, &w);
    CHECK(loft_words_decode(cx, "", 0, &w) && w.n == 0);
    loft_words_free(cx, &w);
    static const char *const bad[] = { "3:gi", "x:git", "3git", "3:gitx", "3:git4:lo", ":git", "3", "18446744073709551615:x" };
    for (int i = 0; i < 8; i++) {
        CHECK(!loft_words_decode(cx, bad[i], strlen(bad[i]), &w), "`%s`", bad[i]);
        CHECK(w.n == 0 && !w.v, "nothing of it is kept");
    }
}

static void newer_compares_numerically(void) {
    static const struct { const char *mine, *written; int newer; } cases[] = {
        { "10.0", "9.0", 1 }, { "9.0", "10.0", 0 }, { "2.0", "2.0", 0 }, { "2.0.1", "2.0", 1 }, { "2.0", "", 1 }, { 0, "1.0", 0 },
    };
    for (int i = 0; i < 6; i++) CHECK(loft_up_newer(cx, cases[i].mine, cases[i].written) == cases[i].newer, "case %d", i);
}

static void a_sidecar_before_version_3_reads_a_nul_record_as_null(void) {
    static const struct { const char *t; int legacy; } cases[] = {
        { "LOFT-DSCHEMA v1\n", 1 }, { "LOFT-DSCHEMA v2\n", 1 }, { "LOFT-DSCHEMA v3\n", 0 }, { "LOFT-DSCHEMA v12\n", 0 }, { "garbage", 0 }, { 0, 0 },
    };
    for (int i = 0; i < 6; i++) CHECK(loft_sidecar_legacy_nul(cx, cases[i].t) == cases[i].legacy, "case %d", i);
}

static void a_field_is_escaped_as_json(void) {
    static const char s[] = "C:\\dir\\\"f\".loft\nx\x01\xC3\xA9";
    char got[100];
    FILE *f = tmpfile();
    loft_fault_str(cx, f, s, sizeof s - 1);
    rewind(f);
    got[fread(got, 1, sizeof got - 1, f)] = 0;
    fclose(f);
    TEXT_IS(got, "\"C:\\\\dir\\\\\\\"f\\\".loft\\u000ax\\u0001\xC3\xA9\"");
}

/* ---- a store read by pages ---- */

static void a_plain_http_remote_host_is_told_from_loopback_and_https(void) {
    static const struct { const char *url, *host; } cases[] = {
        { "http://example.com/a.store", "example.com" }, { "http://example.com:8080/a", "example.com" },
        { "http://user:pw@example.com/a", "example.com" }, { "http://[2001:db8::1]:80/a", "2001:db8::1" },
        { "http://example.com", "example.com" }, { "http://localhost.example.com/a", "localhost.example.com" },
        { "http://localhost/a", 0 }, { "http://LocalHost:80/a", 0 }, { "http://127.0.0.1/a", 0 }, { "http://127.9.9.9:1/a", 0 },
        { "http://[::1]:8000/a", 0 }, { "https://example.com/a", 0 }, { "/tmp/a.store", 0 }, { "http:///a", 0 },
        { "http://127.0.0.1@example.com/a", "example.com" }, { "http://example.com/x@localhost", "example.com" },
    };
    for (size_t i = 0; i < sizeof cases / sizeof *cases; i++) {
        const char *h = 0;
        size_t n = 0;
        int remote = loft_pg_plain_http_remote(cases[i].url, &h, &n);
        CHECK(remote == (cases[i].host != 0), "%s", cases[i].url);
        if (remote) CHECK(n == strlen(cases[i].host) && !memcmp(h, cases[i].host, n), "%s: %.*s", cases[i].url, (int) n, h);
    }
}

static uint8_t ramp[1600];
static void paged(loft_pg *r, size_t n) {
    char why[200];
    uint32_t sig = LOFT_ST_SIGNATURE;
    for (size_t i = 0; i < sizeof ramp; i++) ramp[i] = (uint8_t) (i * 7 + i / 256);
    memcpy(ramp, &sig, 4);
    setenv("LOFT_PAGE_BYTES", "16", 1);
    CHECK(loft_pg_open(cx, r, file("ramp", ramp, n), why, sizeof why), "%s", why);
    SAME(r->psize, 16);
    r->requests = 0;
}

static void a_paged_read_answers_the_images_bytes_at_any_offset(void) {
    loft_pg r;
    paged(&r, 96);
    static const size_t widths[] = { 1, 2, 4, 8, 12, 20, 50, 96 };
    for (int w = 0; w < 8; w++)
        for (size_t off = 0; off + widths[w] <= 96; off++) {
            uint8_t b[96];
            loft_pg_read(cx, &r, off, b, widths[w]);
            CHECK(!memcmp(b, ramp + off, widths[w]), "%zu bytes at %zu", widths[w], off);
        }
    for (uint32_t rec = 0; rec < 10; rec++)
        for (uint32_t f = 0; f < 8; f++) {
            uint32_t a;
            int64_t b;
            uint16_t c;
            memcpy(&a, ramp + rec * 8 + f, 4);
            memcpy(&b, ramp + rec * 8 + f, 8);
            memcpy(&c, ramp + rec * 8 + f, 2);
            CHECK(loft_pg_u32(cx, &r, rec, f) == a && loft_pg_i64(cx, &r, rec, f) == b && loft_pg_u16(cx, &r, rec, f) == c
                  && loft_pg_u8(cx, &r, rec, f) == ramp[rec * 8 + f], "record %u byte %u", rec, f);
        }
    SAME(r.requests, 6);
    loft_pg_close(cx, &r);
}

static void a_read_past_the_end_is_zeroes(void) {
    loft_pg r;
    uint8_t b[16];
    paged(&r, 20);
    memset(b, 9, sizeof b);
    loft_pg_read(cx, &r, 12, b, 16);
    CHECK(!memcmp(b, ramp + 12, 8));
    for (int i = 8; i < 16; i++) SAME(b[i], 0);
    memset(b, 9, sizeof b);
    loft_pg_read(cx, &r, UINT64_C(1) << 40, b, 16);
    for (int i = 0; i < 16; i++) SAME(b[i], 0);
    loft_pg_close(cx, &r);
}

static void only_touched_pages_are_fetched_and_each_once(void) {
    loft_pg r;
    paged(&r, 1600);
    SAME(r.npages, 100);
    (void) loft_pg_u32(cx, &r, 101, 0);
    SAME(r.requests, 1);
    uint8_t b[20];
    loft_pg_read(cx, &r, 808, b, 20);
    SAME(r.requests, 2);
    for (int round = 0; round < 2; round++)
        for (uint32_t rec = 0; rec < 200; rec += 2) (void) loft_pg_u32(cx, &r, rec, 0);
    SAME(r.requests, 100);
    loft_pg_close(cx, &r);
}

/* ---- C symbols found by name ---- */

static void a_process_symbol_is_found_and_a_missing_one_is_absent(void) {
    size_t (*len)(const char *);
    void *p = loft_c_bound_sym(cx, "strlen");
    CHECK(p != 0);
    memcpy(&len, &p, sizeof len);
    SAME(len("hello"), 5);
    CHECK(loft_c_bound_sym(cx, "loft_definitely_not_a_symbol") == 0);
}

/* A file that is no library does not end the search: the next spelling is tried. */
static void a_file_that_cannot_be_mapped_is_passed_over(void) {
    static char junk[300];
    strcpy(junk, file("libjunk.so", "this is no library", 18));
    static const char *cands[3], *const syms[] = { "zlibVersion", 0 };
    cands[0] = junk;
    cands[1] = "libz.so.1";
    static loft_c_optlib lib[2];
    static const char *only[2];
    only[0] = junk;
    lib[0].name = "junk";
    lib[1].name = "z";
    lib[0].pkg = "a";
    lib[1].pkg = "b";
    lib[0].cands = only;
    lib[1].cands = cands;
    lib[0].syms = lib[1].syms = syms;
    loft_col = lib;
    loft_ncol = 2;
    CHECK(loft_c_optlib_open(cx, 0) == 0);
    CHECK(loft_c_lazy_sym(cx, "zlibVersion", "a") == 0, "no library of its own exports it");
    void *z = loft_dl_open(cx, "libz.so.1", LOFT_DL_DEFAULT);
    if (z) CHECK(loft_c_lazy_sym(cx, "zlibVersion", "b") != 0, "opened on the miss that needs it");
    else printf("no libz.so.1 here: the second candidate is not asked\n");
    loft_ncol = 0;
}

/* ---- a second spelling (`@FR-Path-Case`) ---- */

static loft_str beside(const char *name) {
    static char paths[2][300];
    static int turn;
    char *path = paths[turn = !turn];
    snprintf(path, sizeof paths[0], "%s/%s", dir, name);
    return loft_lit(cx, path, strlen(path));
}
static void a_missing_file_is_answered_without_reading_its_directory(void) {
    file("spelt.txt", "x", 1);
    dirs_opened = 0;
    CHECK(loft_is_file_at(cx, beside("spelt.txt")) && !loft_is_file_at(cx, beside("SPELT.txt")));
    CHECK(!loft_is_dir_at(cx, beside("none")) && !loft_is_symlink_at(cx, beside("none")) && !loft_mtime(cx, beside("none")));
    CHECK(loft_read_bytes(cx, beside("SPELT.txt")).rec == 0);
    SAME(loft_fs_delete(cx, beside("spelt.txt")), 0);
#if defined(__APPLE__)
    CHECK(dirs_opened > 0, "a file system that folds case is asked for the spelling it holds");
#else
    SAME(dirs_opened, 0);
#endif
}
static void a_name_is_created_beside_no_second_spelling_of_it(void) {
    file("one.txt", "x", 1);
    SAME(loft_fs_mkdir(cx, beside("ONE.txt"), 0), LOFT_FS_OTHER);
    SAME(loft_fs_move(cx, beside("one.txt"), beside("One.txt")), LOFT_FS_OTHER);
    SAME(loft_fs_delete(cx, beside("ONE.TXT")), LOFT_FS_OTHER);
    SAME(loft_fs_mkdir(cx, beside("two"), 0), 0);
    CHECK(loft_is_file_at(cx, beside("one.txt")) && loft_is_dir_at(cx, beside("two")));
}

/* ---- a library that does not load ---- */

/* The loader's own words name the file they are about; the advice names what is to be done. */
static void a_library_that_does_not_load_says_what_to_do(void) {
    char out[400];
    static const char *const said[][2] = {
        { "libasound.so.2: cannot open shared object file: No such file or directory", "install the system library `libasound.so.2`" },
        { "`/x/libg.so` would not load: libasound.so.2: cannot open shared object file: No such file", "install the system library `libasound.so.2`" },
        { "dlopen(/x/libg.dylib): Library not loaded: @rpath/libfoo.1.dylib\n  Referenced from: /x", "install the system library `@rpath/libfoo.1.dylib`" },
        { "/x/lib.so: version `GLIBC_2.38' not found (required by /x/lib.so)", "newer glibc" },
    };
    for (size_t i = 0; i < sizeof said / sizeof *said; i++) {
        const char *got = loft_dl_cure(cx, said[i][0], out, sizeof out);
        CHECK(got && strstr(got, said[i][1]), "`%s`: %s", said[i][0], got ? got : "no advice");
    }
    CHECK(!loft_dl_cure(cx, "/x/lib.so: undefined symbol: n_foo", out, sizeof out));
    CHECK(!loft_dl_cure(cx, "", out, sizeof out));
}

/* ---- the debug commands beside a program's own messages ---- */

static const char *debug_answer(const char *cmd) {
    static char out[200];
    loft_text r = { 0, 0, 0 };
    int now = loft_eh_debug_dispatch(cx, cmd, strlen(cmd), &r);
    snprintf(out, sizeof out, "%s%.*s", now ? "" : "later", (int) r.len, r.p ? r.p : "");
    loft_text_free(cx, &r);
    return out;
}

/* The command is read to its end, one that is no command is said back, and one whose answer comes
 * from the pause loop answers nothing yet. */
static void a_debug_command_is_answered(void) {
    static const char *const said[][2] = {
        { "bp some_fn", "D:ok bp some_fn" },
        { "bp", "D:err unknown command \"bp\"" },
        { "bpx some_fn", "D:err unknown command \"bpx some_fn\"" },
        { "flip", "D:flip false" },
        { "resume", "later" },
        { "eval 1 + 2", "later" },
        { "eval", "D:err unknown command \"eval\"" },
        { "frobnicate x", "D:err unknown command \"frobnicate x\"" },
        { "say \"hi\"\n", "D:err unknown command \"say \\\"hi\\\"\\n\"" },
        { "", "D:err unknown command \"\"" },
    };
    for (size_t i = 0; i < sizeof said / sizeof *said; i++) {
        const char *got = debug_answer(said[i][0]);
        CHECK(!strcmp(got, said[i][1]), "`%s`: %s", said[i][0], got);
    }
}

int main(void) {
    snprintf(dir, sizeof dir, "%s/loft-bytes-XXXXXX", getenv("TMPDIR") ? getenv("TMPDIR") : "/tmp");
    CHECK(mkdtemp(dir) != 0, "%s", dir);
    RUN(sha1_known_vectors);
    RUN(ws_accept_rfc6455_example);
    RUN(hmac_sha256_matches_rfc_4231);
    RUN(frame_len_forms);
    RUN(read_masked_text_frame);
    RUN(a_sealed_datagram_opens_only_under_its_key_and_direction);
    RUN(the_replay_window_takes_each_seq_once);
    RUN(an_offer_round_trips);
    RUN(a_message_that_trickles_in_runs_out_of_budget);
    RUN(a_second_bind_is_shared_on_unix);
    RUN(only_the_runs_token_admits);
    RUN(a_handed_on_token_is_hex_of_at_least_128_bits);
    RUN(a_file_that_is_not_a_ledger_is_refused);
    RUN(a_merge_adds_runs_and_faults_per_site_and_renders_sorted);
    RUN(a_memory_limit_is_read_as_a_person_writes_it);
    RUN(sizes_read_at_a_glance);
    RUN(releasing_more_than_was_added_stops_at_zero);
    RUN(the_heap_is_listed_by_type);
    RUN(an_argv_decodes_word_for_word_or_not_at_all);
    RUN(newer_compares_numerically);
    RUN(a_sidecar_before_version_3_reads_a_nul_record_as_null);
    RUN(a_field_is_escaped_as_json);
    RUN(a_plain_http_remote_host_is_told_from_loopback_and_https);
    RUN(a_paged_read_answers_the_images_bytes_at_any_offset);
    RUN(a_read_past_the_end_is_zeroes);
    RUN(only_touched_pages_are_fetched_and_each_once);
    RUN(a_process_symbol_is_found_and_a_missing_one_is_absent);
    RUN(a_file_that_cannot_be_mapped_is_passed_over);
    RUN(a_missing_file_is_answered_without_reading_its_directory);
    RUN(a_name_is_created_beside_no_second_spelling_of_it);
    RUN(a_library_that_does_not_load_says_what_to_do);
    RUN(a_debug_command_is_answered);
    DONE();
}
