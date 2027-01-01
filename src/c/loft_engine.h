/* ── lib/engine_host: the kernel's mechanics (src/engine_host.rs) ──────────────────────────────
 * The natives behind `lib/engine_host`, which owns no game meaning: the socket pump (non-blocking,
 * a peek before every frame read), the event queue, drift-free ticks, class-routed send and
 * broadcast, and the state-sync channel over UDP — one datagram socket on the listener's port, a
 * per-connection session key handed over with the cid in the 101 response (`X-Loft-UDP`), every
 * datagram sealed under it (`loft_eh_seal`: the format is `engine_host.rs` § the seal, and the two
 * runtimes speak it to each other), a sealed hello binding a source address to its connection, and
 * sync samples conflating to the newest per sender, kind and (for a keyed kind) entity.  Both roles share one queue and one conflation machinery: the
 * listener (`run`) and the connector (`run_client`, or a transportless local kernel).  The
 * `D!:` debug control channel answers as a build with no live tier does, but for the rebuild
 * and the swap, which a C build carries (below).  `http_fetch` returns at
 * once and completes as a kind-3 event, its request on a worker thread.  Every host with sockets
 * (`loft_sock.h`: POSIX and Windows).
 *
 * A browser page (LOFT_BROWSER) has the connector's half: `run_local` and `run_client` over the
 * page's own WebSocket and `fetch` (`loft_web_page.h`), a turn of the loop ending in a wait for the
 * next frame.  It cannot listen, has no UDP path and swaps no build itself.  Elsewhere the kernel
 * can neither listen nor connect.  Compiled in for a unit that reaches a kernel native
 * (LOFT_ENGINE). */
#ifdef LOFT_ENGINE
#include <ctype.h>
#if defined(LOFT_SOCKETS) && !defined(LOFT_NO_THREADS) && !defined(LOFT_STRICT)
#if !defined(_WIN32)
#include <pthread.h>
#endif
#define LOFT_EH_THREADS 1
#endif

#define LOFT_EH_UDP_TIMEOUT_US 3000000
/* The whole datagram's cap, seal included (`LOFT_EH_SEAL` bytes: a payload gets 1171). */
#define LOFT_EH_UDP_MAX 1200
/* The sealed datagram (`engine_host.rs` § the seal): kind, cid (4 bytes) and seq (8) before the
 * payload, a 16-byte tag after it; the session key is 32 bytes. */
#define LOFT_EH_KEY 32
#define LOFT_EH_HEAD 13
#define LOFT_EH_TAG 16
#define LOFT_EH_SEAL (LOFT_EH_HEAD + LOFT_EH_TAG)
#define LOFT_EH_TO_LISTENER 'c'
#define LOFT_EH_TO_CLIENT 's'
#define LOFT_EH_HELLO_US 200000
#define LOFT_EH_KEEPALIVE_US 500000
#define LOFT_EH_SLOTS_MAX 256

/* One pumped event: connect (0), message (1), disconnect (2), an HTTP completion (3). */
typedef struct { int64_t cid, kind, status; loft_text payload; } loft_eh_event;
typedef struct { loft_eh_event *v; size_t head, n, cap; } loft_eh_queue;
/* The authenticated seqs a receiver has taken: the highest, and which of the 63 below it. */
typedef struct { loft_word hi; uint64_t seen; } loft_eh_replay;

/* How much one pump reads from one peer, and how much the event queue holds before a pump reads
 * no more (engine_host.rs `PeerBudget`): frames past either wait in the socket, where TCP's own
 * window slows the peer that sends them. */
#define LOFT_EH_PEER_FRAMES 64u
#define LOFT_EH_PEER_BYTES ((size_t) 1 << 20)
#define LOFT_EH_QUEUE_EVENTS 4096u
#define LOFT_EH_QUEUE_BYTES ((size_t) 64 << 20)

/* The payload bytes queue `q` holds. */
static size_t loft_eh_queued(loft_cx *cx, const loft_eh_queue *q) {
    size_t b = 0;
    for (size_t i = q->head; i < q->n; i++) b += q->v[i].payload.len;
    return b;
}

/* Whether a pump may read another frame from a peer that has given `frames` frames of `bytes`
 * bytes so far, into queue `q` holding `queued` bytes. */
static int loft_eh_room(loft_cx *cx, const loft_eh_queue *q, size_t queued, size_t frames, size_t bytes) {
    return frames < LOFT_EH_PEER_FRAMES && bytes < LOFT_EH_PEER_BYTES && q->n - q->head < LOFT_EH_QUEUE_EVENTS
        && queued < LOFT_EH_QUEUE_BYTES;
}

static void loft_eh_push(loft_cx *cx, loft_eh_queue *q, int64_t cid, int64_t kind, int64_t status, const char *p, size_t n) {
    if (q->head > 0 && q->head == q->n) q->head = q->n = 0;
    if (q->n == q->cap) {
        if (q->head > 0) {
            memmove(q->v, q->v + q->head, (q->n - q->head) * sizeof *q->v);
            q->n -= q->head;
            q->head = 0;
        }
        if (q->n == q->cap) {
            q->cap = q->cap ? q->cap * 2 : 16;
            q->v = (loft_eh_event *) realloc(q->v, q->cap * sizeof *q->v);
            if (!q->v) { fputs("loft: out of memory\n", stderr); abort(); }
        }
    }
    loft_eh_event *e = &q->v[q->n++];
    e->cid = cid;
    e->kind = kind;
    e->status = status;
    e->payload.p = 0;
    e->payload.len = e->payload.cap = 0;
    loft_push(cx, &e->payload, p, n);
}

/* Pop the head into `last` (its old payload freed): 0 when the queue is empty. */
static int loft_eh_pop(loft_cx *cx, loft_eh_queue *q, loft_eh_event *last) {
    if (q->head >= q->n) return 0;
    free(last->payload.p);
    *last = q->v[q->head++];
    return 1;
}

static void loft_eh_queue_free(loft_cx *cx, loft_eh_queue *q) {
    for (size_t i = q->head; i < q->n; i++) free(q->v[i].payload.p);
    free(q->v);
    q->v = 0;
    q->head = q->n = q->cap = 0;
}

/* ── The wire-schema table and conflation (shared by both roles) ── */

/* `msg_id -> keyed?` for the kinds whose messages are latest-value state. */
LOFT_STATE int64_t *loft_eh_sync_id LOFT_INIT(0);
LOFT_STATE uint8_t *loft_eh_sync_keyed LOFT_INIT(0);
LOFT_STATE size_t loft_eh_nsync LOFT_INIT(0);

static void loft_eh_sync_declare(loft_cx *cx, int64_t id, uint8_t keyed) {
    for (size_t i = 0; i < loft_eh_nsync; i++) {
        if (loft_eh_sync_id[i] == id) {
            loft_eh_sync_keyed[i] = keyed;
            return;
        }
    }
    loft_eh_sync_id = (int64_t *) realloc(loft_eh_sync_id, (loft_eh_nsync + 1) * sizeof *loft_eh_sync_id);
    loft_eh_sync_keyed = (uint8_t *) realloc(loft_eh_sync_keyed, loft_eh_nsync + 1);
    if (!loft_eh_sync_id || !loft_eh_sync_keyed) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_eh_sync_id[loft_eh_nsync] = id;
    loft_eh_sync_keyed[loft_eh_nsync++] = keyed;
}

/* `str::parse::<i64>` over `p[0..n]`: 0 when it is not a whole decimal integer. */
static int loft_eh_int(loft_cx *cx, const char *p, size_t n, int64_t *v) {
    if (n == 0 || n > 20) return 0;
    size_t i = 0;
    int neg = 0;
    if (p[0] == '+' || p[0] == '-') {
        neg = p[0] == '-';
        i = 1;
        if (n == 1) return 0;
    }
    uint64_t x = 0;
    for (; i < n; i++) {
        if (p[i] < '0' || p[i] > '9') return 0;
        uint64_t d = (uint64_t) (p[i] - '0');
        if (x > (UINT64_MAX - d) / 10) return 0;
        x = x * 10 + d;
    }
    if (x > (uint64_t) INT64_MAX + (uint64_t) neg) return 0;
    *v = neg ? (int64_t) (0 - x) : (int64_t) x;
    return 1;
}

/* The leading `<digits>:` of a wire message, or -1 when unframed. */
static int64_t loft_eh_msg_id(loft_cx *cx, const char *p, size_t n) {
    const char *c = (const char *) memchr(p, ':', n);
    int64_t id;
    return c && loft_eh_int(cx, p, (size_t) (c - p), &id) ? id : -1;
}

/* -1 when `id` is undeclared, else whether it is keyed. */
static int loft_eh_sync_kind(loft_cx *cx, int64_t id) {
    for (size_t i = 0; i < loft_eh_nsync; i++)
        if (loft_eh_sync_id[i] == id) return loft_eh_sync_keyed[i];
    return -1;
}

static int loft_eh_is_sync(loft_cx *cx, const char *p, size_t n) {
    int64_t id = loft_eh_msg_id(cx, p, n);
    return id >= 0 && loft_eh_sync_kind(cx, id) >= 0;
}

/* One conflation slot: the newest sync message from one peer for one (msg_id, key). */
typedef struct { int64_t msg_id, seq; loft_text key, payload; int dirty; } loft_eh_slot;
typedef struct { loft_eh_slot *v; size_t n; } loft_eh_slots;

static void loft_eh_slots_free(loft_cx *cx, loft_eh_slots *s) {
    for (size_t i = 0; i < s->n; i++) {
        free(s->v[i].key.p);
        free(s->v[i].payload.p);
    }
    free(s->v);
    s->v = 0;
    s->n = 0;
}

/* The slot for this payload's (msg_id, key) — the key is a keyed kind's first comma field —
 * made when new; 0 past the slot cap (sync is loss-tolerant: over-cap drops). */
static loft_eh_slot *loft_eh_slot_for(loft_cx *cx, loft_eh_slots *s, const char *p, size_t n) {
    int64_t id = loft_eh_msg_id(cx, p, n);
    const char *key = "";
    size_t klen = 0;
    if (id >= 0 && loft_eh_sync_kind(cx, id) == 1) {
        const char *c = (const char *) memchr(p, ':', n);
        key = c + 1;
        const char *comma = (const char *) memchr(key, ',', n - (size_t) (key - p));
        klen = comma ? (size_t) (comma - key) : n - (size_t) (key - p);
    }
    for (size_t i = 0; i < s->n; i++)
        if (s->v[i].msg_id == id && s->v[i].key.len == klen && (klen == 0 || memcmp(s->v[i].key.p, key, klen) == 0))
            return &s->v[i];
    if (s->n >= LOFT_EH_SLOTS_MAX) return 0;
    s->v = (loft_eh_slot *) realloc(s->v, (s->n + 1) * sizeof *s->v);
    if (!s->v) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_eh_slot *slot = &s->v[s->n++];
    memset(slot, 0, sizeof *slot);
    slot->msg_id = id;
    slot->seq = -1;
    loft_push(cx, &slot->key, key, klen);
    return slot;
}

/* A sync message over an ordered carrier: arrival order is the seq. */
static void loft_eh_conflate_ws(loft_cx *cx, loft_eh_slots *s, const char *p, size_t n) {
    loft_eh_slot *slot = loft_eh_slot_for(cx, s, p, n);
    if (!slot) return;
    slot->seq += 1;
    slot->payload.len = 0;
    loft_push(cx, &slot->payload, p, n);
    slot->dirty = 1;
}

/* A seq-stamped sync message: a higher seq overwrites, a stale one is dropped. */
static void loft_eh_conflate(loft_cx *cx, loft_eh_slots *s, int64_t seq, const char *p, size_t n) {
    loft_eh_slot *slot = loft_eh_slot_for(cx, s, p, n);
    if (!slot || seq <= slot->seq) return;
    slot->seq = seq;
    slot->payload.len = 0;
    loft_push(cx, &slot->payload, p, n);
    slot->dirty = 1;
}

/* `S:<seq>:<payload>`: 1 and its parts when `p` is one. */
static int loft_eh_seq_frame(loft_cx *cx, const char *p, size_t n, int64_t *seq, const char **body, size_t *blen) {
    if (n < 2 || p[0] != 'S' || p[1] != ':') return 0;
    const char *c = (const char *) memchr(p + 2, ':', n - 2);
    if (!c || !loft_eh_int(cx, p + 2, (size_t) (c - p - 2), seq)) return 0;
    *body = c + 1;
    *blen = n - (size_t) (c + 1 - p);
    return 1;
}

static loft_text loft_eh_copy(loft_cx *cx, const loft_text *t) {
    loft_text out = { 0, 0, 0 };
    loft_push(cx, &out, t->p, t->len);
    return out;
}

/* ── Non-blocking outbound HTTP: the request runs on a worker; its completion is parked here and
 * drained into the pumping host's queue as an ordinary kind-3 event (cid = the request id). ── */

typedef struct { int64_t id, status; loft_text body; } loft_eh_done;
LOFT_STATE loft_eh_done *loft_eh_dones LOFT_INIT(0);
LOFT_STATE size_t loft_eh_ndone LOFT_INIT(0);
LOFT_STATE int64_t loft_eh_http_next LOFT_INIT(1);
/* The lock between a worker parking its completion and the pump draining them. */
#if defined(LOFT_EH_THREADS) && defined(_WIN32)
LOFT_STATE SRWLOCK loft_eh_done_lock LOFT_INIT(SRWLOCK_INIT);
#define LOFT_EH_LOCK() AcquireSRWLockExclusive(&loft_eh_done_lock)
#define LOFT_EH_UNLOCK() ReleaseSRWLockExclusive(&loft_eh_done_lock)
#elif defined(LOFT_EH_THREADS)
LOFT_STATE pthread_mutex_t loft_eh_done_lock LOFT_INIT(PTHREAD_MUTEX_INITIALIZER);
#define LOFT_EH_LOCK() pthread_mutex_lock(&loft_eh_done_lock)
#define LOFT_EH_UNLOCK() pthread_mutex_unlock(&loft_eh_done_lock)
#else
#define LOFT_EH_LOCK() ((void) 0)
#define LOFT_EH_UNLOCK() ((void) 0)
#endif

static void loft_eh_park(loft_cx *cx, int64_t id, int64_t status, const char *body, size_t n) {
    LOFT_EH_LOCK();
    loft_eh_dones = (loft_eh_done *) realloc(loft_eh_dones, (loft_eh_ndone + 1) * sizeof *loft_eh_dones);
    if (!loft_eh_dones) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_eh_done *d = &loft_eh_dones[loft_eh_ndone++];
    d->id = id;
    d->status = status;
    d->body.p = 0;
    d->body.len = d->body.cap = 0;
    loft_push(cx, &d->body, body, n);
    LOFT_EH_UNLOCK();
}

#if defined(LOFT_BROWSER)
/* The requests of a page: each one's `fetch`, asked every turn, and when it is given up. */
typedef struct { loft_word id, by; int32_t h; } loft_eh_fetch;
LOFT_STATE loft_eh_fetch *loft_eh_fetches LOFT_INIT(0);
LOFT_STATE size_t loft_eh_nfetch LOFT_INIT(0);

static void loft_eh_poll_fetches(loft_cx *cx) {
    size_t kept = 0;
    for (size_t i = 0; i < loft_eh_nfetch; i++) {
        loft_eh_fetch f = loft_eh_fetches[i];
        int32_t got = loft_wbi_http_poll(f.h);
        if (got == 0 && loft_now_us(cx) < f.by) {
            loft_eh_fetches[kept++] = f;
            continue;
        }
        if (got == 1) {
            loft_text body = { 0, 0, 0 };
            loft_wp_fill(cx, &body, loft_wbi_http_body_len(f.h), f.h, loft_wbi_http_body_copy);
            loft_eh_park(cx, f.id, loft_wbi_http_status(f.h), body.p ? body.p : "", body.len);
            free(body.p);
        } else {
            static const char lost[] = "the request failed", late[] = "the request timed out";
            if (got == 0) loft_eh_park(cx, f.id, -1, late, sizeof late - 1);
            else loft_eh_park(cx, f.id, -1, lost, sizeof lost - 1);
        }
        loft_wbi_http_free(f.h);
    }
    loft_eh_nfetch = kept;
}
#endif

static void loft_eh_drain_http(loft_cx *cx, loft_eh_queue *q) {
#if defined(LOFT_BROWSER)
    loft_eh_poll_fetches(cx);
#endif
    LOFT_EH_LOCK();
    for (size_t i = 0; i < loft_eh_ndone; i++) {
        loft_eh_push(cx, q, loft_eh_dones[i].id, 3, loft_eh_dones[i].status, loft_eh_dones[i].body.p,
                     loft_eh_dones[i].body.len);
        free(loft_eh_dones[i].body.p);
    }
    loft_eh_ndone = 0;
    LOFT_EH_UNLOCK();
}

#if defined(LOFT_SOCKETS)
/* ── Socket mechanics ── */

/* Every byte of `p`, or 0. */
static int loft_eh_write_all(loft_cx *cx, int fd, const char *p, size_t n) {
    int prof = loft_net_prof_enabled();
    size_t total = n;
    uint64_t t0 = prof ? loft_net_prof_mono_us() : 0;
    while (n > 0) {
#if defined(MSG_NOSIGNAL)
        long w = loft_sock_send(cx, fd, p, n, MSG_NOSIGNAL);
#else
        long w = loft_sock_send(cx, fd, p, n, 0);
#endif
        if (w < 0 && loft_sock_interrupted(cx)) continue;
        if (w <= 0) {
            if (prof) {
                int out = w < 0 && loft_sock_would_block(cx) ? LOFT_NP_TIMED_OUT : LOFT_NP_FAILED;
                loft_net_prof_record("engine_host/write", loft_net_prof_mono_us() - t0, out, 0, total - n);
            }
            return 0;
        }
        p += w;
        n -= (size_t) w;
    }
    if (prof) loft_net_prof_record("engine_host/write", loft_net_prof_mono_us() - t0, LOFT_NP_OK, 0, total);
    return 1;
}

