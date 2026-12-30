/* ── The runtime logger (logger.rs) ──────────────────────────────────────────────────────
 * log_info / log_warn / log_error / log_fatal write `<utc> <SEV>  <file>:<line>  <message>`
 * records to the log file as the interpreter's `Logger` does: the config is `LOFT_LOG_CONF`,
 * else `.loft/log.conf` beside the program, else `log.conf` beside it (`resolve_config_path`);
 * without one the records at warning and above go to `.loft/log.txt` beside the program.  The
 * level filter with its `[levels]` overrides, the per-site rate limit and its suppression line,
 * daily and size rotation, and the five-second reload of a changed config are `Logger`'s.  The
 * file is opened at the first record that passes the filter, where the interpreter opens it at
 * start (an empty `.loft/log.txt` beside a program that never logs is the one difference).
 * `production = true` makes a failed assert or a panic a logged record the program continues
 * past (`runtime_error::production_logged`, @C66), and the run then exits 1. */

#define LOFT_SEV_INFO 0
#define LOFT_SEV_WARN 1
#define LOFT_SEV_ERROR 2
#define LOFT_SEV_FATAL 3

typedef struct { char *key; int sev; } loft_log_level;

/* How long a site's count holds (LOGGER.md § Rate Limiting). */
#ifndef LOFT_LOG_WINDOW_US
#define LOFT_LOG_WINDOW_US 60000000
#endif

/* What one site logged in its window: `count` records written, `before` of them the starter's
 * when this context started, `suppressed` held back; `sev` the last record's. */
typedef struct loft_log_rate {
    char *file; /* 0 for a free slot */
    uint64_t hash;
    loft_word line, window_us;
    uint32_t count, before, suppressed;
    int sev;
} loft_log_rate;

/* The settings of one reading of the config: complete before any thread sees them, and never
 * changed.  A changed config is a new value; the earlier ones stay, one per edit of the file. */
typedef struct loft_log_conf {
    char *path;
    loft_word mtime;
    int level, production, daily;
    uint64_t max_size;
    uint32_t max_files, rate;
    loft_log_level *levels;
    size_t nlevels;
    struct loft_log_conf *earlier;
} loft_log_conf;

/* The program's half of the logger, without a lock: `file` and `base` are set once, before
 * `ready`; `conf` is the settings in force; the rest are words read and written through
 * `LOFT_PUB_*` (`@FR-C-Publish`).  What a context counts and the handle it writes through are its
 * own (`cx->log_counts`, `cx->log_f`).
 *
 * Each context opens the log for appending when it writes its first record, and a record is one
 * write, so records of two threads never mix.  A rotation renames the file and raises `gen`; a
 * context opens the log again when it sees a generation its handle is not of. */
LOFT_STATE struct {
    int ready;
    char *file, *base;
    loft_log_conf *conf;
    loft_word checked_us;
    int sized;      /* `size` and `ymd` were taken from the log file (`loft_log_sized`) */
    uint64_t size;  /* bytes in the log */
    uint32_t ymd;   /* the day the log is of */
    int turning;    /* one thread rotates, the others go on writing through what they have */
    uint64_t gen;
    int torn;       /* the last write stopped in the middle of a record */
} loft_lg;

static char *loft_log_dup(loft_cx *cx, const char *s, size_t n) {
    char *d = (char *) malloc(n + 1);
    if (!d) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(d, s, n);
    d[n] = 0;
    return d;
}

static char *loft_log_join(loft_cx *cx, const char *dir, const char *rel) {
    size_t a = strlen(dir), b = strlen(rel);
    char *p = (char *) malloc(a + b + 2);
    if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(p, dir, a);
    if (a && dir[a - 1] != '/' && dir[a - 1] != '\\') p[a++] = '/';
    memcpy(p + a, rel, b + 1);
    return p;
}

static int loft_log_absolute(loft_cx *cx, const char *p) {
    return p[0] == '/' || p[0] == '\\' || (p[0] && p[1] == ':');
}

static int loft_log_exists(loft_cx *cx, const char *p) {
    FILE *f = loft_fopen(p, "rb");
    if (f) fclose(f);
    return f != 0;
}

/* The directory part of `p`, "." when it has none. */
static char *loft_log_dirname(loft_cx *cx, const char *p) {
    const char *s = strrchr(p, '/');
#if defined(_WIN32)
    const char *b = strrchr(p, '\\');
    if (b && (!s || b > s)) s = b;
#endif
    return s ? loft_log_dup(cx, p, s == p ? 1 : (size_t) (s - p)) : loft_log_dup(cx, ".", 1);
}

static loft_word loft_log_mtime(loft_cx *cx, const char *p) {
#if defined(LOFT_POSIX)
    struct stat st;
    return p && stat(p, &st) == 0 ? (loft_word) LOFT_ST_MTIME_NS(st) : -1;
#elif defined(_WIN32)
    /* Whole seconds, so the length tells two edits within one apart. */
    struct _stat64 st;
    return p && loft_wstat64(p, &st) == 0 ? (loft_word) st.st_mtime * 1000000000 + (loft_word) (st.st_size % 1000000000) : -1;
#else
    return p && loft_log_exists(cx, p) ? 0 : -1;
#endif
}

static int loft_log_sev(loft_cx *cx, const char *v, size_t n) {
    char low[8];
    size_t i;
    if (n >= sizeof low) return -1;
    for (i = 0; i < n; i++) low[i] = (char) (v[i] >= 'A' && v[i] <= 'Z' ? v[i] + 32 : v[i]);
    low[n] = 0;
    if (!strcmp(low, "info")) return LOFT_SEV_INFO;
    if (!strcmp(low, "warn") || !strcmp(low, "warning")) return LOFT_SEV_WARN;
    if (!strcmp(low, "error")) return LOFT_SEV_ERROR;
    if (!strcmp(low, "fatal")) return LOFT_SEV_FATAL;
    return -1;
}

static int loft_log_true(loft_cx *cx, const char *v, size_t n) {
    return (n == 1 && v[0] == '1') ||
           (n == 4 && (v[0] | 32) == 't' && (v[1] | 32) == 'r' && (v[2] | 32) == 'u' && (v[3] | 32) == 'e');
}

static uint64_t loft_log_uint(loft_cx *cx, const char *v, size_t n, int *ok) {
    uint64_t r = 0;
    size_t i;
    *ok = n > 0;
    for (i = 0; i < n; i++) {
        if (v[i] < '0' || v[i] > '9' || r > UINT64_MAX / 10 - 9) { *ok = 0; return 0; }
        r = r * 10 + (uint64_t) (v[i] - '0');
    }
    return r;
}

