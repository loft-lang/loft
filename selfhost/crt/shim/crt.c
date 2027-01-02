/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The `crt` library's shim (@PLN91 S2.2): the C runtime's own format routines, reached by
 * `#c` bindings on every backend.  Each function here only MARSHALS — loft's `#c` model
 * passes plain C (a text out as a caller's byte buffer, a float through a pointer, a null as
 * a flag) — and calls one routine the C runtime already defines, so a format the loft
 * interpreter renders is the C runtime's rendering.  Each answers the rendering's length in
 * bytes; when that exceeds `cap`, nothing is written and the caller asks again with room. */
/* The store context (@PLN226): the shim's helpers take it first, as every runtime function does;
 * each exported function — a fixed `#c` ABI the interpreter calls — starts from the main
 * thread's, `loft_main_cx`. */
/* The allocator trace of the interpreted program's stores (@PLN91 1b-compare.md, the alloc
 * layer): this copy of the runtime writes the event lines `LOFT_ALLOC_TRACE` writes, to the file
 * `LOFT_CRT_ALLOC_TRACE` names, so the interpreter's own stores never mix into them. */
#define LOFT_ALLOC_TRACE 1
#define LOFT_ALLOC_TRACE_ENV "LOFT_CRT_ALLOC_TRACE"
/* The text parser (`t as vector<T>`, `json_parse`): the C runtime's own, with each store's parse
 * errors kept beside it (a side table; no store's layout changes, so the runner's own unit, built
 * without it, shares the stores unchanged). */
#define LOFT_JSON 1
#define LOFT_PARSE 1
/* A load of a store of another layout converts it (`loft_upgrade.h`, `@FR-L-Sound`). */
#define LOFT_UPGRADE 1
/* A mapped file (`file_map`): a store whose bytes are the mapping's, read-only. */
#define LOFT_FOREIGN 1
/* The engine-host kernel (`lib/engine_host`): the runtime's own (`loft_engine.h`), its sockets
 * and its HTTPS client, as a C program that reaches a kernel native is built. */
#define LOFT_ENGINE 1
#define LOFT_PROCESS 1
/* A store's image loaded over a URL, whole (`store_load_url`) or by its pages. */
#define LOFT_NET 1
/* `https://` runs over the TLS client of the `net` component, opened at the first such URL
 * (`loft_crt_tls`).  The names are this file's own: a program that links the client itself keeps its. */
#define LOFT_HTTPS 1
#define loft_tls_open loft_crt_tls_open
#define loft_tls_read loft_crt_tls_read
#define loft_tls_pending loft_crt_tls_pending
#define loft_tls_write_all loft_crt_tls_write_all
#define loft_tls_close loft_crt_tls_close
/* `@FR-Path-Case`: a name is compared with its directory's entries through the full lowercase
 * mapping (`É.txt` beside `é.txt` is a case clash), as a C program that reaches the file library
 * is built.  `loft_text_lower` and its table come with the compiled bodies (`loft_bodies.c`,
 * included below), which always carry the text predicates' case tables; a shim built without
 * them (`-DLOFT_CRT_NO_BODIES`) compares names by ASCII case alone. */
#ifndef LOFT_CRT_NO_BODIES
#define LOFT_PATH_FOLD 1
#endif
#define LOFT_CRT_H 1
#include "loft_crt.h"
/* A write into a value that `expose` pinned stops an interpreted program (`@FR-H-WriteLocked`), as it
 * does in the verify build; a compiled one leaves it to the program. */
#define LOFT_LOCK_CHECK 1
/* `LOFT_STRICT_STORES` and `LOFT_POISON` on the interpreted program's stores (loft_rt.h): the shim
 * carries the checks and the run's environment says which are on.  A use after free is kept for the
 * interpreter to tell (`loft_crt_strict_take`): a position in the bytecode is all this side has. */
#ifndef LOFT_STRICT_STORES
#define LOFT_STRICT_STORES 1
#endif
#define LOFT_SHIM_UNIT 1
#include "loft_os.h"
#include "loft_width.h"
#include "loft_cc.h"
#include "loft_cx.h"
#include "loft_text.h"
/* `LOFT_ALLOC_SITES`: where the heap was at its largest.  A growth past the largest one told asks for a
 * new telling, taken when the next operator starts: by then a store made here has its type. */
static int loft_crt_heap_on = 0;
static int loft_crt_heap_due = 0;
static uint64_t loft_crt_heap_most = 0;
static uint64_t loft_crt_heap_told = 0;
#define LOFT_HEAP_GREW(cx) do { \
    if (loft_crt_heap_on && (cx)->heap_total > loft_crt_heap_most) { \
        loft_crt_heap_most = (cx)->heap_total; \
        if (loft_crt_heap_most > loft_crt_heap_told + loft_crt_heap_told / 16) loft_crt_heap_due = 1; \
    } } while (0)
static void loft_crt_note_pc(uint32_t nr, uint32_t pc);
static int loft_crt_subject_on = 0;
static uint8_t *loft_crt_subject_store = 0;
static uint32_t loft_crt_subject_cap = 0;
static uint8_t *loft_crt_rev_reserved = 0;
static uint32_t loft_crt_rev_res_cap = 0;
static void loft_crt_note_subject(uint32_t nr, int is_subject) {
    if (nr >= loft_crt_subject_cap) {
        uint32_t cap = loft_crt_subject_cap ? loft_crt_subject_cap * 2 : 64;
        while (cap <= nr) cap *= 2;
        uint8_t *grown = (uint8_t *) realloc(loft_crt_subject_store, cap);
        if (!grown) return;
        memset(grown + loft_crt_subject_cap, 0, cap - loft_crt_subject_cap);
        loft_crt_subject_store = grown;
        loft_crt_subject_cap = cap;
    }
    loft_crt_subject_store[nr] = (uint8_t) (is_subject != 0);
}
static inline int loft_crt_rev_skip_slot(uint32_t nr) {
    return !loft_crt_subject_on && nr < loft_crt_rev_res_cap && loft_crt_rev_reserved[nr] != 0;
}
static int loft_crt_op_census_on = 0;
static uint64_t loft_crt_op_moved[3] = { 0, 0, 0 };
#define LOFT_OP_MOVED_COPY(n) do { if (LOFT_UNLIKELY(loft_crt_op_census_on)) loft_crt_op_moved[0] += (uint64_t) (n); } while (0)
#define LOFT_OP_MOVED_RELOCATE(n) do { if (LOFT_UNLIKELY(loft_crt_op_census_on)) loft_crt_op_moved[1] += (uint64_t) (n); } while (0)
#define LOFT_OP_MOVED_TEXT(n) do { if (LOFT_UNLIKELY(loft_crt_op_census_on)) loft_crt_op_moved[2] += (uint64_t) (n); } while (0)
#define LOFT_STORE_SKIP(nr) loft_crt_rev_skip_slot(nr)
/* `LOFT_POISON_CLAIM`: what a program claims reads 0xDEADBEEF until it is written. */
static int loft_crt_poison_claim_on = -1;
static LOFT_COLD int loft_crt_poison_claim_ask(void) {
    const char *v = getenv("LOFT_POISON_CLAIM");
    return loft_crt_poison_claim_on = v && *v && strcmp(v, "0") != 0;
}
#define LOFT_POISON_CLAIM 1
#define LOFT_POISON_CLAIM_ON (loft_crt_poison_claim_on < 0 ? loft_crt_poison_claim_ask() : loft_crt_poison_claim_on)
#define LOFT_FAULT_ROAD "interpret"
#define LOFT_STORE_REPORT 1
#define LOFT_ASSERT_TRACE 1
static int loft_crt_asserts_told = -1; /* `LOFT_TRACE_ASSERTS`: not asked yet */
#define LOFT_TOLD_AT(cx) fprintf(stderr, " pc=%u", (unsigned) loft_crt_cur_pc)
#define LOFT_STORE_MADE(nr) (loft_crt_note_pc((nr), loft_crt_cur_pc), loft_crt_note_subject((nr), loft_crt_subject_on))
/* A test that crosses the ceiling of the heap ends there; the tests after it run. */
#define LOFT_HEAP_CONTAIN(cx) do { if ((cx)->in_test) LOFT_LONGJMP((cx)->test_jmp); } while (0)
#include "loft_store.h"
static int loft_crt_strict_on = -1;
static int loft_crt_poison_on = -1;
static uint32_t loft_crt_cur_pc = 0;
#define LOFT_STRICT_ON (loft_crt_strict_on > 0)
/* A program's faults go to its log in a production run (`@C66`), though a test's jump is armed for
 * the ones that stop it; a test's never do. */
static int loft_crt_program;
#define LOFT_LOGS_FAULTS(cx) (loft_crt_program || !(cx)->in_test)
/* What stopped a run is told by who runs it: a program's with its place (`lil_fault::shown`), a test's on
 * the line that names the test, and one that was expected not at all. */
#define LOFT_SAYS_FAULT(cx) (!(cx)->in_test)
#define LOFT_STRICT_AT (loft_crt_cur_pc)
#define LOFT_STRICT_TELL(cx, r) loft_crt_strict_tell((cx), (r).store_nr, (r).rec, (r).pos)
static void loft_crt_strict_tell(struct loft_cx *cx, uint32_t store, uint32_t rec, uint32_t pos);
/* The calls the interpreted program is in, told just before a call that ends it. */
static char *loft_crt_chain = 0;
static uint64_t loft_crt_chain_len = 0;
static void loft_crt_show_chain(void);
#define LOFT_HOST_CHAIN loft_crt_show_chain
static int loft_crt_keyed_verify_on = -1;
static int loft_crt_no_one_probe_on = -1;
static int loft_crt_no_typed_keyed_on = -1;
static int loft_crt_clear_bits = -1;
static unsigned loft_crt_clear_ask(void);
#define LOFT_CLEAR_BITS (loft_crt_clear_bits < 0 ? loft_crt_clear_ask() : (unsigned) loft_crt_clear_bits)
static void loft_crt_on_store_freed(loft_cx *cx, uint32_t nr);
#define loft_store_freed(cx, nr) (loft_store_freed(cx, nr), loft_crt_on_store_freed(cx, nr))
#include "loft_rt.h"
#include "loft_keys.h"
#include "loft_hash.h"
#include "loft_btree.h"
#include "loft_radix.h"
#include "loft_radix_walk.h"
#include "loft_radix_db.h"
#include "loft_keyed.h"
/* The file routines (@PLN91 S6's files): a File record of the interpreted program is read and
 * written by the runtime's own `loft_get_file`, `loft_write_file`, `loft_read_file`, …, and a
 * relative path resolves against the program's directory as a C program's does. */
#include "loft_io.h"
#include "loft_image.h"
#include "loft_paged.h"
/* A second pass over the radix walks defines their paged twins, as the C backend's unit order. */
#include "loft_radix_walk.h"
#include "loft_paged_load.h"
#include "loft_sock.h"
#include "loft_https.h"
#define LOFT_REC_PROGRAM 1
#include "loft_process.h"

/* The text parser (`loft_parse.h`, `loft_json.h`) reads its unit's type table and asks which
 * types are a vector variable's own store (`main_vector<T>`); for the runner both come from the
 * loaded table and from a list the runner hands over (`loft_crt_main_vector`). */
static uint8_t *loft_crt_main_vectors = 0;
static uint32_t loft_crt_nmain_vectors = 0;
static int loft_is_main_vector(loft_cx *cx, uint16_t tp) {
    return tp < loft_crt_nmain_vectors && loft_crt_main_vectors[tp];
}
/* The JsonValue tree's layout (the emitter's `json_layout`): positions in the stdlib's own
 * JsonValue types, read from the loaded schema before the first `json_parse`
 * (`loft_crt_json_layout`). */
static uint32_t loft_crt_jl[12];
#define LOFT_JV_SIZE loft_crt_jl[0]
#define LOFT_JF_SIZE loft_crt_jl[1]
#define LOFT_TEXT_SIZE loft_crt_jl[2]
#define LOFT_JF_NAME loft_crt_jl[3]
#define LOFT_JF_VALUE loft_crt_jl[4]
#define LOFT_JV_BOOL_VALUE loft_crt_jl[5]
#define LOFT_JV_NUMBER_VALUE loft_crt_jl[6]
#define LOFT_JV_INT_VALUE loft_crt_jl[7]
#define LOFT_JV_STRING_VALUE loft_crt_jl[8]
#define LOFT_JV_ITEMS loft_crt_jl[9]
#define LOFT_JV_FIELDS loft_crt_jl[10]
#define LOFT_JV_DIGITS loft_crt_jl[11]
#include "loft_json.h"
#include "loft_parse.h"
static uint32_t loft_crt_ntypes = 0;
static loft_ptype *loft_crt_ptypes = 0;
static uint32_t loft_crt_nptypes = 0;
#include "loft_upgrade.h"
#include "loft_net.h"
#include "loft_host_io.h"
#include "loft_engine.h"
#include "loft_log.h"
/* A collection bound to a source, with the drivers left to the interpreter (`loft_crt_lazy_miss`). */
#define LOFT_LAZY 1
#include "loft_lazy.h"
/* The components loft ships, behind the loft-ffi ABI (`loft_crt_component_call`). */
#include "loft_ffi.h"
#include "loft_ffi_host.h"

/* A program under this runtime may carry a copy of it (the tests of loft in loft do): each copy calls
 * its own functions, never those of the one that was loaded first.  The system's headers come before it:
 * their functions are the system's. */
#if defined(__ELF__) && defined(__GNUC__) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <termios.h>
#pragma GCC visibility push(protected)
#endif

/* Leaf fault containment for the self-hosted test runner (`@PLN91` Sub-arc A): while
 * `loft_crt_test_armed` is set, a C-runtime halt (`loft_assert`, `loft_panic`, `loft_exit`,
 * `loft_locked_write_on`, `loft_drop_twice`, `loft_refree_fail`) inside a `crt` leaf jumps back
 * to the leaf's own `setjmp` rather than terminating the runner process, and records its message
 * in `loft_main_cx.fail_msg` for `fill_run` to turn into `State.stop`. */
static int loft_crt_test_armed = 0;
static int loft_crt_test_faulted = 0;
static uint32_t loft_crt_store_limit = 0xFFFFu;
static int loft_crt_argv_owned = 0;
/* A program's own lazy driver is running: a fault ends the driver and is told with its kind, as the
 * compiled lookup tells it (`loft_lazy_contain`). */
static int loft_crt_in_driver = 0;

static LOFT_COLD void loft_crt_caught(loft_cx *cx) {
    cx->in_test = 0;
    if (cx->lazy_jmp && cx->lazy_fault.len) {
        cx->fail_msg.len = 0;
        loft_push(cx, &cx->fail_msg, cx->lazy_fault.p, cx->lazy_fault.len);
        cx->lazy_fault.len = 0;
    }
    cx->lazy_jmp = 0;
    loft_crt_test_faulted = 1;
}

#define LOFT_CRT_TRY_VOID(cx) \
    if (loft_crt_test_armed) { \
        if (loft_crt_test_faulted) return; \
        (cx)->in_test = 1; \
        if (loft_crt_in_driver) (cx)->lazy_jmp = &(cx)->test_jmp; \
        if (setjmp((cx)->test_jmp) != 0) { \
            loft_crt_caught(cx); \
            return; \
        } \
    }
#define LOFT_CRT_TRY_RET(cx, fallback) \
    if (loft_crt_test_armed) { \
        if (loft_crt_test_faulted) return (fallback); \
        (cx)->in_test = 1; \
        if (loft_crt_in_driver) (cx)->lazy_jmp = &(cx)->test_jmp; \
        if (setjmp((cx)->test_jmp) != 0) { \
            loft_crt_caught(cx); \
            return (fallback); \
        } \
    }
#define LOFT_CRT_END(cx) do { if (loft_crt_test_armed) { (cx)->in_test = 0; (cx)->lazy_jmp = 0; } } while (0)

static void loft_crt_refresh_env(void);

void loft_crt_test_arm(int64_t on) {
    loft_crt_test_armed = on ? 1 : 0;
    loft_crt_test_faulted = 0;
    loft_main_cx.in_test = 0;
    loft_main_cx.fail_msg.len = 0;
    if (loft_crt_strict_on < 0) loft_crt_refresh_env();
}

/* The switches of a vector's clear (`LOFT_CLEAR_BITS`): three are set by being there at all, two
 * by a value other than 0, as the Rust reads each. */
static unsigned loft_crt_clear_ask(void) {
    const char *all = getenv("LOFT_NO_CLEAR_RELEASE");
    const char *array = getenv("LOFT_NO_ARRAY_CLEAR_RELEASE");
    unsigned bits = (getenv("LOFT_NO_EMPTY_CLEAR_SKIP") ? LOFT_CLEAR_NO_SKIP : 0u)
                  | (getenv("LOFT_NO_RESET_CAPACITY") ? LOFT_CLEAR_START_ROOM : 0u)
                  | (getenv("LOFT_NO_STORE_RESET_CLEAR") ? LOFT_CLEAR_WALK : 0u)
                  | (array && strcmp(array, "0") != 0 ? LOFT_CLEAR_NO_ARRAY : 0u)
                  | (all && strcmp(all, "0") != 0 ? LOFT_CLEAR_LENGTH : 0u)
                  | (getenv("LOFT_TRACE_CLEAR") ? LOFT_CLEAR_TELL : 0u);
    loft_crt_clear_bits = (int) bits;
    return bits;
}

static void loft_crt_refresh_env(void) {
    const char *s = getenv("LOFT_STRICT_STORES");
    loft_crt_strict_on = (s && *s && strcmp(s, "0") != 0) ? 1 : 0;
    const char *p = getenv("LOFT_POISON");
    loft_crt_poison_on = (p && *p && strcmp(p, "0") != 0) ? 1 : 0;
    const char *kv = getenv("LOFT_KEYED_VERIFY");
    loft_crt_keyed_verify_on = (kv && *kv && strcmp(kv, "0") != 0) ? 1 : 0;
    const char *nop = getenv("LOFT_NO_ONE_PROBE_INSERT");
    loft_crt_no_one_probe_on = (nop && *nop && strcmp(nop, "0") != 0) ? 1 : 0;
    const char *ntk = getenv("LOFT_NO_TYPED_KEYED");
    loft_crt_no_typed_keyed_on = (ntk && *ntk && strcmp(ntk, "0") != 0) ? 1 : 0;
    (void) getenv("LOFT_NO_FAST_ORDER");
    (void) getenv("LOFT_NO_HALF_LOAD");
}

static inline int loft_crt_is_strict(void) {
    if (loft_crt_strict_on < 0) loft_crt_refresh_env();
    return loft_crt_strict_on;
}

static inline int loft_crt_is_poison(void) {
    if (loft_crt_poison_on < 0) loft_crt_refresh_env();
    return loft_crt_poison_on;
}

static inline int loft_crt_is_keyed_verify(void) {
    if (loft_crt_keyed_verify_on < 0) loft_crt_refresh_env();
    return loft_crt_keyed_verify_on;
}

static inline int loft_crt_is_no_one_probe(void) {
    if (loft_crt_no_one_probe_on < 0) loft_crt_refresh_env();
    return loft_crt_no_one_probe_on;
}

static inline int loft_crt_is_no_typed_keyed(void) {
    if (loft_crt_no_typed_keyed_on < 0) loft_crt_refresh_env();
    return loft_crt_no_typed_keyed_on;
}

/* Stack-frame `loft_text` buffer ledger (`@PLN104`, `LOFT_TEXT_TIMELINE` / runner text-leak guard):
 * tracks every owned heap buffer living in a stack-frame `loft_text` slot so an orphaned return or
 * unfreed work buffer is caught reliably at frame/test exit, and halted frames can release their
 * active owned text slots without touching stale or shared bytes (`loft#2121`). */
typedef struct {
    char *p;
    size_t cap;
    int64_t store;
    int64_t at;
} loft_crt_tt_entry;

static loft_crt_tt_entry *loft_crt_tt_buf = 0;
static size_t loft_crt_tt_n = 0;
static size_t loft_crt_tt_cap = 0;
static uint64_t loft_crt_tt_allocs = 0;
static uint64_t loft_crt_tt_frees = 0;
static size_t loft_crt_tt_live_bytes = 0;
static size_t loft_crt_tt_peak_bytes = 0;

static int loft_crt_tt_remove(const char *p) {
    if (!p) return 0;
    for (size_t i = loft_crt_tt_n; i > 0; i--) {
        if (loft_crt_tt_buf[i - 1].p == p) {
            if (loft_crt_tt_live_bytes >= loft_crt_tt_buf[i - 1].cap)
                loft_crt_tt_live_bytes -= loft_crt_tt_buf[i - 1].cap;
            else
                loft_crt_tt_live_bytes = 0;
            loft_crt_tt_buf[i - 1] = loft_crt_tt_buf[--loft_crt_tt_n];
            return 1;
        }
    }
    return 0;
}

static void loft_crt_tt_upsert(int64_t store, int64_t at, char *p, size_t cap) {
    if (!p || cap == 0) return;
    for (size_t i = loft_crt_tt_n; i > 0; i--) {
        if (loft_crt_tt_buf[i - 1].p == p) {
            loft_crt_tt_live_bytes = loft_crt_tt_live_bytes + cap - loft_crt_tt_buf[i - 1].cap;
            loft_crt_tt_buf[i - 1].cap = cap;
            loft_crt_tt_buf[i - 1].store = store;
            loft_crt_tt_buf[i - 1].at = at;
            if (loft_crt_tt_live_bytes > loft_crt_tt_peak_bytes)
                loft_crt_tt_peak_bytes = loft_crt_tt_live_bytes;
            return;
        }
    }
    if (loft_crt_tt_n == loft_crt_tt_cap) {
        size_t ncap = loft_crt_tt_cap ? loft_crt_tt_cap * 2 : 64;
        loft_crt_tt_entry *nb = (loft_crt_tt_entry *) realloc(loft_crt_tt_buf, ncap * sizeof *nb);
        if (!nb) return;
        loft_crt_tt_buf = nb;
        loft_crt_tt_cap = ncap;
    }
    loft_crt_tt_buf[loft_crt_tt_n].p = p;
    loft_crt_tt_buf[loft_crt_tt_n].cap = cap;
    loft_crt_tt_buf[loft_crt_tt_n].store = store;
    loft_crt_tt_buf[loft_crt_tt_n].at = at;
    loft_crt_tt_n++;
    loft_crt_tt_allocs++;
    loft_crt_tt_live_bytes += cap;
    if (loft_crt_tt_live_bytes > loft_crt_tt_peak_bytes)
        loft_crt_tt_peak_bytes = loft_crt_tt_live_bytes;
}

static inline void loft_crt_tt_after(int64_t store, int64_t at, const loft_text *t, const char *bp, size_t bc) {
    if (!t) return;
    char *ap = t->p;
    size_t ac = t->cap;
    if (bc == ac && bp == ap) return;
    if (bc > 0 && (bp != ap || ac == 0)) (void) loft_crt_tt_remove(bp);
    if (ac > 0) loft_crt_tt_upsert(store, at, ap, ac);
}

#define LOFT_CRT_TT_MUT(store, at, texpr, stmt) do { \
    loft_text *_tt = (texpr); \
    const char *_bp = _tt ? _tt->p : 0; \
    size_t _bc = _tt ? _tt->cap : 0; \
    stmt; \
    loft_crt_tt_after((store), (at), _tt, _bp, _bc); \
} while (0)

int64_t loft_crt_live_texts(void) {
    return (int64_t) loft_crt_tt_n;
}

void loft_crt_text_tl_reset(void) {
    loft_crt_tt_allocs = 0;
    loft_crt_tt_frees = 0;
    loft_crt_tt_peak_bytes = loft_crt_tt_live_bytes;
}

void loft_crt_text_tl_summary(void) {
    size_t leaked = loft_crt_tt_n;
    if (leaked == 0) {
        fprintf(stderr,
                "[text-timeline] SUMMARY: %llu allocs, %llu frees, peak %zu bytes live — NO text leak (every buffer freed)\n",
                (unsigned long long) loft_crt_tt_allocs,
                (unsigned long long) loft_crt_tt_frees,
                loft_crt_tt_peak_bytes);
    } else {
        fprintf(stderr,
                "[text-timeline] SUMMARY: %llu allocs, %llu frees, peak %zu bytes live — %zu text buffer(s) LEAKED (%zu bytes) — orphaned Strings (loft#568 class)\n",
                (unsigned long long) loft_crt_tt_allocs,
                (unsigned long long) loft_crt_tt_frees,
                loft_crt_tt_peak_bytes,
                leaked,
                loft_crt_tt_live_bytes);
    }
}

static void loft_crt_on_store_freed(loft_cx *cx, uint32_t nr) {
    if (nr >= cx->nstores) return;
    loft_store_t *s = &cx->stores[nr];
    if (loft_crt_is_poison() && !s->mapped && s->buf) {
        static const uint8_t poison[4] = { 0xEF, 0xBE, 0xAD, 0xDE };
        for (size_t off = 8; off < (size_t) s->size * 8; off++) {
            s->buf[off] = poison[off & 3];
        }
    }
}

static void loft_crt_forget_tells(void);
void loft_crt_strict_reset(void) {
    loft_crt_refresh_env();
    loft_strict_violations = 0;
    loft_crt_forget_tells();
}

int64_t loft_crt_strict_violations(void) {
    return loft_crt_is_strict() ? (int64_t) loft_strict_violations : 0;
}

int64_t loft_crt_poison_enabled(void) {
    return loft_crt_is_poison() ? 1 : 0;
}

int64_t loft_crt_nstores(void) {
    return (int64_t) loft_main_cx.nstores;
}

static LOFT_COLD int loft_crt_oob_fail(loft_cx *cx, int64_t store, uint64_t rec, uint64_t off, uint32_t width) {
    char m[256];
    uint32_t sb = (store >= 0 && (uint32_t) store < cx->nstores) ? cx->stores[store].size * 8u : 0u;
    uint16_t kt = (store >= 0 && (uint32_t) store < cx->nstores) ? cx->stores[store].known : 0xFFFFu;
    snprintf(m, sizeof m,
             "Store access out of bounds: rec=%llu fld=%llu width=%u store_bytes=%u type=%u"
             " \xe2\x80\x94 the reference is corrupt, not merely out of range; run with LOFT_STRICT_STORES=1 to name the free",
             (unsigned long long) rec, (unsigned long long) off, (unsigned) width, (unsigned) sb, (unsigned) kt);
    if (loft_crt_test_armed) {
        if (!loft_crt_test_faulted) {
            cx->fail_msg.len = 0;
            loft_push(cx, &cx->fail_msg, m, strlen(m));
            loft_crt_test_faulted = 1;
        }
        return 0;
    }
    loft_assert(cx, 0, loft_lit(cx, m, strlen(m)), loft_lit(cx, "", 0), 0);
    return 0;
}

static inline int loft_crt_rec_ok(loft_cx *cx, int64_t store, int64_t rec, int64_t pos, uint32_t fld, uint32_t width) {
    if (rec == 0 || store == 0xFFFF || store == 0xFFFE) return 1;
    if (LOFT_UNLIKELY(store < 0 || (uint32_t) store >= cx->nstores))
        return loft_crt_oob_fail(cx, store, (uint64_t) rec, (uint64_t) fld, width);
    const loft_store_t *s = &cx->stores[store];
#ifdef LOFT_FOREIGN
    if (LOFT_UNLIKELY((uint32_t) rec == LOFT_FOREIGN_REC)) return 1;
#endif
    if (LOFT_UNLIKELY(rec < 0 || pos < 0 || (uint64_t) rec * 8u + (uint64_t) pos + fld + width > (uint64_t) s->size * 8u))
        return loft_crt_oob_fail(cx, store, (uint64_t) rec, (uint64_t) fld, width);
    return 1;
}

static inline int loft_crt_vec_ok(loft_cx *cx, int64_t store, int64_t rec, int64_t pos) {
    if (rec == 0 || pos == 0 || store == 0xFFFF || store == 0xFFFE) return 1;
    if (!loft_crt_rec_ok(cx, store, rec, pos, 0, 4)) return 0;
    loft_store_t *s = &cx->stores[store];
    uint32_t vr = loft_collection_rec(cx, s, (uint32_t) rec, (uint32_t) pos);
#ifdef LOFT_FOREIGN
    if (vr == LOFT_FOREIGN_REC) return 1;
#endif
    if (LOFT_UNLIKELY(vr != 0 && (uint64_t) vr * 8u + 8u > (uint64_t) s->size * 8u))
        return loft_crt_oob_fail(cx, store, (uint64_t) vr, 4, 4);
    return 1;
}

static inline int loft_crt_text_field_ok(loft_cx *cx, int64_t store, int64_t rec, int64_t pos, uint32_t fld) {
    if (rec == 0 || store == 0xFFFF || store == 0xFFFE) return 1;
    if (!loft_crt_rec_ok(cx, store, rec, pos, fld, 4)) return 0;
    loft_store_t *s = &cx->stores[store];
    uint32_t srec = loft_u32(cx, s, (uint32_t) rec, (uint32_t) pos + fld);
#ifdef LOFT_FOREIGN
    if (srec == LOFT_FOREIGN_REC) return 1;
#endif
    if (LOFT_UNLIKELY(srec != 0 && (uint64_t) srec * 8u + 8u > (uint64_t) s->size * 8u))
        return loft_crt_oob_fail(cx, store, (uint64_t) srec, 0, 4);
    return 1;
}

int64_t loft_crt_fault_at(void) { return (int64_t) (uintptr_t) &loft_crt_test_faulted; }
int64_t loft_crt_test_faulted_now(void) {
    return loft_crt_test_faulted ? 1 : 0;
}

int64_t loft_crt_test_fault_msg(char *out, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
    int64_t n = (int64_t) cx->fail_msg.len;
    if (n <= cap) {
        if (n > 0) memcpy(out, cx->fail_msg.p, (size_t) n);
        loft_crt_test_faulted = 0;
        cx->fail_msg.len = 0;
    }
    return n;
}

void loft_crt_release_stores_since(int64_t mark) {
    loft_cx *cx = &loft_main_cx;
    loft_release_stores_since(cx, (uint64_t) mark);
    while (cx->strict_floor > 0 && (cx->strict_floor > cx->nstores || !cx->stores[cx->strict_floor - 1].live)) {
        cx->strict_floor--;
    }
}

void loft_crt_free_held(int64_t ptr) {
    if (ptr) free((void *) (uintptr_t) ptr);
}

void loft_crt_set_store_limit(int64_t limit) {
    loft_crt_store_limit = (limit > 0 && limit < 0xFFFF) ? (uint32_t) limit : 0xFFFFu;
}

static void loft_crt_check_store_limit(loft_cx *cx, uint16_t nr) {
    if (nr != 0xFFFFu && (uint32_t) nr >= loft_crt_store_limit) {
        char m[128];
        snprintf(m, sizeof m, "store table exhausted: crossed store limit %u", (unsigned) loft_crt_store_limit);
        loft_assert(cx, 0, loft_lit(cx, m, strlen(m)), loft_lit(cx, "", 0), 0);
    }
}

/* A text that crossed the bridge: `bytes` long (an embedded NUL kept), or null when -1. */
static loft_str loft_crt_str(loft_cx *cx, const char *val, int64_t bytes) {
    return bytes < 0 ? loft_null_text(cx) : loft_lit(cx, val, (size_t) bytes);
}

static int64_t loft_crt_out(loft_cx *cx, loft_text *t, char *out, int64_t cap) {
    if (loft_text_is_null(cx, t)) {
        loft_text_free(cx, t);
        return -1;
    }
    loft_str v = loft_view(cx, t);
    int64_t n = (int64_t) v.len;
    if (n <= cap && n > 0) {
        memcpy(out, v.p, (size_t) n);
    }
    loft_text_free(cx, t);
    return n;
}

int64_t loft_crt_format_int(char *out, int64_t cap, int64_t val, int64_t is_null, int64_t radix,
                            int64_t width, int64_t token, int64_t plus, int64_t note, int64_t dir) {
    loft_cx *cx = &loft_main_cx;
    loft_text t = {0};
    loft_format_long(cx, &t, is_null ? LOFT_NULL : val, (uint8_t) radix, width, (uint8_t) token,
                     (int) plus, (int) note, (int) dir);
    return loft_crt_out(cx, &t, out, cap);
}

int64_t loft_crt_format_float(char *out, int64_t cap, const double *val, int64_t n_val,
                              int64_t is_null, int64_t width, int64_t prec, int64_t token,
                              int64_t plus, int64_t dir, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    loft_text t = {0};
    double v = (is_null || n_val < 1) ? NAN : val[0];
    loft_format_float(cx, &t, v, width, prec, (uint8_t) token, (int) plus, (int) dir, (int) single);
    return loft_crt_out(cx, &t, out, cap);
}

int64_t loft_crt_format_text(char *out, int64_t cap, const char *val, int64_t bytes,
                             int64_t width, int64_t dir, int64_t token) {
    loft_cx *cx = &loft_main_cx;
    loft_text t = {0};
    loft_str v = loft_crt_str(cx, val, bytes);
    loft_format_text(cx, &t, v, width, (int) dir, (uint8_t) token);
    return loft_crt_out(cx, &t, out, cap);
}

/* ── The store (@PLN91 S3): the interpreted program's records live in this shim's own copy of
 * the C runtime's stores.  A reference crosses `#c` as its three parts (store, rec, pos), and
 * a routine that answers one writes them into the caller's three-integer vector.  Each
 * function marshals and calls one runtime routine; none derives a layout. */

static loft_ref loft_crt_ref(loft_cx *cx, int64_t store, int64_t rec, int64_t pos) {
    loft_ref r;
    r.store_nr = (uint16_t) store;
    r.rec = (uint32_t) rec;
    r.pos = (uint32_t) pos;
    return r;
}

static void loft_crt_put_ref(loft_cx *cx, int64_t *out, int64_t n, loft_ref r) {
    if (n < 3) return;
    out[0] = r.store_nr;
    out[1] = r.rec;
    out[2] = r.pos;
}

/* The variable a routine writes: its three parts in `io`, read before and written after. */
static loft_ref loft_crt_get_ref(loft_cx *cx, const int64_t *io, int64_t n) {
    return n < 3 ? loft_ref_null(cx) : loft_crt_ref(cx, io[0], io[1], io[2]);
}

static int64_t loft_crt_dummy_const = -1;
static uint8_t *loft_crt_vm_own = NULL;
static uint32_t loft_crt_vm_own_cap = 0;
static uint32_t *loft_crt_alloc_pc = NULL;
static uint32_t loft_crt_alloc_pc_cap = 0;

static void loft_crt_mark_vm_own(uint32_t nr, uint8_t own) {
    if (nr >= loft_crt_vm_own_cap) {
        if (!own) return;
        uint32_t ncap = loft_crt_vm_own_cap ? loft_crt_vm_own_cap * 2 : 64;
        while (ncap <= nr) ncap *= 2;
        uint8_t *grown = (uint8_t *) realloc(loft_crt_vm_own, ncap);
        if (!grown) return;
        memset(grown + loft_crt_vm_own_cap, 0, ncap - loft_crt_vm_own_cap);
        loft_crt_vm_own = grown;
        loft_crt_vm_own_cap = ncap;
    }
    loft_crt_vm_own[nr] = own;
}

static int loft_crt_is_vm_own(uint32_t nr) {
    return nr < loft_crt_vm_own_cap && loft_crt_vm_own[nr] != 0;
}

/* Recompute `cx->heap_total` over the interpreted program's stores alone (`STORE_MODEL D26`:
 * the interpreter's own stack and dummy-const buffers are how it executes, not program heap). */
static void loft_crt_sync_guest_heap(loft_cx *cx) {
    uint64_t total = 0;
    for (uint32_t i = 0; i < cx->nstores; i++) {
        if (cx->stores[i].buf && !cx->stores[i].mapped && !loft_crt_is_vm_own(i))
            total += (uint64_t) cx->stores[i].size * 8;
    }
    cx->heap_total = total;
}

static void loft_crt_note_pc(uint32_t nr, uint32_t pc) {
    if (nr >= loft_crt_alloc_pc_cap) {
        uint32_t ncap = loft_crt_alloc_pc_cap ? loft_crt_alloc_pc_cap * 2 : 64;
        while (ncap <= nr) ncap *= 2;
        uint32_t *grown = (uint32_t *) realloc(loft_crt_alloc_pc, (size_t) ncap * sizeof(uint32_t));
        if (!grown) return;
        memset(grown + loft_crt_alloc_pc_cap, 0, (size_t) (ncap - loft_crt_alloc_pc_cap) * sizeof(uint32_t));
        loft_crt_alloc_pc = grown;
        loft_crt_alloc_pc_cap = ncap;
    }
    loft_crt_alloc_pc[nr] = pc;
}

void loft_crt_set_pc(int64_t pc) {
    loft_crt_cur_pc = pc > 0 ? (uint32_t) pc : 0;
}

/* The uses after free not told yet: the reference, the store's type, and where the program was
 * when the store was made, freed and used. */
#define LOFT_CRT_TELLS 20
#define LOFT_CRT_TELL_PARTS 7
static int64_t loft_crt_tells[LOFT_CRT_TELLS][LOFT_CRT_TELL_PARTS];
static int64_t loft_crt_ntells = 0;

static void loft_crt_strict_tell(struct loft_cx *cx, uint32_t store, uint32_t rec, uint32_t pos) {
    if (loft_crt_ntells >= LOFT_CRT_TELLS) return;
    int64_t *t = loft_crt_tells[loft_crt_ntells++];
    const loft_free_site *freed = loft_freed_site(cx, store);
    t[0] = store;
    t[1] = rec;
    t[2] = pos;
    t[3] = LOFT_KNOWN(cx->stores[store]);
    t[4] = store < loft_crt_alloc_pc_cap ? loft_crt_alloc_pc[store] : 0;
    t[5] = freed ? freed->line : 0;
    t[6] = loft_crt_cur_pc;
}

static void loft_crt_forget_tells(void) { loft_crt_ntells = 0; }

/* The checks set by hand, whatever the environment says. */
void loft_crt_watch(int64_t strict, int64_t poison) {
    loft_crt_strict_on = strict != 0;
    loft_crt_poison_on = poison != 0;
    loft_strict_violations = 0;
    loft_crt_ntells = 0;
}

/* One row per place and type: the place stores were made at, their type, bytes and number. */
typedef struct { uint32_t pc; uint16_t known; int64_t bytes, stores; } loft_crt_heap_row;
static loft_crt_heap_row *loft_crt_heap_rows = 0;
static uint32_t loft_crt_heap_nrows = 0;
static uint32_t loft_crt_heap_cap = 0;

static int loft_crt_heap_order(const void *a, const void *b) {
    const loft_crt_heap_row *x = (const loft_crt_heap_row *) a, *y = (const loft_crt_heap_row *) b;
    if (x->pc != y->pc) return x->pc < y->pc ? -1 : 1;
    return x->known == y->known ? 0 : x->known < y->known ? -1 : 1;
}

static void loft_crt_heap_take(loft_cx *cx) {
    uint64_t held = 0;
    uint32_t n = 0;
    loft_crt_heap_due = 0;
    for (uint32_t i = 0; i < cx->nstores; i++) {
        if (cx->stores[i].buf && !cx->stores[i].mapped && !loft_crt_is_vm_own(i)) held += (uint64_t) cx->stores[i].size * 8;
    }
    if (held <= loft_crt_heap_told) return;
    if (loft_crt_heap_cap < cx->nstores) {
        loft_crt_heap_row *grown = (loft_crt_heap_row *) realloc(loft_crt_heap_rows, (size_t) cx->nstores * 2 * sizeof *grown);
        if (!grown) return;
        loft_crt_heap_rows = grown;
        loft_crt_heap_cap = cx->nstores * 2;
    }
    loft_crt_heap_told = held;
    for (uint32_t i = 0; i < cx->nstores; i++) {
        const loft_store_t *s = &cx->stores[i];
        if (!s->buf || s->mapped || loft_crt_is_vm_own(i)) continue;
        loft_crt_heap_row *r = &loft_crt_heap_rows[n++];
        r->pc = i < loft_crt_alloc_pc_cap ? loft_crt_alloc_pc[i] : 0;
        r->known = LOFT_KNOWN(*s);
        r->bytes = (int64_t) s->size * 8;
        r->stores = 1;
    }
    qsort(loft_crt_heap_rows, n, sizeof *loft_crt_heap_rows, loft_crt_heap_order);
    uint32_t k = 0;
    for (uint32_t i = 0; i < n; i++) {
        if (k > 0 && loft_crt_heap_order(&loft_crt_heap_rows[k - 1], &loft_crt_heap_rows[i]) == 0) {
            loft_crt_heap_rows[k - 1].bytes += loft_crt_heap_rows[i].bytes;
            loft_crt_heap_rows[k - 1].stores += loft_crt_heap_rows[i].stores;
        } else {
            loft_crt_heap_rows[k++] = loft_crt_heap_rows[i];
        }
    }
    loft_crt_heap_nrows = k;
}

/* From here on, or no longer, remember where the heap is at its largest. */
void loft_crt_heap_watch(int64_t on) {
    loft_crt_heap_on = on != 0;
    if (on) {
        loft_crt_heap_most = loft_main_cx.heap_total;
        loft_crt_heap_told = 0;
        loft_crt_heap_nrows = 0;
        loft_crt_heap_due = 1;
    }
}

/* The most bytes held, the bytes held at the telling, and each row's four numbers, as many as `out`
 * takes; answers how many numbers there are. */
int64_t loft_crt_heap_peak(int64_t *out, int64_t n) {
    int64_t need = 2 + 4 * (int64_t) loft_crt_heap_nrows;
    if (n < need) return need;
    out[0] = (int64_t) loft_crt_heap_most;
    out[1] = (int64_t) loft_crt_heap_told;
    for (uint32_t i = 0; i < loft_crt_heap_nrows; i++) {
        const loft_crt_heap_row *r = &loft_crt_heap_rows[i];
        out[2 + 4 * i] = r->pc;
        out[3 + 4 * i] = r->known;
        out[4 + 4 * i] = r->bytes;
        out[5 + 4 * i] = r->stores;
    }
    return need;
}

/* What a signal asked of the profiler: 1 a report, 128 + the signal a report and the end. */
#include <signal.h>
static volatile sig_atomic_t loft_crt_asked = 0;
#if defined(_WIN32)
static volatile int loft_crt_win_asked = 0;
static void loft_win_profile_signals(volatile int *asked_slot);
static void loft_crt_win_profile_sig(int sig) {
    loft_crt_asked = sig == SIGINT ? 130 : 143;
    signal(sig, SIG_DFL);
}
#else
static void loft_crt_profile_signal(int sig) { loft_crt_asked = sig == SIGUSR1 ? 1 : 128 + sig; }
#endif

/* A server ends by a signal alone, so its profile is told at one.  The second SIGINT or SIGTERM ends the
 * program as ever: one that waits for input runs no operator at which the first could be answered. */
void loft_crt_profile_signals(void) {
#if defined(_WIN32)
    loft_crt_win_asked = 0;
    loft_win_profile_signals(&loft_crt_win_asked);
    signal(SIGINT, loft_crt_win_profile_sig);
    signal(SIGTERM, loft_crt_win_profile_sig);
#else
    const int sigs[3] = {SIGUSR1, SIGINT, SIGTERM};
    for (int i = 0; i < 3; i++) {
        struct sigaction act;
        memset(&act, 0, sizeof act);
        act.sa_handler = loft_crt_profile_signal;
        act.sa_flags = i == 0 ? 0 : (int) SA_RESETHAND;
        sigemptyset(&act.sa_mask);
        sigaction(sigs[i], &act, 0);
    }
#endif
}

/* The run's time bound starts again (`LOFT_TIMEOUT`, armed by the program's own start): `loft test`
 * gives each file the whole of it.  Nothing where no bound is armed.  On Windows the bound is a
 * thread of the executable that sleeps once, and it stays one bound for the run. */
void loft_crt_timeout_again(void) {
#if !defined(_WIN32) && !defined(__wasm__)
    if (alarm(0) > 0) {
        const char *v = getenv("LOFT_TIMEOUT");
        long secs = v ? strtol(v, 0, 10) : 0;
        if (secs > 0) alarm((unsigned) secs);
    }
#endif
}

int64_t loft_crt_profile_asked(void) {
#if defined(_WIN32)
    if (loft_crt_win_asked) {
        int v = loft_crt_win_asked;
        loft_crt_win_asked = 0;
        loft_crt_asked = 0;
        return (int64_t) v;
    }
#endif
    int64_t v = loft_crt_asked;
    loft_crt_asked = 0;
    return v;
}

void loft_crt_op_census_arm(int64_t on) {
    loft_crt_op_census_on = on != 0;
    if (on) {
        loft_crt_op_moved[0] = 0;
        loft_crt_op_moved[1] = 0;
        loft_crt_op_moved[2] = 0;
    }
}

int64_t loft_crt_op_moved_total(void) {
    return (int64_t) (loft_crt_op_moved[0] + loft_crt_op_moved[1] + loft_crt_op_moved[2]);
}

void loft_crt_op_moved_take(int64_t *out, int64_t n) {
    if (!out || n < 3) return;
    out[0] = (int64_t) loft_crt_op_moved[0];
    out[1] = (int64_t) loft_crt_op_moved[1];
    out[2] = (int64_t) loft_crt_op_moved[2];
}

void loft_crt_net_profile_report(void) {
    loft_net_prof_report();
}

void loft_crt_net_profile_record(const char *site, int64_t slen, int64_t dur_us, int64_t outcome,
                                 int64_t budget_us, int64_t bytes) {
    if (!site || slen <= 0 || slen >= 256 || !loft_net_prof_enabled()) return;
    char sb[256];
    memcpy(sb, site, (size_t) slen);
    sb[slen] = '\0';
    loft_net_prof_record(sb, dur_us > 0 ? (uint64_t) dur_us : 0, (int) outcome,
                         budget_us > 0 ? (uint64_t) budget_us : 0,
                         bytes > 0 ? (uint64_t) bytes : 0);
}

/* The next operator starts at `pc`: how many uses after free wait to be told. */
int64_t loft_crt_watch_step(int64_t pc) {
    if (loft_crt_heap_due) loft_crt_heap_take(&loft_main_cx);
    loft_crt_set_pc(pc);
    return loft_crt_ntells;
}

int64_t loft_crt_strict_enabled(void) { return loft_crt_is_strict(); }

/* `LOFT_TRACE_DB`: is each record store asked for told of? */
int64_t loft_crt_trace_db(void) { return loft_told_on(&loft_main_cx) && loft_told_db; }

/* `LOFT_STORES`: is anything told of each store? */
int64_t loft_crt_told_stores(void) { return loft_told_on(&loft_main_cx) && loft_told_mode != 0; }

/* The end of a run that left `left` of the program's stores. */
void loft_crt_told_end(int64_t left) { loft_told_end(&loft_main_cx, (uint32_t) left); }

/* How many uses after free the run made so far. */
int64_t loft_crt_strict_count(void) {
    return (int64_t) loft_strict_violations;
}

/* The oldest use after free not told yet, its parts in `out`; answers 0 when there is none. */
int64_t loft_crt_strict_take(int64_t *out, int64_t n) {
    if (loft_crt_ntells == 0 || n < LOFT_CRT_TELL_PARTS) return 0;
    memcpy(out, loft_crt_tells[0], sizeof loft_crt_tells[0]);
    loft_crt_ntells--;
    memmove(loft_crt_tells[0], loft_crt_tells[1], (size_t) loft_crt_ntells * sizeof loft_crt_tells[0]);
    return 1;
}

/* OpDatabase of a record type, on the variable in `io`: a store it already names is cleared and
 * made again in place, any other variable gets a fresh store; the root is a zeroed record of
 * `bytes`. */
int64_t loft_crt_database(int64_t *io, int64_t n, int64_t bytes, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_crt_get_ref(cx, io, n);
    if (r.rec == 0xDEADBEEFu && r.pos == 0xDEADBEEFu) r = loft_ref_null(cx);
    loft_database_typed(cx, &r, (uint32_t) bytes, (uint16_t) tp);
    loft_crt_note_pc(r.store_nr, loft_crt_cur_pc);
    loft_crt_check_store_limit(cx, r.store_nr);
    loft_crt_put_ref(cx, io, n, r);
    LOFT_CRT_END(cx);
    return 0;
}

/* ── @PLN91 F-1: the interpreter's stack store (`State::stack_cur`) ────────────────────────
 * One store whose primary record holds every frame, each variable at the byte the Rust
 * interpreter keeps it at: frame byte `at` is field `at` of `(store, 1, 8)`.  The store holds
 * nothing but that record, which spans the whole store. */

/* `Store::extend_primary_to_store_end`: record 1 takes the rest of the store, so no free tail
 * is left for the allocator to hand out. */
static void loft_crt_stack_span(loft_cx *cx, loft_store_t *s) {
    loft_set_u32(cx, s, LOFT_ST_PRIMARY, 0, s->size - LOFT_ST_PRIMARY);
    s->wild = 0;
    s->free_root = 0;
    s->claimed_end = s->size;
}

/* `database_defined`: a fresh stack store of at least `bytes` of frame, pinned to its slot. */
int64_t loft_crt_stack_new(int64_t *io, int64_t n, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    if (loft_crt_strict_on < 0) loft_crt_refresh_env();
    uint64_t lim = loft_heap_limit;
    loft_heap_limit = 0;
    if (cx->nstores == 0 && loft_crt_dummy_const < 0) {
        loft_ref c0 = loft_ref_null(cx);
        loft_database(cx, &c0, 8);
        cx->stores[c0.store_nr].pinned = 1;
        loft_crt_mark_vm_own(c0.store_nr, 1);
        loft_crt_dummy_const = c0.store_nr;
    }
    loft_ref r = loft_ref_null(cx);
    loft_database(cx, &r, (uint32_t) bytes);
    loft_store_t *s = &cx->stores[r.store_nr];
    s->pinned = 1;
    loft_crt_mark_vm_own(r.store_nr, 1);
    loft_crt_stack_span(cx, s);
    loft_crt_sync_guest_heap(cx);
    loft_heap_limit = lim;
    loft_crt_put_ref(cx, io, n, r);
    return 0;
}

/* `State::grow_stack`: the store grown until record 1 holds `bytes` of frame. */
void loft_crt_stack_grow(int64_t store, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_store_t *s = &cx->stores[store];
    uint32_t words = (uint32_t) ((8 + bytes + 7) / 8) + 1;
    if (s->size >= LOFT_ST_PRIMARY + words) return;
    uint64_t lim = loft_heap_limit;
    loft_heap_limit = 0;
    loft_resize_store(cx, s, LOFT_ST_PRIMARY + words);
    loft_crt_stack_span(cx, s);
    loft_crt_sync_guest_heap(cx);
    loft_heap_limit = lim;
}

/* ── F-1b: a text variable in its slot, as the Rust frame holds it: a local a `loft_text` (24
 * bytes, a `String`), an argument a `loft_str` view (16 bytes, a `&str`) of a copy the call made
 * and its return releases. */
static uint8_t *loft_crt_slot_at(loft_cx *cx, int64_t store, int64_t at) {
    return cx->stores[store].buf + (size_t) LOFT_ST_PRIMARY * 8 + 8 + (size_t) at;
}

/* The interpreter's frame bytes as `State::get_stack` / `put_stack` / `get_var` / `put_var`
 * read and write them: the raw value of width `which` (0 u8, 1 i8, 2 u16, 3 i16, 4 u32, 5 i32,
 * 6 i64) at byte `at` of the stack store's frame, no field encoding; a float as its own bytes. */
int64_t loft_crt_stack_get(int64_t which, int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    const uint8_t *p = loft_crt_slot_at(cx, store, at);
    switch (which) {
    case 0: { uint8_t v; memcpy(&v, p, 1); return v; }
    case 1: { int8_t v; memcpy(&v, p, 1); return v; }
    case 2: { uint16_t v; memcpy(&v, p, 2); return v; }
    case 3: { int16_t v; memcpy(&v, p, 2); return v; }
    case 4: { uint32_t v; memcpy(&v, p, 4); return v; }
    case 5: { int32_t v; memcpy(&v, p, 4); return v; }
    default: { int64_t v; memcpy(&v, p, 8); return v; }
    }
}
void loft_crt_stack_put(int64_t which, int64_t store, int64_t at, int64_t v, int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    uint8_t *p = loft_crt_slot_at(cx, store, at);
    if (is_null) v = INT64_MIN; /* the integer null's pattern, cut to the width */
    switch (which) {
    case 0: case 1: { uint8_t w = (uint8_t) v; memcpy(p, &w, 1); break; }
    case 2: case 3: { uint16_t w = (uint16_t) v; memcpy(p, &w, 2); break; }
    case 4: case 5: { uint32_t w = (uint32_t) v; memcpy(p, &w, 4); break; }
    default: memcpy(p, &v, 8); break;
    }
}
double loft_crt_stack_get_float(int64_t store, int64_t at, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    const uint8_t *p = loft_crt_slot_at(cx, store, at);
    if (single) { float f; memcpy(&f, p, 4); return (double) f; }
    double d;
    memcpy(&d, p, 8);
    return d;
}
void loft_crt_stack_put_float(int64_t store, int64_t at, const double *v, int64_t n, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    uint8_t *p = loft_crt_slot_at(cx, store, at);
    double d = n > 0 ? v[0] : 0.0;
    if (single) { float f = (float) d; memcpy(p, &f, 4); }
    else memcpy(p, &d, 8);
}
/* `(R-StackBase)` — the frame area's address for the run's dispatch loop, as an integer a loft
 * local holds; taken again after anything that can grow the stack store. */
int64_t loft_crt_stack_base(int64_t store) {
    loft_cx *cx = &loft_main_cx;
    return (int64_t) (uintptr_t) loft_crt_slot_at(cx, store, 0);
}
/* A routine the dispatch loop calls at every step: a shipped program's link-time optimisation
 * takes it into the caller whatever the caller's size (`extern` keeps the definition for a
 * build that links the shim as a library). */
#if defined(__GNUC__)
#define LOFT_STEP_FN __attribute__((always_inline)) inline
#else
#define LOFT_STEP_FN
#endif
/* The value at byte `at` from the address `base` — held code bytes or the stack's frame area —
 * and one written there, with no test of the position: the dispatch loop tests its positions
 * once a step.  `loft_crt_peek` / `loft_crt_poke` are what the loft bodies call (the width as
 * `loft_crt_stack_get` numbers it); the twins are one load or store each. */
#define LOFT_AT(base, at) ((uint8_t *) (uintptr_t) (base) + (at))
#define LOFT_PEEK(name, ctype) \
    extern int64_t loft_twin_peek_##name(int64_t base, int64_t at); \
    LOFT_STEP_FN int64_t loft_twin_peek_##name(int64_t base, int64_t at) { \
        ctype v; \
        memcpy(&v, LOFT_AT(base, at), sizeof v); \
        return (int64_t) v; \
    }
LOFT_PEEK(u8, uint8_t)
LOFT_PEEK(i8, int8_t)
LOFT_PEEK(u16, uint16_t)
LOFT_PEEK(i16, int16_t)
LOFT_PEEK(u32, uint32_t)
LOFT_PEEK(i32, int32_t)
LOFT_PEEK(i64, int64_t)
#define LOFT_POKE(name, ctype) \
    extern void loft_twin_poke_##name(int64_t base, int64_t at, int64_t v); \
    LOFT_STEP_FN void loft_twin_poke_##name(int64_t base, int64_t at, int64_t v) { \
        ctype w = (ctype) v; \
        memcpy(LOFT_AT(base, at), &w, sizeof w); \
    }
LOFT_POKE(u8, uint8_t)
LOFT_POKE(u32, uint32_t)
LOFT_POKE(i64, int64_t)
extern double loft_twin_peek_f64(int64_t base, int64_t at);
extern void loft_twin_poke_f64(int64_t base, int64_t at, double v);
LOFT_STEP_FN double loft_twin_peek_f64(int64_t base, int64_t at) {
    double v;
    memcpy(&v, LOFT_AT(base, at), 8);
    return v;
}
LOFT_STEP_FN void loft_twin_poke_f64(int64_t base, int64_t at, double v) {
    loft_cx *cx = &loft_main_cx;
    memcpy(LOFT_AT(base, at), &v, 8);
}
extern float loft_twin_peek_f32(int64_t base, int64_t at);
extern void loft_twin_poke_f32(int64_t base, int64_t at, float v);
LOFT_STEP_FN float loft_twin_peek_f32(int64_t base, int64_t at) {
    float v;
    memcpy(&v, LOFT_AT(base, at), 4);
    return v;
}
LOFT_STEP_FN void loft_twin_poke_f32(int64_t base, int64_t at, float v) {
    loft_cx *cx = &loft_main_cx;
    memcpy(LOFT_AT(base, at), &v, 4);
}
void loft_crt_move(int64_t base, int64_t from, int64_t to, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    (void) cx;
    LOFT_OP_MOVED_COPY((size_t) n);
    memmove(LOFT_AT(base, to), LOFT_AT(base, from), (size_t) n);
}
extern void loft_twin_move(int64_t base, int64_t from, int64_t to, int64_t n);
LOFT_STEP_FN void loft_twin_move(int64_t base, int64_t from, int64_t to, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    (void) cx;
    LOFT_OP_MOVED_COPY((size_t) n);
    memmove(LOFT_AT(base, to), LOFT_AT(base, from), (size_t) n);
}
int64_t loft_crt_peek(int64_t which, int64_t base, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    const uint8_t *p = LOFT_AT(base, at);
    switch (which) {
    case 0: { uint8_t v; memcpy(&v, p, 1); return v; }
    case 1: { int8_t v; memcpy(&v, p, 1); return v; }
    case 2: { uint16_t v; memcpy(&v, p, 2); return v; }
    case 3: { int16_t v; memcpy(&v, p, 2); return v; }
    case 4: { uint32_t v; memcpy(&v, p, 4); return v; }
    case 5: { int32_t v; memcpy(&v, p, 4); return v; }
    default: { int64_t v; memcpy(&v, p, 8); return v; }
    }
}
double loft_crt_peek_f64(int64_t base, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    double v;
    memcpy(&v, LOFT_AT(base, at), 8);
    return v;
}
void loft_crt_poke(int64_t which, int64_t base, int64_t at, int64_t v, int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    uint8_t *p = LOFT_AT(base, at);
    if (is_null) v = INT64_MIN; /* the integer null's pattern, cut to the width */
    switch (which) {
    case 0: case 1: { uint8_t w = (uint8_t) v; memcpy(p, &w, 1); break; }
    case 2: case 3: { uint16_t w = (uint16_t) v; memcpy(p, &w, 2); break; }
    case 4: case 5: { uint32_t w = (uint32_t) v; memcpy(p, &w, 4); break; }
    default: memcpy(p, &v, 8); break;
    }
}
void loft_crt_poke_f64(int64_t base, int64_t at, const double *v, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    double d = n > 0 ? v[0] : 0.0;
    memcpy(LOFT_AT(base, at), &d, 8);
}

/* A reference in a frame slot, by address: written, copied, and the two reads that answer one
 * (`loft_crt_vec_get`, `loft_crt_get_dbref`) writing it in place; a null index reads null. */
typedef struct { uint32_t store, rec, pos; } loft_crt_slot_ref;
extern void loft_twin_poke_ref(int64_t to, int64_t store, int64_t rec, int64_t pos);
extern void loft_twin_copy_ref(int64_t from, int64_t to);
LOFT_STEP_FN void loft_twin_poke_ref(int64_t to, int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_slot_ref v = { (uint32_t) store, (uint32_t) rec, (uint32_t) pos };
    memcpy(LOFT_AT(to, 0), &v, 12);
}
LOFT_STEP_FN void loft_twin_copy_ref(int64_t from, int64_t to) {
    loft_cx *cx = &loft_main_cx;
    memmove(LOFT_AT(to, 0), LOFT_AT(from, 0), 12);
}
static int64_t loft_crt_slot_part(loft_cx *cx, loft_ref r, int64_t part) {
    return part == 0 ? (int64_t) r.store_nr : part == 1 ? (int64_t) r.rec : (int64_t) r.pos;
}
int64_t loft_crt_vec_get_part(int64_t part, int64_t store, int64_t rec, int64_t pos, int64_t size, int64_t idx) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, part == 0 ? 0xFFFF : 0);
    if (!loft_crt_vec_ok(cx, store, rec, pos)) { LOFT_CRT_END(cx); return part == 0 ? 0xFFFF : 0; }
    int64_t v = loft_crt_slot_part(cx, loft_vec_get(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size, idx), part);
    LOFT_CRT_END(cx);
    return v;
}
int64_t loft_crt_get_dbref_part(int64_t part, int64_t store, int64_t rec, int64_t pos, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, part == 0 ? 0xFFFF : 0);
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, 12)) { LOFT_CRT_END(cx); return part == 0 ? 0xFFFF : 0; }
    int64_t v = loft_crt_slot_part(cx, loft_get_dbref(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld), part);
    LOFT_CRT_END(cx);
    return v;
}
/* The null of an index that names no element is the REPORTED one (`DbRef::NULL_REPORTED`). */
void loft_twin_vec_get_to(int64_t to, int64_t store, int64_t rec, int64_t pos, int64_t size, int64_t idx) {
    loft_cx *cx = &loft_main_cx;
    if (loft_crt_test_armed) {
        if (loft_crt_test_faulted) { loft_twin_poke_ref(to, 0xFFFF, 0, 0); return; }
        cx->in_test = 1;
        if (setjmp(cx->test_jmp) != 0) {
            cx->in_test = 0;
            loft_crt_test_faulted = 1;
            loft_twin_poke_ref(to, 0xFFFF, 0, 0);
            return;
        }
    }
    if (!loft_crt_vec_ok(cx, store, rec, pos)) { LOFT_CRT_END(cx); loft_twin_poke_ref(to, 0xFFFF, 0, 0x80000000); return; }
    loft_ref r = idx == INT64_MIN ? loft_ref_null_reported(cx) : loft_vec_get(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size, idx);
    loft_twin_poke_ref(to, r.store_nr, r.rec, r.pos);
    LOFT_CRT_END(cx);
}
void loft_twin_get_dbref_to(int64_t to, int64_t store, int64_t rec, int64_t pos, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    if (loft_crt_test_armed) {
        if (loft_crt_test_faulted) { loft_twin_poke_ref(to, 0xFFFF, 0, 0); return; }
        cx->in_test = 1;
        if (setjmp(cx->test_jmp) != 0) {
            cx->in_test = 0;
            loft_crt_test_faulted = 1;
            loft_twin_poke_ref(to, 0xFFFF, 0, 0);
            return;
        }
    }
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, 12)) { LOFT_CRT_END(cx); loft_twin_poke_ref(to, 0xFFFF, 0, 0); return; }
    loft_ref r = loft_get_dbref(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld);
    loft_twin_poke_ref(to, r.store_nr, r.rec, r.pos);
    LOFT_CRT_END(cx);
}

/* The text a slot holds — a local's (`arg` 0) or an argument's (1) — copied into `out` when it
 * fits: its length, or -1 for the null text. */
int64_t loft_crt_slot_text(char *out, int64_t cap, int64_t store, int64_t at, int64_t arg) {
    loft_cx *cx = &loft_main_cx;
    loft_str v;
    if (arg) {
        /* A view with no pointer is the null text (`@C171`, `Str::is_null`). */
        v = *(loft_str *) loft_crt_slot_at(cx, store, at);
    } else {
        v = loft_view(cx, (loft_text *) loft_crt_slot_at(cx, store, at));
    }
    if (loft_str_is_null(cx, v)) return -1;
    int64_t len = (int64_t) v.len;
    if (len <= cap && len > 0) memcpy(out, v.p, (size_t) len);
    return len;
}

/* A local's slot as `OpInitText` leaves it: the empty text, no buffer. */
void loft_crt_slot_text_init(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    memset(loft_crt_slot_at(cx, store, at), 0, sizeof(loft_text));
}

/* A local set to `val` (or the null text). */
void loft_crt_set_slot_text(int64_t store, int64_t at, const char *val, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, store, at);
    LOFT_CRT_TT_MUT(store, at, t, loft_text_set(cx, t, loft_crt_str(cx, val, bytes)));
}

/* `val` appended to a local (`OpAppendText`, `loft_text_concat`): a null local stays null, a null
 * `val` makes it null (`@FR-E-NullArg`). */
void loft_crt_slot_text_append(int64_t store, int64_t at, const char *val, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, store, at);
    LOFT_CRT_TT_MUT(store, at, t, loft_text_concat(cx, t, loft_crt_str(cx, val, bytes)));
}

/* `OpClearText`: the local emptied, its buffer kept. */
void loft_crt_slot_text_clear(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, store, at);
    LOFT_CRT_TT_MUT(store, at, t, loft_text_set(cx, t, loft_lit(cx, "", 0)));
}

/* `OpFreeText`: the local's buffer released; the slot reads as the empty text. */
void loft_crt_slot_text_free(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, store, at);
    if (t->cap > 0 && t->p && loft_crt_tt_remove(t->p)) loft_crt_tt_frees++;
    loft_text_free(cx, t);
}

void loft_crt_release_halted_text_slot(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    if (store < 0 || (uint32_t) store >= cx->nstores || !cx->stores[store].live || at < 0) return;
    loft_store_t *s = &cx->stores[store];
    if (s->size <= LOFT_ST_PRIMARY) return;
    size_t frame_bytes = (size_t) (s->size - LOFT_ST_PRIMARY) * 8;
    if (frame_bytes < 8 + (size_t) at + sizeof(loft_text)) return;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, store, at);
    if (t->cap == 0 || !t->p) return;
    for (size_t i = 0; i < loft_crt_tt_n; i++) {
        if (loft_crt_tt_buf[i].p == t->p && loft_crt_tt_buf[i].cap == t->cap && loft_crt_tt_buf[i].store == store) {
            loft_crt_slot_text_free(store, at);
            return;
        }
    }
}

static void loft_crt_own_str_add(char *p, size_t len, int64_t store, int64_t at, uint8_t is_arg_slot);
static void loft_crt_own_str_remove(const char *p);

/* An argument's slot: a view of a copy of `val`, or the null text's view (no pointer). */
void loft_crt_set_slot_arg(int64_t store, int64_t at, const char *val, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_str v = loft_crt_str(cx, val, bytes);
    if (loft_str_is_null(cx, v)) {
        *(loft_str *) loft_crt_slot_at(cx, store, at) = v;
        return;
    }
    char *copy = (char *) malloc(v.len + 1);
    if (!copy) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(copy, v.p, v.len);
    copy[v.len] = 0;
    if (loft_crt_subject_on || (store >= 0 && (uint32_t) store < loft_crt_subject_cap && loft_crt_subject_store[store]))
        loft_crt_own_str_add(copy, v.len, store, at, 1);
    loft_str *a = (loft_str *) loft_crt_slot_at(cx, store, at);
    a->p = copy;
    a->len = v.len;
}

/* The call's return: the argument's copy released. */
void loft_crt_slot_arg_free(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_str *a = (loft_str *) loft_crt_slot_at(cx, store, at);
    loft_crt_own_str_remove(a->p);
    free((char *) a->p);
    a->p = 0;
    a->len = 0;
}

/* ── The run image's runner (@PLN91, handoff-2026-11-13-run-image.md step 3): the Rust
 * interpreter's stack image, read and written at the Rust positions.  A text temporary is a
 * 16-byte `loft_str` view, a text local a 24-byte `loft_text`, as the Rust frame holds them. */

/* `OpConstText`: a view of `len` bytes of the image's code at `from` — the bytes stay where the
 * image holds them. */
void loft_crt_stack_str_code(int64_t store, int64_t at, const char *code, int64_t from, int64_t len) {
    loft_cx *cx = &loft_main_cx;
    loft_str *v = (loft_str *) loft_crt_slot_at(cx, store, at);
    v->p = code + from;
    v->len = (size_t) len;
}

/* Bytes held for a run's text views — the code, the constant store's texts — in memory of their
 * own, which no store's growth moves; its address as an integer.  Held for the program's life. */
int64_t loft_crt_hold_bytes(const uint8_t *b, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    uint8_t *p = (uint8_t *) malloc(n > 0 ? (size_t) n : 1);
    if (p && n > 0) memcpy(p, b, (size_t) n);
    return (int64_t) (uintptr_t) p;
}

/* `bytes` of zeroed memory of its own, held for the program's life. */
int64_t loft_crt_hold_room(int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    return (int64_t) (uintptr_t) calloc(bytes > 0 ? (size_t) bytes : 1, 1);
}

/* A view of `len` held bytes at `from` (`loft_crt_hold_bytes`) in the frame slot at `at`. */
void loft_crt_stack_str_held(int64_t store, int64_t at, int64_t base, int64_t from, int64_t len) {
    loft_cx *cx = &loft_main_cx;
    loft_str *v = (loft_str *) loft_crt_slot_at(cx, store, at);
    v->p = (const char *) (uintptr_t) base + from;
    v->len = (size_t) len;
}

/* The unsigned 32-bit value at `at` of held bytes. */
int64_t loft_crt_held_u32(int64_t base, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    uint32_t v = 0;
    if (base) memcpy(&v, (const uint8_t *) (uintptr_t) base + at, 4);
    return (int64_t) v;
}

/* `OpVarText`: a view of the text local at `src`. */
void loft_crt_stack_str_of_text(int64_t store, int64_t at, int64_t src) {
    loft_cx *cx = &loft_main_cx;
    *(loft_str *) loft_crt_slot_at(cx, store, at) = loft_view(cx, (loft_text *) loft_crt_slot_at(cx, store, src));
}

/* `OpAppendText`: the view at `src` appended to the text local at `at`. */
void loft_crt_stack_text_append_str(int64_t store, int64_t at, int64_t src) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, store, at);
    LOFT_CRT_TT_MUT(store, at, t, loft_text_concat(cx, t, *(loft_str *) loft_crt_slot_at(cx, store, src)));
}

/* `OpConstFloat` and its kin: `n` bytes of the image's code at `from` copied onto the stack at
 * `at` as they stand — a constant's bits, which the runner does not reinterpret. */
void loft_crt_stack_code_bytes(int64_t store, int64_t at, const char *code, int64_t from, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    memcpy(loft_crt_slot_at(cx, store, at), code + from, (size_t) n);
}

/* `OpConvTextFromNull`: the null text's view (no pointer, `@C171`) pushed at `at`. */
void loft_crt_stack_str_null(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    *(loft_str *) loft_crt_slot_at(cx, store, at) = loft_null_text(cx);
}

/* `OpGetText`: a view of the text the field at `fld` of `(s, r, p)` holds, pushed at `at` — the
 * bytes stay in the store. */
void loft_crt_stack_str_of_field(int64_t store, int64_t at, int64_t s, int64_t r, int64_t p, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    if (loft_crt_test_armed) {
        if (loft_crt_test_faulted) { *(loft_str *) loft_crt_slot_at(cx, store, at) = loft_null_text(cx); return; }
        cx->in_test = 1;
        if (setjmp(cx->test_jmp) != 0) {
            cx->in_test = 0;
            loft_crt_test_faulted = 1;
            *(loft_str *) loft_crt_slot_at(cx, store, at) = loft_null_text(cx);
            return;
        }
    }
    if (!loft_crt_text_field_ok(cx, s, r, p, (uint32_t) fld)) {
        *(loft_str *) loft_crt_slot_at(cx, store, at) = loft_null_text(cx);
        LOFT_CRT_END(cx);
        return;
    }
    *(loft_str *) loft_crt_slot_at(cx, store, at) = loft_get_text(cx, loft_crt_ref(cx, s, r, p), (uint32_t) fld);
    LOFT_CRT_END(cx);
}

/* A `*_dest` native's write: `val` appended to the text the reference `(s, r, p)` names — a text
 * local of the stack store, or a text a store holds. */
void loft_crt_host_output(const char *msg, int64_t bytes) {
    loft_host_output(&loft_main_cx, loft_crt_str(&loft_main_cx, msg, bytes));
}

/* What the host sent within `wait_ms` (all of it for a negative wait), appended to the text a
 * reference names. */
void loft_crt_host_input(int64_t s, int64_t r, int64_t p, int64_t wait_ms) {
    loft_cx *cx = &loft_main_cx;
    loft_text in = loft_host_input(cx, wait_ms);
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    if (t) LOFT_CRT_TT_MUT(s, r == LOFT_ST_PRIMARY ? p - 8 : -1, t, loft_text_concat(cx, t, loft_view(cx, &in)));
    loft_text_free(cx, &in);
}

void loft_crt_ref_text_append(int64_t s, int64_t r, int64_t p, const char *val, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    if (t) LOFT_CRT_TT_MUT(s, r == LOFT_ST_PRIMARY ? p - 8 : -1, t, loft_text_concat(cx, t, loft_crt_str(cx, val, bytes)));
}

/* A rendering appended in place to the text a format operator writes: the text local in the
 * stack store's frame slot `at` (`rec` -1, `store` the stack) or the text `(store, rec, pos)`
 * names — the runtime's own formatter writing into it, no buffer between (`OpFormatInt`,
 * `OpFormatFloat`, `OpFormatText` and their stack forms).  A float arrives as its bits. */
static loft_text *loft_crt_fmt_target(loft_cx *cx, int64_t store, int64_t rec, int64_t pos) {
    if (rec < 0) return (loft_text *) loft_crt_slot_at(cx, store, pos);
    return (loft_text *) loft_place(cx, loft_crt_ref(cx, store, rec, pos), 0);
}
void loft_crt_append_int(int64_t store, int64_t rec, int64_t pos, int64_t val, int64_t is_null,
                         int64_t radix, int64_t width, int64_t token, int64_t plus, int64_t note,
                         int64_t dir) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = loft_crt_fmt_target(cx, store, rec, pos);
    int64_t at = rec < 0 ? pos : (rec == LOFT_ST_PRIMARY ? pos - 8 : -1);
    if (t) LOFT_CRT_TT_MUT(store, at, t, loft_format_long(cx, t, is_null ? LOFT_NULL : val, (uint8_t) radix, width, (uint8_t) token,
                                                          (int) plus, (int) note, (int) dir));
}
void loft_crt_append_float(int64_t store, int64_t rec, int64_t pos, int64_t bits, int64_t is_null,
                           int64_t width, int64_t prec, int64_t token, int64_t plus, int64_t dir,
                           int64_t single) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = loft_crt_fmt_target(cx, store, rec, pos);
    int64_t at = rec < 0 ? pos : (rec == LOFT_ST_PRIMARY ? pos - 8 : -1);
    double v;
    memcpy(&v, &bits, 8);
    if (is_null) v = NAN;
    if (t) LOFT_CRT_TT_MUT(store, at, t, loft_format_float(cx, t, v, width, prec, (uint8_t) token, (int) plus, (int) dir, (int) single));
}
void loft_crt_append_text(int64_t store, int64_t rec, int64_t pos, const char *val, int64_t bytes,
                          int64_t width, int64_t dir, int64_t token) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = loft_crt_fmt_target(cx, store, rec, pos);
    int64_t at = rec < 0 ? pos : (rec == LOFT_ST_PRIMARY ? pos - 8 : -1);
    if (t) LOFT_CRT_TT_MUT(store, at, t, loft_format_text(cx, t, loft_crt_str(cx, val, bytes), width, (int) dir, (uint8_t) token));
}

/* The null text appended to the text the reference names, which makes it null: what a Rust
 * native's destination form writes for an absent answer (`text_null::put`).  Absence is an
 * identity (`@C171`), never the one NUL byte it once was. */
void loft_crt_ref_text_append_null(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    if (t) LOFT_CRT_TT_MUT(s, r == LOFT_ST_PRIMARY ? p - 8 : -1, t, loft_text_concat(cx, t, loft_null_text(cx)));
}

/* `OpClearStackText`: the text the reference `(s, r, p)` names emptied, its buffer kept. */
void loft_crt_ref_text_clear(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    if (t) LOFT_CRT_TT_MUT(s, r == LOFT_ST_PRIMARY ? p - 8 : -1, t, loft_text_set(cx, t, loft_lit(cx, "", 0)));
}

/* `OpCastTextFromBool`: the view of "true", "false" or — for the null boolean (255) — the null
 * text, pushed at `at`. */
void loft_crt_stack_str_bool(int64_t store, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    *(loft_str *) loft_crt_slot_at(cx, store, at) = v == 1 ? loft_lit(cx, "true", 4)
        : v == 255 ? loft_null_text(cx) : loft_lit(cx, "false", 5);
}

/* `OpGetStackText`: a view of the text the reference `(s, r, p)` names, pushed at `at`. */
void loft_crt_stack_str_of_ref(int64_t store, int64_t at, int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    *(loft_str *) loft_crt_slot_at(cx, store, at) = t ? loft_view(cx, t) : loft_null_text(cx);
}

/* A run image's constant (`OpConstRef`): a fresh store adopting `bytes` — the store as Rust built
 * it — as its image (`loft_image_adopt`, the loader `store_load` uses); its reference written
 * into `io`.  Answers 0 when the image is refused. */
int64_t loft_crt_store_from_image(int64_t *io, int64_t n_io, const char *bytes, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = loft_ref_null(cx);
    loft_database(cx, &r, 8);
    uint8_t *copy = (uint8_t *) malloc((size_t) n);
    if (!copy) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(copy, bytes, (size_t) n);
    if (!loft_image_adopt(cx, r, copy, (size_t) n, 0, 0, "a constant", "run image")) return 0;
    loft_crt_put_ref(cx, io, n_io, r);
    return 1;
}

/* Is store `nr` live?  A freed store answers 0 (`Store::is_free`). */
int64_t loft_crt_store_live(int64_t nr) {
    loft_cx *cx = &loft_main_cx;
    return nr >= 0 && nr < cx->nstores && cx->stores[nr].live ? 1 : 0;
}

/* Does live store `nr` hold nothing but its root record (`Store::holds_only_root`)?  A store that
 * is not live answers 0. */
int64_t loft_crt_store_only_root(int64_t nr) {
    loft_cx *cx = &loft_main_cx;
    return nr >= 0 && nr < cx->nstores && cx->stores[nr].live && loft_st_holds_only_root(cx, &cx->stores[nr]) ? 1 : 0;
}

/* The type a typed mint gave store `nr`'s root (`Store::known_type`), 65535 for none. */
int64_t loft_crt_store_known(int64_t nr) {
    loft_cx *cx = &loft_main_cx;
    return nr >= 0 && nr < cx->nstores ? cx->stores[nr].known : 0xFFFF;
}

/* As `Stores::place_record_prefilled` when the host names no store: the fresh store keeps the
 * placed record's type. */
void loft_crt_set_store_known(int64_t nr, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    if (nr >= 0 && nr < cx->nstores) cx->stores[nr].known = (uint16_t) tp;
}

/* The run image's runner (step 3): text views on the stack as `State::get_text_sub`,
 * `text_character` and `text_walk_step` work them, through the runtime's own rules. */

/* OpGetTextSub: the view at `at` replaced by its `from..till` slice — the two raw words above
 * it (`till` i32::MIN: the one character at `from`) — snapped to character boundaries. */
void loft_crt_stack_text_sub(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_str *v = (loft_str *) loft_crt_slot_at(cx, store, at);
    int64_t from = *(int64_t *) loft_crt_slot_at(cx, store, at + 16);
    int64_t till = *(int64_t *) loft_crt_slot_at(cx, store, at + 24);
    *v = loft_text_sub(cx, *v, from, till);
}

/* OpTextCharacter: the character holding byte `idx` — the raw word above the view at `at` — of
 * that view, 0 out of range. */
int64_t loft_crt_stack_text_char(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    int64_t idx = *(int64_t *) loft_crt_slot_at(cx, store, at + 16);
    return (int64_t) loft_text_char(cx, *(loft_str *) loft_crt_slot_at(cx, store, at), idx);
}

/* OpTextWalkStep: a `for c in t` step, the frame slots addressed from the stack top `sp`: the
 * character at byte `next` of the text at `src` (a local's text, `arg` 0, or a view) read into
 * `c`, `index` set to where it starts and `next` moved past it — by one byte at least. */
void loft_crt_text_walk_step(int64_t store, int64_t sp, int64_t c, int64_t index, int64_t next, int64_t src,
                             int64_t arg) {
    loft_cx *cx = &loft_main_cx;
    int64_t *nx = (int64_t *) loft_crt_slot_at(cx, store, sp - next);
    int64_t at = *nx;
    loft_str t = arg ? *(loft_str *) loft_crt_slot_at(cx, store, sp - src)
                     : loft_view(cx, (loft_text *) loft_crt_slot_at(cx, store, sp - src));
    uint32_t ch = loft_str_is_null(cx, t) ? 0 : loft_text_char(cx, t, at);
    int64_t w = ch == 0 ? 0 : ch < 0x80 ? 1 : ch < 0x800 ? 2 : ch < 0x10000 ? 3 : 4;
    int64_t moved = at == LOFT_NULL ? LOFT_NULL : at + w;
    if (moved <= at) moved = at == LOFT_NULL ? LOFT_NULL : at + 1;
    *(int64_t *) loft_crt_slot_at(cx, store, sp - index) = at;
    *nx = moved;
    *(uint32_t *) loft_crt_slot_at(cx, store, sp - c) = ch;
}

/* The text a frame slot holds — a local's (`arg` 0) or a view (1) — as `State::local_text`. */
static loft_str loft_crt_local_text(loft_cx *cx, int64_t store, int64_t at, int64_t arg) {
    if (arg) {
        /* A view with no pointer is the null text (`@C171`, `Str::is_null`): kept as it is. */
        return *(loft_str *) loft_crt_slot_at(cx, store, at);
    }
    return loft_view(cx, (loft_text *) loft_crt_slot_at(cx, store, at));
}

/* OpTextEndJump's size: the byte length of the text at `at`, 0 for the null text. */
int64_t loft_crt_local_text_len(int64_t store, int64_t at, int64_t arg) {
    loft_cx *cx = &loft_main_cx;
    return (int64_t) loft_crt_local_text(cx, store, at, arg).len;
}

/* OpTextNullJump: is the text at `at` the null text? */
int64_t loft_crt_local_text_null(int64_t store, int64_t at, int64_t arg) {
    loft_cx *cx = &loft_main_cx;
    return loft_str_is_null(cx, loft_crt_local_text(cx, store, at, arg)) ? 1 : 0;
}

/* A text view in its frame slot at `at`, measured and compared in place — what an arm of the
 * dispatch loop answers `OpSizeText` (`which` 0: bytes), `OpLengthText` (1: characters) and
 * `OpConvBoolFromText` (2: is it a text at all) with, and `OpEqText`, `OpLtText`, `OpLeText`
 * (`which` 0, 1, 2) for the views at `a` and `b`; the character holding byte `idx` of one. */
int64_t loft_crt_view_measure(int64_t which, int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_str v = *(loft_str *) loft_crt_slot_at(cx, store, at);
    return which == 0 ? loft_text_size(cx, v) : which == 1 ? loft_text_length(cx, v) : !loft_str_is_null(cx, v);
}
int64_t loft_crt_view_compare(int64_t which, int64_t store, int64_t a, int64_t b) {
    loft_cx *cx = &loft_main_cx;
    loft_str x = *(loft_str *) loft_crt_slot_at(cx, store, a), y = *(loft_str *) loft_crt_slot_at(cx, store, b);
    return which == 0 ? loft_str_eq(cx, x, y) : which == 1 ? loft_text_lt(cx, x, y) : loft_text_le(cx, x, y);
}
int64_t loft_crt_view_char(int64_t store, int64_t at, int64_t idx) {
    loft_cx *cx = &loft_main_cx;
    loft_str v = *(loft_str *) loft_crt_slot_at(cx, store, at);
    return loft_str_is_null(cx, v) ? 0 : (int64_t) loft_text_char(cx, v, idx);
}
/* The text natives on the views in their slots, no text copied out: `find` (`which` 0) and
 * `rfind` (1) of the view at `val` in the one at `self`, whether that one starts (2) or ends
 * (3) with it; the null text reads as the empty one, as the natives' loft ports read it. */
int64_t loft_crt_view_search(int64_t which, int64_t store, int64_t self, int64_t val) {
    loft_cx *cx = &loft_main_cx;
    /* A null text is searched as its own bytes, the one NUL (`STRING_NULL`), as the Rust natives
     * search `Str::str()`: `t.contains("\0")` asks for a NUL byte, and is not the empty needle
     * every text holds. */
    loft_str s = *(loft_str *) loft_crt_slot_at(cx, store, self), v = *(loft_str *) loft_crt_slot_at(cx, store, val);
    return which == 0 ? loft_find(cx, s, v) : which == 1 ? loft_rfind(cx, s, v)
         : which == 2 ? (int64_t) loft_starts_with(cx, s, v) : (int64_t) loft_ends_with(cx, s, v);
}
/* `text.byte_at(i)` of the view at `at`: 0 out of range. */
int64_t loft_crt_view_byte(int64_t store, int64_t at, int64_t i) {
    loft_cx *cx = &loft_main_cx;
    loft_str s = *(loft_str *) loft_crt_slot_at(cx, store, at);
    return loft_str_is_null(cx, s) ? 0 : loft_byte_at(cx, s, i);
}
/* `OpSetText` / `OpSetTextReplace` (`refill`) of the view in the slot at `at`, and that view
 * appended to the text a reference names (`loft_crt_ref_text_append`): no copy of the text
 * is made on the way. */
void loft_crt_set_text_view(int64_t store, int64_t rec, int64_t pos, int64_t fld, int64_t stk, int64_t at,
                            int64_t refill) {
    loft_cx *cx = &loft_main_cx;
    loft_str v = *(loft_str *) loft_crt_slot_at(cx, stk, at);
    if (refill) loft_refill_text(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld, v);
    else loft_set_text(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld, v);
}
void loft_crt_ref_text_append_view(int64_t s, int64_t r, int64_t p, int64_t stk, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    loft_str v = *(loft_str *) loft_crt_slot_at(cx, stk, at);
    if (t) LOFT_CRT_TT_MUT(s, r == LOFT_ST_PRIMARY ? p - 8 : -1, t, loft_text_concat(cx, t, v));
}

/* A program's own `#c` binding, called as the interpreter's `c_call` calls it: the symbol looked
 * up once per native (`idx`) in what the process has loaded, each argument read at its stack
 * slot's width (`args`: `b` a byte, `c` four bytes, `i` eight; the first deepest under `top`)
 * and handed over as a 64-bit integer, the answer narrowed to the C return's width and sign
 * (`ret_bits` 0 for none).  -1 in `*ok` where the symbol is not found or the arity is past the
 * ladder; the caller stops the run then.  `ret_bits` 65 and 33 are a `double` and a `float`; 66 is a
 * `char *` the loft side holds as a text: its bytes copied (null stays null, @C80), never freed, and
 * written to the text whose reference lies at `top`. */
#define LOFT_CRT_CCALLS 4096
int64_t loft_crt_long_bits(void) { return (int64_t) (8 * sizeof(long)); }
int64_t loft_crt_char_signed(void) { return (char) -1 < 0; }

/* A C function called on `n` arguments, each a 64-bit integer.  One that takes fewer than its rung
 * leaves the rest unread. */
#define LOFT_CRT_A4(i) a[i], a[i + 1], a[i + 2], a[i + 3]
#define LOFT_CRT_A16(i) LOFT_CRT_A4(i), LOFT_CRT_A4(i + 4), LOFT_CRT_A4(i + 8), LOFT_CRT_A4(i + 12)
#define LOFT_CRT_T4 int64_t, int64_t, int64_t, int64_t
#define LOFT_CRT_T16 LOFT_CRT_T4, LOFT_CRT_T4, LOFT_CRT_T4, LOFT_CRT_T4
#define LOFT_CRT_CALL(R, f, n) \
    ((n) == 0 ? ((R (*)(void)) (f))() \
     : (n) <= 16 ? ((R (*)(LOFT_CRT_T16)) (f))(LOFT_CRT_A16(0)) \
                 : ((R (*)(LOFT_CRT_T16, LOFT_CRT_T16)) (f))(LOFT_CRT_A16(0), LOFT_CRT_A16(16)))
static void *loft_crt_cfn[LOFT_CRT_CCALLS];

/* The program's C libraries (`Data::c_libraries`), put in the tables a compiled unit fills from
 * its own (`loft_cl`, `loft_cls`, `loft_col`): so a symbol is looked for, and
 * `c_library_available` answers, as there.  `cands` and `syms`: one a line.  An optional one is
 * opened when it is first asked for; any other now, 0 where none of its candidates opens. */
#define LOFT_CRT_LIBS 64
static const char *loft_crt_cl[LOFT_CRT_LIBS];
static const char *const *loft_crt_cls[LOFT_CRT_LIBS];
static loft_c_optlib loft_crt_col[LOFT_CRT_LIBS];
static char *loft_crt_copy(const char *s, int64_t n) {
    char *c = (char *) malloc((size_t) n + 1);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(c, s, (size_t) n);
    c[n] = 0;
    return c;
}
/* The lines of `s` as a table that ends in a null. */
static const char *const *loft_crt_lines(const char *s, int64_t n) {
    int64_t rows = 0;
    for (int64_t i = 0; i < n; i++) rows += s[i] == '\n';
    const char **out = (const char **) malloc(sizeof *out * (size_t) (rows + 2));
    if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
    int64_t at = 0;
    size_t k = 0;
    while (at < n) {
        int64_t end = at;
        while (end < n && s[end] != '\n') end++;
        out[k++] = loft_crt_copy(s + at, end - at);
        at = end + 1;
    }
    out[k] = 0;
    return out;
}
int64_t loft_crt_library(const char *name, int64_t nl, const char *pkg, int64_t pl, const char *cands, int64_t cl,
                         const char *syms, int64_t sl, int64_t optional) {
    loft_cx *cx = &loft_main_cx;
    if (loft_ncl >= LOFT_CRT_LIBS || loft_ncol >= LOFT_CRT_LIBS) return 0;
    const char *const *cv = loft_crt_lines(cands, cl);
    if (optional) {
        loft_c_optlib o = { loft_crt_copy(name, nl), loft_crt_copy(pkg, pl), cv, loft_crt_lines(syms, sl) };
        loft_crt_col[loft_ncol++] = o;
        loft_col = loft_crt_col;
        return 1;
    }
#if defined(LOFT_DL)
    for (const char *const *c = cv; *c && loft_ncbl_handles < 64; c++) {
        void *h = loft_dl_open(cx, *c, LOFT_DL_LOCAL);
        if (!h) continue;
        loft_cbl_handles[loft_ncbl_handles++] = h;
        loft_crt_cl[loft_ncl] = loft_crt_copy(name, nl);
        loft_crt_cls[loft_ncl++] = loft_crt_lines(syms, sl);
        loft_cl = loft_crt_cl;
        loft_cls = loft_crt_cls;
        return 1;
    }
#endif
    return 0;
}
/* Does the system's loader find `lib`?  Opening it is the only answer that counts: where it looks is
 * its own affair.  1 also where this program opens no libraries, for then none is asked of it. */
int64_t loft_crt_loads(const char *lib, int64_t ll) {
#if defined(LOFT_DL)
    char *name = loft_crt_copy(lib, ll);
    void *h = loft_dl_open(&loft_main_cx, name, LOFT_DL_LOCAL);
    free(name);
    return h != 0;
#else
    (void) lib; (void) ll;
    return 1;
#endif
}
/* The components loft ships that the program's packages name (`[native] component`, @PLN205), each with
 * the library that was found or why there is none.  A function of one is called through its bridge
 * (`loft_register_bridges_cx_v1`) with this program's own context of the component
 * (`loft_component_cx`), as the C backend calls its typed symbol. */
#define LOFT_CRT_COMPONENTS 4
static struct { char *name, *path, *why; } loft_crt_comps[LOFT_CRT_COMPONENTS];
static int loft_crt_ncomps = 0;
static const char *loft_crt_base_name(const char *path) {
    const char *b = path;
    for (const char *p = path; *p; p++) if (*p == '/' || *p == '\\') b = p + 1;
    return b;
}
void loft_crt_component(const char *name, int64_t nl, const char *path, int64_t pl, const char *why, int64_t wl) {
    if (loft_crt_ncomps >= LOFT_CRT_COMPONENTS) return;
    loft_crt_comps[loft_crt_ncomps].name = loft_crt_copy(name, nl);
    loft_crt_comps[loft_crt_ncomps].path = loft_crt_copy(path, pl);
    loft_crt_comps[loft_crt_ncomps++].why = loft_crt_copy(why, wl);
}
static int loft_crt_component_of(const char *name, int64_t nl) {
    for (int i = 0; i < loft_crt_ncomps; i++)
        if (strlen(loft_crt_comps[i].name) == (size_t) nl && memcmp(loft_crt_comps[i].name, name, (size_t) nl) == 0)
            return i;
    return -1;
}
const char *loft_crt_component_why(const char *name, int64_t nl) {
    int i = loft_crt_component_of(name, nl);
    return i < 0 ? "no package of the program names its component" : loft_crt_comps[i].why;
}
/* The TLS client of the `net` component: its library, and why there is none. */
static char *loft_crt_tls_path = 0, *loft_crt_tls_why = 0;
void loft_crt_tls(const char *path, int64_t pl, const char *why, int64_t wl) {
    free(loft_crt_tls_path);
    free(loft_crt_tls_why);
    loft_crt_tls_path = loft_crt_copy(path, pl);
    loft_crt_tls_why = loft_crt_copy(why, wl);
}
static struct {
    struct loft_tls *(*open)(int, const char *, char *, size_t);
    long (*read)(struct loft_tls *, void *, size_t);
    int (*pending)(struct loft_tls *);
    int (*write_all)(struct loft_tls *, const void *, size_t);
    void (*close)(struct loft_tls *);
} loft_crt_tls_of;
static int loft_crt_tls_once = 0;
#if defined(LOFT_DL)
static void loft_crt_tls_take(const uint8_t *name, size_t len, const void *fn, void *all) {
    (void) all;
#define TAKE(it) if (len == sizeof("loft_tls_" #it) - 1 && memcmp(name, "loft_tls_" #it, len) == 0) memcpy(&loft_crt_tls_of.it, &fn, sizeof fn);
    TAKE(open) TAKE(read) TAKE(pending) TAKE(write_all) TAKE(close)
#undef TAKE
}
#endif
static void loft_crt_tls_load(void) {
#if defined(LOFT_DL)
    if (!loft_crt_tls_path || !loft_crt_tls_path[0]) return;
    /* Pages are read by several threads at once, each with a context of its own. */
    loft_cx *cx = (loft_cx *) malloc(sizeof *cx);
    if (!cx) return;
    loft_cx_fresh(cx);
    const char *said = "it is older than this loft";
    void *h = loft_dl_open(cx, loft_crt_tls_path, LOFT_DL_LOCAL);
    if (h) {
        void (*reg)(void (*)(const uint8_t *, size_t, const void *, void *), void *);
        void *r = loft_dl_sym(cx, h, "loft_register_tls_v1");
        if (r) {
            memcpy(&reg, &r, sizeof reg);
            reg(loft_crt_tls_take, 0);
        }
    } else said = loft_dl_error(cx);
    if (!loft_crt_tls_of.open) {
        size_t n = strlen(loft_crt_tls_path) + strlen(said) + 3;
        char *why = (char *) malloc(n);
        if (why) {
            snprintf(why, n, "%s: %s", loft_crt_tls_path, said);
            free(loft_crt_tls_why);
            loft_crt_tls_why = why;
        }
    }
    free(cx);
#endif
}
struct loft_tls *loft_crt_tls_open(int fd, const char *host, char *err, size_t cap) {
    if (loft_once_begin(&loft_crt_tls_once)) {
        loft_crt_tls_load();
        loft_once_end(&loft_crt_tls_once);
    }
    if (loft_crt_tls_of.open) return loft_crt_tls_of.open(fd, host, err, cap);
    snprintf(err, cap, "this loft has no TLS transport (%s)", loft_crt_tls_why ? loft_crt_tls_why : "no component was named");
    return 0;
}
long loft_crt_tls_read(struct loft_tls *t, void *buf, size_t n) { return loft_crt_tls_of.read(t, buf, n); }
int loft_crt_tls_pending(struct loft_tls *t) { return loft_crt_tls_of.pending(t); }
int loft_crt_tls_write_all(struct loft_tls *t, const void *buf, size_t n) { return loft_crt_tls_of.write_all(t, buf, n); }
void loft_crt_tls_close(struct loft_tls *t) { loft_crt_tls_of.close(t); }
typedef void (*loft_crt_bridge)(void *, loft_ffi_store, const loft_ffi_value *, size_t, loft_ffi_value *);
/* Null with the reason in the component's `why`. */
static void *loft_crt_bridge_of(loft_cx *cx, int comp, const char *sym) {
    const void *found = 0;
#if defined(LOFT_DL)
    if (!loft_crt_comps[comp].path[0]) return 0;
    const char *said = "the component does not export it";
    void *h = loft_dl_open(cx, loft_crt_comps[comp].path, LOFT_DL_LOCAL);
    if (h) {
        void (*reg)(void (*)(const uint8_t *, size_t, const void *, void *), void *);
        void *r = loft_dl_sym(cx, h, "loft_register_bridges_cx_v1");
        if (r) {
            loft_ffi_reg_q q = { sym, strlen(sym), 0 };
            memcpy(&reg, &r, sizeof reg);
            reg(loft_ffi_reg_find, &q);
            found = q.found;
        }
    } else said = loft_dl_error(cx);
    if (!found) {
        free(loft_crt_comps[comp].why);
        loft_crt_comps[comp].why = loft_crt_copy(said, (int64_t) strlen(said));
    }
#else
    (void) cx; (void) comp; (void) sym;
#endif
    void *out;
    memcpy(&out, &found, sizeof out);
    return out;
}
/* The argument letters and slots are `loft_crt_c_call`'s; `answer` is the letter of the loft answer, a
 * text (`t`) written to the text whose reference lies at `top`.  Every vector argument is read in the one
 * store the bridge is handed: the first's, a mapped file's elements copied into it for the call
 * (`Stores::bridge_args`).  No component takes two vectors, or answers one. */
int64_t loft_crt_component_call(int64_t stk, int64_t top, const char *sym, int64_t symlen, const char *name, int64_t nl,
                                const char *args, int64_t nargs, const char *answer, int64_t idx, int64_t *ok,
                                int64_t okn) {
    loft_cx *cx = &loft_main_cx;
    if (okn < 1) return 0;
    ok[0] = -1;
    int comp = loft_crt_component_of(name, nl);
    if (comp < 0 || nargs < 0 || nargs > 32 || idx < 0 || idx >= LOFT_CRT_CCALLS || symlen <= 0) return 0;
    if (!loft_crt_cfn[idx]) loft_crt_cfn[idx] = loft_crt_bridge_of(cx, comp, sym);
    if (!loft_crt_cfn[idx]) return 0;
    loft_crt_bridge f;
    memcpy(&f, &loft_crt_cfn[idx], sizeof f);
    loft_ffi_value a[32];
    loft_ffi_store st;
    memset(&st, 0, sizeof st);
    loft_ref mapped = { 0, 0, 0, 0 };
    uint32_t pin = 0, copied = 0;
    int64_t bytes = 0;
    for (int64_t k = 0; k < nargs; k++) bytes += args[k] == 't' || args[k] == 'v' ? 16 : 8;
    int64_t at = top - bytes;
    for (int64_t k = 0; k < nargs; k++) {
        const uint8_t *q = loft_crt_slot_at(cx, stk, at);
        at += args[k] == 't' || args[k] == 'v' ? 16 : 8;
        switch (args[k]) {
        case 't': {
            loft_str v;
            memcpy(&v, q, sizeof v);
            loft_ffi_str t = { (const uint8_t *) v.p, loft_str_is_null(cx, v) ? 0 : v.len };
            a[k] = loft_ffi_value_text(t);
            break;
        }
        case 'v': {
            loft_ref v;
            memcpy(&v, q, sizeof v);
            loft_ffi_ref r = { v.store_nr, 0, 0 };
            if (loft_ffi_is_foreign(cx, v)) {
                mapped = v;
                pin = loft_store_new(cx);
                copied = loft_ffi_copy_in(cx, pin, v);
                r.store_nr = (uint16_t) pin;
                r.rec = copied;
            } else if (v.rec) r.rec = loft_collection_rec(cx, loft_store_of(cx, v), v.rec, v.pos);
            a[k] = loft_ffi_value_ref(r);
            if (r.store_nr < cx->nstores) st = loft_ffi_store_of(cx, r.store_nr);
            break;
        }
        case 'b': a[k] = loft_ffi_value_bool(*q == 1); break;
        case 'c': { uint32_t v; memcpy(&v, q, 4); a[k] = loft_ffi_value_i64((int64_t) v); break; }
        case 'g': { float v; memcpy(&v, q, 4); a[k] = loft_ffi_value_f64((double) v); break; }
        case 'f': { double v; memcpy(&v, q, 8); a[k] = loft_ffi_value_f64(v); break; }
        default: { int64_t v; memcpy(&v, q, 8); a[k] = loft_ffi_value_i64(v); }
        }
    }
    loft_ffi_value got = loft_ffi_value_i64(0);
    got.tag = LOFT_FFI_TAG_VOID;
    f(loft_component_cx(cx, loft_crt_comps[comp].path, loft_crt_base_name(loft_crt_comps[comp].path)), st, a,
      (size_t) nargs, &got);
    ok[0] = 0;
    if (copied) {
        int changed = loft_ffi_copy_changed(cx, mapped, pin, copied);
        loft_free_ref(cx, (loft_ref) { (uint16_t) pin, 1, 0, 0 });
        if (changed) loft_locked_write();
    }
    int64_t r = 0;
    switch (answer[0]) {
    case 't': {
        loft_ref to;
        memcpy(&to, loft_crt_slot_at(cx, stk, top), sizeof to);
        loft_text *t = (loft_text *) loft_place(cx, to, 0);
        if (t) {
            loft_text_free(cx, t);
            *t = loft_text_own(cx, loft_lit(cx, got.payload.text.ptr ? (const char *) got.payload.text.ptr : "",
                                            got.payload.text.ptr ? got.payload.text.len : 0));
        }
        return 0;
    }
    case 'v': return 0;
    case 'b': return got.payload.b ? 1 : 0;
    case 'f': memcpy(&r, &got.payload.f, 8); return r;
    case 'g': { float v = (float) got.payload.f; uint32_t bits; memcpy(&bits, &v, 4); return (int64_t) bits; }
    default: return got.payload.i;
    }
}
/* Another program in this process: none of the last one's libraries or symbols are its. */
void loft_crt_libraries_clear(void) {
    for (int i = 0; i < loft_main_cx.ncomps; i++)
        if (loft_main_cx.comps[i].end) loft_main_cx.comps[i].end(loft_main_cx.comps[i].cx);
    loft_main_cx.ncomps = 0;
    for (int i = 0; i < loft_crt_ncomps; i++) {
        free(loft_crt_comps[i].name);
        free(loft_crt_comps[i].path);
        free(loft_crt_comps[i].why);
    }
    loft_crt_ncomps = 0;
    memset(loft_crt_cfn, 0, sizeof loft_crt_cfn);
    loft_ncl = 0;
    loft_ncol = 0;
#if defined(LOFT_DL)
    loft_ncbl_handles = 0;
    memset(loft_fs_loft_c_optlib_open_handles, 0, sizeof loft_fs_loft_c_optlib_open_handles);
    memset(loft_fs_loft_c_optlib_open_tried, 0, sizeof loft_fs_loft_c_optlib_open_tried);
#endif
}
/* A `#c` symbol: what the program's own libraries export, then what the process has, then an optional
 * library whose package names it, opened now (`loft_c_lazy_sym`).  Its own come first, for the process is
 * the interpreter's: a program that carries a copy of this runtime means the copy. */
static void *loft_crt_c_sym(loft_cx *cx, const char *sym) {
    void *p = 0;
#if defined(LOFT_DL)
    for (uint32_t i = 0; !p && i < loft_ncbl_handles; i++) p = loft_dl_sym(cx, loft_cbl_handles[i], sym);
#endif
    if (!p) p = loft_c_bound_sym(cx, sym);
    for (uint32_t i = 0; !p && i < loft_ncol; i++) {
        for (const char *const *s = loft_col[i].syms; !p && *s; s++) {
            if (strcmp(*s, sym) == 0) p = loft_c_lazy_sym(cx, sym, loft_col[i].pkg);
        }
    }
    return p;
}
/* A program that ends by a signal says where it was (`loft_crt_crash_arm`), on the error stream and in a file
 * of its own.  What the handler itself may do is little, so out of a function of a C library it goes back to
 * the call that entered it: that one tells the rest in loft and ends the program (`loft_crt_crash_end`).
 * Windows has no such signals and gets no report. */
#if defined(LOFT_POSIX) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
#include <pthread.h>
#include <setjmp.h>
#define LOFT_CRT_CRASHES 1
static sigjmp_buf loft_crt_crash_back;
static volatile sig_atomic_t loft_crt_crash_in, loft_crt_crash_sig;
static pthread_t loft_crt_crash_thread;
static char loft_crt_crash_file[4096];
static int loft_crt_crash_fd = -1, loft_crt_crash_armed;

static void loft_crt_crash_say(const char *t, size_t n) {
    ssize_t told = write(2, t, n);
    if (loft_crt_crash_fd >= 0) told = write(loft_crt_crash_fd, t, n);
    (void) told;
}
static void loft_crt_crash_die(int sig) {
    static const char end[] = "===\n", at[] = "  report also written to: ";
    sigset_t one;
    (void) sig;
    loft_crt_crash_say(end, sizeof end - 1);
    if (loft_crt_crash_fd >= 0) {
        close(loft_crt_crash_fd);
        loft_crt_crash_fd = -1;
        loft_crt_crash_say(at, sizeof at - 1);
        loft_crt_crash_say(loft_crt_crash_file, strlen(loft_crt_crash_file));
        loft_crt_crash_say("\n", 1);
    }
    signal(loft_crt_crash_sig, SIG_DFL);
    sigemptyset(&one);
    sigaddset(&one, loft_crt_crash_sig);
    pthread_sigmask(SIG_UNBLOCK, &one, 0);
    raise(loft_crt_crash_sig);
    _exit(128 + loft_crt_crash_sig);
}
static void loft_crt_crash_told(int sig) {
    static const char head[] = "\n=== loft crash (loft) ", caught[] = " caught ===\n";
    static const char bus[] = "  A program ends this way when it reads a part of a file mapped with `file_map` that the file no "
                              "longer holds: the file was shortened while the vector lived.\n";
    static const char own[] = "  at:       in loft itself, not in a function of a C library\n";
    const char *name = sig == SIGSEGV ? "SIGSEGV" : sig == SIGBUS ? "SIGBUS" : "SIGABRT";
    loft_crt_crash_sig = sig;
    if (loft_crt_crash_file[0]) {
        loft_crt_crash_fd = open(loft_crt_crash_file, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    }
    loft_crt_crash_say(head, sizeof head - 1);
    loft_crt_crash_say(name, strlen(name));
    loft_crt_crash_say(caught, sizeof caught - 1);
    if (sig == SIGBUS) loft_crt_crash_say(bus, sizeof bus - 1);
    if (loft_crt_crash_in && pthread_equal(pthread_self(), loft_crt_crash_thread)) {
        loft_crt_crash_in = 0;
        /* (The heap may be what broke: what cannot be told in five seconds is not.) */
        signal(SIGALRM, loft_crt_crash_die);
        alarm(5);
        siglongjmp(loft_crt_crash_back, 1);
    }
    loft_crt_crash_say(own, sizeof own - 1);
    loft_crt_crash_die(sig);
}
#endif

/* Report the signal that ends this program, in the file `path` too unless that is empty. */
void loft_crt_crash_arm(const char *path, int64_t len) {
#if defined(LOFT_CRT_CRASHES)
    static const int sigs[3] = { SIGSEGV, SIGABRT, SIGBUS };
    static char other_stack[65536];
    size_t at = 0;
    if (loft_crt_crash_armed) return;
    loft_crt_crash_armed = 1;
    loft_crt_crash_thread = pthread_self();
    /* (Whole: the program runs in the directory of its source.) */
    if (len > 0 && path[0] != '/' && getcwd(loft_crt_crash_file, sizeof loft_crt_crash_file - 1)) {
        at = strlen(loft_crt_crash_file);
        loft_crt_crash_file[at++] = '/';
    }
    if (len > 0 && at + (size_t) len < sizeof loft_crt_crash_file) {
        memcpy(loft_crt_crash_file + at, path, (size_t) len);
        at += (size_t) len;
    } else {
        at = 0;
    }
    loft_crt_crash_file[at] = 0;
    stack_t st;
    memset(&st, 0, sizeof st);
    st.ss_sp = other_stack;
    st.ss_size = sizeof other_stack;
    sigaltstack(&st, 0);
    for (int i = 0; i < 3; i++) {
        struct sigaction act;
        memset(&act, 0, sizeof act);
        act.sa_handler = loft_crt_crash_told;
        act.sa_flags = (int) SA_RESETHAND | SA_ONSTACK;
        sigemptyset(&act.sa_mask);
        sigaction(sigs[i], &act, 0);
    }
#else
    (void) path;
    (void) len;
#endif
}

/* The rest of the report: `t`, and the end of the program by the signal it got. */
void loft_crt_crash_end(const char *t, int64_t len) {
#if defined(LOFT_CRT_CRASHES)
    if (!loft_crt_crash_sig) return;
    loft_crt_crash_say(t, (size_t) len);
    loft_crt_crash_die(loft_crt_crash_sig);
#else
    (void) t;
    (void) len;
#endif
}

int64_t loft_crt_c_call(int64_t stk, int64_t top, const char *sym, int64_t symlen, const char *args,
                        int64_t nargs, int64_t ret_bits, int64_t ret_signed, int64_t idx, int64_t *ok,
                        int64_t okn) {
    loft_cx *cx = &loft_main_cx;
    if (okn < 1) return 0;
    ok[0] = -1;
    if (nargs < 0 || nargs > 32 || idx < 0 || idx >= LOFT_CRT_CCALLS || symlen <= 0) return 0;
    void *f = loft_crt_cfn[idx];
    if (!f) {
        f = loft_crt_c_sym(cx, sym);
        if (!f) return 0;
        loft_crt_cfn[idx] = f;
    }
    int64_t a[32] = { 0 };
    /* A text argument (`t`) is its 16-byte view; C reads to the first NUL, so it gets a
     * NUL-terminated copy that outlives the call (`c_call::dispatch`'s `CArg::TextPointer`).
     * A vector argument (`v`, or `V` with its element count) is its 16-byte `loft_ref`. */
    char *owned[32] = { 0 };
    int64_t owned_n = 0;
    int64_t bytes = 0;
    int64_t c_nargs = 0;
    for (int64_t k = 0; k < nargs; k++) {
        char ak = args[k];
        bytes += (ak == 't' || ak == 'v' || ak == 'V') ? 16 : 8;
        c_nargs += (ak == 'V') ? 2 : 1;
    }
    if (c_nargs > 32) return 0;
    int64_t at = top - bytes;
    int64_t ci = 0;
    for (int64_t k = 0; k < nargs; k++) {
        const uint8_t *q = loft_crt_slot_at(cx, stk, at);
        if (args[k] == 't') {
            loft_str v;
            memcpy(&v, q, sizeof v);
            size_t len = loft_str_is_null(cx, v) ? 0 : v.len;
            char *buf = (char *) malloc(len + 1);
            if (!buf) {
                for (int64_t j = 0; j < owned_n; j++) free(owned[j]);
                return 0;
            }
            owned[owned_n++] = buf;
            if (len) memcpy(buf, v.p, len);
            buf[len] = 0;
            a[ci++] = (int64_t) (intptr_t) buf;
            at += 16;
            continue;
        }
        if (args[k] == 'v' || args[k] == 'V') {
            loft_ref vr;
            memcpy(&vr, q, sizeof vr);
            a[ci++] = (int64_t) (intptr_t) loft_cvec_ptr(cx, vr);
            if (args[k] == 'V') a[ci++] = (int64_t) loft_vec_len(cx, vr);
            at += 16;
            continue;
        }
        if (args[k] == 'b') { uint8_t v; memcpy(&v, q, 1); a[ci++] = v; }
        else if (args[k] == 'c') { uint32_t v; memcpy(&v, q, 4); a[ci++] = v; }
        else { memcpy(&a[ci++], q, 8); }
        at += 8;
    }
    int64_t r = 0;
#if defined(LOFT_CRT_CRASHES)
    if (loft_crt_crash_armed) {
        if (sigsetjmp(loft_crt_crash_back, 0)) {
            ok[0] = -2;
            return 0;
        }
        loft_crt_crash_in = 1;
    }
#endif
    if (ret_bits == 65) {
        double dr = LOFT_CRT_CALL(double, f, c_nargs);
        memcpy(&r, &dr, 8);
    } else if (ret_bits == 33) {
        float fr = LOFT_CRT_CALL(float, f, c_nargs);
        uint32_t bits;
        memcpy(&bits, &fr, 4);
        r = (int64_t) bits;
    } else {
        r = LOFT_CRT_CALL(int64_t, f, c_nargs);
    }
#if defined(LOFT_CRT_CRASHES)
    loft_crt_crash_in = 0;
#endif
    /* Before the arguments' copies go: the answer may point into one. */
    if (ret_bits == 66) {
        loft_ref to;
        memcpy(&to, loft_crt_slot_at(cx, stk, top), sizeof to);
        loft_text *t = (loft_text *) loft_place(cx, to, 0);
        if (t) {
            loft_text_free(cx, t);
            *t = loft_text_from_cstr(cx, (const char *) (intptr_t) r);
        }
    }
    for (int64_t k = 0; k < owned_n; k++) free(owned[k]);
    ok[0] = 0;
    switch (ret_bits) {
    case 0: return 0;
    case 8: return ret_signed ? (int64_t) (int8_t) r : (int64_t) (uint8_t) r;
    case 16: return ret_signed ? (int64_t) (int16_t) r : (int64_t) (uint16_t) r;
    case 32: return ret_signed ? (int64_t) (int32_t) r : (int64_t) (uint32_t) r;
    default: return r;
    }
}

/* `OpCastFloatFromText` / `OpCastSingleFromText` on the view in its frame slot: the runtime's
 * own parse (`loft_float_of_text`, as the C backend casts), NaN — null — where it is not a
 * number, the null text included. */
double loft_crt_view_float(int64_t stk, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    return loft_float_of_text(cx, *(loft_str *) loft_crt_slot_at(cx, stk, at));
}
double loft_crt_view_single(int64_t stk, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    return (double) loft_single_of_text(cx, *(loft_str *) loft_crt_slot_at(cx, stk, at));
}

/* `self.replace(value, with)` over the three views in their frame slots, the answer appended
 * to the text `(s, r, p)` names — the runtime's own `loft_replace`, no text copied out first.  A
 * null view reads as the empty text, as the native's `?? ""` does. */
static loft_str loft_crt_view_or_empty(loft_cx *cx, int64_t stk, int64_t at) {
    loft_str v = *(loft_str *) loft_crt_slot_at(cx, stk, at);
    return loft_str_is_null(cx, v) ? loft_lit(cx, "", 0) : v;
}
void loft_crt_ref_text_replace_view(int64_t s, int64_t r, int64_t p, int64_t stk, int64_t self_at,
                                    int64_t val_at, int64_t with_at) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    loft_text out = loft_replace(cx, loft_crt_view_or_empty(cx, stk, self_at),
                                 loft_crt_view_or_empty(cx, stk, val_at),
                                 loft_crt_view_or_empty(cx, stk, with_at));
    if (t) LOFT_CRT_TT_MUT(s, r == LOFT_ST_PRIMARY ? p - 8 : -1, t, loft_text_concat(cx, t, loft_view(cx, &out)));
    loft_text_free(cx, &out);
}

/* `text.trim()` / `trim_start()` / `trim_end()` (`which` 0, 1, 2) on the view at `at`: the
 * view narrowed in place, as Rust's `str::trim*` answers a sub-slice of the same text. */
void loft_crt_stack_text_trim(int64_t store, int64_t at, int64_t which) {
    loft_cx *cx = &loft_main_cx;
    loft_str *v = (loft_str *) loft_crt_slot_at(cx, store, at);
    if (loft_str_is_null(cx, *v)) return;
    if (which != 2) *v = loft_trim_start_view(cx, *v);
    if (which != 1) *v = loft_trim_end_view(cx, *v);
}

/* The run image's runner (step 3): a generator frame's pieces (`State::coroutine_*`). */

/* `n` stack bytes at `at` copied into `out` (a byte vector's buffer). */
void loft_crt_stack_read_bytes(char *out, int64_t store, int64_t at, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    memcpy(out, loft_crt_slot_at(cx, store, at), (size_t) n);
}

/* `n` stack bytes at `at` zeroed: a generator's locals region at its first resume. */
void loft_crt_stack_zero(int64_t store, int64_t at, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    memset(loft_crt_slot_at(cx, store, at), 0, (size_t) n);
}

/* A created generator's text argument: the view at `at` repointed at a copy the frame owns (the
 * caller's text may be gone before the generator runs, `serialise_text_args`).  Answers the copy
 * to release with the frame, 0 for the null or the empty text, which keep their view. */
int64_t loft_crt_stack_str_own(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_str *v = (loft_str *) loft_crt_slot_at(cx, store, at);
    if (v->len == 0 || loft_str_is_null(cx, *v)) return 0;
    char *copy = (char *) malloc(v->len + 1);
    if (!copy) return 0;
    memcpy(copy, v->p, v->len);
    copy[v->len] = 0;
    if (loft_crt_subject_on || (store >= 0 && (uint32_t) store < loft_crt_subject_cap && loft_crt_subject_store[store]))
        loft_crt_own_str_add(copy, v->len, store, -1, 0);
    v->p = copy;
    return (int64_t) (intptr_t) copy;
}

/* The copy `loft_crt_stack_str_own` made, released when its frame ends. */
void loft_crt_owned_free(int64_t copy) {
    loft_cx *cx = &loft_main_cx;
    (void) cx;
    loft_crt_own_str_remove((const char *) (intptr_t) copy);
    free((void *) (intptr_t) copy);
}

/* `Stores::hold_for_frame` / `release_frame_hold` (`@FR-G-Arg-Rebind`). */
int64_t loft_crt_hold_for_frame(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    return loft_hold_for_frame(cx, loft_crt_ref(cx, s, r, p)) ? 1 : 0;
}

void loft_crt_release_frame_hold(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_release_frame_hold(cx, loft_crt_ref(cx, s, r, p));
}

/* The allocation count as it stands (`Stores::stores_allocated`), and store `nr`'s stamp
 * (`Store::alloc_serial`), 0 for none: a `par` job tells a store its workers made from one
 * already there by them (`ParJob.since`, RUNTIME_LIFETIME.md M16), and the test runner releases
 * what a test left. */
int64_t loft_crt_serial_now(void) {
    loft_cx *cx = &loft_main_cx;
    return (int64_t) cx->stores_allocated;
}

int64_t loft_crt_store_serial(int64_t nr) {
    loft_cx *cx = &loft_main_cx;
    return nr >= 0 && nr < cx->nstores ? (int64_t) cx->stores[nr].serial : 0;
}

/* A text the runner keeps for the whole run (an enum variant's name, which Rust views in its type
 * table): copied once into memory of its own; the handle is that copy. */
int64_t loft_crt_intern_text(const char *val, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    char *copy = (char *) malloc(bytes > 0 ? (size_t) bytes : 1);
    if (!copy) return 0;
    if (bytes > 0) memcpy(copy, val, (size_t) bytes);
    return (int64_t) (intptr_t) copy;
}

/* A view of `len` bytes of an interned text pushed at `at`. */
void loft_crt_stack_str_interned(int64_t store, int64_t at, int64_t handle, int64_t len) {
    loft_cx *cx = &loft_main_cx;
    *(loft_str *) loft_crt_slot_at(cx, store, at) = loft_lit(cx, (const char *) (intptr_t) handle, (size_t) len);
}

/* A `par` row passed by value (`parallel::read_primitive_at` + `put_stack`): `esize` bytes of the
 * row at `(store, rec, pos)` — 1, 4, else 8 — read unsigned and written as `isize` bytes — 1, 4,
 * else 8 — at stack byte `at`, the rest of its 8-byte slot zero. */
void loft_crt_par_row(int64_t store, int64_t rec, int64_t pos, int64_t esize, int64_t stk, int64_t at,
                      int64_t isize) {
    loft_cx *cx = &loft_main_cx;
    const uint8_t *p = (const uint8_t *) loft_place(cx, loft_crt_ref(cx, store, rec, pos), 0);
    uint64_t v = 0;
    if (p) {
        if (esize == 1) v = p[0];
        else if (esize == 4) { uint32_t w; memcpy(&w, p, 4); v = w; }
        else memcpy(&v, p, 8);
    }
    uint8_t *d = loft_crt_slot_at(cx, stk, at);
    memset(d, 0, 8);
    memcpy(d, &v, isize == 1 ? 1 : isize == 4 ? 4 : 8);
}

/* A `par` row passed wide (`read_primitive_at_wide`): `n` bytes of the row copied to stack byte
 * `at`, the slot's stepped rest zero. */
void loft_crt_par_row_wide(int64_t store, int64_t rec, int64_t pos, int64_t stk, int64_t at, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    const uint8_t *p = (const uint8_t *) loft_place(cx, loft_crt_ref(cx, store, rec, pos), 0);
    uint8_t *d = loft_crt_slot_at(cx, stk, at);
    memset(d, 0, (size_t) ((n + 7) / 8 * 8));
    if (p) memcpy(d, p, (size_t) n);
}

/* A tuple row for a worker taking the tuple (`read_tuple_at_wide`): each element moved by the
 * image's plan (`parallel::tuple_row_plan`), four numbers per element — its offset in the row,
 * its stored width, its argument width and its kind: 0 copied, 1 a text record as a `Str`, 2 a
 * function number as a fn-ref whose closure is the null sentinel. */
void loft_crt_par_row_tuple(int64_t store, int64_t rec, int64_t pos, int64_t stk, int64_t at, const int64_t *plan,
                            int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_ref row = loft_crt_ref(cx, store, rec, pos);
    const uint8_t *p = (const uint8_t *) loft_place(cx, row, 0);
    int64_t width = 0;
    for (int64_t k = 0; k + 3 < n; k += 4) width += plan[k + 2];
    uint8_t *d = loft_crt_slot_at(cx, stk, at);
    memset(d, 0, (size_t) ((width + 7) / 8 * 8));
    if (!p) return;
    int64_t off = 0;
    for (int64_t k = 0; k + 3 < n; k += 4) {
        int64_t in = plan[k], stored = plan[k + 1], arg = plan[k + 2], kind = plan[k + 3];
        if (kind == 1) {
            *(loft_str *) (d + off) = loft_get_text(cx, row, (uint32_t) in);
        } else if (kind == 2) {
            uint32_t fn;
            memcpy(&fn, p + in, 4);
            int64_t f64 = fn;
            memcpy(d + off, &f64, 8);
            loft_ref none = loft_ref_null(cx);
            memcpy(d + off + 8, &none, 12);
        } else {
            memcpy(d + off, p + in, (size_t) (stored < arg ? stored : arg));
        }
        off += arg;
    }
}

/* `log_info` … `log_fatal` (`sev` 0 … 3): the C runtime's logger, configured as a compiled
 * program's is (`log.conf`). */
void loft_crt_log(int64_t sev, const char *m, int64_t mlen, const char *f, int64_t flen, int64_t line) {
    loft_cx *cx = &loft_main_cx;
    loft_str ms = loft_crt_str(cx, m, mlen), fs = loft_crt_str(cx, f, flen);
    if (sev == 0) loft_log_info(cx, ms, fs, line);
    else if (sev == 1) loft_log_warn(cx, ms, fs, line);
    else if (sev == 2) loft_log_error(cx, ms, fs, line);
    else loft_log_fatal(cx, ms, fs, line);
}

/* The most a download may hold (`LOFT_MAX_DOWNLOAD`), 0 for no limit. */
int64_t loft_crt_max_download(void) {
    uint64_t n = loft_max_body(&loft_main_cx);
    return n > (uint64_t) INT64_MAX ? 0 : (int64_t) n;
}

/* Nothing for `ms` milliseconds. */
void loft_crt_nap(int64_t ms) { loft_sock_nap(&loft_main_cx, ms); }

/* Is a program run, rather than a test?  Its production log then takes the faults it goes on past. */
void loft_crt_program_run(int64_t on) {
    loft_crt_program = on != 0;
    loft_fault_logger = on ? loft_log_production_fault : 0;
    loft_locked_logger = on ? loft_log_locked_write : 0;
    LOFT_PUB_SET(loft_had_fatal, 0);
}

/* Did a production run log a fault it went on past?  It then ends with 1, as a compiled one does. */
int64_t loft_crt_had_fatal(void) {
    int v;
    LOFT_PUB_GET(loft_had_fatal, v);
    return v != 0;
}

/* The interpreter's own fault, one call too many: its record in a production run's log. */
void loft_crt_log_overflow(const char *m, int64_t mlen, const char *f, int64_t flen, int64_t line) {
    loft_cx *cx = &loft_main_cx;
    if (loft_crt_program)
        loft_log_production_fault(cx, LOFT_SEV_FATAL, "stack_overflow", "", loft_crt_str(cx, m, mlen), loft_crt_str(cx, f, flen), line);
}

/* `__log_on(severity, file)` (`@FR-R-QuietLog`): would `loft_crt_log` write such a record now? */
int64_t loft_crt_log_on(int64_t sev, const char *f, int64_t flen) {
    loft_cx *cx = &loft_main_cx;
    return loft_log_on(cx, sev, loft_crt_str(cx, f, flen));
}

void loft_crt_log_reset(void) { loft_log_forget(&loft_main_cx); }

/* ── The `#c_twin` routines of crt.loft's typed byte reads and writes: each loads or stores
 * its width at `at` in the `n` bytes of `b`, little-endian as the host is; outside the bytes a
 * read answers 0 and a write does nothing, as each loft body says.  A fixed-size `memcpy` is a
 * single load or store with no alignment or aliasing assumption (an operand of the code sits at
 * any byte). */
#define LOFT_TWIN_IN(n, at, w) ((at) >= 0 && (at) <= (n) - (w))
int64_t loft_twin_get_u8(const uint8_t *b, int64_t n, int64_t at) {
    uint8_t v = 0;
    if (LOFT_TWIN_IN(n, at, 1)) memcpy(&v, b + at, 1);
    return (int64_t) v;
}
void loft_twin_put_u8(uint8_t *b, int64_t n, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    uint8_t w = (uint8_t) v;
    if (LOFT_TWIN_IN(n, at, 1)) memcpy(b + at, &w, 1);
}
int64_t loft_twin_get_i8(const uint8_t *b, int64_t n, int64_t at) {
    int8_t v = 0;
    if (LOFT_TWIN_IN(n, at, 1)) memcpy(&v, b + at, 1);
    return (int64_t) v;
}
void loft_twin_put_i8(uint8_t *b, int64_t n, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    int8_t w = (int8_t) v;
    if (LOFT_TWIN_IN(n, at, 1)) memcpy(b + at, &w, 1);
}
int64_t loft_twin_get_u16(const uint8_t *b, int64_t n, int64_t at) {
    uint16_t v = 0;
    if (LOFT_TWIN_IN(n, at, 2)) memcpy(&v, b + at, 2);
    return (int64_t) v;
}
void loft_twin_put_u16(uint8_t *b, int64_t n, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    uint16_t w = (uint16_t) v;
    if (LOFT_TWIN_IN(n, at, 2)) memcpy(b + at, &w, 2);
}
int64_t loft_twin_get_i16(const uint8_t *b, int64_t n, int64_t at) {
    int16_t v = 0;
    if (LOFT_TWIN_IN(n, at, 2)) memcpy(&v, b + at, 2);
    return (int64_t) v;
}
void loft_twin_put_i16(uint8_t *b, int64_t n, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    int16_t w = (int16_t) v;
    if (LOFT_TWIN_IN(n, at, 2)) memcpy(b + at, &w, 2);
}
int64_t loft_twin_get_u32(const uint8_t *b, int64_t n, int64_t at) {
    uint32_t v = 0;
    if (LOFT_TWIN_IN(n, at, 4)) memcpy(&v, b + at, 4);
    return (int64_t) v;
}
void loft_twin_put_u32(uint8_t *b, int64_t n, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    uint32_t w = (uint32_t) v;
    if (LOFT_TWIN_IN(n, at, 4)) memcpy(b + at, &w, 4);
}
int64_t loft_twin_get_i32(const uint8_t *b, int64_t n, int64_t at) {
    int32_t v = 0;
    if (LOFT_TWIN_IN(n, at, 4)) memcpy(&v, b + at, 4);
    return (int64_t) v;
}
void loft_twin_put_i32(uint8_t *b, int64_t n, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    int32_t w = (int32_t) v;
    if (LOFT_TWIN_IN(n, at, 4)) memcpy(b + at, &w, 4);
}
int64_t loft_twin_get_i64(const uint8_t *b, int64_t n, int64_t at) {
    int64_t v = 0;
    if (LOFT_TWIN_IN(n, at, 8)) memcpy(&v, b + at, 8);
    return (int64_t) v;
}
void loft_twin_put_i64(uint8_t *b, int64_t n, int64_t at, int64_t v) {
    loft_cx *cx = &loft_main_cx;
    int64_t w = (int64_t) v;
    if (LOFT_TWIN_IN(n, at, 8)) memcpy(b + at, &w, 8);
}
void loft_twin_copy_within(uint8_t *b, int64_t n, int64_t from, int64_t to, int64_t len) {
    loft_cx *cx = &loft_main_cx;
    if (len <= 0 || from < 0 || to < 0 || from > n - len || to > n - len) return;
    memmove(b + to, b + from, (size_t) len);
}
float loft_twin_get_f32(const uint8_t *b, int64_t n, int64_t at) {
    float v = 0.0f;
    if (LOFT_TWIN_IN(n, at, 4)) memcpy(&v, b + at, 4);
    return v;
}
void loft_twin_put_f32(uint8_t *b, int64_t n, int64_t at, float v) {
    loft_cx *cx = &loft_main_cx;
    if (LOFT_TWIN_IN(n, at, 4)) memcpy(b + at, &v, 4);
}
double loft_twin_get_f64(const uint8_t *b, int64_t n, int64_t at) {
    double v = 0.0;
    if (LOFT_TWIN_IN(n, at, 8)) memcpy(&v, b + at, 8);
    return v;
}
void loft_twin_put_f64(uint8_t *b, int64_t n, int64_t at, double v) {
    loft_cx *cx = &loft_main_cx;
    if (LOFT_TWIN_IN(n, at, 8)) memcpy(b + at, &v, 8);
}

/* `expose` / `release` off the browser (`Stores::expose_value`): the value's store locked
 * read-only while the host holds it, and unlocked. */
void loft_crt_store_lock(int64_t s, int64_t r, int64_t p, int64_t lock) {
    loft_cx *cx = &loft_main_cx;
    loft_set_store_lock(cx, loft_crt_ref(cx, s, r, p), (uint8_t) lock);
}

/* `copy_result`: `n` bytes moved within the stack. */
void loft_crt_stack_move(int64_t store, int64_t from, int64_t to, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    LOFT_OP_MOVED_COPY((size_t) n);
    memmove(loft_crt_slot_at(cx, store, to), loft_crt_slot_at(cx, store, from), (size_t) n);
}

/* The text a view at `at` shows, copied into `out` when it fits: its length, -1 for null. */
int64_t loft_crt_stack_str(char *out, int64_t cap, int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_str v = *(loft_str *) loft_crt_slot_at(cx, store, at);
    if (loft_str_is_null(cx, v)) return -1;
    int64_t len = (int64_t) v.len;
    if (len <= cap && len > 0) memcpy(out, v.p, (size_t) len);
    return len;
}

/* A store of the interpreter itself given back: the program's are the ones told of. */
static void loft_crt_free_own(loft_cx *cx, loft_ref r) {
    const int db = loft_told_db, mode = loft_told_mode;
    loft_told_db = loft_told_mode = 0;
    loft_free_ref(cx, r);
    loft_told_db = db;
    loft_told_mode = mode;
}

/* The run's end: the stack store released (a pinned store keeps itself from `loft_free_ref`). */
void loft_crt_stack_free(int64_t store) {
    loft_cx *cx = &loft_main_cx;
    for (size_t i = loft_crt_tt_n; i > 0; i--) {
        if (loft_crt_tt_buf[i - 1].store == store) {
            loft_tp_give(cx, loft_crt_tt_buf[i - 1].p, loft_crt_tt_buf[i - 1].cap);
            if (loft_crt_tt_live_bytes >= loft_crt_tt_buf[i - 1].cap)
                loft_crt_tt_live_bytes -= loft_crt_tt_buf[i - 1].cap;
            else
                loft_crt_tt_live_bytes = 0;
            loft_crt_tt_buf[i - 1] = loft_crt_tt_buf[--loft_crt_tt_n];
        }
    }
    uint64_t lim = loft_heap_limit;
    loft_heap_limit = 0;
    loft_store_t *s = &cx->stores[store];
    s->pinned = 0;
    loft_crt_mark_vm_own((uint32_t) store, 0);
    loft_crt_free_own(cx, loft_crt_ref(cx, store, LOFT_ST_PRIMARY, 8));
    free(s->buf);
    s->buf = NULL;
    s->size = 0;
    int any_vm_stack = 0;
    for (uint32_t i = 0; i < cx->nstores; i++) {
        if (cx->stores[i].live && loft_crt_is_vm_own(i) && (int64_t) i != loft_crt_dummy_const) {
            any_vm_stack = 1;
            break;
        }
    }
    if (!any_vm_stack) {
        if (loft_crt_dummy_const >= 0 && (uint32_t) loft_crt_dummy_const < cx->nstores && cx->stores[loft_crt_dummy_const].live) {
            loft_store_t *cs = &cx->stores[loft_crt_dummy_const];
            cs->pinned = 0;
            loft_crt_mark_vm_own((uint32_t) loft_crt_dummy_const, 0);
            loft_crt_free_own(cx, loft_crt_ref(cx, loft_crt_dummy_const, LOFT_ST_PRIMARY, 8));
            free(cs->buf);
            cs->buf = NULL;
            cs->size = 0;
        }
        loft_crt_dummy_const = -1;
        for (uint32_t i = 0; i < cx->nstores; i++) {
            if (!cx->stores[i].live && !cx->stores[i].mapped && cx->stores[i].buf) {
                free(cx->stores[i].buf);
                cx->stores[i].buf = NULL;
                cx->stores[i].size = 0;
            }
        }
    }
    loft_crt_sync_guest_heap(cx);
    loft_heap_limit = lim;
}

/* A store's length in 8-byte words (`Store::capacity_words`). */
int64_t loft_crt_store_words(int64_t store) {
    loft_cx *cx = &loft_main_cx;
    return store >= 0 && store < cx->nstores ? (int64_t) cx->stores[store].size : 0;
}

/* A store's first `n` words copied into `out` (a byte vector's buffer, `n * 8` bytes): the
 * words `const_code` writes for a constant's store (`loft_cwords<d>`). */
void loft_crt_store_bytes(char *out, int64_t store, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    memcpy(out, cx->stores[store].buf, (size_t) n * 8);
}

/* The store a constant is built in, its root of `bytes` bytes of type `tp` minted: its words are
 * written into the program, so it is a defined store (`@C154`) of the size a new one has, all of
 * it zero, whatever the slot held before. */
int64_t loft_crt_constant_database(int64_t *io, int64_t n, int64_t bytes, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    uint32_t nr = loft_store_new(cx);
    loft_store_t *s = &cx->stores[nr];
    loft_heap_moved(cx, s, s->size, 100);
    free(s->buf);
    s->size = 100;
    s->buf = (uint8_t *) calloc(s->size, 8);
    if (!s->buf) { fputs("loft: out of memory\n", stderr); abort(); }
    s->defined = 1;
    loft_st_init(cx, s);
    loft_ref r = { (uint16_t) nr, LOFT_ST_PRIMARY, 8, 0 };
    loft_database_typed(cx, &r, (uint32_t) bytes, (uint16_t) tp);
    loft_crt_put_ref(cx, io, n, r);
    LOFT_CRT_END(cx);
    return 0;
}

/* A constant's store built (`consts.loft`): pinned and read-only, as `Store::lock_constant` and
 * `loft_const_store` leave it. */
void loft_crt_lock_constant(int64_t store) {
    loft_cx *cx = &loft_main_cx;
    loft_store_t *s = &cx->stores[store];
    s->pinned = 1;
    s->read_only = LOFT_RO_CONST;
}

/* A constant's store released by the run that built it: unpinned and writable first, as the
 * stack store is. */
void loft_crt_free_constant(int64_t store) {
    loft_cx *cx = &loft_main_cx;
    loft_store_t *s = &cx->stores[store];
    s->pinned = 0;
    s->read_only = 0;
    s->defined = 0;
    loft_crt_free_own(cx, loft_crt_ref(cx, store, LOFT_ST_PRIMARY, 8));
}

/* The reference a PLACE holds — a frame slot (`(stack, 1, 8 + at)`), a field, an element —
 * read and written as `OpGetStackRef` / `OpSetStackRef` do: twelve raw bytes at `(rec, pos)`,
 * no record marked and no tombstone read through (`loft_get_dbref` does both, for a reference
 * FIELD read as a value). */
int64_t loft_crt_place_ref(int64_t *out, int64_t n, int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    if (!loft_crt_rec_ok(cx, store, rec, pos, 0, 12)) { loft_crt_put_ref(cx, out, n, loft_ref_null(cx)); LOFT_CRT_END(cx); return 0; }
    loft_store_t *s = loft_store_of(cx, loft_crt_ref(cx, store, rec, pos));
    loft_ref x;
    x.store_nr = (uint16_t) loft_u32(cx, s, (uint32_t) rec, (uint32_t) pos);
    x.rec = loft_u32(cx, s, (uint32_t) rec, (uint32_t) pos + 4);
    x.pos = loft_u32(cx, s, (uint32_t) rec, (uint32_t) pos + 8);
    loft_crt_put_ref(cx, out, n, x);
    LOFT_CRT_END(cx);
    return 0;
}

void loft_crt_set_place_ref(int64_t store, int64_t rec, int64_t pos, int64_t r_store, int64_t r_rec,
                            int64_t r_pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_rec_ok(cx, store, rec, pos, 0, 12)) { LOFT_CRT_END(cx); return; }
    loft_store_t *s = loft_store_of(cx, loft_crt_ref(cx, store, rec, pos));
    loft_set_u32(cx, s, (uint32_t) rec, (uint32_t) pos, (uint32_t) r_store);
    loft_set_u32(cx, s, (uint32_t) rec, (uint32_t) pos + 4, (uint32_t) r_rec);
    loft_set_u32(cx, s, (uint32_t) rec, (uint32_t) pos + 8, (uint32_t) r_pos);
    LOFT_CRT_END(cx);
}

/* OpFreeRef of a variable: its store released, the variable reset to the sentinel. */
void loft_crt_free_var(int64_t *io, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_ref r = loft_crt_get_ref(cx, io, n);
    loft_free_var(cx, &r);
    loft_crt_put_ref(cx, io, n, r);
    LOFT_CRT_END(cx);
}

/* OpFreeRefIfDistinct of a variable: released and reset unless it names the witness's store. */
void loft_crt_free_var_distinct(int64_t *io, int64_t n, int64_t w_store, int64_t w_rec,
                                int64_t w_pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_ref r = loft_crt_get_ref(cx, io, n);
    loft_free_var_distinct(cx, &r, loft_crt_ref(cx, w_store, w_rec, w_pos));
    loft_crt_put_ref(cx, io, n, r);
    LOFT_CRT_END(cx);
}

void loft_crt_free_ref(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_free_ref(cx, loft_crt_ref(cx, store, rec, pos));
    LOFT_CRT_END(cx);
}

/* OpFreeRefIfDistinct of two values (`Stores::free_displaced`): the displaced store released
 * unless it is the witness's or absent. */
void loft_crt_free_displaced(int64_t d_store, int64_t d_rec, int64_t d_pos, int64_t w_store,
                             int64_t w_rec, int64_t w_pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_free_displaced(cx, loft_crt_ref(cx, d_store, d_rec, d_pos), loft_crt_ref(cx, w_store, w_rec, w_pos));
    LOFT_CRT_END(cx);
}

int64_t loft_crt_get_int(int64_t store, int64_t rec, int64_t pos, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, LOFT_NULL);
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, 8)) { LOFT_CRT_END(cx); return LOFT_NULL; }
    int64_t v = loft_get_int(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld);
    LOFT_CRT_END(cx);
    return v;
}

void loft_crt_set_int(int64_t store, int64_t rec, int64_t pos, int64_t fld, int64_t v,
                      int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, 8)) { LOFT_CRT_END(cx); return; }
    loft_set_int(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld, is_null ? LOFT_NULL : v);
    LOFT_CRT_END(cx);
}

/* OpGetText: the text copied into the caller's buffer; answers its length in bytes, -1 for
 * null, and writes nothing when the length exceeds `cap`. */
int64_t loft_crt_get_text(char *out, int64_t cap, int64_t store, int64_t rec, int64_t pos,
                          int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, -1);
    if (!loft_crt_text_field_ok(cx, store, rec, pos, (uint32_t) fld)) { LOFT_CRT_END(cx); return -1; }
    loft_str v = loft_get_text(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld);
    if (loft_str_is_null(cx, v)) { LOFT_CRT_END(cx); return -1; }
    int64_t len = (int64_t) v.len;
    if (len <= cap && len > 0) memcpy(out, v.p, (size_t) len);
    LOFT_CRT_END(cx);
    return len;
}

void loft_crt_set_text(int64_t store, int64_t rec, int64_t pos, int64_t fld, const char *val,
                       int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, 4)) { LOFT_CRT_END(cx); return; }
    loft_str v = loft_crt_str(cx, val, bytes);
    loft_set_text(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld, v);
    LOFT_CRT_END(cx);
}

/* OpSetTextReplace: the text field refilled in place where its claim has room. */
void loft_crt_refill_text(int64_t store, int64_t rec, int64_t pos, int64_t fld, const char *val,
                          int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_text_field_ok(cx, store, rec, pos, (uint32_t) fld)) { LOFT_CRT_END(cx); return; }
    loft_str v = loft_crt_str(cx, val, bytes);
    loft_refill_text(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld, v);
    LOFT_CRT_END(cx);
}

/* OpSetTextAppend: `val` written behind the text the field holds. */
void loft_crt_append_field_text(int64_t store, int64_t rec, int64_t pos, int64_t fld, const char *val,
                                int64_t bytes, int64_t release) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_text_field_ok(cx, store, rec, pos, (uint32_t) fld)) { LOFT_CRT_END(cx); return; }
    loft_str v = loft_crt_str(cx, val, bytes);
    loft_append_text(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld, v, release != 0);
    LOFT_CRT_END(cx);
}

/* The other field widths, by the operator's `which` (the loft side's `crt::W_*`), each calling
 * that operator's own runtime routine as the C generator emits it: 0 OpGetInt4/OpSetInt4,
 * 1 OpGetByte/OpSetByte, 2 the Nullable byte, 3 OpGetShort/OpSetShort, 4 the Raw short,
 * 5 OpGetCharacter/OpSetCharacter, 6 OpGetBoolean/OpSetBoolean, 7 OpGetEnum/OpSetEnum (a plain
 * enum's byte, 255 its null).  `min` is the narrow integer's
 * minimum (unused by the others).  A null crosses as `is_null`: the int64 null for the integer
 * widths, code 0 for a character, LOFT_BOOL_NULL for a boolean, 255 for an enum — the values a C
 * program's operands carry.  A read answers the int64 null for a null boolean or enum, as
 * OpConvIntFromEnum reads 255. */
int64_t loft_crt_get_w(int64_t which, int64_t store, int64_t rec, int64_t pos, int64_t fld,
                       int64_t min) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, LOFT_NULL);
    uint32_t w = (which == 1 || which == 2 || which == 6 || which == 7) ? 1 : (which == 3 || which == 4) ? 2 : 4;
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, w)) { LOFT_CRT_END(cx); return LOFT_NULL; }
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    uint32_t f = (uint32_t) fld;
    int64_t res = LOFT_NULL;
    switch (which) {
    case 0: res = loft_get_int4(cx, r, f); break;
    case 1: res = loft_get_byte(cx, r, f, min); break;
    case 2: res = loft_get_byte_nullable(cx, r, f, min); break;
    case 3: res = loft_get_short(cx, r, f, min); break;
    case 4: res = loft_get_short_raw(cx, r, f, min); break;
    case 5: res = (int64_t) loft_get_char(cx, r, f); break;
    case 6: {
        uint8_t b = loft_get_bool(cx, r, f);
        res = b == LOFT_BOOL_NULL ? LOFT_NULL : (int64_t) b;
        break;
    }
    case 7: {
        uint8_t e = loft_get_enum(cx, r, f);
        res = e == 255 ? LOFT_NULL : (int64_t) e;
        break;
    }
    case 8: res = loft_get_int4_raw(cx, r, f); break;
    case 9: res = loft_get_int4_full(cx, r, f); break;
    default: break;
    }
    LOFT_CRT_END(cx);
    return res;
}

void loft_crt_set_w(int64_t which, int64_t store, int64_t rec, int64_t pos, int64_t fld,
                    int64_t min, int64_t v, int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    uint32_t w = (which == 1 || which == 2 || which == 6 || which == 7) ? 1 : (which == 3 || which == 4) ? 2 : 4;
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, w)) { LOFT_CRT_END(cx); return; }
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    uint32_t f = (uint32_t) fld;
    int64_t x = is_null ? LOFT_NULL : v;
    switch (which) {
    case 0: loft_set_int4(cx, r, f, x); break;
    case 1: loft_set_byte_v(cx, r, f, min, x); break;
    case 2: loft_set_byte_nullable(cx, r, f, min, x); break;
    case 3: loft_set_short(cx, r, f, min, x); break;
    case 4: loft_set_short_raw(cx, r, f, min, x); break;
    case 5: loft_set_char(cx, r, f, is_null ? 0u : (uint32_t) v); break;
    case 6: loft_set_byte(cx, r, f, is_null ? LOFT_BOOL_NULL : (uint8_t) v); break;
    case 7: loft_set_byte(cx, r, f, is_null ? (uint8_t) 255 : (uint8_t) v); break;
    case 8: loft_set_int4_raw(cx, r, f, x); break;
    /* A full four-byte word reads without a null code and writes raw (`NarrowIntKind::Int4Full`). */
    case 9: loft_set_int4_raw(cx, r, f, x); break;
    default: break;
    }
    LOFT_CRT_END(cx);
}

/* OpGetFloat and OpGetSingle (`single` 1): NaN is the null either way. */
double loft_crt_get_float(int64_t store, int64_t rec, int64_t pos, int64_t fld, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, (double) NAN);
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, single ? 4 : 8)) { LOFT_CRT_END(cx); return (double) NAN; }
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    double v = single ? (double) loft_get_single(cx, r, (uint32_t) fld) : loft_get_float(cx, r, (uint32_t) fld);
    LOFT_CRT_END(cx);
    return v;
}

/* OpSetFloat and OpSetSingle: the value is `val[0]`, a float argument being a vector of one. */
void loft_crt_set_float(int64_t store, int64_t rec, int64_t pos, int64_t fld, const double *val,
                        int64_t n, int64_t is_null, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_rec_ok(cx, store, rec, pos, (uint32_t) fld, single ? 4 : 8)) { LOFT_CRT_END(cx); return; }
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    double v = is_null || n < 1 ? (double) NAN : val[0];
    if (single) loft_set_single(cx, r, (uint32_t) fld, (float) v);
    else loft_set_float(cx, r, (uint32_t) fld, v);
    LOFT_CRT_END(cx);
}

/* `set_float` and `vec_push_float` with the value itself: NaN is the null float. */
void loft_twin_set_float(int64_t store, int64_t rec, int64_t pos, int64_t fld, double v, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_set_float(store, rec, pos, fld, &v, 1, 0, single);
}
/* OpGetField: the reference to an embedded record, `loft_field` — the position moved past the
 * field's offset.  Answers the new position; the store and record are the host's. */
int64_t loft_crt_field_pos(int64_t store, int64_t rec, int64_t pos, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    return (int64_t) loft_field(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld).pos;
}

/* ── Vectors (@PLN91 S3, the second slice): a vector is the reference to the field that holds
 * it; an element is a reference into the same store.  Each routine calls the operator's own
 * runtime routine. */

/* OpLengthVector. */
int64_t loft_crt_vec_len(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    if (!loft_crt_vec_ok(cx, store, rec, pos)) { LOFT_CRT_END(cx); return 0; }
    int64_t len = loft_vec_len(cx, loft_crt_ref(cx, store, rec, pos));
    LOFT_CRT_END(cx);
    return len;
}

/* OpGetVector and OpGetVectorNullable: the element at `idx` (negative from the end), or the null
 * reference past either end, written into `out`. */
int64_t loft_crt_vec_get(int64_t *out, int64_t n, int64_t store, int64_t rec, int64_t pos,
                         int64_t size, int64_t idx) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    if (!loft_crt_vec_ok(cx, store, rec, pos)) { loft_crt_put_ref(cx, out, n, loft_ref_null(cx)); LOFT_CRT_END(cx); return 0; }
    loft_crt_put_ref(cx, out, n, loft_vec_get(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size, idx));
    LOFT_CRT_END(cx);
    return 0;
}

/* The integer field `fld` of element `idx` (`size` bytes each) of a vector, read and written
 * in one step: null where there is no such element, and no write to one. */
int64_t loft_crt_vec_elem_int(int64_t store, int64_t rec, int64_t pos, int64_t size, int64_t idx, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, LOFT_NULL);
    if (!loft_crt_vec_ok(cx, store, rec, pos)) { LOFT_CRT_END(cx); return LOFT_NULL; }
    loft_ref e = loft_vec_get(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size, idx);
    int64_t v = e.rec == 0 ? LOFT_NULL : loft_get_int(cx, e, (uint32_t) fld);
    LOFT_CRT_END(cx);
    return v;
}
void loft_crt_vec_elem_set_int(int64_t store, int64_t rec, int64_t pos, int64_t size, int64_t idx, int64_t fld,
                               int64_t v, int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_vec_ok(cx, store, rec, pos)) { LOFT_CRT_END(cx); return; }
    loft_ref e = loft_vec_get(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size, idx);
    if (e.rec != 0) loft_set_int(cx, e, (uint32_t) fld, is_null ? LOFT_NULL : v);
    LOFT_CRT_END(cx);
}

/* OpPreAllocVector: room for `count` more elements of `size` bytes. */
void loft_crt_vec_prealloc(int64_t store, int64_t rec, int64_t pos, int64_t count, int64_t size) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_vec_prealloc(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) count, (uint32_t) size);
    LOFT_CRT_END(cx);
}

/* The pushes, by `which` (the loft side's `crt::P_*`): 0 OpPushInt, 1 OpPushInt4, 2 OpPushCharacter,
 * 3 OpPushByte (biased by `min`), 4 OpPushEnum, 5 OpPushBoolean.  A null crosses as `is_null`:
 * the int64 null, code 0, or 255 for an enum or a boolean, as a C program's operand carries it. */
void loft_crt_vec_push(int64_t which, int64_t store, int64_t rec, int64_t pos, int64_t min,
                       int64_t v, int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    int64_t x = is_null ? LOFT_NULL : v;
    switch (which) {
    case 0: loft_vec_push_int(cx, r, x); break;
    case 1: loft_vec_push_int4(cx, r, x); break;
    case 2: loft_vec_push_char(cx, r, is_null ? 0u : (uint32_t) v); break;
    case 3: loft_vec_push_byte(cx, r, loft_byte_raw(cx, min, x)); break;
    case 4:
    case 5: loft_vec_push_byte(cx, r, is_null ? (uint8_t) 255 : (uint8_t) v); break;
    default: break;
    }
    LOFT_CRT_END(cx);
}

/* OpPushFloat and OpPushSingle (`single` 1): the value is `val[0]`. */
void loft_crt_vec_push_float(int64_t store, int64_t rec, int64_t pos, const double *val,
                             int64_t n, int64_t is_null, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    double v = is_null || n < 1 ? (double) NAN : val[0];
    if (single) loft_vec_push_single(cx, r, (float) v);
    else loft_vec_push_float(cx, r, v);
    LOFT_CRT_END(cx);
}

void loft_twin_vec_push_float(int64_t store, int64_t rec, int64_t pos, double v, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_vec_push_float(store, rec, pos, &v, 1, 0, single);
}

/* OpNewRecord on a vector: a new element of `size` bytes at its end, written into `out`. */
int64_t loft_crt_vec_append(int64_t *out, int64_t n, int64_t store, int64_t rec, int64_t pos,
                            int64_t size) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_crt_put_ref(cx, out, n, loft_vec_append(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size));
    LOFT_CRT_END(cx);
    return 0;
}

/* The bytes a fresh element holds before its literal runs: the type's default image. */
void loft_crt_fill(int64_t store, int64_t rec, int64_t pos, const uint8_t *image, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_fill(cx, loft_crt_ref(cx, store, rec, pos), image, (uint32_t) n);
    LOFT_CRT_END(cx);
}

/* OpFinishRecord on a vector: the appended element counts. */
void loft_crt_vec_finish(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_vec_finish(cx, loft_crt_ref(cx, store, rec, pos));
    LOFT_CRT_END(cx);
}

/* How many stores are live: what a probe reads to see a free took effect.  Pinned runtime
 * sentinels (such as `jv_sentinel` in `LOFT_RO_LOCK`) are excluded so leak checks match
 * `loft_release_stores_since`. */
int64_t loft_crt_live_stores(void) {
    loft_cx *cx = &loft_main_cx;
    int64_t n = 0;
    for (uint32_t i = 0; i < cx->nstores; i++) {
        if (cx->stores[i].live && !cx->stores[i].pinned && cx->stores[i].read_only != LOFT_RO_LOCK) n++;
    }
    return n;
}

/* P2: one part of a reference after the trip through `loft_ref`, to show none is cut. */
int64_t loft_crt_ref_part(int64_t store, int64_t rec, int64_t pos, int64_t which) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    return which == 0 ? (int64_t) r.store_nr : which == 1 ? (int64_t) r.rec : (int64_t) r.pos;
}

/* ── The type table (@PLN91 S3, question 2): the rows the interpreter derives in loft from the
 * image's schema, copied into the runtime's own descriptor structs.  Marshalling only: each
 * number lands where `copy_table` would have written it, and no value is computed here.
 *   row:  tp, kind, size, elem, n_fields, owns_heap, linked, n_variants, n_keys, enum_top, file,
 *         then per field: pos, type, view, hidden, group, and the type a stored reference
 *         names (0xFFFF for a field that is none),
 *         then each variant's type (a struct enum's, 0xFFFF for a unit variant),
 *         then per key part: type, pos, start (a keyed collection's, `DbType.keys`)
 * A struct enum's `n` is its variant count, as `copy_table` writes it.
 * The loaded table is also `loft_T`, the one the image walk reads.
 * Answers how many types were loaded, or -1 for rows that do not parse. */
static loft_tdesc *loft_crt_types = 0;
/* Counts the loads: what a holder of a verdict on the table (the compiled bodies) keys it by. */
static uint32_t loft_crt_types_gen = 0;

static void loft_crt_drop_types(loft_cx *cx) {
    /* The walk's per-type cache is keyed by the table's address, which the next table may
     * reuse. */
    loft_T = 0;
    loft_T_n = 0;
    cx->vc_kind_of = 0;
    for (uint32_t i = 0; i < loft_crt_ntypes; i++) {
        free((void *) loft_crt_types[i].fields);
        free((void *) loft_crt_types[i].variants);
        free((void *) loft_crt_types[i].keys);
        free((void *) loft_crt_types[i].fns);
    }
    free(loft_crt_types);
    loft_crt_types = 0;
    loft_crt_ntypes = 0;
    /* The parse table's rows hold keys of the table that goes, and a slot of a function value its
     * names there: each row is written again when a read next asks for it. */
    for (uint32_t i = 0; i < loft_crt_nptypes; i++) {
        loft_ptype *r = &loft_crt_ptypes[i];
        if (r->fields)
            for (uint16_t k = 0; k < r->n; k++) free((void *) r->fields[k].grp);
        free((void *) r->fields);
        free((void *) r->vtypes);
        free((void *) r->vnames);
        free((void *) r->prefill);
        memset(r, 0, sizeof *r);
    }
}

int64_t loft_crt_load_types(const int64_t *rows, int64_t n, int64_t ntypes) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_drop_types(cx);
    loft_crt_types_gen++;
    if (ntypes < 1 || ntypes > 0xFFFF) return -1;
    loft_crt_types = (loft_tdesc *) calloc((size_t) ntypes, sizeof(loft_tdesc));
    if (!loft_crt_types) return -1;
    loft_crt_ntypes = (uint32_t) ntypes;
    int64_t at = 0, loaded = 0;
    while (at + 11 <= n) {
        int64_t tp = rows[at], nf = rows[at + 4], nv = rows[at + 7], nk = rows[at + 8];
        if (tp < 0 || tp >= ntypes || nf < 0 || nv < 0 || nk < 0 || nk > 255 || rows[at + 9] < 0
            || rows[at + 9] > 254 || at + 11 + nf * 6 + nv + nk * 3 > n)
            return -1;
        loft_tdesc *d = &loft_crt_types[tp];
        d->kind = (uint8_t) rows[at + 1];
        d->size = (uint16_t) rows[at + 2];
        d->elem = (uint16_t) rows[at + 3];
        d->n = (uint16_t) nf;
        d->owns_heap = (uint8_t) rows[at + 5];
        d->linked = (uint8_t) rows[at + 6];
        d->enum_top = (uint8_t) rows[at + 9];
        d->file = (uint8_t) rows[at + 10];
        if (nf > 0) {
            loft_fld *f = (loft_fld *) calloc((size_t) nf, sizeof(loft_fld));
            if (!f) return -1;
            for (int64_t i = 0; i < nf; i++) {
                const int64_t *r = &rows[at + 11 + i * 6];
                f[i].pos = (uint16_t) r[0];
                f[i].type = (uint16_t) r[1];
                f[i].view = (uint8_t) r[2];
                f[i].hidden = (uint8_t) r[3];
                f[i].group = (uint16_t) r[4];
                f[i].target = (uint16_t) r[5];
            }
            d->fields = f;
        }
        if (nv > 0) {
            uint16_t *v = (uint16_t *) calloc((size_t) nv, sizeof(uint16_t));
            if (!v) return -1;
            for (int64_t i = 0; i < nv; i++) v[i] = (uint16_t) rows[at + 11 + nf * 6 + i];
            d->variants = v;
            d->n = (uint16_t) nv;
        }
        if (nk > 0) {
            loft_key *k = (loft_key *) calloc((size_t) nk, sizeof(loft_key));
            if (!k) return -1;
            for (int64_t i = 0; i < nk; i++) {
                const int64_t *r = &rows[at + 11 + nf * 6 + nv + i * 3];
                k[i].type = (int8_t) r[0];
                k[i].pos = (uint16_t) r[1];
                k[i].start = (int32_t) r[2];
            }
            d->keys = k;
            d->nk = (uint8_t) nk;
        }
        at += 11 + nf * 6 + nv + nk * 3;
        loaded++;
    }
    /* The walk every image load makes (`@FR-S-Sound`) reads the program's table. */
    loft_T = loft_crt_types;
    loft_T_n = loft_crt_ntypes;
    return at == n ? loaded : -1;
}

/* OpClear without its pool reset (as `LOFT_NO_POOL_RESET` runs it, values unchanged by
 * (R-Switch)): the claims the record owns released, by the table loaded above, so the store
 * can take a new value in place. */
/* OpDatabase of a vector wrapper (`main_vector<T>`, `Stores::mint_at_place`): a live buffer
 * that is a place stays where it is with its collection emptied. */
int64_t loft_crt_database_wrapper(int64_t *io, int64_t n, int64_t bytes, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_crt_get_ref(cx, io, n);
    if (r.rec == 0xDEADBEEFu && r.pos == 0xDEADBEEFu) r = loft_ref_null(cx);
    /* A local slot holding a stale store number whose store was already freed cannot have
     * `loft_remove_claims` walk its dead bytes (whose old `known` type may have been another
     * struct); revive or allocate fresh through `loft_database` as `loft_database_typed` does. */
    if (r.store_nr != 0xFFFF && (r.store_nr >= cx->nstores || !cx->stores[r.store_nr].live)) {
        loft_database(cx, &r, (uint32_t) bytes);
        LOFT_SET_KNOWN(cx->stores[r.store_nr], (uint16_t) tp);
        loft_set_u32(cx, &cx->stores[r.store_nr], r.rec, 4, loft_tp_out(cx, (uint16_t) tp));
    } else {
        loft_database_room(cx, (const struct loft_tdesc_s *) loft_crt_types, loft_crt_ntypes, &r, (uint32_t) bytes, (uint16_t) tp);
        loft_crt_note_pc(r.store_nr, loft_crt_cur_pc);
    }
    loft_crt_check_store_limit(cx, r.store_nr);
    loft_crt_put_ref(cx, io, n, r);
    LOFT_CRT_END(cx);
    return 0;
}

/* OpClear with `@FR-R-Reuse`'s reset flag (`Stores::reset_pool_root`): a pooled buffer at its
 * store's root made again and prefilled with its type's defaults; answers 0 for any other. */
int64_t loft_crt_reset_pool_root(int64_t store, int64_t rec, int64_t pos, int64_t tp, int64_t size,
                                 const uint8_t *image, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    return loft_reset_pool_root(cx, loft_crt_ref(cx, store, rec, pos), (uint16_t) tp, (uint32_t) size, image,
                                (uint32_t) n);
}

void loft_crt_clear(int64_t store, int64_t rec, int64_t pos, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_types || tp < 0 || (uint32_t) tp >= loft_crt_ntypes) { LOFT_CRT_END(cx); return; }
    loft_remove_claims(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos));
    LOFT_CRT_END(cx);
}

/* OpPlaceRecord (Stores::place_record_prefilled): a `tp` record of `size` bytes claimed inside
 * the host's store and prefilled with `image`, or in a fresh store when there is no host; written
 * into `out`.  `foreign`: the host's root is a vector of another element type (@FR-H-RootExtent). */
int64_t loft_crt_place_record(int64_t *out, int64_t n, int64_t h_store, int64_t h_rec, int64_t h_pos, int64_t tp,
                              int64_t size, const uint8_t *image, int64_t in, int64_t foreign) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_place_record(cx, loft_crt_ref(cx, h_store, h_rec, h_pos), (uint16_t) tp, (uint32_t) size, image,
                                   (uint32_t) in, (int) foreign);
    loft_crt_check_store_limit(cx, r.store_nr);
    loft_crt_put_ref(cx, out, n, r);
    LOFT_CRT_END(cx);
    return 0;
}

/* The placement family (`@FR-R-Place`), each through the runtime's own routine and the loaded
 * type table; a call before the table is loaded does nothing. */
#define LOFT_CRT_TP_OK(tp) (loft_crt_types && (tp) >= 0 && (uint32_t) (tp) < loft_crt_ntypes)

/* `OpFinishRecord` in a member of a linked group (`@FR-Col-Group`, the C backend's
 * `group_finish`): the record enters every member — `m` holds `(position, kind, type)` per member,
 * its keys the loaded table's for that type — and a record a keyed member displaces leaves them
 * all, released when no vector member holds it (`held`). */
void loft_crt_group_finish(int64_t elem, int64_t held, int64_t nullable, int64_t ps, int64_t pr, int64_t pp,
                           int64_t rs, int64_t rr, int64_t rp, const int64_t *m, int64_t nm) {
    loft_cx *cx = &loft_main_cx;
    int n = (int) (nm / 3);
    if (!loft_crt_types || n <= 0 || n > 64) return;
    loft_member rows[64];
    for (int i = 0; i < n; i++) {
        int64_t tp = m[3 * i + 2];
        rows[i].pos = (uint32_t) m[3 * i];
        rows[i].kind = (int) m[3 * i + 1];
        rows[i].keys = LOFT_CRT_TP_OK(tp) ? loft_crt_types[tp].keys : 0;
        rows[i].nk = LOFT_CRT_TP_OK(tp) ? loft_crt_types[tp].nk : 0;
    }
    loft_group_finish(cx, loft_crt_types, (uint16_t) elem, (int) held, (int) nullable, loft_crt_ref(cx, ps, pr, pp),
                      loft_crt_ref(cx, rs, rr, rp), rows, n);
}

/* OpFillKeyed (`Stores::fill_keyed_from_vector`): every record of the vector `src` filed into
 * the keyed collection at `c`, of type `tp` with elements of type `elem`.  `m` holds the
 * collection's linked group as `loft_crt_group_finish` takes one — empty outside a group — and
 * `p` is the struct that holds it.  `kind` as the lowering numbers it (`loft_crt_set_keyed`).
 * `keyed_src`: the source is a keyed collection of the same type, not a vector. */
void loft_crt_fill_keyed(int64_t elem, int64_t tp, int64_t cs, int64_t cr, int64_t cp, int64_t ss, int64_t sr,
                         int64_t sp, int64_t kind, int64_t linked, int64_t free_source, int64_t held,
                         int64_t nullable, int64_t ps, int64_t pr, int64_t pp, int64_t keyed_src, const int64_t *m,
                         int64_t nm) {
    loft_cx *cx = &loft_main_cx;
    int k = kind == 1 ? LOFT_KEYED_SORTED : kind == 2 ? LOFT_KEYED_ORDERED : kind == 3 ? LOFT_KEYED_INDEX
          : kind == 4 ? LOFT_KEYED_SPATIAL : kind == 5 ? LOFT_KEYED_TRIE : LOFT_KEYED_HASH;
    int n = (int) (nm / 3);
    loft_member rows[64];
    loft_group g;
    if (!LOFT_CRT_TP_OK(tp) || !LOFT_CRT_TP_OK(elem) || n > 64) return;
    for (int i = 0; i < n; i++) {
        int64_t mt = m[3 * i + 2];
        rows[i].pos = (uint32_t) m[3 * i];
        rows[i].kind = (int) m[3 * i + 1];
        rows[i].keys = LOFT_CRT_TP_OK(mt) ? loft_crt_types[mt].keys : 0;
        rows[i].nk = LOFT_CRT_TP_OK(mt) ? loft_crt_types[mt].nk : 0;
    }
    g.parent = loft_crt_ref(cx, ps, pr, pp);
    g.m = rows;
    g.n = n;
    g.held = (int) held;
    g.nullable = (int) nullable;
    loft_fill_keyed(cx, loft_crt_types, (uint16_t) elem, loft_crt_ref(cx, cs, cr, cp), loft_crt_ref(cx, ss, sr, sp), k,
                    loft_crt_types[tp].keys, loft_crt_types[tp].nk, (int) linked, (int) free_source, n > 0 ? &g : 0,
                    (int) keyed_src);
}

/* OpSortVector (`Stores::sort_vector`): the primitive vector sorted in place, its elements of
 * `size` bytes compared as floats, texts, unsigned or signed integers. */
void loft_crt_vec_sort(int64_t store, int64_t rec, int64_t pos, int64_t size, int64_t is_float, int64_t is_text,
                       int64_t is_unsigned) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_vec_sort(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size, (int) is_float, (int) is_text, (int) is_unsigned);
    LOFT_CRT_END(cx);
}

/* OpInsertVector: a new element of `size` bytes at `index` — a linked element a record of its
 * own, its slot the record's id — its reference in `out`. */
int64_t loft_crt_vec_insert(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos, int64_t size,
                            int64_t index, int64_t linked) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref v = loft_crt_ref(cx, store, rec, pos);
    loft_crt_put_ref(cx, out, no, linked ? loft_vec_insert_linked(cx, v, (uint32_t) size, index)
                                     : loft_vec_insert(cx, v, (uint32_t) size, index));
    LOFT_CRT_END(cx);
    return 0;
}

/* OpChildRecInPlace (`Stores::child_rec_in_place`): the child record the field names, made in
 * place with the type's defaults when it names none; its reference in `out`. */
int64_t loft_crt_child_rec_in_place(int64_t *out, int64_t no, int64_t tp, int64_t store, int64_t rec, int64_t pos,
                                    const uint8_t *image, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return 0;
    loft_crt_put_ref(cx, out, no, loft_child_rec_in_place(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos),
                                                      image, (uint32_t) n));
    return 0;
}

/* OpChildRec (`Stores::new_child_rec`): a new child record of type `tp` for the field, with the
 * type's defaults; its reference in `out`. */
int64_t loft_crt_new_child_rec(int64_t *out, int64_t no, int64_t tp, int64_t store, int64_t rec, int64_t pos,
                               const uint8_t *image, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return 0;
    loft_crt_put_ref(cx, out, no, loft_new_child_rec(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos), image,
                                                 (uint32_t) n));
    return 0;
}

/* OpDemoteRec (`Stores::demote_rec`): the record's field `fld` of type `tp` demoted to a child
 * record. */
void loft_crt_demote_rec(int64_t tp, int64_t store, int64_t rec, int64_t pos, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_demote_rec(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld);
}

/* OpStoreBuf / OpStoreBufOnly (`Stores::store_buf`, `store_buf_only`): a return buffer in the
 * host's store, or the buffer as its own; its reference in `out`. */
int64_t loft_crt_store_buf(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos, int64_t only) {
    loft_cx *cx = &loft_main_cx;
    loft_ref h = loft_crt_ref(cx, store, rec, pos);
    loft_crt_put_ref(cx, out, no, only ? loft_store_buf_only(cx, h) : loft_store_buf(cx, h));
    return 0;
}

/* `store_buf`'s answer written at the address `to` (`OpStoreBuf`'s arm). */
extern void loft_twin_store_buf_to(int64_t to, int64_t store, int64_t rec, int64_t pos, int64_t only);
LOFT_STEP_FN void loft_twin_store_buf_to(int64_t to, int64_t store, int64_t rec, int64_t pos, int64_t only) {
    loft_cx *cx = &loft_main_cx;
    loft_ref h = loft_crt_ref(cx, store, rec, pos);
    loft_ref b = only ? loft_store_buf_only(cx, h) : loft_store_buf(cx, h);
    loft_twin_poke_ref(to, b.store_nr, b.rec, b.pos);
}

/* OpAdoptChildRec (`Stores::adopt_child_rec`): the field's child record adopted from the value. */
void loft_crt_adopt_child_rec(int64_t tp, int64_t fs, int64_t fr, int64_t fp, int64_t vs, int64_t vr, int64_t vp) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_adopt_child_rec(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, fs, fr, fp), loft_crt_ref(cx, vs, vr, vp));
}

/* OpReleaseRecIfDistinct (`Stores::release_rec_if_distinct`): the record released unless the
 * answer is it. */
void loft_crt_release_rec_if_distinct(int64_t tp, int64_t rs, int64_t rr, int64_t rp, int64_t as, int64_t ar,
                                      int64_t ap) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_release_rec_if_distinct(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, rs, rr, rp), loft_crt_ref(cx, as, ar, ap));
}

/* OpAdoptVector (`Stores::vector_adopt`): the vector takes the other's elements as its own. */
void loft_crt_vec_adopt(int64_t tp, int64_t vs, int64_t vr, int64_t vp, int64_t os, int64_t orec, int64_t op) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_vec_adopt(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, vs, vr, vp), loft_crt_ref(cx, os, orec, op));
}

/* OpEvacuate (`Stores::evacuate`): the holder's field `fld` moved out to a record of its own at
 * `home`, placed as `OpPlaceRecord` places one. */
void loft_crt_evacuate(int64_t tp, int64_t hs, int64_t hr, int64_t hp, int64_t fld, int64_t ms, int64_t mr,
                       int64_t mp, int64_t size, const uint8_t *image, int64_t n, int64_t foreign) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_evacuate(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, hs, hr, hp), (uint32_t) fld, loft_crt_ref(cx, ms, mr, mp),
                  (uint32_t) size, image, (uint32_t) n, (int) foreign);
}

/* OpGetDir (`Stores::get_dir`): the directory's entries appended to the vector of `File`
 * records of `size` bytes; whether the path is a directory that was read. */
int64_t loft_crt_get_dir(const char *path, int64_t bytes, int64_t store, int64_t rec, int64_t pos, int64_t size) {
    loft_cx *cx = &loft_main_cx;
    return loft_get_dir(cx, loft_crt_str(cx, path, bytes), loft_crt_ref(cx, store, rec, pos), (uint32_t) size);
}

/* `Stores::reference_removed` (`@FR-H-Removed`): does a reference to record `rec` of store
 * `store` name a record that was removed?  Such a reference reads as null. */
/* `Stores::drop_leave` (`@FR-H-DropOnce`): the root record of `store`, a `tp` released by its
 * `OpDrop`, is marked released. */
int64_t loft_crt_drop_leave(int64_t store, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_ref_null_reported(cx);
    r.store_nr = (uint16_t) store;
    r.rec = LOFT_ST_PRIMARY;
    r.pos = 8;
    loft_drop_leave(cx, r, (uint16_t) tp);
    LOFT_CRT_END(cx);
    return 0;
}

/* `Store::released_root`: was the root record of `store` released by its `OpDrop`? */
int64_t loft_crt_drop_released(int64_t store) {
    loft_cx *cx = &loft_main_cx;
    return store >= 0 && (uint64_t) store < cx->nstores && cx->stores[store].live
        && cx->stores[store].released_root;
}

int64_t loft_crt_ref_removed(int64_t store, int64_t rec) {
    loft_cx *cx = &loft_main_cx;
    return rec != 0 && store >= 0 && (uint64_t) store < cx->nstores
        && loft_st_is_removed(cx, &cx->stores[store], (uint32_t) rec);
}

/* `DbRef::NULL_REPORTED`: a null whose absence is accounted for; in `out`. */
int64_t loft_crt_null_reported(int64_t *out, int64_t no) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_ref_null_reported(cx));
    return 0;
}

/* OpSetChildRec (`Stores::set_child_rec`): the child record the field names set from `src` as a
 * `tp` record, the source freed after when `free_source`. */
void loft_crt_set_child_rec(int64_t tp, int64_t fs, int64_t fr, int64_t fp, int64_t ss, int64_t sr, int64_t sp,
                            int64_t free_source) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_set_child_rec(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, fs, fr, fp), loft_crt_ref(cx, ss, sr, sp), (int) free_source);
}

/* The run image's persisted-type sidecars (`RunSidecar`), made once a run: each the C backend's
 * `loft_sidecar{tp}`, its texts copied into memory of its own. */
static loft_sidecar *loft_crt_sidecars = 0;
static int64_t loft_crt_nsidecars = 0;

static const char *loft_crt_cstr(loft_cx *cx, const char *p, int64_t n) {
    char *c = (char *) malloc((size_t) n + 1);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    if (n > 0) memcpy(c, p, (size_t) n);
    c[n] = 0;
    return c;
}

/* One sidecar added; its index. */
int64_t loft_crt_sidecar_add(int64_t tp, int64_t hash, int64_t walks, const char *before, int64_t blen,
                             const char *after, int64_t alen, const char *dump, int64_t dlen, const char *oldest,
                             int64_t olen, const char *bridge, int64_t brlen) {
    loft_cx *cx = &loft_main_cx;
    loft_sidecar *t = (loft_sidecar *) realloc(loft_crt_sidecars, (size_t) (loft_crt_nsidecars + 1) * sizeof *t);
    if (!t) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_crt_sidecars = t;
    loft_sidecar *c = &t[loft_crt_nsidecars];
    memset(c, 0, sizeof *c);
    c->tp = (uint16_t) tp;
    c->before_slot = loft_crt_cstr(cx, before, blen);
    c->after_slot = loft_crt_cstr(cx, after, alen);
    c->hash = (uint64_t) hash;
    c->dump = loft_crt_cstr(cx, dump, dlen);
    c->oldest = loft_crt_cstr(cx, oldest, olen);
    c->bridge = loft_crt_cstr(cx, bridge, brlen);
    c->types = walks ? (const loft_tdesc *) loft_crt_types : 0;
    if (strstr(c->dump, LOFT_KEY_ORDER)) {
        c->rekey = (const loft_tdesc *) loft_crt_types;
        c->rekey_n = loft_crt_ntypes;
    }
    return loft_crt_nsidecars++;
}

/* Sidecar `sc`'s description for a converting load (`loft_upgrade`), its names told one by one. */
void loft_crt_sidecar_upgrade(int64_t sc, const char *desc, int64_t dlen, const char *version, int64_t vlen) {
    loft_cx *cx = &loft_main_cx;
    if (sc < 0 || sc >= loft_crt_nsidecars) return;
    loft_upgrade *u = (loft_upgrade *) calloc(1, sizeof *u);
    if (!u) { fputs("loft: out of memory\n", stderr); abort(); }
    u->desc = loft_crt_cstr(cx, desc, dlen);
    u->version = loft_crt_cstr(cx, version, vlen);
    loft_crt_sidecars[sc].up = u;
}

/* A name in that description, and the program's own number of the type it names. */
void loft_crt_sidecar_upgrade_name(int64_t sc, const char *name, int64_t nlen, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    if (sc < 0 || sc >= loft_crt_nsidecars || !loft_crt_sidecars[sc].up) return;
    loft_upgrade *u = (loft_upgrade *) loft_crt_sidecars[sc].up;
    const char **names = (const char **) realloc((void *) u->names, (u->n + 1) * sizeof *names);
    uint16_t *types = names ? (uint16_t *) realloc((void *) u->types, (u->n + 1) * sizeof *types) : 0;
    if (!names || !types) { fputs("loft: out of memory\n", stderr); abort(); }
    names[u->n] = loft_crt_cstr(cx, name, nlen);
    types[u->n] = (uint16_t) tp;
    u->names = names;
    u->types = types;
    u->n++;
}

/* The program's type names (`loft_tn`), which a conversion names a place by, told in type order from
 * 0; the first forgets what an earlier program of this process told, its routines too. */
static const char **loft_crt_tn = 0;
void loft_crt_type_name(int64_t tp, const char *name, int64_t nlen) {
    loft_cx *cx = &loft_main_cx;
    if (tp == 0) {
        for (uint32_t i = 0; i < loft_ntn && loft_crt_tn; i++) free((void *) loft_crt_tn[i]);
        loft_ntn = 0;
        cx->ur_n = 0;
        loft_uo_reset(cx);
    }
    if (tp != (int64_t) loft_ntn) return;
    const char **t = (const char **) realloc((void *) loft_crt_tn, (loft_ntn + 1) * sizeof *t);
    if (!t) { fputs("loft: out of memory\n", stderr); abort(); }
    t[loft_ntn] = loft_crt_cstr(cx, name, nlen);
    loft_crt_tn = t;
    loft_tn = t;
    loft_ntn++;
}

/* What a converting load owes the program (`store_upgrade_owed_*`), and a routine it registers. */
int64_t loft_crt_upgrade_owed_next(void) { return loft_store_upgrade_owed_next(&loft_main_cx); }
int64_t loft_crt_upgrade_owed_finish(void) { return loft_store_upgrade_owed_finish(&loft_main_cx) ? 1 : 0; }
int64_t loft_crt_upgrade_owed_ref(int64_t which, int64_t *out, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = which == 0 ? loft_store_upgrade_owed_record(cx) : which == 1 ? loft_store_upgrade_owed_old(cx) : loft_store_upgrade_owed_from(cx);
    if (n < 3) return 0;
    out[0] = r.store_nr;
    out[1] = r.rec;
    out[2] = r.pos;
    return 1;
}
void loft_crt_upgrade_routine(int64_t tp, int64_t old, int64_t version) {
    loft_store_upgrade_routine(&loft_main_cx, tp, old, version);
}

/* `store_persist_copy(r, path)` (`loft_image_write`) with sidecar `sc`. */
int64_t loft_crt_image_write(int64_t s, int64_t r, int64_t p, const char *path, int64_t plen, int64_t sc) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_types || sc < 0 || sc >= loft_crt_nsidecars) return 0;
    return loft_image_write(cx, (const loft_tdesc *) loft_crt_types, loft_crt_ntypes, loft_crt_ref(cx, s, r, p),
                            loft_crt_str(cx, path, plen), &loft_crt_sidecars[sc]) ? 1 : 0;
}

/* `store_load(r, path)` (`loft_image_load`) with sidecar `sc`: the image walked before it is
 * adopted (`@FR-S-Sound`, @C178). */
int64_t loft_crt_image_load(int64_t s, int64_t r, int64_t p, const char *path, int64_t plen, int64_t sc) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    if (sc < 0 || sc >= loft_crt_nsidecars) { LOFT_CRT_END(cx); return 0; }
    int64_t ok = loft_image_load(cx, loft_crt_ref(cx, s, r, p), loft_crt_str(cx, path, plen), &loft_crt_sidecars[sc]) ? 1 : 0;
    LOFT_CRT_END(cx);
    return ok;
}

/* `store_load_url(r, url, sha256, schema_sha256)`, and with `pinned` 0 `store_load_url_trusted(r, url)`,
 * with sidecar `sc`: the image fetched, checked and loaded.  Whether it was. */
int64_t loft_crt_image_load_url(int64_t s, int64_t r, int64_t p, const char *url, int64_t ulen, const char *sha, int64_t slen,
                                const char *schema, int64_t clen, int64_t pinned, int64_t sc) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    if (sc < 0 || sc >= loft_crt_nsidecars) { LOFT_CRT_END(cx); return 0; }
    loft_ref to = loft_crt_ref(cx, s, r, p);
    loft_str u = loft_crt_str(cx, url, ulen);
    int64_t ok = pinned ? loft_store_load_url(cx, to, u, loft_crt_str(cx, sha, slen), loft_crt_str(cx, schema, clen), &loft_crt_sidecars[sc])
                        : loft_store_load_url_trusted(cx, to, u, &loft_crt_sidecars[sc]);
    LOFT_CRT_END(cx);
    return ok ? 1 : 0;
}

/* `store_load_key(r, path, key)` / `_text` (`loft_pg_load_keys`, the C backend's `paged_load`):
 * the one record under the key read from the image into the collection `r`'s store holds, with
 * sidecar `sc` and the plan the image carries — the collection `coll`, its element `content`,
 * its `kind`, the refusal (empty for none).  Whether a record was read. */
int64_t loft_crt_pg_load_key(int64_t s, int64_t r, int64_t p, const char *path, int64_t plen, int64_t sc,
                             const char *refusal, int64_t rlen, int64_t content, int64_t coll, int64_t kind,
                             int64_t key, const char *tkey, int64_t tlen, int64_t is_text) {
    loft_cx *cx = &loft_main_cx;
    if (sc < 0 || sc >= loft_crt_nsidecars || !LOFT_CRT_TP_OK(coll)) return 0;
    const char *why = rlen > 0 ? loft_crt_cstr(cx, refusal, rlen) : 0;
    loft_kv kv = is_text ? loft_kv_text(cx, loft_crt_str(cx, tkey, tlen)) : loft_kv_int(cx, key);
    int64_t n = loft_pg_load_keys(cx, (const loft_tdesc *) loft_crt_types, loft_crt_ref(cx, s, r, p), loft_crt_str(cx, path, plen),
                                  &loft_crt_sidecars[sc], why, (uint16_t) (content < 0 ? 0 : content),
                                  loft_crt_types[coll].keys, loft_crt_types[coll].nk, (int) kind, &kv, 1);
    return n > 0 ? 1 : 0;
}

/* `store_load_keys(r, path, keys)` (`loft_pg_load_key_list`): every key of the vector `(ls, lr, lp)`
 * read; how many records were. */
int64_t loft_crt_pg_load_keys(int64_t s, int64_t r, int64_t p, const char *path, int64_t plen, int64_t sc,
                              const char *refusal, int64_t rlen, int64_t content, int64_t coll, int64_t kind,
                              int64_t ls, int64_t lr, int64_t lp, int64_t is_text) {
    loft_cx *cx = &loft_main_cx;
    if (sc < 0 || sc >= loft_crt_nsidecars || !LOFT_CRT_TP_OK(coll)) return 0;
    const char *why = rlen > 0 ? loft_crt_cstr(cx, refusal, rlen) : 0;
    return loft_pg_load_key_list(cx, (const loft_tdesc *) loft_crt_types, loft_crt_ref(cx, s, r, p), loft_crt_str(cx, path, plen),
                                 &loft_crt_sidecars[sc], why, (uint16_t) (content < 0 ? 0 : content),
                                 loft_crt_types[coll].keys, loft_crt_types[coll].nk, (int) kind, loft_crt_ref(cx, ls, lr, lp),
                                 (int) is_text);
}

/* `store_load_prefix(r, path, pre, limit)` (`loft_pg_load_prefix`) on a trie: how many records were
 * read. */
int64_t loft_crt_pg_load_prefix(int64_t s, int64_t r, int64_t p, const char *path, int64_t plen, int64_t sc,
                                const char *refusal, int64_t rlen, int64_t content, int64_t coll, const char *pre,
                                int64_t prelen, int64_t limit) {
    loft_cx *cx = &loft_main_cx;
    if (sc < 0 || sc >= loft_crt_nsidecars || !LOFT_CRT_TP_OK(coll)) return 0;
    const char *why = rlen > 0 ? loft_crt_cstr(cx, refusal, rlen) : 0;
    return loft_pg_load_prefix(cx, (const loft_tdesc *) loft_crt_types, loft_crt_ref(cx, s, r, p), loft_crt_str(cx, path, plen),
                               &loft_crt_sidecars[sc], why, (uint16_t) (content < 0 ? 0 : content),
                               loft_crt_types[coll].keys, loft_crt_types[coll].nk, loft_crt_str(cx, pre, prelen), limit);
}

/* `store_load_box(r, path, from, till, limit)` (`loft_pg_load_box`) on a spatial index: the
 * records inside the box read; how many were.  `name` the collection's type name. */
int64_t loft_crt_pg_load_box(int64_t s, int64_t r, int64_t p, const char *path, int64_t plen, int64_t sc,
                             const char *refusal, int64_t rlen, int64_t content, int64_t coll, int64_t fs, int64_t fr,
                             int64_t fp, int64_t ts, int64_t tr, int64_t tp, int64_t limit, const char *name,
                             int64_t nlen) {
    loft_cx *cx = &loft_main_cx;
    if (sc < 0 || sc >= loft_crt_nsidecars || !LOFT_CRT_TP_OK(coll)) return 0;
    const char *why = rlen > 0 ? loft_crt_cstr(cx, refusal, rlen) : 0;
    return loft_pg_load_box(cx, (const loft_tdesc *) loft_crt_types, loft_crt_ref(cx, s, r, p), loft_crt_str(cx, path, plen),
                            &loft_crt_sidecars[sc], why, (uint16_t) (content < 0 ? 0 : content),
                            loft_crt_types[coll].keys, loft_crt_types[coll].nk, loft_crt_ref(cx, fs, fr, fp),
                            loft_crt_ref(cx, ts, tr, tp), limit, loft_crt_cstr(cx, name, nlen));
}

/* `store_load_range(r, path, lo, hi)` (`loft_pg_load_range`) on a sorted collection, the root type
 * `tp` itself: the records in the key range read; how many were. */
int64_t loft_crt_pg_load_range(int64_t s, int64_t r, int64_t p, const char *path, int64_t plen, int64_t sc,
                               const char *refusal, int64_t rlen, int64_t content, int64_t tp, int64_t lo,
                               int64_t hi) {
    loft_cx *cx = &loft_main_cx;
    if (sc < 0 || sc >= loft_crt_nsidecars || !LOFT_CRT_TP_OK(tp)) return 0;
    const char *why = rlen > 0 ? loft_crt_cstr(cx, refusal, rlen) : 0;
    return loft_pg_load_range(cx, (const loft_tdesc *) loft_crt_types, loft_crt_ref(cx, s, r, p), loft_crt_str(cx, path, plen),
                              &loft_crt_sidecars[sc], why, (uint16_t) (content < 0 ? 0 : content),
                              loft_crt_types[tp].keys, lo, hi);
}

/* `store_verify(r)` (`loft_store_verify`). */
int64_t loft_crt_store_verify(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    if (!loft_crt_types) { LOFT_CRT_END(cx); return 0; }
    int64_t ok = loft_store_verify(cx, (const loft_tdesc *) loft_crt_types, loft_crt_ntypes, loft_crt_ref(cx, s, r, p));
    LOFT_CRT_END(cx);
    return ok;
}

/* The parser's type table (`loft_parse.h` declares it): the loaded one. */
static const loft_tdesc *loft_parse_types(loft_cx *cx) {
    return (const loft_tdesc *) loft_crt_types;
}

/* ── The parse table (`loft_ptypes`, the C backend's `parse_table`), built at run time from the
 * rows the runner derives from the schema (selfhost/src/ptypes.loft). ─────────────────────── */
static const loft_ptype *loft_up_ptypes(loft_cx *cx) { (void) cx; return loft_crt_ptypes; }

/* A type is a vector variable's own store (`main_vector<T>`). */
void loft_crt_main_vector(int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    if (tp < 0) return;
    if ((uint32_t) tp >= loft_crt_nmain_vectors) {
        uint32_t n = (uint32_t) tp + 64;
        uint8_t *t = (uint8_t *) realloc(loft_crt_main_vectors, n);
        if (!t) { fputs("loft: out of memory\n", stderr); abort(); }
        memset(t + loft_crt_nmain_vectors, 0, n - loft_crt_nmain_vectors);
        loft_crt_main_vectors = t;
        loft_crt_nmain_vectors = n;
    }
    loft_crt_main_vectors[tp] = 1;
}

/* Row `tp` of the parse table, the table grown to hold it; zeroed when new. */
static loft_ptype *loft_crt_prow(loft_cx *cx, int64_t tp) {
    if (tp < 0 || tp > 65535) return 0;
    if ((uint32_t) tp >= loft_crt_nptypes) {
        uint32_t n = (uint32_t) tp + 64;
        loft_ptype *t = (loft_ptype *) realloc(loft_crt_ptypes, n * sizeof *t);
        if (!t) { fputs("loft: out of memory\n", stderr); abort(); }
        memset(t + loft_crt_nptypes, 0, (n - loft_crt_nptypes) * sizeof *t);
        loft_crt_ptypes = t;
        loft_crt_nptypes = n;
    }
    return &loft_crt_ptypes[tp];
}

/* Is row `tp` written already? */
int64_t loft_crt_ptype_known(int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    return tp >= 0 && (uint32_t) tp < loft_crt_nptypes && loft_crt_ptypes[tp].name != 0 ? 1 : 0;
}

/* A row's scalar parts; a keyed collection's key parts are the loaded table's. */
void loft_crt_ptype_set(int64_t tp, int64_t kind, int64_t size, int64_t elem, int64_t min, int64_t nullable,
                        int64_t n, int64_t strict, int64_t zero, int64_t variant, int64_t keyed, int64_t linked,
                        int64_t some, int64_t payload_tp, int64_t payload_pos, int64_t refs, const char *name,
                        int64_t nlen) {
    loft_cx *cx = &loft_main_cx;
    loft_ptype *r = loft_crt_prow(cx, tp);
    if (!r) return;
    r->kind = (uint8_t) kind;
    r->size = (uint16_t) size;
    r->elem = (uint16_t) elem;
    r->min = (int32_t) min;
    r->nullable = (uint8_t) nullable;
    r->n = (uint16_t) n;
    r->strict_enum = (uint8_t) strict;
    r->zero_default = (uint8_t) zero;
    r->variant = (uint8_t) variant;
    r->name = loft_crt_cstr(cx, name, nlen);
    r->keyed = (uint8_t) keyed;
    if (kind == LOFT_P_KEYED && LOFT_CRT_TP_OK(tp)) {
        r->keys = loft_crt_types[tp].keys;
        r->nk = (uint8_t) loft_crt_types[tp].nk;
    }
    r->linked = (uint8_t) linked;
    r->some = (uint8_t) some;
    r->payload_tp = (uint16_t) payload_tp;
    r->payload_pos = (uint16_t) payload_pos;
    r->refs = (uint8_t) refs;
}

/* The functions a text can name in a slot of type `tp` (`loft_tdesc.fns`), by their numbers; the
 * names follow, one `loft_crt_type_function_name` each. */
void loft_crt_type_functions(int64_t tp, const int64_t *nrs, int64_t n) {
    if (!LOFT_CRT_TP_OK(tp) || n < 0) return;
    loft_fnname *f = (loft_fnname *) calloc((size_t) n + 1, sizeof *f);
    if (!f) { fputs("loft: out of memory\n", stderr); abort(); }
    for (int64_t i = 0; i < n; i++) {
        f[i].nr = (uint32_t) nrs[i];
        f[i].name = "";
    }
    loft_crt_types[tp].fns = f;
}

void loft_crt_type_function_name(int64_t tp, int64_t k, const char *name, int64_t nlen) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp) || !loft_crt_types[tp].fns) return;
    ((loft_fnname *) loft_crt_types[tp].fns)[k].name = loft_crt_cstr(cx, name, nlen);
}

/* A row whose type can hold a field with a computed default. */
void loft_crt_ptype_owes(int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    loft_ptype *r = loft_crt_prow(cx, tp);
    if (r) r->owes = 1;
}

/* A record row's prefill image. */
void loft_crt_ptype_prefill(int64_t tp, const uint8_t *img, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_ptype *r = loft_crt_prow(cx, tp);
    if (!r || n <= 0) return;
    uint8_t *c = (uint8_t *) malloc((size_t) n);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(c, img, (size_t) n);
    r->prefill = c;
}

/* An enum row's variants: their record types; the names follow, one `loft_crt_ptype_vname` each. */
void loft_crt_ptype_enum(int64_t tp, const int64_t *vt, int64_t n, int64_t dflt) {
    loft_cx *cx = &loft_main_cx;
    loft_ptype *r = loft_crt_prow(cx, tp);
    if (!r) return;
    r->dflt = (uint8_t) dflt;
    uint16_t *types = (uint16_t *) calloc((size_t) (n > 0 ? n : 1), sizeof *types);
    /* The names by value from 1, as the emitter's `loft_enum{tp}`: slot 0 the empty name. */
    const char **vn = (const char **) calloc((size_t) n + 1, sizeof *vn);
    if (!types || !vn) { fputs("loft: out of memory\n", stderr); abort(); }
    for (int64_t i = 0; i <= n; i++) vn[i] = "";
    for (int64_t i = 0; i < n; i++) types[i] = (uint16_t) vt[i];
    r->vtypes = types;
    r->vnames = vn;
}

/* The name of variant `k` (from 1) of enum row `tp`. */
void loft_crt_ptype_vname(int64_t tp, int64_t k, const char *name, int64_t nlen) {
    loft_cx *cx = &loft_main_cx;
    if (tp < 0 || (uint32_t) tp >= loft_crt_nptypes || !loft_crt_ptypes[tp].vnames) return;
    if (k < 1 || k > loft_crt_ptypes[tp].n) return;
    ((const char **) loft_crt_ptypes[tp].vnames)[k] = loft_crt_cstr(cx, name, nlen);
}

/* A record row's field table of `n` fields. */
void loft_crt_ptype_fields(int64_t tp, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_ptype *r = loft_crt_prow(cx, tp);
    if (!r) return;
    loft_pfield *f = (loft_pfield *) calloc((size_t) (n > 0 ? n : 1), sizeof *f);
    if (!f) { fputs("loft: out of memory\n", stderr); abort(); }
    for (int64_t i = 0; i < n; i++) f[i].name = "";
    r->fields = f;
}

/* Field `i` of record row `tp`, as the C backend's `parse_field` writes it; `nulls` holds whether
 * it may be null, and above that bit its `elem_null`. */
void loft_crt_pfield_set(int64_t tp, int64_t i, const char *name, int64_t nlen, int64_t content, int64_t pos,
                         int64_t nulls, int64_t skip, int64_t type_tag, int64_t dkind, int64_t di, const double *dnum,
                         int64_t ndnum, const char *ds, int64_t dslen, int64_t target, const int64_t *range, int64_t nrange) {
    loft_cx *cx = &loft_main_cx;
    if (tp < 0 || (uint32_t) tp >= loft_crt_nptypes || !loft_crt_ptypes[tp].fields) return;
    loft_pfield *f = (loft_pfield *) &loft_crt_ptypes[tp].fields[i];
    f->name = loft_crt_cstr(cx, name, nlen);
    f->content = (uint16_t) content;
    f->pos = (uint16_t) pos;
    f->nullable = (uint8_t) (nulls & 1);
    f->elem_null = (uint8_t) (nulls >> 1);
    f->skip = (uint8_t) skip;
    f->type_tag = (uint8_t) type_tag;
    f->dkind = (uint8_t) dkind;
    f->di = di;
    double dv = ndnum > 0 ? dnum[0] : 0.0;
    memcpy(&f->dbits, &dv, sizeof f->dbits); /* a NUMBER default's bits */
    f->ds = loft_crt_cstr(cx, ds, dslen);
    f->dslen = (size_t) dslen;
    f->target = (uint16_t) target;
    f->ranged = nrange == 3;
    f->low = nrange == 3 ? range[0] : 0;
    f->high = nrange == 3 ? range[1] : 0;
    f->absent = nrange == 3 ? range[2] : 0;
}

/* The linked group field `i` of record row `tp` is a member of: `(position, kind, type)` per
 * member, the field itself first. */
void loft_crt_pfield_group(int64_t tp, int64_t i, const int64_t *m, int64_t nm, int64_t gelem, int64_t gheld,
                           int64_t gnull) {
    loft_cx *cx = &loft_main_cx;
    if (tp < 0 || (uint32_t) tp >= loft_crt_nptypes || !loft_crt_ptypes[tp].fields) return;
    int n = (int) (nm / 3);
    loft_member *rows = (loft_member *) calloc((size_t) (n > 0 ? n : 1), sizeof *rows);
    if (!rows) { fputs("loft: out of memory\n", stderr); abort(); }
    for (int k = 0; k < n; k++) {
        int64_t mtp = m[3 * k + 2];
        rows[k].pos = (uint32_t) m[3 * k];
        rows[k].kind = (int) m[3 * k + 1];
        rows[k].keys = LOFT_CRT_TP_OK(mtp) ? loft_crt_types[mtp].keys : 0;
        rows[k].nk = LOFT_CRT_TP_OK(mtp) ? loft_crt_types[mtp].nk : 0;
    }
    loft_pfield *f = (loft_pfield *) &loft_crt_ptypes[tp].fields[i];
    f->grp = rows;
    f->ngrp = (uint8_t) n;
    f->gelem = (uint16_t) gelem;
    f->gheld = (uint8_t) gheld;
    f->gnull = (uint8_t) gnull;
}

/* The JsonValue layout, in `loft_crt_jl`'s order. */
void loft_crt_json_layout(const int64_t *v, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    for (int64_t i = 0; i < n && i < 12; i++) loft_crt_jl[i] = (uint32_t) v[i];
}

/* `json_parse(raw)`: the tree in a store of its own. */
int64_t loft_crt_json_parse(int64_t *out, int64_t no, const char *raw, int64_t len) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_json_parse_value(cx, loft_crt_str(cx, raw, len)));
    return 0;
}

/* `json_errors()`: the last parse's errors, `|`-separated. */
int64_t loft_crt_json_errors(char *out, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
    loft_text t = loft_json_errors(cx);
    return loft_crt_out(cx, &t, out, cap);
}

/* `parse_errors_of(r)`: the errors of the parse that built `r`'s store, as a fresh vector. */
int64_t loft_crt_parse_errors_of(int64_t *out, int64_t no, int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_parse_errors_of(cx, loft_crt_ref(cx, s, r, p)));
    return 0;
}

/* The JsonValue natives (`default/06_json.loft`), by `which`, as the C backend maps each to its
 * runtime routine (src/c/mod.rs): a reference answer goes to `ro`, a float one to `f[0]`, a text
 * one to `out` (its length answered), any other is the answer.  `v` is the receiver or the one
 * reference argument, `t` the text argument, `i` an integer or boolean one (`struct_from_jsonvalue`'s
 * type), `f[0]` a float one. */
int64_t loft_crt_jv(int64_t which, int64_t *ro, int64_t nro, int64_t s, int64_t r, int64_t p, const char *t, int64_t tl,
                    int64_t i, double *f, int64_t nf, char *out, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
    loft_ref v = loft_crt_ref(cx, s, r, p);
    loft_str ts = loft_crt_str(cx, t, tl);
    loft_text o = { 0, 0, 0 };
    switch (which) {
    case 0: loft_crt_put_ref(cx, ro, nro, loft_json_null(cx)); return 0;
    case 1: loft_crt_put_ref(cx, ro, nro, loft_json_bool(cx, (uint8_t) i)); return 0;
    case 2: loft_crt_put_ref(cx, ro, nro, loft_json_number(cx, nf > 0 ? f[0] : 0.0)); return 0;
    case 3: loft_crt_put_ref(cx, ro, nro, loft_json_string(cx, ts)); return 0;
    case 4: loft_crt_put_ref(cx, ro, nro, loft_json_array(cx, v)); return 0;
    case 5: loft_crt_put_ref(cx, ro, nro, loft_json_object(cx, v)); return 0;
    case 6: loft_crt_put_ref(cx, ro, nro, loft_jv_fields(cx, v)); return 0;
    case 7: loft_crt_put_ref(cx, ro, nro, loft_jv_field(cx, v, ts)); return 0;
    case 8: loft_crt_put_ref(cx, ro, nro, loft_jv_item(cx, v, i)); return 0;
    case 9: loft_crt_put_ref(cx, ro, nro, loft_jv_keys(cx, v)); return 0;
    case 10: loft_crt_put_ref(cx, ro, nro, loft_struct_from_jsonvalue(cx, loft_crt_ptypes, v, (uint16_t) i)); return 0;
    /* The two reads whose computed defaults the drain fills: `T.parse(v)`, and the text `t` as the
     * type in the low 16 bits of `i`, checked above them. */
    case 11: return loft_store_parse_ahead_json(cx, loft_crt_ptypes, v, (uint16_t) i);
    case 12: return loft_store_parse_ahead(cx, loft_crt_ptypes, ts, (uint16_t) i, (int) (i >> 16));
    case 20: return loft_jv_len(cx, v);
    case 21: return loft_jv_as_long(cx, v);
    case 22: return loft_jv_as_bool(cx, v);
    case 23: return loft_jv_has_field(cx, v, ts);
    case 30: if (nf > 0) f[0] = loft_jv_as_number(cx, v); return 0;
    case 40: o = loft_jv_as_text(cx, v); break;
    case 41: o = loft_jv_kind(cx, v); break;
    case 42: o = loft_jv_to_json(cx, v); break;
    case 43: o = loft_jv_to_json_pretty(cx, v); break;
    default: return 0;
    }
    return loft_crt_out(cx, &o, out, cap);
}

/* `deliver(tag, value)` off the browser: the value's bytes, walked over the parse table's rows
 * as the C backend's per-type walkers (`src/c/deliver.rs`, `deliver_body`) walk them — a base
 * value or a narrow integer as its bytes, a record's data fields in order, a vector's or an
 * array's elements — or why the layout cannot carry them. */
static const char *loft_crt_dlv_walk(loft_cx *cx, loft_text *o, uint16_t tp, loft_ref r) {
    static char why[256];
    if (tp <= 6) {
        if (tp == 2 || tp == 6) loft_dlv_raw(cx, o, r, 4);
        else if (tp == 4) loft_dlv_raw(cx, o, r, 1);
        else if (tp == 5) loft_dlv_text(cx, o, r);
        else loft_dlv_raw(cx, o, r, 8);
        return 0;
    }
    if ((uint32_t) tp >= loft_crt_nptypes || !loft_crt_ptypes[tp].name) {
        snprintf(why, sizeof why, "type %u not in descriptor", tp);
        return why;
    }
    const loft_ptype *P = &loft_crt_ptypes[tp];
    switch (P->kind) {
    case LOFT_P_BYTE:
    case LOFT_P_ENUM: loft_dlv_raw(cx, o, r, 1); return 0;
    case LOFT_P_SHORT: loft_dlv_short(cx, o, r, 0, 1); return 0;
    case LOFT_P_SHORTRAW: loft_dlv_short(cx, o, r, P->min, 0); return 0;
    case LOFT_P_NINT:
    case LOFT_P_NINTRAW: loft_dlv_raw(cx, o, r, 4); return 0;
    case LOFT_P_RECORD:
        for (uint16_t k = 0; k < P->n; k++) {
            const loft_pfield *f = &P->fields[k];
            /* `LayoutField::is_data`: the enum discriminant, an absent field and a `#` synthetic
             * are not data. */
            if (strcmp(f->name, "enum") == 0 || f->pos == 0xFFFF || f->name[0] == '#') continue;
            const char *e = loft_crt_dlv_walk(cx, o, f->content, loft_field(cx, r, f->pos));
            if (e) return e;
        }
        return 0;
    case LOFT_P_VECTOR: {
        uint32_t v = loft_u32(cx, loft_store_of(cx, r), r.rec, r.pos), n = v ? loft_u32(cx, loft_store_of(cx, r), v, 4) : 0;
        uint32_t size = P->elem < loft_crt_nptypes ? loft_crt_ptypes[P->elem].size : 0;
        for (uint32_t i = 0; i < n; i++) {
            loft_ref x = { r.store_nr, v, 8 + size * i, 0 };
            const char *e = loft_crt_dlv_walk(cx, o, P->elem, x);
            if (e) return e;
        }
        return 0;
    }
    default:
        if (P->kind == LOFT_P_KEYED && P->keyed == LOFT_P_ARRAY) {
            uint32_t v = loft_u32(cx, loft_store_of(cx, r), r.rec, r.pos), n = v ? loft_u32(cx, loft_store_of(cx, r), v, 4) : 0;
            for (uint32_t i = 0; i < n; i++) {
                loft_ref x = { r.store_nr, loft_u32(cx, loft_store_of(cx, r), v, 8 + 4 * i), 8, 0 };
                const char *e = loft_crt_dlv_walk(cx, o, P->elem, x);
                if (e) return e;
            }
            return 0;
        }
        snprintf(why, sizeof why,
                 "type %u (%s) is a store-internal kind — not in the serializable subset (cursor-walked in a later phase)",
                 tp, P->name);
        return why;
    }
}

void loft_crt_deliver(int64_t tag, int64_t s, int64_t r, int64_t p, int64_t tp, const char *name, int64_t nlen) {
    loft_cx *cx = &loft_main_cx;
    loft_text o = { 0, 0, 0 };
    loft_ref at = loft_crt_ref(cx, s, r, p);
    const char *e = at.store_nr == 0xFFFF || at.rec == 0 ? "the value is null" : loft_crt_dlv_walk(cx, &o, (uint16_t) tp, at);
    if (e) printf("deliver tag=%lld type=%.*s error=%s\n", (long long) tag, (int) nlen, name, e);
    else printf("deliver tag=%lld type=%.*s bytes=%.*s\n", (long long) tag, (int) nlen, name, (int) o.len, o.p ? o.p : "");
    loft_text_free(cx, &o);
}

/* `LOFT_CRT_PTYPES=1`: the parse table's rows on standard error, in the emitter's spelling of
 * `loft_ptypes`, to compare with a `--native-c --native-emit` of the same program. */
static void loft_crt_ptypes_dump(loft_cx *cx) {
    for (uint32_t tp = 0; tp < loft_crt_nptypes; tp++) {
        const loft_ptype *r = &loft_crt_ptypes[tp];
        if (!r->name) continue;
        fprintf(stderr, "[%u] kind=%u size=%u elem=%u min=%d nullable=%u n=%u strict=%u zero=%u variant=%u keyed=%u nk=%u linked=%u some=%u payload=%u@%u refs=%u name=%s\n",
                tp, r->kind, r->size, r->elem, r->min, r->nullable, r->n, r->strict_enum, r->zero_default, r->variant,
                r->keyed, r->nk, r->linked, r->some, r->payload_tp, r->payload_pos, r->refs, r->name);
        for (uint16_t k = 0; r->kind == LOFT_P_ENUM && k < r->n; k++)
            fprintf(stderr, "    variant %u %s -> %u\n", k + 1, r->vnames[k + 1], r->vtypes[k]);
        for (uint16_t k = 0; r->kind == LOFT_P_RECORD && k < r->n; k++) {
            const loft_pfield *f = &r->fields[k];
            fprintf(stderr, "    field %s content=%u pos=%u nullable=%u skip=%u tag=%u dkind=%u di=%lld ds=%s ngrp=%u target=%u\n",
                    f->name, f->content, f->pos, f->nullable, f->skip, f->type_tag, f->dkind, (long long) f->di,
                    f->ds, f->ngrp, f->target);
        }
        if (r->prefill) {
            fprintf(stderr, "    prefill");
            for (uint16_t k = 0; k < r->size; k++) fprintf(stderr, " %u", r->prefill[k]);
            fprintf(stderr, "\n");
        }
    }
}

/* `t as vector<T>` / a record from text (`loft_record_from_text`) as type `tp`: its reference. */
int64_t loft_crt_record_from_text(int64_t *out, int64_t no, const char *text, int64_t len, int64_t tp, int64_t checked) {
    loft_cx *cx = &loft_main_cx;
    const char *d = getenv("LOFT_CRT_PTYPES");
    if (d && *d == '1') loft_crt_ptypes_dump(cx);
    loft_crt_put_ref(cx, out, no, loft_record_from_text(cx, loft_crt_ptypes, loft_crt_str(cx, text, len), (uint16_t) tp, checked != 0));
    return 0;
}

/* The record the last read ahead of its cast made (`loft_take_parsed`). */
int64_t loft_crt_take_parsed(int64_t *out, int64_t no) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_take_parsed(cx));
    return 0;
}

/* OpMoveVector (Stores::move_vector): `src`'s elements moved onto `dst`, `linked` an element
 * type of a linked group. */
void loft_crt_move_vector(int64_t d_store, int64_t d_rec, int64_t d_pos, int64_t s_store, int64_t s_rec,
                          int64_t s_pos, int64_t tp, int64_t linked) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_ref d = loft_crt_ref(cx, d_store, d_rec, d_pos), s = loft_crt_ref(cx, s_store, s_rec, s_pos);
    if (linked) loft_move_vector_array(cx, loft_crt_types, (uint16_t) tp, d, s);
    else loft_move_vector(cx, loft_crt_types, (uint16_t) tp, d, s);
}

/* OpMoveField / OpMoveRecord: a `tp` record moved from `src` to `dst` — into a field, or out to a
 * returned record (`record_out`). */
void loft_crt_move_field(int64_t s_store, int64_t s_rec, int64_t s_pos, int64_t d_store, int64_t d_rec,
                         int64_t d_pos, int64_t tp, int64_t record_out) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_ref s = loft_crt_ref(cx, s_store, s_rec, s_pos), d = loft_crt_ref(cx, d_store, d_rec, d_pos);
    if (record_out) loft_move_record_out(cx, loft_crt_types, (uint16_t) tp, s, d);
    else loft_move_field(cx, loft_crt_types, (uint16_t) tp, s, d);
}

/* OpFreeRecordIn: a placed `tp` record released inside its host's store. */
void loft_crt_free_record_in(int64_t store, int64_t rec, int64_t pos, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_free_record_in(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos));
}

/* OpReplaceVector (Stores::vector_replace): `v`'s elements replaced by `o`'s. */
void loft_crt_vec_replace(int64_t v_store, int64_t v_rec, int64_t v_pos, int64_t o_store, int64_t o_rec,
                          int64_t o_pos, int64_t tp, int64_t linked) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_ref v = loft_crt_ref(cx, v_store, v_rec, v_pos), o = loft_crt_ref(cx, o_store, o_rec, o_pos);
    if (linked) loft_vec_replace_array(cx, loft_crt_types, (uint16_t) tp, v, o);
    else loft_vec_replace(cx, loft_crt_types, loft_crt_ntypes, (uint16_t) tp, v, o);
}

/* `vector_sum_int` (KERNELS.md, `sum`'s integer loop): `acc` plus every element of the vector,
 * with integer addition's rules — a null element or an overflow makes it null. */
int64_t loft_crt_vector_sum_int(int64_t store, int64_t rec, int64_t pos, int64_t acc) {
    loft_cx *cx = &loft_main_cx;
    return loft_vector_sum_int(cx, loft_crt_ref(cx, store, rec, pos), acc);
}

/* OpClearKeyed of a SECONDARY VIEW of a linked group (`CLEAR_KEYED_VIEW`): the view drops its own
 * route and leaves the records to the member that holds them (`remove_claims_keyed`). */
void loft_crt_clear_view(int64_t store, int64_t rec, int64_t pos, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_types || tp < 0 || (uint32_t) tp >= loft_crt_ntypes) return;
    loft_remove_claims_mode(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos), 1);
}

/* OpReplaceKeyed (`Stores::replace_keyed`): `dest`'s collection filled again from `src`'s, of
 * type `tp`; `flags` bit 0 the caller's own, bit 1 the element tree may move whole. */
void loft_crt_replace_keyed(int64_t s_store, int64_t s_rec, int64_t s_pos, int64_t d_store, int64_t d_rec,
                            int64_t d_pos, int64_t tp, int64_t flags) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_types || tp < 0 || (uint32_t) tp >= loft_crt_ntypes) return;
    loft_replace_keyed(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, s_store, s_rec, s_pos),
                       loft_crt_ref(cx, d_store, d_rec, d_pos), (int) flags);
}

/* A record variable bound to a copy of another (`loft_bind_copy`, the C generator's
 * `whole_value_bind`): the variable in `io` gets a store of its own holding `src`'s record and
 * the claims it owns, by the table loaded above. */
void loft_crt_bind_copy(int64_t *io, int64_t n, int64_t tp, int64_t s_store, int64_t s_rec,
                        int64_t s_pos) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_types || tp < 0 || (uint32_t) tp >= loft_crt_ntypes) return;
    loft_ref r = loft_crt_get_ref(cx, io, n);
    loft_bind_copy(cx, loft_crt_types, (uint16_t) tp, &r, loft_crt_ref(cx, s_store, s_rec, s_pos));
    loft_crt_put_ref(cx, io, n, r);
}

/* OpCopyRecord: the record at `src` copied into `dst`, the claims it owns copied with it, by the
 * table loaded above. */
void loft_crt_copy_record(int64_t s_store, int64_t s_rec, int64_t s_pos, int64_t d_store,
                          int64_t d_rec, int64_t d_pos, int64_t tp, int64_t flags) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_types || tp < 0 || (uint32_t) tp >= loft_crt_ntypes) return;
    loft_copy_record(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, s_store, s_rec, s_pos),
                     loft_crt_ref(cx, d_store, d_rec, d_pos), (int) flags);
}

/* A `par` row moved into the store its queue's rows are packed in (`loft_par_pack`). */
void loft_crt_par_pack(int64_t *io, int64_t n, int64_t tp, int64_t size) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_types || tp < 0 || (uint32_t) tp >= loft_crt_ntypes || n < 6) return;
    LOFT_CRT_TRY_VOID(cx);
    loft_ref pack = loft_crt_get_ref(cx, io + 3, 3);
    loft_par_slot row;
    loft_par_pack(cx, loft_crt_types, (uint16_t) tp, (uint32_t) size, loft_crt_get_ref(cx, io, 3), &pack, &row);
    loft_crt_put_ref(cx, io, 3, row.r);
    loft_crt_put_ref(cx, io + 3, 3, pack);
    LOFT_CRT_END(cx);
}

/* OpClearVector: emptied, the claims its elements own released, by the loaded table. */
void loft_crt_vec_clear(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_types) return;
    loft_vec_clear_release(cx, loft_crt_types, loft_crt_ntypes, loft_crt_ref(cx, store, rec, pos));
}

/* ── Keyed collections (@PLN91 S3, the fourth slice): the hash routines the C generator calls
 * (`keyed_new`, `keyed_finish`, `get_record`, `OpLengthHash`), each reading its collection's key
 * parts from the table loaded above, so the interpreter hands no pointer across.
 *
 * A lookup's values are pushed one part at a time onto a KEY STACK, and the find takes the top
 * `n` parts: a key may itself be a lookup (`h[g[k].name]`), whose parts are pushed and popped
 * before the outer one's are pushed.  A text part is copied, so it outlives the interpreter's
 * text it came from until the find that pops it is done. */
#define LOFT_CRT_KEYS 256
static loft_kv loft_crt_kv[LOFT_CRT_KEYS];
static char *loft_crt_kv_owned[LOFT_CRT_KEYS];
static int loft_crt_nkv = 0;
/* The text copies of the parts popped last: the lookup that popped them still reads them. */
static char *loft_crt_kv_popped[LOFT_CRT_KEYS];
static int loft_crt_npopped = 0;

static void loft_crt_key_push(loft_cx *cx, loft_kv k, char *owned) {
    if (loft_crt_nkv >= LOFT_CRT_KEYS) {
        free(owned);
        return;
    }
    loft_crt_kv[loft_crt_nkv] = k;
    loft_crt_kv_owned[loft_crt_nkv] = owned;
    loft_crt_nkv++;
}

void loft_crt_key_int(int64_t v, int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_key_push(cx, loft_kv_int(cx, is_null ? LOFT_NULL : v), 0);
}

void loft_crt_key_float(const double *v, int64_t n, int64_t is_null, int64_t single) {
    loft_cx *cx = &loft_main_cx;
    double f = is_null || n < 1 ? (double) NAN : v[0];
    loft_crt_key_push(cx, single ? loft_kv_single(cx, (float) f) : loft_kv_float(cx, f), 0);
}

void loft_crt_key_text(const char *val, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    if (bytes < 0) {
        loft_crt_key_push(cx, loft_kv_text(cx, loft_null_text(cx)), 0);
        return;
    }
    size_t len = (size_t) bytes;
    char *copy = (char *) malloc(len + 1);
    if (!copy) return;
    memcpy(copy, val, len + 1);
    loft_crt_key_push(cx, loft_kv_text(cx, loft_lit(cx, copy, len)), copy);
}

/* A text part as the view in the stack store's frame slot at `at`, not copied: the operator
 * that pushed it reads the key before it pops the slot. */
void loft_crt_key_view(int64_t store, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_key_push(cx, loft_kv_text(cx, *(const loft_str *) loft_crt_slot_at(cx, store, at)), 0);
}

/* The top `n` parts popped.  A lookup copies its parts and pops them before it searches, so that a
 * fault leaves no part behind; their texts are released by the next pop, when it is done. */
static void loft_crt_key_pop(loft_cx *cx, int64_t n) {
    (void) cx;
    while (loft_crt_npopped > 0) free(loft_crt_kv_popped[--loft_crt_npopped]);
    while (n-- > 0 && loft_crt_nkv > 0) {
        loft_crt_nkv--;
        if (loft_crt_kv_owned[loft_crt_nkv]) loft_crt_kv_popped[loft_crt_npopped++] = loft_crt_kv_owned[loft_crt_nkv];
        loft_crt_kv_owned[loft_crt_nkv] = 0;
    }
}

/* The top `n` parts popped into `kv` for a search that still reads them: their text copies go to
 * `owned`, which `loft_crt_key_free` releases after it.  `ok` 0: popped and released, nothing read. */
static void loft_crt_key_take(loft_cx *cx, loft_kv *kv, char **owned, int64_t n, int ok) {
    if (!ok) {
        loft_crt_key_pop(cx, n);
        return;
    }
    loft_crt_nkv -= (int) n;
    for (int64_t i = 0; i < n; i++) {
        kv[i] = loft_crt_kv[loft_crt_nkv + i];
        owned[i] = loft_crt_kv_owned[loft_crt_nkv + i];
        loft_crt_kv_owned[loft_crt_nkv + i] = 0;
    }
}

static void loft_crt_key_free(char **owned, int64_t n, int ok) {
    for (int64_t i = 0; ok && i < n; i++) free(owned[i]);
}

static int loft_crt_keyed(loft_cx *cx, int64_t tp) {
    return loft_crt_types && tp >= 0 && (uint32_t) tp < loft_crt_ntypes;
}

/* OpGetRecord on a hash of type `tp`: the record whose key is the top `n` parts, into `out`; the
 * null reference on a miss.  The parts are popped either way. */
int64_t loft_crt_hash_find(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                           int64_t tp, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_kv kv_copy[8];
    int ok = loft_crt_keyed(cx, tp) && n >= 0 && n <= 8 && n <= loft_crt_nkv;
    char *owned[8];
    loft_crt_key_take(cx, kv_copy, owned, n, ok);
    loft_crt_put_ref(cx, out, no, loft_ref_null(cx));
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_ref_null(cx);
    if (ok) {
        loft_ref c = loft_crt_ref(cx, store, rec, pos);
        const loft_tdesc *T = &loft_crt_types[tp];
        r = loft_h_find(cx, c, T->keys, kv_copy, (int) n);
        if (!loft_crt_is_no_typed_keyed() && n == 1 && T->nk == 1) {
            if (kv_copy[0].kind == LOFT_KV_INT && (T->keys[0].type == 1 || T->keys[0].type == 2)) {
                loft_ref fast = loft_h_find_i64(cx, c, T->keys, kv_copy[0].i);
                if (loft_crt_is_keyed_verify() && (fast.rec != r.rec || fast.pos != r.pos)) {
                    loft_panic(cx, loft_lit(cx, "LOFT_KEYED_VERIFY: typed int hash lookup disagrees with general lookup", 70),
                               loft_lit(cx, "crt.c", 5), 0);
                }
                r = fast;
            } else if (kv_copy[0].kind == LOFT_KV_TEXT && T->keys[0].type == 6) {
                loft_ref fast = loft_h_find_text(cx, c, T->keys, kv_copy[0].s);
                if (loft_crt_is_keyed_verify() && (fast.rec != r.rec || fast.pos != r.pos)) {
                    loft_panic(cx, loft_lit(cx, "LOFT_KEYED_VERIFY: typed text hash lookup disagrees with general lookup", 71),
                               loft_lit(cx, "crt.c", 5), 0);
                }
                r = fast;
            }
        }
    }
    loft_crt_key_free(owned, n, ok);
    loft_crt_put_ref(cx, out, no, r);
    LOFT_CRT_END(cx);
    return 0;
}

/* `@FR-R-KeyedEntry` (`n_keyed_entry_ints` / `n_keyed_entry_text`): the entry under the top `n`
 * key parts in hash `tp` of element type `elem` — the one already there, or a fresh one with the
 * key written and filed — into `out`; the null reference where the hash cannot take it.  The
 * parts are popped either way. */
int64_t loft_crt_keyed_entry(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                             int64_t elem, int64_t tp, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_kv kv[4];
    int ok = loft_crt_keyed(cx, tp) && loft_crt_keyed(cx, elem) && n >= 1 && n <= 4 && n <= loft_crt_nkv;
    char *owned[4];
    loft_crt_key_take(cx, kv, owned, n, ok);
    loft_crt_put_ref(cx, out, no, loft_ref_null(cx));
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_ref_null(cx);
    if (ok) {
        loft_ref c = loft_crt_ref(cx, store, rec, pos);
        const loft_tdesc *T = &loft_crt_types[tp];
        if (loft_crt_is_no_one_probe()) {
            if (c.store_nr == 0xFFFF || c.rec == 0) {
                r = loft_ref_null(cx);
            } else if (LOFT_WRITE_REFUSED(loft_store_of(cx, c))) {
                r = loft_h_find(cx, c, T->keys, kv, (int) n);
            } else {
                loft_ref e = loft_keyed_place_begin(cx, loft_crt_types, (uint16_t) elem, c, LOFT_KEYED_HASH, T->keys, T->nk, kv, (int) n);
                if (e.rec != 0) {
                    loft_st_fresh(cx, loft_store_of(cx, e), e.rec, e.pos, loft_crt_types[elem].size);
                    loft_key_texts_clear(cx, e, T->keys, T->nk);
                    if (kv[0].kind == LOFT_KV_TEXT)
                        loft_set_text(cx, e, T->keys[0].pos, kv[0].s);
                    loft_keyed_place_finish(cx, loft_crt_types, (uint16_t) elem, c, e, LOFT_KEYED_HASH, T->keys, T->nk, kv, (int) n);
                    r = loft_h_find(cx, c, T->keys, kv, (int) n);
                }
            }
        } else if (kv[0].kind == LOFT_KV_TEXT) {
            r = loft_keyed_entry_text(cx, loft_crt_types, (uint16_t) elem, c, T->keys, T->nk, kv[0].s);
        } else {
            int64_t ks[4];
            for (int i = 0; i < n; i++) ks[i] = kv[i].i;
            r = loft_keyed_entry_ints(cx, loft_crt_types, (uint16_t) elem, c, T->keys, T->nk, ks);
        }
        if (loft_crt_is_keyed_verify() && r.rec != 0) {
            loft_ref found = loft_h_find(cx, c, T->keys, kv, (int) n);
            if (found.rec != r.rec || found.pos != r.pos) {
                loft_panic(cx, loft_lit(cx, "LOFT_KEYED_VERIFY: keyed_entry disagrees with general lookup", 60),
                           loft_lit(cx, "crt.c", 5), 0);
            }
        }
    }
    loft_crt_key_free(owned, n, ok);
    loft_crt_put_ref(cx, out, no, r);
    LOFT_CRT_END(cx);
    return 0;
}

/* OpNewRecord in a hash: an entry of `size` bytes of its table, into `out`. */
int64_t loft_crt_hash_entry(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                            int64_t size, int64_t linked) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no,
                     loft_hash_entry(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size, (int) linked));
    return 0;
}

/* OpFinishRecord in a hash of type `tp`: the record goes to its key's place, an equal key's
 * element replaced and released by the element type `elem`'s row. */
void loft_crt_hash_insert(int64_t store, int64_t rec, int64_t pos, int64_t r_store, int64_t r_rec,
                          int64_t r_pos, int64_t elem, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_keyed(cx, tp) || !loft_crt_keyed(cx, elem)) { LOFT_CRT_END(cx); return; }
    loft_ref c = loft_crt_ref(cx, store, rec, pos);
    loft_ref rec_ref = loft_crt_ref(cx, r_store, r_rec, r_pos);
    const loft_tdesc *T = &loft_crt_types[tp];
    (void) loft_hash_insert(cx, loft_crt_types, (uint16_t) elem, c, rec_ref, T->keys, T->nk, 0);
    if (loft_crt_is_keyed_verify() && cx->h_filed.rec != 0 && T->nk >= 1 && T->nk <= 8) {
        loft_kv vk[8];
        loft_ref filed = cx->h_filed;
        for (int i = 0; i < T->nk; i++)
            vk[i] = loft_key_get(cx, loft_store_of(cx, filed), filed.rec, filed.pos, &T->keys[i]);
        loft_ref found = loft_h_find(cx, c, T->keys, vk, T->nk);
        if (found.rec != filed.rec || found.pos != filed.pos) {
            loft_panic(cx, loft_lit(cx, "LOFT_KEYED_VERIFY: hash_insert filed record disagrees with general lookup", 73),
                       loft_lit(cx, "crt.c", 5), 0);
        }
    }
    LOFT_CRT_END(cx);
}

/* OpHashRemove on a hash of type `tp` (element type `elem`): the entry unlinked from its key, and
 * released unless `view` (`CLEAR_KEYED_VIEW`: a linked group's view member only unlinks). */
void loft_crt_hash_remove(int64_t store, int64_t rec, int64_t pos, int64_t r_store, int64_t r_rec,
                          int64_t r_pos, int64_t elem, int64_t tp, int64_t view) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_keyed(cx, tp) || !loft_crt_keyed(cx, elem)) { LOFT_CRT_END(cx); return; }
    loft_hash_remove(cx, loft_crt_types, (uint16_t) elem, loft_crt_ref(cx, store, rec, pos),
                     loft_crt_ref(cx, r_store, r_rec, r_pos), loft_crt_types[tp].keys,
                     loft_crt_types[tp].nk, (int) view);
    LOFT_CRT_END(cx);
}

/* OpSetKeyed (`c[k…] = v`, `Stores::set_keyed`) on a hash of type `tp`: a copy of `v` filed under
 * the top `n` key parts, which are popped; `free_source` releases `v`'s store after. */
void loft_crt_set_keyed(int64_t store, int64_t rec, int64_t pos, int64_t v_store, int64_t v_rec,
                        int64_t v_pos, int64_t elem, int64_t tp, int64_t n, int64_t free_source,
                        int64_t kind) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    /* `kind` as the lowering numbers it: 0 a hash, 1 a sorted, 2 an ordered, 3 an index, 4 a
     * spatial index, 5 a trie. */
    int k = kind == 1 ? LOFT_KEYED_SORTED : kind == 2 ? LOFT_KEYED_ORDERED : kind == 3 ? LOFT_KEYED_INDEX
          : kind == 4 ? LOFT_KEYED_SPATIAL : kind == 5 ? LOFT_KEYED_TRIE : LOFT_KEYED_HASH;
    if (loft_crt_keyed(cx, tp) && loft_crt_keyed(cx, elem) && n >= 0 && n <= loft_crt_nkv)
        loft_set_keyed(cx, loft_crt_types, (uint16_t) elem, loft_crt_ref(cx, store, rec, pos),
                       loft_crt_ref(cx, v_store, v_rec, v_pos), k, loft_crt_types[tp].keys,
                       loft_crt_types[tp].nk, &loft_crt_kv[loft_crt_nkv - n], (int) n,
                       (int) free_source, 0);
    loft_crt_key_pop(cx, n);
    LOFT_CRT_END(cx);
}

/* OpSizeHash (`hash::table_bytes`): the bytes of a hash's bucket table, holes included. */
int64_t loft_crt_hash_bytes(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    return loft_hash_table_bytes(cx, loft_crt_ref(cx, store, rec, pos));
}

/* OpLengthHash. */
int64_t loft_crt_hash_len(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    return loft_hash_len(cx, loft_crt_ref(cx, store, rec, pos));
}

/* ── Walking a hash (@PLN91 S3, the fourth slice continued): the snapshot `for c in h` steps
 * over, two records claimed in the hash's own store (loft_hash.h). ── */

/* n_hash_sorted: the snapshot of a hash of type `tp`, its elements in key order, into `out`;
 * n_hash_unsorted (`unordered`): in slot order, or key order where the table holds store
 * records (`@FR-Col-Unordered`), so it is handed the keys too. */
int64_t loft_crt_hash_sorted(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                             int64_t tp, int64_t unordered) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = loft_ref_null(cx);
    int keyed = loft_crt_keyed(cx, tp);
    if (unordered)
        r = loft_hash_unsorted(cx, loft_crt_ref(cx, store, rec, pos), keyed ? loft_crt_types[tp].keys : 0,
                               keyed ? loft_crt_types[tp].nk : 0);
    else if (keyed)
        r = loft_hash_sorted(cx, loft_crt_ref(cx, store, rec, pos), loft_crt_types[tp].keys,
                             loft_crt_types[tp].nk);
    loft_crt_put_ref(cx, out, no, r);
    return 0;
}

/* `hash::records_sorted`: the hash's entries in key order, as `OpFormatDatabase` walks them —
 * held in the runtime's own memory, so the walk claims nothing in the store.  Writes up to
 * `no / 3` references into `out` and answers how many entries there are. */
int64_t loft_crt_hash_refs(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                           int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_keyed(cx, tp)) return 0;
    uint32_t n = 0;
    loft_ref *refs = loft_hash_refs(cx, loft_crt_ref(cx, store, rec, pos), loft_crt_types[tp].keys,
                                    loft_crt_types[tp].nk, 0, &n);
    for (uint32_t i = 0; i < n && 3 * (int64_t) i + 2 < no; i++) {
        out[3 * i] = refs[i].store_nr;
        out[3 * i + 1] = refs[i].rec;
        out[3 * i + 2] = refs[i].pos;
    }
    free(refs);
    return n;
}

/* OpIterate over a snapshot: the walk's state. */
int64_t loft_crt_scratch_iterate(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    return loft_scratch_iterate(cx, loft_crt_ref(cx, store, rec, pos));
}

/* OpStep over a snapshot: the next element into `out[0..3]`, the state it leaves into `out[3]`. */
int64_t loft_crt_scratch_step(int64_t *out, int64_t no, int64_t state, int64_t store, int64_t rec,
                              int64_t pos, int64_t reverse) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = loft_scratch_step(cx, &state, loft_crt_ref(cx, store, rec, pos), (int) reverse);
    loft_crt_put_ref(cx, out, no, r);
    if (no >= 4) out[3] = state;
    return 0;
}

/* OpFreeScratch. */
void loft_crt_free_scratch(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    loft_free_scratch(cx, loft_crt_ref(cx, store, rec, pos));
}

/* OpAppendVector (@PLN91 S3): the elements of `o` appended to `v` as copies of type `tp`, their
 * claims copied by the loaded table. */
void loft_crt_vec_add(int64_t tp, int64_t store, int64_t rec, int64_t pos, int64_t o_store,
                      int64_t o_rec, int64_t o_pos) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_keyed(cx, tp)) return;
    /* A linked element type is an array of record ids: each record copied into a record of its
     * own (`loft_vec_add_array`). */
    if (loft_crt_types[tp].linked)
        loft_vec_add_array(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos),
                           loft_crt_ref(cx, o_store, o_rec, o_pos));
    else
        loft_vec_add(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos),
                     loft_crt_ref(cx, o_store, o_rec, o_pos));
}

/* ── Rendering a value (@PLN91 S3, `OpFormatDatabase`): the interpreter walks the schema in loft
 * as the C generator's `loft_show{tp}` does, and every value read from the store is the
 * runtime's own `loft_show_*` helper, chosen here by `kind`: the base types by their type
 * number (0–6), then 7 a byte, 8 a short, 9 a raw short, 10 a 4-byte and 11 a raw 4-byte
 * integer, 12 a stored reference, 13 a child record.  Rendered into a scratch text, copied out. */
static loft_text loft_crt_show_buf = { 0, 0, 0 };

int64_t loft_crt_show_leaf(char *out, int64_t cap, int64_t kind, int64_t store, int64_t rec,
                           int64_t pos, int64_t fmt, int64_t min, int64_t nullable) {
    loft_cx *cx = &loft_main_cx;
    loft_text *s = &loft_crt_show_buf;
    s->len = 0;
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    int f = (int) fmt, n = (int) nullable;
    switch (kind) {
    case 0: case 1: loft_show_long(cx, s, r, f, 0); break;
    case 2: loft_show_single(cx, s, r, f, 0); break;
    case 3: loft_show_float(cx, s, r, f, 0); break;
    case 4: loft_show_bool(cx, s, r, f, 0); break;
    case 5: loft_show_text(cx, s, r, f, 0); break;
    case 6: loft_show_char(cx, s, r, f, 0); break;
    case 7: loft_show_byte(cx, s, r, min, n); break;
    case 8: loft_show_short(cx, s, r, min, n); break;
    case 9: loft_show_short_raw(cx, s, r, min, n); break;
    case 10: loft_show_int4(cx, s, r, n); break;
    case 11: loft_show_int_raw(cx, s, r, n); break;
    case 12: loft_show_dbref(cx, s, r); break;
    case 13: loft_show_child(cx, s, r); break;
    default: return 0;
    }
    int64_t len = (int64_t) s->len;
    if (len <= cap && len > 0) memcpy(out, s->p, (size_t) len);
    return len;
}

/* loft_vec_absent: a collection field that holds none. */
int64_t loft_crt_vec_absent(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    return loft_vec_absent(cx, loft_crt_ref(cx, store, rec, pos));
}

/* OpSliceVector / OpSliceView (Stores::vector_slice / vector_slice_view): `v = src[lo..hi]`
 * of scalar elements `size` bytes wide, the bounds clamped; `view` serves a foreign source's
 * bytes in place where the runtime can. */
void loft_crt_vec_slice(int64_t v_store, int64_t v_rec, int64_t v_pos, int64_t o_store, int64_t o_rec,
                        int64_t o_pos, int64_t lo, int64_t hi, int64_t size, int64_t view) {
    loft_cx *cx = &loft_main_cx;
    loft_ref v = loft_crt_ref(cx, v_store, v_rec, v_pos), o = loft_crt_ref(cx, o_store, o_rec, o_pos);
    if (view) loft_vec_slice_view(cx, v, o, lo, hi, (uint32_t) size);
    else loft_vec_slice(cx, v, o, lo, hi, (uint32_t) size);
}

/* OpAppendCopy (State::append_copy): `[x; n]` — the vector's last element repeated until it
 * holds `count`, of element type `ctp`; `count` <= 0 leaves it empty. */
void loft_crt_vec_append_copy(int64_t store, int64_t rec, int64_t pos, int64_t ctp, int64_t count) {
    loft_cx *cx = &loft_main_cx;
    loft_vec_append_copy(cx, loft_crt_types, (uint16_t) ctp, loft_crt_ref(cx, store, rec, pos), count);
}

/* OpKeepVectorRange (`Stores::keep_vector_range`): only the elements `lo..hi` kept, what the
 * dropped ones own released through the type table; `size` 0 for a linked element. */
void loft_crt_vec_keep(int64_t store, int64_t rec, int64_t pos, int64_t tp, int64_t size, int64_t lo,
                       int64_t hi) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (tp < 0) {
        loft_vec_keep_range(cx, loft_crt_ref(cx, store, rec, pos), lo, hi, (uint32_t) size);
    } else {
        loft_keep_vector_range(cx, (const loft_tdesc *) loft_crt_types, (uint16_t) tp,
                               loft_crt_ref(cx, store, rec, pos), (uint32_t) size, lo, hi);
    }
    LOFT_CRT_END(cx);
}

/* OpAppendTextBytes: the bytes `lo..hi` of a text appended to a byte vector. */
void loft_crt_append_text_bytes(int64_t store, int64_t rec, int64_t pos, const char *val,
                                int64_t bytes, int64_t lo, int64_t hi) {
    loft_cx *cx = &loft_main_cx;
    loft_append_text_bytes(cx, loft_crt_ref(cx, store, rec, pos), loft_crt_str(cx, val, bytes), lo, hi);
}

/* text_from_byte_range (`Stores::text_from_bytes_range`): the bytes [lo, hi) of a vector<u8> as a
 * text, copied into `out` when it fits; answers the length in bytes. */
int64_t loft_crt_text_from_byte_range(char *out, int64_t cap, int64_t store, int64_t rec,
                                      int64_t pos, int64_t lo, int64_t hi) {
    loft_cx *cx = &loft_main_cx;
    loft_text t = loft_text_from_byte_range(cx, loft_crt_ref(cx, store, rec, pos), lo, hi);
    int64_t len = (int64_t) t.len;
    if (len <= cap && len > 0) memcpy(out, t.p, (size_t) len);
    loft_text_free(cx, &t);
    return len;
}

/* OpReverseVector: the elements of `size` bytes reversed in place. */
void loft_crt_vec_reverse(int64_t store, int64_t rec, int64_t pos, int64_t size) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_vec_reverse(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size);
    LOFT_CRT_END(cx);
}

/* OpReserveVector (`vector::reserve_vector`): room for `count` elements of `size` bytes. */
void loft_crt_vec_reserve(int64_t store, int64_t rec, int64_t pos, int64_t count, int64_t size) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_vec_reserve(cx, loft_crt_ref(cx, store, rec, pos), count, (uint32_t) size);
    LOFT_CRT_END(cx);
}

/* OpReserveHash (`Stores::reserve_hash`): a hash of type `tp` sized for `count` entries. */
void loft_crt_hash_reserve(int64_t store, int64_t rec, int64_t pos, int64_t tp, int64_t count) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_keyed(cx, tp)) { LOFT_CRT_END(cx); return; }
    loft_hash_reserve(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos), count);
    LOFT_CRT_END(cx);
}

/* OpPrependVector (`Stores::prepend_vector`): `o`'s elements put in front of `v`'s, copied by the
 * element type `tp`'s table entry; answers whether anything was prepended. */
int64_t loft_crt_vec_prepend(int64_t store, int64_t rec, int64_t pos, int64_t o_store, int64_t o_rec,
                             int64_t o_pos, int64_t tp, int64_t linked) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    if (!loft_crt_keyed(cx, tp)) { LOFT_CRT_END(cx); return 0; }
    int64_t r = loft_vec_prepend(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, store, rec, pos),
                                 loft_crt_ref(cx, o_store, o_rec, o_pos), (int) linked);
    LOFT_CRT_END(cx);
    return r;
}

/* OpSetDbRef (`Stores::set_db_ref`): a reference written into the twelve bytes at `fld`, the record
 * it names marked referenced, so removing it leaves a tombstone. */
void loft_crt_set_dbref(int64_t store, int64_t rec, int64_t pos, int64_t fld, int64_t r_store,
                        int64_t r_rec, int64_t r_pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_set_dbref(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld, loft_crt_ref(cx, r_store, r_rec, r_pos));
    LOFT_CRT_END(cx);
}

/* OpGetDbRef: the reference stored at `fld`, into `out`; a removed record reads null. */
int64_t loft_crt_get_dbref(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                           int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_get_dbref(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) fld));
    return 0;
}

/* OpNewRecord in an array (a vector of linked records): a record of `size` bytes of its own in
 * the collection's store (`loft_entry_new`), into `out`. */
int64_t loft_crt_entry_new(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                           int64_t size) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_crt_put_ref(cx, out, no, loft_entry_new(cx, loft_crt_ref(cx, store, rec, pos), (uint32_t) size));
    LOFT_CRT_END(cx);
    return 0;
}

/* OpFinishRecord in an array: the record's number joins the end. */
void loft_crt_array_append(int64_t store, int64_t rec, int64_t pos, int64_t r_store, int64_t r_rec,
                           int64_t r_pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_array_append(cx, loft_crt_ref(cx, store, rec, pos), loft_crt_ref(cx, r_store, r_rec, r_pos));
    LOFT_CRT_END(cx);
}

/* OpVectorRef / OpVectorRefNullable on an array: the record its slot `idx` names, into `out`; the
 * null reference past either end. */
int64_t loft_crt_array_get(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                           int64_t idx, int64_t is_null) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, is_null ? loft_ref_null_reported(cx) : loft_array_get(cx, loft_crt_ref(cx, store, rec, pos), idx));
    return 0;
}

/* OpRemoveVector (`Stores::remove_vector_at`): the element at `index` of element type `tp` taken
 * out, as the C generator picks the routine — `mode` 2 a linked element (its slot unlinked, its
 * record released), 1 an element owning heap (released first), 0 a plain one of `size` bytes.
 * Answers whether an element was removed. */
int64_t loft_crt_vec_remove(int64_t store, int64_t rec, int64_t pos, int64_t tp, int64_t size,
                            int64_t mode, int64_t index) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref v = loft_crt_ref(cx, store, rec, pos);
    const loft_tdesc *T = (const loft_tdesc *) loft_crt_types;
    int64_t r;
    if (mode == 2) r = loft_vec_remove_linked(cx, T, (uint16_t) tp, v, index);
    else if (mode == 1) r = loft_vec_remove_at(cx, T, (uint16_t) tp, v, index);
    else r = loft_vec_remove(cx, v, (uint32_t) size, index);
    LOFT_CRT_END(cx);
    return r;
}

/* The interpreted program starts: the trace's `M` line, as the Rust interpreter writes it when
 * it enters the program (`State::execute_argv_shared`). */
void loft_crt_trace_mark(void) {
    loft_cx *cx = &loft_main_cx;
    LOFT_TRACE("M\n");
}

/* ── Files (@PLN91 S6): the interpreted program's File records, through the runtime's own file
 * routines.  A relative path resolves against `LOFT_SOURCE_DIR`, which the driver hands the run,
 * as a C program anchors (`loft_set_anchor`) — or against the working directory, for a program
 * that declared `#cwd`. */
void loft_crt_fs_anchor(int64_t program_relative) {
    loft_cx *cx = &loft_main_cx;
    loft_set_anchor(cx, (int) program_relative);
}

static char loft_crt_saved_cwd[4096];
static int loft_crt_has_saved_cwd = 0;
static char loft_crt_anchor_buf[4096];

void loft_crt_enter_source_dir(const char *dir, int64_t dir_len, int64_t program_relative) {
    {
        loft_cx *cx = &loft_main_cx;
        const char *ml = getenv("LOFT_CRT_MEMORY_LIMIT");
        int ok = 0;
        if (ml) {
            loft_heap_limit = loft_heap_parse_limit(cx, ml, &ok);
            if (!ok) loft_heap_limit = 0;
        } else {
            loft_heap_read_limit(cx);
        }
    }
#if defined(LOFT_POSIX)
    if (getcwd(loft_crt_saved_cwd, sizeof loft_crt_saved_cwd)) loft_crt_has_saved_cwd = 1;
    else loft_crt_has_saved_cwd = 0;
#elif defined(_WIN32)
    if (_getcwd(loft_crt_saved_cwd, (int) sizeof loft_crt_saved_cwd)) loft_crt_has_saved_cwd = 1;
    else loft_crt_has_saved_cwd = 0;
#endif
    size_t n = dir && dir_len > 0 ? (size_t) dir_len : 0;
    if (n >= sizeof loft_crt_anchor_buf) n = sizeof loft_crt_anchor_buf - 1;
    if (n > 0) memcpy(loft_crt_anchor_buf, dir, n);
    while (n > 1 && (loft_crt_anchor_buf[n - 1] == '/' || loft_crt_anchor_buf[n - 1] == '\\')) n--;
    loft_crt_anchor_buf[n] = 0;
    loft_anchor = loft_crt_anchor_buf;
    loft_program_relative = (int) program_relative;
    const char *env = getenv("LOFT_PATHS");
    if (env) loft_program_relative = (env[0] == 'p' || env[0] == 'P');
    {
        loft_cx *cx = &loft_main_cx;
        cx->h_policy_read = 1;
        cx->h_untagged = getenv("LOFT_NO_HASH_TAG") != 0;
        cx->h_no_inline = cx->h_untagged || getenv("LOFT_NO_HASH_INLINE") != 0;
        cx->h_no_narrow = getenv("LOFT_NO_HASH_NARROW") != 0;
        cx->h_trace = getenv("LOFT_CRT_TRACE_HASH_LAYOUT") != 0;
        LOFT_PUB_SET(loft_fs_loft_swap_in_traced, getenv("LOFT_CRT_TRACE_STORE_SWAP") != 0 ? 1 : 0);
    }
#if defined(LOFT_POSIX)
    if (loft_program_relative && *loft_anchor && chdir(loft_anchor) != 0) {}
#elif defined(_WIN32)
    if (loft_program_relative && *loft_anchor && _chdir(loft_anchor) != 0) {}
#endif
}

void loft_crt_leave_source_dir(void) {
    {
        loft_cx *cx = &loft_main_cx;
        cx->h_trace = 0;
        LOFT_PUB_SET(loft_fs_loft_swap_in_traced, 0);
    }
#if defined(LOFT_POSIX)
    if (loft_crt_has_saved_cwd && chdir(loft_crt_saved_cwd) != 0) {}
#elif defined(_WIN32)
    if (loft_crt_has_saved_cwd && _chdir(loft_crt_saved_cwd) != 0) {}
#endif
    loft_crt_has_saved_cwd = 0;
    loft_program_relative = 0;
    loft_anchor = "";
}

/* OpGetFile: what the File's path names. */
int64_t loft_crt_get_file(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    return loft_get_file(cx, loft_crt_ref(cx, store, rec, pos));
}

/* OpGetFileText: the whole file into the text local at byte `at` of the stack store. */
void loft_crt_file_text(int64_t store, int64_t rec, int64_t pos, int64_t stk, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, stk, at);
    LOFT_CRT_TT_MUT(stk, at, t, loft_get_file_text(cx, loft_crt_ref(cx, store, rec, pos), t));
}

/* `write_bytes(path, bytes)`: the file is the store vector's bytes. */
int64_t loft_crt_write_bytes(const char *path, int64_t bytes, int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    return loft_write_bytes(cx, loft_crt_str(cx, path, bytes), loft_crt_ref(cx, store, rec, pos));
}

/* Is a write or read through this File little-endian? */
int64_t loft_crt_file_le(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    return loft_file_le(cx, loft_crt_ref(cx, store, rec, pos));
}

/* A value's binary form (`Stores::read_data`) is gathered here, piece by piece as the loft side
 * walks its type, then written at the File's next position in one `loft_write_file`. */
static loft_text loft_crt_wbuf = { 0, 0, 0 };

/* `w` raw bytes at a place, in the File's byte order. */
void loft_crt_ser_at(int64_t store, int64_t rec, int64_t pos, int64_t w, int64_t le) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    uint64_t v = 0;
    memcpy(&v, loft_at(cx, loft_store_of(cx, r), r.rec, r.pos), (size_t) w);
    loft_put(cx, &loft_crt_wbuf, v, (int) w, (int) le);
}

/* An integer's low `w` bytes, in the File's byte order. */
void loft_crt_ser_int(int64_t v, int64_t w, int64_t le) {
    loft_cx *cx = &loft_main_cx;
    loft_put(cx, &loft_crt_wbuf, (uint64_t) v, (int) w, (int) le);
}

/* A text field's bytes. */
void loft_crt_ser_text(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    loft_text_append(cx, &loft_crt_wbuf, loft_get_text(cx, loft_crt_ref(cx, store, rec, pos), 0));
}

/* A text local's bytes (the local at byte `at` of the stack store). */
void loft_crt_ser_slot_text(int64_t stk, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_text_append(cx, &loft_crt_wbuf, loft_view(cx, (loft_text *) loft_crt_slot_at(cx, stk, at)));
}

/* The run image's runner (step 3): a text reached through a reference rather than a frame byte. */
void loft_crt_ser_ref_text(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    if (t) loft_text_append(cx, &loft_crt_wbuf, loft_view(cx, t));
}

/* OpWriteFile: the gathered bytes at the File's next position; the buffer emptied. */
void loft_crt_ser_write(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    loft_write_file(cx, loft_crt_ref(cx, store, rec, pos), &loft_crt_wbuf);
    loft_crt_wbuf.len = 0;
}

/* OpReadFile: up to `n` bytes from the File's next position, kept here while the loft side
 * decodes them into the value (`Stores::write_data`); how many came, -1 when it cannot read. */
static uint8_t *loft_crt_rbuf = 0;
static int64_t loft_crt_rlen = 0;

int64_t loft_crt_read_file(int64_t store, int64_t rec, int64_t pos, int64_t n, int64_t text, int64_t width) {
    loft_cx *cx = &loft_main_cx;
    free(loft_crt_rbuf);
    loft_crt_rbuf = 0;
    loft_crt_rlen = loft_read_file(cx, loft_crt_ref(cx, store, rec, pos), n, (int) text, width, &loft_crt_rbuf);
    return loft_crt_rlen;
}

/* The read bytes as the text local at byte `at` of the stack store. */
void loft_crt_de_slot_text(int64_t stk, int64_t at) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_crt_slot_at(cx, stk, at);
    LOFT_CRT_TT_MUT(stk, at, t,
                    loft_text_set(cx, t, loft_lit(cx, (const char *) loft_crt_rbuf, (size_t) (loft_crt_rlen < 0 ? 0 : loft_crt_rlen))));
}

void loft_crt_de_ref_text(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    if (t) LOFT_CRT_TT_MUT(s, r == LOFT_ST_PRIMARY ? p - 8 : -1, t,
                           loft_text_set(cx, t, loft_lit(cx, (const char *) loft_crt_rbuf, (size_t) (loft_crt_rlen < 0 ? 0 : loft_crt_rlen))));
}

/* `OpGetFileText`: the file's text into the text the reference `(ts, tr, tp)` names. */
void loft_crt_file_text_ref(int64_t store, int64_t rec, int64_t pos, int64_t ts, int64_t tr, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, ts, tr, tp), 0);
    if (t) LOFT_CRT_TT_MUT(ts, tr == LOFT_ST_PRIMARY ? tp - 8 : -1, t,
                           loft_get_file_text(cx, loft_crt_ref(cx, store, rec, pos), t));
}

/* The read bytes `off..off+n` as a text field. */
void loft_crt_de_text(int64_t store, int64_t rec, int64_t pos, int64_t off, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_set_text(cx, loft_crt_ref(cx, store, rec, pos), 0, loft_lit(cx, (const char *) loft_crt_rbuf + off, (size_t) n));
}

/* The `w` read bytes at `off`, in the File's byte order, raw at a place. */
void loft_crt_de_at(int64_t store, int64_t rec, int64_t pos, int64_t off, int64_t w, int64_t le) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    uint64_t v = loft_take(cx, loft_crt_rbuf + off, (int) w, (int) le);
    memcpy(loft_at(cx, loft_store_of(cx, r), r.rec, r.pos), &v, (size_t) w);
}

/* The `w` read bytes at `off` as an integer, sign-extended from `w` bytes when `sgn`. */
int64_t loft_crt_de_int(int64_t off, int64_t w, int64_t sgn, int64_t le) {
    loft_cx *cx = &loft_main_cx;
    return loft_fcur_decode(cx, loft_crt_rbuf + off, (int) w, (int) sgn, (int) le);
}

/* OpDelete, OpMoveFile, OpMkdir, OpMkdirAll, OpRmdir, by `which` (0–4): the runtime's own, each
 * answering its FileResult code. */
int64_t loft_crt_fs_op(int64_t which, const char *a, int64_t an, const char *b, int64_t bn) {
    loft_cx *cx = &loft_main_cx;
    loft_str x = loft_crt_str(cx, a, an);
    switch (which) {
    case 0: return loft_fs_delete(cx, x);
    case 1: return loft_fs_move(cx, x, loft_crt_str(cx, b, bn));
    case 2: return loft_fs_mkdir(cx, x, 0);
    case 3: return loft_fs_mkdir(cx, x, 1);
    case 4: return loft_fs_rmdir(cx, x);
    default: return LOFT_FS_OTHER;
    }
}

/* OpSizeFile, OpSeekFile, OpTruncateFile, OpSyncFile, by `which` (0–3), on a File record. */
int64_t loft_crt_file_op(int64_t which, int64_t store, int64_t rec, int64_t pos, int64_t arg) {
    loft_cx *cx = &loft_main_cx;
    loft_ref f = loft_crt_ref(cx, store, rec, pos);
    switch (which) {
    case 0: return loft_size_file(cx, f);
    case 1: loft_seek_file(cx, f, arg); return 0;
    case 2: return loft_truncate_file(cx, f, arg);
    case 3: return loft_sync_file(cx, f);
    default: return 0;
    }
}

/* `read_bytes(path)`: the whole file as a byte vector in a store of its own, into `out`; the null
 * reference for a missing or unreadable file. */
int64_t loft_crt_read_bytes(int64_t *out, int64_t no, const char *path, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_read_bytes(cx, loft_crt_str(cx, path, bytes)));
    return 0;
}

/* `File.content()` as the compiled `t_4File_content` answers it, for a compiled body that calls it
 * (`t_4File_lines`): null for a missing path or a directory, else the file's text through
 * `loft_get_file_text` — null when a file with bytes gave none (they are not text).  The length,
 * or -1 for null; nothing is written when it exceeds `cap`. */
int64_t loft_crt_file_content(char *out, int64_t cap, int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    loft_ref f = loft_crt_ref(cx, store, rec, pos);
    uint8_t format = loft_file_format(cx, f);
    if (format == 5 || format == 4) return -1;
    loft_text t = { 0, 0, 0 };
    loft_get_file_text(cx, f, &t);
    int64_t size = loft_file_long(cx, f, 0);
    if (t.len == 0 && size != LOFT_NULL && size > 0) {
        loft_text_free(cx, &t);
        return -1;
    }
    return loft_crt_out(cx, &t, out, cap);
}

/* `write_text_raw(file, v)`: `v` at the File's position, through the runtime's own. */
int64_t loft_crt_write_text_raw(int64_t store, int64_t rec, int64_t pos, const char *v, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    return loft_write_text_raw(cx, loft_crt_ref(cx, store, rec, pos), loft_crt_str(cx, v, bytes));
}

/* `list_dir(path)`: the entries' names in a store of their own, into `out`; the null reference for
 * a path that is not a readable directory. */
int64_t loft_crt_list_dir(int64_t *out, int64_t no, const char *path, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_list_dir(cx, loft_crt_str(cx, path, bytes)));
    return 0;
}

/* `file_map(path)` (`Stores::fs_file_map`): the file's bytes as a read-only vector, null where
 * it cannot be mapped; its reference in `out`. */
int64_t loft_crt_file_map(int64_t *out, int64_t no, const char *path, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_file_map(cx, loft_crt_str(cx, path, bytes)));
    return 0;
}

/* The store natives by `which`: 2 `get_store_lock`, 3 `set_store_lock` (`arg` the lock),
 * 4 `store_reclaim` — the runtime's own. */
int64_t loft_crt_store_native(int64_t which, int64_t store, int64_t rec, int64_t pos, int64_t arg) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    int64_t ans = 0;
    switch (which) {
    case 2: ans = loft_get_store_lock(cx, r); break;
    case 3: loft_set_store_lock(cx, r, (uint8_t) arg); break;
    case 4: ans = loft_store_reclaim(cx, r); break;
    default: break;
    }
    LOFT_CRT_END(cx);
    return ans;
}

void loft_crt_clear_args(void) {
    if (loft_crt_argv_owned) {
        for (int i = 1; i < loft_argc; i++) free(loft_argv[i]);
        loft_argc = 1;
        return;
    }
    const char *prog = (loft_argc > 0 && loft_argv && loft_argv[0]) ? loft_argv[0] : "";
    size_t plen = strlen(prog);
    char **owned = (char **) malloc(sizeof(char *));
    char *copy = (char *) malloc(plen + 1);
    if (!owned || !copy) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(copy, prog, plen + 1);
    owned[0] = copy;
    loft_argv = owned;
    loft_argc = 1;
    loft_crt_argv_owned = 1;
}

/* The interpreted program's command line, one argument at a time after its name (the image):
 * what `arguments()` answers. */
void loft_crt_add_arg(const char *v, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    (void) cx;
    if (!loft_crt_argv_owned) loft_crt_clear_args();
    char **grown = (char **) realloc(loft_argv, sizeof(char *) * (size_t) (loft_argc + 1));
    char *copy = (char *) malloc((size_t) bytes + 1);
    if (!grown || !copy) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(copy, v, (size_t) bytes);
    copy[bytes] = 0;
    loft_argv = grown;
    loft_argv[loft_argc++] = copy;
}

/* `arguments()`: the program's arguments in a store of their own, into `out`. */
/* `panic(message, file, line)` reported at the PROGRAM's place: the runtime's own `loft_panic`
 * (a loft call to `panic` gets the caller's place injected by the compiler). */
void loft_crt_panic(const char *msg, int64_t mlen, const char *file, int64_t flen, int64_t line) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_panic(cx, loft_crt_str(cx, msg, mlen), loft_crt_str(cx, file, flen), line);
    LOFT_CRT_END(cx);
}

void loft_crt_assert(int64_t test, const char *msg, int64_t mlen, const char *file, int64_t flen, int64_t line) {
    loft_cx *cx = &loft_main_cx;
    if (loft_crt_asserts_told < 0) {
        const char *to = getenv("LOFT_TRACE_ASSERTS");
        loft_crt_asserts_told = to && *to;
    }
    if (test == 1 && !loft_crt_asserts_told) return;
    LOFT_CRT_TRY_VOID(cx);
    loft_assert(cx, (uint8_t) test, loft_crt_str(cx, msg, mlen), loft_crt_str(cx, file, flen), line);
    LOFT_CRT_END(cx);
}

static void loft_crt_show_chain(void) {
    if (loft_crt_chain) fwrite(loft_crt_chain, 1, (size_t) loft_crt_chain_len, stderr);
}

void loft_crt_fault_chain(const char *lines, int64_t len) {
    free(loft_crt_chain);
    loft_crt_chain = len > 0 ? (char *) malloc((size_t) len) : 0;
    loft_crt_chain_len = loft_crt_chain ? (uint64_t) len : 0;
    if (loft_crt_chain) memcpy(loft_crt_chain, lines, (size_t) len);
}

void loft_crt_exit(int64_t code) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_exit(cx, code);
    LOFT_CRT_END(cx);
}

/* `env_variables()`: the environment as `EnvVariable` records of `size` bytes, the C runtime's
 * own (`loft_env_variables`), into `out`. */
int64_t loft_crt_env_variables(int64_t *out, int64_t no, int64_t size) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_env_variables(cx, (uint32_t) size));
    return 0;
}

int64_t loft_crt_arguments(int64_t *out, int64_t no) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_arguments(cx));
    return 0;
}

/* The bundle's type names by number, for the reports that name a store's type. */
static const char **loft_crt_tnames = 0;
static uint32_t loft_crt_ntnames = 0;

void loft_crt_add_type_name(const char *v, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    const char **grown = (const char **) realloc((void *) loft_crt_tnames, sizeof(char *) * (loft_crt_ntnames + 1));
    char *copy = (char *) malloc((size_t) bytes + 1);
    if (!grown || !copy) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(copy, v, (size_t) bytes);
    copy[bytes] = 0;
    loft_crt_tnames = grown;
    loft_crt_tnames[loft_crt_ntnames++] = copy;
}

int64_t loft_crt_type_names(void) {
    loft_cx *cx = &loft_main_cx;
    return loft_crt_ntnames;
}

/* `store_memory()`: the runtime's own report over the interpreted program's stores. */
int64_t loft_crt_store_memory(char *out, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
    uint8_t *hidden = cx->nstores ? (uint8_t *) calloc(cx->nstores, 1) : NULL;
    if (hidden) {
        for (uint32_t i = 0; i < cx->nstores; i++) {
            if (cx->stores[i].live && cx->stores[i].pinned) {
                hidden[i] = 1;
                cx->stores[i].live = 0;
            }
        }
    }
    loft_text t = loft_store_memory(cx, loft_crt_tnames, loft_crt_ntnames);
    if (hidden) {
        for (uint32_t i = 0; i < cx->nstores; i++) {
            if (hidden[i]) cx->stores[i].live = 1;
        }
        free(hidden);
    }
    if (t.p && t.len > 0 && loft_crt_alloc_pc_cap > 0) {
        loft_text rw = { 0, 0, 0 };
        size_t pos = 0;
        while (pos < t.len) {
            const char *nl = (const char *) memchr(t.p + pos, '\n', t.len - pos);
            size_t end = nl ? (size_t) (nl - t.p) : t.len;
            const char *ln = t.p + pos;
            size_t lnsz = end - pos;
            uint32_t pc = 0;
            if (lnsz > 8 && ln[0] == ' ' && ln[1] == ' ' && ln[2] == '#'
                && memcmp(ln + lnsz - 5, " bc:0", 5) == 0) {
                char *ep = NULL;
                unsigned long sid = strtoul(ln + 3, &ep, 10);
                if (ep > ln + 3 && sid < loft_crt_alloc_pc_cap) pc = loft_crt_alloc_pc[sid];
            }
            if (pc != 0) {
                char tail[32];
                int tn = snprintf(tail, sizeof tail, " bc:%u", pc);
                loft_push(cx, &rw, ln, lnsz - 5);
                loft_push(cx, &rw, tail, (size_t) tn);
            } else {
                loft_push(cx, &rw, ln, lnsz);
            }
            if (nl) loft_push(cx, &rw, "\n", 1);
            pos = nl ? end + 1 : t.len;
        }
        loft_text_free(cx, &t);
        t = rw;
    }
    return loft_crt_out(cx, &t, out, cap);
}

/* ── S4: the keyed collections beyond a hash, by `kind` (1 a sorted, 2 an ordered, 3 an index),
 * each through the routine the C generator calls for that kind (`src/c/body/keyed.rs`), its keys
 * the loaded table's. */
static uint32_t loft_crt_size_of(loft_cx *cx, int64_t tp) {
    return loft_crt_keyed(cx, tp) ? loft_crt_types[tp].size : 0;
}

/* The paged load of one key for a bound collection: the runtime's own miss asks for it through a
 * function of the binding, and this one reads what the interpreter handed it ahead of the miss. */
static struct {
    int64_t sc, content, coll, kind;
    char *refusal; /* a copy, 0 for none: the caller's text is gone when the miss reads it */
} loft_crt_lazy_page;

static int64_t loft_crt_lazy_page_fetch(loft_cx *cx, loft_ref coll, loft_str path, const loft_kv *key, int n) {
    int spatial = loft_crt_lazy_page.kind == LOFT_PG_RADIX;
    if ((spatial ? n < 1 : n != 1) || loft_crt_lazy_page.sc < 0 || loft_crt_lazy_page.sc >= loft_crt_nsidecars || !LOFT_CRT_TP_OK(loft_crt_lazy_page.coll)) return 0;
    const char *why = loft_crt_lazy_page.refusal;
    const loft_tdesc *T = (const loft_tdesc *) loft_crt_types;
    int64_t content = loft_crt_lazy_page.content;
    /* A point is the box of that point alone. */
    if (spatial)
        return loft_pg_load_box_kv(cx, T, coll, path, &loft_crt_sidecars[loft_crt_lazy_page.sc], why, (uint16_t) (content < 0 ? 0 : content),
                                   T[loft_crt_lazy_page.coll].keys, T[loft_crt_lazy_page.coll].nk, key, n, key, n, -1, "spatial", 1);
    return loft_pg_load_keys(cx, T, coll, path, &loft_crt_sidecars[loft_crt_lazy_page.sc], why, (uint16_t) (content < 0 ? 0 : content),
                             T[loft_crt_lazy_page.coll].keys, T[loft_crt_lazy_page.coll].nk, (int) loft_crt_lazy_page.kind, key, 1);
}

/* What the next miss on an image reads with: its sidecar, why it is refused, and the collection's type. */
void loft_crt_lazy_page_with(int64_t sc, const char *refusal, int64_t rlen, int64_t content, int64_t coll, int64_t kind) {
    loft_crt_lazy_page.sc = sc;
    free(loft_crt_lazy_page.refusal);
    loft_crt_lazy_page.refusal = rlen > 0 ? (char *) loft_crt_cstr(&loft_main_cx, refusal, rlen) : 0;
    loft_crt_lazy_page.content = content;
    loft_crt_lazy_page.coll = coll;
    loft_crt_lazy_page.kind = kind;
}

/* The plan a binding's lookups are asked by, with the texts it names in one block of its own.  A
 * binding is kept as long as its program, and so is its plan. */
typedef struct { loft_sql_plan plan; int64_t tp; } loft_crt_lazy_plan;

static loft_crt_lazy_plan *loft_crt_lazy_next;

/* The plan for the next bind: `texts` holds the select, the filter, the range (empty for none), and
 * then per column its name and its field's type name, each ended by a newline; `fields` a pair per
 * column, its place in the record and its field's type. */
void loft_crt_lazy_plan_is(int64_t tp, int64_t nparams, int64_t range_nparams, int64_t kind, const char *texts, int64_t tlen,
                           const int64_t *fields, int64_t nfields) {
    loft_crt_lazy_next = 0;
    if (!LOFT_CRT_TP_OK(tp) || nfields < 2) return;
    int ncols = (int) (nfields / 2);
    char *own = (char *) malloc((size_t) tlen + 1);
    loft_crt_lazy_plan *made = (loft_crt_lazy_plan *) calloc(1, sizeof *made);
    loft_sql_col *cols = (loft_sql_col *) calloc((size_t) ncols, sizeof *cols);
    if (!own || !made || !cols) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(own, texts, (size_t) tlen);
    own[tlen] = 0;
    const char *parts[3] = { "", "", "" };
    char *at = own;
    for (int k = 0; k < 3 + 2 * ncols; k++) {
        char *end = strchr(at, '\n');
        if (!end) break;
        *end = 0;
        if (k < 3) parts[k] = at;
        else if ((k - 3) % 2 == 0) cols[(k - 3) / 2].column = at;
        else cols[(k - 3) / 2].type_name = at;
        at = end + 1;
    }
    for (int c = 0; c < ncols; c++) {
        cols[c].pos = (uint32_t) fields[2 * c];
        cols[c].content = (int) fields[2 * c + 1];
    }
    /* `loft_sq_schema` names the table as the query does. */
    char *from = strstr(own, " FROM "), *table = 0;
    if (from) {
        size_t n = strcspn(from + 6, " ");
        table = (char *) malloc(n + 1);
        if (!table) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(table, from + 6, n);
        table[n] = 0;
    }
    made->tp = tp;
    made->plan.select = parts[0];
    made->plan.table = table ? table : "";
    made->plan.filter = parts[1][0] ? parts[1] : 0;
    made->plan.range = parts[2][0] ? parts[2] : 0;
    made->plan.cols = cols;
    made->plan.ncols = ncols;
    made->plan.nparams = (int) nparams;
    made->plan.range_nparams = (int) range_nparams;
    made->plan.kind = (int) kind;
    loft_crt_lazy_next = made;
}

/* The type table may have moved since the bind (a program that was extended): the plan reads today's. */
static void loft_crt_lazy_fresh(loft_cx *cx, loft_lazy_bind *b) {
    loft_crt_lazy_plan *m = b ? (loft_crt_lazy_plan *) (uintptr_t) b->sql : 0;
    if (!m || !LOFT_CRT_TP_OK(m->tp)) return;
    const loft_tdesc *t = &loft_crt_types[m->tp];
    m->plan.types = (const loft_tdesc *) loft_crt_types;
    m->plan.elem = t->elem;
    m->plan.size = loft_crt_size_of(cx, t->elem);
    m->plan.keys = t->keys;
    m->plan.nk = t->nk;
}

/* `store_bind_lazy(coll, source)`: 1 when it was bound.  `why` says that an image cannot serve the
 * collection, "" when one can; the plan told last is this binding's. */
int64_t loft_crt_lazy_bind(int64_t s, int64_t r, int64_t p, const char *source, int64_t slen, const char *element, int64_t elen,
                           const char *why, int64_t wlen) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_lazy_plan *made = loft_crt_lazy_next;
    loft_crt_lazy_next = 0;
    loft_ref coll = loft_crt_ref(cx, s, r, p);
    char *el = loft_log_dup(cx, element, (size_t) elen);
    if (made) made->plan.element = el;
    return loft_lazy_bind_coll(cx, coll, loft_crt_str(cx, source, slen), loft_crt_lazy_page_fetch, el,
                               wlen > 0 ? loft_crt_cstr(cx, why, wlen) : 0, made ? &made->plan : 0);
}

int64_t loft_crt_lazy_bound(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    return loft_lazy_bound(cx, loft_crt_ref(cx, s, r, p));
}

/* The source `coll` is bound to, into `out`; its length. */
int64_t loft_crt_lazy_source(int64_t s, int64_t r, int64_t p, char *out, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
    loft_lazy_bind *b = loft_lazy_binding(cx, loft_crt_ref(cx, s, r, p));
    int64_t n = b ? (int64_t) b->source.len : 0;
    if (n > 0 && n <= cap) memcpy(out, b->source.p, (size_t) n);
    return n;
}

/* A lookup on the bound `coll` missed the top `n` key parts: 1 when it is to be asked again, 0 when
 * the source has no such record or could not say, 2 when the program's own driver is to be run, which
 * wins over what is done here.  `driver`: the program has one for this element; `why` that its drivers
 * are refused. */
int64_t loft_crt_lazy_miss(int64_t s, int64_t r, int64_t p, int64_t n, int64_t driver, const char *why, int64_t wlen) {
    loft_cx *cx = &loft_main_cx;
    loft_ref coll = loft_crt_ref(cx, s, r, p);
    loft_lazy_bind *b = loft_lazy_binding(cx, coll);
    loft_kv kv[8];
    char *owned[8];
    int ok = n >= 0 && n <= 8 && n <= loft_crt_nkv;
    loft_crt_key_take(cx, kv, owned, n, ok);
    int64_t again = 0;
    if (b && ok) {
        loft_crt_lazy_fresh(cx, b);
        int db = loft_lazy_database(cx, loft_view(cx, &b->source));
        if (db && (driver || wlen > 0)) {
            if (!loft_lazy_changed(cx, b)) {
                if (wlen > 0) loft_lazy_refuse(cx, coll, loft_crt_str(cx, why, wlen));
                else again = 2;
            }
        } else again = loft_lazy_miss(cx, coll, kv, (int) n);
    }
    loft_crt_key_free(owned, n, ok);
    return again;
}

/* Whether a driver runs now; answers whether one did. */
int64_t loft_crt_lazy_driver(int64_t on) {
    int was = loft_crt_in_driver;
    loft_crt_in_driver = on != 0;
    return was;
}

void loft_crt_lazy_fail(int64_t s, int64_t r, int64_t p, const char *why, int64_t wlen) {
    loft_cx *cx = &loft_main_cx;
    loft_lazy_refuse(cx, loft_crt_ref(cx, s, r, p), loft_crt_str(cx, why, wlen));
}

/* The first reason a fetch for `coll` failed, into `out`; its length. */
int64_t loft_crt_lazy_error(int64_t s, int64_t r, int64_t p, char *out, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
    loft_str e = loft_lazy_error(cx, loft_crt_ref(cx, s, r, p));
    if (e.len > 0 && (int64_t) e.len <= cap) memcpy(out, e.p, e.len);
    return (int64_t) e.len;
}

int64_t loft_crt_lazy_faults(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    return loft_lazy_faults(cx, loft_crt_ref(cx, s, r, p));
}

int64_t loft_crt_lazy_clear(int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    return loft_lazy_clear(cx, loft_crt_ref(cx, s, r, p));
}

int64_t loft_crt_lazy_query(int64_t s, int64_t r, int64_t p, const char *cond, int64_t clen) {
    loft_cx *cx = &loft_main_cx;
    loft_ref coll = loft_crt_ref(cx, s, r, p);
    loft_crt_lazy_fresh(cx, loft_lazy_binding(cx, coll));
    return loft_lazy_query(cx, coll, loft_crt_str(cx, cond, clen));
}

int64_t loft_crt_lazy_range(int64_t s, int64_t r, int64_t p, int64_t lo, int64_t hi) {
    loft_cx *cx = &loft_main_cx;
    loft_ref coll = loft_crt_ref(cx, s, r, p);
    loft_crt_lazy_fresh(cx, loft_lazy_binding(cx, coll));
    return loft_lazy_range(cx, coll, lo, hi);
}

/* OpNewRecord: a sorted stages an element of `size` bytes past its end; an ordered or an index
 * gives it a record of its own.  Into `out`; the caller fills it with the defaults. */
int64_t loft_crt_keyed_new(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                           int64_t kind, int64_t size) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref c = loft_crt_ref(cx, store, rec, pos);
    loft_crt_put_ref(cx, out, no, kind == 1 ? loft_sorted_new(cx, c, (uint32_t) size) : loft_entry_new(cx, c, (uint32_t) size));
    LOFT_CRT_END(cx);
    return 0;
}

/* OpFinishRecord: the record filed under its key, an equal key's element replaced and released
 * by the element type `elem`'s row. */
void loft_crt_keyed_finish(int64_t store, int64_t rec, int64_t pos, int64_t r_store, int64_t r_rec,
                           int64_t r_pos, int64_t kind, int64_t elem, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_keyed(cx, tp) || !loft_crt_keyed(cx, elem)) { LOFT_CRT_END(cx); return; }
    loft_ref c = loft_crt_ref(cx, store, rec, pos), r = loft_crt_ref(cx, r_store, r_rec, r_pos);
    const loft_key *keys = loft_crt_types[tp].keys;
    int nk = loft_crt_types[tp].nk;
    if (kind == 1) loft_sorted_finish(cx, c, loft_crt_size_of(cx, elem), keys, nk);
    else if (kind == 2) (void) loft_ordered_insert(cx, loft_crt_types, (uint16_t) elem, c, r, keys, nk, 0);
    else if (kind == 3) (void) loft_ix_insert(cx, loft_crt_types, (uint16_t) elem, c, r, keys, nk, 0);
    else (void) loft_rx_insert_record(cx, loft_crt_types, (uint16_t) elem, c, r, keys, nk, kind == 5, 0);
    LOFT_CRT_END(cx);
}

/* OpGetRecord: the element whose key is the top `n` parts, into `out`; null on a miss.  The parts
 * are popped either way. */
int64_t loft_crt_keyed_find(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                            int64_t kind, int64_t tp, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    loft_kv kv[8];
    int ok = loft_crt_keyed(cx, tp) && n >= 0 && n <= 8 && n <= loft_crt_nkv;
    char *owned[8];
    loft_crt_key_take(cx, kv, owned, n, ok);
    loft_crt_put_ref(cx, out, no, loft_ref_null(cx));
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_ref_null(cx);
    if (ok) {
        loft_ref c = loft_crt_ref(cx, store, rec, pos);
        const loft_key *keys = loft_crt_types[tp].keys;
        int nk = loft_crt_types[tp].nk;
        if (kind == 1) r = loft_seq_find(cx, c, loft_crt_size_of(cx, loft_crt_types[tp].elem), keys, nk, kv, (int) n);
        else if (kind == 2) r = loft_seq_find(cx, c, 0, keys, nk, kv, (int) n);
        else if (kind == 3) {
            r = loft_ix_find(cx, c, keys, nk, kv, (int) n);
            if (loft_crt_is_keyed_verify() && n == nk && c.store_nr != 0xFFFF && c.rec != 0) {
                uint32_t walked = loft_ix_find_boundary(cx, c, keys, nk, kv, (int) n).rec;
                if (walked != r.rec) {
                    loft_panic(cx, loft_lit(cx, "LOFT_KEYED_VERIFY: exact index descent disagrees with boundary walk", 67),
                               loft_lit(cx, "crt.c", 5), 0);
                }
            }
        } else {
            r = loft_rx_find(cx, c, keys, nk, kind == 5, kv, (int) n);
        }
    }
    loft_crt_key_free(owned, n, ok);
    loft_crt_put_ref(cx, out, no, r);
    LOFT_CRT_END(cx);
    return 0;
}

/* OpHashRemove on a sorted, an ordered or an index: the element leaves, what it owns released; a
 * view member (`view`) only unlinks. */
void loft_crt_keyed_remove(int64_t store, int64_t rec, int64_t pos, int64_t r_store, int64_t r_rec,
                           int64_t r_pos, int64_t kind, int64_t elem, int64_t tp, int64_t view) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_keyed(cx, tp) || !loft_crt_keyed(cx, elem)) { LOFT_CRT_END(cx); return; }
    loft_ref c = loft_crt_ref(cx, store, rec, pos), r = loft_crt_ref(cx, r_store, r_rec, r_pos);
    if (kind == 1) loft_sorted_remove_owned(cx, loft_crt_types, (uint16_t) elem, c, r, loft_crt_size_of(cx, elem));
    else if (kind == 2) loft_ordered_remove(cx, loft_crt_types, (uint16_t) elem, c, r, 0, (int) view);
    else if (kind == 3) loft_ix_remove(cx, loft_crt_types, (uint16_t) elem, c, r, loft_crt_types[tp].keys, loft_crt_types[tp].nk, (int) view);
    else loft_rx_remove_owned(cx, loft_crt_types, (uint16_t) elem, c, r, loft_crt_types[tp].keys, loft_crt_types[tp].nk, kind == 5, (int) view);
    LOFT_CRT_END(cx);
}

/* OpHashRemove on a group's vector member (an array of linked records): the record's slot
 * removed, as the C backend's `Keyed::Array` arm (`loft_ordered_remove` over the array); a view
 * member only unlinks. */
void loft_crt_array_remove(int64_t store, int64_t rec, int64_t pos, int64_t r_store, int64_t r_rec, int64_t r_pos,
                           int64_t elem, int64_t view) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    if (!loft_crt_keyed(cx, elem)) { LOFT_CRT_END(cx); return; }
    loft_ordered_remove(cx, loft_crt_types, (uint16_t) elem, loft_crt_ref(cx, store, rec, pos), loft_crt_ref(cx, r_store, r_rec, r_pos),
                        1, (int) view);
    LOFT_CRT_END(cx);
}

/* OpIndexGroup (`index_group_records`): every record the vector member at `prim` holds entered
 * into the view member `(vpos, vkind, vtp)`, then a record a keyed member answers another for
 * leaves every keyed member — `m` the keyed members' `(position, kind, type)` rows. */
void loft_crt_index_group(int64_t ps, int64_t pr, int64_t pp, int64_t prim, int64_t nullable, int64_t vpos,
                          int64_t vkind, int64_t vtp, const int64_t *m, int64_t nm) {
    loft_cx *cx = &loft_main_cx;
    int n = (int) (nm / 3);
    if (!loft_crt_types || n < 0 || n > 64 || !LOFT_CRT_TP_OK(vtp)) return;
    loft_member rows[64];
    for (int i = 0; i < n; i++) {
        int64_t tp = m[3 * i + 2];
        rows[i].pos = (uint32_t) m[3 * i];
        rows[i].kind = (int) m[3 * i + 1];
        rows[i].keys = LOFT_CRT_TP_OK(tp) ? loft_crt_types[tp].keys : 0;
        rows[i].nk = LOFT_CRT_TP_OK(tp) ? loft_crt_types[tp].nk : 0;
    }
    loft_member view = { (uint32_t) vpos, (int) vkind, loft_crt_types[vtp].keys, loft_crt_types[vtp].nk };
    loft_index_group(cx, loft_crt_ref(cx, ps, pr, pp), (uint32_t) prim, (int) nullable, &view, rows, n);
}

/* OpMoveChildRec (`Stores::move_child_rec`): the source record moved into the field's child. */
void loft_crt_move_child_rec(int64_t tp, int64_t fs, int64_t fr, int64_t fp, int64_t ss, int64_t sr, int64_t sp) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_move_child_rec(cx, loft_crt_types, (uint16_t) tp, loft_crt_ref(cx, fs, fr, fp), loft_crt_ref(cx, ss, sr, sp));
}

/* The slot cells (`@FR-F-ParamRef`): a reference cell that names either a value or, tagged, a
 * field whose child it stands for. */

/* A cell's reference read and written raw, as Rust's slot operators do (`read::<DbRef>`). */
static loft_ref loft_crt_cell_get(loft_cx *cx, loft_ref at, uint32_t fld) {
    loft_ref x = loft_ref_null(cx);
    if (at.rec == 0 || at.store_nr >= cx->nstores) return x;
    loft_store_t *s = loft_store_of(cx, at);
    x.store_nr = (uint16_t) loft_u32(cx, s, at.rec, at.pos + fld);
    x.rec = loft_u32(cx, s, at.rec, at.pos + fld + 4);
    x.pos = loft_u32(cx, s, at.rec, at.pos + fld + 8);
    return x;
}

static void loft_crt_cell_set(loft_cx *cx, loft_ref at, loft_ref x) {
    if (at.rec == 0 || at.store_nr >= cx->nstores) return;
    loft_store_t *s = loft_store_of(cx, at);
    loft_set_u32(cx, s, at.rec, at.pos, x.store_nr);
    loft_set_u32(cx, s, at.rec, at.pos + 4, x.rec);
    loft_set_u32(cx, s, at.rec, at.pos + 8, x.pos);
}

/* OpGetSlotRef: what the cell at field `fld` of `(s, r, p)` reads as (`slot_read`). */
int64_t loft_crt_slot_get(int64_t *out, int64_t no, int64_t s, int64_t r, int64_t p, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    loft_crt_put_ref(cx, out, no, loft_slot_read(cx, loft_crt_cell_get(cx, loft_crt_ref(cx, s, r, p), (uint32_t) fld)));
    return 0;
}

/* `place_ref`'s answer — the reference stored at `(store, rec, pos)` — a part at a time, and
 * written at the address `to` (`OpGetStackRef`'s arm). */
int64_t loft_crt_place_ref_part(int64_t store, int64_t rec, int64_t pos, int64_t part) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, part == 0 ? 0xFFFF : 0);
    if (!loft_crt_rec_ok(cx, store, rec, pos, 0, 12)) { LOFT_CRT_END(cx); return part == 0 ? 0xFFFF : 0; }
    loft_store_t *s = loft_store_of(cx, loft_crt_ref(cx, store, rec, pos));
    uint32_t v = loft_u32(cx, s, (uint32_t) rec, (uint32_t) (pos + part * 4));
    LOFT_CRT_END(cx);
    return part == 0 ? (int64_t) (uint16_t) v : (int64_t) v;
}
extern void loft_twin_place_ref_to(int64_t to, int64_t store, int64_t rec, int64_t pos);
LOFT_STEP_FN void loft_twin_place_ref_to(int64_t to, int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    if (LOFT_UNLIKELY(loft_crt_test_armed && loft_crt_test_faulted)) {
        loft_twin_poke_ref(to, 0xFFFF, 0, 0);
        return;
    }
    if (!loft_crt_rec_ok(cx, store, rec, pos, 0, 12)) {
        loft_twin_poke_ref(to, 0xFFFF, 0, 0);
        return;
    }
    loft_store_t *s = loft_store_of(cx, loft_crt_ref(cx, store, rec, pos));
    loft_twin_poke_ref(to, (uint16_t) loft_u32(cx, s, (uint32_t) rec, (uint32_t) pos),
                       loft_u32(cx, s, (uint32_t) rec, (uint32_t) pos + 4),
                       loft_u32(cx, s, (uint32_t) rec, (uint32_t) pos + 8));
}

/* `slot_get`'s answer a part at a time (0 store, 1 record, 2 position), and written at the
 * address `to` (`OpGetSlotRef`'s arm). */
int64_t loft_crt_slot_get_part(int64_t part, int64_t s, int64_t r, int64_t p, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    return loft_crt_slot_part(cx, loft_slot_read(cx, loft_crt_cell_get(cx, loft_crt_ref(cx, s, r, p), (uint32_t) fld)), part);
}
extern void loft_twin_slot_get_to(int64_t to, int64_t s, int64_t r, int64_t p, int64_t fld);
LOFT_STEP_FN void loft_twin_slot_get_to(int64_t to, int64_t s, int64_t r, int64_t p, int64_t fld) {
    loft_cx *cx = &loft_main_cx;
    loft_ref v = loft_slot_read(cx, loft_crt_cell_get(cx, loft_crt_ref(cx, s, r, p), (uint32_t) fld));
    loft_twin_poke_ref(to, v.store_nr, v.rec, v.pos);
}

/* OpMoveSlotRef: `slot = slot.f` through the cell at `(s, r, p)` (`slot_move`). */
void loft_crt_slot_move(int64_t tp, int64_t s, int64_t r, int64_t p, int64_t ss, int64_t sr, int64_t sp) {
    loft_cx *cx = &loft_main_cx;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_ref at = loft_crt_ref(cx, s, r, p);
    loft_ref cell = loft_crt_cell_get(cx, at, 0);
    loft_slot_move(cx, loft_crt_types, (uint16_t) tp, &cell, loft_crt_ref(cx, ss, sr, sp));
    loft_crt_cell_set(cx, at, cell);
}

/* OpSetSlotRef: a whole write through the cell at `(s, r, p)` (`slot_write`); the type's top bit
 * frees the source after. */
void loft_crt_slot_set(int64_t raw, int64_t s, int64_t r, int64_t p, int64_t vs, int64_t vr, int64_t vp) {
    loft_cx *cx = &loft_main_cx;
    int64_t tp = raw & 0x3FFF;
    if (!LOFT_CRT_TP_OK(tp)) return;
    loft_ref at = loft_crt_ref(cx, s, r, p);
    loft_ref cell = loft_crt_cell_get(cx, at, 0);
    loft_slot_write(cx, loft_crt_types, (uint16_t) tp, &cell, loft_crt_ref(cx, vs, vr, vp), (raw & 0x8000) != 0);
    loft_crt_cell_set(cx, at, cell);
}

/* A walk's key list (`OpIterate`'s `Keys`), one part at a time, for the iterate that follows. */
static loft_key loft_crt_wkeys[LOFT_CRT_KEYS];
static int loft_crt_nwkeys = 0;

void loft_crt_walk_key(int64_t type, int64_t pos, int64_t start) {
    loft_cx *cx = &loft_main_cx;
    if (loft_crt_nwkeys >= LOFT_CRT_KEYS) return;
    loft_crt_wkeys[loft_crt_nwkeys].type = (int8_t) type;
    loft_crt_wkeys[loft_crt_nwkeys].pos = (uint16_t) pos;
    loft_crt_wkeys[loft_crt_nwkeys].start = (int32_t) start;
    loft_crt_nwkeys++;
}

/* OpIterate over an index (`on & 63` 1), a sorted (2, `arg` its element size) or an ordered (3):
 * the walk's first state, its bounds the top `nfrom` + `ntill` parts (popped), its keys the list
 * above (cleared). */
int64_t loft_crt_keyed_iterate(int64_t store, int64_t rec, int64_t pos, int64_t on, int64_t arg,
                               int64_t nfrom, int64_t ntill) {
    loft_cx *cx = &loft_main_cx;
    int64_t state = 0;
    int64_t n = nfrom + ntill;
    if (n >= 0 && n <= loft_crt_nkv) {
        loft_ref c = loft_crt_ref(cx, store, rec, pos);
        const loft_kv *from = &loft_crt_kv[loft_crt_nkv - n];
        const loft_kv *till = from + nfrom;
        int ex = (on & 128) == 0, reverse = (on & 64) != 0;
        switch (on & 63) {
        case 1: state = loft_ix_iterate(cx, c, ex, reverse, loft_crt_wkeys, loft_crt_nwkeys, from, (int) nfrom, till, (int) ntill); break;
        case 2: state = loft_seq_iterate(cx, c, (uint32_t) arg, ex, loft_crt_wkeys, loft_crt_nwkeys, from, (int) nfrom, till, (int) ntill); break;
        case 3: state = loft_seq_iterate(cx, c, 0, ex, loft_crt_wkeys, loft_crt_nwkeys, from, (int) nfrom, till, (int) ntill); break;
        default: break;
        }
    }
    loft_crt_key_pop(cx, n);
    loft_crt_nwkeys = 0;
    return state;
}

/* OpStep of such a walk: the next element into `out[0..3]`, the state it leaves into `out[3]`;
 * `arg` is the index type (its keys find the record again) or the sorted's element size. */
int64_t loft_crt_keyed_step(int64_t *out, int64_t no, int64_t state, int64_t store, int64_t rec,
                            int64_t pos, int64_t on, int64_t arg) {
    loft_cx *cx = &loft_main_cx;
    loft_ref c = loft_crt_ref(cx, store, rec, pos), r = loft_ref_null(cx);
    int reverse = (on & 64) != 0;
    switch (on & 63) {
    case 1:
        if (loft_crt_keyed(cx, arg)) r = loft_ix_step(cx, &state, c, loft_crt_types[arg].keys, loft_crt_types[arg].nk, reverse);
        break;
    case 2: r = loft_seq_step(cx, &state, c, (uint32_t) arg, reverse); break;
    case 3: r = loft_seq_step(cx, &state, c, 0, reverse); break;
    default: break;
    }
    loft_crt_put_ref(cx, out, no, r);
    if (no >= 4) out[3] = state;
    return 0;
}

/* `@FR-I-Resume` — OpStepKey of such a walk: as loft_crt_keyed_step, resuming by the kept key — the
 * top `nat` + `nend` parts (popped) are the kept key and the end bound, the keys the list above
 * (cleared). */
int64_t loft_crt_keyed_step_key(int64_t *out, int64_t no, int64_t state, int64_t store, int64_t rec,
                                int64_t pos, int64_t on, int64_t arg, int64_t nat, int64_t nend) {
    loft_cx *cx = &loft_main_cx;
    loft_ref c = loft_crt_ref(cx, store, rec, pos), r = loft_ref_null(cx);
    int64_t n = nat + nend;
    if (n >= 0 && n <= loft_crt_nkv) {
        const loft_kv *at = &loft_crt_kv[loft_crt_nkv - n];
        const loft_kv *end = at + nat;
        int reverse = (on & 64) != 0, inclusive = (on & 128) != 0;
        switch (on & 63) {
        case 1: r = loft_ix_step_key(cx, &state, c, loft_crt_wkeys, loft_crt_nwkeys, reverse, inclusive, at, (int) nat, end, (int) nend); break;
        case 2: r = loft_seq_step_key(cx, &state, c, (uint32_t) arg, loft_crt_wkeys, loft_crt_nwkeys, reverse, inclusive, at, (int) nat, end, (int) nend); break;
        case 3: r = loft_seq_step_key(cx, &state, c, 0, loft_crt_wkeys, loft_crt_nwkeys, reverse, inclusive, at, (int) nat, end, (int) nend); break;
        default: break;
        }
    }
    loft_crt_key_pop(cx, n);
    loft_crt_nwkeys = 0;
    loft_crt_put_ref(cx, out, no, r);
    if (no >= 4) out[3] = state;
    return 0;
}

/* `@FR-I-Last` — OpWalkLast of such a walk: 1 when its next step gives nothing, the walk left where it
 * is; the operands as loft_crt_keyed_step_key's. */
int64_t loft_crt_keyed_walk_last(int64_t state, int64_t store, int64_t rec, int64_t pos, int64_t on, int64_t arg,
                                 int64_t nat, int64_t nend) {
    loft_cx *cx = &loft_main_cx;
    loft_ref c = loft_crt_ref(cx, store, rec, pos);
    int64_t n = nat + nend, last = 1;
    if (n >= 0 && n <= loft_crt_nkv) {
        const loft_kv *at = &loft_crt_kv[loft_crt_nkv - n];
        const loft_kv *end = at + nat;
        int reverse = (on & 64) != 0, inclusive = (on & 128) != 0;
        switch (on & 63) {
        case 1: last = loft_ix_walk_last(cx, state, c, loft_crt_wkeys, loft_crt_nwkeys, reverse, inclusive, at, (int) nat, end, (int) nend); break;
        case 2: last = loft_seq_walk_last(cx, state, c, (uint32_t) arg, loft_crt_wkeys, loft_crt_nwkeys, reverse, inclusive, at, (int) nat, end, (int) nend); break;
        case 3: last = loft_seq_walk_last(cx, state, c, 0, loft_crt_wkeys, loft_crt_nwkeys, reverse, inclusive, at, (int) nat, end, (int) nend); break;
        default: break;
        }
    }
    loft_crt_key_pop(cx, n);
    loft_crt_nwkeys = 0;
    return last;
}

/* By `which`: OpLengthIndex (0), OpSizeIndex (1), OpLengthSpatial / OpLengthTrie (2), OpSizeSpatial
 * (3) — the records, or the table's bytes. */
int64_t loft_crt_index_len(int64_t store, int64_t rec, int64_t pos, int64_t which) {
    loft_cx *cx = &loft_main_cx;
    loft_ref r = loft_crt_ref(cx, store, rec, pos);
    switch (which) {
    case 1: return (int64_t) loft_bt_table_bytes(cx, r);
    case 2: return (int64_t) loft_rx_count(cx, r);
    case 3: return (int64_t) loft_rx_table_bytes(cx, r);
    default: return (int64_t) loft_bt_len(cx, r);
    }
}

/* A spatial or trie walk's snapshot, into `out`: `which` 0 all of it in key order, 1 the range
 * `ints[0..8]` of spatial type `tp`, 2 the elements under prefix `pre` of trie type `tp`, at most
 * `ints[0]`. */
int64_t loft_crt_radix_snap(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos,
                            int64_t which, int64_t tp, const int64_t *ints, int64_t nints,
                            const char *pre, int64_t pre_bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_ref c = loft_crt_ref(cx, store, rec, pos), r = loft_ref_null(cx);
    if (which == 0) r = loft_radix_sorted(cx, c);
    else if (which == 1 && nints >= 8 && loft_crt_keyed(cx, tp))
        r = loft_spatial_range(cx, c, loft_crt_types[tp].keys, loft_crt_types[tp].nk, ints[0], ints[1], ints[2],
                               ints[3], ints[4], ints[5], ints[6], ints[7]);
    else if (which == 2 && nints >= 1 && loft_crt_keyed(cx, tp))
        r = loft_trie_prefix(cx, c, loft_crt_types[tp].keys, loft_crt_str(cx, pre, pre_bytes), ints[0]);
    loft_crt_put_ref(cx, out, no, r);
    return 0;
}

/* OpRemove (`e#remove` in a walk): the element the walk visited last leaves its collection, what
 * it owns released, and the walk goes on with the next.  `on & 63` the walk's kind — 0 a vector
 * (an array when `tp`'s records are linked), 1 an index (`tp` the index type), 2 a sorted, 3 an
 * ordered (`tp` the element type) — and the state it leaves is answered. */
int64_t loft_crt_walk_remove(int64_t state, int64_t store, int64_t rec, int64_t pos, int64_t on, int64_t tp) {
    loft_cx *cx = &loft_main_cx;
    if (!loft_crt_keyed(cx, tp)) return state;
    loft_ref d = loft_crt_ref(cx, store, rec, pos);
    int reverse = (on & 64) != 0;
    uint16_t t = (uint16_t) tp;
    switch (on & 63) {
    case 0:
        if (loft_crt_types[tp].linked) loft_array_walk_remove(cx, loft_crt_types, t, &state, d, reverse);
        else loft_vec_walk_remove(cx, loft_crt_types, t, &state, d, reverse);
        break;
    case 1:
        loft_ix_walk_remove(cx, loft_crt_types, loft_crt_types[tp].elem, &state, d, loft_crt_types[tp].keys,
                            loft_crt_types[tp].nk, reverse);
        break;
    case 2: loft_sorted_walk_remove(cx, loft_crt_types, t, &state, d, reverse); break;
    case 3: loft_ordered_walk_remove(cx, loft_crt_types, t, &state, d, reverse); break;
    default: break;
    }
    return state;
}

/* ── The lexer (@PLN91 stage 1): loft source text as the tokens src/lexer.rs reads from it, for the
 * front end written in loft.  `loft_lex` is the port (src/c/loft_lex.h); this only encodes its
 * tokens for the bridge, one record each, little-endian:
 *   kind u8 · line u32 · col u32 · end line u32 · end col u32 (the scan cursor after the
 *   token) · then by kind:
 *   Ident, Str, StrHole  len u32 · its UTF-8 bytes
 *   Int                  value u32 · zero u8 (spelled with a leading `0`)
 *   Long, Wide           value u64
 *   Char                 code point u32
 *   Float                zero u8 · len u8 · the value as `%.17g` (exact: it reads back as itself)
 *   Double, Single       len u8 · the value as `%.17g` (a single's value is exact as a double)
 *   every other kind     nothing
 * After the `End` (kind 88) stands one record per error of the scan:
 *   89 · line u32 · col u32 · level u8 · len u32 · its code, a line end, its message */
#define LOFT_LEX 1
#include "loft_lex.h"

static void loft_crt_lex_u32(loft_cx *cx, loft_lx_buf *e, uint64_t v, int bytes) {
    for (int i = 0; i < bytes; i++) loft_lx_buf_byte(cx, e, (uint8_t) (v >> (8 * i)));
}

static void loft_crt_lex_float(loft_cx *cx, loft_lx_buf *e, double v) {
    char s[40];
    int n = snprintf(s, sizeof s, "%.17g", v);
    loft_lx_buf_byte(cx, e, (uint8_t) n);
    loft_lx_buf_put(cx, e, s, (size_t) n);
}

int64_t loft_crt_lex(char *out, int64_t cap, const char *src, int64_t bytes) {
    loft_cx *cx = &loft_main_cx;
    loft_lx_toks toks = {0};
    loft_lex(cx, (const uint8_t *) src, bytes < 0 ? 0 : (size_t) bytes, &toks);
    loft_lx_buf e = {0};
    for (size_t i = 0; i < toks.n; i++) {
        const loft_lx_tok *t = &toks.t[i];
        loft_lx_buf_byte(cx, &e, t->kind);
        loft_crt_lex_u32(cx, &e, t->line, 4);
        loft_crt_lex_u32(cx, &e, t->col, 4);
        loft_crt_lex_u32(cx, &e, t->eline, 4);
        loft_crt_lex_u32(cx, &e, t->ecol, 4);
        switch (t->kind) {
        case LOFT_LX_IDENT: case LOFT_LX_STR: case LOFT_LX_STRHOLE:
            loft_crt_lex_u32(cx, &e, t->s_len, 4);
            loft_lx_buf_put(cx, &e, toks.txt.p + t->s_at, t->s_len);
            break;
        case LOFT_LX_INT:
            loft_crt_lex_u32(cx, &e, (uint64_t) t->i, 4);
            loft_lx_buf_byte(cx, &e, t->zero);
            break;
        case LOFT_LX_LONG: case LOFT_LX_WIDE: loft_crt_lex_u32(cx, &e, (uint64_t) t->i, 8); break;
        case LOFT_LX_CHAR: loft_crt_lex_u32(cx, &e, (uint64_t) t->i, 4); break;
        case LOFT_LX_FLOAT:
            loft_lx_buf_byte(cx, &e, t->zero);
            loft_crt_lex_float(cx, &e, t->f);
            break;
        case LOFT_LX_DOUBLE: case LOFT_LX_SINGLE: loft_crt_lex_float(cx, &e, t->f); break;
        default: break;
        }
    }
    for (size_t i = 0; i < toks.ne; i++) {
        const loft_lx_err *r = &toks.e[i];
        loft_lx_buf_byte(cx, &e, 89);
        loft_crt_lex_u32(cx, &e, r->line, 4);
        loft_crt_lex_u32(cx, &e, r->col, 4);
        loft_lx_buf_byte(cx, &e, r->level);
        loft_crt_lex_u32(cx, &e, r->s_len, 4);
        loft_lx_buf_put(cx, &e, toks.txt.p + r->s_at, r->s_len);
    }
    loft_lx_toks_free(cx, &toks);
    int64_t n = (int64_t) e.len;
    if (n <= cap && n > 0) memcpy(out, e.p, (size_t) n);
    free(e.p);
    return n;
}

/* ── Compiled standard-library bodies (@PLN91; src/c/bodies.rs) ─────────────────────────────
 * `loft_bodies.c` is the C writer's code for the standard-library functions the Rust build also
 * compiles, with one entry each that reads its arguments from the runner's stack as the
 * bytecode's call leaves them.  It is compiled here because the program's stores and types are
 * this unit's: every runtime global is private to its C unit.  loft writes it into the
 * directory this shim compiles in, from the building binary (`c_shim::put_bodies`), so it is
 * never a file of this package: angle brackets, so a stray copy beside this file cannot shadow
 * it.  `-DLOFT_CRT_NO_BODIES` leaves it out (a compile outside loft): every lookup then answers
 * -1 and the runner runs each function's loft body. */
#ifndef LOFT_CRT_NO_BODIES
#include <loft_bodies.c>
#else
int64_t loft_body_find(const char *name, int64_t len) {
    (void) name;
    (void) len;
    return -1;
}
int64_t loft_body_call(int64_t entry, int64_t stk, int64_t sp) {
    (void) entry;
    (void) stk;
    (void) sp;
    return -1;
}
int64_t loft_body_call_dest(int64_t entry, int64_t stk, int64_t sp, int64_t s, int64_t r, int64_t p) {
    (void) entry;
    (void) stk;
    (void) sp;
    (void) s;
    (void) r;
    (void) p;
    return -1;
}
#endif

int64_t loft_crt_body_call(int64_t entry, int64_t stk, int64_t sp) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    int64_t r = loft_body_call(entry, stk, sp);
    LOFT_CRT_END(cx);
    return r;
}

int64_t loft_crt_body_call_dest(int64_t entry, int64_t stk, int64_t sp, int64_t s, int64_t r, int64_t p) {
    loft_cx *cx = &loft_main_cx;
    loft_text *t = (loft_text *) loft_place(cx, loft_crt_ref(cx, s, r, p), 0);
    const char *bp = t ? t->p : 0;
    size_t bc = t ? t->cap : 0;
    int64_t at = r == LOFT_ST_PRIMARY ? p - 8 : -1;
    if (loft_crt_test_armed) {
        if (loft_crt_test_faulted) return 0;
        cx->in_test = 1;
        if (setjmp(cx->test_jmp) != 0) {
            cx->in_test = 0;
            loft_crt_test_faulted = 1;
            loft_crt_tt_after(s, at, t, bp, bc);
            return 0;
        }
    }
    int64_t ans = loft_body_call_dest(entry, stk, sp, s, r, p);
    loft_crt_tt_after(s, at, t, bp, bc);
    LOFT_CRT_END(cx);
    return ans;
}

/* ── The engine-host kernel for the runner (`lib/engine_host`, `loft_engine.h`) ────────────────
 * One entry for every kernel routine that answers a scalar, selected by `which` (the runner's
 * `natives::KERNEL_*` order): its integer operands `a`, `b` and its text operand. */
int64_t loft_crt_kernel(int64_t which, int64_t a, int64_t b, const char *s, int64_t slen) {
    loft_cx *cx = &loft_main_cx;
    loft_str t = loft_crt_str(cx, s, slen);
    switch (which) {
    case 0: return loft_kernel_listen(cx, a, b);
    case 1: return loft_kernel_pump(cx);
    case 2: return loft_kernel_next_event(cx);
    case 3: return loft_kernel_event_cid(cx);
    case 4: return loft_kernel_event_kind(cx);
    case 5: return loft_kernel_event_status(cx);
    case 6: return loft_kernel_tick_due(cx);
    case 7: return loft_kernel_send(cx, a, t);
    case 8: return loft_kernel_broadcast(cx, t);
    case 9: loft_kernel_idle(cx, a); return 0;
    case 10: return loft_kernel_clients(cx);
    case 11: return loft_kernel_alive(cx);
    case 12: loft_kernel_stop(cx); return 0;
    case 13: loft_kernel_frame(cx); return 0;
    case 14: return loft_kernel_post(cx, t);
    case 15: return loft_kernel_udp_bound(cx, a);
    case 16: loft_kernel_sync_class(cx, a); return 0;
    case 17: loft_kernel_sync_class_keyed(cx, a); return 0;
    case 18: return loft_kernel_keyframe(cx, a, t);
    case 19: return loft_kernel_sync_next(cx);
    case 20: return loft_kernel_sync_cid(cx);
    case 21: return loft_kernel_sync_seq(cx);
    case 22: return loft_kernel_local(cx, a);
    case 23: return loft_kernel_connect(cx, t, a, b);
    case 24: return loft_kernel_client_pump(cx);
    case 25: return loft_kernel_client_alive(cx);
    case 26: loft_kernel_client_stop(cx); return 0;
    case 27: return loft_kernel_client_next_event(cx);
    case 28: return loft_kernel_client_event_kind(cx);
    case 29: return loft_kernel_client_event_cid(cx);
    case 30: return loft_kernel_client_event_status(cx);
    case 31: return loft_kernel_client_tick_due(cx);
    case 32: loft_kernel_client_idle(cx, a); return 0;
    case 33: return loft_kernel_client_send(cx, t);
    case 34: return loft_kernel_client_sync_next(cx);
    case 35: return loft_kernel_client_sync_seq(cx);
    case 36: return loft_kernel_client_udp_bound(cx);
    case 37: loft_kernel_client_frame(cx); return 0;
    case 38: return loft_kernel_swap_step(cx);
    case 39: return loft_c_library_available(cx, t);
    case 40: return loft_rebuild_start(cx);
    case 41: return loft_rebuild_status(cx);
    case 42: return loft_swap_start(cx, t);
    case 43: return loft_swap_retired(cx);
    case 44: return 0; /* `live_flip`: what is interpreted has no other half to turn to */
    default: return LOFT_NULL;
    }
}

/* A kernel routine that answers a text (`which`: the event payload, the sync payload, the
 * client's two, the default host, the program a rebuild left), its bytes into `out` (`cap` bytes): its length, which the
 * caller reads again with a larger buffer when it exceeds `cap`; -1 for the null text. */
int64_t loft_crt_kernel_text(char *out, int64_t cap, int64_t which) {
    loft_cx *cx = &loft_main_cx;
    loft_text v;
    switch (which) {
    case 0: v = loft_kernel_event_payload(cx); break;
    case 1: v = loft_kernel_sync_payload(cx); break;
    case 2: v = loft_kernel_client_event_payload(cx); break;
    case 3: v = loft_kernel_client_sync_payload(cx); break;
    case 4: v = loft_kernel_default_host(cx); break;
    case 5: v = loft_kernel_rebuild_artifact(cx); break;
    default: return -1;
    }
    loft_str w = loft_view(cx, &v);
    int64_t n = loft_str_is_null(cx, w) ? -1 : (int64_t) w.len;
    if (n > 0) memcpy(out, w.p, (size_t) (n < cap ? n : cap));
    loft_text_free(cx, &v);
    return n;
}

/* `swap_world(w)` with sidecar `sc` (-1: none): whether the world of the build before was restored.  A
 * world that goes over as JSON is rendered by the interpreter, before the step that writes it. */
static loft_text loft_crt_swap_json;
static void loft_crt_swap_show(loft_cx *cx, loft_text *s, loft_ref r) {
    loft_push(cx, s, loft_crt_swap_json.p ? loft_crt_swap_json.p : "", loft_crt_swap_json.len);
}
int64_t loft_crt_swap_world(int64_t s, int64_t r, int64_t p, int64_t sc) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    const loft_sidecar *side = sc >= 0 && sc < loft_crt_nsidecars ? &loft_crt_sidecars[sc] : 0;
    int64_t restored = loft_swap_world(cx, loft_crt_ref(cx, s, r, p), side, loft_crt_swap_show);
    LOFT_CRT_END(cx);
    return restored;
}
/* The world a swap that was asked for hands over at the next step, into `out`, and its type; -1 when none is. */
int64_t loft_crt_swap_asked(int64_t *out, int64_t no) {
    if (loft_sw.phase != LOFT_SW_REQUESTED || !loft_sw.registered) return -1;
    loft_crt_put_ref(&loft_main_cx, out, no, loft_sw.w);
    return loft_sw.tp;
}
void loft_crt_swap_text(const char *s, int64_t n) {
    loft_crt_swap_json.len = 0;
    loft_push(&loft_main_cx, &loft_crt_swap_json, s, (size_t) n);
}

/* `git_query(kind, a, b, n, dir, out)`, the texts in the stack's slots. */
int64_t loft_crt_git_query(int64_t kind, int64_t stk, int64_t a, int64_t b, int64_t n, int64_t dir, int64_t os, int64_t or_, int64_t op) {
    loft_cx *cx = &loft_main_cx;
    loft_text dummy = { 0, 0, 0 };
    loft_text *out = (loft_text *) loft_place(cx, loft_crt_ref(cx, os, or_, op), 0);
    const char *before = out ? out->p : 0;
    size_t cap = out ? out->cap : 0;
    int64_t code = loft_git_query(cx, kind, loft_crt_view_or_empty(cx, stk, a), loft_crt_view_or_empty(cx, stk, b), n,
                                  loft_crt_view_or_empty(cx, stk, dir), out ? out : &dummy);
    if (out) loft_crt_tt_after(os, or_ == LOFT_ST_PRIMARY ? op - 8 : -1, out, before, cap);
    loft_text_free(cx, &dummy);
    return code;
}

/* The debug channel of a program this interpreter runs (`loft_eh_live`): armed, whether a command waits,
 * the oldest one into `out` (as `loft_crt_kernel_text`; taken once it fits), an answer, and the sockets
 * served while the program stands still. */
/* The program run from here on is interpreted: its next self is too (`loft_sw_interpreted`). */
void loft_crt_live_interpreted(void) { loft_sw_interpreted = 1; }
void loft_crt_live_arm(int64_t on) {
    loft_eh_live = on != 0;
    loft_eh_live_asked.len = 0;
}
int64_t loft_crt_live_waits(void) { return loft_eh_live_asked.len > 0; }
int64_t loft_crt_live_next(char *out, int64_t cap) {
    loft_text *t = &loft_eh_live_asked;
    if (t->len == 0) return -1;
    size_t n = (size_t) ((const char *) memchr(t->p, '\n', t->len) - t->p);
    if ((int64_t) n > cap) return (int64_t) n;
    memcpy(out, t->p, n);
    memmove(t->p, t->p + n + 1, t->len - n - 1);
    t->len -= n + 1;
    return (int64_t) n;
}
void loft_crt_live_send(int64_t cid, const char *s, int64_t n) { loft_eh_live_send(&loft_main_cx, cid, s, (size_t) n); }
void loft_crt_live_pump(void) { loft_eh_live_pump(&loft_main_cx); }

/* `http_fetch(method, url, body, headers)`: the request's id, its completion a kind-3 event. */
int64_t loft_crt_kernel_fetch(const char *m, int64_t ml, const char *u, int64_t ul, const char *b, int64_t bl,
                              const char *h, int64_t hl) {
    loft_cx *cx = &loft_main_cx;
    return loft_kernel_http_fetch(cx, loft_crt_str(cx, m, ml), loft_crt_str(cx, u, ul), loft_crt_str(cx, b, bl), loft_crt_str(cx, h, hl));
}

/* ── `@FR-I-Position` / `@FR-I-Keep` / `@FR-I-Remove`: registered walks, slice bounds, and cursor state ── */
static loft_gen_head loft_crt_dummy_head = { 0, 0 };

static loft_gen_slot *loft_crt_gen_slot(loft_cx *cx, int64_t c_rec) {
    if (c_rec <= 0) return 0;
    loft_ref g = { 0xFFFE, (uint32_t) c_rec, 0, 0 };
    return loft_gen_of(cx, g);
}

int64_t loft_crt_live_walks(void) {
    return (int64_t) loft_main_cx.nlive_walks;
}

int64_t loft_crt_walk_begin(int64_t store, int64_t rec, int64_t pos, int64_t lo, int64_t lo_null,
                            int64_t hi, int64_t hi_null, int64_t flags, int64_t site,
                            int64_t depth, int64_t c_rec) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_gen_slot *gs = loft_crt_gen_slot(cx, c_rec);
    cx->walk_depth = (uint32_t) depth;
    cx->active_gen_uid = gs ? gs->uid : 0;
    loft_int l = lo_null ? LOFT_INT_NULL : loft_int_of(lo);
    loft_int h = hi_null ? LOFT_INT_NULL : loft_int_of(hi);
    int64_t w = (int64_t) loft_int_wide(loft_walk_begin(cx, loft_crt_ref(cx, store, rec, pos), l, h, (uint8_t) flags, (uint16_t) site));
    cx->active_gen_uid = 0;
    LOFT_CRT_END(cx);
    return w;
}

int64_t loft_crt_walk_vec(int64_t *out, int64_t no, int64_t store, int64_t rec, int64_t pos, int64_t walk) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    loft_ref r = loft_walk_vec(cx, loft_crt_ref(cx, store, rec, pos), loft_int_of(walk));
    loft_crt_put_ref(cx, out, no, r);
    LOFT_CRT_END(cx);
    return 0;
}

int64_t loft_crt_walk_step(int64_t store, int64_t rec, int64_t pos, int64_t walk) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, LOFT_NULL);
    int64_t r = (int64_t) loft_int_wide(loft_walk_step(cx, loft_crt_ref(cx, store, rec, pos), loft_int_of(walk)));
    LOFT_CRT_END(cx);
    return r;
}

int64_t loft_crt_walk_is_last(int64_t store, int64_t rec, int64_t pos, int64_t walk) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, 0);
    int64_t r = (int64_t) loft_walk_is_last(cx, loft_crt_ref(cx, store, rec, pos), loft_int_of(walk));
    LOFT_CRT_END(cx);
    return r;
}

int64_t loft_crt_walk_item_at(int64_t walk) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_RET(cx, LOFT_NULL);
    int64_t r = (int64_t) loft_int_wide(loft_walk_item_at(cx, loft_int_of(walk)));
    LOFT_CRT_END(cx);
    return r;
}

void loft_crt_walk_end(int64_t walk) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_walk_end(cx, loft_int_of(walk));
    LOFT_CRT_END(cx);
}

void loft_crt_walk_end_frame(int64_t depth) {
    loft_walk_end_frame(&loft_main_cx, (uint32_t) depth);
}

void loft_crt_walk_onto(int64_t store, int64_t rec, int64_t pos, int64_t walk) {
    loft_cx *cx = &loft_main_cx;
    loft_walk_onto(cx, loft_crt_ref(cx, store, rec, pos), loft_int_of(walk));
}

void loft_crt_walk_reordered(int64_t store, int64_t rec, int64_t pos) {
    loft_cx *cx = &loft_main_cx;
    LOFT_CRT_TRY_VOID(cx);
    loft_walk_reordered(cx, loft_crt_ref(cx, store, rec, pos));
    LOFT_CRT_END(cx);
}

int64_t loft_crt_text_slice_bound(const char *s, int64_t bytes, int64_t from, int64_t till, int64_t is_end) {
    loft_cx *cx = &loft_main_cx;
    if (bytes < 0) return 0;
    loft_str v = loft_crt_str(cx, s, bytes);
    return is_end ? (int64_t) loft_int_wide(loft_text_slice_end(cx, v, (loft_int) from, (loft_int) till))
                  : (int64_t) loft_int_wide(loft_text_slice_start(cx, v, (loft_int) from, (loft_int) till));
}

int64_t loft_crt_view_slice_bound(int64_t store, int64_t at, int64_t from, int64_t till, int64_t is_end) {
    loft_cx *cx = &loft_main_cx;
    loft_str v = *(const loft_str *) loft_crt_slot_at(cx, store, at);
    if (loft_str_is_null(cx, v)) return 0;
    return is_end ? (int64_t) loft_int_wide(loft_text_slice_end(cx, v, (loft_int) from, (loft_int) till))
                  : (int64_t) loft_int_wide(loft_text_slice_start(cx, v, (loft_int) from, (loft_int) till));
}

int64_t loft_crt_coro_op(int64_t which, int64_t c_rec, int64_t a, int64_t b) {
    loft_cx *cx = &loft_main_cx;
    if (which == 0) {
        loft_ref r = loft_gen_new(cx, &loft_crt_dummy_head, 0, 0);
        return (int64_t) r.rec;
    }
    loft_gen_slot *s = loft_crt_gen_slot(cx, c_rec);
    if (!s) return (which == 7 || which == 8) ? LOFT_NULL : 0;
    switch (which) {
    case 1:
        if (s->counted) s->taken++;
        s->taken_idx = s->pending_idx;
        s->taken_nxt = s->pending_nxt;
        s->pending_idx = LOFT_INT_NULL;
        s->pending_nxt = LOFT_INT_NULL;
        loft_gen_clear_rem(cx, &s->taken_rem);
        s->taken_rem = s->pending_rem;
        memset(&s->pending_rem, 0, sizeof s->pending_rem);
        return 0;
    case 2:
        loft_walk_end_coro(cx, s->uid);
        s->taken_idx = LOFT_INT_NULL;
        s->taken_nxt = LOFT_INT_NULL;
        loft_gen_clear_rem(cx, &s->taken_rem);
        return 0;
    case 3:
        loft_walk_end_coro(cx, s->uid);
        loft_walk_end_coro_items(cx, s->uid);
        loft_gen_clear_rem(cx, &s->pending_rem);
        loft_gen_clear_rem(cx, &s->taken_rem);
        s->frame = 0;
        return 0;
    case 4:
        s->counted = 1;
        return 0;
    case 5:
        return (int64_t) loft_int_wide(s->taken);
    case 6:
        s->pending_idx = a == LOFT_NULL ? LOFT_INT_NULL : loft_int_of(a);
        s->pending_nxt = b == LOFT_NULL ? LOFT_INT_NULL : loft_int_of(b);
        return 0;
    case 7:
        return (int64_t) loft_int_wide(s->taken_idx);
    case 8:
        return (int64_t) loft_int_wide(s->taken_nxt);
    case 9: {
        loft_ref g = { 0xFFFE, (uint32_t) c_rec, 0, 0 };
        loft_cursor_remove(cx, g);
        return 0;
    }
    default:
        return 0;
    }
}

void loft_crt_coro_stage_rem(int64_t c_rec, int64_t ckind, int64_t tp, int64_t cs, int64_t cr, int64_t cp,
                             int64_t es, int64_t er, int64_t ep) {
    loft_cx *cx = &loft_main_cx;
    loft_gen_slot *s = loft_crt_gen_slot(cx, c_rec);
    if (!s || !loft_crt_keyed(cx, tp)) return;
    uint64_t prev = cx->active_gen_uid;
    cx->active_gen_uid = s->uid;
    if (ckind < 0) {
        const loft_tdesc *T = &loft_crt_types[tp];
        uint8_t vk = T->linked ? 3 : (T->owns_heap ? 2 : 1);
        uint32_t sz = T->linked ? 4 : T->size;
        loft_cursor_stage_vec_rem(cx, vk == 1 ? 0 : loft_crt_types, (uint16_t) tp, sz, vk,
                                  loft_crt_ref(cx, cs, cr, cp), loft_int_of(es));
    } else {
        const loft_tdesc *T = &loft_crt_types[tp];
        uint16_t etp = T->elem;
        if (loft_crt_keyed(cx, etp)) {
            loft_cursor_stage_keyed_rem(cx, loft_crt_types, etp, (uint8_t) ckind, T->keys, T->nk,
                                        loft_crt_types[etp].size, loft_crt_ref(cx, cs, cr, cp),
                                        loft_crt_ref(cx, es, er, ep));
        }
    }
    cx->active_gen_uid = prev;
}

int64_t loft_crt_process_run(int64_t stk, int64_t argv_at, int64_t in_at,
                             int64_t os, int64_t or_, int64_t op,
                             int64_t es, int64_t er, int64_t ep) {
    loft_cx *cx = &loft_main_cx;
    loft_str argv = loft_crt_view_or_empty(cx, stk, argv_at);
    loft_str input = loft_crt_view_or_empty(cx, stk, in_at);
    loft_text dummy_out = { 0, 0, 0 }, dummy_err = { 0, 0, 0 };
    loft_text *out_t = (loft_text *) loft_place(cx, loft_crt_ref(cx, os, or_, op), 0);
    loft_text *err_t = (loft_text *) loft_place(cx, loft_crt_ref(cx, es, er, ep), 0);
    const char *obp = out_t ? out_t->p : 0, *ebp = err_t ? err_t->p : 0;
    size_t obc = out_t ? out_t->cap : 0, ebc = err_t ? err_t->cap : 0;
    int64_t code = loft_process_run(cx, argv, input, out_t ? out_t : &dummy_out, err_t ? err_t : &dummy_err);
    if (out_t) loft_crt_tt_after(os, or_ == LOFT_ST_PRIMARY ? op - 8 : -1, out_t, obp, obc);
    if (err_t) loft_crt_tt_after(es, er == LOFT_ST_PRIMARY ? ep - 8 : -1, err_t, ebp, ebc);
    loft_text_free(cx, &dummy_out);
    loft_text_free(cx, &dummy_err);
    return code;
}

/* `LOFT_MEMORY_LIMIT` bounds the program that is run, not the compiler that runs it: it is set
 * aside before this program's own `main` reads it, and put back when the command starts
 * (`loft_crt_settle_pwd`), for the program and for every program this one starts. */
static char *loft_crt_program_limit = 0;
static void loft_crt_setenv(const char *name, const char *v) {
#if defined(_WIN32)
    _putenv_s(name, v ? v : "");
#else
    if (v) setenv(name, v, 1);
    else unsetenv(name);
#endif
}
__attribute__((constructor)) static void loft_crt_limit_aside(void) {
    const char *v = getenv("LOFT_MEMORY_LIMIT");
    size_t n = v ? strlen(v) + 1 : 0;
    if (!n || !(loft_crt_program_limit = malloc(n))) return;
    memcpy(loft_crt_program_limit, v, n);
    loft_crt_setenv("LOFT_MEMORY_LIMIT", 0);
}

/* `PWD` is the shell's word for the directory it was in, links as it spelled them; what another program
 * started elsewhere inherits it stale.  It names the directory this process is in from here on. */
void loft_crt_settle_pwd(void) {
    if (loft_crt_program_limit) {
        loft_crt_setenv("LOFT_MEMORY_LIMIT", loft_crt_program_limit);
        free(loft_crt_program_limit);
        loft_crt_program_limit = 0;
    }
#if defined(LOFT_POSIX)
    const char *pwd = getenv("PWD");
    struct stat a, b;
    char now[4096];
    if (pwd && pwd[0] == '/' && stat(pwd, &a) == 0 && stat(".", &b) == 0 && a.st_dev == b.st_dev && a.st_ino == b.st_ino) return;
    if (getcwd(now, sizeof now)) setenv("PWD", now, 1);
#elif defined(_WIN32)
    char now[4096];
    if (_getcwd(now, (int) sizeof now)) {
        for (char *c = now; *c; c++) if (*c == '\\') *c = '/';
        _putenv_s("PWD", now);
    }
#endif
}

void loft_crt_set_env(const char *name, int64_t nlen, const char *val, int64_t vlen) {
    if (!name || nlen <= 0 || nlen >= 512) return;
    char nb[512];
    memcpy(nb, name, (size_t) nlen);
    nb[nlen] = '\0';
    size_t vl = (val && vlen > 0) ? (size_t) vlen : 0;
    char stack_vb[1024];
    char *vb = vl < sizeof(stack_vb) ? stack_vb : (char *) malloc(vl + 1);
    if (!vb) return;
    if (vl > 0) memcpy(vb, val, vl);
    vb[vl] = '\0';
#if defined(_WIN32)
    _putenv_s(nb, vb);
#else
    setenv(nb, vb, 1);
#endif
    if (vb != stack_vb) free(vb);
    if (!strcmp(nb, "LOFT_LOG_CONF")) loft_crt_log_reset();
    if (!strcmp(nb, "LOFT_NET_PROFILE")) loft_net_prof_reset();
    loft_crt_strict_on = -1;
    loft_crt_poison_on = -1;
    loft_crt_keyed_verify_on = -1;
    loft_crt_no_one_probe_on = -1;
    loft_crt_no_typed_keyed_on = -1;
    loft_crt_clear_bits = -1;
}

/* What this process starts for itself is no part of the program it runs: see `loft_rec_dir`. */
void loft_crt_own_runs(void) {
    char nr[32];
    snprintf(nr, sizeof nr, "%ld", (long) getpid());
#if defined(_WIN32)
    _putenv_s("LOFT_RUN_OWN", nr);
#else
    setenv("LOFT_RUN_OWN", nr, 1);
#endif
}

void loft_crt_unset_env(const char *name, int64_t nlen) {
    if (!name || nlen <= 0 || nlen >= 512) return;
    char nb[512];
    memcpy(nb, name, (size_t) nlen);
    nb[nlen] = '\0';
#if defined(_WIN32)
    _putenv_s(nb, "");
#else
    unsetenv(nb);
#endif
    if (!strcmp(nb, "LOFT_LOG_CONF")) loft_crt_log_reset();
    if (!strcmp(nb, "LOFT_NET_PROFILE")) loft_net_prof_reset();
    loft_crt_strict_on = -1;
    loft_crt_poison_on = -1;
    loft_crt_keyed_verify_on = -1;
    loft_crt_no_one_probe_on = -1;
    loft_crt_no_typed_keyed_on = -1;
    loft_crt_clear_bits = -1;
}

#if defined(_WIN32)
/* `arg` as a started program's C library reads it back from the one command line Windows has: `_spawnvp`
 * only joins its words with spaces.  Quoted when empty or holding a blank, a quote escaped, the
 * backslashes before one doubled (`loft_win_quote`). */
static char *loft_crt_quoted(const char *arg) {
    char *out = (char *) malloc(2 * strlen(arg) + 3), *o = out;
    if (!out) return 0;
    int quote = !*arg || strpbrk(arg, " \t") != 0;
    size_t slashes = 0;
    if (quote) *o++ = '"';
    for (const char *p = arg; *p; p++) {
        if (*p == '"')
            for (size_t i = 0; i <= slashes; i++) *o++ = '\\';
        slashes = *p == '\\' ? slashes + 1 : 0;
        *o++ = *p;
    }
    if (quote) {
        for (size_t i = 0; i < slashes; i++) *o++ = '\\';
        *o++ = '"';
    }
    *o = 0;
    return out;
}
#endif

/* `Tree::Foreground`: the program `words` names — each word ended by a NUL — with this one's input,
 * output, terminal and process group, so it reads what is typed and shows what it writes as it
 * writes it.  Its exit code, 256 and the signal that ended it, 124 when it was still there after
 * `ms` milliseconds (0: as long as it takes), or -1 when it cannot be started. */
int64_t loft_crt_foreground(const char *words, int64_t len, int64_t ms) {
    int n = 0;
    for (int64_t i = 0; i < len; i++) n += words[i] == 0;
    if (!n || words[len - 1]) return -1;
    char **argv = (char **) calloc((size_t) n + 1, sizeof *argv);
    if (!argv) return -1;
    const char *w = words;
    for (int i = 0; i < n; i++, w += strlen(w) + 1) argv[i] = (char *) w;
    fflush(0);
#if defined(_WIN32)
    char **line = (char **) calloc((size_t) n + 1, sizeof *line);
    int made = line != 0;
    for (int i = 0; made && i < n; i++) made = (line[i] = loft_crt_quoted(argv[i])) != 0;
    HANDLE h = made ? (HANDLE) _spawnvp(_P_NOWAIT, argv[0], (const char *const *) line) : (HANDLE) -1;
    for (int i = 0; line && i < n; i++) free(line[i]);
    free(line);
    free(argv);
    if (h == (HANDLE) -1) return -1;
    DWORD code = 124;
    if (WaitForSingleObject(h, ms > 0 ? (DWORD) ms : INFINITE) == WAIT_TIMEOUT) TerminateProcess(h, 124);
    else GetExitCodeProcess(h, &code);
    CloseHandle(h);
    return (int64_t) code;
#elif defined(__wasi__) || defined(__EMSCRIPTEN__)
    free(argv);
    (void) ms;
    return -1;
#else
    int report[2];
    if (pipe(report) != 0) {
        free(argv);
        return -1;
    }
    fcntl(report[1], F_SETFD, FD_CLOEXEC);
    /* An interrupt typed at the terminal is the program's to answer: this one waits for it. */
    void (*was_int)(int) = signal(SIGINT, SIG_IGN), (*was_quit)(int) = signal(SIGQUIT, SIG_IGN);
    pid_t parent = getpid(), pid = fork();
    if (pid == 0) {
        signal(SIGINT, was_int);
        signal(SIGQUIT, was_quit);
        signal(SIGPIPE, SIG_DFL);
#if defined(__linux__)
        prctl(PR_SET_PDEATHSIG, SIGTERM);
        if (getppid() != parent) _exit(0);
#endif
        close(report[0]);
        execvp(argv[0], argv);
        ssize_t told = write(report[1], "x", 1);
        (void) told;
        _exit(127);
    }
    (void) parent;
    free(argv);
    close(report[1]);
    char not_there;
    int failed = pid < 0 || read(report[0], &not_there, 1) == 1;
    close(report[0]);
    int status = 0, late = 0;
    if (pid > 0) {
        loft_proc_watch(&loft_main_cx, '+', pid);
        struct timespec t0, t, nap = { 0, 2000000 };
        clock_gettime(CLOCK_MONOTONIC, &t0);
        for (;;) {
            pid_t got = waitpid(pid, &status, ms > 0 && !late ? WNOHANG : 0);
            if (got == pid || (got < 0 && errno != EINTR)) break;
            if (got < 0) continue;
            clock_gettime(CLOCK_MONOTONIC, &t);
            if ((t.tv_sec - t0.tv_sec) * 1000 + (t.tv_nsec - t0.tv_nsec) / 1000000 >= ms) {
                kill(pid, SIGKILL);
                late = 1;
            } else {
                nanosleep(&nap, 0);
            }
        }
        loft_proc_watch(&loft_main_cx, '-', pid);
    }
    signal(SIGINT, was_int);
    signal(SIGQUIT, was_quit);
    if (failed) return -1;
    if (late) return 124;
    if (!WIFSIGNALED(status)) return WEXITSTATUS(status);
    /* (The one signal here whose number is not the same everywhere is told as Linux's.) */
    return 256 + (WTERMSIG(status) == SIGBUS ? 7 : WTERMSIG(status));
#endif
}

#if defined(LOFT_POSIX)
#include <sys/resource.h>
#include <sys/wait.h>

static int64_t loft_crt_peak_kib(const struct rusage *ru) {
#if defined(__APPLE__)
    return (int64_t) ru->ru_maxrss / 1024;
#else
    return (int64_t) ru->ru_maxrss;
#endif
}

static int64_t loft_crt_cpu_ms(const struct rusage *ru) {
    return ((int64_t) ru->ru_utime.tv_sec + ru->ru_stime.tv_sec) * 1000
        + ((int64_t) ru->ru_utime.tv_usec + ru->ru_stime.tv_usec) / 1000;
}
#endif

static int64_t loft_crt_run_peak, loft_crt_run_cpu;

/* Run the program `words` names, each word ended by a NUL, with this one's streams, and keep what the
 * end of it told: its peak resident size and its processor time, with those of the processes it
 * waited for.  `fork` and no `vfork`: a child that shares this one's memory counts it as its own.
 * Its exit code, 1 where a signal ended it, or -1 when it cannot be started. */
int64_t loft_crt_measured_run(const char *words, int64_t len) {
    loft_crt_run_peak = loft_crt_run_cpu = 0;
#if defined(LOFT_POSIX) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
    int n = 0;
    for (int64_t i = 0; i < len; i++) n += words[i] == 0;
    if (!n || words[len - 1]) return -1;
    char **argv = (char **) calloc((size_t) n + 1, sizeof *argv);
    if (!argv) return -1;
    const char *w = words;
    for (int i = 0; i < n; i++, w += strlen(w) + 1) argv[i] = (char *) w;
    fflush(0);
    int report[2];
    if (pipe(report) != 0) {
        free(argv);
        return -1;
    }
    fcntl(report[1], F_SETFD, FD_CLOEXEC);
    pid_t parent = getpid(), pid = fork();
    if (pid == 0) {
        signal(SIGPIPE, SIG_DFL);
#if defined(__linux__)
        prctl(PR_SET_PDEATHSIG, SIGTERM);
        if (getppid() != parent) _exit(0);
#endif
        close(report[0]);
        execvp(argv[0], argv);
        ssize_t told = write(report[1], "x", 1);
        (void) told;
        _exit(127);
    }
    (void) parent;
    free(argv);
    close(report[1]);
    char not_there;
    int failed = pid < 0 || read(report[0], &not_there, 1) == 1;
    close(report[0]);
    if (pid < 0) return -1;
    loft_proc_watch(&loft_main_cx, '+', pid);
    int status = 0;
    struct rusage ru;
    while (waitpid(pid, &status, 0) < 0)
        if (errno != EINTR) return -1;
    loft_proc_watch(&loft_main_cx, '-', pid);
    /* (The one child this process has.) */
    if (failed || getrusage(RUSAGE_CHILDREN, &ru) != 0) return -1;
    loft_crt_run_peak = loft_crt_peak_kib(&ru);
    loft_crt_run_cpu = loft_crt_cpu_ms(&ru);
    return WIFEXITED(status) ? WEXITSTATUS(status) : 1;
#else
    (void) words;
    (void) len;
    return -1;
#endif
}

int64_t loft_crt_measured_peak(void) { return loft_crt_run_peak; }
int64_t loft_crt_measured_cpu(void) { return loft_crt_run_cpu; }

/* What this process has cost so far: 0 where the system does not say. */
int64_t loft_crt_own_peak(void) {
#if defined(LOFT_POSIX) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
    struct rusage ru;
    if (getrusage(RUSAGE_SELF, &ru) == 0) return loft_crt_peak_kib(&ru);
#endif
    return 0;
}

int64_t loft_crt_own_cpu(void) {
#if defined(LOFT_POSIX) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
    struct rusage ru;
    if (getrusage(RUSAGE_SELF, &ru) == 0) return loft_crt_cpu_ms(&ru);
#endif
    return 0;
}

#if defined(_WIN32)
#include <fcntl.h>
#include <io.h>
#include <sys/stat.h>
#endif

/* What this program and those it starts write to the error stream goes to the file `path` until
 * `loft_crt_errors_back`.  0 where it cannot. */
static int loft_crt_errors_kept = -1;
int64_t loft_crt_errors_to(const char *path, int64_t len) {
#if defined(__wasi__) || defined(__EMSCRIPTEN__)
    (void) path;
    (void) len;
    return 0;
#else
    char at[4096];
    if (loft_crt_errors_kept >= 0 || len <= 0 || len >= (int64_t) sizeof at) return 0;
    memcpy(at, path, (size_t) len);
    at[len] = 0;
    fflush(stderr);
#if defined(_WIN32)
    int to = _open(at, _O_WRONLY | _O_CREAT | _O_TRUNC | _O_BINARY | _O_NOINHERIT, _S_IREAD | _S_IWRITE);
    if (to < 0) return 0;
    loft_crt_errors_kept = _dup(2);
    if (loft_crt_errors_kept < 0 || _dup2(to, 2) != 0) {
#else
    int to = open(at, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    if (to < 0) return 0;
    loft_crt_errors_kept = fcntl(2, F_DUPFD_CLOEXEC, 3);
    if (loft_crt_errors_kept < 0 || dup2(to, 2) < 0) {
#endif
        close(to);
        if (loft_crt_errors_kept >= 0) close(loft_crt_errors_kept);
        loft_crt_errors_kept = -1;
        return 0;
    }
    close(to);
    return 1;
#endif
}

void loft_crt_errors_back(void) {
#if !defined(__wasi__) && !defined(__EMSCRIPTEN__)
    if (loft_crt_errors_kept < 0) return;
    fflush(stderr);
#if defined(_WIN32)
    _dup2(loft_crt_errors_kept, 2);
#else
    dup2(loft_crt_errors_kept, 2);
#endif
    close(loft_crt_errors_kept);
    loft_crt_errors_kept = -1;
#endif
}

/* Is what this program writes to its error stream shown by a terminal? */
int64_t loft_crt_error_is_terminal(void) {
#if defined(_WIN32)
    HANDLE h_err = GetStdHandle(STD_ERROR_HANDLE);
    DWORD mode = 0;
    return h_err && h_err != INVALID_HANDLE_VALUE && GetConsoleMode(h_err, &mode) != 0;
#else
    return isatty(2) != 0;
#endif
}

#include "crt_win_console.h"

#if !defined(_WIN32)
#include <sys/ioctl.h>
#include <termios.h>
#endif

/* The next byte of this program's input, waited for; -1 at its end. */
int64_t loft_crt_input_byte(void) {
#if defined(_WIN32)
    return loft_win_input_byte();
#else
    unsigned char c;
    ssize_t n;
    do n = read(0, &c, 1);
    while (n < 0 && errno == EINTR);
    return n == 1 ? c : -1;
#endif
}

#if !defined(_WIN32) && !defined(__wasi__)
#include <poll.h>
#endif

/* Is there input to be read, or its end, without a wait? */
int64_t loft_crt_input_waiting(void) {
#if defined(_WIN32)
    return loft_win_input_waiting();
#elif defined(__wasi__) || defined(__EMSCRIPTEN__)
    return 0;
#else
    struct pollfd in = { 0, POLLIN, 0 };
    return poll(&in, 1, 0) > 0;
#endif
}

#if !defined(_WIN32) && !defined(__wasi__) && !defined(__EMSCRIPTEN__)
static volatile sig_atomic_t loft_crt_sigint_seen = 0;
static int loft_crt_sigint_armed = 0;
static void (*loft_crt_prev_sigint)(int) = SIG_DFL;

static void loft_crt_on_sigint(int sig) {
    (void) sig;
    loft_crt_sigint_seen = 1;
}
#endif

/* Catch Ctrl-C at an interactive console so a running debugged program pauses instead of dying. */
void loft_crt_watch_interrupt(int64_t on) {
#if defined(_WIN32)
    loft_win_watch_interrupt(on);
#elif !defined(__wasi__) && !defined(__EMSCRIPTEN__)
    if (on) {
        if (!loft_crt_sigint_armed) {
            loft_crt_sigint_seen = 0;
            loft_crt_prev_sigint = signal(SIGINT, loft_crt_on_sigint);
            loft_crt_sigint_armed = 1;
        }
    } else if (loft_crt_sigint_armed) {
        signal(SIGINT, loft_crt_prev_sigint);
        loft_crt_sigint_armed = 0;
        loft_crt_sigint_seen = 0;
    }
#else
    (void) on;
#endif
}

int64_t loft_crt_take_interrupt(void) {
#if defined(_WIN32)
    return loft_win_take_interrupt();
#elif !defined(__wasi__) && !defined(__EMSCRIPTEN__)
    if (loft_crt_sigint_seen) {
        loft_crt_sigint_seen = 0;
        return 1;
    }
    return 0;
#else
    return 0;
#endif
}

/* ── A debugged program's output, and stepping back ── */

/* While output is held back, descriptor 1 is a file of no name and this is where it led before. */
static FILE *loft_crt_held_out = 0;
static int loft_crt_true_out = -1;

#if defined(_WIN32)
#define loft_crt_dup _dup
#define loft_crt_dup2 _dup2
#define loft_crt_fileno _fileno
#define loft_crt_lseek _lseek
#define loft_crt_read _read
#elif !defined(__wasi__)
#define loft_crt_dup dup
#define loft_crt_dup2 dup2
#define loft_crt_fileno fileno
#define loft_crt_lseek lseek
#define loft_crt_read read
#endif

/* From here on what is written is held back, for `loft_crt_held_take`; whether it is. */
int64_t loft_crt_hold_output(void) {
#if defined(__wasi__)
    return 0;
#else
    if (loft_crt_held_out) return 1;
#if defined(_WIN32)
    /* MSVCRT `tmpfile()` attempts to create `\sxxx` in the root of the current drive (`C:\`),
     * failing with `EACCES` for non-elevated users; open a delete-on-close binary temp file in
     * the user's own temp directory instead so `loft dap` and `loft debug --rpc` always capture
     * debugged stdout on Windows. */
    char tdir[MAX_PATH], tpath[MAX_PATH];
    DWORD dlen = GetTempPathA((DWORD) sizeof tdir, tdir);
    if (dlen == 0 || dlen >= sizeof tdir || GetTempFileNameA(tdir, "lft", 0, tpath) == 0) return 0;
    HANDLE h = CreateFileA(tpath, GENERIC_READ | GENERIC_WRITE,
                           FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, 0,
                           CREATE_ALWAYS, FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE, 0);
    if (h == INVALID_HANDLE_VALUE) return 0;
    int hfd = _open_osfhandle((intptr_t) h, _O_RDWR | _O_BINARY);
    if (hfd < 0) { CloseHandle(h); return 0; }
    FILE *f = _fdopen(hfd, "w+b");
    if (!f) { _close(hfd); return 0; }
#else
    FILE *f = tmpfile();
    if (!f) return 0;
#endif
    fflush(stdout);
    loft_crt_true_out = loft_crt_dup(1);
    if (loft_crt_true_out < 0 || loft_crt_dup2(loft_crt_fileno(f), 1) < 0) {
        fclose(f);
        return 0;
    }
    loft_crt_held_out = f;
    return 1;
#endif
}

/* How many bytes are held back; `out` is given them, and they are held no longer, where it takes all. */
int64_t loft_crt_held_take(char *out, int64_t cap) {
#if defined(__wasi__)
    (void) out;
    (void) cap;
    return 0;
#else
    if (!loft_crt_held_out) return 0;
    fflush(stdout);
    /* (Descriptor 1 shares its place in the file with the one behind `loft_crt_held_out`, so the file is
     * read by descriptor: the stream would put the place back to where its own buffer ends.) */
    int64_t n = (int64_t) loft_crt_lseek(1, 0, SEEK_END);
    if (n <= 0 || cap < n) return n > 0 ? n : 0;
    if (loft_crt_lseek(1, 0, SEEK_SET) != 0) return 0;
    int64_t got = 0;
    int from = loft_crt_fileno(loft_crt_held_out);
    while (got < n) {
        int64_t part = (int64_t) loft_crt_read(from, out + got, (unsigned) (n - got));
        if (part <= 0) break;
        got += part;
    }
#if defined(_WIN32)
    if (_chsize(1, 0) != 0) return got;
#else
    if (ftruncate(1, 0) != 0) return got;
#endif
    loft_crt_lseek(1, 0, SEEK_SET);
    return got;
#endif
}

/* Written where output led before it was held back. */
void loft_crt_tell_past(const char *t, int64_t n) {
    int to = loft_crt_true_out >= 0 ? loft_crt_true_out : 1;
    if (to == 1) fflush(stdout);
    while (n > 0) {
#if defined(_WIN32)
        int done = _write(to, t, (unsigned) n);
#else
        ssize_t done = write(to, t, (size_t) n);
        if (done < 0 && errno == EINTR) continue;
#endif
        if (done <= 0) return;
        t += done;
        n -= done;
    }
}

#include "crt_reverse.h"

/* The columns of the terminal this program is typed at, 80 for one that does not say; 0 for no terminal. */
int64_t loft_crt_input_columns(void) {
#if defined(_WIN32)
    return loft_win_input_columns();
#else
    struct winsize w;
    if (!isatty(0) || !isatty(2)) return 0;
    if (ioctl(2, TIOCGWINSZ, &w) != 0 || w.ws_col == 0) return 80;
    return w.ws_col;
#endif
}

/* Take each key as it is pressed (`on`), or give the terminal back as it was.  1 when that is so. */
int64_t loft_crt_input_keys(int64_t on) {
#if defined(_WIN32)
    return loft_win_input_keys(on);
#else
    static struct termios was;
    static int held = 0;
    if (!on) {
        if (held) tcsetattr(0, TCSADRAIN, &was);
        held = 0;
        return 1;
    }
    if (held) return 1;
    if (tcgetattr(0, &was) != 0) return 0;
    struct termios raw = was;
    raw.c_lflag &= ~(tcflag_t) (ICANON | ECHO | ISIG | IEXTEN);
    raw.c_iflag &= ~(tcflag_t) (IXON | ICRNL | INLCR);
    raw.c_cc[VMIN] = 1;
    raw.c_cc[VTIME] = 0;
    held = tcsetattr(0, TCSADRAIN, &raw) == 0;
    return held;
#endif
}

int64_t loft_crt_chmod_exec(const char *path, int64_t plen) {
    if (!path || plen <= 0 || plen >= 4096) return 0;
#if defined(_WIN32)
    (void) path;
    (void) plen;
    return 1;
#else
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
    return chmod(pb, 0755) == 0 ? 1 : 0;
#endif
}

/* `cache_safe_to_execute`: a file loft kept for itself and will run or link — a file and no link,
 * this user's own, closed to everybody else, and without the bits that lend its owner's rights.
 * Windows keeps no such bits: a file that is no link. */
int64_t loft_crt_own_file(const char *path, int64_t plen) {
    if (!path || plen <= 0 || plen >= 4096) return 0;
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
#if defined(_WIN32)
    DWORD at = GetFileAttributesA(pb);
    return at != INVALID_FILE_ATTRIBUTES && !(at & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT));
#else
    struct stat st;
    return lstat(pb, &st) == 0 && S_ISREG(st.st_mode) && st.st_uid == geteuid() && (st.st_mode & 06077) == 0;
#endif
}

/* A kept file was used now: how recently each was decides which of them go (`lil_kept_file::bound`). */
void loft_crt_touch(const char *path, int64_t plen) {
    if (!path || plen <= 0 || plen >= 4096) return;
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
#if defined(_WIN32)
    HANDLE h = CreateFileA(pb, FILE_WRITE_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, 0, OPEN_EXISTING, 0, 0);
    if (h != INVALID_HANDLE_VALUE) {
        FILETIME t;
        GetSystemTimeAsFileTime(&t);
        SetFileTime(h, 0, 0, &t);
        CloseHandle(h);
    }
#else
    if (utimensat(AT_FDCWD, pb, 0, 0) != 0) { /* (A cache on a read-only disk keeps its order.) */ }
#endif
}

/* ── A listener for this machine alone (`loft debug --serve`), one connection at a time ── */

/* A socket at `port` of 127.0.0.1 that connections come to, -1 when there is none to be had; `why` is
 * then given the reason, `cap` bytes at most. */
int64_t loft_crt_listen(int64_t port, char *why, int64_t cap) {
    loft_cx *cx = &loft_main_cx;
#if defined(LOFT_NET) || !defined(__wasi__)
    loft_sock_ready(cx);
    int fd = loft_sock_open(cx, AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons((uint16_t) port);
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (fd >= 0) loft_sock_listener_addr(cx, fd);
    uint64_t bt0 = loft_net_prof_enabled() ? loft_net_prof_mono_us() : 0;
    int bound = fd >= 0 ? loft_sock_bind_listen(cx, fd, (struct sockaddr *) &a, sizeof a, 16) : -1;
    if (loft_net_prof_enabled()) {
        loft_net_prof_record("listener/bind", loft_net_prof_mono_us() - bt0,
                             bound == 0 ? LOFT_NP_OK : LOFT_NP_FAILED, 0, 0);
    }
    if (fd >= 0 && bound == 0) {
        loft_sock_cloexec(cx, fd);
        return fd;
    }
    int e = loft_sock_error(cx);
    if (cap > 0) {
#if defined(_WIN32)
        char msg[256];
        DWORD mn = FormatMessageA(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                                  0, (DWORD) e, 0, msg, (DWORD) sizeof msg, 0);
        while (mn > 0 && (msg[mn - 1] == '\r' || msg[mn - 1] == '\n' || msg[mn - 1] == ' ')) msg[--mn] = 0;
        snprintf(why, (size_t) cap, "%s (os error %d)", mn > 0 ? msg : "socket bind failed", e);
#else
        snprintf(why, (size_t) cap, "%s (os error %d)", strerror(e), e);
#endif
    }
    if (fd >= 0) loft_sock_close(cx, fd);
#endif
    return -1;
}

/* The next connection, waited for; -1 when the listener gives none. */
int64_t loft_crt_accept(int64_t fd) {
    loft_cx *cx = &loft_main_cx;
    int prof = loft_net_prof_enabled();
    uint64_t t0 = prof ? loft_net_prof_mono_us() : 0;
    int c;
    do c = loft_sock_accept(cx, (int) fd);
    while (c < 0 && loft_sock_interrupted(cx));
    if (prof) {
        loft_net_prof_record("serve/accept", loft_net_prof_mono_us() - t0,
                             c >= 0 ? LOFT_NP_OK : LOFT_NP_FAILED, 0, 0);
    }
    if (c >= 0) loft_sock_cloexec(cx, c);
    return c;
}

/* `n` bytes of a connection, waited for; how many there were before its end.  No more is taken than is
 * asked for. */
int64_t loft_crt_receive(int64_t fd, char *out, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    int prof = loft_net_prof_enabled();
    uint64_t t0 = prof ? loft_net_prof_mono_us() : 0;
    int64_t got = 0;
    long last_k = 0;
    while (got < n) {
        long k = loft_sock_recv(cx, (int) fd, out + got, (size_t) (n - got), 0);
        if (k < 0 && loft_sock_interrupted(cx)) continue;
        last_k = k;
        if (k <= 0) break;
        got += k;
    }
    if (prof) {
        int outc = (got > 0 || n == 0 || last_k == 0) ? LOFT_NP_OK
                 : (loft_sock_would_block(cx) ? LOFT_NP_TIMED_OUT : LOFT_NP_FAILED);
        loft_net_prof_record("serve/ws_read", loft_net_prof_mono_us() - t0, outc, 0, (uint64_t) got);
    }
    return got;
}

/* Whether all `n` bytes went into the connection. */
int64_t loft_crt_send(int64_t fd, const char *p, int64_t n) {
    loft_cx *cx = &loft_main_cx;
    int prof = loft_net_prof_enabled();
    uint64_t t0 = prof ? loft_net_prof_mono_us() : 0;
    int64_t total = n > 0 ? n : 0;
    while (n > 0) {
#if defined(MSG_NOSIGNAL)
        long k = loft_sock_send(cx, (int) fd, p, (size_t) n, MSG_NOSIGNAL);
#else
        long k = loft_sock_send(cx, (int) fd, p, (size_t) n, 0);
#endif
        if (k < 0 && loft_sock_interrupted(cx)) continue;
        if (k <= 0) {
            if (prof) {
                int outc = k < 0 && loft_sock_would_block(cx) ? LOFT_NP_TIMED_OUT : LOFT_NP_FAILED;
                loft_net_prof_record("serve/ws_write", loft_net_prof_mono_us() - t0, outc, 0, (uint64_t) (total - n));
            }
            return 0;
        }
        p += k;
        n -= k;
    }
    if (prof) {
        loft_net_prof_record("serve/ws_write", loft_net_prof_mono_us() - t0, LOFT_NP_OK, 0, (uint64_t) total);
    }
    return 1;
}

void loft_crt_hang_up(int64_t fd) { loft_sock_close(&loft_main_cx, (int) fd); }

/* This run's debug token (`@C172`), 0 bytes when none can be had; `out` holds 129. */
int64_t loft_crt_debug_token(char *out) {
    const char *t = loft_eh_debug_token(&loft_main_cx);
    if (!t) return 0;
    strcpy(out, t);
    return (int64_t) strlen(t);
}

/* Whether the first line of a request names that token. */
int64_t loft_crt_admits(const char *head, int64_t n) { return loft_eh_admits(&loft_main_cx, head, (size_t) n); }

/* What a WebSocket's key is answered with, 28 bytes. */
void loft_crt_accept_key(const char *key, int64_t n, char *out) {
    char all[29];
    loft_ws_accept_key(&loft_main_cx, key, (size_t) n, all);
    memcpy(out, all, 28);
}

/* What this program and those it starts write goes to the end of `path`, until `loft_crt_own_output`. */
static int loft_crt_lent[2] = { -1, -1 };
int64_t loft_crt_lend_output(const char *path, int64_t plen) {
#if defined(__wasi__)
    (void) path;
    (void) plen;
    return 0;
#else
    if (!path || plen <= 0 || plen >= 4096 || loft_crt_lent[0] >= 0) return 0;
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
    FILE *f = fopen(pb, "ab");
    if (!f) return 0;
    fflush(0);
    for (int i = 0; i < 2; i++) {
        loft_crt_lent[i] = loft_crt_dup(i + 1);
        loft_crt_dup2(loft_crt_fileno(f), i + 1);
    }
    fclose(f);
    return 1;
#endif
}

void loft_crt_own_output(void) {
#if !defined(__wasi__)
    fflush(0);
    for (int i = 0; i < 2; i++) {
        if (loft_crt_lent[i] < 0) continue;
        loft_crt_dup2(loft_crt_lent[i], i + 1);
#if defined(_WIN32)
        _close(loft_crt_lent[i]);
#else
        close(loft_crt_lent[i]);
#endif
        loft_crt_lent[i] = -1;
    }
#endif
}

/* The file `path` leads to, past every link: its length, 0 when there is none; `out` holds 4096. */
int64_t loft_crt_real_path(const char *path, int64_t plen, char *out) {
    if (!path || plen <= 0 || plen >= 4096) return 0;
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
#if defined(_WIN32)
    HANDLE h = CreateFileA(pb, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, 0, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, 0);
    if (h == INVALID_HANDLE_VALUE) return 0;
    char all[4096];
    DWORD n = GetFinalPathNameByHandleA(h, all, sizeof all, 0);
    CloseHandle(h);
    if (n == 0 || n >= sizeof all) return 0;
    /* (What it answers starts with the prefix of a path that is taken as it stands.) */
    size_t skip = strncmp(all, "\\\\?\\UNC", 7) == 0 ? 0 : strncmp(all, "\\\\?\\", 4) == 0 ? 4 : 0;
    int64_t len = (int64_t) (n - skip);
    for (int64_t i = 0; i < len; i++) out[i] = all[skip + (size_t) i] == '\\' ? '/' : all[skip + (size_t) i];
    return len;
#elif defined(__wasi__)
    memcpy(out, pb, (size_t) plen);
    return plen;
#else
    char *real = realpath(pb, 0);
    if (!real) return 0;
    size_t n = strlen(real);
    if (n >= 4096) n = 0;
    memcpy(out, real, n);
    free(real);
    return (int64_t) n;
#endif
}

/* 1 on Windows. */
int64_t loft_crt_windows(void) {
#if defined(_WIN32)
    return 1;
#else
    return 0;
#endif
}

/* `platform::private_temp_dir` into `out` (4096 bytes): its length. */
int64_t loft_crt_private_temp(char *out) {
    loft_text t = loft_private_temp_dir(&loft_main_cx);
    size_t n = t.len < 4096 ? t.len : 0;
    memcpy(out, t.p, n);
    loft_text_free(&loft_main_cx, &t);
    return (int64_t) n;
}

/* May this user put a file in the directory `path`?  Tried with one that is gone again, since a mode
 * says nothing of a read-only file system; and quietly, since the caller has another place to ask of. */
int64_t loft_crt_takes_files(const char *path, int64_t plen) {
    if (!path || plen <= 0 || plen >= 4096) return 0;
    char pb[4096 + 64];
#if defined(_WIN32)
    snprintf(pb, sizeof pb, "%.*s/.try-%lu", (int) plen, path, (unsigned long) GetCurrentProcessId());
    HANDLE h = CreateFileA(pb, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_ALWAYS, FILE_FLAG_DELETE_ON_CLOSE, NULL);
    if (h == INVALID_HANDLE_VALUE) return 0;
    CloseHandle(h);
#else
    snprintf(pb, sizeof pb, "%.*s/.try-%ld", (int) plen, path, (long) getpid());
    /* A file of this name is one a stopped run left, or a link another user put there: it goes, and the new
     * one is made here or not at all. */
    unlink(pb);
    int fd = open(pb, O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd < 0) return 0;
    close(fd);
    unlink(pb);
#endif
    return 1;
}

/* `tighten_cache_binary`: a kept file is its owner's alone. */
int64_t loft_crt_close_file(const char *path, int64_t plen) {
    if (!path || plen <= 0 || plen >= 4096) return 0;
#if defined(_WIN32)
    return 1;
#else
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
    return chmod(pb, 0700) == 0;
#endif
}

#if defined(LOFT_POSIX)
#include <fcntl.h>
#include <sys/file.h>
#endif

/* This process's number: no other process that runs now has it. */
int64_t loft_crt_process_id(void) {
#if defined(_WIN32)
    return (int64_t) GetCurrentProcessId();
#elif defined(LOFT_POSIX)
    return (int64_t) getpid();
#else
    return 0;
#endif
}

/* `n` (at most 32) bytes of the system's own chance in a new file only its owner reads: the file is made
 * closed, so there is no moment another could look, and one that is there is left alone.  1, or 0 when it
 * cannot be made.  Windows has no such file mode and answers 0. */
int64_t loft_crt_secret_file(const char *path, int64_t plen, int64_t n) {
#if defined(_WIN32)
    (void) path;
    (void) plen;
    (void) n;
    return 0;
#else
    if (!path || plen <= 0 || plen >= 4096 || n < 1 || n > 32) return 0;
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
    unsigned char secret[32];
    int from = open("/dev/urandom", O_RDONLY);
    if (from < 0) return 0;
    int64_t got = 0;
    while (got < n) {
        ssize_t r = read(from, secret + got, (size_t) (n - got));
        if (r <= 0) break;
        got += r;
    }
    close(from);
    if (got < n) return 0;
    int to = open(pb, O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (to < 0) return 0;
    int whole = write(to, secret, (size_t) n) == (ssize_t) n;
    whole = close(to) == 0 && whole;
    if (!whole) unlink(pb);
    return whole;
#endif
}

/* One build's claim on a file it is about to make, so that another build waits for it instead of
 * making it too: a handle the system gives back when the process ends, however it ends, so the
 * file a killed build leaves claims nothing.  Answers the handle, -1 while another build holds the
 * claim (after waiting `wait_ms`), -2 where there is none to be had: the file is then made as
 * with no other build. */
int64_t loft_crt_claim(const char *path, int64_t plen, int64_t wait_ms) {
    if (!path || plen <= 0 || plen >= 4096) return -2;
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
#if defined(_WIN32)
    HANDLE h = CreateFileA(pb, GENERIC_WRITE, 0, NULL, OPEN_ALWAYS, FILE_FLAG_DELETE_ON_CLOSE, NULL);
    if (h != INVALID_HANDLE_VALUE) return (int64_t) (intptr_t) h;
    DWORD why = GetLastError();
    if (why != ERROR_SHARING_VIOLATION && why != ERROR_ACCESS_DENIED) return -2;
    if (wait_ms > 0) Sleep((DWORD) wait_ms);
    return -1;
#elif defined(LOFT_POSIX)
    int fd = open(pb, O_WRONLY | O_CREAT | O_CLOEXEC, 0600);
    if (fd < 0) return -2;
    int held = 1;
    if (flock(fd, LOCK_EX | LOCK_NB) == 0) {
        /* The file the last holder deleted between the open and the lock claims nothing: the next
         * build makes it again and claims that one. */
        struct stat mine, named;
        if (fstat(fd, &mine) == 0 && stat(pb, &named) == 0 && mine.st_ino == named.st_ino && mine.st_dev == named.st_dev) return fd;
    } else {
        held = errno == EWOULDBLOCK || errno == EINTR;
    }
    close(fd);
    if (!held) return -2;
    if (wait_ms > 0) {
        struct timespec t = {(time_t) (wait_ms / 1000), (long) (wait_ms % 1000) * 1000000L};
        nanosleep(&t, NULL);
    }
    return -1;
#else
    (void) wait_ms;
    return -2;
#endif
}

/* Let the claim `h` on `path` go: the file first, while it is still held. */
void loft_crt_unclaim(int64_t h, const char *path, int64_t plen) {
    if (h < 0 || !path || plen <= 0 || plen >= 4096) return;
#if defined(_WIN32)
    CloseHandle((HANDLE) (intptr_t) h);
#elif defined(LOFT_POSIX)
    char pb[4096];
    memcpy(pb, path, (size_t) plen);
    pb[plen] = '\0';
    unlink(pb);
    close((int) h);
#endif
}
/* The process this is, and whether `pid` is one that runs: asked before what a process left behind is
 * thrown away.  0 and what lies past a process id name none, and are never asked: to `kill` they are a
 * group.  One that may not be signalled runs. */
#if defined(_WIN32)
#include <process.h>
int64_t loft_crt_own_pid(void) { return (int64_t) _getpid(); }
int64_t loft_crt_pid_alive(int64_t pid) {
    if (pid <= 0 || pid > INT64_C(0xffffffff)) return 0;
    HANDLE h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, (DWORD) pid);
    if (!h) return GetLastError() == ERROR_ACCESS_DENIED;
    DWORD code = 0;
    int runs = !GetExitCodeProcess(h, &code) || code == STILL_ACTIVE;
    CloseHandle(h);
    return runs;
}
#elif defined(__wasi__)
int64_t loft_crt_own_pid(void) { return 1; }
int64_t loft_crt_pid_alive(int64_t pid) { (void) pid; return 1; }
#else
int64_t loft_crt_own_pid(void) { return (int64_t) getpid(); }
int64_t loft_crt_pid_alive(int64_t pid) {
    if (pid <= 0 || pid > INT32_MAX) return 0;
    return kill((pid_t) pid, 0) == 0 || errno == EPERM;
}
#endif
#include "crt_placement.h"