/* `MESSAGE_BUDGET`: how long one message may take to arrive once its first bytes are here — the
 * upgrade request's head, and a frame.  The socket's read timeout bounds ONE read, and the pump
 * serves every peer from one thread: a peer that sends a byte per read would hold it for as long
 * as it liked.  `cx->eh_by` is when the message being read must be whole; 0 outside one. */
#define LOFT_EH_MESSAGE_US 5000000

/* The program ends behind what it just wrote to `fd`: the peer is told that nothing follows, and has a
 * second to read it and close.  Windows resets the connections of a process that ends, and a reset takes
 * away what the peer has not read yet. */
static void loft_eh_read_before_the_end(loft_cx *cx, int fd) {
    if (fd < 0) return;
    loft_word by = loft_now_us(cx) + 1000000;
    char rest[256];
    loft_sock_end_write(cx, fd);
    for (loft_word left = 1000000; left > 0; left = by - loft_now_us(cx)) {
        loft_pollfd p = { fd, POLLIN, 0 };
        if (loft_sock_poll(cx, &p, 1, (int) (left / 1000) + 1) > 0 && loft_sock_recv(cx, fd, rest, sizeof rest, 0) <= 0) return;
    }
}

/* Exactly `n` bytes, within the socket's read timeout and the message's budget, or 0. */
static int loft_eh_read_exact(loft_cx *cx, int fd, void *buf, size_t n) {
    int prof = loft_net_prof_enabled();
    size_t total = n;
    uint64_t t0 = prof ? loft_net_prof_mono_us() : 0;
    uint8_t *p = (uint8_t *) buf;
    while (n > 0) {
        if (cx->eh_by && loft_now_us(cx) > cx->eh_by) {
            if (prof) loft_net_prof_record("engine_host/read", loft_net_prof_mono_us() - t0, LOFT_NP_TIMED_OUT, 20000, total - n);
            return 0;
        }
        long r = loft_sock_recv(cx, fd, p, n, 0);
        if (r < 0 && loft_sock_interrupted(cx)) continue;
        if (r <= 0) {
            if (prof) {
                int out = r < 0 && loft_sock_would_block(cx) ? LOFT_NP_TIMED_OUT : LOFT_NP_FAILED;
                loft_net_prof_record("engine_host/read", loft_net_prof_mono_us() - t0, out, 20000, total - n);
            }
            return 0;
        }
        p += r;
        n -= (size_t) r;
    }
    if (prof) loft_net_prof_record("engine_host/read", loft_net_prof_mono_us() - t0, LOFT_NP_OK, 20000, total);
    return 1;
}

/* Read an HTTP head to its blank line, a byte at a time (no over-read past it); 0 on a closed or
 * silent socket, or a head past 16 KiB. */
static int loft_eh_read_head_budget(loft_cx *cx, int fd, loft_text *head, uint64_t budget_us) {
    int prof = loft_net_prof_enabled();
    loft_word by = loft_now_us(cx) + LOFT_EH_MESSAGE_US;
    while (head->len < 4 || memcmp(head->p + head->len - 4, "\r\n\r\n", 4) != 0) {
        char b;
        if (loft_now_us(cx) > by) return 0;
        uint64_t t0 = prof ? loft_net_prof_mono_us() : 0;
        long r = loft_sock_recv(cx, fd, &b, 1, 0);
        if (r < 0 && loft_sock_interrupted(cx)) continue;
        if (prof) {
            int out = r == 1 ? LOFT_NP_OK : (r < 0 && loft_sock_would_block(cx) ? LOFT_NP_TIMED_OUT : LOFT_NP_FAILED);
            loft_net_prof_record("ws_upgrade/header_read", loft_net_prof_mono_us() - t0, out, budget_us, r == 1 ? 1 : 0);
        }
        if (r != 1) return 0;
        loft_push(cx, head, &b, 1);
        if (head->len > 16 * 1024) return 0;
    }
    return 1;
}

static int loft_eh_read_head(loft_cx *cx, int fd, loft_text *head) {
    return loft_eh_read_head_budget(cx, fd, head, 500000);
}

#if defined(_WIN32)
/* `RtlGenRandom`, as `ntsecapi.h` declares it (that header wants types `windows.h` lacks). */
BOOLEAN WINAPI SystemFunction036(PVOID buffer, ULONG length);
#if defined(_MSC_VER)
#pragma comment(lib, "advapi32.lib")
#endif
#endif

/* `n` bytes of the operating system's random source: 1 when `out` holds them, 0 when the host
 * gave none — a caller that needs a secret then has none, never a guessable one. */
static int loft_eh_os_random(uint8_t *out, size_t n) {
#if defined(_WIN32)
    return SystemFunction036(out, (ULONG) n) ? 1 : 0;
#else
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) return 0;
    size_t got = 0;
    while (got < n) {
        long r = (long) read(fd, out + got, n - got);
        if (r <= 0) break;
        got += (size_t) r;
    }
    close(fd);
    return got == n;
#endif
}

/* `debug_token::token` (`@C172`): this run's debug token — `LOFT_DEBUG_TOKEN` when it holds 32 to
 * 128 hexadecimal digits and nothing else, else 128 bits of the OS's random source as 32 digits —
 * or NULL when none can be had, and then no debug connection is answered. */
LOFT_STATE char loft_eh_tok[129];
LOFT_STATE int loft_eh_tok_state LOFT_INIT(-1);
static const char *loft_eh_debug_token(loft_cx *cx) {
    int st;
    LOFT_PUB_GET(loft_eh_tok_state, st);
    if (st < 0) {
        const char *given = getenv("LOFT_DEBUG_TOKEN");
        size_t gn = given ? strlen(given) : 0;
        int ok = gn >= 32 && gn <= 128;
        for (size_t i = 0; ok && i < gn; i++) ok = isxdigit((unsigned char) given[i]) != 0;
        if (ok) {
            for (size_t i = 0; i < gn; i++) loft_eh_tok[i] = (char) tolower((unsigned char) given[i]);
            loft_eh_tok[gn] = 0;
            st = 1;
        } else {
            uint8_t b[16];
            st = loft_eh_os_random(b, sizeof b);
            for (size_t i = 0; st && i < sizeof b; i++) snprintf(loft_eh_tok + 2 * i, 3, "%02x", b[i]);
        }
        LOFT_PUB_SET(loft_eh_tok_state, st);
    }
    return st ? loft_eh_tok : 0;
}

/* `debug_token::admits`: whether the request target on the head's first line (`GET /ws?t=… …`)
 * names this run's token, compared in a time that does not depend on how much of it matches. */
static int loft_eh_admits(loft_cx *cx, const char *head, size_t n) {
    const char *want = loft_eh_debug_token(cx);
    if (!want) return 0;
    size_t wn = strlen(want);
    const char *nl = (const char *) memchr(head, '\n', n);
    if (nl) n = (size_t) (nl - head);
    const char *sp = (const char *) memchr(head, ' ', n);
    if (!sp) return 0;
    const char *t = sp + 1, *end = head + n;
    const char *te = t;
    while (te < end && *te != ' ' && *te != '\r' && *te != '\n') te++;
    const char *q = (const char *) memchr(t, '?', (size_t) (te - t));
    if (!q) return 0;
    int found = 0;
    for (const char *kv = q + 1; kv < te;) {
        const char *amp = (const char *) memchr(kv, '&', (size_t) (te - kv));
        const char *kve = amp ? amp : te;
        if (kve - kv >= 2 && kv[0] == 't' && kv[1] == '=' && (size_t) (kve - kv - 2) == wn) {
            unsigned char d = 0;
            for (size_t i = 0; i < wn; i++) d |= (unsigned char) (kv[2 + i] ^ want[i]);
            found |= d == 0;
        }
        kv = amp ? amp + 1 : te;
    }
    return found;
}

/* `ws_handshake::foreign_origin`: an `Origin` that is anything but `http://` on a loopback name,
 * at any port.  Any site a browser on this machine has open connects from loopback, and names
 * itself here. */
static int loft_eh_foreign_origin(loft_cx *cx, const char *v, size_t n) {
    static const char *const names[] = { "127.0.0.1", "localhost", "[::1]" };
    if (n < 7 || memcmp(v, "http://", 7) != 0) return 1;
    v += 7;
    n -= 7;
    size_t e = n;
    unsigned long port = 0;
    while (e > 0 && v[e - 1] >= '0' && v[e - 1] <= '9' && n - e < 5) e--;
    for (size_t i = e; i < n; i++) port = port * 10 + (unsigned long) (v[i] - '0');
    if (e > 0 && e < n && v[e - 1] == ':' && port <= 65535) n = e - 1;
    for (size_t i = 0; i < sizeof names / sizeof *names; i++) {
        if (strlen(names[i]) == n && memcmp(v, names[i], n) == 0) return 0;
    }
    return 1;
}

/* Upgrade a freshly accepted stream: read the request head (bounded), answer the handshake, the
 * UDP offer (`<cid>:<session key>`, `loft_eh_offer`) riding the 101 as `X-Loft-UDP` when there
 * is one.  0 drops the connection;
 * `*foreign_page` says whether the request came from a page of another site, which a game takes
 * as a peer and the debug control channel does not: `control_only` drops it unanswered, and a
 * request that does not name this run's debug token (`*agent`, `@C172`) too. */
static int loft_eh_ws_upgrade(loft_cx *cx, int fd, const char *offer, int control_only, int *foreign_page, int *agent) {
    loft_sock_blocking(cx, fd, 1);
    loft_sock_timeout(cx, fd, 500);
    loft_text head = { 0, 0, 0 };
    const char *v;
    size_t vn;
    int ok = loft_eh_read_head(cx, fd, &head);
    int upgrade = ok && loft_http_header(cx, &head, "upgrade", &v, &vn) && vn == 9 && strncasecmp(v, "websocket", 9) == 0;
    char accept[29];
    if (upgrade && loft_http_header(cx, &head, "sec-websocket-key", &v, &vn)) {
        loft_ws_accept_key(cx, v, vn, accept);
    } else {
        upgrade = 0;
    }
    *foreign_page = ok && loft_http_header(cx, &head, "origin", &v, &vn) && loft_eh_foreign_origin(cx, v, vn);
    /* `@C172` — a debug agent names this run's token in its request (`/ws?t=…`). */
    *agent = ok && loft_eh_admits(cx, head.p, head.len);
    free(head.p);
    if (!upgrade || (control_only && (*foreign_page || !*agent))) return 0;
    char resp[512];
    int n = snprintf(resp, sizeof resp,
                     "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                     "Sec-WebSocket-Accept: %s\r\n%s%s%s\r\n",
                     accept, *offer ? "X-Loft-UDP: " : "", offer, *offer ? "\r\n" : "");
    if (!loft_eh_write_all(cx, fd, resp, (size_t) n)) return 0;
    loft_sock_timeout(cx, fd, 20);
    return 1;
}

/* Write one frame: `mask` for a client's (RFC 6455 requires it; the key only defeats broken
 * proxies, so it is derived from the length). */
static int loft_eh_write_frame(loft_cx *cx, int fd, uint8_t opcode, const char *p, size_t n, int mask) {
    uint8_t hdr[14];
    size_t h = 0;
    hdr[h++] = (uint8_t) (0x80 | opcode);
    uint8_t m = mask ? 0x80 : 0;
    if (n <= 125) {
        hdr[h++] = (uint8_t) (m | n);
    } else if (n <= 0xFFFF) {
        hdr[h++] = (uint8_t) (m | 126);
        hdr[h++] = (uint8_t) (n >> 8);
        hdr[h++] = (uint8_t) n;
    } else {
        hdr[h++] = (uint8_t) (m | 127);
        for (int i = 7; i >= 0; i--) hdr[h++] = (uint8_t) ((uint64_t) n >> (8 * i));
    }
    loft_text frame = { 0, 0, 0 };
    if (mask) {
        uint32_t k = (uint32_t) n * 0x9E3779B9u;
        uint8_t key[4] = { (uint8_t) (k >> 24), (uint8_t) (k >> 16), (uint8_t) (k >> 8), (uint8_t) k };
        memcpy(hdr + h, key, 4);
        h += 4;
        loft_push(cx, &frame, (const char *) hdr, h);
        for (size_t i = 0; i < n; i++) {
            char c = (char) (p[i] ^ key[i % 4]);
            loft_push(cx, &frame, &c, 1);
        }
    } else {
        loft_push(cx, &frame, (const char *) hdr, h);
        loft_push(cx, &frame, p, n);
    }
    int ok = loft_eh_write_all(cx, fd, frame.p, frame.len);
    free(frame.p);
    return ok;
}

/* One frame if pending: peek first (idle costs a syscall), then the in-flight frame within the
 * short read timeout.  0 none, 1 a text frame (into `out`), 2 closed. */
static int loft_eh_read_frame_in(loft_cx *cx, int fd, loft_text *out, int from_client);

/* `from_client`: the frame comes from a client of ours, and must be masked. */
static int loft_eh_read_frame(loft_cx *cx, int fd, loft_text *out, int from_client) {
    uint8_t hdr[2];
    long peeked = loft_sock_peek(cx, fd, hdr, 2);
    if (peeked == 0 || peeked == -2) return 2;
    if (peeked < 0) return 0;
    /* One byte is enough to start: the frame is then read within its budget.  Waiting for a
     * second byte by peeking can wait for ever, because a peek consumes nothing: when that byte
     * is the last the receive window allowed, the window opens again only once it is read. */
    cx->eh_by = loft_now_us(cx) + LOFT_EH_MESSAGE_US;
    int answer = loft_eh_read_frame_in(cx, fd, out, from_client);
    cx->eh_by = 0;
    return answer;
}

/* The frame whose first two bytes are waiting, read within `cx->eh_by`. */
static int loft_eh_read_frame_in(loft_cx *cx, int fd, loft_text *out, int from_client) {
    uint8_t hdr[2];
    if (!loft_eh_read_exact(cx, fd, hdr, 2)) return 2;
    uint8_t opcode = hdr[0] & 0x0F;
    int masked = (hdr[1] & 0x80) != 0;
    /* A client's frame is masked or the connection ends (RFC 6455 § 5.1). */
    if (from_client && !masked) return 2;
    uint64_t len = hdr[1] & 0x7F;
    if (len == 126) {
        uint8_t b[2];
        if (!loft_eh_read_exact(cx, fd, b, 2)) return 2;
        len = (uint64_t) b[0] << 8 | b[1];
    } else if (len == 127) {
        uint8_t b[8];
        if (!loft_eh_read_exact(cx, fd, b, 8)) return 2;
        len = 0;
        for (int i = 0; i < 8; i++) len = len << 8 | b[i];
    }
    if (len > 16 * 1024 * 1024) return 2;
    uint8_t mask[4] = { 0, 0, 0, 0 };
    if (masked && !loft_eh_read_exact(cx, fd, mask, 4)) return 2;
    char *payload = (char *) malloc(len ? (size_t) len : 1);
    if (!payload) { fputs("loft: out of memory\n", stderr); abort(); }
    if (len && !loft_eh_read_exact(cx, fd, payload, (size_t) len)) {
        free(payload);
        return 2;
    }
    if (masked)
        for (uint64_t i = 0; i < len; i++) payload[i] ^= (char) mask[i % 4];
    int answer = 0;
    if (opcode == 0x1) {
        loft_push_lossy(cx, out, payload, (size_t) len);
        answer = 1;
    } else if (opcode == 0x8) {
        answer = 2;
    } else if (opcode == 0x9) {
        loft_eh_write_frame(cx, fd, 0xA, payload, (size_t) len, 0);
    }
    free(payload);
    return answer;
}

/* glibc declares SO_REUSEPORT only under `_DEFAULT_SOURCE`, which the unit's ISO-and-POSIX feature
 * macros do not ask for; the kernel's own header defines it per architecture. */
#if defined(__linux__) && !defined(SO_REUSEPORT)
#include <asm/socket.h>
#endif

/* A socket bound on 0.0.0.0:`port` for a hand-over: close-on-exec, SO_REUSEADDR (TCP) and
 * SO_REUSEPORT, so a swap's new build binds while the old one serves.  Windows has no shared
 * port (`platform::bind_tcp_handover` binds plainly there): its listener is exclusive, as the
 * runtime's other listeners are.  -1 on failure. */
static int loft_eh_bind(loft_cx *cx, int64_t port, int type) {
    int fd = loft_sock_open(cx, AF_INET, type, 0);
    if (fd < 0) return -1;
    loft_sock_cloexec(cx, fd);
#if defined(_WIN32)
    if (type == SOCK_STREAM) loft_sock_listener_addr(cx, fd);
#else
    if (type == SOCK_STREAM) loft_sock_flag(cx, fd, SOL_SOCKET, SO_REUSEADDR, 1);
#if defined(SO_REUSEPORT)
    loft_sock_flag(cx, fd, SOL_SOCKET, SO_REUSEPORT, 1);
#endif
#endif
    if (type == SOCK_DGRAM) loft_sock_udp_quiet(cx, fd);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons((uint16_t) port);
    uint64_t bt0 = loft_net_prof_enabled() ? loft_net_prof_mono_us() : 0;
    int bound = type == SOCK_STREAM ? loft_sock_bind_listen(cx, fd, (struct sockaddr *) &a, sizeof a, 128)
                                    : loft_sock_bind(cx, fd, (struct sockaddr *) &a, sizeof a);
    if (loft_net_prof_enabled() && type == SOCK_STREAM) {
        loft_net_prof_record("listener/bind", loft_net_prof_mono_us() - bt0,
                             bound == 0 ? LOFT_NP_OK : LOFT_NP_FAILED, 0, 0);
    }
    if (bound != 0) {
        loft_sock_close(cx, fd);
        return -1;
    }
    loft_sock_blocking(cx, fd, 0);
    return fd;
}

