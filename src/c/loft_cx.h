/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * The store context (@PLN226): everything a thread of a loft program keeps of its own — its
 * store table, its frames, its fault and test jumps, its scratch — in one struct, handed to every
 * function as its first argument `cx`, as the rustc writer hands its `Stores` cell.  The main
 * thread's is `loft_main_cx`; a `par` worker's is made by the thread that starts it
 * (`loft_par_job_init`), and a worker reaches the stores it shares with that thread only through
 * its own table.  Nothing here is a thread-local (`@FR-C-Own`, `@FR-C-Shared`): a thread-local
 * taxes every store retrieval across sequential code on `par`'s behalf, and building the worker's
 * context on the starter keeps worker-creation cost measurable on the initiator rather than buried
 * inside the workers' own algorithms.
 *
 * It comes right after `loft_cc.h` in every unit (and after `loft_width.h`, whose `loft_word` it
 * names), and holds by value only the types defined here; a field that points to a runtime type
 * names its struct tag, which the runtime defines later. */
#ifndef LOFT_CX_H
#define LOFT_CX_H
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* Every function that reaches a thread's state takes its context first, as `cx`, and passes it
 * on: nothing reaches that state any other way. */
typedef struct loft_cx loft_cx;
/* `loft_vc_prepare`: one field of a struct that the load walk visits — its place in the record,
 * its type and what the walk does with it (`LOFT_VC_TEXT` or `LOFT_VC_WALK`). */
typedef struct { uint32_t pos; uint16_t type; uint16_t target; uint16_t group; uint8_t kind; } loft_vc_field;
/* The field a value is the whole of: field `field` (from 1) of struct value `value`, in the
 * linked group `group` of that struct, whose collections share their elements.  All 0 for a
 * value that is no field, or whose field is in no group. */
typedef struct { uint32_t value; uint16_t group, field; } loft_vc_place;

typedef struct { const char *p; size_t len; } loft_str;
typedef struct { char *p; size_t len; size_t cap; } loft_text;

/* A reference (`DbRef`).  The trailing pad makes it 16 bytes, so `rec` and `pos` travel in
 * separate eightbytes of the calling convention: at 12 bytes gcc passes `store_nr|rec` and
 * `pos` in two registers, spills them as an 8-byte and a 4-byte store, and reloads `rec|pos`
 * with one 8-byte load spanning both — a store-forwarding stall on every reference a call
 * takes.  The pad is never read; a positional initialiser leaves it zero.  Measured over the
 * library benches: gcc −3 % (cbor decode −35 %), clang neutral (@PLN210 P1). */
typedef struct { uint16_t store_nr; uint32_t rec; uint32_t pos; uint32_t pad_; } loft_ref;

#ifndef LOFT_NO_JUMPS
#include <setjmp.h>
/* MinGW-w64 on 64-bit Windows spells `setjmp(b)` as `_setjmp(b, <frame>)`, which makes the
 * `longjmp` out of a failed test run Windows' SEH unwind through every frame in between — and
 * that unwind faults on frames gcc optimised (2121's halted tests, strict build, -O1: a jump to
 * nowhere; -O0, `-fno-inline` or a null frame: right).  A null frame is MinGW's own way to ask
 * for the plain register restore every other platform's `longjmp` does; no loft frame has a
 * destructor for the unwind to run. */
#if defined(__MINGW32__) && defined(_WIN64)
#undef setjmp
#define setjmp(b) _setjmp((b), NULL)
#endif
#define LOFT_JMP_BUF jmp_buf
#define LOFT_LONGJMP(b) longjmp(b, 1)
#else
/* A unit that runs no test and binds no lazy collection never jumps (`LOFT_NO_JUMPS`, a browser
 * page's module): wasm has setjmp only through its exception-handling proposal, which asyncify
 * cannot carry, so the unit holds no jump buffer at all and these sites are unreachable. */