static void loft_log_trim(loft_cx *cx, const char **s, size_t *n) {
    while (*n && ((*s)[0] == ' ' || (*s)[0] == '\t' || (*s)[0] == '\r')) { (*s)++; (*n)--; }
    while (*n && ((*s)[*n - 1] == ' ' || (*s)[*n - 1] == '\t' || (*s)[*n - 1] == '\r')) (*n)--;
}

static void loft_log_unquote(loft_cx *cx, const char **s, size_t *n) {
    while (*n && (*s)[0] == '"') { (*s)++; (*n)--; }
    while (*n && (*s)[*n - 1] == '"') (*n)--;
}

/* The defaults of `RuntimeLogConfig`, then `parse_config_str` over `text`: `[log] file / level /
 * production`, `[rotation] max_size_mb / daily / max_files`, `[rate_limit] per_site`,
 * `[levels] <file or dir/> = <level>`.  A relative `file` is the config's directory's. */
static loft_log_conf *loft_log_configure(loft_cx *cx, const char *text, const char *conf_dir) {
    loft_log_conf *cf = (loft_log_conf *) calloc(1, sizeof *cf);
    char section[32] = "";
    const char *line = text;
    if (!cf) { fputs("loft: out of memory\n", stderr); abort(); }
    cf->level = LOFT_SEV_WARN;
    cf->production = 0;
    cf->max_size = (uint64_t) 500 * 1024 * 1024;
    cf->daily = 1;
    cf->max_files = 10;
    cf->rate = 5;
    while (line && *line) {
        const char *end = strchr(line, '\n'), *eq;
        size_t n = end ? (size_t) (end - line) : strlen(line);
        const char *l = line;
        loft_log_trim(cx, &l, &n);
        line = end ? end + 1 : 0;
        if (!n || l[0] == '#') continue;
        if (l[0] == '[' && l[n - 1] == ']') {
            const char *sec = l + 1;
            size_t sn = n - 2;
            loft_log_trim(cx, &sec, &sn);
            if (sn >= sizeof section) sn = sizeof section - 1;
            memcpy(section, sec, sn);
            section[sn] = 0;
            continue;
        }
        eq = (const char *) memchr(l, '=', n);
        if (eq) {
            const char *k = l, *v = eq + 1;
            size_t kn = (size_t) (eq - l), vn = n - kn - 1;
            int ok;
            uint64_t u;
            loft_log_trim(cx, &k, &kn);
            loft_log_unquote(cx, &k, &kn);
            loft_log_trim(cx, &v, &vn);
            loft_log_unquote(cx, &v, &vn);
#define LOFT_KEY(s) (kn == sizeof(s) - 1 && !memcmp(k, s, kn))
            if (!strcmp(section, "log") && LOFT_KEY("file")) {
                char *val = loft_log_dup(cx, v, vn);
                free(cf->path);
                cf->path = loft_log_absolute(cx, val) ? loft_log_dup(cx, val, vn) : loft_log_join(cx, conf_dir, val);
                free(val);
            } else if (!strcmp(section, "log") && LOFT_KEY("level")) {
                int s = loft_log_sev(cx, v, vn);
                if (s >= 0) cf->level = s;
            } else if (!strcmp(section, "log") && LOFT_KEY("production")) {
                cf->production = loft_log_true(cx, v, vn);
            } else if (!strcmp(section, "rotation") && LOFT_KEY("max_size_mb")) {
                u = loft_log_uint(cx, v, vn, &ok);
                if (ok) cf->max_size = u * 1024 * 1024;
            } else if (!strcmp(section, "rotation") && LOFT_KEY("daily")) {
                cf->daily = loft_log_true(cx, v, vn);
            } else if (!strcmp(section, "rotation") && LOFT_KEY("max_files")) {
                u = loft_log_uint(cx, v, vn, &ok);
                if (ok && u <= UINT32_MAX) cf->max_files = (uint32_t) u;
            } else if (!strcmp(section, "rate_limit") && LOFT_KEY("per_site")) {
                u = loft_log_uint(cx, v, vn, &ok);
                if (ok && u <= UINT32_MAX) cf->rate = (uint32_t) u;
            } else if (!strcmp(section, "levels")) {
                int s = loft_log_sev(cx, v, vn);
                if (s >= 0) {
                    cf->levels = (loft_log_level *) realloc(cf->levels, (cf->nlevels + 1) * sizeof *cf->levels);
                    if (!cf->levels) { fputs("loft: out of memory\n", stderr); abort(); }
                    cf->levels[cf->nlevels].key = loft_log_dup(cx, k, kn);
                    cf->levels[cf->nlevels].sev = s;
                    cf->nlevels++;
                }
            }
#undef LOFT_KEY
        }
    }
    /* `--production` reaches a compiled program as `LOFT_PRODUCTION` (the driver sets it), over
     * whatever the config says, as the interpreter's `Logger` takes the flag. */
    {
        const char *p = getenv("LOFT_PRODUCTION");
        if (p && strcmp(p, "0") != 0) cf->production = 1;
    }
    return cf;
}

static char *loft_log_read(loft_cx *cx, const char *p) {
    FILE *f = loft_fopen(p, "rb");
    loft_text t = { 0, 0, 0 };
    char buf[4096];
    size_t n;
    if (!f) return 0;
    while ((n = fread(buf, 1, sizeof buf, f)) > 0) loft_push(cx, &t, buf, n);
    fclose(f);
    loft_push(cx, &t, "", 1);
    return t.p;
}

/* `source_base_for`: the nearest directory above the program holding a `loft.toml`, else the
 * program's own directory, canonical where the host can say. */
static char *loft_log_source_base(loft_cx *cx) {
    char *dir;
#if defined(LOFT_POSIX_HOST)
    char *real = realpath(*loft_anchor ? loft_anchor : ".", 0);
    dir = real ? real : loft_log_dup(cx, loft_anchor, strlen(loft_anchor));
#else
    dir = loft_log_dup(cx, loft_anchor, strlen(loft_anchor));
#endif
    {
        char *cur = loft_log_dup(cx, dir, strlen(dir));
        for (;;) {
            char *toml = loft_log_join(cx, cur, "loft.toml");
            int found = loft_log_exists(cx, toml);
            char *up;
            free(toml);
            if (found) { free(dir); return cur; }
            up = loft_log_dirname(cx, cur);
            if (!strcmp(up, cur) || !strcmp(up, ".")) { free(up); break; }
            free(cur);
            cur = up;
        }
        free(cur);
    }
    return dir;
}

static loft_log_conf *loft_log_settings(loft_cx *cx) {
    loft_log_conf *cf;
    LOFT_PUB_GET(loft_lg.conf, cf);
    return cf;
}