static int loft_eh_same_addr(loft_cx *cx, const struct sockaddr_storage *a, socklen_t al, const struct sockaddr_storage *b,
                             socklen_t bl) {
    return al == bl && memcmp(a, b, al) == 0;
}

/* The first 16 bytes of HMAC-SHA256 (RFC 2104) under `key` over the direction byte `dir` and
 * `body`: the tag of a sealed datagram. */
static void loft_eh_tag(loft_cx *cx, const uint8_t key[LOFT_EH_KEY], uint8_t dir, const uint8_t *body, size_t n,
                        uint8_t out[LOFT_EH_TAG]) {
    uint8_t *m = (uint8_t *) malloc(64 + 1 + n);
    if (!m) { fputs("loft: out of memory\n", stderr); abort(); }
    uint8_t outer[64 + 32], mac[32];
    for (int i = 0; i < 64; i++) {
        uint8_t k = i < LOFT_EH_KEY ? key[i] : 0;
        m[i] = k ^ 0x36;
        outer[i] = k ^ 0x5c;
    }
    m[64] = dir;
    if (n) memcpy(m + 65, body, n);
    loft_sha256(cx, m, 65 + n, outer + 64);
    free(m);
    loft_sha256(cx, outer, sizeof outer, mac);
    memcpy(out, mac, LOFT_EH_TAG);
}

/* A datagram of `kind` carrying `p`, sealed under `key` for direction `dir`, appended to `out`. */
static void loft_eh_seal(loft_cx *cx, const uint8_t key[LOFT_EH_KEY], uint8_t dir, uint8_t kind, uint32_t cid,
                         loft_word seq, const char *p, size_t n, loft_text *out) {
    char head[LOFT_EH_HEAD];
    head[0] = (char) kind;
    for (int i = 0; i < 4; i++) head[1 + i] = (char) (uint8_t) (cid >> (24 - 8 * i));
    for (int i = 0; i < 8; i++) head[5 + i] = (char) (uint8_t) ((uint64_t) seq >> (56 - 8 * i));
    size_t at = out->len;
    loft_push(cx, out, head, sizeof head);
    loft_push(cx, out, p, n);
    uint8_t t[LOFT_EH_TAG];
    loft_eh_tag(cx, key, dir, (const uint8_t *) out->p + at, out->len - at, t);
    loft_push(cx, out, (const char *) t, sizeof t);
}

/* The connection a datagram names, read before its key is known: 0 for a runt. */
static int loft_eh_cid_of(loft_cx *cx, const uint8_t *d, size_t n, uint32_t *cid) {
    if (n < LOFT_EH_SEAL) return 0;
    *cid = (uint32_t) d[1] << 24 | (uint32_t) d[2] << 16 | (uint32_t) d[3] << 8 | (uint32_t) d[4];
    return 1;
}

/* 1 and the kind, seq (in 1..=INT64_MAX) and payload of a datagram whose tag holds under `key` for
 * direction `dir`; 0 for anything else.  The tags compare in constant time. */
static int loft_eh_open(loft_cx *cx, const uint8_t key[LOFT_EH_KEY], uint8_t dir, const uint8_t *d, size_t n,
                        uint8_t *kind, loft_word *seq, const char **body, size_t *bl) {
    if (n < LOFT_EH_SEAL) return 0;
    uint8_t want[LOFT_EH_TAG], diff = 0;
    loft_eh_tag(cx, key, dir, d, n - LOFT_EH_TAG, want);
    for (int i = 0; i < LOFT_EH_TAG; i++) diff |= (uint8_t) (want[i] ^ d[n - LOFT_EH_TAG + i]);
    if (diff) return 0;
    uint64_t q = 0;
    for (int i = 0; i < 8; i++) q = q << 8 | d[5 + i];
    if (q == 0 || q > (uint64_t) INT64_MAX) return 0;
    *kind = d[0];
    *seq = (loft_word) q;
    *body = (const char *) d + LOFT_EH_HEAD;
    *bl = n - LOFT_EH_SEAL;
    return 1;
}

/* Take `seq` once: 2 when it is the newest yet, 1 when it is an older one not seen before
 * (reordered on the way), 0 when it was seen already or is older than the window. */
static int loft_eh_admit(loft_cx *cx, loft_eh_replay *r, loft_word seq) {
    if (seq > r->hi) {
        loft_word shift = seq - r->hi;
        r->seen = shift >= 64 ? 0 : r->seen << shift;
        r->seen |= 1;
        r->hi = seq;
        return 2;
    }
    loft_word back = r->hi - seq;
    if (back >= 64 || (r->seen & ((uint64_t) 1 << back))) return 0;
    r->seen |= (uint64_t) 1 << back;
    return 1;
}

/* The `X-Loft-UDP` value for connection `cid`: `<cid>:<key as 64 lowercase hex digits>`, after
 * drawing the session key from the OS's random source.  0 when it gave none: the connection then
 * gets no UDP path, and everything rides the WebSocket. */
static int loft_eh_offer(loft_cx *cx, size_t cid, uint8_t key[LOFT_EH_KEY], char out[96]) {
    if (!loft_eh_os_random(key, LOFT_EH_KEY)) return 0;
    int n = snprintf(out, 96, "%zu:", cid);
    for (int i = 0; i < LOFT_EH_KEY; i++) n += snprintf(out + n, (size_t) (96 - n), "%02x", key[i]);
    return 1;
}

/* The cid and key an `X-Loft-UDP` value offers: 0 for anything malformed. */
static int loft_eh_parse_offer(loft_cx *cx, const char *v, size_t n, uint32_t *cid, uint8_t key[LOFT_EH_KEY]) {
    const char *colon = (const char *) memchr(v, ':', n);
    if (!colon || colon == v || (size_t) (v + n - colon - 1) != 2 * LOFT_EH_KEY) return 0;
    uint64_t c = 0;
    for (const char *p = v; p < colon; p++) {
        if (*p < '0' || *p > '9' || c > 0xFFFFFFFFull / 10) return 0;
        c = c * 10 + (uint64_t) (*p - '0');
    }
    if (c > 0xFFFFFFFFull) return 0;
    for (int i = 0; i < 2 * LOFT_EH_KEY; i++) {
        char h = colon[1 + i];
        int x = h >= '0' && h <= '9' ? h - '0' : h >= 'a' && h <= 'f' ? h - 'a' + 10 : h >= 'A' && h <= 'F' ? h - 'A' + 10 : -1;
        if (x < 0) return 0;
        if (i % 2 == 0) key[i / 2] = (uint8_t) (x << 4);
        else key[i / 2] |= (uint8_t) x;
    }
    *cid = (uint32_t) c;
    return 1;
}
#endif

/* ── The listener kernel ── */

typedef struct {
    int fd; /* -1: a free slot (cid = index, reused) */
    int keyed;                     /* a UDP session key was offered at the upgrade */
    uint8_t key[LOFT_EH_KEY];      /* that key */
    loft_eh_replay rx;             /* the authenticated seqs taken from this client */
    int bound;
#if defined(LOFT_SOCKETS)
    struct sockaddr_storage addr;
    socklen_t alen;
#endif
    int64_t last_seen, out_seq;
    loft_eh_slots slots;
    char *debug_name;  /* a debug client's registered name */
    int64_t relay_to;  /* the agent a forwarded command's reply goes to; -1 none */
    int foreign_page;  /* the upgrade came from a page of another site */
    int debug_agent;   /* the upgrade named this run's debug token (`@C172`) */
} loft_eh_conn;

LOFT_STATE struct {
    int up, alive, listener, udp, warned_oversize;
    loft_eh_conn *conns;
    size_t nconns;
    loft_eh_queue events;
    loft_eh_event last;
    int64_t sync_cid, sync_seq;
    loft_text sync_payload;
    int64_t start, tick, last_tick;
} loft_ehk;

static int64_t loft_ehk_now(loft_cx *cx) { return loft_now_us(cx) - loft_ehk.start; }

static void loft_eh_conn_reset(loft_cx *cx, loft_eh_conn *c) {
    c->fd = -1;
    c->keyed = 0;
    memset(c->key, 0, sizeof c->key);
    c->rx.hi = 0;
    c->rx.seen = 0;
    c->bound = 0;
#if defined(LOFT_SOCKETS)
    c->alen = 0;
#endif
    c->last_seen = 0;
    c->out_seq = 0;
    loft_eh_slots_free(cx, &c->slots);
    /* A debug client's name and a relay route belong to the slot, not the connection: the
     * Rust kernel's maps keep them across a reconnect. */
}

/* ── The connector (or local) kernel ── */

LOFT_STATE struct {
    int up, alive, conn, udp, udp_bound, ctl;
    int keyed;                     /* the server offered a UDP path: its cid and session key */
    uint32_t cid;
    uint8_t key[LOFT_EH_KEY];
    loft_eh_replay rx;             /* the authenticated seqs taken from the server */
    int64_t last_hello, last_keepalive, out_seq;
    loft_eh_slots slots;
    int64_t sync_seq;
    loft_text sync_payload;
    loft_eh_queue events;
    loft_eh_event last;
    int64_t start, tick, last_tick;
    int *ctl_conns;
    size_t nctl;
} loft_ehc;

static int64_t loft_ehc_now(loft_cx *cx) { return loft_now_us(cx) - loft_ehc.start; }

/* ── The debug control channel: `D!:` frames from a loopback peer, gated on LOFT_DEBUG_CONTROL=1.
 * With no live tier (a compiled C build has none) a flip refuses, a breakpoint is queued and
 * acknowledged, and eval / resume / reload are queued without a reply — what an unbooted live
 * tier answers. ── */

LOFT_STATE int loft_fs_loft_eh_debug_on_seen LOFT_INIT(-1);
static int loft_eh_debug_on(loft_cx *cx) {
    int on;
    LOFT_PUB_GET(loft_fs_loft_eh_debug_on_seen, on);
    if (on < 0) {
        const char *v = getenv("LOFT_DEBUG_CONTROL");
        on = v && strcmp(v, "1") == 0;
        LOFT_PUB_SET(loft_fs_loft_eh_debug_on_seen, on);
    }
    return on;
}

LOFT_STATE int loft_eh_quit LOFT_INIT(0);

/* `{:?}` of a text, as the Rust kernel quotes an unknown command. */
static void loft_eh_debug_quote(loft_cx *cx, loft_text *o, const char *p, size_t n) {
    loft_push(cx, o, "\"", 1);
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char) p[i];
        char esc[16];
        if (c == '"' || c == '\\') { esc[0] = '\\'; esc[1] = (char) c; loft_push(cx, o, esc, 2); }
        else if (c == '\n') loft_push(cx, o, "\\n", 2);
        else if (c == '\r') loft_push(cx, o, "\\r", 2);
        else if (c == '\t') loft_push(cx, o, "\\t", 2);
        else if (c == 0) loft_push(cx, o, "\\0", 2);
        else if (c < 0x20 || c == 0x7F) { snprintf(esc, sizeof esc, "\\u{%x}", c); loft_push_cstr(cx, o, esc); }
        else loft_push(cx, o, (const char *) &p[i], 1);
    }
    loft_push(cx, o, "\"", 1);
}

static uint8_t loft_rebuild_start(loft_cx *cx);
static int64_t loft_rebuild_status(loft_cx *cx);
static loft_text loft_kernel_rebuild_artifact(loft_cx *cx);
static const char *loft_rebuild_failure(loft_cx *cx);
static uint8_t loft_swap_start(loft_cx *cx, loft_str artifact);
static int loft_rb_is_ship(loft_cx *cx);
/* `D!:swap dev` asked for the program interpreted again, not a binary: the swap step spawns the
 * driver with `--interpret`, the libraries and the source (`LOFT_LIVE_*`).  Read and cleared by
 * the swap. */
LOFT_STATE int loft_sw_dev_next LOFT_INIT(0);
/* `D!:swap fast` asked for the shipped binary: the next build rebuilds at that tier too. */
LOFT_STATE int loft_sw_fast_next LOFT_INIT(0);
/* The program here is run by an interpreter built on this runtime, which says so.  Its next self is
 * the program interpreted again, unless `swap fast` asks for the binary: a rebuild keeps the debugger. */
LOFT_STATE int loft_sw_interpreted LOFT_INIT(0);
/* `D!:rebuild fast` asked for the shipped tier (`--ship`), the speed the game ships at; a build
 * swapped in at full speed (`LOFT_LIVE_SHIP=1`) rebuilds at it too. */
LOFT_STATE int loft_rb_ship_next LOFT_INIT(0);

/* `debug_cmd_dispatch`, the command core both roles share: 1 and the immediate reply in `r`, or 0
 * for a command whose answer would come from the pause loop. */
static int loft_eh_debug_dispatch(loft_cx *cx, const char *cmd, size_t n, loft_text *r) {
    const char *sp = (const char *) memchr(cmd, ' ', n);
    size_t vl = sp ? (size_t) (sp - cmd) : n;
    const char *arg = sp ? sp + 1 : cmd + n;
    size_t an = n - (size_t) (arg - cmd);
#define LOFT_VERB(s) (vl == sizeof s - 1 && memcmp(cmd, s, vl) == 0)
    if (LOFT_VERB("bp") && an > 0) {
        loft_push_cstr(cx, r, "D:ok bp ");
        loft_push(cx, r, arg, an);
    } else if (LOFT_VERB("flip")) {
        loft_push_cstr(cx, r, "D:flip false");
    } else if ((LOFT_VERB("eval") && an > 0) || LOFT_VERB("resume") || LOFT_VERB("reload")) {
        return 0;
    } else if (LOFT_VERB("apply")) {
        loft_push_cstr(cx, r, "D:apply queued");
    } else if (LOFT_VERB("rebuild")) {
        loft_rb_ship_next = an == 4 && memcmp(arg, "fast", 4) == 0;
        loft_push_cstr(cx, r, loft_rebuild_start(cx) ? "D:rebuild started" : "D:rebuild refused");
    } else if (LOFT_VERB("rebuild?")) {
        /* A failed build says why, so the editor shows it beside the build it refused. */
        char b[640];
        int64_t st = loft_rebuild_status(cx);
        if (st == 3) snprintf(b, sizeof b, "D:rebuild 3 %s", loft_rebuild_failure(cx));
        else snprintf(b, sizeof b, "D:rebuild %lld", (long long) st);
        loft_push_cstr(cx, r, b);
    } else if (LOFT_VERB("swap")) {
        /* `auto`: the tier this program runs at.  `fast`: the rebuilt binary, which must be the
         * shipped one, for a speed that is measured must be the speed the game has.  `dev`: the
         * program interpreted again, for its debugger — the driver is the target, and the swap
         * step hands it `--interpret`, the libraries and the source. */
        loft_text target = { 0, 0, 0 };
        int dev = an == 3 && memcmp(arg, "dev", 3) == 0, fast = an == 4 && memcmp(arg, "fast", 4) == 0;
        if (fast && !loft_rb_is_ship(cx)) {
            fputs("loft-swap: full speed takes the shipped build \xe2\x80\x94 `rebuild fast` first, then `swap fast`\n", stderr);
        } else if (dev) {
            const char *driver = getenv("LOFT_LIVE_DRIVER"), *src = getenv("LOFT_LIVE_SRC");
            if (driver && *driver && src && *src) loft_push_cstr(cx, &target, driver);
            else fputs("loft-swap: back to the interpreter needs the loft driver that started this build\n", stderr);
        } else if (an == 0 || (an == 4 && (memcmp(arg, "auto", 4) == 0 || memcmp(arg, "fast", 4) == 0))) {
            target = loft_kernel_rebuild_artifact(cx);
        } else {
            loft_push(cx, &target, arg, an);
        }
        uint8_t ok = target.len > 0 && loft_swap_start(cx, loft_view(cx, &target));
        if (ok) loft_sw_dev_next = dev, loft_sw_fast_next = fast;
        loft_text_free(cx, &target);
        loft_push_cstr(cx, r, ok ? "D:swap true" : "D:swap false");
    } else if (LOFT_VERB("quit")) {
        fputs("loft-debug: quit via the control channel\n", stderr);
        loft_eh_quit = 1;
        loft_push_cstr(cx, r, "D:quitting");
    } else {
        loft_push_cstr(cx, r, "D:err unknown command ");
        loft_eh_debug_quote(cx, r, cmd, n);
    }
#undef LOFT_VERB
    return 1;
}

/* The live tier of a program that is interpreted by the loft built on this runtime: the commands only
 * the running interpreter can answer wait here, each as `<cid> <command>` and a line end, until it takes
 * them between two operators.  Armed by the interpreter; nothing else reads it. */
LOFT_STATE int loft_eh_live LOFT_INIT(0);
LOFT_STATE loft_text loft_eh_live_asked LOFT_INIT({ 0, 0, 0 });

/* 1 where the interpreter answers `cmd`, which waits for it then.  An `apply` is answered at once as
 * well: what it brings is told by the program's own output. */
