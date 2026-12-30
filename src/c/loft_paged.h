/* ── An image read a page at a time (src/paged_reader.rs) ──────────────────────────────────
 * The working-set loaders read a store image by byte range (`@FR-S-Paged`): a page is read
 * from the file the first time a walk touches it, every address comes from the caller's key and
 * the bytes already read, and a byte past the end of the image reads as 0 — so a malformed
 * image answers "absent" and never faults.  Pages are 64 KiB unless `LOFT_PAGE_BYTES` names
 * another size, and every page read stays unless `LOFT_PAGE_CACHE_BYTES` caps what is held; then the
 * page used longest ago makes room (REMOTE_STORES.md § Paging).
 * The source is a local file, or an `http(s)://` image read by `Range` GETs
 * (`HttpRangeProvider`, through `loft_net.h`) in a unit that has the transport (`LOFT_NET`).
 * Each page read is one request of a whole page, counted as the Rust provider counts its fetches,
 * which `LOFT_LOADER_STATS` reports (`loft_pg_stats`). */

#define LOFT_PG_PAGE 65536u

#ifdef LOFT_NET
static long loft_net_range(loft_cx *cx, const char *url, uint64_t off, uint8_t *buf, size_t len, char *err, size_t cap);
/* Ranges of one URL, `want` bytes of each into its `buf`, asked for side by side (`loft_net.h`): where the
 * build has threads, for one after another gains nothing.  The answer is how often it was waited for. */
#if !defined(LOFT_BROWSER) && !defined(LOFT_NO_THREADS) && !defined(LOFT_STRICT)
#define LOFT_NET_TOGETHER 1
typedef struct { uint64_t off; uint8_t *buf; size_t want; } loft_net_part;
static uint64_t loft_net_parts(loft_cx *cx, const char *url, loft_net_part *part, uint64_t n);
#endif
static int loft_net_size(loft_cx *cx, const char *url, uint64_t *size, char *err, size_t cap);
#endif

/* Is `path` an image a paged load reads over HTTP (`PageSource::open`)? */
static int loft_pg_is_url(loft_cx *cx, const char *path) {
    return strncmp(path, "http://", 7) == 0 || strncmp(path, "https://", 8) == 0;
}

/* PagedReader::new: the page size `LOFT_PAGE_BYTES` names (a positive byte count, at most 1 GiB),
 * else the default. */
static uint64_t loft_pg_page_bytes(loft_cx *cx) {
    const char *v = getenv("LOFT_PAGE_BYTES");
    if (!v || !*v) return LOFT_PG_PAGE;
    char *end = 0;
    unsigned long long n = strtoull(v, &end, 10);
    return end && *end == 0 && v[0] != '-' && n > 0 && n <= (1ull << 30) ? (uint64_t) n : LOFT_PG_PAGE;
}

/* PagedReader::new: how many pages of `psize` bytes `LOFT_PAGE_CACHE_BYTES` leaves room for, one at
 * least; 0, no cap, where it is not a byte count. */
static uint64_t loft_pg_room(loft_cx *cx, uint64_t psize) {
    const char *v = getenv("LOFT_PAGE_CACHE_BYTES");
    if (!v || *v < '0' || *v > '9') return 0;
    char *end = 0;
    unsigned long long n = strtoull(v, &end, 10);
    if (*end) return 0;
    return n / psize ? (uint64_t) (n / psize) : 1;
}

typedef struct {
    FILE *f;
    char *url;                 /* the image's URL when it is read over HTTP, else 0 */
    uint64_t size;
    uint8_t **pages;           /* by page number, 0 until read */
    uint64_t npages;
    /* With a cap (`loft_pg_room`; 0 for none): the pages held, `nheld` of them in no order, and by
     * page number when each was used last, counted by `clock`. */
    uint64_t cap, nheld, clock, *held, *used;
    /* The tree a walk reads: the nodes it minted, and the fuel a walk spends — a child pointer
     * that cycles makes a corrupt image's walk end instead of spin (PagedTrie, PagedSpatial). */
    uint32_t nodes, fuel;
    /* The page size (`LOFT_PAGE_BYTES`, else LOFT_PG_PAGE), and what the source was asked for:
     * the pages read and their bytes (PageSource::requests, bytes_fetched), and how many times it was
     * waited for: requests made side by side are one wait (PageSource::round_trips). */
    uint64_t psize, requests, fetched, depth;
    /* With `LOFT_LOADER_STATS`: the bytes fetched once or more, `seen` by page number, and the reads
     * of each size, by its power of two: how many, and their bytes (PagedReader::reads). */
    uint64_t distinct, (*reads)[2];
    uint8_t *seen;
    /* The text key read last, and its record (PagedTrie::key_bytes); a walk holds one at a
     * time. */
    uint8_t *kbuf;
    size_t kcap, klen;
    uint32_t krec;
    /* PagedReader::trie_v1: the image's tries were written under placement token 1 — keys read
     * raw, no null slot — and are read as written. */
    int trie_v1;
    /* PagedReader::legacy_nul: the image predates sidecar version 3, so a text record holding
     * one NUL byte is the null text. */
    int legacy_nul;
    /* PagedReader::lost_nulls: the nulls of this image the program's types have no room for
     * (`loft_lost`), and the path a refusal names. */
    void *lost;
    char *path;
    /* The words the entry now copied has taken so far (PagedReader::take). */
    uint64_t taken;
} loft_pg;