/* `@FR-C-Publish`: the first thread that logs reads the config (`loft_once_begin`). */
static void loft_log_init(loft_cx *cx) {
    char *env, *text, *conf_dir;
    loft_log_conf *cf;
    loft_word now;
    if (!loft_once_begin(&loft_lg.ready)) return;
    /* Read once, here: asked before the test above, it scanned the environment on every
     * log call (most of a call's cost with logging off). */
    env = loft_host_env("LOFT_LOG_CONF");
    if (env && *env) {
        loft_lg.file = loft_log_dup(cx, env, strlen(env));
    } else {
        char *dot = loft_log_join(cx, loft_anchor, ".loft/log.conf");
        if (loft_log_exists(cx, dot)) loft_lg.file = dot;
        else { free(dot); loft_lg.file = loft_log_join(cx, loft_anchor, "log.conf"); }
    }
    free(env);
    text = loft_log_read(cx, loft_lg.file);
    conf_dir = loft_log_dirname(cx, loft_lg.file);
    cf = loft_log_configure(cx, text ? text : "", conf_dir);
    free(conf_dir);
    /* With a config, a log without `file` is `log.txt` (the default config's, relative to the
     * working directory); without one, `.loft/log.txt` beside the program. */
    if (!cf->path) cf->path = text ? loft_log_dup(cx, "log.txt", 7) : loft_log_join(cx, loft_anchor, ".loft/log.txt");
    cf->mtime = text ? loft_log_mtime(cx, loft_lg.file) : -1;
    if (!text) { free(loft_lg.file); loft_lg.file = 0; }
    free(text);
    loft_lg.base = loft_log_source_base(cx);
    now = loft_now_us(cx);
    LOFT_PUB_SET(loft_lg.checked_us, now);
    LOFT_PUB_SET(loft_lg.conf, cf);
    loft_once_end(&loft_lg.ready);
}

/* The UTC time as `YYYY-MM-DDTHH:MM:SS.mmmZ` (`utc_timestamp`), and today's date as
 * year * 10000 + month * 100 + day (`today_ymd`). */
static uint32_t loft_log_clock(loft_cx *cx, char *out) {
    loft_word ms;
#if defined(LOFT_POSIX)
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    ms = (loft_word) t.tv_sec * 1000 + t.tv_nsec / 1000000;
#elif defined(_WIN32)
    ms = loft_win_wall_ms(cx);
#else
    ms = (loft_word) time(0) * 1000;
#endif
    {
        loft_word secs = ms / 1000, rem = secs % 86400;
        loft_word z = secs / 86400 + 719468;
        loft_word era = (z >= 0 ? z : z - 146096) / 146097;
        uint64_t doe = (uint64_t) (z - era * 146097);
        uint64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        loft_word y = (loft_word) yoe + era * 400;
        uint64_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        uint64_t mp = (5 * doy + 2) / 153;
        uint64_t d = doy - (153 * mp + 2) / 5 + 1;
        uint64_t m = mp < 10 ? mp + 3 : mp - 9;
        if (m <= 2) y++;
        if (out)
            sprintf(out, "%04u-%02u-%02uT%02u:%02u:%02u.%03uZ", (unsigned) y, (unsigned) m, (unsigned) d,
                    (unsigned) (rem / 3600), (unsigned) (rem % 3600 / 60), (unsigned) (rem % 60), (unsigned) (ms % 1000));
        return (uint32_t) y * 10000 + (uint32_t) m * 100 + (uint32_t) d;
    }
}

/* This context's own handle on the log, for appending; what it had open is closed. */
static void loft_log_shut(loft_cx *cx) {
    if (!cx->log_f) return;
#if defined(LOFT_FD)
#if defined(_WIN32)
    _close((int) (intptr_t) cx->log_f - 1);
#else
    close((int) (intptr_t) cx->log_f - 1);
#endif
#else
    fclose((FILE *) cx->log_f);
#endif
    cx->log_f = 0;
}

static void loft_log_open(loft_cx *cx, const char *path) {
    char *dir = loft_log_dirname(cx, path);
    loft_log_shut(cx);
#if defined(LOFT_POSIX)
    /* `create_dir_all` of the log's directory, one level at a time. */
    {
        size_t i, n = strlen(dir);
        for (i = 1; i <= n; i++) {
            if (dir[i] == '/' || dir[i] == 0) {
                char c = dir[i];
                dir[i] = 0;
                mkdir(dir, 0777);
                dir[i] = c;
            }
        }
    }
#elif defined(_WIN32)
    /* `create_dir_all` on Windows, skipping any `C:` drive prefix. */
    if (strcmp(dir, ".") != 0) {
        size_t start = (dir[0] && dir[1] == ':') ? 3 : 1;
        size_t i, n = strlen(dir);
        for (i = start; i <= n; i++) {
            if (dir[i] == '/' || dir[i] == '\\' || dir[i] == 0) {
                char c = dir[i];
                dir[i] = 0;
                {
                    wchar_t *wd = loft_wpath(dir);
                    _wmkdir(wd);
                    free(wd);
                }
                dir[i] = c;
            }
        }
    }
#endif
    free(dir);
#if defined(LOFT_FD) && defined(_WIN32)
    /* FILE_APPEND_DATA | SYNCHRONIZE: the system puts each write at the end of the file.  Shared
     * for reading, writing and deletion, so another thread may rename the file meanwhile. */
    {
        wchar_t *wp = loft_wpath(path);
        void *h = CreateFileW(wp, 0x00100004ul, 7ul, 0, 4ul, 0x80ul, 0);
        free(wp);
        if (h != (void *) (intptr_t) -1) {
            int fd = _open_osfhandle((intptr_t) h, _O_APPEND | _O_BINARY);
            if (fd >= 0) cx->log_f = (void *) (intptr_t) (fd + 1);
            else CloseHandle(h);
        }
    }
#elif defined(LOFT_FD)
    {
        int fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0666);
        if (fd >= 0) cx->log_f = (void *) (intptr_t) (fd + 1);
    }
#else
    cx->log_f = fopen(path, "ab");
#endif
}

/* Take the size of the log as it now is, and today as its day. */
static void loft_log_sized(loft_cx *cx, const char *path) {
    FILE *f = loft_fopen(path, "rb");
    long at = 0;
    uint32_t today = loft_log_clock(cx, 0);
    if (f) {
        fseek(f, 0, SEEK_END);
        at = ftell(f);
        fclose(f);
    }
    LOFT_PUB_SET(loft_lg.size, at > 0 ? (uint64_t) at : 0);
    LOFT_PUB_SET(loft_lg.ymd, today);
}

