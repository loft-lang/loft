/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Out-of-process and remote library placement (`PLACEMENT.md`, `@I116`): the `LOFW` shared
 * memory wire (`PROTOCOL = 2`), file-backed mmap call arenas (`*.arg` and `*.ret`), TCP remote
 * transport, and stack frame marshalling between the loft VM (`s.stk`) and a worker or server. */

#define LOFT_PL_MAGIC 0x4C4F4657u
#define LOFT_PL_PROTOCOL 2u
#define LOFT_PL_WIRE_BYTES (1u << 20)
#define LOFT_PL_OFF_MAGIC 0u
#define LOFT_PL_OFF_PROTOCOL 4u
#define LOFT_PL_OFF_EPOCH 8u
#define LOFT_PL_OFF_STORE_BASE 12u
#define LOFT_PL_OFF_REQ_SEQ 64u
#define LOFT_PL_OFF_REQ_SLEEPERS 68u
#define LOFT_PL_OFF_RESP_SEQ 128u
#define LOFT_PL_OFF_RESP_SLEEPERS 132u
#define LOFT_PL_OFF_PAYLOAD 192u
#define LOFT_PL_PAYLOAD_BYTES (LOFT_PL_WIRE_BYTES - LOFT_PL_OFF_PAYLOAD)

#define LOFT_PL_REQ_CALL 0u
#define LOFT_PL_REQ_SHUTDOWN 1u
#define LOFT_PL_REQ_LAYOUT 2u

#define LOFT_PL_RESP_OK 0u
#define LOFT_PL_RESP_ERR 1u

#define LOFT_PL_TAG_VOID 0u
#define LOFT_PL_TAG_BOOL 1u
#define LOFT_PL_TAG_INT 2u
#define LOFT_PL_TAG_FLOAT 3u
#define LOFT_PL_TAG_TEXT 4u
#define LOFT_PL_TAG_REF 5u
#define LOFT_PL_TAG_NULLREF 6u
#define LOFT_PL_TEXT_IN_ARENA 0xFFFFFFFFu

#define LOFT_PL_RET_VOID 0
#define LOFT_PL_RET_INT 1
#define LOFT_PL_RET_BOOL 2
#define LOFT_PL_RET_SINGLE 3
#define LOFT_PL_RET_TEXT 4
#define LOFT_PL_RET_COMPOUND 5

#define LOFT_PL_MAX_MSG_BYTES (256u << 20)
#define LOFT_PL_SPIN_BUDGET 2000u

static char loft_pl_err_buf[4096];
static char loft_pl_fault_msg_buf[4096];
static char loft_pl_fault_file_buf[2048];
static char loft_pl_fault_chain_buf[4096];
static int64_t loft_pl_fault_line_val = 0;
static int64_t loft_pl_fault_col_val = 1;

static void loft_pl_set_err(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(loft_pl_err_buf, sizeof loft_pl_err_buf, fmt, ap);
    va_end(ap);
}

int64_t loft_crt_pl_last_error(char *out, int64_t cap) {
    size_t n = strlen(loft_pl_err_buf);
    if (out && cap > 0 && (size_t) cap >= n) memcpy(out, loft_pl_err_buf, n);
    return (int64_t) n;
}
int64_t loft_crt_pl_fault_msg(char *out, int64_t cap) {
    size_t n = strlen(loft_pl_fault_msg_buf);
    if (out && cap > 0 && (size_t) cap >= n) memcpy(out, loft_pl_fault_msg_buf, n);
    return (int64_t) n;
}
int64_t loft_crt_pl_fault_file(char *out, int64_t cap) {
    size_t n = strlen(loft_pl_fault_file_buf);
    if (out && cap > 0 && (size_t) cap >= n) memcpy(out, loft_pl_fault_file_buf, n);
    return (int64_t) n;
}
int64_t loft_crt_pl_fault_chain(char *out, int64_t cap) {
    size_t n = strlen(loft_pl_fault_chain_buf);
    if (out && cap > 0 && (size_t) cap >= n) memcpy(out, loft_pl_fault_chain_buf, n);
    return (int64_t) n;
}
int64_t loft_crt_pl_fault_line(void) { return loft_pl_fault_line_val; }
int64_t loft_crt_pl_fault_col(void) { return loft_pl_fault_col_val; }
void loft_crt_pl_raw_exit(int64_t code) { exit((int) (code & 255)); }

#if defined(_WIN32) || defined(__wasi__)

void loft_crt_pl_reset(void) {}
void loft_crt_pl_type_default(int64_t tp, const char *bytes, int64_t n) { (void) tp; (void) bytes; (void) n; }
int64_t loft_crt_pl_spawn(const char *nm, int64_t nml, const char *pkg, int64_t pkgl, const char *std_d, int64_t stdl,
                          const char *cwd, int64_t cwdl, const char *exe, int64_t exel) {
    (void) nm; (void) nml; (void) pkg; (void) pkgl; (void) std_d; (void) stdl; (void) cwd; (void) cwdl; (void) exe; (void) exel;
    loft_pl_set_err("out-of-process placement needs a Unix host");
    return -1;
}
int64_t loft_crt_pl_connect(const char *nm, int64_t nml, const char *addr, int64_t addrl) {
    (void) nm; (void) nml; (void) addr; (void) addrl;
    loft_pl_set_err("out-of-process placement needs a Unix host");
    return -1;
}
int64_t loft_crt_pl_layout(int64_t w, const char *fn, int64_t fnl, char *out, int64_t cap) {
    (void) w; (void) fn; (void) fnl; (void) out; (void) cap;
    return -1;
}
void loft_crt_pl_register(int64_t def_nr, int64_t w, const char *fn, int64_t fnl, const char *pspec, int64_t pl,
                          int64_t rkind, int64_t rtp) {
    (void) def_nr; (void) w; (void) fn; (void) fnl; (void) pspec; (void) pl; (void) rkind; (void) rtp;
}
int64_t loft_crt_pl_call(int64_t def_nr, int64_t stk, int64_t *sp_io, int64_t sp_n) {
    (void) def_nr; (void) stk; (void) sp_io; (void) sp_n;
    return -1;
}
int64_t loft_crt_pl_worker_attach(const char *wp, int64_t wpl) { (void) wp; (void) wpl; return 0; }
void loft_crt_pl_worker_fail_load(const char *msg, int64_t msgl) { (void) msg; (void) msgl; exit(1); }
int64_t loft_crt_pl_worker_ready(int64_t sbase) { (void) sbase; return 0; }
int64_t loft_crt_pl_server_bind(const char *addr, int64_t addrl) {
    (void) addr; (void) addrl;
    return 0;
}
void loft_crt_pl_server_announce(const char *pkg, int64_t pkgl) { (void) pkg; (void) pkgl; }
void loft_crt_pl_reply_fault(int64_t is_srv, const char *msg, int64_t msgl, const char *file, int64_t filel,
                             int64_t line, int64_t col, const char *chain, int64_t chainl);

int64_t loft_crt_pl_next_req(int64_t is_srv) { (void) is_srv; return 0; }
int64_t loft_crt_pl_req_func(char *out, int64_t cap) { (void) out; (void) cap; return 0; }
void loft_crt_pl_reply_void(int64_t is_srv) { (void) is_srv; }
void loft_crt_pl_reply_text(int64_t is_srv, const char *s, int64_t sl) { (void) is_srv; (void) s; (void) sl; }
void loft_crt_pl_cleanup_call(int64_t stk, int64_t n_work) { (void) stk; (void) n_work; }
void loft_crt_pl_reply_fault(int64_t is_srv, const char *msg, int64_t msgl, const char *file, int64_t filel,
                             int64_t line, int64_t col, const char *chain, int64_t chainl) {
    (void) is_srv; (void) msg; (void) msgl; (void) file; (void) filel; (void) line; (void) col; (void) chain; (void) chainl;
}
int64_t loft_crt_pl_prepare_call(int64_t is_srv, int64_t stk, const char *pspec, int64_t pl, int64_t rkind, int64_t rtp,
                                 int64_t *out_io, int64_t out_n) {
    (void) is_srv; (void) stk; (void) pspec; (void) pl; (void) rkind; (void) rtp; (void) out_io; (void) out_n;
    return -1;
}
void loft_crt_pl_finish_call(int64_t is_srv, int64_t stk, int64_t sp, int64_t rkind, int64_t rtp, int64_t delivery,
                             int64_t n_work) {
    (void) is_srv; (void) stk; (void) sp; (void) rkind; (void) rtp; (void) delivery; (void) n_work;
}

#else /* Unix host */

#if defined(__ELF__) && defined(__GNUC__) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
#pragma GCC visibility push(default)
#endif
#include <arpa/inet.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <signal.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/wait.h>
#ifdef __linux__
#include <linux/futex.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
long syscall(long number, ...);
#endif
#if defined(__ELF__) && defined(__GNUC__) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
#pragma GCC visibility pop
#endif

typedef struct {
    char path[4096];
    loft_store_t st;
    int owner;
    int bound_slot;
    int open;
} loft_pl_arena;

typedef struct {
    uint8_t *base;
    char path[4096];
    int owner;
} loft_pl_wire;

typedef struct {
    uint8_t *base;
    size_t at;
    size_t cap;
} loft_pl_frame;

typedef struct {
    int used;
    int is_remote;
    char name[256];
    char address[512];
    loft_pl_wire wire;
    pid_t child_pid;
    int child_reaped;
    int sock_fd;
    uint8_t *last_body;
    size_t last_len;
    loft_pl_arena arg;
    loft_pl_arena ret;
    uint32_t seq;
    int dead;
} loft_pl_worker;

typedef struct {
    char kind;       /* 'I', 'B', 'S', 'T', 'W', 'R', 'C' */
    uint16_t tp;
    uint8_t written; /* 1 for mutable compound, 0 for const */
} loft_pl_param;

typedef struct {
    int active;
    int worker_idx;
    char func[256];
    loft_pl_param params[64];
    int n_params;
    int ret_kind;
    uint16_t ret_tp;
} loft_pl_call_entry;

#define LOFT_PL_MAX_WORKERS 32
static loft_pl_worker loft_pl_workers[LOFT_PL_MAX_WORKERS];
static loft_pl_call_entry *loft_pl_calls = 0;
static size_t loft_pl_calls_cap = 0;

static uint8_t **loft_pl_defaults = 0;
static size_t *loft_pl_default_lens = 0;
static size_t loft_pl_defaults_cap = 0;

void loft_crt_pl_type_default(int64_t tp, const char *bytes, int64_t n) {
    if (tp < 0 || tp >= 65535 || n < 0) return;
    size_t idx = (size_t) tp;
    if (idx >= loft_pl_defaults_cap) {
        size_t ncap = loft_pl_defaults_cap ? loft_pl_defaults_cap * 2 : 256;
        while (ncap <= idx) ncap *= 2;
        uint8_t **nd = (uint8_t **) realloc(loft_pl_defaults, ncap * sizeof *nd);
        size_t *nl = (size_t *) realloc(loft_pl_default_lens, ncap * sizeof *nl);
        if (!nd || !nl) return;
        memset(nd + loft_pl_defaults_cap, 0, (ncap - loft_pl_defaults_cap) * sizeof *nd);
        memset(nl + loft_pl_defaults_cap, 0, (ncap - loft_pl_defaults_cap) * sizeof *nl);
        loft_pl_defaults = nd;
        loft_pl_default_lens = nl;
        loft_pl_defaults_cap = ncap;
    }
    free(loft_pl_defaults[idx]);
    loft_pl_defaults[idx] = 0;
    loft_pl_default_lens[idx] = 0;
    if (n > 0 && bytes) {
        uint8_t *cp = (uint8_t *) malloc((size_t) n);
        if (cp) {
            memcpy(cp, bytes, (size_t) n);
            loft_pl_defaults[idx] = cp;
            loft_pl_default_lens[idx] = (size_t) n;
        }
    }
}

/* ── Shared word wait / wake ── */

static void loft_pl_futex_wake(uint32_t *word) {
#ifdef __linux__
    (void) syscall(SYS_futex, word, FUTEX_WAKE, 1, 0, 0, 0);
#else
    (void) word;
#endif
}

