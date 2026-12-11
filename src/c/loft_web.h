/* ── The web library's natives, compiled into the `net` component (`src/c/components/net.c`) ───
 * The HTTP client is the runtime's (`loft_https.h`: a socket, TLS over it for https, redirects,
 * the 30-second bounds); a WebSocket session is RFC 6455 over the same client connection,
 * reconnecting with backoff.  A response body, a binary frame and the
 * pack buffer are bytes carried in a `text` (the library reads them with `byte_at`), so they are
 * copied as bytes.  Per-thread.  Never pasted into a unit: the component defines `LOFT_WEB`
 * (`c::component`); the sockets are `loft_sock.h`'s. */
#ifdef LOFT_WEB
#if defined(LOFT_SOCKETS)
#include <time.h>

static void loft_web_set(loft_cx *cx, loft_text *t, const char *p, size_t n) {
    t->len = 0;
    if (n) loft_push(cx, t, p, n);
}

static loft_text loft_web_copy(loft_cx *cx, const loft_text *t) { return loft_text_own(cx, loft_lit(cx, t->p ? t->p : "", t->len)); }

/* ── HTTP ── */

/* `http_do(method, url, body, headers) -> status`: the body and the headers (`Key: Value` lines)
 * wait for `http_body` / `http_headers`.  An HTTP error status carries its body; a transport
 * failure is status 0. */
/* A size limit set by the environment variable `name`: bytes, or a number with K, M or G, and
 * 0 for no limit.  `standard` when it is unset or does not read as a size. */
static uint64_t loft_web_size_env(const char *name, uint64_t standard) {
    const char *v = getenv(name);
    if (!v || !*v) return standard;
    char *end;
    unsigned long long n = strtoull(v, &end, 10);
    if (end == v) return standard;
    if (*end == 'K' || *end == 'k') { n <<= 10; end++; }
    else if (*end == 'M' || *end == 'm') { n <<= 20; end++; }
    else if (*end == 'G' || *end == 'g') { n <<= 30; end++; }
    return *end ? standard : (uint64_t) n;
}

/* `net::max_download_bytes`: the most a response body may hold — `LOFT_MAX_DOWNLOAD`, else
 * 512 MiB.  A body is the server's to end, and it is collected in memory. */
static uint64_t loft_web_max_body(loft_cx *cx) {
    (void) cx;
    return loft_web_size_env("LOFT_MAX_DOWNLOAD", (uint64_t) 512 << 20);
}

/* The most one WebSocket frame a client receives may hold — `LOFT_MAX_WS_FRAME`, else 256 MiB.
 * A frame past it drops the connection.  The payload grows with the bytes that arrive, so the
 * limit bounds what a server can make the client hold by sending, not by claiming. */
static uint64_t loft_web_max_frame(void) {
    uint64_t n = loft_web_size_env("LOFT_MAX_WS_FRAME", (uint64_t) 256 << 20);
    return n ? n : UINT64_MAX;
}

