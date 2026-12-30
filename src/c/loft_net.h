/* ── Loads over a URL (`store_load_url`, `store_load_url_trusted`, a paged load of an `http(s)://`
 * image) ───────────────────────────────────────────────────────────────────────────────────────
 * `net::fetch_bytes`, `fetch_range` and `fetch_size` for a C build: a `file://` URL is read from
 * the filesystem, an `http://` or `https://` one goes through the runtime's HTTP client
 * (`loft_https.h`: a socket of `loft_sock.h`, TLS over it for https).  `integrity::verify_sha256` pins an
 * image's bytes.  Pasted only into a unit that loads over a URL or pages an image (`LOFT_NET`). */
#ifdef LOFT_NET

/* A fetched body, malloc'd; on failure `err` says why. */
typedef struct { uint8_t *p; size_t n; } loft_bytes;

/* Set by `loft_fetch` when the host answered that it has no such file (403, 404, 410, a
 * `file://` path that cannot be read) — `net::Miss::Absent` — rather than the request failing. */

static void loft_bytes_push(loft_cx *cx, loft_bytes *b, size_t *cap, const uint8_t *p, size_t n) {
    if (b->n + n > *cap) {
        size_t c = *cap ? *cap : 4096;
        while (c < b->n + n) c *= 2;
        b->p = (uint8_t *) realloc(b->p, c);
        if (!b->p) { fputs("loft: out of memory\n", stderr); abort(); }
        *cap = c;
    }
    memcpy(b->p + b->n, p, n);
    b->n += n;
}

static int loft_fetch_file(loft_cx *cx, const char *path, loft_bytes *out, char *err, size_t cap) {
    FILE *f = fopen(path, "rb");
    if (!f) {
        int e = errno;
        cx->fetch_absent = 1;
        snprintf(err, cap, "file:// read error for %s: %s (os error %d)", path, strerror(e), e);
        return 0;
    }
    size_t got, bc = 0;
    uint8_t buf[65536];
    while ((got = fread(buf, 1, sizeof buf, f)) > 0) loft_bytes_push(cx, out, &bc, buf, got);
    fclose(f);
    return 1;
}

#ifdef LOFT_SOCKETS
/* One GET of `http[s]://host[:port]/path`: the 2xx body, a chunked one decoded. */
static int loft_fetch_http(loft_cx *cx, const char *url, loft_bytes *out, char *err, size_t cap) {
    loft_http h;
    char why[1024];
    /* 502, 503 and 504 are the host saying "not now", so it is asked again after a short pause,
     * three times in all.  Only those: any other status speaks for the file, and a host that does
     * not answer at all fails at once. */
    static const int pause_ms[] = { 1000, 4000 };
    for (int asked = 0;; asked++) {
        if (!loft_http_open(cx, &h, "GET", url, "", "", 5, why, sizeof why)) {
            snprintf(err, cap, "HTTP error: %s", why);
            return 0;
        }
        if (h.status < 502 || h.status > 504 || asked == 2) break;
        loft_http_close(cx, &h);
        loft_sock_nap(cx, pause_ms[asked]);
    }
    if (h.status < 200 || h.status >= 300) {
        snprintf(err, cap, "HTTP error: %s: status code %d", url, (int) h.status);
        cx->fetch_absent = h.status == 403 || h.status == 404 || h.status == 410;
        loft_http_close(cx, &h);
        return 0;
    }
    size_t oc = 0;
    uint8_t buf[65536];
    long got;
    /* A body past the ceiling is refused, not cut short: half a file reads as a whole one. */
    uint64_t most = loft_max_body(cx);
    int over = 0;
    while (!over && (got = loft_http_read(cx, &h, buf, sizeof buf)) > 0) {
        over = most && (uint64_t) out->n + (uint64_t) got > most;
        if (!over) loft_bytes_push(cx, out, &oc, buf, (size_t) got);
    }
    loft_http_close(cx, &h);
    if (over || got < 0) {
        free(out->p);
        out->p = 0;
        out->n = 0;
        if (over) {
            char limit[32];
            loft_heap_human(cx, limit, most);
            snprintf(err, cap,
                     "response is larger than the %s download ceiling \xe2\x80\x94 refusing it rather than handing back a "
                     "truncated file; raise the ceiling with LOFT_MAX_DOWNLOAD=<size> (e.g. 1G, or 0 for no ceiling)",
                     limit);
        } else {
            snprintf(err, cap, "HTTP error: %s: the connection ended inside the body", url);
        }
        return 0;
    }
    return 1;
}
#endif