static int loft_eh_live_take(loft_cx *cx, loft_word cid, const char *cmd, size_t n) {
    static const char *const own[] = { "bp", "flip", "eval", "resume", "reload", "apply" };
    if (!loft_eh_live) return 0;
    const char *sp = (const char *) memchr(cmd, ' ', n);
    size_t vl = sp ? (size_t) (sp - cmd) : n;
    for (size_t i = 0; i < sizeof own / sizeof *own; i++) {
        if (strlen(own[i]) != vl || memcmp(cmd, own[i], vl) != 0 || memchr(cmd, '\n', n)) continue;
        char head[32];
        snprintf(head, sizeof head, "%lld ", (long long) cid);
        loft_push_cstr(cx, &loft_eh_live_asked, head);
        loft_push(cx, &loft_eh_live_asked, cmd, n);
        loft_push(cx, &loft_eh_live_asked, "\n", 1);
        return i < 5;
    }
    return 0;
}

static void loft_eh_trim(loft_cx *cx, const char **p, size_t *n) {
    while (*n && isspace((unsigned char) **p)) { (*p)++; (*n)--; }
    while (*n && isspace((unsigned char) (*p)[*n - 1])) (*n)--;
}

#if defined(LOFT_SOCKETS)
static void loft_ehk_disconnect(loft_cx *cx, size_t cid);

/* Every socket either role still holds, closed when the program exits — as the Rust kernel's
 * sockets close when its state drops.  A socket the process leaves open is closed by the OS, and
 * Windows closes it with a reset, which discards whatever the peer had not read yet: a seat's
 * last message before `client_stop` never reached its listener.  A plain close sends it, then
 * the FIN. */
static void loft_eh_close_fd(loft_cx *cx, int *fd) {
    if (*fd >= 0) loft_sock_close(cx, *fd);
    *fd = -1;
}

/* Only a role that is up: the other's descriptors are still the static's zeros, and 0 is stdin. */
static void loft_eh_close_all(void) {
    /* An `atexit` handler: called on the main thread as the process ends. */
    loft_cx *cx = &loft_main_cx;
    if (loft_ehk.up) {
        loft_eh_close_fd(cx, &loft_ehk.listener);
        loft_eh_close_fd(cx, &loft_ehk.udp);
        for (size_t i = 0; i < loft_ehk.nconns; i++) loft_eh_close_fd(cx, &loft_ehk.conns[i].fd);
    }
    if (loft_ehc.up) {
        loft_eh_close_fd(cx, &loft_ehc.conn);
        loft_eh_close_fd(cx, &loft_ehc.udp);
        loft_eh_close_fd(cx, &loft_ehc.ctl);
        for (size_t i = 0; i < loft_ehc.nctl; i++) loft_eh_close_fd(cx, &loft_ehc.ctl_conns[i]);
    }
}

LOFT_STATE int loft_fs_loft_eh_close_at_exit_armed LOFT_INIT(0);
static void loft_eh_close_at_exit(loft_cx *cx) {
    int was;
    LOFT_PUB_SWAP(loft_fs_loft_eh_close_at_exit_armed, 1, was);
    if (was) return;
    atexit(loft_eh_close_all);
}

/* `deliver`: a sync-class message rides a seq-stamped datagram when the client's UDP path is
 * bound; everything else, and every client without one, gets a WS frame.  A failed WS write
 * disconnects the client. */
static int loft_ehk_deliver(loft_cx *cx, size_t cid, const char *msg, size_t n, int sync) {
    if (cid >= loft_ehk.nconns) return 0;
    loft_eh_conn *c = &loft_ehk.conns[cid];
    if (sync && c->bound && c->keyed && loft_ehk.udp >= 0) {
        c->out_seq += 1;
        loft_text d = { 0, 0, 0 };
        loft_eh_seal(cx, c->key, LOFT_EH_TO_CLIENT, 'S', (uint32_t) cid, c->out_seq, msg, n, &d);
        int ok = 0;
        if (d.len > LOFT_EH_UDP_MAX) {
            if (!loft_ehk.warned_oversize) {
                loft_ehk.warned_oversize = 1;
                fprintf(stderr,
                        "engine_host: dropped a %zu B sync datagram (cap %d B; state frames must stay small — bulk "
                        "belongs on the WS channel)\n",
                        d.len, LOFT_EH_UDP_MAX);
            }
        } else {
            ok = loft_sock_sendto(cx, loft_ehk.udp, d.p, d.len, (struct sockaddr *) &c->addr, c->alen) >= 0;
        }
        free(d.p);
        return ok;
    }
    if (c->fd < 0) return 0;
    if (!loft_eh_write_frame(cx, c->fd, 0x1, msg, n, 0)) {
        loft_ehk_disconnect(cx, cid);
        return 0;
    }
    return 1;
}

static void loft_ehk_disconnect(loft_cx *cx, size_t cid) {
    loft_sock_close(cx, loft_ehk.conns[cid].fd);
    loft_eh_conn_reset(cx, &loft_ehk.conns[cid]);
    loft_eh_push(cx, &loft_ehk.events, (int64_t) cid, 2, 0, "", 0);
}

static int loft_eh_loopback(loft_cx *cx, int fd) {
    struct sockaddr_storage a;
    socklen_t al = sizeof a;
    if (loft_sock_name(cx, fd, 1, (struct sockaddr *) &a, &al) != 0) return 0;
    if (a.ss_family == AF_INET) return (ntohl(((struct sockaddr_in *) &a)->sin_addr.s_addr) >> 24) == 127;
    if (a.ss_family == AF_INET6) {
        const struct in6_addr *x = &((struct sockaddr_in6 *) &a)->sin6_addr;
        return IN6_IS_ADDR_LOOPBACK(x) || (IN6_IS_ADDR_V4MAPPED(x) && x->s6_addr[12] == 127);
    }
    return 0;
}

/* `handle_debug_control`: a debug client registering its name (`iam`), relaying a reply
 * (`reply`), an agent forwarding to a named client (`@name:cmd`), or a command for this
 * process. */
static void loft_ehk_debug(loft_cx *cx, size_t cid, const char *cmd, size_t n) {
    if (!loft_eh_debug_on(cx)) return;
    loft_eh_trim(cx, &cmd, &n);
    loft_eh_conn *c = &loft_ehk.conns[cid];
    loft_text r = { 0, 0, 0 };
    if (n >= 4 && memcmp(cmd, "iam ", 4) == 0) {
        const char *name = cmd + 4;
        size_t nn = n - 4;
        loft_eh_trim(cx, &name, &nn);
        free(c->debug_name);
        c->debug_name = (char *) malloc(nn + 1);
        if (!c->debug_name) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(c->debug_name, name, nn);
        c->debug_name[nn] = 0;
        loft_push_cstr(cx, &r, "D:registered ");
        loft_push(cx, &r, name, nn);
        loft_ehk_deliver(cx, cid, r.p, r.len, 0);
        free(r.p);
        return;
    }
    if (n >= 6 && memcmp(cmd, "reply ", 6) == 0) {
        const char *msg = cmd + 6;
        size_t mn = n - 6;
        loft_eh_trim(cx, &msg, &mn);
        if (c->relay_to >= 0) loft_ehk_deliver(cx, (size_t) c->relay_to, msg, mn, 0);
        return;
    }
    /* `@C172` — and one whose opening request named this run's token: another account on this
     * machine connects from loopback too. */
    if (c->fd < 0 || !loft_eh_loopback(cx, c->fd) || c->foreign_page || !c->debug_agent) return;
    if (n > 1 && cmd[0] == '@' && memchr(cmd, ':', n)) {
        const char *colon = (const char *) memchr(cmd, ':', n);
        const char *name = cmd + 1;
        size_t nn = (size_t) (colon - name);
        const char *inner = colon + 1;
        size_t in = n - (size_t) (inner - cmd);
        loft_eh_trim(cx, &inner, &in);
        size_t target = loft_ehk.nconns;
        for (size_t i = 0; i < loft_ehk.nconns; i++)
            if (loft_ehk.conns[i].debug_name && strlen(loft_ehk.conns[i].debug_name) == nn &&
                memcmp(loft_ehk.conns[i].debug_name, name, nn) == 0)
                target = i;
        if (target < loft_ehk.nconns) {
            loft_ehk.conns[target].relay_to = (int64_t) cid;
            loft_text framed = { 0, 0, 0 };
            loft_push_cstr(cx, &framed, "D!:");
            loft_push(cx, &framed, inner, in);
            int sent = loft_ehk.conns[target].fd >= 0 &&
                       loft_eh_write_frame(cx, loft_ehk.conns[target].fd, 1, framed.p, framed.len, 0);
            free(framed.p);
            loft_push_cstr(cx, &r, sent ? "D:relayed " : "D:unreachable ");
        } else {
            loft_push_cstr(cx, &r, "D:err no debug client ");
        }
        loft_push(cx, &r, name, nn);
        loft_ehk_deliver(cx, cid, r.p, r.len, 0);
        free(r.p);
        return;
    }
    if (loft_eh_live_take(cx, (loft_word) cid, cmd, n)) return;
    if (loft_eh_debug_dispatch(cx, cmd, n, &r)) loft_ehk_deliver(cx, cid, r.p, r.len, 0);
    free(r.p);
    if (loft_eh_quit) {
        if (cid < loft_ehk.nconns) loft_eh_read_before_the_end(cx, loft_ehk.conns[cid].fd);
        fflush(0);
        LOFT_EXIT(0);
    }
}

/* Every pending datagram into the conflation slots; bind and refresh UDP paths; expire silent
 * ones.  Datagram arrivals are not loop work: they conflate, and the tick reads the newest. */
static void loft_ehk_pump_udp(loft_cx *cx) {
    if (loft_ehk.udp < 0) return;
    int64_t now = loft_ehk_now(cx);
    char buf[2048];
    for (;;) {
        struct sockaddr_storage from;
        socklen_t fl = sizeof from;
        long len = loft_sock_recvfrom(cx, loft_ehk.udp, buf, sizeof buf, (struct sockaddr *) &from, &fl);
        if (len < 0) break;
        /* The tag is checked before anything else: a datagram that does not open under its
         * connection's key changes no path, keepalive or slot. */
        const uint8_t *d = (const uint8_t *) buf;
        uint32_t cid;
        if (!loft_eh_cid_of(cx, d, (size_t) len, &cid) || cid >= loft_ehk.nconns) continue;
        loft_eh_conn *c = &loft_ehk.conns[cid];
        if (c->fd < 0 || !c->keyed) continue;
        uint8_t kind;
        int64_t seq;
        const char *body;
        size_t bl;
        if (!loft_eh_open(cx, c->key, LOFT_EH_TO_LISTENER, d, (size_t) len, &kind, &seq, &body, &bl)) continue;
        if (kind != 'H' && kind != 'K' && kind != 'S') continue;
        /* A seq taken once is never taken again: a replay changes nothing either. */
        int fresh = loft_eh_admit(cx, &c->rx, seq);
        if (!fresh) continue;
        /* The source address is where to send, not who is speaking: the newest datagram moves
         * the path (NAT rebinding), any authenticated one keeps it alive. */
        if (fresh == 2) {
            c->bound = 1;
            c->addr = from;
            c->alen = fl;
        }
        if (c->bound) c->last_seen = now;
        if (kind == 'H' && c->bound) {
            c->out_seq += 1;
            loft_text ack = { 0, 0, 0 };
            loft_eh_seal(cx, c->key, LOFT_EH_TO_CLIENT, 'A', cid, c->out_seq, "", 0, &ack);
            loft_sock_sendto(cx, loft_ehk.udp, ack.p, ack.len, (struct sockaddr *) &c->addr, c->alen);
            free(ack.p);
        } else if (kind == 'S' && loft_utf8_valid(cx, (const unsigned char *) body, bl)) {
            loft_eh_conflate(cx, &c->slots, seq, body, bl);
        }
    }
    for (size_t i = 0; i < loft_ehk.nconns; i++)
        if (loft_ehk.conns[i].bound && now - loft_ehk.conns[i].last_seen > LOFT_EH_UDP_TIMEOUT_US) loft_ehk.conns[i].bound = 0;
}
#endif

/* ── The listener natives ── */

static uint8_t loft_kernel_listen(loft_cx *cx, int64_t port, int64_t tick_us) {
#if defined(LOFT_SOCKETS)
    int fd = loft_eh_bind(cx, port, SOCK_STREAM);
    if (fd < 0) return 0;
    int udp = loft_eh_bind(cx, port, SOCK_DGRAM);
    if (udp < 0) {
        int why = loft_sock_error(cx);
        fprintf(stderr, "engine_host: UDP bind on %lld failed (%s (os error %d)); state-sync rides WS\n", (long long) port,
                strerror(why), why);
    }
    if (loft_ehk.up) {
        if (loft_ehk.listener >= 0) loft_sock_close(cx, loft_ehk.listener);
        if (loft_ehk.udp >= 0) loft_sock_close(cx, loft_ehk.udp);
        for (size_t i = 0; i < loft_ehk.nconns; i++) {
            if (loft_ehk.conns[i].fd >= 0) loft_sock_close(cx, loft_ehk.conns[i].fd);
            loft_eh_conn_reset(cx, &loft_ehk.conns[i]);
            free(loft_ehk.conns[i].debug_name);
        }
        loft_eh_queue_free(cx, &loft_ehk.events);
    }
    free(loft_ehk.conns);
    loft_ehk.conns = 0;
    loft_ehk.nconns = 0;
    loft_eh_close_at_exit(cx);
    loft_ehk.up = 1;
    loft_ehk.alive = 1;
    loft_ehk.listener = fd;
    loft_ehk.udp = udp;
    loft_ehk.warned_oversize = 0;
    free(loft_ehk.last.payload.p);
    loft_ehk.last.payload.p = 0;
    loft_ehk.last.payload.len = loft_ehk.last.payload.cap = 0;
    loft_ehk.last.cid = loft_ehk.last.kind = -1;
    loft_ehk.last.status = 0;
    loft_ehk.sync_cid = loft_ehk.sync_seq = -1;
    loft_ehk.sync_payload.len = 0;
    loft_ehk.start = loft_now_us(cx);
    loft_ehk.tick = tick_us > 1 ? tick_us : 1;
    loft_ehk.last_tick = 0;
    /* `@C172` — an agent names this token when it opens its socket on the game port. */
    if (loft_eh_debug_on(cx)) {
        const char *t = loft_eh_debug_token(cx);
        if (t) printf("engine_host: debug token %s\n", t);
        else fputs("engine_host: no debug control: no random source for its token\n", stderr);
        fflush(stdout);
    }
    const char *ready = getenv("LOFT_SWAP_READY");
    if (ready) {
        FILE *f = fopen(ready, "wb");
        if (f) { fputs("serving", f); fclose(f); }
        fprintf(stderr, "loft-swap: new build serving on port %lld (ready file touched)\n", (long long) port);
    }
    return 1;
#else
#if defined(LOFT_BROWSER)
    fputs("engine_host: a page cannot be connected to: `run_client` and `run_local` run in one\n", stderr);
#endif
    (void) port;
    (void) tick_us;
    return 0;
#endif
}

static int64_t loft_kernel_pump(loft_cx *cx) {
    if (!loft_ehk.up) return 0;
    loft_eh_drain_http(cx, &loft_ehk.events);
    int64_t added = 0;
#if defined(LOFT_SOCKETS)
    for (;;) {
        uint64_t at0 = loft_net_prof_enabled() ? loft_net_prof_mono_us() : 0;
        int fd = loft_sock_accept(cx, loft_ehk.listener);
        if (fd < 0) {
            if (loft_net_prof_enabled() && !loft_sock_would_block(cx) && !loft_sock_interrupted(cx))
                loft_net_prof_record("engine_host/accept", loft_net_prof_mono_us() - at0, LOFT_NP_FAILED, 0, 0);
            break;
        }
        if (loft_net_prof_enabled())
            loft_net_prof_record("engine_host/accept", loft_net_prof_mono_us() - at0, LOFT_NP_OK, 0, 0);
        loft_sock_cloexec(cx, fd);
        size_t cid = 0;
        while (cid < loft_ehk.nconns && loft_ehk.conns[cid].fd >= 0) cid++;
        /* The session key is drawn BEFORE the upgrade, so the 101 carries the key the slot keeps. */
        char offer[96] = { 0 };
        uint8_t key[LOFT_EH_KEY];
        int keyed = loft_ehk.udp >= 0 && loft_eh_offer(cx, cid, key, offer);
        int foreign_page = 0, agent = 0;
        if (!loft_eh_ws_upgrade(cx, fd, offer, 0, &foreign_page, &agent)) {
            loft_sock_close(cx, fd);
            continue;
        }
        if (cid == loft_ehk.nconns) {
            loft_ehk.conns = (loft_eh_conn *) realloc(loft_ehk.conns, (loft_ehk.nconns + 1) * sizeof *loft_ehk.conns);
            if (!loft_ehk.conns) { fputs("loft: out of memory\n", stderr); abort(); }
            memset(&loft_ehk.conns[cid], 0, sizeof *loft_ehk.conns);
            loft_ehk.conns[cid].relay_to = -1;
            loft_ehk.nconns++;
        }
        loft_eh_conn_reset(cx, &loft_ehk.conns[cid]);
        loft_ehk.conns[cid].fd = fd;
        loft_ehk.conns[cid].foreign_page = foreign_page;
        loft_ehk.conns[cid].debug_agent = agent;
        loft_ehk.conns[cid].keyed = keyed;
        if (keyed) memcpy(loft_ehk.conns[cid].key, key, sizeof key);
        loft_eh_push(cx, &loft_ehk.events, (int64_t) cid, 0, 0, "", 0);
        added++;
    }
    size_t queued = loft_eh_queued(cx, &loft_ehk.events);
    for (size_t cid = 0; cid < loft_ehk.nconns; cid++) {
        size_t frames = 0, bytes = 0;
        while (loft_ehk.conns[cid].fd >= 0 && loft_eh_room(cx, &loft_ehk.events, queued, frames, bytes)) {
            loft_text msg = { 0, 0, 0 };
            int got = loft_eh_read_frame(cx, loft_ehk.conns[cid].fd, &msg, 1);
            if (got == 0) {
                free(msg.p);
                break;
            }
            if (got == 2) {
                free(msg.p);
                loft_ehk_disconnect(cx, cid);
                added++;
                break;
            }
            frames++;
            bytes += msg.len;
            if (msg.len >= 3 && memcmp(msg.p, "D!:", 3) == 0) {
                loft_ehk_debug(cx, cid, msg.p + 3, msg.len - 3);
            } else if (loft_eh_is_sync(cx, msg.p, msg.len)) {
                loft_eh_conflate_ws(cx, &loft_ehk.conns[cid].slots, msg.p, msg.len);
            } else {
                queued += msg.len;
                loft_eh_push(cx, &loft_ehk.events, (int64_t) cid, 1, 0, msg.p, msg.len);
                added++;
            }
            free(msg.p);
        }
    }
    loft_ehk_pump_udp(cx);
#endif
    return added;
}