static int64_t loft_web_http_do(loft_cx *cx, loft_str method, loft_str url, loft_str body, loft_str headers) {
    cx->web_body.len = 0;
    cx->web_heads.len = 0;
    char *m = loft_cstr_own(cx, method), *u = loft_cstr_own(cx, url), *b = loft_cstr_own(cx, body);
    int known = !strcmp(m, "GET") || !strcmp(m, "POST") || !strcmp(m, "PUT") || !strcmp(m, "DELETE") || !strcmp(m, "HEAD");
    loft_text lines = { 0, 0, 0 };
    for (size_t i = 0; i < headers.len;) {
        size_t e = i;
        while (e < headers.len && headers.p[e] != '\n') e++;
        const char *c = (const char *) memchr(headers.p + i, ':', e - i);
        if (c) {
            const char *k = headers.p + i, *v = c + 1, *ve = headers.p + e;
            const char *ke = c;
            while (k < ke && isspace((unsigned char) *k)) k++;
            while (ke > k && isspace((unsigned char) ke[-1])) ke--;
            while (v < ve && isspace((unsigned char) *v)) v++;
            while (ve > v && isspace((unsigned char) ve[-1])) ve--;
            loft_push(cx, &lines, k, (size_t) (ke - k));
            loft_push_cstr(cx, &lines, ": ");
            loft_push(cx, &lines, v, (size_t) (ve - v));
            loft_push_cstr(cx, &lines, "\r\n");
        }
        i = e + 1;
    }
    loft_push(cx, &lines, "", 1);
    int64_t status = 0;
    loft_http h;
    char err[1024];
    if (known && loft_http_open(cx, &h, m, u, lines.p, b, 5, err, sizeof err)) {
        status = h.status;
        /* The head's lines after the status line, as `Key: Value` joined by "\n". */
        const char *p = h.head.p, *end = h.head.p + h.head.len;
        const char *nl = (const char *) memchr(p, '\n', h.head.len);
        for (p = nl ? nl + 1 : end; p < end;) {
            const char *e = (const char *) memchr(p, '\n', (size_t) (end - p));
            const char *le = e ? e : end;
            const char *c = (const char *) memchr(p, ':', (size_t) (le - p));
            if (c) {
                const char *v = c + 1, *ve = le;
                while (v < ve && isspace((unsigned char) *v)) v++;
                while (ve > v && isspace((unsigned char) ve[-1])) ve--;
                if (cx->web_heads.len) loft_push(cx, &cx->web_heads, "\n", 1);
                loft_push(cx, &cx->web_heads, p, (size_t) (c - p));
                loft_push_cstr(cx, &cx->web_heads, ": ");
                loft_push(cx, &cx->web_heads, v, (size_t) (ve - v));
            }
            p = e ? e + 1 : end;
        }
        char buf[65536];
        long r;
        uint64_t most = loft_web_max_body(cx);
        int over = 0;
        while (!over && (r = loft_http_read(cx, &h, buf, sizeof buf)) > 0) {
            over = most && (uint64_t) cx->web_body.len + (uint64_t) r > most;
            if (!over) loft_push(cx, &cx->web_body, buf, (size_t) r);
        }
        loft_http_close(cx, &h);
        /* A body past the ceiling is refused, not cut short: half a response reads as a whole
         * one of something else. */
        if (over) {
            cx->web_body.len = 0;
            status = 0;
        }
    }
    free(lines.p);
    free(m);
    free(u);
    free(b);
    return status;
}

static loft_text loft_web_http_body(loft_cx *cx) { return loft_web_copy(cx, &cx->web_body); }
static loft_text loft_web_http_headers(loft_cx *cx) { return loft_web_copy(cx, &cx->web_heads); }

/* A URL's `Content-Length` by a `HEAD`, or -1. */
static int64_t loft_web_http_head_size(loft_cx *cx, loft_str url) {
    int64_t status = loft_web_http_do(cx, loft_lit(cx, "HEAD", 4), url, loft_lit(cx, "", 0), loft_lit(cx, "", 0));
    if (status < 200 || status >= 400) return -1;
    loft_text h = cx->web_heads;
    for (size_t i = 0; i < h.len;) {
        size_t e = i;
        while (e < h.len && h.p[e] != '\n') e++;
        if (e - i > 16 && strncasecmp(h.p + i, "content-length: ", 16) == 0) {
            int64_t n = -1;
            return loft_http_number(cx, h.p + i + 16, e - i - 16, &n) ? n : -1;
        }
        i = e + 1;
    }
    return -1;
}

/* ── The pack builder and byte reads ── */