#if !defined(LOFT_BROWSER)
/* `paged_reader::plain_http_remote_host`: whether `url` is plain `http://` to a host that is not
 * this machine (`localhost`, `127.*`, `[::1]`); the host's span in `*host` / `*n` when it is. */
static int loft_pg_plain_http_remote(const char *url, const char **host, size_t *n) {
    if (strncmp(url, "http://", 7) != 0) return 0;
    const char *a = url + 7, *end = a + strcspn(a, "/?#");
    for (const char *p = a; p < end; p++)
        if (*p == '@') a = p + 1;
    const char *h = a, *he;
    if (*h == '[') {
        h++;
        he = memchr(h, ']', (size_t) (end - h));
        if (!he) he = end;
    } else {
        he = memchr(h, ':', (size_t) (end - h));
        if (!he) he = end;
    }
    size_t len = (size_t) (he - h);
    if (len == 0) return 0;
    int localhost = len == 9;
    for (size_t i = 0; localhost && i < 9; i++)
        localhost = (h[i] | 0x20) == "localhost"[i];
    if (localhost || (len >= 4 && strncmp(h, "127.", 4) == 0) || (len == 3 && strncmp(h, "::1", 3) == 0))
        return 0;
    *host = h;
    *n = len;
    return 1;
}

/* A paged store trusts its server the way a mapped file trusts its filesystem (REMOTE_STORES.md
 * § Trust): the first plain-`http://` read of another machine in a run says so, once.  Not in a
 * page, whose own code came from that origin.  `@FR-C-Publish` for the once. */
static void loft_pg_note_plain_http(const char *url) {
    static int once = 0;
    const char *h;
    size_t n;
    if (loft_pg_plain_http_remote(url, &h, &n) && loft_once_begin(&once)) {
        fprintf(stderr, "loft: %.*s is read over plain http: anyone on the network path can change "
                        "what is read; serve it over https\n", (int) n, h);
        loft_once_end(&once);
    }
}
#else
static void loft_pg_note_plain_http(const char *url) { (void) url; }
#endif

/* PageSource::open: the image, refused when it does not begin with the store signature — 1, else
 * 0 with `err` saying why.  A URL is sized by its probe and its first four bytes range-read
 * (`HttpRangeProvider::open`). */