#if defined(LOFT_BROWSER)
/* A page fetches through its host (`net::fetch_bytes` / `fetch_range` on the browser target): the
 * `loft_host_http_get` and `loft_host_http_range` imports suspend the program (asyncify) while
 * the page's `fetch()` runs and answer the byte count, `(size_t) -1` for any failure; the bytes
 * are then copied out by `loft_host_http_get_copy`.  `loft_host_http_range_total` is the size
 * the last range response named, or negative. */
__attribute__((import_module("loft_io"), import_name("loft_host_http_get"))) size_t
loft_io_http_get(const char *url, size_t n);
__attribute__((import_module("loft_io"), import_name("loft_host_http_get_copy"))) void
loft_io_http_copy(uint8_t *p);
__attribute__((import_module("loft_io"), import_name("loft_host_http_range"))) size_t
loft_io_http_range(const char *url, size_t n, loft_fword off, loft_fword len);
__attribute__((import_module("loft_io"), import_name("loft_host_http_range_total"))) loft_fword
loft_io_http_range_total(void);

/* The host's answer of `n` bytes, malloc'd. */
static uint8_t *loft_page_bytes(loft_cx *cx, size_t n) {
    uint8_t *p = (uint8_t *) malloc(n ? n : 1);
    if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_io_http_copy(p);
    return p;
}

/* `fetch_bytes` / `fetch_beside`: the page cannot tell a missing file from a failed request, so
 * every failure reads as "not there" (`fetch_absent`). */
static int loft_fetch_page(loft_cx *cx, const char *url, loft_bytes *out, char *err, size_t cap) {
    size_t n = loft_io_http_get(url, strlen(url));
    if (n == (size_t) -1) {
        cx->fetch_absent = 1;
        snprintf(err, cap, "browser fetch failed for %s", url);
        return 0;
    }
    out->p = loft_page_bytes(cx, n);
    out->n = n;
    return 1;
}
#endif

/* `net::fetch_range`: up to `len` bytes of `url` from byte `off`, by a `Range` GET; a server that
 * ignores the range answers the whole file, which is read through to `off` — right, only slow.
 * The count (short at the end of the file), else -1 with `err` saying why. */
static long loft_net_range(loft_cx *cx, const char *url, uint64_t off, uint8_t *buf, size_t len, char *err, size_t cap) {
    if (len == 0) return 0;
#if defined(LOFT_BROWSER)
    size_t n = loft_io_http_range(url, strlen(url), (loft_fword) off, (loft_fword) len);
    if (n == (size_t) -1) {
        snprintf(err, cap, "browser range fetch failed for %s", url);
        return -1;
    }
    uint8_t *got = loft_page_bytes(cx, n);
    if (n > len) n = len;
    memcpy(buf, got, n);
    free(got);
    return (long) n;
#elif defined(LOFT_SOCKETS)
    char range[96], why[1024];
    snprintf(range, sizeof range, "Range: bytes=%llu-%llu\r\n", (unsigned long long) off,
             (unsigned long long) (off + len - 1));
    loft_http h;
    if (!loft_http_open(cx, &h, "GET", url, range, "", 5, why, sizeof why)) {
        snprintf(err, cap, "HTTP error: %s", why);
        return -1;
    }
    if (h.status < 200 || h.status >= 400) {
        snprintf(err, cap, "HTTP error: %s: status code %d", url, (int) h.status);
        loft_http_close(cx, &h);
        return -1;
    }
    long r = 1;
    for (uint64_t skip = h.status == 206 ? 0 : off; skip > 0 && r > 0; skip -= (uint64_t) r) {
        uint8_t sink[65536];
        r = loft_http_read(cx, &h, sink, skip < sizeof sink ? (size_t) skip : sizeof sink);
    }
    size_t got = 0;
    while (r > 0 && got < len && (r = loft_http_read(cx, &h, buf + got, len - got)) > 0) got += (size_t) r;
    loft_http_close(cx, &h);
    if (r < 0) {
        snprintf(err, cap, "HTTP error: %s: the connection ended inside the body", url);
        return -1;
    }
    return (long) got;
#else
    (void) off;
    (void) buf;
    snprintf(err, cap, "this build has no HTTP transport, so it cannot range-read %s — a store it carries pages "
             "through the host filesystem instead", url);
    return -1;
#endif
}

/* Ranges of one URL, `want` bytes of each into its `buf`: asked for side by side, so that over a link
 * they cost about what one costs (loft#782).  Each worker has a context of its own and reaches no store.
 * A range that fails reads as zeros.  The answer is how many round trips it took. */