/* The log and its archives moved up one: the oldest deleted, each `<stem>.<i><ext>` to the next,
 * the log itself to `<stem>.1<ext>`. */
static void loft_log_archive(loft_cx *cx, const loft_log_conf *cf) {
    char *dir = loft_log_dirname(cx, cf->path);
    const char *name = cf->path + strlen(dir) + (strcmp(dir, ".") ? 1 : 0);
    const char *dot = strrchr(name, '.');
    size_t stem_n = dot && dot != name ? (size_t) (dot - name) : strlen(name);
    char *stem = loft_log_dup(cx, name, stem_n);
    const char *ext = dot && dot != name ? dot : "";
    char a[4096], b[4096];
    uint32_t i, max = cf->max_files;
    if (strlen(dir) + strlen(name) + 32 < sizeof a) {
        if (max > 0) {
            snprintf(a, sizeof a, "%s/%s.%u.%s", dir, stem, (unsigned) (max - 1), *ext ? ext + 1 : "");
            remove(a);
        }
        for (i = max > 1 ? max - 2 : 0; max > 1 && i >= 1; i--) {
            snprintf(a, sizeof a, "%s/%s.%u%s", dir, stem, (unsigned) i, ext);
            snprintf(b, sizeof b, "%s/%s.%u%s", dir, stem, (unsigned) (i + 1), ext);
            loft_rename(cx, a, b);
        }
        snprintf(a, sizeof a, "%s/%s.1%s", dir, stem, ext);
        loft_rename(cx, cf->path, a);
    }
    free(stem);
    free(dir);
}

static int loft_log_due(loft_cx *cx, const loft_log_conf *cf, uint32_t today) {
    uint32_t ymd;
    uint64_t size;
    LOFT_PUB_GET(loft_lg.ymd, ymd);
    LOFT_PUB_GET(loft_lg.size, size);
    return (cf->daily && ymd != 0 && ymd != today) || (cf->max_size > 0 && size >= cf->max_size);
}

/* `rotate`: by the one thread that takes `turning`, which asks again whether it is due: another
 * may have rotated since this one saw that it was. */
static void loft_log_rotate(loft_cx *cx, const loft_log_conf *cf, uint32_t today) {
    int taken;
    LOFT_PUB_SWAP(loft_lg.turning, 1, taken);
    if (taken) return;
    if (loft_log_due(cx, cf, today)) {
        uint64_t gen;
        loft_log_shut(cx);
        loft_log_archive(cx, cf);
        loft_log_sized(cx, cf->path);
        LOFT_PUB_ADD(loft_lg.gen, 1, gen);
        (void) gen;
    }
    LOFT_PUB_SET(loft_lg.turning, 0);
}

/* `check_reload`: at most every five seconds one thread looks whether the config changed, and
 * publishes what it then says; the others go on with the settings they have.  Answers the time it
 * read. */
static loft_word loft_log_reload(loft_cx *cx) {
    loft_word now = loft_now_us(cx), checked, m;
    char *text, *conf_dir;
    loft_log_conf *old, *cf;
    LOFT_PUB_GET(loft_lg.checked_us, checked);
    if (now - checked < 5000000) return now;
    if (!LOFT_PUB_CAS(loft_lg.checked_us, checked, now)) return now;
    if (!loft_lg.file) return now;
    old = loft_log_settings(cx);
    m = loft_log_mtime(cx, loft_lg.file);
    if (m == old->mtime) return now;
    text = loft_log_read(cx, loft_lg.file);
    if (!text) return now;
    conf_dir = loft_log_dirname(cx, loft_lg.file);
    cf = loft_log_configure(cx, text, conf_dir);
    free(conf_dir);
    free(text);
    if (!cf->path) cf->path = loft_log_dup(cx, "log.txt", 7);
    cf->mtime = m;
    cf->earlier = old;
    LOFT_PUB_SET(loft_lg.conf, cf);
    if (strcmp(old->path, cf->path)) {
        uint64_t gen;
        loft_log_sized(cx, cf->path);
        LOFT_PUB_ADD(loft_lg.gen, 1, gen);
        (void) gen;
    }
    return now;
}

/* One record in one write, through this context's own handle. */
static void loft_log_write(loft_cx *cx, const loft_log_conf *cf, loft_text *out) {
    uint64_t gen, size;
    int torn;
    size_t done = 0;
    /* Read before the file is opened: a rotation in between leaves an old generation beside a
     * new file, and the next record opens it once more. */
    LOFT_PUB_GET(loft_lg.gen, gen);
    if (!cx->log_f || cx->log_gen != gen) {
        loft_log_open(cx, cf->path);
        cx->log_gen = gen;
    }
    if (!cx->log_f) return;
    /* A record cut short must not have the next one for its tail. */
    LOFT_PUB_GET(loft_lg.torn, torn);
    if (torn) {
        loft_push(cx, out, "\n", 1);
        memmove(out->p + 1, out->p, out->len - 1);
        out->p[0] = '\n';
        LOFT_PUB_SET(loft_lg.torn, 0);
    }
#if defined(LOFT_FD) && defined(_WIN32)
    {
        int n = _write((int) (intptr_t) cx->log_f - 1, out->p, (unsigned) out->len);
        if (n > 0) done = (size_t) n;
    }
#elif defined(LOFT_FD)
    {
        ssize_t n;
        do n = write((int) (intptr_t) cx->log_f - 1, out->p, out->len);
        while (n < 0 && errno == EINTR);
        if (n > 0) done = (size_t) n;
    }
#else
    done = fwrite(out->p, 1, out->len, (FILE *) cx->log_f);
    fflush((FILE *) cx->log_f);
#endif
    if (done > 0 && done < out->len) LOFT_PUB_SET(loft_lg.torn, 1);
    LOFT_PUB_ADD(loft_lg.size, (uint64_t) done, size);
    (void) size;
}

static const char *const loft_sev_names[] = { "INFO ", "WARN ", "ERROR", "FATAL" };

/* `Logger::log`: the file shown relative to the source base, filtered by its level, rate
 * limited per file and line, rotated by day and by size, written as one line. */
/* The level a record from `file` is held to: the per-file `[levels]` entry it matches by base
 * name or path prefix, else the default.  `*rel_out` is the displayed path (`shown`'s tail). */