static void loft_pl_futex_wait(uint32_t *word, uint32_t expect, int timeout_ms) {
#ifdef __linux__
    if (timeout_ms >= 0) {
        struct timespec ts;
        ts.tv_sec = timeout_ms / 1000;
        ts.tv_nsec = (long) (timeout_ms % 1000) * 1000000L;
        (void) syscall(SYS_futex, word, FUTEX_WAIT, expect, &ts, 0, 0);
    } else {
        (void) syscall(SYS_futex, word, FUTEX_WAIT, expect, 0, 0, 0);
    }
#else
    int loops = timeout_ms >= 0 ? (timeout_ms * 5) : 250;
    for (int i = 0; i < loops; i++) {
        if (__atomic_load_n(word, __ATOMIC_SEQ_CST) != expect) return;
        struct timespec ts = { 0, 200000L };
        nanosleep(&ts, 0);
    }
#endif
}

static uint32_t loft_pl_wire_get(const loft_pl_wire *w, size_t off) {
    return __atomic_load_n((const uint32_t *) (w->base + off), __ATOMIC_SEQ_CST);
}
static void loft_pl_wire_put(loft_pl_wire *w, size_t off, uint32_t v) {
    __atomic_store_n((uint32_t *) (w->base + off), v, __ATOMIC_SEQ_CST);
}

static void loft_pl_wire_publish(loft_pl_wire *w, size_t seq_off, size_t slp_off, uint32_t seq) {
    loft_pl_wire_put(w, seq_off, seq);
    if (loft_pl_wire_get(w, slp_off) != 0) loft_pl_futex_wake((uint32_t *) (w->base + seq_off));
}

static int loft_pl_worker_alive(loft_pl_worker *w) {
    if (w->is_remote) return 1;
    if (w->child_pid <= 0 || w->child_reaped) return 0;
    int st = 0;
    pid_t r = waitpid(w->child_pid, &st, WNOHANG);
    if (r == 0) return 1;
    if (r == w->child_pid || (r < 0 && errno == ECHILD)) {
        w->child_reaped = 1;
        return 0;
    }
    return 1;
}

static int loft_pl_wire_await_resp(loft_pl_worker *w, uint32_t last, uint32_t *out_seq) {
    uint32_t *seq = (uint32_t *) (w->wire.base + LOFT_PL_OFF_RESP_SEQ);
    uint32_t *slp = (uint32_t *) (w->wire.base + LOFT_PL_OFF_RESP_SLEEPERS);
    uint32_t spun = 0;
    for (;;) {
        uint32_t cur = __atomic_load_n(seq, __ATOMIC_SEQ_CST);
        if (cur != last) { *out_seq = cur; return 1; }
        if (spun < LOFT_PL_SPIN_BUDGET) { spun++; continue; }
        __atomic_fetch_add(slp, 1u, __ATOMIC_SEQ_CST);
        cur = __atomic_load_n(seq, __ATOMIC_SEQ_CST);
        if (cur != last) {
            __atomic_fetch_sub(slp, 1u, __ATOMIC_SEQ_CST);
            *out_seq = cur;
            return 1;
        }
        loft_pl_futex_wait(seq, cur, 50);
        __atomic_fetch_sub(slp, 1u, __ATOMIC_SEQ_CST);
        if (__atomic_load_n(seq, __ATOMIC_SEQ_CST) == last && !loft_pl_worker_alive(w)) return 0;
        spun = 0;
    }
}

static uint32_t loft_pl_wire_await_req(loft_pl_wire *w, uint32_t last, pid_t parent_pid) {
    uint32_t *seq = (uint32_t *) (w->base + LOFT_PL_OFF_REQ_SEQ);
    uint32_t *slp = (uint32_t *) (w->base + LOFT_PL_OFF_REQ_SLEEPERS);
    uint32_t spun = 0;
    for (;;) {
        uint32_t cur = __atomic_load_n(seq, __ATOMIC_SEQ_CST);
        if (cur != last) return cur;
        if (spun < LOFT_PL_SPIN_BUDGET) { spun++; continue; }
        __atomic_fetch_add(slp, 1u, __ATOMIC_SEQ_CST);
        cur = __atomic_load_n(seq, __ATOMIC_SEQ_CST);
        if (cur != last) {
            __atomic_fetch_sub(slp, 1u, __ATOMIC_SEQ_CST);
            return cur;
        }
        loft_pl_futex_wait(seq, cur, 200);
        __atomic_fetch_sub(slp, 1u, __ATOMIC_SEQ_CST);
        if (parent_pid > 1 && getppid() != parent_pid) _exit(0);
        spun = 0;
    }
}

static int loft_pl_wire_create(loft_pl_wire *w, const char *path) {
    memset(w, 0, sizeof *w);
    snprintf(w->path, sizeof w->path, "%s", path);
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) { loft_pl_set_err("cannot create wire %s: %s", path, strerror(errno)); return 0; }
    if (ftruncate(fd, (off_t) LOFT_PL_WIRE_BYTES) != 0) {
        loft_pl_set_err("cannot size wire %s: %s", path, strerror(errno));
        close(fd);
        unlink(path);
        return 0;
    }
    void *m = mmap(0, LOFT_PL_WIRE_BYTES, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (m == MAP_FAILED) {
        loft_pl_set_err("cannot mmap wire %s: %s", path, strerror(errno));
        unlink(path);
        return 0;
    }
    w->base = (uint8_t *) m;
    w->owner = 1;
    memset(w->base, 0, LOFT_PL_WIRE_BYTES);
    loft_pl_wire_put(w, LOFT_PL_OFF_PROTOCOL, LOFT_PL_PROTOCOL);
    loft_pl_wire_put(w, LOFT_PL_OFF_MAGIC, LOFT_PL_MAGIC);
    return 1;
}