static uint8_t loft_kernel_next_event(loft_cx *cx) {
    return loft_ehk.up && loft_eh_pop(cx, &loft_ehk.events, &loft_ehk.last);
}
static int64_t loft_kernel_event_cid(loft_cx *cx) { return loft_ehk.up ? loft_ehk.last.cid : -1; }
static int64_t loft_kernel_event_kind(loft_cx *cx) { return loft_ehk.up ? loft_ehk.last.kind : -1; }
static int64_t loft_kernel_event_status(loft_cx *cx) { return loft_ehk.up ? loft_ehk.last.status : 0; }
static loft_text loft_kernel_event_payload(loft_cx *cx) {
    loft_text t = { 0, 0, 0 };
    if (loft_ehk.up) t = loft_eh_copy(cx, &loft_ehk.last.payload);
    return t;
}

/* Drift-free: a due tick advances the grid by one interval (never to `now`), so missed time is
 * caught up tick by tick; the first tick anchors the grid. */
static uint8_t loft_eh_tick_due(loft_cx *cx, int64_t now, int64_t tick, int64_t *last) {
    if (now - *last < tick) return 0;
    *last = *last == 0 ? now : *last + tick;
    return 1;
}

static uint8_t loft_kernel_tick_due(loft_cx *cx) {
    return loft_ehk.up && loft_eh_tick_due(cx, loft_ehk_now(cx), loft_ehk.tick, &loft_ehk.last_tick);
}

static uint8_t loft_kernel_send(loft_cx *cx, int64_t cid, loft_str msg) {
#if defined(LOFT_SOCKETS)
    if (!loft_ehk.up || cid < 0) return 0;
    return (uint8_t) loft_ehk_deliver(cx, (size_t) cid, msg.p, msg.len, loft_eh_is_sync(cx, msg.p, msg.len));
#else
    (void) cid;
    (void) msg;
    return 0;
#endif
}

static int64_t loft_kernel_broadcast(loft_cx *cx, loft_str msg) {
    int64_t sent = 0;
#if defined(LOFT_SOCKETS)
    if (!loft_ehk.up) return 0;
    int sync = loft_eh_is_sync(cx, msg.p, msg.len);
    for (size_t cid = 0; cid < loft_ehk.nconns; cid++)
        if (loft_ehk.conns[cid].fd >= 0 && loft_ehk_deliver(cx, cid, msg.p, msg.len, sync)) sent++;
#else
    (void) msg;
#endif
    return sent;
}

/* Sleep `us`.  Windows' `Sleep` counts whole milliseconds on a ~15.6 ms clock, which would round
 * a tick's sub-frame wait to a frame or to a spin; a high-resolution waitable timer (Windows 10
 * 1803+, what `std::thread::sleep` uses) keeps it, and `Sleep` rounded UP is the fallback. */