static void loft_web_pack_reset(loft_cx *cx) { cx->web_pack.len = 0; }
static void loft_web_pack_u8(loft_cx *cx, int64_t b) {
    char c = (char) (b & 0xff);
    loft_push(cx, &cx->web_pack, &c, 1);
}
static void loft_web_pack_u16_le(loft_cx *cx, int64_t v) {
    char c[2] = { (char) (v & 0xff), (char) ((v >> 8) & 0xff) };
    loft_push(cx, &cx->web_pack, c, 2);
}
static void loft_web_pack_u32_le(loft_cx *cx, int64_t v) {
    char c[4] = { (char) (v & 0xff), (char) ((v >> 8) & 0xff), (char) ((v >> 16) & 0xff), (char) ((v >> 24) & 0xff) };
    loft_push(cx, &cx->web_pack, c, 4);
}
static loft_text loft_web_pack_take(loft_cx *cx) {
    loft_text t = loft_web_copy(cx, &cx->web_pack);
    cx->web_pack.len = 0;
    return t;
}
static int64_t loft_web_byte_at(loft_cx *cx, int64_t idx, loft_str t) {
    return idx < 0 || (uint64_t) idx >= t.len ? -1 : (int64_t) (unsigned char) t.p[idx];
}
static void loft_web_sleep_ms(loft_cx *cx, int64_t ms) { loft_sock_nap(cx, ms); }
static void loft_web_frame_yield(loft_cx *cx) {}

/* ── The WebSocket client ── */

typedef struct loft_web_conn {
    char *url;    /* 0: a closed slot */
    loft_stream st; /* `fd < 0`: down, reconnected after the backoff */
    int64_t last_attempt_ms;
    int backoff;
} loft_web_conn;

static const int64_t loft_web_backoff_ms[] = { 100, 250, 500, 1000, 2500, 5000, 10000 };
#define LOFT_WEB_BACKOFFS ((int) (sizeof loft_web_backoff_ms / sizeof loft_web_backoff_ms[0]))

static int64_t loft_web_now_ms(loft_cx *cx) { return loft_now_us(cx) / 1000; }

/* `(tls, host, port, path)` of a `ws://` / `wss://` URL, the port defaulting by scheme. */
static int loft_web_parse(loft_cx *cx, const char *url, int *tls, char *host, size_t hcap, char *port, char *path, size_t pcap) {
    const char *rest;
    if (strncmp(url, "wss://", 6) == 0) { *tls = 1; rest = url + 6; snprintf(port, 16, "443"); }
    else if (strncmp(url, "ws://", 5) == 0) { *tls = 0; rest = url + 5; snprintf(port, 16, "80"); }
    else return 0;
    const char *slash = strchr(rest, '/');
    size_t alen = slash ? (size_t) (slash - rest) : strlen(rest);
    snprintf(path, pcap, "%s", slash ? slash : "/");
    const char *colon = 0;
    for (size_t i = 0; i < alen; i++)
        if (rest[i] == ':') colon = rest + i;
    size_t hl = colon ? (size_t) (colon - rest) : alen;
    if (hl == 0 || hl >= hcap) return 0;
    memcpy(host, rest, hl);
    host[hl] = 0;
    if (colon) {
        size_t pl = alen - hl - 1;
        if (pl == 0 || pl > 5) return 0;
        for (size_t i = 0; i < pl; i++)
            if (colon[1 + i] < '0' || colon[1 + i] > '9') return 0;
        memcpy(port, colon + 1, pl);
        port[pl] = 0;
    }
    return 1;
}

/* A frame mask or a handshake nonce, from the operating system's generator: RFC 6455 § 5.3
 * asks that a client's masks be unpredictable, since a mask an observer can work out lets a
 * page choose the bytes an intermediary sees.  The clock-seeded generator below is only for a
 * host with no such source. */
#if defined(_WIN32)
/* `RtlGenRandom`, as `ntsecapi.h` declares it (that header wants types `windows.h` lacks). */
BOOLEAN WINAPI SystemFunction036(PVOID buffer, ULONG length);
#if defined(_MSC_VER)
#pragma comment(lib, "advapi32.lib")
#endif
#elif defined(__ANDROID__)
/* bionic declares `getentropy` only from API 28, above the build's default 24;
 * `arc4random_buf` is in <stdlib.h> at every level. */