static int loft_pl_wire_attach(loft_pl_wire *w, const char *path) {
    memset(w, 0, sizeof *w);
    snprintf(w->path, sizeof w->path, "%s", path);
    int fd = open(path, O_RDWR);
    if (fd < 0) { loft_pl_set_err("cannot open %s: %s", path, strerror(errno)); return 0; }
    void *m = mmap(0, LOFT_PL_WIRE_BYTES, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (m == MAP_FAILED) { loft_pl_set_err("cannot mmap %s: %s", path, strerror(errno)); return 0; }
    w->base = (uint8_t *) m;
    w->owner = 0;
    if (loft_pl_wire_get(w, LOFT_PL_OFF_MAGIC) != LOFT_PL_MAGIC) {
        loft_pl_set_err("%s is not a loft placement wire", path);
        munmap(w->base, LOFT_PL_WIRE_BYTES);
        w->base = 0;
        return 0;
    }
    uint32_t proto = loft_pl_wire_get(w, LOFT_PL_OFF_PROTOCOL);
    if (proto != LOFT_PL_PROTOCOL) {
        loft_pl_set_err("placement wire protocol %u but this worker speaks %u", (unsigned) proto, (unsigned) LOFT_PL_PROTOCOL);
        munmap(w->base, LOFT_PL_WIRE_BYTES);
        w->base = 0;
        return 0;
    }
    return 1;
}

static void loft_pl_wire_close(loft_pl_wire *w) {
    if (w->base) {
        munmap(w->base, LOFT_PL_WIRE_BYTES);
        w->base = 0;
    }
    if (w->owner && w->path[0]) unlink(w->path);
    w->path[0] = 0;
}

/* ── Arenas ── */

#ifndef LOFT_MAPPED_STORE
static int loft_map_resize(loft_cx *cx, loft_store_t *s, uint32_t words) {
    (void) cx;
    uint64_t bytes = (uint64_t) words * 8u;
    munmap(s->buf, s->mapped);
    int ok = ftruncate((int) s->map_file, (off_t) bytes) == 0;
    size_t len = ok ? (size_t) bytes : s->mapped;
    void *v = mmap(0, len, PROT_READ | PROT_WRITE, MAP_SHARED, (int) s->map_file, 0);
    if (v == MAP_FAILED) { fputs("loft: a store bound to a file lost its mapping\n", stderr); abort(); }
    s->buf = (uint8_t *) v;
    s->mapped = len;
    if (ok) s->size = words;
    return ok;
}

static void loft_st_close_mapped(loft_cx *cx, loft_store_t *s) {
    (void) cx;
    if (!s->mapped) return;
    munmap(s->buf, s->mapped);
    close((int) s->map_file);
    s->buf = 0;
    s->size = 0;
    s->mapped = 0;
    s->map_file = 0;
}

static int loft_st_open_mapped(loft_cx *cx, loft_store_t *s, const char *path, int read_surface) {
    int fd = open(path, O_RDWR | O_CREAT, 0666);
    if (fd < 0) return 0;
    struct stat st_info;
    if (fstat(fd, &st_info) != 0 || (uint64_t) st_info.st_size / 8u > (uint64_t) INT32_MAX) {
        close(fd);
        return 0;
    }
    int64_t n = (int64_t) st_info.st_size;
    int fresh = (uint64_t) n / 8u < LOFT_MIN_BOUND_WORDS;
    if (fresh) {
        if (ftruncate(fd, 8192) != 0) { close(fd); return 0; }
        n = 8192;
    }
    void *v = mmap(0, (size_t) n, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (v == MAP_FAILED) { close(fd); return 0; }
    uint8_t *b = (uint8_t *) v;
    if (!fresh) {
        uint32_t sig = 0;
        memcpy(&sig, b, 4);
        if (sig != LOFT_ST_SIGNATURE) {
            munmap(b, (size_t) n);
            close(fd);
            return -1;
        }
    }
    loft_map_resize_hook = loft_map_resize;
    loft_map_release_hook = loft_st_close_mapped;
    loft_h_reshaped(cx, s);
    s->buf = b;
    s->size = (uint32_t) ((size_t) n / 8u);
    s->mapped = (size_t) n;
    s->map_file = (intptr_t) fd;
    s->live = 1;
    s->read_only = 0;
    LOFT_SET_KNOWN(*s, 0xFFFF);
    s->defined = 1;
    s->no_park = 1;
    s->lazy = 0;
    s->nplaced = 0;
    s->needs_coalesce = 0;
    s->claimed_end = 0;
    s->free_root = 0;
    s->wild = 0;
    s->dead_words = 0;
    loft_bits_clear(cx, &s->claims);
    loft_bits_clear(cx, &s->referenced);
    loft_bits_clear(cx, &s->removed);
    loft_bits_clear(cx, &s->lazy_free);
    loft_parked_clear(cx, s);
    if (fresh) {
        loft_st_init(cx, s);
    } else if (read_surface) {
        s->read_only = 1;
    } else {
        uint32_t one = 1;
        memcpy(s->buf + 4, &one, 4);
        loft_st_resync(cx, s);
    }
    return 1;
}
#endif

static int loft_pl_arena_create(loft_cx *cx, loft_pl_arena *a, const char *path) {
    memset(a, 0, sizeof *a);
    a->bound_slot = -1;
    snprintf(a->path, sizeof a->path, "%s", path);
    unlink(path);
    if (loft_st_open_mapped(cx, &a->st, path, 0) != 1) {
        loft_pl_set_err("cannot create call arena %s", path);
        return 0;
    }
    a->owner = 1;
    a->open = 1;
    return 1;
}

static int loft_pl_arena_attach(loft_cx *cx, loft_pl_arena *a, const char *path) {
    memset(a, 0, sizeof *a);
    a->bound_slot = -1;
    snprintf(a->path, sizeof a->path, "%s", path);
    if (access(path, F_OK) != 0) {
        loft_pl_set_err("no call arena at %s", path);
        return 0;
    }
    if (loft_st_open_mapped(cx, &a->st, path, 0) != 1) {
        loft_pl_set_err("%s is not usable as a call arena", path);
        return 0;
    }
    a->owner = 0;
    a->open = 1;
    return 1;
}

static void loft_pl_arena_free_bits(loft_store_t *s) {
    free(s->claims.bits); s->claims.bits = 0; s->claims.cap = s->claims.nwords = s->claims.live = 0;
    free(s->referenced.bits); s->referenced.bits = 0; s->referenced.cap = s->referenced.nwords = s->referenced.live = 0;
    free(s->removed.bits); s->removed.bits = 0; s->removed.cap = s->removed.nwords = s->removed.live = 0;
    free(s->lazy_free.bits); s->lazy_free.bits = 0; s->lazy_free.cap = s->lazy_free.nwords = s->lazy_free.live = 0;
    free(s->parked_set.bits); s->parked_set.bits = 0; s->parked_set.cap = s->parked_set.nwords = s->parked_set.live = 0;
    free(s->placed); s->placed = 0; s->nplaced = s->placed_cap = 0;
}

static void loft_pl_arena_close(loft_cx *cx, loft_pl_arena *a) {
    if (!a->open) return;
    loft_st_close_mapped(cx, &a->st);
    loft_pl_arena_free_bits(&a->st);
    if (a->owner && a->path[0]) unlink(a->path);
    a->open = 0;
    a->path[0] = 0;
}

static uint16_t loft_pl_arena_bind(loft_cx *cx, loft_pl_arena *a) {
    uint16_t nr = (uint16_t) loft_store_make(cx, 0);
    loft_store_t *s = &cx->stores[nr];
    loft_heap_moved(cx, s, s->size, 0);
    free(s->buf);
    s->buf = 0;
    s->size = 0;
    loft_store_t saved = *s;
    *s = a->st;
    s->live = 1;
    a->st = saved;
    a->bound_slot = (int) nr;
    return nr;
}

static void loft_pl_arena_unbind(loft_cx *cx, loft_pl_arena *a) {
    if (a->bound_slot < 0) return;
    uint16_t nr = (uint16_t) a->bound_slot;
    loft_store_t *s = &cx->stores[nr];
    loft_store_t cur = *s;
    *s = a->st;
    a->st = cur;
    a->bound_slot = -1;
    s->mapped = 0;
    s->map_file = 0;
    s->size = 4;
    loft_heap_moved(cx, s, 0, 4);
    s->buf = (uint8_t *) malloc(32);
    if (!s->buf) abort();
    loft_store_drop(cx, nr);
}

static void loft_pl_arena_reset(loft_cx *cx, loft_pl_arena *a) {
    loft_st_init(cx, &a->st);
}
static void loft_pl_arena_resync(loft_cx *cx, loft_pl_arena *a) {
    loft_st_resync(cx, &a->st);
}

static int loft_pl_arena_remap(loft_cx *cx, loft_pl_arena *a, uint32_t words) {
    if (words == 0 || a->st.size == words) return 1;
    loft_st_close_mapped(cx, &a->st);
    return loft_st_open_mapped(cx, &a->st, a->path, 0) == 1;
}

static const uint8_t *loft_pl_arena_image(loft_cx *cx, loft_pl_arena *a, size_t *len_out) {
    loft_usage u = loft_st_usage(cx, &a->st);
    uint32_t w = u.walk_complete ? (u.live_end_words > 2 ? u.live_end_words : 2) : a->st.size;
    if (w > a->st.size) w = a->st.size;
    *len_out = (size_t) w * 8;
    return a->st.buf;
}

static uint32_t loft_pl_image_tail(loft_cx *cx, const loft_store_t *s, uint32_t words) {
    uint32_t end = words < s->size ? words : s->size;
    uint32_t pos = LOFT_ST_PRIMARY;
    while (pos < end) {
        int32_t h = loft_st_i32(cx, s, pos, 0);
        uint32_t sz = h < 0 ? (uint32_t) -(int64_t) h : (uint32_t) h;
        if (sz == 0) return end;
        if (pos + sz > end) return h < 0 ? pos : end;
        pos += sz;
    }
    return end;
}

static void loft_pl_arena_load_image(loft_cx *cx, loft_pl_arena *a, const uint8_t *bytes, size_t n) {
    if (n < 16) return;
    uint32_t words = (uint32_t) (n / 8);
    if (words < LOFT_ST_PRIMARY + 1u) words = LOFT_ST_PRIMARY + 1u;
    if (words > a->st.size) (void) loft_map_resize(cx, &a->st, words);
    size_t cp = n < (size_t) a->st.size * 8 ? n : (size_t) a->st.size * 8;
    memcpy(a->st.buf, bytes, cp);
    uint32_t tail = loft_pl_image_tail(cx, &a->st, words);
    if (tail < a->st.size) loft_set_free_header(cx, &a->st, tail, (int32_t) (a->st.size - tail));
    a->st.free_root = 0;
    loft_st_resync(cx, &a->st);
}

/* ── Frame codec ── */

static int loft_pl_put_u32(loft_pl_frame *f, uint32_t v) {
    if (f->at + 4 > f->cap) return 0;
    memcpy(f->base + f->at, &v, 4);
    f->at += 4;
    return 1;
}
static int loft_pl_get_u32(loft_pl_frame *f, uint32_t *v) {
    if (f->at + 4 > f->cap) return 0;
    memcpy(v, f->base + f->at, 4);
    f->at += 4;
    return 1;
}
static int loft_pl_put_i64(loft_pl_frame *f, int64_t v) {
    if (f->at + 8 > f->cap) return 0;
    memcpy(f->base + f->at, &v, 8);
    f->at += 8;
    return 1;
}
static int loft_pl_get_i64(loft_pl_frame *f, int64_t *v) {
    if (f->at + 8 > f->cap) return 0;
    memcpy(v, f->base + f->at, 8);
    f->at += 8;
    return 1;
}
static int loft_pl_put_bytes(loft_pl_frame *f, const char *s, size_t n) {
    if (!loft_pl_put_u32(f, (uint32_t) n) || f->at + n > f->cap) return 0;
    if (n > 0) memcpy(f->base + f->at, s, n);
    f->at += n;
    return 1;
}
static int loft_pl_get_bytes(loft_pl_frame *f, const char **s, size_t *n) {
    uint32_t u = 0;
    if (!loft_pl_get_u32(f, &u) || f->at + (size_t) u > f->cap) return 0;
    *s = (const char *) (f->base + f->at);
    *n = (size_t) u;
    f->at += (size_t) u;
    return 1;
}

static int loft_pl_put_fault(loft_pl_frame *f, const char *msg, size_t msgl, const char *label, size_t labl,
                             const char *file, size_t filel, uint32_t line, uint32_t col,
                             const char *chain_nl, size_t chainl) {
    if (!loft_pl_put_bytes(f, msg, msgl) || !loft_pl_put_bytes(f, label, labl) ||
        !loft_pl_put_bytes(f, file, filel) || !loft_pl_put_u32(f, line) || !loft_pl_put_u32(f, col))
        return 0;
    uint32_t count = 0;
    for (size_t i = 0; i < chainl;) {
        size_t e = i;
        while (e < chainl && chain_nl[e] != '\n') e++;
        if (e > i) count++;
        i = e + 1;
    }
    if (!loft_pl_put_u32(f, count)) return 0;
    for (size_t i = 0; i < chainl;) {
        size_t e = i;
        while (e < chainl && chain_nl[e] != '\n') e++;
        if (e > i && !loft_pl_put_bytes(f, chain_nl + i, e - i)) return 0;
        i = e + 1;
    }
    return 1;
}

static int loft_pl_get_fault(loft_pl_frame *f) {
    const char *msg = 0, *lbl = 0, *file = 0;
    size_t msgl = 0, lbll = 0, filel = 0;
    uint32_t line = 0, col = 0, n = 0;
    if (!loft_pl_get_bytes(f, &msg, &msgl) || !loft_pl_get_bytes(f, &lbl, &lbll) ||
        !loft_pl_get_bytes(f, &file, &filel) || !loft_pl_get_u32(f, &line) ||
        !loft_pl_get_u32(f, &col) || !loft_pl_get_u32(f, &n))
        return 0;
    (void) lbl; (void) lbll;
    size_t cm = msgl < sizeof loft_pl_fault_msg_buf - 1 ? msgl : sizeof loft_pl_fault_msg_buf - 1;
    memcpy(loft_pl_fault_msg_buf, msg, cm);
    loft_pl_fault_msg_buf[cm] = 0;
    size_t cf = filel < sizeof loft_pl_fault_file_buf - 1 ? filel : sizeof loft_pl_fault_file_buf - 1;
    memcpy(loft_pl_fault_file_buf, file, cf);
    loft_pl_fault_file_buf[cf] = 0;
    loft_pl_fault_line_val = (int64_t) line;
    loft_pl_fault_col_val = col > 0 ? (int64_t) col : 1;
    size_t pos = 0;
    for (uint32_t i = 0; i < n; i++) {
        const char *fr = 0;
        size_t frl = 0;
        if (!loft_pl_get_bytes(f, &fr, &frl)) return 0;
        if (pos + frl + 2 < sizeof loft_pl_fault_chain_buf) {
            if (pos > 0) loft_pl_fault_chain_buf[pos++] = '\n';
            memcpy(loft_pl_fault_chain_buf + pos, fr, frl);
            pos += frl;
        }
    }
    loft_pl_fault_chain_buf[pos] = 0;
    return 1;
}

static void loft_pl_set_local_fault(const char *msg) {
    snprintf(loft_pl_fault_msg_buf, sizeof loft_pl_fault_msg_buf, "%s", msg);
    loft_pl_fault_file_buf[0] = 0;
    loft_pl_fault_chain_buf[0] = 0;
    loft_pl_fault_line_val = 0;
    loft_pl_fault_col_val = 1;
}

/* ── Socket framing for `remote` ── */

static int loft_pl_write_all(int fd, const uint8_t *p, size_t n) {
    size_t done = 0;
    while (done < n) {
#ifdef MSG_NOSIGNAL
        ssize_t w = send(fd, p + done, n - done, MSG_NOSIGNAL);
#else
        ssize_t w = write(fd, p + done, n - done);
#endif
        if (w < 0) {
            if (errno == EINTR) continue;
            return 0;
        }
        if (w == 0) return 0;
        done += (size_t) w;
    }
    return 1;
}

static int loft_pl_read_exact(int fd, uint8_t *p, size_t n) {
    size_t done = 0;
    while (done < n) {
        ssize_t r = read(fd, p + done, n - done);
        if (r < 0) {
            if (errno == EINTR) continue;
            return 0;
        }
        if (r == 0) return 0;
        done += (size_t) r;
    }
    return 1;
}

static int loft_pl_put_msg(int fd, const uint8_t *const *parts, const size_t *lens, int nparts) {
    size_t body = 0;
    for (int i = 0; i < nparts; i++) body += 4 + lens[i];
    if (body > LOFT_PL_MAX_MSG_BYTES) return 0;
    uint8_t *buf = (uint8_t *) malloc(4 + body);
    if (!buf) return 0;
    uint32_t tot = (uint32_t) body;
    memcpy(buf, &tot, 4);
    size_t at = 4;
    for (int i = 0; i < nparts; i++) {
        uint32_t pl = (uint32_t) lens[i];
        memcpy(buf + at, &pl, 4);
        at += 4;
        if (pl > 0) memcpy(buf + at, parts[i], pl);
        at += pl;
    }
    int ok = loft_pl_write_all(fd, buf, 4 + body);
    free(buf);
    return ok;
}

static uint8_t *loft_pl_get_msg(int fd, int nparts, const uint8_t **out_p, size_t *out_l, char *why, size_t why_cap) {
    uint8_t hdr[4];
    if (!loft_pl_read_exact(fd, hdr, 4)) {
        snprintf(why, why_cap, "unexpected end of stream");
        return 0;
    }
    uint32_t tot = 0;
    memcpy(&tot, hdr, 4);
    if (tot > LOFT_PL_MAX_MSG_BYTES) {
        snprintf(why, why_cap, "message of %u bytes exceeds the %u-byte placement limit",
                 (unsigned) tot, (unsigned) LOFT_PL_MAX_MSG_BYTES);
        return 0;
    }
    uint8_t *buf = (uint8_t *) malloc(tot ? tot : 1);
    if (!buf) { snprintf(why, why_cap, "out of memory"); return 0; }
    if (tot > 0 && !loft_pl_read_exact(fd, buf, tot)) {
        free(buf);
        snprintf(why, why_cap, "unexpected end of stream");
        return 0;
    }
    size_t at = 0;
    for (int i = 0; i < nparts; i++) {
        if (at + 4 > (size_t) tot) {
            free(buf);
            snprintf(why, why_cap, "truncated placement message");
            return 0;
        }
        uint32_t pl = 0;
        memcpy(&pl, buf + at, 4);
        at += 4;
        if (at + (size_t) pl > (size_t) tot) {
            free(buf);
            snprintf(why, why_cap, "truncated placement message");
            return 0;
        }
        out_p[i] = buf + at;
        out_l[i] = (size_t) pl;
        at += (size_t) pl;
    }
    return buf;
}

/* ── Arena record helpers (`arena::alloc_value`, `mint_value`, `copy_value`, `names_a_record`) ── */

static int loft_pl_is_null(loft_ref r) { return r.store_nr == 0xFFFF; }
static int loft_pl_names_rec(loft_ref r) { return r.store_nr != 0xFFFF && r.rec != 0; }
static int loft_pl_same_rec(loft_ref a, loft_ref b) {
    return a.store_nr == b.store_nr && a.rec == b.rec && a.pos == b.pos;
}

static loft_ref loft_pl_read_stack_ref(loft_cx *cx, int64_t stk, int64_t off) {
    loft_store_t *s = &cx->stores[stk];
    uint32_t p = 8u + (uint32_t) off;
    loft_ref r = {
        (uint16_t) loft_u32(cx, s, LOFT_ST_PRIMARY, p),
        loft_u32(cx, s, LOFT_ST_PRIMARY, p + 4),
        loft_u32(cx, s, LOFT_ST_PRIMARY, p + 8),
        0
    };
    return r;
}

static void loft_pl_write_stack_ref(loft_cx *cx, int64_t stk, int64_t off, loft_ref r) {
    loft_store_t *s = &cx->stores[stk];
    uint32_t p = 8u + (uint32_t) off;
    loft_set_u32(cx, s, LOFT_ST_PRIMARY, p, (uint32_t) r.store_nr);
    loft_set_u32(cx, s, LOFT_ST_PRIMARY, p + 4, r.rec);
    loft_set_u32(cx, s, LOFT_ST_PRIMARY, p + 8, r.pos);
}

static loft_ref loft_pl_alloc_value(loft_cx *cx, uint16_t store_nr, uint16_t tp) {
    uint32_t sz = (loft_T && tp < loft_T_n) ? loft_T[tp].size : 8;
    if ((size_t) tp < loft_pl_defaults_cap && loft_pl_default_lens[tp] > sz)
        sz = (uint32_t) loft_pl_default_lens[tp];
    loft_store_t *s = &cx->stores[store_nr];
    uint32_t words = 1u + (sz + 7u) / 8u;
    uint32_t rec = loft_st_claim(cx, s, words);
    s = &cx->stores[store_nr];
    LOFT_SET_KNOWN(*s, tp);
    loft_set_u32(cx, s, rec, 4, (uint32_t) tp);
    memset(loft_at(cx, s, rec, 8), 0, (size_t) (words - 1u) * 8u);
    if ((size_t) tp < loft_pl_defaults_cap && loft_pl_defaults[tp] && loft_pl_default_lens[tp] > 0)
        memcpy(loft_at(cx, s, rec, 8), loft_pl_defaults[tp], loft_pl_default_lens[tp]);
    loft_ref r = { store_nr, rec, 8, 0 };
    return r;
}

static loft_ref loft_pl_mint_value(loft_cx *cx, uint16_t tp) {
    uint16_t nr = (uint16_t) loft_store_make(cx, 0);
    (void) loft_pl_alloc_value(cx, nr, tp);
    loft_ref r = { nr, 1, 8, 0 };
    return r;
}

static void loft_pl_copy_value(loft_cx *cx, loft_ref dst, loft_ref src, uint16_t tp) {
    if (loft_pl_is_null(src) || loft_pl_same_rec(dst, src)) return;
    if (!loft_T || tp >= loft_T_n) return;
    uint32_t sz = loft_T[tp].size;
    loft_remove_claims(cx, loft_T, tp, dst);
    if (sz > 0)
        memcpy(loft_at(cx, loft_store_of(cx, dst), dst.rec, dst.pos),
               loft_at(cx, loft_store_of(cx, src), src.rec, src.pos), sz);
    loft_copy_claims(cx, loft_T, tp, src, dst);
}

/* ── Caller exchange (`exchange_local` / `exchange_remote`) ── */

static int loft_pl_exchange(loft_cx *cx, loft_pl_worker *w, const uint8_t *req, size_t req_len, const char *func,
                            loft_pl_frame *resp_out) {
    if (w->dead) {
        char buf[512];
        snprintf(buf, sizeof buf, "library '%s' is gone", w->name);
        loft_pl_set_local_fault(buf);
        return 0;
    }
    w->seq++;
    uint32_t seq = w->seq;
    if (!w->is_remote) {
        memcpy(w->wire.base + LOFT_PL_OFF_PAYLOAD, req, req_len);
        loft_pl_wire_publish(&w->wire, LOFT_PL_OFF_REQ_SEQ, LOFT_PL_OFF_REQ_SLEEPERS, seq);
        uint32_t got_seq = 0;
        if (!loft_pl_wire_await_resp(w, seq - 1u, &got_seq)) {
            w->dead = 1;
            char buf[512];
            snprintf(buf, sizeof buf, "library '%s' worker died during the call to '%s'",
                     w->name, func[0] ? func : "<load>");
            loft_pl_set_local_fault(buf);
            return 0;
        }
        resp_out->base = w->wire.base + LOFT_PL_OFF_PAYLOAD;
        resp_out->at = 0;
        resp_out->cap = LOFT_PL_PAYLOAD_BYTES;
        uint32_t status = 0, ret_w = 0, arg_w = 0;
        if (!loft_pl_get_u32(resp_out, &status) || !loft_pl_get_u32(resp_out, &ret_w) || !loft_pl_get_u32(resp_out, &arg_w)) {
            char buf[512];
            snprintf(buf, sizeof buf, "malformed response frame from '%s'", w->name);
            loft_pl_set_local_fault(buf);
            return 0;
        }
        if (status == LOFT_PL_RESP_ERR) {
            if (!loft_pl_get_fault(resp_out)) loft_pl_set_local_fault("malformed error frame");
            return 0;
        }
        if (status != LOFT_PL_RESP_OK) {
            char buf[512];
            snprintf(buf, sizeof buf, "malformed response frame from '%s'", w->name);
            loft_pl_set_local_fault(buf);
            return 0;
        }
        if (!loft_pl_arena_remap(cx, &w->arg, arg_w) || !loft_pl_arena_remap(cx, &w->ret, ret_w)) {
            char buf[512];
            snprintf(buf, sizeof buf, "call arena of '%s' could not be remapped", w->name);
            loft_pl_set_local_fault(buf);
            return 0;
        }
        return 1;
    } else {
        size_t arg_len = 0;
        const uint8_t *arg_img = loft_pl_arena_image(cx, &w->arg, &arg_len);
        const uint8_t *parts[2] = { req, arg_img };
        size_t lens[2] = { req_len, arg_len };
        if (!loft_pl_put_msg(w->sock_fd, parts, lens, 2)) {
            w->dead = 1;
            char buf[1024];
            snprintf(buf, sizeof buf, "library '%s' at %s stopped answering during the call to '%s': write failed",
                     w->name, w->address, func[0] ? func : "<load>");
            loft_pl_set_local_fault(buf);
            return 0;
        }
        const uint8_t *rp[3] = { 0, 0, 0 };
        size_t rl[3] = { 0, 0, 0 };
        char why[256] = { 0 };
        uint8_t *raw = loft_pl_get_msg(w->sock_fd, 3, rp, rl, why, sizeof why);
        if (!raw) {
            w->dead = 1;
            char buf[1024];
            snprintf(buf, sizeof buf, "library '%s' at %s stopped answering during the call to '%s': %s",
                     w->name, w->address, func[0] ? func : "<load>", why);
            loft_pl_set_local_fault(buf);
            return 0;
        }
        loft_pl_arena_load_image(cx, &w->ret, rp[1], rl[1]);
        loft_pl_arena_load_image(cx, &w->arg, rp[2], rl[2]);
        free(w->last_body);
        w->last_body = (uint8_t *) malloc(rl[0] ? rl[0] : 1);
        if (!w->last_body) abort();
        if (rl[0]) memcpy(w->last_body, rp[0], rl[0]);
        w->last_len = rl[0];
        free(raw);

        resp_out->base = w->last_body;
        resp_out->at = 0;
        resp_out->cap = w->last_len;
        uint32_t status = 0, ret_w = 0, arg_w = 0;
        if (!loft_pl_get_u32(resp_out, &status) || !loft_pl_get_u32(resp_out, &ret_w) || !loft_pl_get_u32(resp_out, &arg_w)) {
            char buf[512];
            snprintf(buf, sizeof buf, "malformed response frame from '%s'", w->name);
            loft_pl_set_local_fault(buf);
            return 0;
        }
        if (status == LOFT_PL_RESP_ERR) {
            if (!loft_pl_get_fault(resp_out)) loft_pl_set_local_fault("malformed error frame");
            return 0;
        }
        if (status != LOFT_PL_RESP_OK) {
            char buf[512];
            snprintf(buf, sizeof buf, "malformed response frame from '%s'", w->name);
            loft_pl_set_local_fault(buf);
            return 0;
        }
        return 1;
    }
}

/* ── Caller lifecycle: reset, spawn, connect, layout, register, call ── */

static void loft_pl_close_worker(loft_cx *cx, loft_pl_worker *w) {
    if (!w->used) return;
    if (!w->is_remote) {
        if (!w->dead && w->wire.base) {
            loft_pl_frame f = { w->wire.base + LOFT_PL_OFF_PAYLOAD, 0, LOFT_PL_PAYLOAD_BYTES };
            if (loft_pl_put_u32(&f, LOFT_PL_REQ_SHUTDOWN))
                loft_pl_wire_publish(&w->wire, LOFT_PL_OFF_REQ_SEQ, LOFT_PL_OFF_REQ_SLEEPERS, ++w->seq);
        }
        if (w->child_pid > 0 && !w->child_reaped) {
            int st = 0;
            for (int i = 0; i < 20; i++) {
                if (waitpid(w->child_pid, &st, WNOHANG) != 0) { w->child_reaped = 1; break; }
                struct timespec ts = { 0, 2000000L };
                nanosleep(&ts, 0);
            }
            if (!w->child_reaped) {
                kill(w->child_pid, SIGKILL);
                (void) waitpid(w->child_pid, &st, 0);
                w->child_reaped = 1;
            }
        }
        loft_pl_wire_close(&w->wire);
    } else {
        if (w->sock_fd >= 0) close(w->sock_fd);
        w->sock_fd = -1;
        free(w->last_body);
        w->last_body = 0;
    }
    loft_pl_arena_close(cx, &w->arg);
    loft_pl_arena_close(cx, &w->ret);
    memset(w, 0, sizeof *w);
}

void loft_crt_pl_reset(void) {
    loft_cx *cx = &loft_main_cx;
    for (int i = 0; i < LOFT_PL_MAX_WORKERS; i++) loft_pl_close_worker(cx, &loft_pl_workers[i]);
    if (loft_pl_calls) memset(loft_pl_calls, 0, loft_pl_calls_cap * sizeof *loft_pl_calls);
}

static void loft_pl_scratch_dir(char *out, size_t cap) {
    const char *t = getenv("LOFT_TMPDIR");
    if (!t || !*t) t = getenv("TMPDIR");
    if (!t || !*t) t = "/tmp";
    snprintf(out, cap, "%s", t);
}

static int loft_pl_handshake(loft_cx *cx, loft_pl_worker *w) {
    uint8_t req[64];
    loft_pl_frame f = { req, 0, sizeof req };
    (void) loft_pl_put_u32(&f, LOFT_PL_REQ_CALL);
    (void) loft_pl_put_u32(&f, w->arg.st.size);
    (void) loft_pl_put_bytes(&f, "", 0);
    (void) loft_pl_put_u32(&f, 0);
    loft_pl_frame resp = { 0, 0, 0 };
    if (!loft_pl_exchange(cx, w, req, f.at, "", &resp)) return 0;
    uint32_t tag = 99;
    return loft_pl_get_u32(&resp, &tag) && tag == LOFT_PL_TAG_VOID;
}

int64_t loft_crt_pl_spawn(const char *nm, int64_t nml, const char *pkg, int64_t pkgl, const char *std_d, int64_t stdl,
                          const char *cwd, int64_t cwdl, const char *exe, int64_t exel) {
    loft_cx *cx = &loft_main_cx;
    int slot = -1;
    for (int i = 0; i < LOFT_PL_MAX_WORKERS; i++) if (!loft_pl_workers[i].used) { slot = i; break; }
    if (slot < 0) { loft_pl_set_err("too many placed libraries"); return -1; }
    loft_pl_worker *w = &loft_pl_workers[slot];
    memset(w, 0, sizeof *w);
    w->sock_fd = -1;
    snprintf(w->name, sizeof w->name, "%.*s", (int) nml, nm);

    char safe[256];
    size_t sl = (size_t) nml < sizeof safe - 1 ? (size_t) nml : sizeof safe - 1;
    for (size_t i = 0; i < sl; i++) {
        char c = nm[i];
        safe[i] = ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9')) ? c : '_';
    }
    safe[sl] = 0;

    char sdir[2048], wpath[4096], apath[4112], rpath[4112];
    loft_pl_scratch_dir(sdir, sizeof sdir);
    snprintf(wpath, sizeof wpath, "%s/loft-place-%d-%d-%s.wire", sdir, (int) getpid(), slot, safe);
    snprintf(apath, sizeof apath, "%s.arg", wpath);
    snprintf(rpath, sizeof rpath, "%s.ret", wpath);

    if (!loft_pl_wire_create(&w->wire, wpath) ||
        !loft_pl_arena_create(cx, &w->arg, apath) ||
        !loft_pl_arena_create(cx, &w->ret, rpath)) {
        w->used = 1;
        loft_pl_close_worker(cx, w);
        return -1;
    }

    char exe_s[4096], pkg_s[4096], std_s[4096], cwd_s[4096];
    snprintf(exe_s, sizeof exe_s, "%.*s", (int) exel, exe);
    snprintf(pkg_s, sizeof pkg_s, "%.*s", (int) pkgl, pkg);
    snprintf(std_s, sizeof std_s, "%.*s", (int) stdl, std_d);
    snprintf(cwd_s, sizeof cwd_s, "%.*s", (int) cwdl, cwd);

    pid_t pid = fork();
    if (pid < 0) {
        loft_pl_set_err("library '%s' declares placement = \"process\" but fork failed: %s", w->name, strerror(errno));
        w->used = 1;
        loft_pl_close_worker(cx, w);
        return -1;
    }
    if (pid == 0) {
        if (cwd_s[0] && chdir(cwd_s) != 0) _exit(126);
        char *argv_w[7];
        argv_w[0] = exe_s;
        argv_w[1] = (char *) "--lib-worker";
        argv_w[2] = wpath;
        argv_w[3] = pkg_s;
        argv_w[4] = (char *) "--default";
        argv_w[5] = std_s;
        argv_w[6] = 0;
        execv(exe_s, argv_w);
        _exit(127);
    }
    w->used = 1;
    w->child_pid = pid;
    if (!loft_pl_handshake(cx, w)) {
        loft_pl_set_err("library '%s' declares placement = \"process\" but its worker did not come up: %s",
                        w->name, loft_pl_fault_msg_buf);
        loft_pl_close_worker(cx, w);
        return -1;
    }
    return slot;
}

static int loft_pl_parse_host_port(const char *addr, size_t len, char *host, size_t hcap, char *port, size_t pcap) {
    const char *colon = 0;
    for (size_t i = 0; i < len; i++) if (addr[i] == ':') colon = addr + i;
    if (!colon) return 0;
    size_t hl = (size_t) (colon - addr);
    size_t pl = len - hl - 1;
    if (hl == 0 || pl == 0 || hl >= hcap || pl >= pcap) return 0;
    memcpy(host, addr, hl); host[hl] = 0;
    memcpy(port, colon + 1, pl); port[pl] = 0;
    return 1;
}

int64_t loft_crt_pl_connect(const char *nm, int64_t nml, const char *addr, int64_t addrl) {
    loft_cx *cx = &loft_main_cx;
    int slot = -1;
    for (int i = 0; i < LOFT_PL_MAX_WORKERS; i++) if (!loft_pl_workers[i].used) { slot = i; break; }
    if (slot < 0) { loft_pl_set_err("too many placed libraries"); return -1; }
    loft_pl_worker *w = &loft_pl_workers[slot];
    memset(w, 0, sizeof *w);
    w->is_remote = 1;
    w->sock_fd = -1;
    snprintf(w->name, sizeof w->name, "%.*s", (int) nml, nm);
    snprintf(w->address, sizeof w->address, "%.*s", (int) addrl, addr);

    char host[256], port[64];
    if (!loft_pl_parse_host_port(addr, (size_t) addrl, host, sizeof host, port, sizeof port)) {
        loft_pl_set_err("library '%s' declares placement = \"remote\" but %s could not be reached: invalid address",
                        w->name, w->address);
        return -1;
    }
    struct addrinfo hints, *res = 0;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    int gai = getaddrinfo(host, port, &hints, &res);
    if (gai != 0 || !res) {
        loft_pl_set_err("library '%s' declares placement = \"remote\" but %s could not be reached: %s",
                        w->name, w->address, gai_strerror(gai));
        return -1;
    }
    int fd = -1;
    int last_err = ECONNREFUSED;
    for (struct addrinfo *ai = res; ai; ai = ai->ai_next) {
        fd = socket(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
        if (fd < 0) continue;
        if (connect(fd, ai->ai_addr, ai->ai_addrlen) == 0) break;
        last_err = errno;
        close(fd);
        fd = -1;
    }
    freeaddrinfo(res);
    if (fd < 0) {
        loft_pl_set_err("library '%s' declares placement = \"remote\" but %s could not be reached: %s",
                        w->name, w->address, strerror(last_err));
        return -1;
    }
    int one = 1;
    (void) setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);

    char sdir[2048], apath[4096], rpath[4096];
    loft_pl_scratch_dir(sdir, sizeof sdir);
    snprintf(apath, sizeof apath, "%s/loft-remote-%d-%d.wire.arg", sdir, (int) getpid(), slot);
    snprintf(rpath, sizeof rpath, "%s/loft-remote-%d-%d.wire.ret", sdir, (int) getpid(), slot);
    w->sock_fd = fd;
    w->used = 1;
    if (!loft_pl_arena_create(cx, &w->arg, apath) || !loft_pl_arena_create(cx, &w->ret, rpath)) {
        loft_pl_close_worker(cx, w);
        return -1;
    }
    if (!loft_pl_handshake(cx, w)) {
        loft_pl_set_err("library '%s' at %s did not answer: %s", w->name, w->address, loft_pl_fault_msg_buf);
        loft_pl_close_worker(cx, w);
        return -1;
    }
    return slot;
}

int64_t loft_crt_pl_layout(int64_t w_idx, const char *fn, int64_t fnl, char *out, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
    if (w_idx < 0 || w_idx >= LOFT_PL_MAX_WORKERS || !loft_pl_workers[w_idx].used) return -1;
    loft_pl_worker *w = &loft_pl_workers[w_idx];
    uint8_t req[1024];
    loft_pl_frame f = { req, 0, sizeof req };
    char fn_s[256];
    snprintf(fn_s, sizeof fn_s, "%.*s", (int) fnl, fn);
    if (!loft_pl_put_u32(&f, LOFT_PL_REQ_LAYOUT) || !loft_pl_put_bytes(&f, fn, (size_t) fnl)) return -1;
    loft_pl_frame resp = { 0, 0, 0 };
    if (!loft_pl_exchange(cx, w, req, f.at, fn_s, &resp)) {
        loft_pl_set_err("%s", loft_pl_fault_msg_buf);
        return -1;
    }
    uint32_t tag = 0;
    const char *s = 0;
    size_t sl = 0;
    if (!loft_pl_get_u32(&resp, &tag) || tag != LOFT_PL_TAG_TEXT || !loft_pl_get_bytes(&resp, &s, &sl)) {
        loft_pl_set_err("malformed layout answer");
        return -1;
    }
    if (out && cap > 0 && (size_t) cap >= sl) memcpy(out, s, sl);
    return (int64_t) sl;
}

static int loft_pl_parse_params(const char *pspec, size_t pl, loft_pl_param *out, int max_p) {
    int n = 0;
    size_t i = 0;
    while (i < pl && n < max_p) {
        size_t e = i;
        while (e < pl && pspec[e] != ';') e++;
        if (e > i) {
            loft_pl_param p = { pspec[i], 0xFFFF, 0 };
            if ((p.kind == 'R' || p.kind == 'C') && i + 2 <= e && pspec[i + 1] == ':') {
                unsigned tp = 0, wr = 1;
                char tmp[64];
                size_t tl = e - (i + 2) < sizeof tmp - 1 ? e - (i + 2) : sizeof tmp - 1;
                memcpy(tmp, pspec + i + 2, tl);
                tmp[tl] = 0;
                if (p.kind == 'C') {
                    if (sscanf(tmp, "%u:%u", &tp, &wr) >= 1) { p.tp = (uint16_t) tp; p.written = (uint8_t) (wr != 0); }
                } else {
                    if (sscanf(tmp, "%u", &tp) == 1) p.tp = (uint16_t) tp;
                }
            }
            out[n++] = p;
        }
        i = e + 1;
    }
    return n;
}

void loft_crt_pl_register(int64_t def_nr, int64_t w_idx, const char *fn, int64_t fnl, const char *pspec, int64_t pl,
                          int64_t rkind, int64_t rtp) {
    if (def_nr < 0 || w_idx < 0 || w_idx >= LOFT_PL_MAX_WORKERS) return;
    size_t idx = (size_t) def_nr;
    if (idx >= loft_pl_calls_cap) {
        size_t ncap = loft_pl_calls_cap ? loft_pl_calls_cap * 2 : 512;
        while (ncap <= idx) ncap *= 2;
        loft_pl_call_entry *nc = (loft_pl_call_entry *) realloc(loft_pl_calls, ncap * sizeof *nc);
        if (!nc) abort();
        memset(nc + loft_pl_calls_cap, 0, (ncap - loft_pl_calls_cap) * sizeof *nc);
        loft_pl_calls = nc;
        loft_pl_calls_cap = ncap;
    }
    loft_pl_call_entry *c = &loft_pl_calls[idx];
    memset(c, 0, sizeof *c);
    c->active = 1;
    c->worker_idx = (int) w_idx;
    snprintf(c->func, sizeof c->func, "%.*s", (int) fnl, fn);
    c->n_params = loft_pl_parse_params(pspec, (size_t) pl, c->params, 64);
    c->ret_kind = (int) rkind;
    c->ret_tp = (uint16_t) rtp;
}

typedef struct {
    uint32_t tag;
    int64_t i;
    double f;
    const char *s;
    size_t sl;
    loft_ref r;
} loft_pl_val;

typedef struct {
    int wire_slot;
    loft_ref caller;
    uint16_t tp;
    uint8_t written;
} loft_pl_comp_arg;

int64_t loft_crt_pl_call(int64_t def_nr, int64_t stk, int64_t *sp_io, int64_t sp_n) {
    loft_cx *cx = &loft_main_cx;
    if (sp_n < 1 || def_nr < 0 || (size_t) def_nr >= loft_pl_calls_cap || !loft_pl_calls[def_nr].active) {
        loft_pl_set_local_fault("unregistered placed call");
        return 1;
    }
    loft_pl_call_entry *ce = &loft_pl_calls[def_nr];
    loft_pl_worker *w = &loft_pl_workers[ce->worker_idx];
    int64_t sp = sp_io[0];
    int64_t frame_bytes = 0;
    for (int i = 0; i < ce->n_params; i++) {
        char k = ce->params[i].kind;
        frame_bytes += (k == 'T' || k == 'W' || k == 'R' || k == 'C') ? 16 : 8;
    }
    int64_t args_base = sp - frame_bytes;
    if (args_base < 0) {
        loft_pl_set_local_fault("placed call stack underflow");
        return 1;
    }

    loft_pl_val wargs[64];
    int n_wargs = 0;
    loft_pl_comp_arg comp[64];
    int n_comp = 0;
    loft_ref work_buf = { 0xFFFF, 0, 0, 0 }, ret_buf = { 0xFFFF, 0, 0, 0 };
    int has_work_buf = 0, has_ret_buf = 0;
    char *owned_strs[64] = { 0 };
    int n_owned_strs = 0;

    int64_t at = args_base;
    for (int i = 0; i < ce->n_params; i++) {
        loft_pl_param p = ce->params[i];
        const uint8_t *q = loft_crt_slot_at(cx, stk, at);
        loft_pl_val v;
        memset(&v, 0, sizeof v);
        if (p.kind == 'I') {
            v.tag = LOFT_PL_TAG_INT;
            memcpy(&v.i, q, 8);
            wargs[n_wargs++] = v;
            at += 8;
        } else if (p.kind == 'B') {
            v.tag = LOFT_PL_TAG_BOOL;
            v.i = (*q != 0) ? 1 : 0;
            wargs[n_wargs++] = v;
            at += 8;
        } else if (p.kind == 'S') {
            v.tag = LOFT_PL_TAG_FLOAT;
            v.f = loft_crt_stack_get_float(stk, at, 1);
            wargs[n_wargs++] = v;
            at += 8;
        } else if (p.kind == 'T') {
            loft_str sv;
            memcpy(&sv, q, sizeof sv);
            v.tag = LOFT_PL_TAG_TEXT;
            if (loft_str_is_null(cx, sv) || sv.len == 0) {
                v.s = "";
                v.sl = 0;
            } else {
                char *cp = (char *) malloc(sv.len);
                if (!cp) abort();
                memcpy(cp, sv.p, sv.len);
                owned_strs[n_owned_strs++] = cp;
                v.s = cp;
                v.sl = sv.len;
            }
            wargs[n_wargs++] = v;
            at += 16;
        } else if (p.kind == 'W') {
            work_buf = loft_pl_read_stack_ref(cx, stk, at);
            has_work_buf = 1;
            at += 16;
        } else if (p.kind == 'R') {
            ret_buf = loft_pl_read_stack_ref(cx, stk, at);
            has_ret_buf = 1;
            at += 16;
        } else if (p.kind == 'C') {
            loft_ref cr = loft_pl_read_stack_ref(cx, stk, at);
            comp[n_comp++] = (loft_pl_comp_arg) { n_wargs, cr, p.tp, p.written };
            v.tag = LOFT_PL_TAG_NULLREF;
            v.r = (loft_ref) { 0xFFFF, 0, 0, 0 };
            wargs[n_wargs++] = v;
            at += 16;
        }
    }
    sp = args_base;

    /* Mint compound destination BEFORE binding arenas (`LOFT_STRICT_STORES`). */
    loft_ref comp_dest = { 0xFFFF, 0, 0, 0 };
    int minted_comp_dest = 0;
    if (ce->ret_kind == LOFT_PL_RET_COMPOUND) {
        if (has_ret_buf && loft_pl_names_rec(ret_buf)) {
            comp_dest = ret_buf;
        } else {
            comp_dest = loft_pl_mint_value(cx, ce->ret_tp);
            minted_comp_dest = 1;
        }
    }

    loft_pl_arena_reset(cx, &w->arg);
    if (n_comp > 0) {
        uint16_t arg_nr = loft_pl_arena_bind(cx, &w->arg);
        loft_ref seen_src[64], seen_dst[64];
        int n_seen = 0;
        for (int i = 0; i < n_comp; i++) {
            loft_ref src = comp[i].caller;
            if (loft_pl_is_null(src)) continue;
            loft_ref dst = { 0xFFFF, 0, 0, 0 };
            int found = 0;
            for (int j = 0; j < n_seen; j++) {
                if (loft_pl_same_rec(seen_src[j], src)) { dst = seen_dst[j]; found = 1; break; }
            }
            if (!found) {
                dst = loft_pl_alloc_value(cx, arg_nr, comp[i].tp);
                if (loft_pl_names_rec(src)) loft_pl_copy_value(cx, dst, src, comp[i].tp);
                seen_src[n_seen] = src;
                seen_dst[n_seen] = dst;
                n_seen++;
            }
            wargs[comp[i].wire_slot].tag = LOFT_PL_TAG_REF;
            wargs[comp[i].wire_slot].r = dst;
        }
        loft_pl_arena_unbind(cx, &w->arg);
    }

    uint8_t *req = (uint8_t *) malloc(LOFT_PL_PAYLOAD_BYTES);
    if (!req) abort();
    loft_pl_frame rf = { req, 0, LOFT_PL_PAYLOAD_BYTES };
    int built = loft_pl_put_u32(&rf, LOFT_PL_REQ_CALL) &&
                loft_pl_put_u32(&rf, w->arg.st.size) &&
                loft_pl_put_bytes(&rf, ce->func, strlen(ce->func)) &&
                loft_pl_put_u32(&rf, (uint32_t) n_wargs);
    for (int i = 0; built && i < n_wargs; i++) {
        loft_pl_val *v = &wargs[i];
        if (!loft_pl_put_u32(&rf, v->tag)) { built = 0; break; }
        if (v->tag == LOFT_PL_TAG_BOOL || v->tag == LOFT_PL_TAG_INT) built = loft_pl_put_i64(&rf, v->i);
        else if (v->tag == LOFT_PL_TAG_FLOAT) {
            int64_t fb = 0;
            memcpy(&fb, &v->f, 8);
            built = loft_pl_put_i64(&rf, fb);
        } else if (v->tag == LOFT_PL_TAG_TEXT) built = loft_pl_put_bytes(&rf, v->s, v->sl);
        else if (v->tag == LOFT_PL_TAG_REF) built = loft_pl_put_u32(&rf, v->r.rec) && loft_pl_put_u32(&rf, v->r.pos);
    }
    for (int i = 0; i < n_owned_strs; i++) free(owned_strs[i]);
    if (!built) {
        free(req);
        if (minted_comp_dest) loft_free_ref(cx, comp_dest);
        char buf[512];
        snprintf(buf, sizeof buf, "call to '%s' does not fit the placement wire", ce->func);
        loft_pl_set_local_fault(buf);
        return 1;
    }

    loft_pl_frame resp = { 0, 0, 0 };
    int ok = loft_pl_exchange(cx, w, req, rf.at, ce->func, &resp);
    free(req);

    if (!ok) {
        if (minted_comp_dest) loft_free_ref(cx, comp_dest);
        /* Verify caller's compound arguments survived untouched (`verify_graph_ok`). */
        int intact = 1;
        if (loft_T && loft_T_n > 0) {
            for (int i = 0; i < n_comp; i++) {
                if (loft_pl_names_rec(comp[i].caller) && !loft_store_verify(cx, loft_T, loft_T_n, comp[i].caller)) {
                    intact = 0;
                    break;
                }
            }
        }
        if (!intact) {
            size_t ml = strlen(loft_pl_fault_msg_buf);
            snprintf(loft_pl_fault_msg_buf + ml, sizeof loft_pl_fault_msg_buf - ml,
                     " \xe2\x80\x94 AND this program's own stores did not survive it");
        }
        return 1;
    }

    uint16_t arg_nr = loft_pl_arena_bind(cx, &w->arg);
    uint16_t ret_nr = loft_pl_arena_bind(cx, &w->ret);

    uint32_t rtag = 99;
    int decode_ok = loft_pl_get_u32(&resp, &rtag);
    int64_t ans_i = 0;
    double ans_f = 0.0;
    const char *ans_s = "";
    size_t ans_sl = 0;
    loft_ref ans_r = { 0xFFFF, 0, 0, 0 };

    if (decode_ok) {
        if (rtag == LOFT_PL_TAG_VOID) {}
        else if (rtag == LOFT_PL_TAG_BOOL || rtag == LOFT_PL_TAG_INT) decode_ok = loft_pl_get_i64(&resp, &ans_i);
        else if (rtag == LOFT_PL_TAG_FLOAT) {
            int64_t fb = 0;
            decode_ok = loft_pl_get_i64(&resp, &fb);
            memcpy(&ans_f, &fb, 8);
        } else if (rtag == LOFT_PL_TAG_TEXT) decode_ok = loft_pl_get_bytes(&resp, &ans_s, &ans_sl);
        else if (rtag == LOFT_PL_TAG_NULLREF) ans_r = (loft_ref) { 0xFFFF, 0, 0, 0 };
        else if (rtag == LOFT_PL_TAG_REF) {
            uint32_t rr = 0, rp = 0;
            decode_ok = loft_pl_get_u32(&resp, &rr) && loft_pl_get_u32(&resp, &rp);
            ans_r = (loft_ref) { ret_nr, rr, rp, 0 };
        } else decode_ok = 0;
    }

    if (!decode_ok) {
        loft_pl_arena_unbind(cx, &w->ret);
        loft_pl_arena_unbind(cx, &w->arg);
        if (minted_comp_dest) loft_free_ref(cx, comp_dest);
        loft_pl_set_local_fault("malformed response value");
        return 1;
    }

    /* Copy back mutable compound arguments (`written != 0`). */
    loft_ref done_dst[64];
    int n_done = 0;
    for (int i = 0; i < n_comp; i++) {
        if (!comp[i].written || !loft_pl_names_rec(comp[i].caller)) continue;
        int already = 0;
        for (int j = 0; j < n_done; j++) if (loft_pl_same_rec(done_dst[j], comp[i].caller)) { already = 1; break; }
        if (already) continue;
        loft_pl_val *wv = &wargs[comp[i].wire_slot];
        if (wv->tag == LOFT_PL_TAG_REF) {
            loft_ref src = { arg_nr, wv->r.rec, wv->r.pos, 0 };
            loft_pl_copy_value(cx, comp[i].caller, src, comp[i].tp);
            done_dst[n_done++] = comp[i].caller;
        }
    }

    /* Deliver return value onto caller's stack. */
    if (ce->ret_kind == LOFT_PL_RET_VOID) {
        /* push nothing */
    } else if (ce->ret_kind == LOFT_PL_RET_INT) {
        memcpy(loft_crt_slot_at(cx, stk, sp), &ans_i, 8);
        sp += 8;
    } else if (ce->ret_kind == LOFT_PL_RET_BOOL) {
        uint64_t bv = ans_i != 0 ? 1u : 0u;
        memcpy(loft_crt_slot_at(cx, stk, sp), &bv, 8);
        sp += 8;
    } else if (ce->ret_kind == LOFT_PL_RET_SINGLE) {
        loft_crt_stack_put_float(stk, sp, &ans_f, 1, 1);
        sp += 8;
    } else if (ce->ret_kind == LOFT_PL_RET_TEXT) {
        const char *tp = ans_s;
        size_t tl = ans_sl;
        if (rtag == LOFT_PL_TAG_REF && ans_r.pos == LOFT_PL_TEXT_IN_ARENA) {
            loft_str parked = loft_store_str(cx, &cx->stores[ret_nr], ans_r.rec);
            tp = loft_str_is_null(cx, parked) ? "" : parked.p;
            tl = loft_str_is_null(cx, parked) ? 0 : parked.len;
        }
        if (has_work_buf) {
            loft_text *t = (loft_text *) loft_place(cx, work_buf, 0);
            if (t) {
                if (tl > 0) loft_push(cx, t, tp, tl);
                *(loft_str *) loft_crt_slot_at(cx, stk, sp) = loft_view(cx, t);
            } else {
                *(loft_str *) loft_crt_slot_at(cx, stk, sp) = loft_lit(cx, "", 0);
            }
            sp += 16;
        }
    } else if (ce->ret_kind == LOFT_PL_RET_COMPOUND) {
        if (rtag == LOFT_PL_TAG_REF && !loft_pl_is_null(ans_r))
            loft_pl_copy_value(cx, comp_dest, ans_r, ce->ret_tp);
        loft_pl_write_stack_ref(cx, stk, sp, comp_dest);
        sp += 16;
    }

    loft_pl_arena_unbind(cx, &w->ret);
    loft_pl_arena_unbind(cx, &w->arg);
    sp_io[0] = sp;
    return 0;
}

/* ── Worker and Server side ── */

static struct {
    loft_pl_wire wire;
    loft_pl_arena arg;
    loft_pl_arena ret;
    pid_t parent_pid;
    uint32_t last_seq;
    int listen_fd;
    int conn_fd;
    char bound_addr[512];
    uint8_t *req_buf;
    size_t req_len;
    size_t req_at;
    char req_func[256];
    uint32_t req_nargs;
} loft_pl_srv = { .listen_fd = -1, .conn_fd = -1 };

int64_t loft_crt_pl_worker_attach(const char *wp, int64_t wpl) {
    loft_pl_srv.parent_pid = getppid();
#ifdef __linux__
    (void) prctl(PR_SET_PDEATHSIG, SIGTERM);
#endif
    if (getppid() == 1) _exit(0);
    char path[4096];
    snprintf(path, sizeof path, "%.*s", (int) wpl, wp);
    return loft_pl_wire_attach(&loft_pl_srv.wire, path) ? 1 : 0;
}

void loft_crt_pl_worker_fail_load(const char *msg, int64_t msgl) {
    loft_pl_wire_put(&loft_pl_srv.wire, LOFT_PL_OFF_STORE_BASE, 0);
    loft_pl_frame f = { loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD, 0, LOFT_PL_PAYLOAD_BYTES };
    (void) loft_pl_put_u32(&f, LOFT_PL_RESP_ERR);
    (void) loft_pl_put_u32(&f, 0);
    (void) loft_pl_put_u32(&f, 0);
    (void) loft_pl_put_fault(&f, msg, (size_t) msgl, "", 0, "", 0, 0, 0, "", 0);
    loft_pl_wire_publish(&loft_pl_srv.wire, LOFT_PL_OFF_RESP_SEQ, LOFT_PL_OFF_RESP_SLEEPERS, 1u);
    exit(0);
}

int64_t loft_crt_pl_worker_ready(int64_t sbase) {
    loft_cx *cx = &loft_main_cx;
    loft_pl_wire_put(&loft_pl_srv.wire, LOFT_PL_OFF_STORE_BASE, (uint32_t) sbase);
    char apath[4112], rpath[4112];
    snprintf(apath, sizeof apath, "%s.arg", loft_pl_srv.wire.path);
    snprintf(rpath, sizeof rpath, "%s.ret", loft_pl_srv.wire.path);
    if (!loft_pl_arena_attach(cx, &loft_pl_srv.arg, apath) ||
        !loft_pl_arena_attach(cx, &loft_pl_srv.ret, rpath)) {
        char msg[4200];
        snprintf(msg, sizeof msg, "cannot map the call arena: %s", loft_pl_err_buf);
        loft_crt_pl_worker_fail_load(msg, (int64_t) strlen(msg));
    }
    return 1;
}

int64_t loft_crt_pl_server_bind(const char *addr, int64_t addrl) {
    loft_cx *cx = &loft_main_cx;
    char host[256], port[64];
    if (!loft_pl_parse_host_port(addr, (size_t) addrl, host, sizeof host, port, sizeof port)) {
        loft_pl_set_err("invalid listen address");
        return 0;
    }
    struct addrinfo hints, *res = 0;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_PASSIVE;
    int gai = getaddrinfo(host, port, &hints, &res);
    if (gai != 0 || !res) {
        loft_pl_set_err("%s", gai_strerror(gai));
        return 0;
    }
    int fd = -1;
    int last_err = EADDRINUSE;
    for (struct addrinfo *ai = res; ai; ai = ai->ai_next) {
        fd = socket(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
        if (fd < 0) continue;
        int one = 1;
        (void) setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
        if (bind(fd, ai->ai_addr, ai->ai_addrlen) == 0 && listen(fd, 16) == 0) break;
        last_err = errno;
        close(fd);
        fd = -1;
    }
    freeaddrinfo(res);
    if (fd < 0) {
        loft_pl_set_err("%s", strerror(last_err));
        return 0;
    }
    char sdir[2048], apath[4096], rpath[4096];
    loft_pl_scratch_dir(sdir, sizeof sdir);
    snprintf(apath, sizeof apath, "%s/loft-serve-%d.wire.arg", sdir, (int) getpid());
    snprintf(rpath, sizeof rpath, "%s/loft-serve-%d.wire.ret", sdir, (int) getpid());
    if (!loft_pl_arena_create(cx, &loft_pl_srv.arg, apath) ||
        !loft_pl_arena_create(cx, &loft_pl_srv.ret, rpath)) {
        close(fd);
        return 0;
    }
    struct sockaddr_storage ss;
    socklen_t slen = sizeof ss;
    if (getsockname(fd, (struct sockaddr *) &ss, &slen) == 0) {
        char hbuf[256], sbuf[64];
        if (getnameinfo((struct sockaddr *) &ss, slen, hbuf, sizeof hbuf, sbuf, sizeof sbuf,
                        NI_NUMERICHOST | NI_NUMERICSERV) == 0) {
            if (strchr(hbuf, ':')) snprintf(loft_pl_srv.bound_addr, sizeof loft_pl_srv.bound_addr, "[%s]:%s", hbuf, sbuf);
            else snprintf(loft_pl_srv.bound_addr, sizeof loft_pl_srv.bound_addr, "%s:%s", hbuf, sbuf);
        } else snprintf(loft_pl_srv.bound_addr, sizeof loft_pl_srv.bound_addr, "%.*s", (int) addrl, addr);
    } else snprintf(loft_pl_srv.bound_addr, sizeof loft_pl_srv.bound_addr, "%.*s", (int) addrl, addr);

    loft_pl_srv.listen_fd = fd;
    loft_pl_srv.conn_fd = -1;
    return 1;
}

void loft_crt_pl_server_announce(const char *pkg, int64_t pkgl) {
    printf("loft: serving %.*s on %s\n", (int) pkgl, pkg, loft_pl_srv.bound_addr);
    fflush(stdout);
}

static void loft_pl_send_srv_frame(int is_srv, const uint8_t *frame_bytes, size_t frame_len) {
    loft_cx *cx = &loft_main_cx;
    if (!is_srv) {
        if (frame_bytes != loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD)
            memcpy(loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD, frame_bytes, frame_len);
        loft_pl_wire_publish(&loft_pl_srv.wire, LOFT_PL_OFF_RESP_SEQ, LOFT_PL_OFF_RESP_SLEEPERS, loft_pl_srv.last_seq);
    } else if (loft_pl_srv.conn_fd >= 0) {
        size_t rl = 0, al = 0;
        const uint8_t *ri = loft_pl_arena_image(cx, &loft_pl_srv.ret, &rl);
        const uint8_t *ai = loft_pl_arena_image(cx, &loft_pl_srv.arg, &al);
        const uint8_t *parts[3] = { frame_bytes, ri, ai };
        size_t lens[3] = { frame_len < 16 ? 16 : frame_len, rl, al };
        if (!loft_pl_put_msg(loft_pl_srv.conn_fd, parts, lens, 3)) {
            close(loft_pl_srv.conn_fd);
            loft_pl_srv.conn_fd = -1;
        }
    }
}

void loft_crt_pl_reply_fault(int64_t is_srv, const char *msg, int64_t msgl, const char *file, int64_t filel,
                             int64_t line, int64_t col, const char *chain, int64_t chainl);

int64_t loft_crt_pl_next_req(int64_t is_srv) {
    loft_cx *cx = &loft_main_cx;
    loft_pl_srv.req_func[0] = 0;
    loft_pl_srv.req_nargs = 0;
    for (;;) {
        loft_pl_frame f;
        if (!is_srv) {
            loft_pl_srv.last_seq = loft_pl_wire_await_req(&loft_pl_srv.wire, loft_pl_srv.last_seq, loft_pl_srv.parent_pid);
            f.base = loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD;
            f.at = 0;
            f.cap = LOFT_PL_PAYLOAD_BYTES;
        } else {
            while (loft_pl_srv.conn_fd < 0) {
                int c = accept(loft_pl_srv.listen_fd, 0, 0);
                if (c < 0) {
                    if (errno == EINTR) continue;
                    return 0;
                }
                int one = 1;
                (void) setsockopt(c, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
                loft_pl_srv.conn_fd = c;
            }
            const uint8_t *rp[2] = { 0, 0 };
            size_t rl[2] = { 0, 0 };
            char why[256] = { 0 };
            uint8_t *raw = loft_pl_get_msg(loft_pl_srv.conn_fd, 2, rp, rl, why, sizeof why);
            if (!raw) {
                close(loft_pl_srv.conn_fd);
                loft_pl_srv.conn_fd = -1;
                continue;
            }
            loft_pl_arena_load_image(cx, &loft_pl_srv.arg, rp[1], rl[1]);
            free(loft_pl_srv.req_buf);
            loft_pl_srv.req_buf = (uint8_t *) malloc(rl[0] ? rl[0] : 1);
            if (!loft_pl_srv.req_buf) abort();
            if (rl[0]) memcpy(loft_pl_srv.req_buf, rp[0], rl[0]);
            loft_pl_srv.req_len = rl[0];
            free(raw);
            f.base = loft_pl_srv.req_buf;
            f.at = 0;
            f.cap = loft_pl_srv.req_len;
        }

        uint32_t kind = LOFT_PL_REQ_SHUTDOWN;
        if (!loft_pl_get_u32(&f, &kind) || kind == LOFT_PL_REQ_SHUTDOWN) {
            if (is_srv) {
                close(loft_pl_srv.conn_fd);
                loft_pl_srv.conn_fd = -1;
                continue;
            }
            return 0;
        }
        if (kind == LOFT_PL_REQ_LAYOUT) {
            const char *fn = 0;
            size_t fnl = 0;
            if (!loft_pl_get_bytes(&f, &fn, &fnl)) {
                snprintf(loft_pl_srv.req_func, sizeof loft_pl_srv.req_func, "<bad>");
            } else {
                snprintf(loft_pl_srv.req_func, sizeof loft_pl_srv.req_func, "%.*s", (int) fnl, fn);
            }
            return 2;
        }
        uint32_t arg_words = 0;
        const char *fn = 0;
        size_t fnl = 0;
        uint32_t nargs = 0;
        if (!loft_pl_get_u32(&f, &arg_words) || !loft_pl_get_bytes(&f, &fn, &fnl) || !loft_pl_get_u32(&f, &nargs)) {
            loft_crt_pl_reply_fault(is_srv, "malformed request frame", 23, "", 0, 0, 0, "", 0);
            continue;
        }
        if (!is_srv) {
            if (!loft_pl_arena_remap(cx, &loft_pl_srv.arg, arg_words)) {
                loft_crt_pl_reply_fault(is_srv, "cannot map the argument arena", 29, "", 0, 0, 0, "", 0);
                continue;
            }
            loft_pl_arena_resync(cx, &loft_pl_srv.arg);
        }
        snprintf(loft_pl_srv.req_func, sizeof loft_pl_srv.req_func, "%.*s", (int) fnl, fn);
        loft_pl_srv.req_nargs = nargs;
        loft_pl_srv.req_at = f.at;
        return 1;
    }
}

int64_t loft_crt_pl_req_func(char *out, int64_t cap) {
    size_t n = strlen(loft_pl_srv.req_func);
    if (out && cap > 0 && (size_t) cap >= n) memcpy(out, loft_pl_srv.req_func, n);
    return (int64_t) n;
}

void loft_crt_pl_reply_void(int64_t is_srv) {
    uint8_t tmp[64];
    uint8_t *dst = is_srv ? tmp : (loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD);
    loft_pl_frame f = { dst, 0, is_srv ? sizeof tmp : LOFT_PL_PAYLOAD_BYTES };
    (void) loft_pl_put_u32(&f, LOFT_PL_RESP_OK);
    (void) loft_pl_put_u32(&f, loft_pl_srv.ret.st.size);
    (void) loft_pl_put_u32(&f, loft_pl_srv.arg.st.size);
    (void) loft_pl_put_u32(&f, LOFT_PL_TAG_VOID);
    loft_pl_send_srv_frame((int) is_srv, dst, f.at);
}

void loft_crt_pl_reply_fault(int64_t is_srv, const char *msg, int64_t msgl, const char *file, int64_t filel,
                             int64_t line, int64_t col, const char *chain, int64_t chainl) {
    loft_cx *cx = &loft_main_cx;
    loft_pl_arena_unbind(cx, &loft_pl_srv.ret);
    loft_pl_arena_unbind(cx, &loft_pl_srv.arg);
    uint8_t *heap = is_srv ? (uint8_t *) calloc(1, LOFT_PL_PAYLOAD_BYTES) : 0;
    uint8_t *dst = is_srv ? heap : (loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD);
    loft_pl_frame f = { dst, 0, LOFT_PL_PAYLOAD_BYTES };
    (void) loft_pl_put_u32(&f, LOFT_PL_RESP_ERR);
    (void) loft_pl_put_u32(&f, loft_pl_srv.ret.st.size);
    (void) loft_pl_put_u32(&f, loft_pl_srv.arg.st.size);
    (void) loft_pl_put_fault(&f, msg, (size_t) msgl, "", 0, file, (size_t) filel,
                             (uint32_t) line, (uint32_t) col, chain, (size_t) chainl);
    loft_pl_send_srv_frame((int) is_srv, dst, f.at);
    free(heap);
}

void loft_crt_pl_reply_text(int64_t is_srv, const char *s, int64_t sl) {
    uint8_t *heap = is_srv ? (uint8_t *) calloc(1, LOFT_PL_PAYLOAD_BYTES) : 0;
    uint8_t *dst = is_srv ? heap : (loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD);
    loft_pl_frame f = { dst, 0, LOFT_PL_PAYLOAD_BYTES };
    (void) loft_pl_put_u32(&f, LOFT_PL_RESP_OK);
    (void) loft_pl_put_u32(&f, loft_pl_srv.ret.st.size);
    (void) loft_pl_put_u32(&f, loft_pl_srv.arg.st.size);
    (void) loft_pl_put_u32(&f, LOFT_PL_TAG_TEXT);
    (void) loft_pl_put_bytes(&f, s, (size_t) sl);
    loft_pl_send_srv_frame((int) is_srv, dst, f.at);
    free(heap);
}

/* Push incoming wire arguments + hidden work/ret buffers onto worker `stk`:
 * `out_io[0]` = `args_base`, `out_io[1]` = `args_size`, `out_io[2]` = `n_work_texts`. */
static char *loft_pl_srv_texts[64];
static int loft_pl_srv_ntexts = 0;

static void loft_pl_free_srv_texts(loft_cx *cx, int64_t stk, int64_t n_work) {
    (void) cx;
    for (int i = 0; i < loft_pl_srv_ntexts; i++) {
        free(loft_pl_srv_texts[i]);
        loft_pl_srv_texts[i] = 0;
    }
    loft_pl_srv_ntexts = 0;
    for (int64_t k = 0; k < n_work; k++) loft_crt_slot_text_free(stk, k * 24);
}

void loft_crt_pl_cleanup_call(int64_t stk, int64_t n_work) {
    loft_cx *cx = &loft_main_cx;
    loft_pl_free_srv_texts(cx, stk, n_work);
}

int64_t loft_crt_pl_prepare_call(int64_t is_srv, int64_t stk, const char *pspec, int64_t pl, int64_t rkind, int64_t rtp,
                                 int64_t *out_io, int64_t out_n) {
    loft_cx *cx = &loft_main_cx;
    if (out_n < 3) return -1;
    loft_pl_param params[64];
    int n_params = loft_pl_parse_params(pspec, (size_t) pl, params, 64);

    loft_pl_arena_reset(cx, &loft_pl_srv.ret);
    uint16_t arg_nr = loft_pl_arena_bind(cx, &loft_pl_srv.arg);
    uint16_t ret_nr = loft_pl_arena_bind(cx, &loft_pl_srv.ret);

    loft_pl_frame f;
    f.base = is_srv ? loft_pl_srv.req_buf : (loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD);
    f.at = loft_pl_srv.req_at;
    f.cap = is_srv ? loft_pl_srv.req_len : LOFT_PL_PAYLOAD_BYTES;

    int64_t n_work = 0;
    for (int i = 0; i < n_params; i++) if (params[i].kind == 'W') n_work++;
    for (int64_t k = 0; k < n_work; k++) loft_crt_slot_text_init(stk, k * 24);

    int64_t args_base = (n_work * 24 + 7) / 8 * 8;
    int64_t sp = args_base;
    int64_t w_idx = 0;
    loft_pl_srv_ntexts = 0;

    loft_ref retbuf = { 0xFFFF, 0, 0, 0 };
    if (rkind == LOFT_PL_RET_COMPOUND) retbuf = loft_pl_alloc_value(cx, ret_nr, (uint16_t) rtp);

    uint32_t consumed = 0;
    for (int i = 0; i < n_params; i++) {
        loft_pl_param p = params[i];
        if (p.kind == 'W') {
            loft_ref wr = { (uint16_t) stk, LOFT_ST_PRIMARY, (uint32_t) (8 + w_idx * 24), 0 };
            loft_pl_write_stack_ref(cx, stk, sp, wr);
            w_idx++;
            sp += 16;
            continue;
        }
        if (p.kind == 'R') {
            loft_pl_write_stack_ref(cx, stk, sp, retbuf);
            sp += 16;
            continue;
        }
        if (consumed >= loft_pl_srv.req_nargs) {
            loft_pl_free_srv_texts(cx, stk, n_work);
            loft_pl_set_err("argument count mismatch");
            return -1;
        }
        consumed++;
        uint32_t tag = 99;
        if (!loft_pl_get_u32(&f, &tag)) {
            loft_pl_free_srv_texts(cx, stk, n_work);
            loft_pl_set_err("malformed argument in request frame");
            return -1;
        }
        if (p.kind == 'I' && tag == LOFT_PL_TAG_INT) {
            int64_t v = 0;
            if (!loft_pl_get_i64(&f, &v)) { loft_pl_free_srv_texts(cx, stk, n_work); return -1; }
            memcpy(loft_crt_slot_at(cx, stk, sp), &v, 8);
            sp += 8;
        } else if (p.kind == 'B' && tag == LOFT_PL_TAG_BOOL) {
            int64_t v = 0;
            if (!loft_pl_get_i64(&f, &v)) { loft_pl_free_srv_texts(cx, stk, n_work); return -1; }
            uint64_t bv = v != 0 ? 1u : 0u;
            memcpy(loft_crt_slot_at(cx, stk, sp), &bv, 8);
            sp += 8;
        } else if (p.kind == 'S' && tag == LOFT_PL_TAG_FLOAT) {
            int64_t fb = 0;
            if (!loft_pl_get_i64(&f, &fb)) { loft_pl_free_srv_texts(cx, stk, n_work); return -1; }
            double dv = 0.0;
            memcpy(&dv, &fb, 8);
            loft_crt_stack_put_float(stk, sp, &dv, 1, 1);
            sp += 8;
        } else if (p.kind == 'T' && tag == LOFT_PL_TAG_TEXT) {
            const char *s = 0;
            size_t sl = 0;
            if (!loft_pl_get_bytes(&f, &s, &sl)) { loft_pl_free_srv_texts(cx, stk, n_work); return -1; }
            char *cp = (char *) malloc(sl ? sl : 1);
            if (!cp) abort();
            if (sl) memcpy(cp, s, sl);
            loft_pl_srv_texts[loft_pl_srv_ntexts++] = cp;
            *(loft_str *) loft_crt_slot_at(cx, stk, sp) = loft_lit(cx, cp, sl);
            sp += 16;
        } else if (p.kind == 'C' && (tag == LOFT_PL_TAG_REF || tag == LOFT_PL_TAG_NULLREF)) {
            loft_ref cr = { 0xFFFF, 0, 0, 0 };
            if (tag == LOFT_PL_TAG_REF) {
                uint32_t rr = 0, rp = 0;
                if (!loft_pl_get_u32(&f, &rr) || !loft_pl_get_u32(&f, &rp)) {
                    loft_pl_free_srv_texts(cx, stk, n_work);
                    return -1;
                }
                cr = (loft_ref) { arg_nr, rr, rp, 0 };
            }
            loft_pl_write_stack_ref(cx, stk, sp, cr);
            sp += 16;
        } else {
            loft_pl_free_srv_texts(cx, stk, n_work);
            loft_pl_set_err("argument type mismatch");
            return -1;
        }
    }
    out_io[0] = args_base;
    out_io[1] = sp - args_base;
    out_io[2] = n_work;
    return 0;
}

void loft_crt_pl_finish_call(int64_t is_srv, int64_t stk, int64_t sp, int64_t rkind, int64_t rtp, int64_t delivery,
                             int64_t n_work) {
    loft_cx *cx = &loft_main_cx;
    uint16_t ret_nr = (uint16_t) loft_pl_srv.ret.bound_slot;

    uint32_t out_tag = LOFT_PL_TAG_VOID;
    int64_t out_i = 0;
    double out_f = 0.0;
    char *owned_text = 0;
    size_t owned_text_len = 0;
    loft_ref out_r = { 0xFFFF, 0, 0, 0 };

    if (rkind == LOFT_PL_RET_INT) {
        out_tag = LOFT_PL_TAG_INT;
        memcpy(&out_i, loft_crt_slot_at(cx, stk, sp - 8), 8);
    } else if (rkind == LOFT_PL_RET_BOOL) {
        out_tag = LOFT_PL_TAG_BOOL;
        uint8_t b = *loft_crt_slot_at(cx, stk, sp - 8);
        out_i = (b == 1) ? 1 : 0;
    } else if (rkind == LOFT_PL_RET_SINGLE) {
        out_tag = LOFT_PL_TAG_FLOAT;
        out_f = loft_crt_stack_get_float(stk, sp - 8, 1);
    } else if (rkind == LOFT_PL_RET_TEXT) {
        loft_str sv;
        memcpy(&sv, loft_crt_slot_at(cx, stk, sp - 16), sizeof sv);
        size_t sl = loft_str_is_null(cx, sv) ? 0 : sv.len;
        if (sl + 64u < LOFT_PL_PAYLOAD_BYTES) {
            out_tag = LOFT_PL_TAG_TEXT;
            owned_text = (char *) malloc(sl ? sl : 1);
            if (!owned_text) abort();
            if (sl) memcpy(owned_text, sv.p, sl);
            owned_text_len = sl;
        } else {
            /* loft#1061: park oversized text in the return arena. */
            loft_store_t *rs = &cx->stores[ret_nr];
            uint32_t srec = loft_st_claim(cx, rs, (uint32_t) ((sl + 15u) / 8u));
            rs = &cx->stores[ret_nr];
            loft_set_u32(cx, rs, srec, 4, (uint32_t) sl);
            if (sl) memcpy(loft_at(cx, rs, srec, 8), sv.p, sl);
            out_tag = LOFT_PL_TAG_REF;
            out_r = (loft_ref) { ret_nr, srec, LOFT_PL_TEXT_IN_ARENA, 0 };
        }
    } else if (rkind == LOFT_PL_RET_COMPOUND) {
        loft_ref ans = loft_pl_read_stack_ref(cx, stk, sp - 16);
        if (loft_pl_is_null(ans)) {
            out_tag = LOFT_PL_TAG_NULLREF;
        } else if (ans.store_nr == ret_nr) {
            out_tag = LOFT_PL_TAG_REF;
            out_r = ans;
        } else {
            loft_ref landed = loft_pl_alloc_value(cx, ret_nr, (uint16_t) rtp);
            loft_pl_copy_value(cx, landed, ans, (uint16_t) rtp);
            if (delivery == 1) loft_free_ref(cx, ans);
            out_tag = LOFT_PL_TAG_REF;
            out_r = landed;
        }
    }

    loft_pl_free_srv_texts(cx, stk, n_work);
    loft_pl_arena_unbind(cx, &loft_pl_srv.ret);
    loft_pl_arena_unbind(cx, &loft_pl_srv.arg);

    uint8_t *heap = is_srv ? (uint8_t *) calloc(1, LOFT_PL_PAYLOAD_BYTES) : 0;
    uint8_t *dst = is_srv ? heap : (loft_pl_srv.wire.base + LOFT_PL_OFF_PAYLOAD);
    loft_pl_frame f = { dst, 0, LOFT_PL_PAYLOAD_BYTES };
    int ok = loft_pl_put_u32(&f, LOFT_PL_RESP_OK) &&
             loft_pl_put_u32(&f, loft_pl_srv.ret.st.size) &&
             loft_pl_put_u32(&f, loft_pl_srv.arg.st.size) &&
             loft_pl_put_u32(&f, out_tag);
    if (ok) {
        if (out_tag == LOFT_PL_TAG_INT || out_tag == LOFT_PL_TAG_BOOL) ok = loft_pl_put_i64(&f, out_i);
        else if (out_tag == LOFT_PL_TAG_FLOAT) {
            int64_t fb = 0;
            memcpy(&fb, &out_f, 8);
            ok = loft_pl_put_i64(&f, fb);
        } else if (out_tag == LOFT_PL_TAG_TEXT) ok = loft_pl_put_bytes(&f, owned_text ? owned_text : "", owned_text_len);
        else if (out_tag == LOFT_PL_TAG_REF) ok = loft_pl_put_u32(&f, out_r.rec) && loft_pl_put_u32(&f, out_r.pos);
    }
    free(owned_text);
    if (!ok) {
        f.at = 0;
        (void) loft_pl_put_u32(&f, LOFT_PL_RESP_ERR);
        (void) loft_pl_put_u32(&f, loft_pl_srv.ret.st.size);
        (void) loft_pl_put_u32(&f, loft_pl_srv.arg.st.size);
        (void) loft_pl_put_fault(&f, "return value does not fit the placement wire", 44, "", 0, "", 0, 0, 0, "", 0);
    }
    loft_pl_send_srv_frame((int) is_srv, dst, f.at);
    free(heap);
}

#endif /* Unix host */