static int loft_log_level_of(loft_cx *cx, const loft_log_conf *cf, char *shown, const char **rel_out) {
    const char *base, *rel;
    size_t i, bn;
    int level;
    base = loft_lg.base;
    bn = base ? strlen(base) : 0;
    rel = shown;
    if (bn && strncmp(shown, base, bn) == 0) {
        rel = shown + bn;
        while (*rel == '/' || *rel == '\\') rel++;
    }
#if defined(_WIN32)
    for (char *c = (char *) rel; *c; c++) if (*c == '\\') *c = '/';
#endif
    level = cf->level;
    {
        const char *slash = strrchr(rel, '/');
        const char *bname = slash ? slash + 1 : rel;
        int found = 0;
        for (i = 0; i < cf->nlevels; i++)
            if (!strcmp(cf->levels[i].key, bname)) { level = cf->levels[i].sev; found = 1; break; }
        for (i = 0; !found && i < cf->nlevels; i++) {
            size_t kn = strlen(cf->levels[i].key);
            if (kn && cf->levels[i].key[kn - 1] == '/' && !strncmp(rel, cf->levels[i].key, kn)) {
                level = cf->levels[i].sev;
                break;
            }
        }
    }
    *rel_out = rel;
    return level;
}

/* `@FR-R-QuietLog` — `__log_on(severity, file)`: would `loft_log_record` write a record of
 * `sev` from `file` now?  The same reload and the same level test, nothing written. */
static uint8_t loft_log_on(loft_cx *cx, loft_int sev, loft_str file) {
    const loft_log_conf *cf;
    char *shown;
    const char *rel;
    int level;
#ifdef LOFT_HOSTED
    /* The program has one logger, the interpreter's. */
    if (cx->host_stores) return loft_hosted->log_on(cx->host_stores, (uint32_t) sev, file.p, file.len) != 0;
#endif
    loft_log_init(cx);
    loft_log_reload(cx);
    cf = loft_log_settings(cx);
    if (cf->nlevels == 0) return sev >= cf->level;
    shown = loft_log_dup(cx, file.p, file.len);
    level = loft_log_level_of(cx, cf, shown, &rel);
    free(shown);
    return sev >= level;
}

/* `<utc> <SEV>  <file>:<line>  <message>`, written; the log rotated first when that is due. */
static void loft_log_line(loft_cx *cx, const loft_log_conf *cf, int sev, const char *rel, loft_word line, loft_str message) {
    loft_text out = { 0, 0, 0 };
    char ts[40], head[96];
    uint32_t today = loft_log_clock(cx, ts);
    int hn;
    if (loft_once_begin(&loft_lg.sized)) {
        loft_log_sized(cx, cf->path);
        loft_once_end(&loft_lg.sized);
    }
    if (loft_log_due(cx, cf, today)) loft_log_rotate(cx, cf, today);
    if (!cf->daily) LOFT_PUB_SET(loft_lg.ymd, today);
    hn = sprintf(head, "%s %s  ", ts, loft_sev_names[sev]);
    loft_push(cx, &out, head, (size_t) hn);
    loft_push(cx, &out, rel, strlen(rel));
    hn = sprintf(head, ":%lld  ", (long long) line);
    loft_push(cx, &out, head, (size_t) hn);
    loft_push(cx, &out, message.p, message.len);
    loft_push(cx, &out, "\n", 1);
    loft_log_write(cx, cf, &out);
    loft_text_free(cx, &out);
}

/* The line that stands for the records a site's limit held back. */
static void loft_log_notice(loft_cx *cx, int sev, const char *file, loft_word line, uint32_t suppressed) {
    char what[80];
    loft_str m;
    m.p = what;
    m.len = (size_t) sprintf(what, "[suppressed %u identical messages in the last 60s]", (unsigned) suppressed);
    loft_log_line(cx, loft_log_settings(cx), sev, file, line, m);
}

static uint64_t loft_log_hash(loft_cx *cx, const char *file, loft_word line) {
    uint64_t h = UINT64_C(14695981039346656037) ^ (uint64_t) line;
    for (; *file; file++) h = (h ^ (uint8_t) *file) * UINT64_C(1099511628211);
    return h ^ (h >> 29);
}

/* The slot of a site in a table that has room, its own or a free one. */
static loft_log_rate *loft_log_slot(loft_cx *cx, loft_log_counts *t, uint64_t hash, const char *file, loft_word line) {
    uint32_t i = (uint32_t) hash & (t->cap - 1);
    while (t->at[i].file && (t->at[i].hash != hash || t->at[i].line != line || strcmp(t->at[i].file, file)))
        i = (i + 1) & (t->cap - 1);
    return &t->at[i];
}

/* A table of `cap` slots (a power of two) with the sites of `old` whose window holds. `old` is
 * freed; what a dropped site held back is said. */
static void loft_log_rehash(loft_cx *cx, loft_log_counts *t, uint32_t cap, loft_word now) {
    loft_log_counts old = *t;
    uint32_t i;
    t->at = (loft_log_rate *) calloc(cap, sizeof *t->at);
    if (!t->at) { fputs("loft: out of memory\n", stderr); abort(); }
    t->n = 0;
    t->cap = cap;
    for (i = 0; i < old.cap; i++) {
        loft_log_rate *e = &old.at[i];
        if (!e->file) continue;
        if (now - e->window_us <= LOFT_LOG_WINDOW_US) {
            *loft_log_slot(cx, t, e->hash, e->file, e->line) = *e;
            t->n++;
        } else {
            if (e->suppressed) loft_log_notice(cx, e->sev, e->file, e->line, e->suppressed);
            free(e->file);
        }
    }
    free(old.at);
}

/* Room for one more site.  Sites whose window is over go first, so that a run which logs from
 * ever new places keeps no more of them than one window saw. */
static void loft_log_room(loft_cx *cx, loft_log_counts *t, loft_word now) {
    if (t->cap == 0) loft_log_rehash(cx, t, 16, now);
    if ((t->n + 1) * 4 <= t->cap * 3) return;
    loft_log_rehash(cx, t, t->cap, now);
    if (t->n * 2 > t->cap) loft_log_rehash(cx, t, t->cap * 2, now);
}

/* Count a record of a site in this context; whether it may be written. */
static int loft_log_admit(loft_cx *cx, loft_word now, uint32_t rate, int sev, const char *file, loft_word line) {
    uint64_t hash = loft_log_hash(cx, file, line);
    loft_log_counts *t = &cx->log_counts;
    loft_log_rate *e = t->cap ? loft_log_slot(cx, t, hash, file, line) : 0;
    uint32_t owed;
    if (!e || !e->file) {
        loft_log_room(cx, t, now);
        e = loft_log_slot(cx, t, hash, file, line);
        e->file = loft_log_dup(cx, file, strlen(file));
        e->hash = hash;
        e->line = line;
        e->window_us = now;
        e->count = 1;
        e->before = 0;
        e->suppressed = 0;
        e->sev = sev;
        t->n++;
        return 1;
    }
    e->sev = sev;
    if (now - e->window_us <= LOFT_LOG_WINDOW_US) {
        if (e->count < rate) { e->count++; return 1; }
        if (e->suppressed != UINT32_MAX) e->suppressed++;
        return 0;
    }
    owed = e->suppressed;
    e->window_us = now;
    e->count = 1;
    e->before = 0;
    e->suppressed = 0;
    if (owed) loft_log_notice(cx, sev, file, line, owed);
    return 1;
}