#ifdef LOFT_NET_TOGETHER
#define LOFT_NET_SIDE 64 /* at most this many at a time */
#if !defined(_WIN32)
#include <pthread.h>
#endif
static void loft_cx_end(loft_cx *cx);
typedef struct { loft_cx cx; const char *url; loft_net_part part; } loft_net_job;

static void loft_net_job_run(loft_cx *cx, loft_net_job *j) {
    char err[1100];
    if (loft_net_range(cx, j->url, j->part.off, j->part.buf, j->part.want, err, sizeof err) < 0)
        memset(j->part.buf, 0, j->part.want);
}
#if defined(_WIN32)
static DWORD WINAPI loft_net_worker(LPVOID arg) {
    loft_net_job_run(&((loft_net_job *) arg)->cx, (loft_net_job *) arg);
    return 0;
}
#else
static void *loft_net_worker(void *arg) {
    loft_net_job_run(&((loft_net_job *) arg)->cx, (loft_net_job *) arg);
    return 0;
}
#endif

static uint64_t loft_net_parts(loft_cx *cx, const char *url, loft_net_part *part, uint64_t n) {
    uint64_t trips = 0;
    for (uint64_t from = 0; from < n; from += LOFT_NET_SIDE, trips++) {
        uint64_t many = n - from < LOFT_NET_SIDE ? n - from : LOFT_NET_SIDE;
        /* The last of them is this thread's own. */
        loft_net_job *job = (loft_net_job *) malloc((size_t) many * sizeof *job);
#if defined(_WIN32)
        HANDLE id[LOFT_NET_SIDE];
#else
        pthread_t id[LOFT_NET_SIDE];
#endif
        int on[LOFT_NET_SIDE];
        if (!job) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint64_t i = 0; i < many; i++) {
            loft_cx_fresh(&job[i].cx);
            job[i].url = url;
            job[i].part = part[from + i];
            on[i] = 0;
            if (i + 1 < many) {
#if defined(_WIN32)
                id[i] = CreateThread(0, 0, loft_net_worker, &job[i], 0, 0);
                on[i] = id[i] != 0;
#else
                on[i] = pthread_create(&id[i], 0, loft_net_worker, &job[i]) == 0;
#endif
            }
        }
        for (uint64_t i = many; i-- > 0;) if (!on[i]) loft_net_job_run(cx, &job[i]);
        for (uint64_t i = 0; i < many; i++) {
            if (on[i]) {
#if defined(_WIN32)
                WaitForSingleObject(id[i], INFINITE);
                CloseHandle(id[i]);
#else
                pthread_join(id[i], 0);
#endif
            }
            loft_cx_end(&job[i].cx);
        }
        free(job);
    }
    return trips;
}
#endif

/* `net::fetch_size`: the byte length of `url` by a `Range: bytes=0-0` probe — the total of its
 * `Content-Range`, else its `Content-Length`; 1, else 0 with `err` saying why.  The body is not
 * read, so a server that ignores the range does not send the file for nothing. */
static int loft_net_size(loft_cx *cx, const char *url, uint64_t *size, char *err, size_t cap) {
#if defined(LOFT_BROWSER)
    /* The total is what the probe's response named, so the probe runs first. */
    uint8_t one;
    if (loft_net_range(cx, url, 0, &one, 1, err, cap) < 0) return 0;
    loft_fword total = loft_io_http_range_total();
    if (total < 0) {
        snprintf(err, cap, "remote store: could not determine size of %s", url);
        return 0;
    }
    *size = (uint64_t) total;
    return 1;
#elif defined(LOFT_SOCKETS)
    char why[1024];
    loft_http h;
    if (!loft_http_open(cx, &h, "GET", url, "Range: bytes=0-0\r\n", "", 5, why, sizeof why)) {
        snprintf(err, cap, "HTTP error: %s", why);
        return 0;
    }
    if (h.status < 200 || h.status >= 400) {
        snprintf(err, cap, "HTTP error: %s: status code %d", url, (int) h.status);
        loft_http_close(cx, &h);
        return 0;
    }
    const char *v;
    size_t vn;
    int64_t n = -1;
    if (loft_http_header(cx, &h.head, "content-range", &v, &vn)) {
        const char *slash = v + vn;
        while (slash > v && slash[-1] != '/') slash--;
        const char *t = slash, *e = v + vn;
        while (t < e && isspace((unsigned char) *t)) t++;
        if (slash == v || !loft_http_number(cx, t, (size_t) (e - t), &n)) n = -1;
    }
    if (n < 0 && loft_http_header(cx, &h.head, "content-length", &v, &vn) && !loft_http_number(cx, v, vn, &n)) n = -1;
    loft_http_close(cx, &h);
    if (n < 0) {
        snprintf(err, cap, "remote store: could not determine size of %s", url);
        return 0;
    }
    *size = (uint64_t) n;
    return 1;
#else
    (void) size;
    snprintf(err, cap, "this build has no HTTP transport, so it cannot size %s", url);
    return 0;
#endif
}