#include <stdlib.h>
#elif defined(__APPLE__) || defined(__linux__)
/* `getentropy`: glibc's <unistd.h> declares it only outside the unit's strict POSIX request
 * (`loft_os.h`); <sys/random.h> declares it on every request. */
#include <sys/random.h>
#endif
static void loft_web_random(loft_cx *cx, uint8_t *out, size_t n) {
#if defined(_WIN32)
    if (SystemFunction036(out, (ULONG) n)) return;
#elif defined(__ANDROID__)
    arc4random_buf(out, n);
    return;
#elif defined(__APPLE__) || defined(__linux__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__)
    if (n <= 256 && getentropy(out, n) == 0) return;
#endif
    if (!cx->ws_mask_seed) cx->ws_mask_seed = (uint64_t) loft_now_us(cx) ^ 0xDEADBEEFull;
    for (size_t i = 0; i < n; i++) {
        cx->ws_mask_seed = cx->ws_mask_seed * 6364136223846793005ull + 1442695040888963407ull;
        out[i] = (uint8_t) (cx->ws_mask_seed >> 33);
    }
}

static int loft_web_write_frame(loft_cx *cx, loft_stream *s, int opcode, const char *p, size_t n) {
    uint8_t mask[4];
    loft_web_random(cx, mask, 4);
    return loft_ws_write_frame(cx, s, opcode, p, n, mask);
}

/* One frame: 1 with its opcode and payload, 0 when the stream failed or ended. */
static int loft_web_read_frame(loft_cx *cx, loft_stream *s, int *opcode, loft_text *payload) {
    return loft_ws_read_frame(cx, s, opcode, payload, loft_web_max_frame(), 0);
}

/* The upgrade; the head is read a byte at a time, so a frame sent right after the 101 stays
 * in the stream for the first receive. */