/* A worker starts with the counts of its starter that still hold; called in the starter. */
static void loft_log_counts_start(loft_cx *cx, loft_cx *worker) {
    const loft_log_counts *from = &cx->log_counts;
    loft_log_counts *to = &worker->log_counts;
    loft_word now;
    uint32_t i;
    if (!from->n) return;
    now = loft_now_us(cx);
    for (i = 0; i < from->cap; i++) {
        const loft_log_rate *e = &from->at[i];
        loft_log_rate *w;
        if (!e->file || now - e->window_us > LOFT_LOG_WINDOW_US) continue;
        if (!to->cap) loft_log_rehash(cx, to, from->cap, now);
        w = loft_log_slot(cx, to, e->hash, e->file, e->line);
        *w = *e;
        w->file = loft_log_dup(cx, e->file, strlen(e->file));
        w->before = e->count;
        w->suppressed = 0;
        to->n++;
    }
}

/* What a worker logged, added to its starter's counts after the join (`LogContext::join`). */
static void loft_log_counts_join(loft_cx *cx, loft_log_counts *w) {
    loft_log_counts *t = &cx->log_counts;
    uint32_t i;
    for (i = 0; i < w->cap; i++) {
        loft_log_rate *from = &w->at[i], *e;
        if (!from->file) continue;
        e = t->cap ? loft_log_slot(cx, t, from->hash, from->file, from->line) : 0;
        if (!e || !e->file) {
            loft_log_room(cx, t, loft_now_us(cx));
            *loft_log_slot(cx, t, from->hash, from->file, from->line) = *from;
            t->n++;
            continue;
        }
        if (from->window_us - e->window_us > LOFT_LOG_WINDOW_US) {
            /* The window counted here is over, and the worker opened the next. */
            uint32_t owed = e->suppressed;
            int sev = e->sev;
            free(e->file);
            *e = *from;
            if (owed) loft_log_notice(cx, sev, from->file, from->line, owed);
            continue;
        }
        if (e->window_us - from->window_us <= LOFT_LOG_WINDOW_US) {
            uint32_t added = from->count - from->before;
            e->count = e->count > UINT32_MAX - added ? UINT32_MAX : e->count + added;
            if (from->window_us > e->window_us) e->window_us = from->window_us;
        }
        e->suppressed = e->suppressed > UINT32_MAX - from->suppressed ? UINT32_MAX : e->suppressed + from->suppressed;
        free(from->file);
    }
    free(w->at);
    memset(w, 0, sizeof *w);
}

/* A context's counts and its handle on the log, released with it. */
static void loft_log_end(loft_cx *cx) {
    uint32_t i;
    for (i = 0; i < cx->log_counts.cap; i++) free(cx->log_counts.at[i].file);
    free(cx->log_counts.at);
    memset(&cx->log_counts, 0, sizeof cx->log_counts);
    loft_log_shut(cx);
}

/* The logger as a program starts with it, for the next program of this process: its settings are read
 * again, and what this context counted and opened is released.  No other thread logs. */
static void loft_log_forget(loft_cx *cx) {
    loft_log_conf *cf = loft_log_settings(cx);
    loft_log_end(cx);
    cx->log_gen = 0;
    free(loft_lg.file);
    free(loft_lg.base);
    while (cf) {
        loft_log_conf *earlier = cf->earlier;
        for (size_t i = 0; i < cf->nlevels; i++) free(cf->levels[i].key);
        free(cf->levels);
        free(cf->path);
        free(cf);
        cf = earlier;
    }
    memset(&loft_lg, 0, sizeof loft_lg);
}

/* `limited`: 0 for a report that carries a limit of its own, which is written past the rate limit
 * and counted nowhere. */
static void loft_log_put(loft_cx *cx, int sev, loft_str message, loft_str file, loft_word line, int limited) {
    const loft_log_conf *cf;
    char *shown;
    const char *rel;
    loft_word now;
#ifdef LOFT_HOSTED
    if (cx->host_stores) {
        loft_hosted->log(cx->host_stores, (uint32_t) sev, message.p, message.len, file.p, file.len, (uint32_t) line);
        return;
    }
#endif
    loft_log_init(cx);
    now = loft_log_reload(cx);
    cf = loft_log_settings(cx);
    /* With no per-file level the level is the default one, so a record below it is dropped
     * before the displayed path is made — the level loop below answers the same. */
    if (cf->nlevels == 0 && sev < cf->level) return;
    shown = loft_log_dup(cx, file.p, file.len);
    if (sev >= loft_log_level_of(cx, cf, shown, &rel) &&
        (!limited || cf->rate == 0 || loft_log_admit(cx, now, cf->rate, sev, rel, line)))
        loft_log_line(cx, cf, sev, rel, line, message);
    free(shown);
}

static void loft_log_record(loft_cx *cx, int sev, loft_str message, loft_str file, loft_word line) {
    loft_log_put(cx, sev, message, file, line, 1);
}

static void loft_log_info(loft_cx *cx, loft_str m, loft_str f, loft_word l) { loft_log_record(cx, LOFT_SEV_INFO, m, f, l); }
static void loft_log_warn(loft_cx *cx, loft_str m, loft_str f, loft_word l) { loft_log_record(cx, LOFT_SEV_WARN, m, f, l); }
static void loft_log_error(loft_cx *cx, loft_str m, loft_str f, loft_word l) { loft_log_record(cx, LOFT_SEV_ERROR, m, f, l); }
static void loft_log_fatal(loft_cx *cx, loft_str m, loft_str f, loft_word l) { loft_log_record(cx, LOFT_SEV_FATAL, m, f, l); }

/* A halting fault in a production run (`production_logged`): logged as
 * `[<label>] <prefix><message>` at its kind's severity, and the program carries on; the run
 * exits 1 at its end.  0 outside production, where the caller halts. */
static int loft_log_production_fault(loft_cx *cx, int sev, const char *label, const char *prefix, loft_str message,
                                     loft_str file, loft_word line) {
    loft_text m = { 0, 0, 0 };
    loft_log_init(cx);
    if (!loft_log_settings(cx)->production) return 0;
    loft_push(cx, &m, "[", 1);
    loft_push(cx, &m, label, strlen(label));
    loft_push(cx, &m, "] ", 2);
    loft_push(cx, &m, prefix, strlen(prefix));
    loft_push(cx, &m, message.p, message.len);
    loft_log_record(cx, sev, loft_view(cx, &m), file, line);
    free(m.p);
    loft_set_fatal(cx);
    return 1;
}