/* `net::fetch_bytes`: the bytes at `url`, 1; else 0 with `err` saying why. */
static int loft_fetch(loft_cx *cx, const char *url, loft_bytes *out, char *err, size_t cap) {
    out->p = 0;
    out->n = 0;
    cx->fetch_absent = 0;
#if defined(LOFT_BROWSER)
    /* Every URL a page loads is its host's to fetch. */
    return loft_fetch_page(cx, url, out, err, cap);
#endif
    if (strncmp(url, "file://", 7) == 0) return loft_fetch_file(cx, url + 7, out, err, cap);
#ifdef LOFT_SOCKETS
    if (strncmp(url, "http://", 7) == 0 || strncmp(url, "https://", 8) == 0) return loft_fetch_http(cx, url, out, err, cap);
#endif
    snprintf(err, cap, "this build has no HTTP transport, so it cannot fetch %s — a store it carries reads with "
             "`store_load`, which needs no network", url);
    return 0;
}

/* The layout gate of an image at `u` (`check_sidecar` over HTTP): `<u>.dschema` fetched and
 * classified.  A host's own "not there" (`cx->fetch_absent`) refuses it as a bare image, a request
 * that failed refuses naming why; `recorded` gets the sidecar's slot.  1 when it may be read. */
/* The sidecar text a URL gate kept for a converting load (gate 3). */

static int loft_net_gate_pinned(loft_cx *cx, const char *u, const loft_sidecar *sc, const char *who, long *recorded, int convert,
                                const char *schema_sha);
static int loft_net_gate(loft_cx *cx, const char *u, const loft_sidecar *sc, const char *who, long *recorded, int convert) {
    return loft_net_gate_pinned(cx, u, sc, who, recorded, convert, 0);
}

/* `loft_net_gate` with the sidecar held to `schema_sha` (lowercase or uppercase hex) when one is
 * given: the layout file decides how the pinned image is read, so a missing or different one
 * refuses the load (`url_layout_gate`'s pin). */
static int loft_net_gate_pinned(loft_cx *cx, const char *u, const loft_sidecar *sc, const char *who, long *recorded, int convert,
                                const char *schema_sha) {
    char err[1024];
    loft_bytes b;
    size_t ulen = strlen(u);
    char *side = (char *) malloc(ulen + 9);
    if (!side) { fputs("loft: out of memory\n", stderr); abort(); }
    snprintf(side, ulen + 9, "%s.dschema", u);
    int got = loft_fetch(cx, side, &b, err, sizeof err);
    free(side);
    if (!got && !cx->fetch_absent) {
        /* The request failed: nothing is known about the sidecar. */
        char why[1200];
        snprintf(why, sizeof why, "its layout sidecar (`.dschema`) could not be fetched: %s", err);
        loft_gate_refuse(cx, who, u, why);
        return 0;
    }
    if (!got) {
        loft_gate_refuse(cx, who, u, schema_sha && *schema_sha
                                     ? "its layout sidecar (`.dschema`) is pinned and could not be fetched"
                                     : "it has no layout sidecar (`.dschema`) beside it, so nothing records the layout "
                                       "its records were written with; write it with store_persist_copy, which writes both");
        return 0;
    }
    if (schema_sha && *schema_sha && !loft_sha256_matches(cx, b.p, b.n, schema_sha)) {
        char hex[65], why[256];
        loft_sha256_hex(cx, b.p, b.n, hex);
        snprintf(why, sizeof why, "its layout sidecar (`.dschema`) does not match the pin: expected `%.64s`, got `%s`",
                 schema_sha, hex);
        loft_gate_refuse(cx, who, u, why);
        free(b.p);
        return 0;
    }
    char *text = (char *) realloc(b.p, b.n + 1);
    if (!text) { fputs("loft: out of memory\n", stderr); abort(); }
    text[b.n] = 0;
    if (recorded) *recorded = loft_sidecar_slot(cx, text);
    /* A layout the load converts (3) needs the text the gate consumes: a copy is kept for it
     * (`url_layout_gate`'s `Ok(Some(sidecar))`), so the sidecar is fetched once. */
    char *copy = convert ? loft_up_dup_text(cx, text) : 0;
    int verdict = loft_image_gate_text(cx, u, text, sc, who, convert);
    free(cx->net_gate_kept);
    cx->net_gate_kept = verdict == 3 ? copy : 0;
    if (verdict != 3) free(copy);
    return verdict;
}

