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
typedef struct { char *file; int64_t line, window_us; uint32_t count, suppressed; } loft_log_rate;

LOFT_STATE struct {
    int ready;
    char *conf, *path, *base;
    int64_t conf_mtime, checked_us;
    int level, production, daily;
    uint64_t max_size, size;
    uint32_t max_files, rate;
    loft_log_level *levels;
    size_t nlevels;
    loft_log_rate *rates;
    size_t nrates;
    FILE *f;
    uint32_t ymd;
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
    FILE *f = fopen(p, "rb");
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

static int64_t loft_log_mtime(loft_cx *cx, const char *p) {
#if defined(LOFT_POSIX)
    struct stat st;
    return p && stat(p, &st) == 0 ? (int64_t) st.st_mtime : -1;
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
static void loft_log_configure(loft_cx *cx, const char *text, const char *conf_dir) {
    char section[32] = "";
    const char *line = text;
    size_t i;
    for (i = 0; i < loft_lg.nlevels; i++) free(loft_lg.levels[i].key);
    loft_lg.nlevels = 0;
    loft_lg.level = LOFT_SEV_WARN;
    loft_lg.production = 0;
    loft_lg.max_size = (uint64_t) 500 * 1024 * 1024;
    loft_lg.daily = 1;
    loft_lg.max_files = 10;
    loft_lg.rate = 5;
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
                free(loft_lg.path);
                loft_lg.path = loft_log_absolute(cx, val) ? loft_log_dup(cx, val, vn) : loft_log_join(cx, conf_dir, val);
                free(val);
            } else if (!strcmp(section, "log") && LOFT_KEY("level")) {
                int s = loft_log_sev(cx, v, vn);
                if (s >= 0) loft_lg.level = s;
            } else if (!strcmp(section, "log") && LOFT_KEY("production")) {
                loft_lg.production = loft_log_true(cx, v, vn);
            } else if (!strcmp(section, "rotation") && LOFT_KEY("max_size_mb")) {
                u = loft_log_uint(cx, v, vn, &ok);
                if (ok) loft_lg.max_size = u * 1024 * 1024;
            } else if (!strcmp(section, "rotation") && LOFT_KEY("daily")) {
                loft_lg.daily = loft_log_true(cx, v, vn);
            } else if (!strcmp(section, "rotation") && LOFT_KEY("max_files")) {
                u = loft_log_uint(cx, v, vn, &ok);
                if (ok && u <= UINT32_MAX) loft_lg.max_files = (uint32_t) u;
            } else if (!strcmp(section, "rate_limit") && LOFT_KEY("per_site")) {
                u = loft_log_uint(cx, v, vn, &ok);
                if (ok && u <= UINT32_MAX) loft_lg.rate = (uint32_t) u;
            } else if (!strcmp(section, "levels")) {
                int s = loft_log_sev(cx, v, vn);
                if (s >= 0) {
                    loft_lg.levels = (loft_log_level *) realloc(loft_lg.levels, (loft_lg.nlevels + 1) * sizeof *loft_lg.levels);
                    if (!loft_lg.levels) { fputs("loft: out of memory\n", stderr); abort(); }
                    loft_lg.levels[loft_lg.nlevels].key = loft_log_dup(cx, k, kn);
                    loft_lg.levels[loft_lg.nlevels].sev = s;
                    loft_lg.nlevels++;
                }
            }
#undef LOFT_KEY
        }
    }
    /* `--production` reaches a compiled program as `LOFT_PRODUCTION` (the driver sets it), over
     * whatever the config says, as the interpreter's `Logger` takes the flag. */
    {
        const char *p = getenv("LOFT_PRODUCTION");
        if (p && strcmp(p, "0") != 0) loft_lg.production = 1;
    }
}