static int loft_pg_open(loft_cx *cx, loft_pg *r, const char *path, char *err, size_t cap) {
    memset(r, 0, sizeof *r);
    r->krec = UINT32_MAX;
    r->psize = loft_pg_page_bytes(cx);
    uint8_t head[4];
    uint32_t sig = 0;
    if (loft_pg_is_url(cx, path)) {
#ifdef LOFT_NET
        if (!loft_net_size(cx, path, &r->size, err, cap)) return 0;
        long got = loft_net_range(cx, path, 0, head, 4, err, cap);
        if (got < 0) return 0;
        if (got == 4) memcpy(&sig, head, 4);
        if (got != 4 || sig != LOFT_ST_SIGNATURE) {
            snprintf(err, cap, "%s does not begin with the store signature — it is reachable but is not a loft store image", path);
            return 0;
        }
        size_t n = strlen(path) + 1;
        r->url = (char *) malloc(n);
        if (!r->url) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(r->url, path, n);
#else
        snprintf(err, cap, "this build has no HTTP transport, so it cannot range-read %s", path);
        return 0;
#endif
    } else {
        r->f = fopen(path, "rb");
        if (!r->f) {
            int e = errno;
            snprintf(err, cap, "%s (os error %d)", strerror(e), e);
            return 0;
        }
        size_t got = fread(head, 1, 4, r->f);
        if (got == 4) memcpy(&sig, head, 4);
        if (got != 4 || sig != LOFT_ST_SIGNATURE) {
            snprintf(err, cap, "not a loft store image (the file does not begin with the store signature)");
            fclose(r->f);
            r->f = 0;
            return 0;
        }
        long end = fseek(r->f, 0, SEEK_END) == 0 ? ftell(r->f) : -1;
        r->size = end < 0 ? 0 : (uint64_t) end;
    }
    r->npages = (r->size + r->psize - 1) / r->psize;
    /* The page table holds a pointer per page: a size the server states whose table does not
     * fit this target's sizes (a 32-bit one) is refused, not cut to a table that the 64-bit
     * page numbers then index past. */
    if (r->npages > SIZE_MAX / sizeof(uint8_t *)) {
        snprintf(err, cap, "the store is larger than this build can address (%llu pages)",
                 (unsigned long long) r->npages);
        if (r->f) fclose(r->f);
        free(r->url);
        r->f = 0;
        r->url = 0;
        r->npages = 0;
        return 0;
    }
    r->pages = (uint8_t **) calloc(r->npages ? (size_t) r->npages : 1, sizeof(uint8_t *));
    if (!r->pages) { fputs("loft: out of memory\n", stderr); abort(); }
    r->cap = loft_pg_room(cx, r->psize);
    if (r->cap >= r->npages) r->cap = 0;   /* room for them all */
    if (getenv("LOFT_LOADER_STATS")) {
        r->reads = (uint64_t (*)[2]) calloc(32, sizeof *r->reads);
        r->seen = (uint8_t *) calloc(r->npages ? (size_t) r->npages : 1, 1);
        if (!r->reads || !r->seen) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    if (r->cap) {
        r->held = (uint64_t *) calloc((size_t) r->cap, sizeof(uint64_t));
        r->used = (uint64_t *) calloc((size_t) r->npages, sizeof(uint64_t));
        if (!r->held || !r->used) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    return 1;
}

static void loft_pg_close(loft_cx *cx, loft_pg *r) {
    for (uint64_t p = 0; p < r->npages; p++) free(r->pages[p]);
    free(r->pages);
    free(r->held);
    free(r->used);
    free(r->kbuf);
    free(r->reads);
    free(r->seen);
    free(r->url);
    free(r->path);
#ifdef LOFT_UPGRADE
    loft_lost_free(cx, (loft_lost *) r->lost);
#endif
    if (r->f) fclose(r->f);
    memset(r, 0, sizeof *r);
}

/* PagedReader::evict_to_capacity, before the read: the page used longest ago goes. */
static void loft_pg_make_room(loft_cx *cx, loft_pg *r) {
    if (r->nheld < r->cap) return;
    uint64_t at = 0;
    for (uint64_t i = 1; i < r->nheld; i++)
        if (r->used[r->held[i]] < r->used[r->held[at]]) at = i;
    free(r->pages[r->held[at]]);
    r->pages[r->held[at]] = 0;
    r->held[at] = r->held[--r->nheld];
}

/* The pages `p` up to `p + n` are resident: `b`, malloc'd and given away, holds their bytes. */
static void loft_pg_hold(loft_cx *cx, loft_pg *r, uint64_t p, uint64_t n, uint8_t *b) {
    if (r->seen)
        for (uint64_t i = 0; i < n; i++) if (!r->seen[p + i]) r->seen[p + i] = 1, r->distinct += r->psize;
    if (r->cap)
        for (uint64_t i = 0; i < n; i++) r->held[r->nheld++] = p + i, r->used[p + i] = ++r->clock;
    if (n == 1) {
        r->pages[p] = b;
        return;
    }
    for (uint64_t i = 0; i < n; i++) {
        uint8_t *page = (uint8_t *) malloc((size_t) r->psize);
        if (!page) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(page, b + i * r->psize, (size_t) r->psize);
        r->pages[p + i] = page;
    }
    free(b);
}

/* PagedReader::prefetch_run: the pages `p` up to `p + n`, none of them resident, by one request to
 * the source: over a network each is a round trip.  A short read leaves the tail as `calloc` made it:
 * zero, which is what a byte past the end reads as.  The count is READ (a `(void)` cast does not
 * satisfy glibc's `warn_unused_result` on `fread`).  A range read that fails reads as zeros too, as
 * the Rust provider's does. */
static void loft_pg_fetch(loft_cx *cx, loft_pg *r, uint64_t p, uint64_t n) {
    uint64_t off = p * r->psize, span = n * r->psize, want = r->size - off < span ? r->size - off : span;
    uint8_t *b = (uint8_t *) calloc((size_t) span, 1);
    if (!b) { fputs("loft: out of memory\n", stderr); abort(); }
    r->requests++;
    r->depth++;
    r->fetched += span;
    if (r->url) {
#ifdef LOFT_NET
        char err[1100];
        if (loft_net_range(cx, r->url, off, b, (size_t) want, err, sizeof err) < 0) memset(b, 0, (size_t) want);
#endif
    } else if (fseek(r->f, (long) off, SEEK_SET) == 0) {
        size_t got = fread(b, 1, (size_t) want, r->f);
        if (got < (size_t) want) memset(b + got, 0, (size_t) want - got);
    }
    loft_pg_hold(cx, r, p, n, b);
}

/* PagedReader::warm (loft#782): stretches of the image that will be read, and do not wait for one
 * another.  A walk finds them one at a time, and over a link each would be a round trip; those that
 * are absent are asked for side by side.  A file has nothing to gain, and is read when it is wanted.
 * Under a cap no more is fetched than there is room for: the walk would lose it before it read it. */
typedef struct { uint64_t off, len; } loft_pg_span;
typedef struct { loft_pg_span *p; size_t n, cap; } loft_pg_spans;

static void loft_pg_span_add(loft_cx *cx, loft_pg_spans *s, uint64_t off, uint64_t len) {
    if (s->n == s->cap) {
        s->cap = s->cap ? s->cap * 2 : 64;
        s->p = (loft_pg_span *) realloc(s->p, s->cap * sizeof *s->p);
        if (!s->p) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    s->p[s->n++] = (loft_pg_span) { off, len };
}

#ifdef LOFT_NET_TOGETHER
static int loft_pg_page_order(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *) a, y = *(const uint64_t *) b;
    return x < y ? -1 : x > y;
}
#endif

static void loft_pg_warm(loft_cx *cx, loft_pg *r, const loft_pg_spans *s) {
#ifdef LOFT_NET_TOGETHER
    if (!r->url || s->n == 0) return;
    uint64_t n = 0, room = 0;
    for (size_t i = 0; i < s->n; i++) room += s->p[i].len / r->psize + 2;
    uint64_t *want = (uint64_t *) malloc((size_t) room * sizeof *want);
    if (!want) { fputs("loft: out of memory\n", stderr); abort(); }
    for (size_t i = 0; i < s->n; i++) {
        if (s->p[i].len == 0) continue;
        uint64_t last = (s->p[i].off + s->p[i].len - 1) / r->psize;
        for (uint64_t p = s->p[i].off / r->psize; p <= last && p < r->npages; p++) if (!r->pages[p]) want[n++] = p;
    }
    qsort(want, (size_t) n, sizeof *want, loft_pg_page_order);
    uint64_t one = 0;
    for (uint64_t i = 0; i < n; i++) if (one == 0 || want[one - 1] != want[i]) want[one++] = want[i];
    n = one;
    if (r->cap && n > r->cap - r->nheld) n = r->cap - r->nheld;
    if (n > 0) {
        loft_net_part *part = (loft_net_part *) malloc((size_t) n * sizeof *part);
        if (!part) { fputs("loft: out of memory\n", stderr); abort(); }
        uint64_t k = 0;
        for (uint64_t i = 0, to; i < n; i = to, k++) {
            for (to = i + 1; to < n && want[to] == want[to - 1] + 1;) to++;
            uint64_t span = (to - i) * r->psize;
            part[k].off = want[i] * r->psize;
            part[k].want = (size_t) (r->size - part[k].off < span ? r->size - part[k].off : span);
            part[k].buf = (uint8_t *) calloc((size_t) span, 1);
            if (!part[k].buf) { fputs("loft: out of memory\n", stderr); abort(); }
            r->fetched += span;
        }
        r->requests += k;
        r->depth += loft_net_parts(cx, r->url, part, k);
        k = 0;
        for (uint64_t i = 0, to; i < n; i = to, k++) {
            for (to = i + 1; to < n && want[to] == want[to - 1] + 1;) to++;
            loft_pg_hold(cx, r, want[i], to - i, part[k].buf);
        }
        free(part);
    }
    free(want);
#endif
}

/* PagedReader::page: page `p` resident, read on a miss; 0 for a page past the end. */
static const uint8_t *loft_pg_page(loft_cx *cx, loft_pg *r, uint64_t p) {
    if (p >= r->npages) return 0;
    if (!r->pages[p]) {
        if (r->cap) loft_pg_make_room(cx, r);
        loft_pg_fetch(cx, r, p, 1);
    } else if (r->cap) r->used[p] = ++r->clock;
    return r->pages[p];
}

/* PagedReader::read_into: `len` bytes from byte `off`, zero past the end. */
static void loft_pg_read(loft_cx *cx, loft_pg *r, uint64_t off, void *buf, size_t len) {
    if (r->reads) {
        int k = 0;
        while (k < 31 && (len >> (k + 1)) != 0) k++;
        r->reads[k][0]++;
        r->reads[k][1] += len;
    }
    uint8_t *out = (uint8_t *) buf;
    size_t done = 0;
    /* A read of more than a page covers a run: each stretch of it that is absent is one request. */
    if (len > r->psize) {
        uint64_t p = off / r->psize, end = (off + len - 1) / r->psize + 1;
        if (end > r->npages) end = r->npages;
        while (p < end) {
            uint64_t from = p;
            /* Under a cap a run fills what room is left; the rest is read when it is wanted. */
            uint64_t stop = !r->cap || end - p < r->cap - r->nheld ? end : p + (r->cap - r->nheld);
            if (r->cap && r->nheld == r->cap) break;
            while (p < stop && !r->pages[p]) p++;
            if (p > from) loft_pg_fetch(cx, r, from, p - from);
            else p++;
        }
    }
    while (done < len) {
        uint64_t at = off + done;
        size_t in = (size_t) (at % r->psize), take = (size_t) (r->psize - in);
        if (take > len - done) take = len - done;
        const uint8_t *page = loft_pg_page(cx, r, at / r->psize);
        if (page) memcpy(out + done, page + in, take);
        else memset(out + done, 0, take);
        done += take;
    }
}

/* The typed reads at (record, byte), as the `Store` accessors read them. */
static uint32_t loft_pg_u32(loft_cx *cx, loft_pg *r, uint32_t rec, uint32_t fld) {
    uint32_t v;
    loft_pg_read(cx, r, (uint64_t) rec * 8 + fld, &v, 4);
    return v;
}

static int64_t loft_pg_i64(loft_cx *cx, loft_pg *r, uint32_t rec, uint32_t fld) {
    int64_t v;
    loft_pg_read(cx, r, (uint64_t) rec * 8 + fld, &v, 8);
    return v;
}

static uint16_t loft_pg_u16(loft_cx *cx, loft_pg *r, uint32_t rec, uint32_t fld) {
    uint16_t v;
    loft_pg_read(cx, r, (uint64_t) rec * 8 + fld, &v, 2);
    return v;
}

static uint8_t loft_pg_u8(loft_cx *cx, loft_pg *r, uint32_t rec, uint32_t fld) {
    uint8_t v;
    loft_pg_read(cx, r, (uint64_t) rec * 8 + fld, &v, 1);
    return v;
}

/* PagedReader::record_extent: the words of the record at `rec` when the image holds one there —
 * a positive size word, ending inside the image — else 0.  A size or a count read from the image
 * is trusted only as far as the record that holds it (loft#2177). */
static uint32_t loft_pg_record_extent(loft_cx *cx, loft_pg *r, uint32_t rec) {
    int32_t words = (int32_t) loft_pg_u32(cx, r, rec, 0);
    return rec != 0 && words > 0 && ((uint64_t) rec + (uint64_t) words) * 8 <= r->size ? (uint32_t) words : 0;
}

/* PagedReader::head: the same, with the length a text or a vector keeps beside it, in one read:
 * a load asks both of each record it copies (loft#783). */
static uint32_t loft_pg_head(loft_cx *cx, loft_pg *r, uint32_t rec, uint32_t *len) {
    int32_t w[2];
    loft_pg_read(cx, r, (uint64_t) rec * 8, w, 8);
    *len = (uint32_t) w[1];
    return rec != 0 && w[0] > 0 && ((uint64_t) rec + (uint64_t) w[0]) * 8 <= r->size ? (uint32_t) w[0] : 0;
}

/* paged_reader::field_value: an integer key or axis field, each width decoded by its own reader
 * with its `start` (`@FR-L-Narrow-Decode`, `@FR-S-Paged-Same`). */
static int64_t loft_pg_field_value(loft_cx *cx, loft_pg *r, uint32_t rec, uint32_t p, const loft_key *k) {
    int t = k->type < 0 ? -k->type : k->type;
    switch (t) {
    case 8:
        return (int32_t) loft_pg_u32(cx, r, rec, p);
    case 12:
        return loft_pg_u32(cx, r, rec, p);
    case 9: {
        uint16_t raw = loft_pg_u16(cx, r, rec, p);
        return raw == 0 ? (int64_t) INT32_MIN : (int64_t) raw + k->start - 1;
    }
    case 10:
        return (int64_t) loft_pg_u8(cx, r, rec, p) + k->start;
    case 11:
        return (int64_t) loft_pg_u16(cx, r, rec, p) + k->start;
    default:
        return loft_pg_i64(cx, r, rec, p);
    }
}

/* PagedReader::str_bytes: the bytes of the string record `srec` (its length @4, its bytes from
 * @8) into the key buffer; the null text for no record (`@FR-L-Null-Text`), and empty for one
 * whose length runs past it. */
static loft_str loft_pg_text_at(loft_cx *cx, loft_pg *r, uint32_t srec) {
    if (srec == 0) return loft_null_text(cx);
    uint32_t words = loft_pg_record_extent(cx, r, srec);
    size_t len = words == 0 ? 0 : loft_pg_u32(cx, r, srec, 4);
    if ((uint64_t) len + 8 > (uint64_t) words * 8) len = 0;
    if (len > r->kcap) {
        r->kbuf = (uint8_t *) realloc(r->kbuf, len);
        if (!r->kbuf) { fputs("loft: out of memory\n", stderr); abort(); }
        r->kcap = len;
    }
    if (len) loft_pg_read(cx, r, (uint64_t) srec * 8 + 8, r->kbuf, len);
    r->klen = len;
    if (r->legacy_nul && len == 1 && r->kbuf[0] == 0) return loft_null_text(cx);
    return loft_lit(cx, (const char *) r->kbuf, len);
}

/* PagedTrie::key_bytes: record `rec`'s text key, read once while the walk stays on it. */
static loft_str loft_pg_key_text(loft_cx *cx, loft_pg *r, uint32_t rec, const loft_key *k) {
    if (r->krec != rec) {
        (void) loft_pg_text_at(cx, r, loft_pg_u32(cx, r, rec, 8 + k->pos));
        r->krec = rec;
    }
    return loft_lit(cx, (const char *) r->kbuf, r->klen);
}

/* paged_reader::tree_at: the tree a collection slot names, and the nodes it minted — no more than
 * its record holds, so a walk's fuel is bounded by the bytes it reads; 0 for none. */
static uint32_t loft_pg_tree(loft_cx *cx, loft_pg *r, uint32_t root_rec, uint32_t root_pos) {
    uint32_t t = loft_pg_u32(cx, r, root_rec, root_pos), words = loft_pg_record_extent(cx, r, t), cap;
    r->krec = UINT32_MAX;
    r->nodes = 0;
    if (words == 0) return 0;
    r->nodes = loft_pg_u32(cx, r, t, LOFT_RX_NODES);
    cap = loft_rx_cap_for_words(cx, words);
    if (r->nodes > cap) r->nodes = cap;
    return t;
}

/* `walk_begin`, and the guard on every child read (PagedTrie::child): no fuel left, or a node
 * the tree never minted, reads as the empty child. */
static void loft_pg_walk_begin(loft_cx *cx, loft_pg *r) { r->fuel = r->nodes > UINT32_MAX - 4 ? UINT32_MAX : r->nodes + 4; }

static int loft_pg_child_ok(loft_cx *cx, loft_pg *r, uint32_t n) {
    if (r->fuel == 0 || n == 0 || n > r->nodes) return 0;
    r->fuel--;
    return 1;
}

/* The walks over a paged image (loft_radix_walk.h, pasted next). */
#define LOFT_RXS loft_pg
#define LOFT_RXF(name) loft_prx_##name
#define LOFT_RX_RD(s, r, o) loft_pg_u32(cx, s, r, o)
#define LOFT_RX_BEGIN(s) loft_pg_walk_begin(cx, s)
#define LOFT_RX_GUARD(s, n) loft_pg_child_ok(cx, s, n)
#define LOFT_RX_KEYI(s, r, k) loft_pg_field_value(cx, s, r, 8 + (k)->pos, k)
#define LOFT_RX_KEYT(s, r, k) loft_pg_key_text(cx, s, r, k)
#define LOFT_RX_ESC(s) (!(s)->trie_v1)