/* `load_url_verified` (with `sha`) and `load_url`: the image's layout gated by `<url>.dschema`
 * — a typed store refuses an image whose sidecar cannot be fetched, as a bare file — then the
 * bytes fetched, pinned by their SHA-256 when one is given, and adopted structurally validated
 * (`Store::from_bytes`). */
static int loft_image_load_url(loft_cx *cx, loft_ref r, loft_str url, const char *sha, const char *schema_sha,
                               const loft_sidecar *sc) {
    const char *who = sha ? "store_load_url" : "store_load_url_trusted";
    if (r.store_nr == 0xFFFF || r.store_nr >= cx->nstores) return 0;
    char *u = loft_cstr_own(cx, url);
    char err[1024];
    loft_bytes b;
    long recorded = -1;
    cx->gate_trie_v1 = 0;
    int gate = sc && LOFT_KNOWN(cx->stores[r.store_nr]) == sc->tp ? loft_net_gate_pinned(cx, u, sc, who, &recorded, 1, schema_sha) : 1;
    if (gate == 0) {
        free(u);
        return 0;
    }
    int trie_v1 = cx->gate_trie_v1;
    int legacy_nul = cx->gate_legacy_nul;
    cx->gate_trie_v1 = 0;
    cx->gate_legacy_nul = 0;
    if (!loft_fetch(cx, u, &b, err, sizeof err)) {
        fprintf(stderr, sha ? "store loader: refusing %s — fetch failed: %s\n" : "store loader: %s — fetch failed: %s\n", u, err);
        free(u);
        return 0;
    }
    if (sha) {
        char hex[65];
        /* The pin is the fetched image's own, checked before anything is converted. */
        loft_sha256_hex(cx, b.p, b.n, hex);
        if (!loft_sha256_matches(cx, b.p, b.n, sha)) {
            fprintf(stderr, "store loader: refusing %s — sha256 mismatch: expected `%s`, got `%s`\n", u, sha, hex);
            free(b.p);
            free(u);
            return 0;
        }
    }
#ifdef LOFT_UPGRADE
    if (gate == 3) {
        /* An image of another layout converted in memory, as `store_load` converts a file. */
        char *text = cx->net_gate_kept;
        cx->net_gate_kept = 0;
        loft_ub why = { 0, 0, 0 };
        int ok = loft_up_load(cx, r, sc, text, b.p, b.n, u, &why);
        if (!ok)
            fprintf(stderr, "%s: refusing %s \xe2\x80\x94 it was written with a different layout, and it cannot be converted to this program's: %s.\n",
                    who, u, loft_ub_str(cx, &why));
        loft_ub_free(cx, &why);
        free(text);
        free(u);
        return ok;
    }
#else
    /* No converter in this unit: an image of another layout is never read raw. */
    if (gate == 3) {
        free(b.p);
        free(u);
        return 0;
    }
#endif
    int ok = loft_image_adopt(cx, r, b.p, b.n, sc, recorded, u, who);
    if (ok) cx->stores[r.store_nr].legacy_nul = (uint8_t) legacy_nul;
    free(u);
    if (ok && trie_v1) loft_trie_refile(cx, sc->types, sc->tp, r.store_nr);
    if (ok && gate == 2) loft_rekey_image(cx, sc, r);
    return ok;
}

static uint8_t loft_store_load_url(loft_cx *cx, loft_ref r, loft_str url, loft_str sha, loft_str schema_sha, const loft_sidecar *sc) {
    char *s = loft_cstr_own(cx, sha);
    char *ss = loft_cstr_own(cx, schema_sha);
    int ok = loft_image_load_url(cx, r, url, s, ss, sc);
    free(s);
    free(ss);
    return (uint8_t) ok;
}

static uint8_t loft_store_load_url_trusted(loft_cx *cx, loft_ref r, loft_str url, const loft_sidecar *sc) {
    return (uint8_t) loft_image_load_url(cx, r, url, 0, 0, sc);
}

#endif