typedef struct { int unused; } loft_no_jmp_buf;
#define LOFT_JMP_BUF loft_no_jmp_buf
#define LOFT_LONGJMP(b) abort()
#endif

/* `stack_trace()` reads the frames, so a unit that reaches it keeps them in every build; any
 * other unit keeps them where the build asks for the call chain a fault prints
 * (`-DLOFT_CALL_CHAIN`, the semantics tier) and compiles the pushes away where it does not. */
#if (defined(LOFT_FRAMES) || defined(LOFT_LEAK_SITES) || defined(LOFT_STRICT_STORES) || defined(LOFT_STORE_REPORT) || defined(LOFT_DOUBLE_FREE) \
     || defined(LOFT_ALLOC_TRACE)) \
    && !defined(LOFT_CALL_CHAIN)
#define LOFT_CALL_CHAIN 1
#endif

#define LOFT_TP_CLASSES 9
/* A class's pool holds LOFT_TP_DEPTH blocks, and deepens past that (`loft_tp_deepen`) while its
 * blocks stay within LOFT_TP_GROW_BYTES: a small class may keep as many blocks as a recursion
 * holds at once. */
#define LOFT_TP_DEPTH 32
#define LOFT_TP_GROW_BYTES ((size_t) 16 << 10)
/* The kept blocks (`loft_keep_take`): at most this many, of at most this many bytes together. */
#define LOFT_KEEP_SLOTS 16
#define LOFT_KEEP_BYTES ((size_t) 16 << 20)

#define LOFT_TA_BASE 65536

#define LOFT_SLICE_POOL 16

/* `Store::parse_errors`: what the parse that built a store's root reported, by store. */
typedef struct loft_perrs { loft_text *e; size_t n; uint16_t tp; } loft_perrs;

/* A connection: its socket, and its TLS session once one is set up (`loft_https.h`). */
typedef struct {
    int fd;
    void *tls; /* a `struct loft_tls *` once `loft_stream_tls` succeeded */
} loft_stream;

/* The index's descent hints (`loft_btree.h`). */
#define LOFT_BT_HINTS 4
typedef struct { uint16_t store_nr; uint32_t arena, rec, pos; } loft_bt_hint;

/* A stored image's check: no store owns the walk (`loft_image.h`). */
#define LOFT_VC_LIVE (-2L)

#ifdef LOFT_HOSTED
/* One local of the routine, offered to the interpreter by name: kind 0 integer, 1 float,
 * 2 text, 3 reference, 4 boolean or plain enum, 5 single. */
typedef struct {
    const char *name;
    uint32_t kind, rs;
    loft_word bits;
    const char *p;
    size_t len;
    uint32_t rr, rp;
} loft_ho_entry;
#endif

typedef void (*loft_show1_fn)(loft_cx *, loft_text *, loft_ref, int, int);

/* A block of the `par` text slab (`loft_par_text_in`): its bytes follow the header. */
typedef struct loft_slab_blk { struct loft_slab_blk *prev; size_t cap, used; } loft_slab_blk;

/* What a `par` worker's context allocates from — its text pool, its kept blocks, its arena's
 * base block — handed back to the context that started it at the job's end and handed to the
 * worker in the same place of the next loop (plans/244 C3, `loft_cx_alloc_out`): free memory,
 * no value, read by the starter only after the join (`@FR-C-Own`, `@FR-C-Adopt`). */
/* What each site — a source file and line — logged from one context, by its hash
 * (`loft_log_admit`).  A `par` worker's goes to its starter at the join. */
typedef struct {
    struct loft_log_rate *at;
    uint32_t n, cap;
} loft_log_counts;

typedef struct loft_cx_alloc {
    char **tp_blocks[LOFT_TP_CLASSES];
    unsigned tp_n[LOFT_TP_CLASSES], tp_cap[LOFT_TP_CLASSES];
    void *keep_p[LOFT_KEEP_SLOTS + 1];
    size_t keep_size[LOFT_KEEP_SLOTS + 1];
    unsigned keep_n;
    size_t keep_bytes;
    uint64_t *ta_base;
} loft_cx_alloc;