static void loft_eh_sleep_us(loft_cx *cx, int64_t us) {
    if (us <= 0) return;
#if defined(LOFT_BROWSER)
    /* The wait of a page is the frame its turn ends in. */
#elif defined(_WIN32)
#ifndef CREATE_WAITABLE_TIMER_HIGH_RESOLUTION
#define CREATE_WAITABLE_TIMER_HIGH_RESOLUTION 0x00000002
#endif
    /* The thread's own timer (`@FR-C-Own`): one timer two threads waited on would wake one. */
    if (!cx->eh_sleep_tried) {
        cx->eh_sleep_tried = 1;
        cx->eh_sleep_timer = CreateWaitableTimerExW(0, 0, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
    }
    HANDLE timer = (HANDLE) cx->eh_sleep_timer;
    LARGE_INTEGER due;
    due.QuadPart = -(LONGLONG) us * 10;
    if (timer && SetWaitableTimer(timer, &due, 0, 0, 0, FALSE)) {
        WaitForSingleObject(timer, INFINITE);
    } else {
        Sleep((DWORD) ((us + 999) / 1000));
    }
#else
    struct timespec ts = { (time_t) (us / 1000000), (long) (us % 1000000) * 1000 };
    while (nanosleep(&ts, &ts) != 0 && errno == EINTR) {}
#endif
}

/* Sleep up to `max_us`, never past the next tick boundary. */
static int64_t loft_eh_idle_for(loft_cx *cx, int64_t max_us, int64_t now, int64_t tick, int64_t last) {
    int64_t until = last == 0 ? tick : (last + tick - now > 0 ? last + tick - now : 0);
    if (until < 1) until = 1;
    return max_us < 0 ? 0 : max_us > until ? until : max_us;
}

static void loft_kernel_idle(loft_cx *cx, int64_t max_us) {
    loft_eh_sleep_us(cx, loft_ehk.up ? loft_eh_idle_for(cx, max_us, loft_ehk_now(cx), loft_ehk.tick, loft_ehk.last_tick)
                                 : (max_us > 0 ? max_us : 0));
}

static int64_t loft_kernel_clients(loft_cx *cx) {
    int64_t n = 0;
    for (size_t i = 0; i < loft_ehk.nconns; i++) n += loft_ehk.conns[i].fd >= 0;
    return n;
}
static uint8_t loft_kernel_alive(loft_cx *cx) { return loft_ehk.up && loft_ehk.alive; }
static void loft_kernel_stop(loft_cx *cx) {
    if (loft_ehk.up) loft_ehk.alive = 0;
}
static void loft_kernel_frame(loft_cx *cx) {
#if defined(LOFT_BROWSER)
    loft_wbi_ws_yield();
#endif
}

/* `post`: a local event (`cid -1`) on the active role's queue, the connector's first. */
static uint8_t loft_kernel_post(loft_cx *cx, loft_str msg) {
    if (loft_ehc.up) {
        loft_eh_push(cx, &loft_ehc.events, -1, 1, 0, msg.p, msg.len);
        return 1;
    }
    if (loft_ehk.up) {
        loft_eh_push(cx, &loft_ehk.events, -1, 1, 0, msg.p, msg.len);
        return 1;
    }
    return 0;
}

static uint8_t loft_kernel_udp_bound(loft_cx *cx, int64_t cid) {
    return loft_ehk.up && cid >= 0 && (size_t) cid < loft_ehk.nconns && loft_ehk.conns[cid].bound;
}
static void loft_kernel_sync_class(loft_cx *cx, int64_t id) { loft_eh_sync_declare(cx, id, 0); }
static void loft_kernel_sync_class_keyed(loft_cx *cx, int64_t id) { loft_eh_sync_declare(cx, id, 1); }

/* `deliver_keyframe`: a sync sample promoted to must-deliver rides the reliable channel, stamped
 * in the datagram seq space for a bound peer (`S:<seq>:` — it conflates there), plain for one
 * that is not. */
static uint8_t loft_kernel_keyframe(loft_cx *cx, int64_t cid, loft_str msg) {
#if defined(LOFT_SOCKETS)
    if (!loft_ehk.up || cid < 0 || (size_t) cid >= loft_ehk.nconns) return 0;
    loft_eh_conn *c = &loft_ehk.conns[cid];
    loft_text wire = { 0, 0, 0 };
    if (c->bound) {
        c->out_seq += 1;
        char seq[32];
        snprintf(seq, sizeof seq, "S:%lld:", (long long) c->out_seq);
        loft_push_cstr(cx, &wire, seq);
    }
    loft_push(cx, &wire, msg.p, msg.len);
    uint8_t ok = 0;
    if (c->fd >= 0) {
        ok = (uint8_t) loft_eh_write_frame(cx, c->fd, 0x1, wire.p, wire.len, 0);
        if (!ok) loft_ehk_disconnect(cx, (size_t) cid);
    }
    free(wire.p);
    return ok;
#else
    (void) cid;
    (void) msg;
    return 0;
#endif
}

/* The next dirty slot, newest state from one client, into the sync getters. */
static uint8_t loft_kernel_sync_next(loft_cx *cx) {
    if (!loft_ehk.up) return 0;
    for (size_t cid = 0; cid < loft_ehk.nconns; cid++) {
        loft_eh_slots *s = &loft_ehk.conns[cid].slots;
        for (size_t i = 0; i < s->n; i++) {
            if (!s->v[i].dirty) continue;
            s->v[i].dirty = 0;
            loft_ehk.sync_cid = (int64_t) cid;
            loft_ehk.sync_seq = s->v[i].seq;
            loft_ehk.sync_payload.len = 0;
            loft_push(cx, &loft_ehk.sync_payload, s->v[i].payload.p, s->v[i].payload.len);
            return 1;
        }
    }
    return 0;
}
static int64_t loft_kernel_sync_cid(loft_cx *cx) { return loft_ehk.up ? loft_ehk.sync_cid : -1; }
static int64_t loft_kernel_sync_seq(loft_cx *cx) { return loft_ehk.up ? loft_ehk.sync_seq : -1; }
static loft_text loft_kernel_sync_payload(loft_cx *cx) {
    loft_text t = { 0, 0, 0 };
    if (loft_ehk.up) t = loft_eh_copy(cx, &loft_ehk.sync_payload);
    return t;
}

/* ── The connector natives ── */

#if defined(LOFT_SOCKETS)
/* The client's loopback debug-control listener, announced on stdout; -1 unless
 * LOFT_DEBUG_CONTROL=1. */
static int loft_ehc_ctl_listener(loft_cx *cx) {
    if (!loft_eh_debug_on(cx)) return -1;
    /* `@C172` — no token, no channel: a host whose random source fails opens none. */
    if (!loft_eh_debug_token(cx)) {
        fputs("engine_host: no debug control: no random source for its token\n", stderr);
        return -1;
    }
    int fd = loft_sock_open(cx, AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    loft_sock_cloexec(cx, fd);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    socklen_t al = sizeof a;
    if (loft_sock_bind_listen(cx, fd, (struct sockaddr *) &a, sizeof a, 128) != 0 ||
        loft_sock_name(cx, fd, 0, (struct sockaddr *) &a, &al) != 0) {
        loft_sock_close(cx, fd);
        return -1;
    }
    loft_sock_blocking(cx, fd, 0);
    printf("engine_host: debug control on 127.0.0.1:%u token %s\n", (unsigned) ntohs(a.sin_port), loft_eh_debug_token(cx));
    fflush(stdout);
    return fd;
}

/* Accept and serve the client's control connections through the shared command core. */
static void loft_ehc_pump_ctl(loft_cx *cx) {
    if (loft_ehc.ctl < 0) return;
    for (;;) {
        uint64_t at0 = loft_net_prof_enabled() ? loft_net_prof_mono_us() : 0;
        int fd = loft_sock_accept(cx, loft_ehc.ctl);
        if (fd < 0) {
            if (loft_net_prof_enabled() && !loft_sock_would_block(cx) && !loft_sock_interrupted(cx))
                loft_net_prof_record("engine_host/accept", loft_net_prof_mono_us() - at0, LOFT_NP_FAILED, 0, 0);
            break;
        }
        if (loft_net_prof_enabled())
            loft_net_prof_record("engine_host/accept", loft_net_prof_mono_us() - at0, LOFT_NP_OK, 0, 0);
        loft_sock_cloexec(cx, fd);
        /* This endpoint is the control channel alone: another site's page is not served. */
        int foreign_page = 0, agent = 0;
        if (!loft_eh_ws_upgrade(cx, fd, "", 1, &foreign_page, &agent)) {
            loft_sock_close(cx, fd);
            continue;
        }
        size_t i = 0;
        while (i < loft_ehc.nctl && loft_ehc.ctl_conns[i] >= 0) i++;
        if (i == loft_ehc.nctl) {
            loft_ehc.ctl_conns = (int *) realloc(loft_ehc.ctl_conns, (loft_ehc.nctl + 1) * sizeof *loft_ehc.ctl_conns);
            if (!loft_ehc.ctl_conns) { fputs("loft: out of memory\n", stderr); abort(); }
            loft_ehc.nctl++;
        }
        loft_ehc.ctl_conns[i] = fd;
    }
    for (size_t i = 0; i < loft_ehc.nctl; i++) {
        while (loft_ehc.ctl_conns[i] >= 0) {
            loft_text msg = { 0, 0, 0 };
            int got = loft_eh_read_frame(cx, loft_ehc.ctl_conns[i], &msg, 1);
            if (got == 0) {
                free(msg.p);
                break;
            }
            if (got == 2) {
                free(msg.p);
                loft_sock_close(cx, loft_ehc.ctl_conns[i]);
                loft_ehc.ctl_conns[i] = -1;
                break;
            }
            if (msg.len >= 3 && memcmp(msg.p, "D!:", 3) == 0) {
                const char *cmd = msg.p + 3;
                size_t n = msg.len - 3;
                loft_eh_trim(cx, &cmd, &n);
                loft_text r = { 0, 0, 0 };
                if (!loft_eh_live_take(cx, (loft_word) i, cmd, n) && loft_eh_debug_dispatch(cx, cmd, n, &r)) loft_eh_write_frame(cx, loft_ehc.ctl_conns[i], 1, r.p, r.len, 0);
                free(r.p);
                if (loft_eh_quit) {
                    loft_eh_read_before_the_end(cx, loft_ehc.ctl_conns[i]);
                    fflush(0);
                    LOFT_EXIT(0);
                }
            }
            free(msg.p);
        }
    }
}
#endif

static void loft_ehc_reset(loft_cx *cx, int64_t tick_us) {
#if defined(LOFT_SOCKETS)
    if (loft_ehc.up) {
        if (loft_ehc.conn >= 0) loft_sock_close(cx, loft_ehc.conn);
        if (loft_ehc.udp >= 0) loft_sock_close(cx, loft_ehc.udp);
        if (loft_ehc.ctl >= 0) loft_sock_close(cx, loft_ehc.ctl);
        for (size_t i = 0; i < loft_ehc.nctl; i++)
            if (loft_ehc.ctl_conns[i] >= 0) loft_sock_close(cx, loft_ehc.ctl_conns[i]);
    }
#elif defined(LOFT_BROWSER)
    if (loft_ehc.up && loft_ehc.conn >= 0) loft_wbi_ws_close(loft_ehc.conn);
#endif
    free(loft_ehc.ctl_conns);
    loft_ehc.ctl_conns = 0;
    loft_ehc.nctl = 0;
    loft_eh_queue_free(cx, &loft_ehc.events);
    loft_eh_slots_free(cx, &loft_ehc.slots);
#if defined(LOFT_SOCKETS)
    loft_eh_close_at_exit(cx);
#endif
    loft_ehc.up = 1;
    loft_ehc.alive = 1;
    loft_ehc.conn = loft_ehc.udp = loft_ehc.ctl = -1;
    loft_ehc.udp_bound = 0;
    loft_ehc.keyed = 0;
    loft_ehc.cid = 0;
    memset(loft_ehc.key, 0, sizeof loft_ehc.key);
    loft_ehc.rx.hi = 0;
    loft_ehc.rx.seen = 0;
    loft_ehc.last_hello = INT64_MIN / 2;
    loft_ehc.last_keepalive = 0;
    loft_ehc.out_seq = 0;
    loft_ehc.sync_seq = -1;
    loft_ehc.sync_payload.len = 0;
    free(loft_ehc.last.payload.p);
    loft_ehc.last.payload.p = 0;
    loft_ehc.last.payload.len = loft_ehc.last.payload.cap = 0;
    loft_ehc.last.cid = loft_ehc.last.kind = -1;
    loft_ehc.last.status = 0;
    loft_ehc.start = loft_now_us(cx);
    loft_ehc.tick = tick_us > 1 ? tick_us : 1;
    loft_ehc.last_tick = 0;
}

static void loft_eh_touch_ready(loft_cx *cx, const char *what, int say) {
    const char *ready = getenv("LOFT_SWAP_READY");
    if (!ready) return;
    FILE *f = fopen(ready, "wb");
    if (f) { fputs(what, f); fclose(f); }
    if (say) fputs("loft-swap: new build connected (ready file touched)\n", stderr);
}

/* `kernel_local`: the client kernel with no transport — ticks, the swap step and the debug
 * endpoint without a server. */
static uint8_t loft_kernel_local(loft_cx *cx, int64_t tick_us) {
    loft_ehc_reset(cx, tick_us);
#if defined(LOFT_SOCKETS)
    loft_ehc.ctl = loft_ehc_ctl_listener(cx);
#endif
    loft_eh_touch_ready(cx, "connected", 0);
    return 1;
}

/* `kernel_connect`: dial (retried across a swap's gap, five seconds), upgrade with the RFC's
 * sample key (anti-cache, not auth), take the `X-Loft-UDP` cid and session key, prepare the UDP
 * socket.  A
 * kind-0 event marks the connect, as the listener's does. */
static uint8_t loft_kernel_connect(loft_cx *cx, loft_str host, int64_t port, int64_t tick_us) {
#if defined(LOFT_SOCKETS)
    char *h = loft_cstr_own(cx, host), ps[16];
    snprintf(ps, sizeof ps, "%u", (unsigned) (uint16_t) port);
    struct addrinfo hints, *res = 0;
    loft_sock_ready(cx);
    memset(&hints, 0, sizeof hints);
    hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(h, ps, &hints, &res) != 0 || !res) {
        free(h);
        return 0;
    }
    struct sockaddr_storage addr;
    socklen_t al = (socklen_t) res->ai_addrlen;
    memcpy(&addr, res->ai_addr, res->ai_addrlen);
    int family = res->ai_family;
    freeaddrinfo(res);
    int64_t deadline = loft_now_us(cx) + 5000000;
    int fd = -1;
    for (;;) {
        fd = loft_sock_open(cx, family, SOCK_STREAM, 0);
        if (fd >= 0) {
            loft_sock_cloexec(cx, fd);
            uint64_t ct0 = loft_net_prof_enabled() ? loft_net_prof_mono_us() : 0;
            int cok = loft_sock_connect_within(cx, fd, (struct sockaddr *) &addr, al, 3000);
            if (loft_net_prof_enabled())
                loft_net_prof_record("engine_host/connect", loft_net_prof_mono_us() - ct0,
                                     cok ? LOFT_NP_OK : LOFT_NP_FAILED, 3000000, 0);
            if (cok) break;
            loft_sock_close(cx, fd);
            fd = -1;
        }
        if (loft_now_us(cx) >= deadline) {
            free(h);
            return 0;
        }
        loft_eh_sleep_us(cx, 100000);
    }
    loft_sock_timeout(cx, fd, 5000);
    char req[1024];
    int n = snprintf(req, sizeof req,
                     "GET /ws HTTP/1.1\r\nHost: %s:%u\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                     "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
                     h, (unsigned) (uint16_t) port);
    free(h);
    loft_text head = { 0, 0, 0 };
    if (n <= 0 || (size_t) n >= sizeof req || !loft_eh_write_all(cx, fd, req, (size_t) n) || !loft_eh_read_head(cx, fd, &head)) {
        free(head.p);
        loft_sock_close(cx, fd);
        return 0;
    }
    loft_push(cx, &head, "", 1);
    if (!strstr(head.p, " 101 ")) {
        free(head.p);
        loft_sock_close(cx, fd);
        return 0;
    }
    head.len--;
    const char *v;
    size_t vn;
    uint32_t ucid = 0;
    uint8_t key[LOFT_EH_KEY];
    int keyed = loft_http_header(cx, &head, "x-loft-udp", &v, &vn) && loft_eh_parse_offer(cx, v, vn, &ucid, key);
    free(head.p);
    loft_sock_timeout(cx, fd, 20);
    loft_ehc_reset(cx, tick_us);
    loft_ehc.conn = fd;
    if (keyed) {
        loft_ehc.keyed = 1;
        loft_ehc.cid = ucid;
        memcpy(loft_ehc.key, key, sizeof key);
    }
    if (keyed) {
        int u = loft_sock_open(cx, family, SOCK_DGRAM, 0);
        if (u >= 0) {
            loft_sock_cloexec(cx, u);
            loft_sock_udp_quiet(cx, u);
            if (loft_sock_connect_to(cx, u, (struct sockaddr *) &addr, al) == 0) {
                loft_sock_blocking(cx, u, 0);
                loft_ehc.udp = u;
            } else {
                loft_sock_close(cx, u);
            }
        }
    }
    loft_eh_push(cx, &loft_ehc.events, 0, 0, 0, "", 0);
    loft_ehc.ctl = loft_ehc_ctl_listener(cx);
    loft_eh_touch_ready(cx, "connected", 1);
    return 1;
#elif defined(LOFT_BROWSER)
    /* The page waits, frame by frame, until its socket is open or refused. */
    char *h = loft_cstr_own(cx, host), url[1024];
    int n = snprintf(url, sizeof url, "ws://%s:%u/ws", h, (unsigned) (uint16_t) port);
    free(h);
    int32_t ws = n > 0 && (size_t) n < sizeof url ? loft_wbi_ws_connect(url, (size_t) n) : -1;
    if (ws < 0) return 0;
    int32_t state;
    while ((state = loft_wbi_ws_state(ws)) == 0) loft_wbi_ws_yield();
    if (state != 1) {
        loft_wbi_ws_close(ws);
        return 0;
    }
    loft_ehc_reset(cx, tick_us);
    loft_ehc.conn = ws;
    loft_eh_push(cx, &loft_ehc.events, 0, 0, 0, "", 0);
    return 1;
#else
    (void) host;
    (void) port;
    (void) tick_us;
    return 0;
#endif
}

static void loft_ehc_lost(loft_cx *cx) {
    loft_ehc.alive = 0;
    loft_ehc.udp_bound = 0;
    loft_eh_push(cx, &loft_ehc.events, 0, 2, 0, "", 0);
}

/* One frame of the server: a keyframe (`S:`) and a sync kind go to the newest-value slots, any
 * other is an event, and then 1. */
static int loft_ehc_take(loft_cx *cx, const loft_text *msg) {
    int64_t seq;
    const char *body;
    size_t bl;
    if (loft_eh_seq_frame(cx, msg->p, msg->len, &seq, &body, &bl)) {
        loft_eh_conflate(cx, &loft_ehc.slots, seq, body, bl);
        return 0;
    }
    if (loft_eh_is_sync(cx, msg->p, msg->len)) {
        loft_eh_conflate_ws(cx, &loft_ehc.slots, msg->p, msg->len);
        return 0;
    }
    loft_eh_push(cx, &loft_ehc.events, 0, 1, 0, msg->p, msg->len);
    return 1;
}

/* `pump_client`: the control endpoint, HTTP completions, the server's WS frames (an `S:`-framed
 * keyframe or a plain sync-class frame conflates, the rest queues), its datagrams (the ack, the
 * sync traffic — `LOFT_UDP_DROP_NTH=N` drops every Nth, for measurement), then the hello and
 * keepalive cadences. */
LOFT_STATE int64_t loft_fs_loft_kernel_client_pump_drop_seen LOFT_INIT(-1);
LOFT_STATE uint64_t loft_fs_loft_kernel_client_pump_received LOFT_INIT(0);
static int64_t loft_kernel_client_pump(loft_cx *cx) {
    if (!loft_ehc.up) return 0;
    int64_t added = 0;
#if defined(LOFT_SOCKETS)
    loft_ehc_pump_ctl(cx);
#endif
    loft_eh_drain_http(cx, &loft_ehc.events);
#if defined(LOFT_SOCKETS)
    size_t queued = loft_eh_queued(cx, &loft_ehc.events), frames = 0, bytes = 0;
    while (loft_ehc.alive && loft_ehc.conn >= 0 && loft_eh_room(cx, &loft_ehc.events, queued, frames, bytes)) {
        loft_text msg = { 0, 0, 0 };
        int got = loft_eh_read_frame(cx, loft_ehc.conn, &msg, 0);
        if (got == 0) {
            free(msg.p);
            break;
        }
        if (got == 2) {
            free(msg.p);
            loft_ehc_lost(cx);
            added++;
            break;
        }
        frames++;
        bytes += msg.len;
        if (loft_ehc_take(cx, &msg)) {
            queued += msg.len;
            added++;
        }
        free(msg.p);
    }
    if (loft_ehc.udp >= 0) {
        loft_word drop_nth;
        LOFT_PUB_GET(loft_fs_loft_kernel_client_pump_drop_seen, drop_nth);
        if (drop_nth < 0) {
            const char *v = getenv("LOFT_UDP_DROP_NTH");
            int64_t d = 0;
            drop_nth = v && loft_eh_int(cx, v, strlen(v), &d) && d > 0 ? d : 0;
            LOFT_PUB_SET(loft_fs_loft_kernel_client_pump_drop_seen, drop_nth);
        }
        char buf[2048];
        for (;;) {
            long len = loft_sock_recv(cx, loft_ehc.udp, buf, sizeof buf, 0);
            if (len < 0) break;
            /* The server's datagrams carry this connection's cid and open under its key, each seq
             * once; anything else changes nothing. */
            const uint8_t *d = (const uint8_t *) buf;
            uint32_t cid;
            uint8_t kind;
            int64_t seq;
            const char *body;
            size_t bl;
            if (!loft_ehc.keyed || !loft_eh_cid_of(cx, d, (size_t) len, &cid) || cid != loft_ehc.cid) continue;
            if (!loft_eh_open(cx, loft_ehc.key, LOFT_EH_TO_CLIENT, d, (size_t) len, &kind, &seq, &body, &bl)) continue;
            if ((kind != 'A' && kind != 'S') || !loft_eh_admit(cx, &loft_ehc.rx, seq)) continue;
            if (kind == 'A') {
                loft_ehc.udp_bound = 1;
            } else if (loft_utf8_valid(cx, (const unsigned char *) body, bl)) {
                uint64_t nth = 0;
                if (drop_nth > 0) LOFT_PUB_ADD(loft_fs_loft_kernel_client_pump_received, 1u, nth);
                if (drop_nth > 0 && nth % (uint64_t) drop_nth == 0) continue;
                loft_eh_conflate(cx, &loft_ehc.slots, seq, body, bl);
            }
        }
        int64_t now = loft_ehc_now(cx);
        /* Every datagram takes the next seq of the one outbound space. */
        int hello = !loft_ehc.udp_bound && now - loft_ehc.last_hello > LOFT_EH_HELLO_US;
        int keep = loft_ehc.udp_bound && now - loft_ehc.last_keepalive > LOFT_EH_KEEPALIVE_US;
        if (loft_ehc.keyed && (hello || keep)) {
            loft_text d = { 0, 0, 0 };
            loft_ehc.out_seq += 1;
            loft_eh_seal(cx, loft_ehc.key, LOFT_EH_TO_LISTENER, hello ? 'H' : 'K', loft_ehc.cid, loft_ehc.out_seq, "", 0, &d);
            loft_sock_send(cx, loft_ehc.udp, d.p, d.len, 0);
            free(d.p);
            if (hello) loft_ehc.last_hello = now;
            else loft_ehc.last_keepalive = now;
        }
    }
#elif defined(LOFT_BROWSER)
    size_t queued = loft_eh_queued(cx, &loft_ehc.events), frames = 0, bytes = 0;
    while (loft_ehc.alive && loft_ehc.conn >= 0 && loft_eh_room(cx, &loft_ehc.events, queued, frames, bytes)) {
        if (loft_wbi_ws_poll(loft_ehc.conn) != 1) {
            /* What the server sent before it closed has been read. */
            if (loft_wbi_ws_state(loft_ehc.conn) != 1) {
                loft_ehc_lost(cx);
                added++;
            }
            break;
        }
        loft_text msg = { 0, 0, 0 };
        loft_wp_fill(cx, &msg, loft_wbi_ws_msg_len(loft_ehc.conn), loft_ehc.conn, loft_wbi_ws_msg_copy);
        frames++;
        bytes += msg.len;
        if (loft_ehc_take(cx, &msg)) {
            queued += msg.len;
            added++;
        }
        free(msg.p);
    }
#endif
    return added;
}

static uint8_t loft_kernel_client_alive(loft_cx *cx) { return loft_ehc.up && loft_ehc.alive; }
static void loft_kernel_client_stop(loft_cx *cx) {
    if (loft_ehc.up) loft_ehc.alive = 0;
}
static uint8_t loft_kernel_client_next_event(loft_cx *cx) {
    return loft_ehc.up && loft_eh_pop(cx, &loft_ehc.events, &loft_ehc.last);
}
static int64_t loft_kernel_client_event_kind(loft_cx *cx) { return loft_ehc.up ? loft_ehc.last.kind : -1; }
static int64_t loft_kernel_client_event_cid(loft_cx *cx) { return loft_ehc.up ? loft_ehc.last.cid : -1; }
static int64_t loft_kernel_client_event_status(loft_cx *cx) { return loft_ehc.up ? loft_ehc.last.status : 0; }
static loft_text loft_kernel_client_event_payload(loft_cx *cx) {
    loft_text t = { 0, 0, 0 };
    if (loft_ehc.up) t = loft_eh_copy(cx, &loft_ehc.last.payload);
    return t;
}
static uint8_t loft_kernel_client_tick_due(loft_cx *cx) {
    return loft_ehc.up && loft_eh_tick_due(cx, loft_ehc_now(cx), loft_ehc.tick, &loft_ehc.last_tick);
}
static void loft_kernel_client_idle(loft_cx *cx, int64_t max_us) {
    loft_eh_sleep_us(cx, loft_ehc.up ? loft_eh_idle_for(cx, max_us, loft_ehc_now(cx), loft_ehc.tick, loft_ehc.last_tick)
                                 : (max_us > 0 ? max_us : 0));
}

/* `client_send`: one seq across both carriers for sync sends; a datagram once the path is acked,
 * else a masked WS frame.  A failed write loses the server. */
static uint8_t loft_kernel_client_send(loft_cx *cx, loft_str msg) {
    if (!loft_ehc.up || !loft_ehc.alive) return 0;
    int sync = loft_eh_is_sync(cx, msg.p, msg.len);
    if (sync) loft_ehc.out_seq += 1;
#if defined(LOFT_SOCKETS)
    if (sync && loft_ehc.udp_bound && loft_ehc.keyed && loft_ehc.udp >= 0) {
        if (msg.len + LOFT_EH_SEAL > LOFT_EH_UDP_MAX) return 0; /* state frames must stay small */
        loft_text d = { 0, 0, 0 };
        loft_eh_seal(cx, loft_ehc.key, LOFT_EH_TO_LISTENER, 'S', loft_ehc.cid, loft_ehc.out_seq, msg.p, msg.len, &d);
        uint8_t ok = loft_sock_send(cx, loft_ehc.udp, d.p, d.len, 0) >= 0;
        free(d.p);
        return ok;
    }
    if (loft_ehc.conn < 0) return 0;
    if (!loft_eh_write_frame(cx, loft_ehc.conn, 0x1, msg.p, msg.len, 1)) {
        loft_ehc_lost(cx);
        return 0;
    }
    return 1;
#elif defined(LOFT_BROWSER)
    return loft_ehc.conn >= 0 && loft_wbi_ws_send(loft_ehc.conn, msg.p, msg.len) == 1;
#else
    return 0;
#endif
}

static uint8_t loft_kernel_client_sync_next(loft_cx *cx) {
    if (!loft_ehc.up) return 0;
    for (size_t i = 0; i < loft_ehc.slots.n; i++) {
        loft_eh_slot *s = &loft_ehc.slots.v[i];
        if (!s->dirty) continue;
        s->dirty = 0;
        loft_ehc.sync_seq = s->seq;
        loft_ehc.sync_payload.len = 0;
        loft_push(cx, &loft_ehc.sync_payload, s->payload.p, s->payload.len);
        return 1;
    }
    return 0;
}
static int64_t loft_kernel_client_sync_seq(loft_cx *cx) { return loft_ehc.up ? loft_ehc.sync_seq : -1; }
static loft_text loft_kernel_client_sync_payload(loft_cx *cx) {
    loft_text t = { 0, 0, 0 };
    if (loft_ehc.up) t = loft_eh_copy(cx, &loft_ehc.sync_payload);
    return t;
}
static uint8_t loft_kernel_client_udp_bound(loft_cx *cx) { return loft_ehc.up && loft_ehc.udp_bound; }
static void loft_kernel_client_frame(loft_cx *cx) { loft_kernel_frame(cx); }

/* `default_host`: LOFT_HOST, else loopback; in a page the host that served it. */
static loft_text loft_kernel_default_host(loft_cx *cx) {
    loft_text t = { 0, 0, 0 };
#if defined(LOFT_BROWSER)
    loft_wp_fill(cx, &t, loft_wbi_origin_len(), 0, loft_wbi_origin_copy);
    if (t.len) return t;
#endif
    const char *h = getenv("LOFT_HOST");
    loft_push_cstr(cx, &t, h ? h : "127.0.0.1");
    return t;
}

/* ── The live build swap (@PLN18 08-S4/S5, src/engine_host.rs `swap_*`, src/live_rebuild.rs) ──
 * `swap_world` names the world record: it becomes the snapshot root, and in a process booted AS a
 * swap target (`LOFT_RESUME`) the previous build's world is restored into it, through the store
 * converter when its layout moved.  `swap_start` asks for a swap; the run loop's swap step writes
 * the snapshot at the next frame boundary, boots the new build detached with the snapshot and a
 * ready file, keeps mechanics alive while meaning waits, and retires once the new build serves
 * (it touches the ready file when it listens or connects) — or rolls back, the old build never
 * having stopped.  The background rebuild runs the loft driver's own `--check --native-c` as a
 * child while this build serves.  Processes are POSIX here; elsewhere every request refuses. */

/* A world type's JSON render, for a world that shares its store (the snapshot then goes as JSON). */
typedef void (*loft_swap_show_fn)(loft_cx *cx, loft_text *s, loft_ref r);

#define LOFT_SW_IDLE 0
#define LOFT_SW_REQUESTED 1
#define LOFT_SW_WAITING 2
#define LOFT_SW_DONE 3

LOFT_STATE struct {
    int registered;
    loft_ref w;
    uint16_t tp;
    const loft_sidecar *sc;
    loft_swap_show_fn show;
    char *layout; /* the world's layout as sidecar text, for a rebuild to check the next build */
    int phase;
    char *artifact, *ready, *snap;
    long pid;
    int64_t deadline;
} loft_sw LOFT_INIT({ 0, { 0xFFFF, 0, 0, 0 }, 0, 0, 0, 0, LOFT_SW_IDLE, 0, 0, 0, -1, 0 });

static char *loft_sw_join(loft_cx *cx, const char *a, const char *b) {
    size_t n = strlen(a), m = strlen(b);
    char *c = (char *) malloc(n + m + 1);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(c, a, n);
    memcpy(c + n, b, m + 1);
    return c;
}

static char *loft_sw_dup(loft_cx *cx, const char *p, size_t n) {
    char *c = (char *) malloc(n + 1);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(c, p, n);
    c[n] = 0;
    return c;
}

static int loft_sw_write(loft_cx *cx, const char *path, const char *p, size_t n) {
    FILE *f = fopen(path, "wb");
    if (!f) return 0;
    int ok = fwrite(p, 1, n, f) == n;
    return (fclose(f) == 0) && ok;
}

/* A whole file, malloc'd and NUL-terminated, or 0. */
static char *loft_sw_read(loft_cx *cx, const char *path, size_t *len) {
    FILE *f = fopen(path, "rb");
    if (!f) return 0;
    size_t cap = 4096, n = 0, got;
    char *b = (char *) malloc(cap + 1);
    if (!b) { fputs("loft: out of memory\n", stderr); abort(); }
    while ((got = fread(b + n, 1, cap - n, f)) > 0) {
        n += got;
        if (n == cap) {
            cap *= 2;
            b = (char *) realloc(b, cap + 1);
            if (!b) { fputs("loft: out of memory\n", stderr); abort(); }
        }
    }
    fclose(f);
    b[n] = 0;
    if (len) *len = n;
    return b;
}

static int loft_sw_exists(loft_cx *cx, const char *path) {
    FILE *f = path && *path ? fopen(path, "rb") : 0;
    if (f) fclose(f);
    return f != 0;
}

/* Where a swap's snapshot and a rebuild's output are staged: this user's private temporary
 * directory (`loft_private_temp_dir`, the Rust side's `platform::scratch_dir`), malloc'd.  The
 * successor reads the snapshot back and the ready file hands the process over, so neither name
 * may be one another local user can take first. */
static char *loft_sw_tmp(loft_cx *cx) {
    loft_text td = loft_private_temp_dir(cx);
    char *r = loft_cstr_own(cx, loft_view(cx, &td));
    loft_text_free(cx, &td);
    return r;
}

/* A snapshot and the layout sidecar a store image has beside it. */
static void loft_sw_remove_snapshot(loft_cx *cx, const char *snap) {
    if (!snap) return;
    char *side = loft_sw_join(cx, snap, ".dschema");
    remove(snap);
    remove(side);
    free(side);
}

/* `swap_world(w)`: register `w` as the snapshot root and, in a swap target, restore the previous
 * build's world into it in place; 1 when a restore happened. */
static uint8_t loft_swap_world(loft_cx *cx, loft_ref w, const loft_sidecar *sc, loft_swap_show_fn show) {
    uint16_t kt = w.store_nr < cx->nstores ? LOFT_KNOWN(cx->stores[w.store_nr]) : 0xFFFF;
    if (w.store_nr == 0xFFFF || kt == 0xFFFF) {
        fputs("loft-swap: swap_world got a record with no known type; swaps disabled\n", stderr);
        return 0;
    }
    loft_sw.registered = 1;
    loft_sw.w = w;
    loft_sw.tp = kt;
    loft_sw.sc = sc && sc->tp == kt ? sc : 0;
    loft_sw.show = show;
    /* The layout a live rebuild checks the next instance against; the slot line names this store. */
    free(loft_sw.layout);
    loft_sw.layout = 0;
    if (loft_sw.sc) {
        loft_text t = { 0, 0, 0 };
        char slot[32];
        snprintf(slot, sizeof slot, "slot=%u\n", (unsigned) w.store_nr);
        loft_push_cstr(cx, &t, loft_sw.sc->before_slot);
        loft_push_cstr(cx, &t, slot);
        loft_push_cstr(cx, &t, loft_sw.sc->after_slot);
        loft_sw.layout = loft_cstr_own(cx, loft_view(cx, &t));
        loft_text_free(cx, &t);
        /* An editor serving this game reads it to warn about a change the next build could not
         * carry the world across; the first line names this process. */
        const char *out = getenv("LOFT_WORLD_LAYOUT_OUT");
        if (out) {
            loft_text o = { 0, 0, 0 };
            char head[64];
#if defined(LOFT_POSIX) && !defined(__wasi__)
            snprintf(head, sizeof head, "loft-world pid=%ld\n", (long) getpid());
#else
            snprintf(head, sizeof head, "loft-world pid=0\n");
#endif
            loft_push_cstr(cx, &o, head);
            loft_push_cstr(cx, &o, loft_sw.layout);
            (void) loft_sw_write(cx, out, o.p, o.len);
            loft_text_free(cx, &o);
        }
    }
    const char *snap = getenv("LOFT_RESUME");
    if (!snap) return 0;
    size_t sl = strlen(snap);
    if (sl > 6 && strcmp(snap + sl - 6, ".store") == 0) {
        /* A world handed over as a store image loads through the converter; a change it refuses
         * ends THIS build before it serves, which the old build reads as a failed swap. */
        if (loft_sw.sc && loft_image_load(cx, w, loft_lit(cx, snap, sl), loft_sw.sc)) {
            fprintf(stderr, "loft-swap: world restored from %s\n", snap);
            return 1;
        }
        if (!loft_sw.sc) fprintf(stderr, "store_load: refusing %s \xe2\x80\x94 this build has no layout for the world's type.\n", snap);
        fputs("loft-swap: this build cannot take over the running world (the reason is above); the running build "
              "keeps serving\n",
              stderr);
        LOFT_EXIT(1);
    }
    size_t n = 0;
    char *json = loft_sw_read(cx, snap, &n);
    if (!json) {
        fprintf(stderr, "loft-swap: LOFT_RESUME set but %s unreadable; starting fresh\n", snap);
        return 0;
    }
#ifdef LOFT_UPGRADE
    loft_ref parsed = loft_record_from_text(cx, loft_up_ptypes(cx), loft_lit(cx, json, n), kt, 0);
    free(json);
    if (parsed.store_nr != 0xFFFF) loft_copy_record(cx, loft_T, kt, parsed, w, 1);
    fprintf(stderr, "loft-swap: world restored from %s\n", snap);
    return 1;
#else
    free(json);
    fprintf(stderr, "loft-swap: LOFT_RESUME set but %s unreadable; starting fresh\n", snap);
    return 0;
#endif
}

/* The forwarded `swap_world` a call site with no known world type reaches: no layout, so an image
 * handed over is refused rather than read raw. */
static uint8_t loft_swap_world_untyped(loft_cx *cx, loft_ref w) { return loft_swap_world(cx, w, 0, 0); }

/* `write_world_snapshot`: the world as a store image with its sidecar when it is the root of a
 * store of its own (`LOFT_NO_SWAP_IMAGE` sends it as JSON), else as JSON; the path, malloc'd. */
static char *loft_sw_snapshot(loft_cx *cx, const char *base) {
    loft_ref w = loft_sw.w;
    int own = w.store_nr < cx->nstores && LOFT_KNOWN(cx->stores[w.store_nr]) == loft_sw.tp;
    if (own && !getenv("LOFT_NO_SWAP_IMAGE")) {
        if (loft_sw.sc) {
            char *snap = loft_sw_join(cx, base, ".snap.store");
            if (loft_image_write(cx, loft_T, loft_T_n, w, loft_lit(cx, snap, strlen(snap)), loft_sw.sc)) return snap;
            free(snap);
        }
        fputs("loft-swap: the world goes over as JSON (the store did not form an image)\n", stderr);
    }
    if (!loft_sw.show) return 0;
    loft_text t = { 0, 0, 0 };
    loft_sw.show(cx, &t, w);
    char *snap = loft_sw_join(cx, base, ".snap.json");
    int ok = loft_sw_write(cx, snap, t.p ? t.p : "", t.len);
    loft_text_free(cx, &t);
    if (!ok) { free(snap); return 0; }
    return snap;
}

#if defined(LOFT_POSIX) && !defined(__wasi__)
#include <signal.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <fcntl.h>
#include <unistd.h>

/* A child process: `argv[0]` run with `set` (name, value pairs, 0-terminated) added to and `unset`
 * (0-terminated) taken from the environment, stdin from /dev/null, stdout and stderr into the
 * files named (or inherited), and in a session of its own when `detached` — a swap's new build is
 * a handover target, not part of this process tree.  Its pid, or -1 with `errno` set. */
static long loft_sw_spawn(loft_cx *cx, char *const argv[], const char *const *set, const char *const *unset, const char *out,
                          const char *err, int detached) {
    fflush(stdout);
    fflush(stderr);
    pid_t pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) {
        if (detached) (void) setsid();
        int in = open("/dev/null", O_RDONLY);
        if (in >= 0) { dup2(in, 0); close(in); }
        if (out) { int fd = open(out, O_WRONLY | O_CREAT | O_TRUNC, 0644); if (fd >= 0) { dup2(fd, 1); close(fd); } }
        if (err) { int fd = open(err, O_WRONLY | O_CREAT | O_TRUNC, 0644); if (fd >= 0) { dup2(fd, 2); close(fd); } }
        for (size_t i = 0; set && set[i]; i += 2) setenv(set[i], set[i + 1], 1);
        for (size_t i = 0; unset && unset[i]; i++) unsetenv(unset[i]);
        execv(argv[0], argv);
        _exit(127);
    }
    return (long) pid;
}