/* `discard_locked_write_in_production`: in a production run a write into a locked store is
 * discarded and logged — at the first discard and then at every doubling of the count, so a
 * loop writing a locked vector a million times leaves twenty lines — and the run continues.
 * Answers 0 outside production, where the write halts. */
LOFT_STATE uint64_t loft_fs_loft_log_locked_write_discarded LOFT_INIT(0);
static int loft_log_locked_write(loft_cx *cx, const char *advice) {
    uint64_t n;
    loft_log_init(cx);
    if (!loft_log_settings(cx)->production) return 0;
    LOFT_PUB_ADD(loft_fs_loft_log_locked_write_discarded, 1, n);
    if ((n & (n - 1)) == 0) {
        loft_text m = { 0, 0, 0 };
        static const char label[] = "[write_to_locked_store] ";
        loft_push(cx, &m, label, sizeof label - 1);
        loft_push(cx, &m, advice, strlen(advice));
        loft_log_put(cx, LOFT_SEV_ERROR, loft_view(cx, &m), loft_lit(cx, "", 0), 0, 0);
        loft_text_free(cx, &m);
    }
    return 1;
}

/* `LOFT_NATIVE_LEAK_CHECK` (`collect_store_leaks`, the generated Rust's leak tail): at a run's
 * end, the live stores nothing pinned or locked, by type, most first — `kt=<n> <Type>×<count>`,
 * five named and a count of the rest — as one warning the test runner reads as the verdict.
 * A `LOFT_STRICT_STORES` build (loft_rt.h) reports the same list as never freed, counts it with
 * the uses after free, and exits 1 when either happened (`NATIVE_STRICT_STORE_TAIL`). */
/* `@PLN206 P4c` — `LOFT_STORE_DUMP=<file>` (built with `-DLOFT_STORE_DUMP`, beside
 * `LOFT_ALLOC_TRACE`, whose store names it writes): every store's final content — written as it
 * is freed (`loft_free_ref`), and for one still live, at the end — in the interpreter's format
 * (`src/store/dump.rs`).  `-DLOFT_STORE_DUMP_PLANT` flips one byte of the first block written:
 * the positive control `scripts/store_diff.py --plant` must report. */
#if defined(LOFT_STORE_DUMP) && defined(LOFT_ALLOC_TRACE)
LOFT_STATE FILE * loft_fs_loft_dump_file_f LOFT_INIT(0);
LOFT_STATE int loft_fs_loft_dump_file_once LOFT_INIT(0);
static FILE *loft_dump_file(loft_cx *cx) {
    /* `@FR-C-Publish`: opened loft_fs_loft_dump_file_once, by the first thread that dumps (`loft_once_begin`). */
    if (loft_once_begin(&loft_fs_loft_dump_file_once)) {
        const char *path = getenv("LOFT_STORE_DUMP");
        if (path && *path) loft_fs_loft_dump_file_f = fopen(path, "w");
        loft_once_end(&loft_fs_loft_dump_file_once);
    }
    return loft_fs_loft_dump_file_f;
}
LOFT_STATE int loft_fs_loft_store_dump_one_planted LOFT_INIT(0);
static void loft_store_dump_one(loft_cx *cx, loft_store_t *s) {
    FILE *f = loft_dump_file(cx);
    if (!f || s->serial == 0) return;
    fprintf(f, "S %s %u %u %u\n", loft_trace_name(cx, s), (unsigned) s->known, (unsigned) s->size, /* LOFT_RAW_KNOWN: the store as it is in memory */
            (unsigned) (s - cx->stores));
    for (uint32_t w = 0; w < s->claims.nwords; w++) {
        for (uint32_t b = 0; b < 64; b++) {
            if (!loft_bit64_test(cx, s->claims.bits[w], b)) continue;
            uint32_t rec = w * 64 + b;
            int32_t words = loft_st_i32(cx, s, rec, 0);
            uint32_t n = words < 1 ? 1u : (uint32_t) words, end = rec + n;
            if (end > s->size) end = s->size;
            fprintf(f, "R %u %u ", (unsigned) rec, (unsigned) n);
            for (uint32_t k = rec * 8; k < end * 8; k++) {
                uint8_t byte = s->buf[k];
#ifdef LOFT_STORE_DUMP_PLANT
                if (!loft_fs_loft_store_dump_one_planted && k == rec * 8 + 8) { byte ^= 0x5A; loft_fs_loft_store_dump_one_planted = 1; }
#endif
                fprintf(f, "%02x", byte);
            }
            fputc('\n', f);
        }
    }
    (void) loft_fs_loft_store_dump_one_planted;
}
static void loft_store_dump(loft_cx *cx) {
    for (uint32_t nr = 0; nr < cx->nstores; nr++)
        if (cx->stores[nr].live) loft_store_dump_one(cx, &cx->stores[nr]);
    if (loft_dump_file(cx)) fflush(loft_dump_file(cx));
}
#endif