static int loft_web_handshake(loft_cx *cx, loft_stream *s, const char *host, const char *port, const char *path) {
    static const char b64[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    uint8_t raw[16];
    char nonce[25];
    loft_web_random(cx, raw, 16);
    size_t o = 0;
    for (int i = 0; i < 16; i += 3) {
        uint32_t v = (uint32_t) raw[i] << 16 | (i + 1 < 16 ? (uint32_t) raw[i + 1] << 8 : 0) | (i + 2 < 16 ? raw[i + 2] : 0);
        nonce[o++] = b64[(v >> 18) & 63];
        nonce[o++] = b64[(v >> 12) & 63];
        nonce[o++] = i + 1 < 16 ? b64[(v >> 6) & 63] : '=';
        nonce[o++] = i + 2 < 16 ? b64[v & 63] : '=';
    }
    nonce[o] = 0;
    char req[1024];
    int rn = snprintf(req, sizeof req,
                      "GET %s HTTP/1.1\r\nHost: %s:%s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                      "Sec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n\r\n",
                      path, host, port, nonce);
    if (rn <= 0 || (size_t) rn >= sizeof req || !loft_stream_write_all(cx, s, req, (size_t) rn)) return 0;
    loft_text head = { 0, 0, 0 };
    int ok = loft_http_head(cx, s, &head);
    if (ok) {
        ok = head.len > 12 && (strncmp(head.p, "HTTP/1.1 101", 12) == 0 || strncmp(head.p, "HTTP/1.0 101", 12) == 0);
        const char *v;
        size_t vn;
        char want[29];
        loft_ws_accept_key(cx, nonce, strlen(nonce), want);
        ok = ok && loft_http_header(cx, &head, "sec-websocket-accept", &v, &vn) && vn == strlen(want) && memcmp(v, want, vn) == 0;
    }
    free(head.p);
    return ok;
}

/* Connect and upgrade, trying every address the host resolves to; a failed TLS handshake refuses
 * that address, never falling back to plaintext.  1 with the stream live. */
static int loft_web_open(loft_cx *cx, const char *url, loft_stream *out) {
    int tls;
    char host[512], port[16], path[2048];
    out->fd = -1;
    out->tls = 0;
    if (!loft_web_parse(cx, url, &tls, host, sizeof host, port, path, sizeof path)) return 0;
    struct addrinfo hints, *res = 0;
    memset(&hints, 0, sizeof hints);
    hints.ai_socktype = SOCK_STREAM;
    loft_sock_ready(cx);
    if (getaddrinfo(host, port, &hints, &res) != 0) return 0;
    int live = 0;
    for (struct addrinfo *ai = res; ai && !live; ai = ai->ai_next) {
        int fd = loft_sock_open(cx, ai->ai_family, SOCK_STREAM, 0);
        if (fd < 0) continue;
        loft_sock_cloexec(cx, fd);
        if (!loft_sock_connect_within(cx, fd, ai->ai_addr, (socklen_t) ai->ai_addrlen, 2000)) {
            loft_sock_close(cx, fd);
            continue;
        }
        /* A peer that accepts but never answers the upgrade fails the attempt within 2 s. */
        loft_sock_timeout(cx, fd, 2000);
        loft_stream st = { fd, 0 };
        char why[768];
        if ((tls && !loft_stream_tls(cx, &st, host, why, sizeof why)) || !loft_web_handshake(cx, &st, host, port, path)) {
            loft_stream_close(cx, &st);
            continue;
        }
        *out = st;
        live = 1;
    }
    freeaddrinfo(res);
    return live;
}

static loft_web_conn *loft_web_get(loft_cx *cx, int64_t h) {
    if (h < 0 || (uint64_t) h >= cx->web_nconns || !cx->web_conns[h].url) return 0;
    return &cx->web_conns[h];
}

static void loft_web_down(loft_cx *cx, loft_web_conn *c) {
    if (c->st.fd >= 0) loft_stream_close(cx, &c->st);
    c->last_attempt_ms = loft_web_now_ms(cx);
    if (c->backoff < LOFT_WEB_BACKOFFS - 1) c->backoff++;
}

/* Live, or reconnected once the backoff since the last attempt has passed. */
static int loft_web_ensure(loft_cx *cx, loft_web_conn *c) {
    if (c->st.fd >= 0) return 1;
    if (loft_web_now_ms(cx) - c->last_attempt_ms < loft_web_backoff_ms[c->backoff]) return 0;
    c->last_attempt_ms = loft_web_now_ms(cx);
    if (loft_web_open(cx, c->url, &c->st)) {
        c->backoff = 0;
        return 1;
    }
    if (c->backoff < LOFT_WEB_BACKOFFS - 1) c->backoff++;
    return 0;
}

/* A session's handle, or -1 for a URL that is not `ws://` / `wss://`.  A first attempt that
 * fails still makes the session; the next send or receive retries. */
static int64_t loft_web_ws_connect(loft_cx *cx, loft_str url) {
    char *u = loft_cstr_own(cx, url);
    int tls;
    char host[512], port[16], path[2048];
    if (!loft_web_parse(cx, u, &tls, host, sizeof host, port, path, sizeof path)) {
        free(u);
        return -1;
    }
    cx->web_conns = (loft_web_conn *) realloc(cx->web_conns, (cx->web_nconns + 1) * sizeof *cx->web_conns);
    if (!cx->web_conns) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_web_conn *c = &cx->web_conns[cx->web_nconns];
    c->url = u;
    c->backoff = 0;
    loft_web_open(cx, u, &c->st);
    c->last_attempt_ms = loft_web_now_ms(cx);
    return (int64_t) cx->web_nconns++;
}

static uint8_t loft_web_send(loft_cx *cx, int64_t h, int opcode, loft_str msg) {
    loft_web_conn *c = loft_web_get(cx, h);
    if (!c || !loft_web_ensure(cx, c)) return 0;
    if (loft_web_write_frame(cx, &c->st, opcode, msg.p, msg.len)) return 1;
    loft_web_down(cx, c);
    return 0;
}
static uint8_t loft_web_ws_client_send(loft_cx *cx, int64_t h, loft_str msg) { return loft_web_send(cx, h, 0x1, msg); }
static uint8_t loft_web_ws_client_send_binary(loft_cx *cx, int64_t h, loft_str msg) { return loft_web_send(cx, h, 0x2, msg); }

/* Is a frame readable within `ms`: decrypted data the TLS session holds, else the socket. */
static int loft_web_readable(loft_cx *cx, loft_web_conn *c, int ms) {
#ifdef LOFT_HTTPS
    if (c->st.tls && loft_tls_pending((struct loft_tls *) c->st.tls)) return 1;
#endif
    loft_pollfd p = { c->st.fd, POLLIN, 0 };
    return loft_sock_poll(cx, &p, 1, ms) > 0;
}

/* One frame off a live session: a text or binary frame is the answer (kept for
 * `ws_client_message`), a ping is answered, a close or a failure drops the connection. */
static int loft_web_take(loft_cx *cx, loft_web_conn *c, int ms) {
    if (!loft_web_readable(cx, c, ms)) return 0;
    int op = 0;
    loft_text payload = { 0, 0, 0 };
    int got = loft_web_read_frame(cx, &c->st, &op, &payload);
    int answer = 0;
    if (!got || op == 0x8) {
        loft_web_down(cx, c);
    } else if (op == 0x1 || op == 0x2) {
        cx->web_msg.len = 0;
        if (op == 0x1) loft_push_lossy(cx, &cx->web_msg, payload.p, payload.len);
        else loft_web_set(cx, &cx->web_msg, payload.p, payload.len);
        cx->web_op = op;
        answer = 1;
    } else if (op == 0x9) {
        loft_web_write_frame(cx, &c->st, 0xA, payload.p, payload.len);
    }
    free(payload.p);
    return answer;
}

/* Is a message ready (it is then `ws_client_message`)?  Waits a few ms for one. */
static uint8_t loft_web_ws_client_recv(loft_cx *cx, int64_t h) {
    loft_web_conn *c = loft_web_get(cx, h);
    return c && loft_web_ensure(cx, c) && loft_web_take(cx, c, 7);
}

static loft_text loft_web_ws_client_message(loft_cx *cx) { return loft_web_copy(cx, &cx->web_msg); }
static int64_t loft_web_ws_client_opcode(loft_cx *cx) { return cx->web_op; }

/* Closed for good: a close frame is sent and the handle never reconnects. */
static void loft_web_ws_client_close(loft_cx *cx, int64_t h) {
    loft_web_conn *c = loft_web_get(cx, h);
    if (!c) return;
    if (c->st.fd >= 0) {
        loft_web_write_frame(cx, &c->st, 0x8, "", 0);
        loft_stream_close(cx, &c->st);
    }
    free(c->url);
    c->url = 0;
}

static void loft_web_ws_group_clear(loft_cx *cx) {
    cx->web_ngroup = 0;
    cx->web_group_offset = 0;
}
static void loft_web_ws_group_add(loft_cx *cx, int64_t h) {
    if (cx->web_ngroup == cx->web_group_cap) {
        cx->web_group_cap = cx->web_group_cap ? 2 * cx->web_group_cap : 8;
        cx->web_group = (int64_t *) realloc(cx->web_group, cx->web_group_cap * sizeof *cx->web_group);
        if (!cx->web_group) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    cx->web_group[cx->web_ngroup++] = h;
}

/* The first grouped handle, round from where the last poll left off, with a message ready, or
 * -1; each socket is probed without waiting. */
static int64_t loft_web_ws_group_poll(loft_cx *cx) {
    size_t n = cx->web_ngroup;
    for (size_t i = 0; i < n; i++) {
        size_t at = (cx->web_group_offset + i) % n;
        loft_web_conn *c = loft_web_get(cx, cx->web_group[at]);
        if (c && loft_web_ensure(cx, c) && loft_web_take(cx, c, 0)) {
            cx->web_group_offset = (at + 1) % n;
            return cx->web_group[at];
        }
    }
    return -1;
}
#endif
#endif