/* Is child `pid` still running?  When it has ended, `*status` says how (`ExitStatus`'s text). */
static int loft_sw_alive(loft_cx *cx, long pid, char *status, size_t cap) {
    int st = 0;
    pid_t r = waitpid((pid_t) pid, &st, WNOHANG);
    if (r == 0) return 1;
    if (r < 0) snprintf(status, cap, "unknown");
    else if (WIFEXITED(st)) snprintf(status, cap, "exit status: %d", WEXITSTATUS(st));
    else if (WIFSIGNALED(st)) snprintf(status, cap, "signal: %d", WTERMSIG(st));
    else snprintf(status, cap, "unknown");
    return 0;
}

static void loft_sw_stop_tree(loft_cx *cx, long pid) {
    (void) kill(-(pid_t) pid, SIGKILL);
    (void) kill((pid_t) pid, SIGKILL);
    (void) waitpid((pid_t) pid, 0, 0);
}
#define LOFT_SW_CAN 1
#endif

/* `swap_start(artifact)`: request a swap to that binary; the run loop acts at the next frame
 * boundary. */
static uint8_t loft_swap_start(loft_cx *cx, loft_str artifact) {
    char *a = loft_cstr_own(cx, artifact);
    if (!*a || !loft_sw_exists(cx, a)) {
        fprintf(stderr, "loft-swap: no such artifact `%s` \xe2\x80\x94 swap refused\n", a);
        free(a);
        return 0;
    }
#ifndef LOFT_SW_CAN
    fputs("loft-swap: this build cannot hand its world to another \xe2\x80\x94 swap refused\n", stderr);
    free(a);
    return 0;
#else
    if (loft_sw.phase != LOFT_SW_IDLE) {
        fputs("loft-swap: a swap is already in progress\n", stderr);
        free(a);
        return 0;
    }
    free(loft_sw.artifact);
    loft_sw.artifact = a;
    loft_sw.phase = LOFT_SW_REQUESTED;
    return 1;
#endif
}

static void loft_sw_reset(loft_cx *cx) {
    free(loft_sw.ready);
    free(loft_sw.snap);
    loft_sw.ready = loft_sw.snap = 0;
    loft_sw.pid = -1;
    loft_sw.phase = LOFT_SW_IDLE;
    loft_sw_dev_next = loft_sw_fast_next = 0;
}

/* The listener kernel dropped at a handover: its listener, UDP socket and every connection
 * closed, so seats reconnect into the new process. */
static void loft_sw_drop_kernel(loft_cx *cx) {
#if defined(LOFT_SOCKETS)
    if (loft_ehk.up) {
        loft_eh_close_fd(cx, &loft_ehk.listener);
        loft_eh_close_fd(cx, &loft_ehk.udp);
        for (size_t i = 0; i < loft_ehk.nconns; i++) loft_eh_close_fd(cx, &loft_ehk.conns[i].fd);
    }
#endif
    loft_ehk.alive = 0;
    loft_ehk.up = 0;
}

/* The swap step the run loop drives each turn: 0 serve normally, 1 FROZEN (mechanics only, meaning
 * waits), 2 handed over (the loop returns; this process retires).  Every failure rolls back to 0. */
static int64_t loft_kernel_swap_step(loft_cx *cx) {
    switch (loft_sw.phase) {
    case LOFT_SW_IDLE: return 0;
    case LOFT_SW_DONE: return 2;
#ifdef LOFT_SW_CAN
    case LOFT_SW_REQUESTED: {
        if (!loft_sw.registered) {
            fputs("loft-swap: rolled back (no swap_world registered)\n", stderr);
            loft_sw_reset(cx);
            return 0;
        }
        /* The frame boundary: meaning is frozen from here on, so this snapshot is THE world
         * state the new build resumes. */
        char base[1024];
        char *tmp = loft_sw_tmp(cx);
        snprintf(base, sizeof base, "%s/loft_swap_%ld", tmp, (long) getpid());
        free(tmp);
        loft_sw.ready = loft_sw_join(cx, base, ".ready");
        remove(loft_sw.ready);
        loft_sw.snap = loft_sw_snapshot(cx, base);
        if (!loft_sw.snap) {
            fputs("loft-swap: rolled back (cannot write snapshot)\n", stderr);
            loft_sw_reset(cx);
            return 0;
        }
        /* `{ artifact }`, or for `swap dev` and the next self of an interpreted program:
         * `{ driver, --interpret, --lib <dir> …, source }`. */
        const char *again = getenv("LOFT_LIVE_DRIVER"), *live_src = getenv("LOFT_LIVE_SRC");
        int dev = (loft_sw_dev_next || (loft_sw_interpreted && !loft_sw_fast_next)) && again && *again && live_src && *live_src;
        const char *live_libs = dev ? getenv("LOFT_LIVE_LIBS") : 0;
        char *libs = live_libs ? loft_sw_dup(cx, live_libs, strlen(live_libs)) : 0;
        size_t nl = 0;
        for (const char *c = libs; c && *c; c++) nl += *c == ':';
        char **argv = (char **) calloc(5 + 2 * (nl + 1), sizeof *argv);
        if (!argv) { fputs("loft: out of memory\n", stderr); abort(); }
        size_t k = 0;
        argv[k++] = dev ? (char *) again : loft_sw.artifact;
        if (dev) {
            argv[k++] = (char *) "--interpret";
            for (char *d = libs ? strtok(libs, ":") : 0; d; d = strtok(0, ":")) {
                argv[k++] = (char *) "--lib";
                argv[k++] = d;
            }
            argv[k++] = (char *) live_src;
        }
        argv[k] = 0;
        /* `@C172` — the next build answers the token this one's agents hold. */
#if defined(LOFT_SOCKETS)
        const char *tok = loft_eh_debug_token(cx);
#else
        const char *tok = 0;
#endif
        const char *set[] = { "LOFT_RESUME", loft_sw.snap, "LOFT_SWAP_READY", loft_sw.ready, 0, 0, 0, 0, 0 };
        size_t ns = 4;
        if (tok) set[ns++] = "LOFT_DEBUG_TOKEN", set[ns++] = tok;
        if (loft_sw_fast_next) set[ns++] = "LOFT_LIVE_SHIP", set[ns++] = "1";
        /* Dispatch reset: the new process runs the edited program; one interpreted again is
         * back on the development tier. */
        const char *unset[] = { "LOFT_FLIP_FNS", dev ? "LOFT_LIVE_SHIP" : 0, 0 };
        long pid = loft_sw_spawn(cx, argv, set, unset, 0, 0, 1);
        free(argv);
        free(libs);
        if (pid < 0) {
            fprintf(stderr, "loft-swap: rolled back (cannot spawn %s: %s)\n", loft_sw.artifact, strerror(errno));
            loft_sw_remove_snapshot(cx, loft_sw.snap);
            loft_sw_reset(cx);
            return 0;
        }
        fprintf(stderr, "loft-swap: booting %s%s (meaning frozen)\n", dev ? live_src : loft_sw.artifact, dev ? " on the interpreter" : "");
        loft_sw.pid = pid;
        loft_sw.deadline = loft_now_us(cx) + 15000000;
        loft_sw.phase = LOFT_SW_WAITING;
        return 1;
    }
    case LOFT_SW_WAITING: {
        char status[64];
        if (loft_sw_exists(cx, loft_sw.ready)) {
            fputs("loft-swap: handing over \xe2\x80\x94 this build retires\n", stderr);
            loft_sw_remove_snapshot(cx, loft_sw.snap);
            remove(loft_sw.ready);
            free(loft_sw.ready);
            free(loft_sw.snap);
            loft_sw.ready = loft_sw.snap = 0;
            loft_sw.phase = LOFT_SW_DONE;
            loft_sw_drop_kernel(cx);
            return 2;
        }
        if (!loft_sw_alive(cx, loft_sw.pid, status, sizeof status)) {
            fprintf(stderr, "loft-swap: rolled back (new build exited %s before serving)\n", status);
            loft_sw_remove_snapshot(cx, loft_sw.snap);
            remove(loft_sw.ready);
            loft_sw_reset(cx);
            return 0;
        }
        if (loft_now_us(cx) > loft_sw.deadline) {
            fputs("loft-swap: rolled back (new build never became ready)\n", stderr);
            loft_sw_stop_tree(cx, loft_sw.pid);
            loft_sw_remove_snapshot(cx, loft_sw.snap);
            remove(loft_sw.ready);
            loft_sw_reset(cx);
            return 0;
        }
        return 1;
    }
#endif
    default: return 0;
    }
}