struct loft_cx {
    /* the text pool (`loft_text.h`): per class, a heap array of `tp_cap` slots, `tp_n` used */
    char **tp_blocks[LOFT_TP_CLASSES];
    unsigned tp_n[LOFT_TP_CLASSES], tp_cap[LOFT_TP_CLASSES];
    /* the kept blocks (`loft_text.h`); one slot more than the bound while a give settles */
    void *keep_p[LOFT_KEEP_SLOTS + 1];
    size_t keep_size[LOFT_KEEP_SLOTS + 1];
    unsigned keep_n;
    size_t keep_bytes;
    int no_park;
    /* the store table (`loft_store.h`) */
    struct loft_store_t *stores;
    uint32_t nstores;
    uint64_t stores_allocated;
    const struct loft_store_t *hint_table;
    uint32_t hint;
    uint64_t hgen_next;
    uint64_t heap_total;
#if defined(LOFT_ALLOC_TRACE)
    uint32_t trace_worker;
    char trace_name_buf[48];
#endif
    /* the runtime (`loft_rt.h`) */
    LOFT_JMP_BUF test_jmp;
    int in_test;
    loft_text fail_msg;
    /* `LOFT_HALT_RELEASE`'s held frames.  Present whether or not a unit defines it: a unit's
     * text defines it (a test program, a lazy driver), and the units of one link, built apart
     * (@PLN249), must agree on every offset of this struct. */
    struct loft_held_frame *held;
    size_t nheld;
    size_t capheld;
    size_t lazy_held_floor;
    LOFT_JMP_BUF *lazy_jmp;
    loft_text lazy_fault;
#if defined(LOFT_CALL_CHAIN)
    struct loft_frame *frames;
    size_t nframes;
    size_t capframes;
    size_t frames_floor;
#endif
#if defined(LOFT_CALL_CHAIN) && defined(LOFT_ALLOC_TRACE)
    uint32_t trace_last_site;
#endif
#if !defined(LOFT_CALL_CHAIN) && defined(LOFT_HOSTED)
    uint32_t hdepth;
#elif !defined(LOFT_CALL_CHAIN) && defined(LOFT_MAX_CALL_DEPTH)
    uint32_t cdepth;  /* the lean tier's call depth (`cr_call_push_lean`) */
#endif
#if (defined(LOFT_STRICT_STORES) || defined(LOFT_DOUBLE_FREE) || defined(LOFT_STORE_REPORT))
    struct loft_free_site *freed_at;
    uint32_t nfreed_at;
#endif
#if defined(LOFT_STRICT_STORES) || defined(LOFT_STORE_REPORT)
    uint32_t strict_floor;
#endif
#if defined(LOFT_LEAK_SITES)
    struct loft_leak_site *sites;
    uint32_t nsites;
#endif
#if defined(LOFT_HOSTED)
    void *host_stores;
    uint32_t br_hdepth;
    int ho_off;
    loft_ho_entry hov[256];
    uint32_t nhov;
    loft_text br_answer;  /* a bridge call's text answer, held until the next (`hosted.rs`) */
    loft_text gen_text;   /* a generator step's text value (`loft_shared_gen_next`) */
#endif
    struct loft_evac *evacs;
    uint32_t nevacs;
    uint32_t evac_cap;
    /* the transient arena's first block, LOFT_TA_BASE bytes, allocated by the first transient
     * value the thread builds: a context the thread makes for every worker stays small */
    uint64_t *ta_base;
    size_t ta_top;
    struct loft_ta_blk *ta_spill;
    loft_ref sp_ref[LOFT_SLICE_POOL];
    uint8_t sp_used[LOFT_SLICE_POOL];
    int sp_n;
    struct loft_gen_slot *gens;
    uint32_t ngens;
    loft_ref **park_slots;
    uint32_t npark_slots;
    uint32_t park_slots_cap;
    struct loft_child_job *child_jobs;
    size_t child_njobs;
    size_t child_cap;
    int child_depth;
    /* `@FR-F-Render-Child` — how many nesting levels a walk that recurses per level is in
     * (`loft_deep_call`). */
    uint32_t deep_level;
    /* How many records with group views a copy is inside (`loft_copy_element`). */
    int copy_eager;
    struct loft_show_closer *closers;
    size_t nclosers;
    size_t closers_cap;
    loft_show1_fn tail_fn;
    loft_ref tail_ref;
    int tail_ind;
    int rr_on;
    loft_text rr_path;  /* "/leaves/1": the pointer without its '#' */
    size_t *rr_marks;  /* the path's length before each push */
    size_t rr_nmarks;
    size_t rr_cmarks;
    struct loft_rr_place *rr_at;  /* a record's pointer, in cx->rr_pool */
    size_t rr_nat;
    size_t rr_cat;
    size_t *rr_tab;  /* open-addressed index into cx->rr_at */
    size_t rr_ctab;
    loft_text rr_pool;
    struct loft_rr_target *rr_t;
    size_t rr_nt;
    size_t rr_ct;
    loft_text rr_tail_path;
    size_t *rr_tail_marks;
    size_t rr_tail_nmarks;
    int rr_tail_set;
    uint8_t *pk_p;
    size_t pk_n;
    size_t pk_cap;
    struct loft_eq_job *eq_jobs;
    size_t eq_njobs;
    size_t eq_jobs_cap;
    loft_ref *eq_seen;
    size_t eq_seen_n;
    size_t eq_seen_cap;
    /* a library native's claim log (`loft_ffi_host.h`): present whether or not the unit binds a
     * component (`LOFT_FFI`, which a unit's text defines), as the held frames above are */
    int ffi_log_on;
    uint16_t ffi_log_store;
    uint32_t *ffi_log_recs;
    uint32_t ffi_log_n, ffi_log_cap;
    /* the components this context called, each with its own context of theirs
     * (`loft_component_cx`, `loft_ffi_host.h`), ended with this one — or, in a hosted unit,
     * borrowed from the calling `Stores` (no `end`) */
    struct { const char *path; void *cx; void (*end)(void *); } comps[4];
    int ncomps;
    /* `par` (`loft_keyed.h`) */
    struct loft_par_buf *par_bufs;
    int npar;
    int par_cap;
    /* the text results of `par` rows this context computed, by block, newest on top; given
     * back to a buffer's mark when the buffer is dropped (`loft_par_text_in`) */
    loft_slab_blk *slab;
    /* the most slab bytes one job filled: the block a worker starts its next loop with */
    size_t par_slab_hw;
    /* each worker's allocators between two loops this context started (`loft_cx_alloc`) */
    loft_cx_alloc *par_wsave;
    int par_wsave_n;
    int par_sharing;
    struct loft_store_t *par_caller;
    uint32_t par_caller_n;
    /* the logger (`loft_log.h`): what each site logged from this context, and this context's own
     * handle on the log file, opened in generation `log_gen` of it */
    loft_log_counts log_counts;
    void *log_f;
    uint64_t log_gen;
    /* the index (`loft_btree.h`) */
    loft_bt_hint bt_hints[LOFT_BT_HINTS];
    /* the engine host (`loft_engine.h`) */
    loft_word eh_by;
    void *eh_sleep_timer;  /* the thread's high-resolution sleep timer (Windows) */
    int eh_sleep_tried;
    /* the hash (`loft_hash.h`) */
    loft_ref h_filed;
    struct loft_live_scratch *scratches;
    int nscratches;
    int scratch_cap;
    /* active vector and slice walks (`@FR-I-Position`, `loft_rt.h`) */
    struct loft_walk_slot *walks;
    uint32_t nwalks;
    uint32_t capwalks;
    uint32_t nlive_walks;
    uint32_t walk_depth;
    /* A hosted unit's walk table joined its context's peers (`loft_walk_join`). */
    uint32_t walk_peer;
    uint64_t active_gen_uid;
    uint64_t next_gen_uid;
    /* Set when the generator being resumed notes something for its consumer (a position, a
     * remainder): a step during which it stayed clear has nothing to hand over.  Each step
     * keeps the flag of the step around it (`loft_gen_step`, `loft_gen_next`). */
    uint64_t gen_noted;
    /* stored images (`loft_image.h`) */
    char *pg_refusal;
    int gate_paged;
    int gate_trie_v1;
    /* The gate's sidecar predates version 3: its image may hold a null text as a NUL record
     * (`Store::legacy_nul`). */
    int gate_legacy_nul;
    /* What a paged gate found of nulls to fill (`loft_lost`), handed to its reader. */
    void *gate_lost;
    long vc_own;
    uint64_t *vc_starts;
    /* `loft_vc_prepare`: per type of the table `vc_kind_of` (`vc_kind_n` types), what the
     * walk does with a value of it. */
    uint8_t *vc_kind;
    const void *vc_kind_of;
    uint32_t vc_kind_n;
    /* The fields each struct type's walk visits: `vc_fields[vc_field_at[tp] ..
     * vc_field_at[tp + 1]]`, only those that hold something to read. */
    loft_vc_field *vc_fields;
    uint32_t *vc_field_at;
    uint32_t vc_words;
    /* The words the walk found inside records past what their content needs (`loft_image_compact`). */
    uint64_t vc_slack;
    /* How deep the walk is on its stack, the records it entered since its root, and the values
     * it left for later (`loft_vc_walk`). */
    uint32_t vc_depth, vc_records;
    /* `(S-Sound)`: who holds each record of an image, by the record's number in block order
     * (`loft_vc_index_of`); 0 for one not met yet, NULL for a walk over a value in use.
     * `vc_values` numbers the struct values walked, and `vc_at` is the place of the value now
     * walked. */
    struct loft_vc_held_s *vc_held;
    uint32_t *vc_rank;
    uint32_t vc_values;
    loft_vc_place vc_at;
    struct loft_vc_deeper_s *vc_deep;
    uint32_t vc_deep_n, vc_deep_cap;
    /* `(S-Sound)`: the places stored references name, each with the type the reference reads
     * it as (`loft_vc_target_push`), walked after the value that holds them; `vc_th` is the
     * open-addressed set that keeps each place and type once. */
    struct loft_vc_target_s *vc_tq;
    uint32_t vc_tq_n, vc_tq_cap, vc_tq_next;
    uint32_t *vc_th;
    uint32_t vc_th_cap;
    /* JSON (`loft_json.h`) */
    loft_text *jerr;
    size_t jerr_n;
    size_t jerr_cap;
    loft_ref jv_sentinel;
    int jv_sentinel_made;
    /* key seeds (`loft_keys.h`) */
    uint64_t dm_seed;
    uint64_t dm_key;
    uint64_t dm_hv;
    int dm_ok;
    int seed_fixed_read;
    int seed_fixed_set;
    uint64_t seed_fixed;
    uint64_t seed_counter;
    /* the hash layout a new table takes, and its trace (`loft_hash.h`, `loft_h_policy`) */
    int h_policy_read;
    int h_untagged;
    int h_no_inline;
    int h_no_narrow;
    int h_trace;
    /* the typed parse (`loft_parse.h`) */
    int rd_on;
    loft_text rd_path;  /* "/leaves/1" */
    size_t *rd_marks;
    size_t rd_nmarks;
    size_t rd_cmarks;
    loft_ref *rd_marked;
    size_t rd_nmarked;
    size_t rd_cmarked;
    struct loft_rd_place *rd_at;
    size_t rd_nat;
    size_t rd_cat;
    size_t *rd_tab;
    size_t rd_ctab;
    loft_text rd_pool;
    struct loft_rd_pend *rd_pending;
    size_t rd_npend;
    size_t rd_cpend;
    loft_perrs *store_perrs;
    size_t store_nperrs;
    /* store upgrades (`loft_upgrade.h`) */
    char *upgrade_loose;
    struct loft_uowe *uo;
    size_t uo_n;
    size_t uo_cap;
    size_t uo_at;
    loft_ref uo_from;
    int uo_scratch;
    /* a read whose computed defaults are owed (`loft_parse.h`, src/database/owed.rs) */
    uint8_t uo_reading;
    struct loft_uread *uo_read;
    struct loft_uouter *uo_outer;
    loft_ref uo_parsed;
    /* the frame a decode region's spans read (`@FR-R-DecodeView`, `loft_dv_text`), named by the
     * region's root for the length of its call */
    loft_ref dv_frame;
    uint16_t *ur_tp;
    uint16_t *ur_old;
    uint16_t *ur_ver;
    size_t ur_n;
    /* URL loads (`loft_net.h`) */
    int fetch_absent;
    char *net_gate_kept;
    /* the HTTP and WebSocket client (`loft_web.h`, the `net` component) */
    loft_text web_body;
    loft_text web_heads;
    loft_text web_pack;
    loft_text web_msg;
    loft_word web_op;
    struct loft_web_conn *web_conns;
    size_t web_nconns;
    loft_word *web_group;
    size_t web_ngroup;
    size_t web_group_cap;
    size_t web_group_offset;
    uint64_t ws_mask_seed;
    /* the server (`loft_server.h`, the `net` component) */
    struct loft_srv_listener *srv_ls;
    size_t srv_nls;
    loft_stream srv_parked;
    loft_text srv_method;
    loft_text srv_path;
    loft_text srv_heads;
    loft_text srv_body;
    loft_stream *srv_clients;  /* fd -1: a free slot */
    size_t srv_nclients;
    loft_text srv_msg;
    loft_word srv_msg_op;
    loft_word srv_ev_kind;
    loft_word srv_ev_cid;
    loft_text srv_ev_payload;
    int srv_refused;
    loft_text net_answer;  /* the `net` component's last text answer (`net_text`) */
    /* SSH sessions (`loft_ssh.h`, the `net` component) */
    struct loft_ssh **ssh_tab;
    size_t ssh_n;
    size_t ssh_cap;
};