static void loft_leak_report(loft_cx *cx) {
#if defined(LOFT_STORE_DUMP) && defined(LOFT_ALLOC_TRACE)
    loft_store_dump(cx);
#endif
    loft_parks_drain(cx);
    uint32_t *kt, *count, nk = 0, i, j, total = 0;
    loft_text out = { 0, 0, 0 };
    char buf[96];
    int check = getenv("LOFT_NATIVE_LEAK_CHECK") != 0;
#ifdef LOFT_DOUBLE_FREE
    loft_double_free_report(cx);
#endif
#ifdef LOFT_STRICT_STORES
    int strict = LOFT_STRICT_ON;
#else
    int strict = 0;
#endif
#ifdef LOFT_STORE_REPORT
    /* (Who asks what the stores did is told what is left of them too.) */
    if (loft_told_on(cx) && loft_told_mode) check = 1;
#endif
    if (!check && !strict) return;
    kt = (uint32_t *) calloc(cx->nstores + 1, sizeof *kt);
    count = (uint32_t *) calloc(cx->nstores + 1, sizeof *count);
    if (!kt || !count) { fputs("loft: out of memory\n", stderr); abort(); }
    for (i = 0; i < cx->nstores; i++) {
        const loft_store_t *s = &cx->stores[i];
        if (!s->live || s->pinned || s->read_only) continue;
        for (j = 0; j < nk && kt[j] != s->known; j++) {} /* LOFT_RAW_KNOWN: the store as it is in memory */
        if (j == nk) { kt[nk] = s->known; count[nk] = 0; nk++; } /* LOFT_RAW_KNOWN: the store as it is in memory */
        count[j]++;
    }
    /* Ordered by type number (the Rust map's key), then most-leaked first, stably. */
    for (i = 1; i < nk; i++)
        for (j = i; j > 0 && kt[j - 1] > kt[j]; j--) {
            uint32_t a = kt[j], b = count[j];
            kt[j] = kt[j - 1]; count[j] = count[j - 1]; kt[j - 1] = a; count[j - 1] = b;
        }
    for (i = 1; i < nk; i++)
        for (j = i; j > 0 && count[j - 1] < count[j]; j--) {
            uint32_t a = kt[j], b = count[j];
            kt[j] = kt[j - 1]; count[j] = count[j - 1]; kt[j - 1] = a; count[j - 1] = b;
        }
    for (i = 0; i < nk; i++) {
        if (i == 5) break;
        if (i) loft_push(cx, &out, ", ", 2);
        sprintf(buf, "kt=%u ", (unsigned) kt[i]);
        loft_push(cx, &out, buf, strlen(buf));
        if (kt[i] < loft_ntn) loft_push(cx, &out, loft_tn[kt[i]], strlen(loft_tn[kt[i]]));
        else loft_push(cx, &out, "?", 1);
        sprintf(buf, "\xc3\x97%u", (unsigned) count[i]);
        loft_push(cx, &out, buf, strlen(buf));
    }
    /* The headline counts stores, not type rows: one row of forty records is forty. */
    for (i = 0; i < nk; i++) total += count[i];
    /* The handles `File` records still hold are one more row, after the types, counted in the
     * headline (`Stores::open_file_handles_entry`, `Stores::leak_total`). */
    uint32_t rows = nk;
    loft_word held;
    LOFT_PUB_GET(loft_fh_live, held);
    if (held > 0) {
        if (nk < 5) {
            if (nk) loft_push(cx, &out, ", ", 2);
            sprintf(buf, "open File handles\xc3\x97%u", (unsigned) held);
            loft_push(cx, &out, buf, strlen(buf));
        }
        total += (uint32_t) held;
        rows++;
    }
    if (rows > 5) {
        sprintf(buf, " ... and %u more", (unsigned) (rows - 5));
        loft_push(cx, &out, buf, strlen(buf));
    }
    if (total && (check || getenv("LOFT_STRICT_STORES"))) {
        FILE *lf = loft_fault_file(cx);
        if (lf) {
            char cnt[32];
            char *stores = (char *) malloc(out.len + 1);
            snprintf(cnt, sizeof cnt, "%u", (unsigned) total);
            loft_fault_begin(cx, lf, "leak");
            loft_fault_field(cx, lf, "count", cnt);
            if (stores) {
                memcpy(stores, out.p, out.len);
                stores[out.len] = 0;
                loft_fault_field(cx, lf, "stores", stores);
                free(stores);
            }
            loft_fault_end(cx, lf);
        }
    }
#ifdef LOFT_STORE_REPORT
    loft_told_end(cx, (unsigned) total);
#endif
    if (total && check) {
        fflush(stdout);
        fprintf(stderr, "Warning: %u stores not freed at program exit: ", (unsigned) total);
        fwrite(out.p, 1, out.len, stderr);
        fputc('\n', stderr);
    }
#ifdef LOFT_STRICT_STORES
    if (total && strict) {
        fflush(stdout);
        fprintf(stderr, "[strict-store] NEVER FREED: %u stores not freed at program exit: ", (unsigned) total);
        fwrite(out.p, 1, out.len, stderr);
        fputc('\n', stderr);
        loft_strict_violations += total;
    }
#endif
#ifdef LOFT_LEAK_SITES
    /* The interpreter's `[leak-site]` lines: the stores left, grouped by where each was made
     * (function, file and line — a C unit has no bytecode position) and by type, most first. */
    if (total) {
        uint32_t *who = (uint32_t *) calloc(cx->nstores + 1, sizeof *who), *many = (uint32_t *) calloc(cx->nstores + 1, sizeof *many);
        uint32_t ng = 0;
        if (!who || !many) { fputs("loft: out of memory\n", stderr); abort(); }
        for (i = 0; i < cx->nstores; i++) {
            const loft_store_t *s = &cx->stores[i];
            if (!s->live || s->pinned || s->read_only) continue;
            const loft_leak_site *a = i < cx->nsites ? &cx->sites[i] : 0;
            for (j = 0; j < ng; j++) {
                const loft_store_t *t = &cx->stores[who[j]];
                const loft_leak_site *b = who[j] < cx->nsites ? &cx->sites[who[j]] : 0;
                if (t->known == s->known && (a == 0) == (b == 0) && /* LOFT_RAW_KNOWN: the store as it is in memory */
                    (a == 0 || (a->fn == b->fn && a->file == b->file && a->line == b->line
                                && a->cfn == b->cfn && a->cline == b->cline)))
                    break;
            }
            if (j == ng) { who[ng] = i; many[ng] = 0; ng++; }
            many[j]++;
        }
        for (i = 1; i < ng; i++)
            for (j = i; j > 0 && many[j - 1] < many[j]; j--) {
                uint32_t a = who[j], b = many[j];
                who[j] = who[j - 1]; many[j] = many[j - 1]; who[j - 1] = a; many[j - 1] = b;
            }
        for (i = 0; i < ng; i++) {
            const loft_store_t *s = &cx->stores[who[i]];
            const loft_leak_site *a = who[i] < cx->nsites ? &cx->sites[who[i]] : 0;
            fprintf(stderr, "  [leak-site] %u\xc3\x97 %s (kt=%u) allocated at %s:%u in fn %s()", (unsigned) many[i],
                    LOFT_KNOWN(*s) < loft_ntn ? loft_tn[LOFT_KNOWN(*s)] : "?", (unsigned) LOFT_KNOWN(*s),
                    a && a->file ? a->file : "?", a ? (unsigned) a->line : 0u, a && a->fn ? a->fn : "?");
            if (a && a->cfn) fprintf(stderr, " called from fn %s() line %u", a->cfn, (unsigned) a->cline);
            fputc('\n', stderr);
        }
        free(who);
        free(many);
    }
#endif
    free(out.p);
    free(kt);
    free(count);
#ifdef LOFT_STRICT_STORES
    if (strict && loft_strict_violations) {
        fflush(stdout);
        fprintf(stderr, "[strict-store] FAILED: %llu store-lifetime violation(s)\n", (unsigned long long) loft_strict_violations);
        LOFT_EXIT(1);
    }
#endif
}