/* Did THIS process hand its world to a new build? */
static uint8_t loft_swap_retired(loft_cx *cx) { return loft_sw.phase == LOFT_SW_DONE; }

/* ── The background rebuild (src/live_rebuild.rs): 0 idle, 1 building, 2 ready, 3 failed ── */
LOFT_STATE struct {
    int state;
    int ship; /* the build in flight or ready is the shipped tier */
    long pid;
    char *snapshot;
    size_t snap_len;
    char *out, *err, *artifact;
    char failure[512];
    unsigned seq;
} loft_rb LOFT_INIT({ 0, 0, -1, 0, 0, 0, 0, 0, { 0 }, 0 });

#ifdef LOFT_SW_CAN
/* `spawn_build`: one background `--check --native-c` build of `src` through the driver, its output
 * in files (a failed compile prints more than a pipe holds); 0 with `why` set. */
static int loft_rb_spawn(loft_cx *cx, const char *driver, const char *src, char *why, size_t cap) {
    size_t n = 0;
    char *snapshot = loft_sw_read(cx, src, &n);
    if (!snapshot) {
        snprintf(why, cap, "cannot read %s: %s", src, strerror(errno));
        return 0;
    }
    loft_rb.seq++;
    char base[1024];
    char *tmp = loft_sw_tmp(cx);
    snprintf(base, sizeof base, "%s/loft_rebuild_%ld_%u", tmp, (long) getpid(), loft_rb.seq);
    free(tmp);
    free(loft_rb.out);
    free(loft_rb.err);
    loft_rb.out = loft_sw_join(cx, base, ".out");
    loft_rb.err = loft_sw_join(cx, base, ".err");
    /* The argument list: the driver, its flags, a `--lib` per LOFT_LIVE_LIBS entry, the source. */
    const char *libs = getenv("LOFT_LIVE_LIBS");
    char *libcopy = libs ? loft_sw_join(cx, libs, "") : 0;
    size_t nlib = 0;
    for (const char *q = libcopy; q && *q; q++) nlib += *q == ':';
    char **argv = (char **) calloc(8 + 2 * (nlib + 1), sizeof *argv);
    if (!argv) { fputs("loft: out of memory\n", stderr); abort(); }
    size_t a = 0;
    argv[a++] = (char *) driver;
    argv[a++] = (char *) "--no-warnings";
    argv[a++] = (char *) "--check";
    /* The running build is a C build: its successor is built the same way. */
    argv[a++] = (char *) "--native-c";
    const char *live_ship = getenv("LOFT_LIVE_SHIP");
    int ship = loft_rb_ship_next || (live_ship && strcmp(live_ship, "1") == 0);
    if (ship) argv[a++] = (char *) "--ship";
    for (char *tok = libcopy ? strtok(libcopy, ":") : 0; tok; tok = strtok(0, ":")) {
        if (!*tok) continue;
        argv[a++] = (char *) "--lib";
        argv[a++] = tok;
    }
    argv[a++] = (char *) src;
    argv[a] = 0;
    /* The build of the next instance is checked against the running world: a world it cannot
     * take over fails the build here, never the swap. */
    char *world = 0;
    if (loft_sw.layout) {
        world = loft_sw_join(cx, base, ".world.dschema");
        if (!loft_sw_write(cx, world, loft_sw.layout, strlen(loft_sw.layout))) {
            snprintf(why, cap, "%s", strerror(errno));
            free(world);
            free(argv);
            free(libcopy);
            free(snapshot);
            return 0;
        }
    }
    const char *set[] = { "LOFT_CHECK_ARTIFACT", "1", world ? "LOFT_CHECK_WORLD" : 0, world, 0 };
    /* A build legitimately takes minutes: never under the run watchdog. */
    const char *unset[] = { "LOFT_TIMEOUT", 0 };
    long pid = loft_sw_spawn(cx, argv, set, unset, loft_rb.out, loft_rb.err, 0);
    free(world);
    free(argv);
    free(libcopy);
    if (pid < 0) {
        snprintf(why, cap, "cannot spawn %s: %s", driver, strerror(errno));
        free(snapshot);
        return 0;
    }
    free(loft_rb.snapshot);
    loft_rb.snapshot = snapshot;
    loft_rb.snap_len = n;
    loft_rb.pid = pid;
    loft_rb.ship = ship;
    loft_rb.state = 1;
    return 1;
}
#endif

/* `rebuild_start`: start a background rebuild of the program this binary serves; 1 building
 * (idempotent while one runs), 0 when the host lacks the live env or the spawn failed. */
static uint8_t loft_rebuild_start(loft_cx *cx) {
    const char *driver = getenv("LOFT_LIVE_DRIVER"), *src = getenv("LOFT_LIVE_SRC");
    if (!driver || !src) {
        fputs("loft-live: rebuild needs LOFT_LIVE_DRIVER/LOFT_LIVE_SRC (run through the loft driver)\n", stderr);
        return 0;
    }
#ifdef LOFT_SW_CAN
    if (loft_rb.state == 1) return 1;
    char why[1200];
    if (loft_rb_spawn(cx, driver, src, why, sizeof why)) {
        fprintf(stderr, "loft-live: rebuild started (%s)\n", src);
        return 1;
    }
    fprintf(stderr, "loft-live: rebuild failed to start \xe2\x80\x94 %s\n", why);
    loft_rb.state = 3;
    return 0;
#else
    fputs("loft-live: rebuild failed to start \xe2\x80\x94 this host cannot run the build\n", stderr);
    return 0;
#endif
}

/* `rebuild_status`: completion with a source that changed mid-build requeues (status stays 1), so
 * a ready artifact always corresponds to the source as of the call. */
static int64_t loft_rebuild_status(loft_cx *cx) {
#ifdef LOFT_SW_CAN
    if (loft_rb.state != 1) return loft_rb.state;
    char status[64];
    if (loft_sw_alive(cx, loft_rb.pid, status, sizeof status)) return 1;
    const char *src = getenv("LOFT_LIVE_SRC");
    if (!src) src = "";
    size_t n = 0;
    char *now = loft_sw_read(cx, src, &n);
    int stale = !now || n != loft_rb.snap_len || memcmp(now, loft_rb.snapshot, n) != 0;
    free(now);
    if (stale) {
        /* The source changed while the build ran: requeue with the current content. */
        fputs("loft-live: rebuild stale (source changed during build) \xe2\x80\x94 requeued\n", stderr);
        const char *driver = getenv("LOFT_LIVE_DRIVER");
        char why[1200];
        if (!driver || !loft_rb_spawn(cx, driver, src, why, sizeof why)) {
            fprintf(stderr, "loft-live: requeue failed \xe2\x80\x94 %s\n", driver ? why : "no driver");
            loft_rb.state = 3;
            return 3;
        }
        return 1;
    }
    if (strcmp(status, "exit status: 0") != 0) {
        /* The last five lines of the build's errors, and the one that says why. */
        char *err = loft_sw_read(cx, loft_rb.err, 0);
        const char *tail = err ? err : "";
        size_t len = strlen(tail);
        while (len && tail[len - 1] == '\n') len--;
        size_t start = len;
        for (int lines = 0; start > 0; start--)
            if (tail[start - 1] == '\n' && ++lines == 5) break;
        fprintf(stderr, "loft-live: rebuild FAILED (old build keeps serving):\n%.*s\n", (int) (len - start), tail + start);
        const char *pick = 0, *last = 0;
        size_t pick_n = 0, last_n = 0;
        for (const char *l = tail + start; l < tail + len;) {
            const char *e = memchr(l, '\n', (size_t) (tail + len - l));
            size_t ln = e ? (size_t) (e - l) : (size_t) (tail + len - l);
            char *line = loft_sw_dup(cx, l, ln);
            if (!pick && (strstr(line, "cannot take over the running world") || strstr(line, "error"))) { pick = l; pick_n = ln; }
            last = l;
            last_n = ln;
            free(line);
            l = e ? e + 1 : tail + len;
        }
        if (!pick) { pick = last; pick_n = last_n; }
        if (!pick) { pick = "the build failed"; pick_n = strlen(pick); }
        while (pick_n && isspace((unsigned char) *pick)) { pick++; pick_n--; }
        while (pick_n && isspace((unsigned char) pick[pick_n - 1])) pick_n--;
        snprintf(loft_rb.failure, sizeof loft_rb.failure, "%.*s", (int) pick_n, pick);
        free(err);
        loft_rb.state = 3;
        return 3;
    }
    /* The artifact rides the driver's ok line: "ok <src> <artifact>". */
    char *out = loft_sw_read(cx, loft_rb.out, 0);
    char *prefix = loft_sw_join(cx, "ok ", src);
    char *artifact = 0;
    for (const char *l = out ? out : ""; *l;) {
        const char *e = strchr(l, '\n');
        size_t ln = e ? (size_t) (e - l) : strlen(l);
        size_t pl = strlen(prefix);
        if (ln > pl && memcmp(l, prefix, pl) == 0 && l[pl] == ' ') {
            const char *a = l + pl + 1;
            size_t an = ln - pl - 1;
            while (an && isspace((unsigned char) a[an - 1])) an--;
            artifact = loft_sw_dup(cx, a, an);
            break;
        }
        l = e ? e + 1 : l + ln;
    }
    free(prefix);
    if (!artifact || !loft_sw_exists(cx, artifact)) {
        fprintf(stderr, "loft-live: rebuild succeeded but no artifact on the ok line (\"%s\")\n", out ? out : "");
        free(artifact);
        free(out);
        loft_rb.state = 3;
        return 3;
    }
    free(out);
    fprintf(stderr, "loft-live: rebuild ready \xe2\x80\x94 %s\n", artifact);
    free(loft_rb.artifact);
    loft_rb.artifact = artifact;
    loft_rb.state = 2;
    return 2;
#else
    return loft_rb.state;
#endif
}

/* Why the last rebuild failed, in one line; "" when none has. */
static const char *loft_rebuild_failure(loft_cx *cx) { return loft_rb.failure; }

/* Is the build that is ready the shipped one? */
static int loft_rb_is_ship(loft_cx *cx) { return loft_rb.ship && loft_rebuild_status(cx) == 2; }

/* The READY build's artifact; "" unless `rebuild_status() == 2`. */
static loft_text loft_kernel_rebuild_artifact(loft_cx *cx) {
    loft_text t = { 0, 0, 0 };
    if (loft_rb.state == 2 && loft_rb.artifact) loft_push_cstr(cx, &t, loft_rb.artifact);
    return t;
}
/* `debug_send` / `debug_pump`: the interpreter's answer to the peer that asked, on whichever role is up;
 * and the sockets served for a moment while the program stands still: what is not a command waits for it. */
static void loft_eh_live_send(loft_cx *cx, loft_word cid, const char *msg, size_t n) {
#if defined(LOFT_SOCKETS)
    if (cid < 0) return;
    if (loft_ehk.up) loft_ehk_deliver(cx, (size_t) cid, msg, n, 0);
    else if (loft_ehc.up && (size_t) cid < loft_ehc.nctl && loft_ehc.ctl_conns[cid] >= 0)
        loft_eh_write_frame(cx, loft_ehc.ctl_conns[cid], 1, msg, n, 0);
#endif
}
static void loft_eh_live_pump(loft_cx *cx) {
    if (loft_ehk.up) loft_kernel_pump(cx);
    if (loft_ehc.up) loft_kernel_client_pump(cx);
    loft_eh_sleep_us(cx, 2000);
}

/* `live_flip`: no live tier to flip a function into. */
static uint8_t loft_live_flip(loft_cx *cx, loft_str name, uint8_t on) {
    (void) name;
    (void) on;
    return 0;
}

/* ── `http_fetch` ── */

#if defined(LOFT_SOCKETS)
/* A request a worker thread serves; `cx` is the worker's own store context (@PLN226). */
typedef struct { loft_cx cx; int64_t id; char *method, *url, *body, *headers; } loft_eh_req;

/* One HTTP/1.1 exchange on `url` over the runtime's client (`loft_https.h`): the status and the
 * body, or -1 and why.  `hops` redirects are followed, as the Rust kernel's client follows them. */
static int64_t loft_eh_http(loft_cx *cx, const char *method, const char *url, const char *body, const char *headers,
                            loft_text *out, int hops) {
    loft_text lines = { 0, 0, 0 };
    for (const char *l = headers; *l;) {
        const char *e = strchr(l, '\n');
        size_t n = e ? (size_t) (e - l) : strlen(l);
        const char *c = (const char *) memchr(l, ':', n);
        if (c) {
            const char *k = l, *v = c + 1;
            size_t kn = (size_t) (c - l), vn = n - kn - 1;
            loft_eh_trim(cx, &k, &kn);
            loft_eh_trim(cx, &v, &vn);
            loft_push(cx, &lines, k, kn);
            loft_push_cstr(cx, &lines, ": ");
            loft_push(cx, &lines, v, vn);
            loft_push_cstr(cx, &lines, "\r\n");
        }
        l += n + (e ? 1 : 0);
    }
    loft_push(cx, &lines, "", 1);
    loft_http h;
    char err[1024];
    int ok = loft_http_open(cx, &h, method, url, lines.p, body, hops, err, sizeof err);
    free(lines.p);
    if (!ok) {
        loft_push_cstr(cx, out, err);
        return -1;
    }
    loft_text raw = { 0, 0, 0 };
    char buf[65536];
    long r;
    while ((r = loft_http_read(cx, &h, buf, sizeof buf)) > 0) loft_push(cx, &raw, buf, (size_t) r);
    int64_t status = h.status;
    loft_http_close(cx, &h);
    /* A body that is not UTF-8 reads as empty, as the Rust client's `into_string` gives up. */
    if (loft_utf8_valid(cx, (const unsigned char *) raw.p, raw.len)) loft_push(cx, out, raw.p, raw.len);
    free(raw.p);
    return status;
}

static void loft_eh_http_run(loft_cx *cx, loft_eh_req *q) {
    loft_text body = { 0, 0, 0 };
    int64_t status = loft_eh_http(cx, q->method, q->url, q->body, q->headers, &body, 5);
    loft_eh_park(cx, q->id, status, body.p, body.len);
    free(body.p);
    free(q->method);
    free(q->url);
    free(q->body);
    free(q->headers);
    loft_cx_end(cx);
    free(q);
}

#if defined(_WIN32)
static DWORD WINAPI loft_eh_http_worker(LPVOID arg) {
    loft_eh_req *q = (loft_eh_req *) arg;
    loft_eh_http_run(&q->cx, q);
    return 0;
}
#else
static void *loft_eh_http_worker(void *arg) {
    loft_eh_req *q = (loft_eh_req *) arg;
    loft_eh_http_run(&q->cx, q);
    return 0;
}
#endif
#endif

/* `http_fetch(method, url, body, headers) -> integer`: the request id at once; the completion a
 * kind-3 event (cid = the id, status = the HTTP status or negative, payload = the body). */
static int64_t loft_kernel_http_fetch(loft_cx *cx, loft_str method, loft_str url, loft_str body, loft_str headers) {
    int64_t id = loft_eh_http_next++;
#if defined(LOFT_SOCKETS) && defined(LOFT_EH_THREADS)
    loft_eh_req *q = (loft_eh_req *) malloc(sizeof *q);
    if (!q) { fputs("loft: out of memory\n", stderr); abort(); }
    /* The worker's context, made before its thread starts: it reaches no store, only texts. */
    loft_cx_fresh(&q->cx);
    q->id = id;
    q->method = loft_cstr_own(cx, method);
    q->url = loft_cstr_own(cx, url);
    q->body = loft_cstr_own(cx, body);
    q->headers = loft_cstr_own(cx, headers);
    /* Detached: the worker parks its completion and ends; nobody joins it. */
#if defined(_WIN32)
    HANDLE t = CreateThread(0, 0, loft_eh_http_worker, q, 0, 0);
    int started = t != 0;
    if (t) CloseHandle(t);
#else
    pthread_t t;
    pthread_attr_t at;
    pthread_attr_init(&at);
    pthread_attr_setdetachstate(&at, PTHREAD_CREATE_DETACHED);
    int started = pthread_create(&t, &at, loft_eh_http_worker, q) == 0;
    pthread_attr_destroy(&at);
#endif
    if (!started) {
        static const char why[] = "cannot start the request's worker thread";
        loft_eh_park(cx, id, -1, why, sizeof why - 1);
        free(q->method);
        free(q->url);
        free(q->body);
        free(q->headers);
        free(q);
    }
#elif defined(LOFT_BROWSER)
    int32_t h = loft_wbi_http_start(method.p, method.len, url.p, url.len, body.p, body.len, headers.p, headers.len);
    loft_eh_fetches = (loft_eh_fetch *) realloc(loft_eh_fetches, (loft_eh_nfetch + 1) * sizeof *loft_eh_fetches);
    if (!loft_eh_fetches) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_eh_fetches[loft_eh_nfetch].id = id;
    loft_eh_fetches[loft_eh_nfetch].by = loft_now_us(cx) + 30000000;
    loft_eh_fetches[loft_eh_nfetch++].h = h;
#else
    (void) method;
    (void) url;
    (void) body;
    (void) headers;
    static const char why[] = "http support not compiled in (this build has no threads)";
    loft_eh_park(cx, id, -2, why, sizeof why - 1);
#endif
    return id;
}
#endif