/* The main thread's context: the one `main` hands to everything it calls.  Its fields start at
 * zero but for those `loft_cx_fresh` sets, which it sets the same way. */
/* Its initializer holds a directive, which a macro argument may not (`LOFT_INIT`), so the
 * unit that declares it `extern` leaves the initializer out by hand. */
LOFT_STATE loft_cx loft_main_cx
#ifndef LOFT_SPLIT_USE
    = {
#ifdef LOFT_HOSTED
    .br_hdepth = 0xFFFFFFFFu,
#endif
    .vc_own = LOFT_VC_LIVE,
    .uo_from = { 0xFFFF, 0, 0, 0 },
    .uo_scratch = -1,
    .dv_frame = { 0xFFFF, 0, 0, 0 },
    .srv_parked = { -1, 0 },
    .srv_ev_kind = -1,
    .srv_ev_cid = -1,
    .in_test = 0
}
#endif
    ;

/* A context as a new thread starts it: what `loft_main_cx` holds before `main` runs. */
static void loft_cx_fresh(loft_cx *cx) {
    memset(cx, 0, sizeof *cx);
    {
        loft_stream r = { -1, 0 };
        cx->srv_parked = r;
    }
    cx->srv_ev_kind = -1;
    cx->srv_ev_cid = -1;
    cx->vc_own = LOFT_VC_LIVE;
    {
        loft_ref r = { 0xFFFF, 0, 0, 0 };
        cx->uo_from = r;
        cx->dv_frame = r;
    }
    cx->uo_scratch = -1;
#ifdef LOFT_HOSTED
    cx->br_hdepth = 0xFFFFFFFFu;
#endif
}
#endif