static char *loft_log_read(loft_cx *cx, const char *p) {
    FILE *f = fopen(p, "rb");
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

static void loft_log_init(loft_cx *cx) {
    const char *env;
    char *text, *conf_dir;
    if (loft_lg.ready) return;
    loft_lg.ready = 1;
    /* Read once, here: asked before the test above, it scanned the environment on every
     * log call (most of a call's cost with logging off). */
    env = getenv("LOFT_LOG_CONF");
    if (env && *env) {
        loft_lg.conf = loft_log_dup(cx, env, strlen(env));
    } else {
        char *dot = loft_log_join(cx, loft_anchor, ".loft/log.conf");
        if (loft_log_exists(cx, dot)) loft_lg.conf = dot;
        else { free(dot); loft_lg.conf = loft_log_join(cx, loft_anchor, "log.conf"); }
    }
    text = loft_log_read(cx, loft_lg.conf);
    /* With a config, a log without `file` is `log.txt` (the default config's, relative to the
     * working directory); without one, `.loft/log.txt` beside the program. */
    loft_lg.path = text ? loft_log_dup(cx, "log.txt", 7) : loft_log_join(cx, loft_anchor, ".loft/log.txt");
    conf_dir = loft_log_dirname(cx, loft_lg.conf);
    loft_log_configure(cx, text ? text : "", conf_dir);
    free(conf_dir);
    loft_lg.conf_mtime = text ? loft_log_mtime(cx, loft_lg.conf) : -1;
    if (!text) { free(loft_lg.conf); loft_lg.conf = 0; }
    free(text);
    loft_lg.base = loft_log_source_base(cx);
    loft_lg.checked_us = loft_now_us(cx);
}

/* The UTC time as `YYYY-MM-DDTHH:MM:SS.mmmZ` (`utc_timestamp`), and today's date as
 * year * 10000 + month * 100 + day (`today_ymd`). */
static uint32_t loft_log_clock(loft_cx *cx, char *out) {
    int64_t ms;
#if defined(LOFT_POSIX)
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    ms = (int64_t) t.tv_sec * 1000 + t.tv_nsec / 1000000;
#elif defined(_WIN32)
    ms = loft_win_wall_ms(cx);
#else
    ms = (int64_t) time(0) * 1000;
#endif
    {
        int64_t secs = ms / 1000, rem = secs % 86400;
        int64_t z = secs / 86400 + 719468;
        int64_t era = (z >= 0 ? z : z - 146096) / 146097;
        uint64_t doe = (uint64_t) (z - era * 146097);
        uint64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        int64_t y = (int64_t) yoe + era * 400;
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

static void loft_log_open(loft_cx *cx) {
    char *dir = loft_log_dirname(cx, loft_lg.path);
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
#endif
    free(dir);
    loft_lg.f = fopen(loft_lg.path, "ab");
    if (loft_lg.f) {
        long at;
        fseek(loft_lg.f, 0, SEEK_END);
        at = ftell(loft_lg.f);
        loft_lg.size = at > 0 ? (uint64_t) at : 0;
        loft_lg.ymd = loft_log_clock(cx, 0);
    }
}

/* `rotate`: the oldest archive deleted, each `<stem>.<i><ext>` moved up one, the log itself to
 * `<stem>.1<ext>`, and a fresh log opened. */
static void loft_log_rotate(loft_cx *cx) {
    char *dir = loft_log_dirname(cx, loft_lg.path);
    const char *name = loft_lg.path + strlen(dir) + (strcmp(dir, ".") ? 1 : 0);
    const char *dot = strrchr(name, '.');
    size_t stem_n = dot && dot != name ? (size_t) (dot - name) : strlen(name);
    char *stem = loft_log_dup(cx, name, stem_n);
    const char *ext = dot && dot != name ? dot : "";
    char a[4096], b[4096];
    uint32_t i, max = loft_lg.max_files;
    if (loft_lg.f) fclose(loft_lg.f);
    loft_lg.f = 0;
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
        loft_rename(cx, loft_lg.path, a);
    }
    free(stem);
    free(dir);
    loft_lg.size = 0;
    loft_log_open(cx);
}

/* `check_reload`: at most every five seconds, a changed config is read again; a new log path
 * reopens the log. */
static void loft_log_reload(loft_cx *cx) {
    int64_t now = loft_now_us(cx), m;
    char *text, *old, *conf_dir;
    if (now - loft_lg.checked_us < 5000000) return;
    loft_lg.checked_us = now;
    if (!loft_lg.conf) return;
    m = loft_log_mtime(cx, loft_lg.conf);
    if (m == loft_lg.conf_mtime) return;
    loft_lg.conf_mtime = m;
    text = loft_log_read(cx, loft_lg.conf);
    if (!text) return;
    old = loft_log_dup(cx, loft_lg.path, strlen(loft_lg.path));
    free(loft_lg.path);
    loft_lg.path = loft_log_dup(cx, "log.txt", 7);
    conf_dir = loft_log_dirname(cx, loft_lg.conf);
    loft_log_configure(cx, text, conf_dir);
    free(conf_dir);
    free(text);
    if (strcmp(old, loft_lg.path) && loft_lg.f) {
        fclose(loft_lg.f);
        loft_lg.f = 0;
        loft_lg.size = 0;
        loft_log_open(cx);
    }
    free(old);
}

static void loft_log_write(loft_cx *cx, const char *s, size_t n) {
    if (!loft_lg.f) return;
    fwrite(s, 1, n, loft_lg.f);
    fflush(loft_lg.f);
    loft_lg.size += n;
}

static const char *const loft_sev_names[] = { "INFO ", "WARN ", "ERROR", "FATAL" };

/* `Logger::log`: the file shown relative to the source base, filtered by its level, rate
 * limited per file and line, rotated by day and by size, written as one line. */
/* The level a record from `file` is held to: the per-file `[levels]` entry it matches by base
 * name or path prefix, else the default.  `*rel_out` is the displayed path (`shown`'s tail). */
static int loft_log_level_of(loft_cx *cx, char *shown, const char **rel_out) {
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
    level = loft_lg.level;
    {
        const char *slash = strrchr(rel, '/');
        const char *bname = slash ? slash + 1 : rel;
        int found = 0;
        for (i = 0; i < loft_lg.nlevels; i++)
            if (!strcmp(loft_lg.levels[i].key, bname)) { level = loft_lg.levels[i].sev; found = 1; break; }
        for (i = 0; !found && i < loft_lg.nlevels; i++) {
            size_t kn = strlen(loft_lg.levels[i].key);
            if (kn && loft_lg.levels[i].key[kn - 1] == '/' && !strncmp(rel, loft_lg.levels[i].key, kn)) {
                level = loft_lg.levels[i].sev;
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
    char *shown;
    const char *rel;
    int level;
    loft_log_init(cx);
    loft_log_reload(cx);
    if (loft_lg.nlevels == 0) return sev >= loft_lg.level;
    shown = loft_log_dup(cx, file.p, file.len);
    level = loft_log_level_of(cx, shown, &rel);
    free(shown);
    return sev >= level;
}

static void loft_log_record(loft_cx *cx, int sev, loft_str message, loft_str file, int64_t line) {
    char *shown, ts[40];
    const char *rel;
    size_t i;
    int level;
    uint32_t today;
    loft_text out = { 0, 0, 0 };
    loft_log_init(cx);
    loft_log_reload(cx);
    /* With no per-file level the level is the default one, so a record below it is dropped
     * before the displayed path is made — the level loop below answers the same. */
    if (loft_lg.nlevels == 0 && sev < loft_lg.level) return;
    shown = loft_log_dup(cx, file.p, file.len);
    level = loft_log_level_of(cx, shown, &rel);
    if (sev < level) { free(shown); return; }
    if (loft_lg.rate > 0) {
        int64_t now = loft_now_us(cx);
        loft_log_rate *e = 0;
        for (i = 0; i < loft_lg.nrates; i++)
            if (loft_lg.rates[i].line == line && !strcmp(loft_lg.rates[i].file, rel)) { e = &loft_lg.rates[i]; break; }
        if (!e) {
            loft_lg.rates = (loft_log_rate *) realloc(loft_lg.rates, (loft_lg.nrates + 1) * sizeof *loft_lg.rates);
            if (!loft_lg.rates) { fputs("loft: out of memory\n", stderr); abort(); }
            e = &loft_lg.rates[loft_lg.nrates++];
            e->file = loft_log_dup(cx, rel, strlen(rel));
            e->line = line;
            e->window_us = now;
            e->count = 0;
            e->suppressed = 0;
        }
        if (now - e->window_us > 60000000) {
            if (e->suppressed > 0) {
                char head[96];
                int hn;
                if (!loft_lg.f) loft_log_open(cx);
                loft_log_clock(cx, ts);
                hn = sprintf(head, "%s %s  ", ts, loft_sev_names[sev]);
                out.len = 0;
                loft_push(cx, &out, head, (size_t) hn);
                loft_push(cx, &out, rel, strlen(rel));
                hn = sprintf(head, ":%lld  [suppressed %u identical messages in the last 60s]\n", (long long) line, (unsigned) e->suppressed);
                loft_push(cx, &out, head, (size_t) hn);
                loft_log_write(cx, out.p, out.len);
            }
            e->count = 0;
            e->suppressed = 0;
            e->window_us = now;
        }
        if (e->count >= loft_lg.rate) { e->suppressed++; free(out.p); free(shown); return; }
        e->count++;
    }
    if (!loft_lg.f) loft_log_open(cx);
    today = loft_log_clock(cx, ts);
    if (loft_lg.daily && loft_lg.ymd != 0 && today != loft_lg.ymd) loft_log_rotate(cx);
    loft_lg.ymd = today;
    if (loft_lg.max_size > 0 && loft_lg.size >= loft_lg.max_size) loft_log_rotate(cx);
    {
        char head[96];
        int hn = sprintf(head, "%s %s  ", ts, loft_sev_names[sev]);
        out.len = 0;
        loft_push(cx, &out, head, (size_t) hn);
        loft_push(cx, &out, rel, strlen(rel));
        hn = sprintf(head, ":%lld  ", (long long) line);
        loft_push(cx, &out, head, (size_t) hn);
        loft_push(cx, &out, message.p, message.len);
        loft_push(cx, &out, "\n", 1);
        loft_log_write(cx, out.p, out.len);
    }
    free(out.p);
    free(shown);
}

static void loft_log_info(loft_cx *cx, loft_str m, loft_str f, int64_t l) { loft_log_record(cx, LOFT_SEV_INFO, m, f, l); }
static void loft_log_warn(loft_cx *cx, loft_str m, loft_str f, int64_t l) { loft_log_record(cx, LOFT_SEV_WARN, m, f, l); }
static void loft_log_error(loft_cx *cx, loft_str m, loft_str f, int64_t l) { loft_log_record(cx, LOFT_SEV_ERROR, m, f, l); }
static void loft_log_fatal(loft_cx *cx, loft_str m, loft_str f, int64_t l) { loft_log_record(cx, LOFT_SEV_FATAL, m, f, l); }

/* A halting fault in a production run (`production_logged`): logged as
 * `[<label>] <prefix><message>` at its kind's severity, and the program carries on; the run
 * exits 1 at its end.  0 outside production, where the caller halts. */
static int loft_log_production_fault(loft_cx *cx, int sev, const char *label, const char *prefix, loft_str message,
                                     loft_str file, int64_t line) {
    loft_text m = { 0, 0, 0 };
    loft_log_init(cx);
    if (!loft_lg.production) return 0;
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
    if (!loft_lg.production) return 0;
    LOFT_PUB_ADD(loft_fs_loft_log_locked_write_discarded, 1, n);
    if ((n & (n - 1)) == 0) {
        loft_text m = { 0, 0, 0 };
        static const char label[] = "[write_to_locked_store] ";
        loft_push(cx, &m, label, sizeof label - 1);
        loft_push(cx, &m, advice, strlen(advice));
        loft_log_record(cx, LOFT_SEV_ERROR, loft_view(cx, &m), loft_lit(cx, "", 0), 0);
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
    if (loft_strict_violations) {
        fflush(stdout);
        fprintf(stderr, "[strict-store] FAILED: %llu store-lifetime violation(s)\n", (unsigned long long) loft_strict_violations);
        LOFT_EXIT(1);
    }
#endif
}
