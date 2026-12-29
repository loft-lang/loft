/* ── Text: the runtime's byte strings, and the clock (`loft_rt.h` builds on these) ─────────────
 * `loft_str` is a view, `loft_text` an owned, growable buffer; both hold bytes, not necessarily
 * UTF-8.  One home for what the C runtime and the components loft ships (@PLN205, `libloft_net`)
 * both use, so neither carries a copy: `loft_cc.h` comes first, then this. */
#include <stdio.h>
#include <string.h>
#include <time.h>



LOFT_HOT_INLINE loft_str loft_lit(loft_cx *cx, const char *p, size_t len) {
    loft_str s;
    s.p = p;
    s.len = len;
    return s;
}

LOFT_HOT_INLINE int loft_text_is_null(loft_cx *cx, const loft_text *t);
LOFT_HOT_INLINE loft_str loft_null_text(loft_cx *cx);

LOFT_HOT_INLINE loft_str loft_view(loft_cx *cx, const loft_text *t) {
    if (loft_text_is_null(cx, t)) return loft_null_text(cx);
    return loft_lit(cx, t->p ? t->p : "", t->len);
}

/* The null text (`@FR-L-Null-Text`).  Every producer of an absent text takes it from
 * `loft_null_text` (a view) or `loft_text_set_null` (an owned text), and every reader asks
 * `loft_str_is_null` / `loft_text_is_null`: how absence is spelled is decided here alone.  It
 * is an identity, never a content — a text of one NUL byte is an ordinary text: a view is null
 * when it has no pointer (the interpreter's `Str::null`), an owned text when it has a pointer
 * and neither length nor room (`loft_text_set_null`).  Neither test compares an address, so
 * both hold across every unit a program is built from. */
LOFT_HOT_INLINE loft_str loft_null_text(loft_cx *cx) {
    return loft_lit(cx, 0, 0);
}

LOFT_HOT_INLINE int loft_str_is_null(loft_cx *cx, loft_str s) {
    return s.p == 0;
}

/* A thread's freed text buffers by power-of-two capacity (16 .. 4096 bytes), handed to the next
 * text of that capacity instead of a malloc and a free: every temporary text a statement builds
 * and drops paid both.  Each buffer is an ordinary malloc block of exactly its capacity —
 * `loft_reserve` is the one place a capacity is set — so code that frees or reallocs a text's
 * buffer directly stays right; a buffer past the cache's depth goes back to malloc.  Measured on
 * the library benches' text routines (gcc -O3, one E-core): markdown render_inline -27 %,
 * server header -16 %. */
LOFT_HOT_INLINE int loft_tp_class(loft_cx *cx, size_t cap) {
    if (cap < 16 || cap > 4096 || (cap & (cap - 1)) != 0) return -1;
    return (int) LOFT_CTZ32((uint32_t) cap) - 4;
}
/* A sanitizer or poison build, or `-DLOFT_NO_TEXT_POOL`, frees every buffer: a reader of a freed
 * text then reads freed memory, which those builds report, not a buffer the cache handed on. */
#if defined(__SANITIZE_ADDRESS__) || defined(LOFT_POISON) || defined(LOFT_NO_TEXT_POOL)
#define LOFT_TP_OFF 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer) || __has_feature(memory_sanitizer)
#define LOFT_TP_OFF 1
#endif
#endif
#if defined(LOFT_TP_OFF) || defined(LOFT_NO_KEEP)
#define LOFT_KEEP_OFF 1
#endif

/* A buffer an op grows and gives back is kept, at its settled size, by the context that owns it
 * (plans/244 C2): the next request at or below that size is served by the kept block whole, and
 * the caller adopts the block's real size (`*got`), so it does not grow through the same steps
 * again.  The smallest kept block that is large enough is taken: a small text that is kept long
 * then holds a small block, not the largest one.  A block given back joins the others; past
 * `LOFT_KEEP_SLOTS` blocks or `LOFT_KEEP_BYTES` bytes the smallest go back to the OS, so what a
 * context keeps is bounded, and a block larger than the whole bound is never kept.
 *
 * A kept block is an ordinary heap block, so one taken here and released with `free` is still
 * right, only not kept.  The one rule for a caller: the size it gives back is never larger than
 * the block's real size — the `*got` it took, or less.  Off where the text pool is off (a
 * sanitizer or poison build, `-DLOFT_NO_TEXT_POOL`), so a read of a freed buffer is still
 * reported, and under `-DLOFT_NO_KEEP` alone. */
static void *loft_keep_take(loft_cx *cx, size_t need, size_t *got) {
    if (need == 0) need = 1;
#ifndef LOFT_KEEP_OFF
    if (cx) {
        unsigned best = cx->keep_n;
        for (unsigned i = 0; i < cx->keep_n; i++)
            if (cx->keep_size[i] >= need && (best == cx->keep_n || cx->keep_size[i] < cx->keep_size[best])) best = i;
        if (best < cx->keep_n) {
            void *p = cx->keep_p[best];
            *got = cx->keep_size[best];
            cx->keep_bytes -= *got;
            cx->keep_n--;
            cx->keep_p[best] = cx->keep_p[cx->keep_n];
            cx->keep_size[best] = cx->keep_size[cx->keep_n];
            return p;
        }
    }
#endif
    void *p = malloc(need);
    if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
    *got = need;
    return p;
}

static void loft_keep_give(loft_cx *cx, void *p, size_t size) {
    if (!p) return;
#ifndef LOFT_KEEP_OFF
    if (cx && size && size <= LOFT_KEEP_BYTES) {
        cx->keep_p[cx->keep_n] = p;
        cx->keep_size[cx->keep_n++] = size;
        cx->keep_bytes += size;
        while (cx->keep_n > LOFT_KEEP_SLOTS || cx->keep_bytes > LOFT_KEEP_BYTES) {
            unsigned small = 0;
            for (unsigned i = 1; i < cx->keep_n; i++)
                if (cx->keep_size[i] < cx->keep_size[small]) small = i;
            free(cx->keep_p[small]);
            cx->keep_bytes -= cx->keep_size[small];
            cx->keep_n--;
            cx->keep_p[small] = cx->keep_p[cx->keep_n];
            cx->keep_size[small] = cx->keep_size[cx->keep_n];
        }
        return;
    }
#endif
    free(p);
}

/* Every kept block back to the OS: the context ends. */
static void loft_keep_end(loft_cx *cx) {
    while (cx->keep_n) free(cx->keep_p[--cx->keep_n]);
    cx->keep_bytes = 0;
}

/* A text buffer of at least `cap` bytes, its real size in `*got`: a pooled one of that class, a
 * kept block past the classes, else a new one.  Split as `loft_push` is: the pool's hit is the
 * small function every text build inlines, the rest one function out of line, since inlined
 * whole the take is too large to inline at all (trim_lower +3 % instructions, plans/244 § The
 * closing pass). */
LOFT_NOINLINE static char *loft_tp_take_slow(loft_cx *cx, size_t cap, size_t *got) {
    *got = cap;
    /* No context (a component built without the program's runtime): no pool. */
    if (cx && cap > 4096 && loft_tp_class(cx, cap) < 0) return (char *) loft_keep_take(cx, cap, got);
    char *p = (char *) malloc(cap);
    if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
    return p;
}
static char *loft_tp_take(loft_cx *cx, size_t cap, size_t *got) {
#ifdef LOFT_TP_OFF
    *got = cap;
    char *m = (char *) malloc(cap);
    if (!m) { fputs("loft: out of memory\n", stderr); abort(); }
    return m;
#endif
    if (cx) {
        int c = loft_tp_class(cx, cap);
        if (c >= 0 && cx->tp_n[c]) {
            *got = cap;
            return cx->tp_blocks[c][--cx->tp_n[c]];
        }
    }
    return loft_tp_take_slow(cx, cap, got);
}
/* plans/244 C2 for the small classes — a class's pool is as deep as the most blocks the program
 * gives back at once: a give that finds it full deepens it, so a recursion that holds more texts
 * of one size than LOFT_TP_DEPTH stops asking the OS heap for them once it has been that deep.
 * The array grows only at a new high-water mark, and a class keeps at most LOFT_TP_GROW_BYTES
 * (or LOFT_TP_DEPTH blocks, whichever is more): what it holds is bounded by both. */
static int loft_tp_deepen(loft_cx *cx, int c) {
    size_t most = LOFT_TP_GROW_BYTES >> (c + 4);
    if (most < LOFT_TP_DEPTH) most = LOFT_TP_DEPTH;
    if (cx->tp_cap[c] >= most) return 0;
    size_t cap = cx->tp_cap[c] ? (size_t) cx->tp_cap[c] * 2 : LOFT_TP_DEPTH;
    if (cap > most) cap = most;
    char **b = (char **) realloc(cx->tp_blocks[c], cap * sizeof *b);
    if (!b) return 0;
    cx->tp_blocks[c] = b;
    cx->tp_cap[c] = (unsigned) cap;
    return 1;
}
/* A text buffer back: to its class's pool, deepened when full; past the classes to the kept
 * blocks; else to the OS heap.  The pool's hit inlines, the rest is out of line (as the take). */
LOFT_NOINLINE static void loft_tp_give_slow(loft_cx *cx, char *p, size_t cap) {
    if (cx) {
        int c = loft_tp_class(cx, cap);
        if (c >= 0 && loft_tp_deepen(cx, c)) {
            cx->tp_blocks[c][cx->tp_n[c]++] = p;
            return;
        }
        if (c < 0 && cap > 4096) {
            loft_keep_give(cx, p, cap);
            return;
        }
    }
    free(p);
}
static void loft_tp_give(loft_cx *cx, char *p, size_t cap) {
#ifdef LOFT_TP_OFF
    free(p);
    return;
#endif
    if (cx) {
        int c = loft_tp_class(cx, cap);
        if (c >= 0 && cx->tp_n[c] < cx->tp_cap[c]) {
            cx->tp_blocks[c][cx->tp_n[c]++] = p;
            return;
        }
    }
    loft_tp_give_slow(cx, p, cap);
}
static void loft_reserve(loft_cx *cx, loft_text *t, size_t extra) {
    size_t need = t->len + extra;
    if (need <= t->cap) return;
    /* On a 32-bit target a size can wrap: a sum below the length, or a doubling past the
     * largest size, which ended in a loop that never ends; `PTRDIFF_MAX` bounds the copy too. */
    if (need < t->len || extra > (size_t) PTRDIFF_MAX) { fputs("loft: out of memory\n", stderr); abort(); }
    size_t cap = t->cap ? t->cap * 2 : 16;
    if (cap < t->cap) cap = need;
    while (cap < need) cap = cap > SIZE_MAX / 2 ? need : cap * 2;
    /* The buffer's real size is the text's capacity: a kept block may be larger than asked. */
    char *p = loft_tp_take(cx, cap, &cap);
    if (t->p && t->cap) {
        if (t->len) memcpy(p, t->p, t->len);
        loft_tp_give(cx, t->p, t->cap);
    }
    t->p = p;
    t->cap = cap;
}

/* Not `LOFT_COLD`: the first push into an empty text lands here, so a text built fresh per call
 * — a format's scratch copy (`loft_pad_rendered`), a result built from `""` — takes this path
 * every time.  A cold function is compiled for size, and gcc then copies with `rep movsb`, whose
 * start-up dominates a copy of a few bytes (trim_lower +25 % marked cold, measured).
 * `LOFT_NOINLINE`: it stays one function however many `loft_push` sites inline it, so adding a
 * site does not move gcc's inlining elsewhere (`loft_replace` +17 % when it did). */
LOFT_NOINLINE static void loft_push_slow(loft_cx *cx, loft_text *t, const char *p, size_t n) {
    if (n == 0) return;
    if (t->p && p >= t->p && p < t->p + t->cap) {
        /* Appending a part of itself: the buffer may move, so copy the part first. */
        char *copy = (char *) malloc(n);
        if (!copy) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(copy, p, n);
        loft_reserve(cx, t, n);
        memcpy(t->p + t->len, copy, n);
        free(copy);
    } else {
        loft_reserve(cx, t, n);
        memcpy(t->p + t->len, p, n);
    }
    t->len += n;
}

/* The append every text build runs per piece: in place while the buffer has room and the piece
 * is not a part of the buffer itself, the growth and the self-append out of line.  A piece of
 * one character (up to four bytes) is copied byte by byte: its length is not known to the C
 * compiler, so `memcpy` would be a library call per character.  `-DLOFT_NO_SHORT_APPEND`
 * copies every piece with `memcpy`. */
LOFT_HOT_INLINE void loft_push(loft_cx *cx, loft_text *t, const char *p, size_t n) {
    if (n == 0) return;
    if (LOFT_LIKELY(t->len + n <= t->cap) && (p < t->p || p >= t->p + t->cap)) {
        /* Room for `n > 0` bytes means a buffer: said to the compiler, which otherwise reads the
         * in-place copy of a text made empty (`{ 0, 0, 0 }`) as a memcpy into a null pointer —
         * gcc 13 under _FORTIFY_SOURCE fails strict mode (-Wnonnull) on a branch that cannot run. */
#if defined(__GNUC__)
        if (!t->p) __builtin_unreachable();
#endif
        char *d = t->p + t->len;
#ifndef LOFT_NO_SHORT_APPEND
        if (n <= 4) {
            d[0] = p[0];
            if (n > 1) { d[1] = p[1]; if (n > 2) { d[2] = p[2]; if (n > 3) d[3] = p[3]; } }
        } else
#endif
        {
#if defined(__GNUC__) && !defined(__clang__) && __GNUC__ >= 11
/* A caller with a buffer of four bytes or fewer (a code point's encoding, a slice of a short
 * literal) reaches this copy only with `n <= 4`, which the branch above takes — a piece is never
 * longer than what it was cut from; gcc's overread and bounds checks, which follow such a
 * buffer into the copy, do not see that and would fail strict mode on a copy that cannot run. */
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wstringop-overread"
#pragma GCC diagnostic ignored "-Warray-bounds"
#endif
            memcpy(d, p, n);
#if defined(__GNUC__) && !defined(__clang__) && __GNUC__ >= 11
#pragma GCC diagnostic pop
#endif
        }
        t->len += n;
        return;
    }
    loft_push_slow(cx, t, p, n);
}

static void loft_push_char(loft_cx *cx, loft_text *t, char c) {
    loft_push(cx, t, &c, 1);
}

/* An owned text's absence: is it the null text, make it the null text, make it "" (a null
 * one too — the start of every assignment). */
LOFT_HOT_INLINE int loft_text_is_null(loft_cx *cx, const loft_text *t) {
    return t->p && t->cap == 0 && t->len == 0;
}
/* The owned null: a pointer, no length, no room.  Every fast path sees no room and goes the
 * slow way; nothing frees or pools a buffer of capacity 0. */
static void loft_text_set_null(loft_cx *cx, loft_text *t) {
    static const char none[1] = { 0 };
    if (t->p && t->cap) loft_tp_give(cx, t->p, t->cap);
    t->p = (char *) none;
    t->len = 0;
    t->cap = 0;
}
static inline void loft_text_clear(loft_cx *cx, loft_text *t) {
    if (loft_text_is_null(cx, t)) t->p = 0;
    t->len = 0;
}

/* The bytes a text key's digest is taken over (`@FR-S-Digest`, `text_null::digest_text`): a
 * null key digests as one NUL byte, what every stored digest of a null key was taken over. */
static loft_str loft_digest_text(loft_cx *cx, loft_str s) {
    return loft_str_is_null(cx, s) ? loft_lit(cx, "", 1) : s;
}

static void loft_text_append(loft_cx *cx, loft_text *t, loft_str s) {
    loft_push(cx, t, s.p, s.len);
}

/* OpAppendText (ops::append_text): a null text stays null, a null source makes it null. */
/* The two text writes every text statement runs are inlined, so a reset to "" or a short append
 * is a few compares and a copy in place, not a call.  Measured over every library bench (C ship
 * lane, gcc, 119 routines): 13 faster (slugify -16 %, render_inline -15 %, atlas_cell -16 %), 100
 * the same, five 2-5 % slower (html_escape, patch, materialise, fill_triangle, sha256_small), and
 * hex_neighbor +22 % from code placement alone (its function byte-identical, 16 bytes later).
 * `-DLOFT_NO_TEXT_INLINE` keeps them out of line. */
#ifdef LOFT_NO_TEXT_INLINE
#define LOFT_TEXT_INLINE static
#else
#define LOFT_TEXT_INLINE LOFT_HOT_INLINE
#endif

LOFT_TEXT_INLINE void loft_text_concat(loft_cx *cx, loft_text *t, loft_str s) {
#ifndef LOFT_NO_SHORT_APPEND
    /* One byte into a buffer with room: a store and a length bump.  Behind a one-byte slice's
     * own fast path (`loft_text_sub`) the C compiler sees the length 1 and keeps only this. */
    if (s.len == 1 && !loft_str_is_null(cx, s) && t->len < t->cap && !loft_text_is_null(cx, t)) {
        char c = s.p[0];
        t->p[t->len++] = c;
        return;
    }
#endif
    if (loft_text_is_null(cx, t)) return;
    if (loft_str_is_null(cx, s)) {
        loft_text_set_null(cx, t);
        return;
    }
    /* `loft_text_append`'s own body, inline: a text `+=` with room is a copy and a length bump,
     * no call.  A call in a loop costs more than itself since the runtime state moved into the
     * context (@PLN226): `cx` is passed to every call, so after one gcc reloads everything it
     * derived from `cx->stores` (join +76 % against 2026.11 with the call, -5 % without). */
    loft_push(cx, t, s.p, s.len);
}

LOFT_TEXT_INLINE void loft_text_set(loft_cx *cx, loft_text *t, loft_str s) {
    if (loft_str_is_null(cx, s)) {
        loft_text_set_null(cx, t);
        return;
    }
    if (loft_text_is_null(cx, t)) t->p = 0;
    if (t->p && s.p == t->p && s.len == t->len) return;
    if (t->p && s.p >= t->p && s.p < t->p + t->cap) {
        memmove(t->p, s.p, s.len);
        t->len = s.len;
        return;
    }
    t->len = 0;
    loft_push(cx, t, s.p, s.len);
}

LOFT_HOT_INLINE void loft_text_free(loft_cx *cx, loft_text *t) {
    if (t->p && t->cap) loft_tp_give(cx, t->p, t->cap);
    t->p = 0;
    t->len = 0;
    t->cap = 0;
}

/* The parks are statics the main thread owns (`@FR-C-Main`): a `par` worker and a hosted unit's
 * bridge call (`cx->no_park`) neither take from them nor park into them. */

/* A frame's work text kept between its calls (`FnWriter::park_work_texts`): taken empty from
 * its slot at entry — the slot left empty, so a recursive frame takes nothing — and parked
 * back at each release, or freed when the slot is taken again meanwhile. */
static inline loft_text loft_wpark_take(loft_cx *cx, loft_text *slot) {
    if (cx->no_park) {
        loft_text none = { 0, 0, 0 };
        return none;
    }
    loft_text t = *slot;
    t.len = 0;
    slot->p = 0;
    slot->len = 0;
    slot->cap = 0;
    return t;
}
static inline void loft_wpark_put(loft_cx *cx, loft_text *slot, loft_text *t) {
    if (!cx->no_park && !slot->p && t->p) {
        *slot = *t;
        slot->len = 0;
        t->p = 0;
        t->len = 0;
        t->cap = 0;
    } else {
        loft_text_free(cx, t);
    }
}

/* `*to = *from` for a `from` nothing else names: `to` releases what it held and takes `from`'s
 * buffer, which is left empty — the value `loft_text_set` would copy, without the copy. */
LOFT_HOT_INLINE void loft_text_move(loft_cx *cx, loft_text *to, loft_text *from) {
    if (to == from) return;
    loft_text_free(cx, to);
    *to = *from;
    from->p = 0;
    from->len = 0;
    from->cap = 0;
}

static loft_text loft_text_own(loft_cx *cx, loft_str s) {
    loft_text t = { 0, 0, 0 };
    if (loft_str_is_null(cx, s)) {
        loft_text_set_null(cx, &t);
        return t;
    }
    loft_push(cx, &t, s.p, s.len);
    return t;
}

/* A call's scratch lives in the call's frame (plans/244 C1): `room` is a buffer of `room_size`
 * bytes the caller holds, and serves every need up to that size; a larger need takes the heap.
 * Nothing is kept past the call, so the frame buffer needs no bound, no sanitizer switch and no
 * owner but the call.  Every scratch of this kind goes through these three. */
static void *loft_scratch(loft_cx *cx, void *room, size_t room_size, size_t need) {
    if (need <= room_size) return room;
    size_t got;
    return loft_keep_take(cx, need, &got);
}

/* The scratch `p` of `had` bytes grown to at least `need`, its content kept: off the frame onto
 * a kept or new block.  Answers the block; its real size in `*got`. */
static void *loft_scratch_grow(loft_cx *cx, void *p, void *room, size_t had, size_t need, size_t *got) {
    void *q = loft_keep_take(cx, need, got);
    if (had) memcpy(q, p, had);
    if (p != room) loft_keep_give(cx, p, had);
    return q;
}

/* The end of a scratch of `size` bytes (no more than its block's real size): a heap block is
 * kept (plans/244 C2), the frame's goes with the frame. */
static void loft_scratch_end(loft_cx *cx, void *p, const void *room, size_t size) {
    if (p != room) loft_keep_give(cx, p, size);
}

/* A resolved path's buffer (plans/244 F9): a path whose block is asked at up to `LOFT_PATH_ROOM`
 * bytes takes a block of exactly that size from the text pool, a longer one a heap block of its
 * own.  `loft_path_free` tells the two apart by the path's length, which is below the room only
 * where the block is at least that size, so each block goes back where it can be used again.  A
 * block is an ordinary heap block, so one released with `free` is still right, only not reused;
 * the one rule for a holder is that it never moves the path into a smaller block. */
#define LOFT_PATH_ROOM 4096
static char *loft_path_take(loft_cx *cx, size_t need) {
    size_t got;
    char *p = need <= LOFT_PATH_ROOM ? loft_tp_take(cx, LOFT_PATH_ROOM, &got) : (char *) malloc(need);
    if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
    p[0] = 0;
    return p;
}
static void loft_path_free(loft_cx *cx, char *p) {
    if (!p) return;
    if (strlen(p) < LOFT_PATH_ROOM) loft_tp_give(cx, p, LOFT_PATH_ROOM);
    else free(p);
}

/* A text as a NUL-terminated C string the caller frees: what a `#c` binding's `const char *`
 * parameter receives (`c_call`'s `TextPointer`). */
static char *loft_cstr_own(loft_cx *cx, loft_str s) {
    char *c = (char *) malloc(s.len + 1);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    if (s.len) memcpy(c, s.p, s.len);
    c[s.len] = 0;
    return c;
}

/* The same C string in the caller's `room` when it fits (`loft_scratch`): a `#c` call's text
 * argument, ended with `loft_cstr_end` after the call. */
static char *loft_cstr_in(loft_cx *cx, loft_str s, char *room, size_t room_size) {
    char *c = (char *) loft_scratch(cx, room, room_size, s.len + 1);
    if (s.len) memcpy(c, s.p, s.len);
    c[s.len] = 0;
    return c;
}

static void loft_cstr_end(loft_cx *cx, char *c, const char *room, loft_str s) {
    loft_scratch_end(cx, c, room, s.len + 1);
}

static void loft_push_cstr(loft_cx *cx, loft_text *s, const char *p) {
    loft_push(cx, s, p, strlen(p));
}

/* `json::line_col_of`: the line and the column of byte `at`, both from 1.  The column counts
 * characters, one at every byte that continues none. */
static void loft_line_col(const uint8_t *in, size_t len, size_t at, size_t *line, size_t *col) {
    size_t cap = at < len ? at : len;
    *line = 1;
    *col = 1;
    for (size_t i = 0; i < cap; i++)
        if (in[i] == '\n') { ++*line; *col = 1; }
        else if ((in[i] & 0xC0) != 0x80) ++*col;
}

/* Is `p[0..n)` well-formed UTF-8, as Rust's `String::from_utf8` asks? */
static int loft_utf8_valid(loft_cx *cx, const unsigned char *p, size_t n) {
    size_t i = 0;
    while (i < n) {
        unsigned char c = p[i];
        size_t len;
        uint32_t cp, min;
        if (c < 0x80) { i++; continue; }
        if (c >= 0xC2 && c <= 0xDF) { len = 2; cp = c & 0x1F; min = 0x80; }
        else if (c >= 0xE0 && c <= 0xEF) { len = 3; cp = c & 0x0F; min = 0x800; }
        else if (c >= 0xF0 && c <= 0xF4) { len = 4; cp = c & 0x07; min = 0x10000; }
        else return 0;
        if (i + len > n) return 0;
        for (size_t k = 1; k < len; k++) {
            if ((p[i + k] & 0xC0) != 0x80) return 0;
            cp = (cp << 6) | (p[i + k] & 0x3F);
        }
        if (cp < min || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) return 0;
        i += len;
    }
    return 1;
}

/* `String::from_utf8_lossy` over bytes that may hold a NUL: an invalid byte is U+FFFD. */
static void loft_push_lossy(loft_cx *cx, loft_text *t, const char *c, size_t n) {
    const unsigned char *p = (const unsigned char *) c;
    if (loft_utf8_valid(cx, p, n)) {
        loft_push(cx, t, c, n);
        return;
    }
    for (size_t i = 0; i < n;) {
        size_t len = p[i] < 0x80 ? 1 : (p[i] >= 0xC2 && p[i] <= 0xDF) ? 2
                   : (p[i] >= 0xE0 && p[i] <= 0xEF) ? 3 : (p[i] >= 0xF0 && p[i] <= 0xF4) ? 4 : 0;
        if (len && i + len <= n && loft_utf8_valid(cx, p + i, len)) {
            loft_push(cx, t, c + i, len);
            i += len;
        } else {
            loft_push(cx, t, "\xEF\xBF\xBD", 3);
            i++;
        }
    }
}

#if !defined(LOFT_POSIX) && defined(_WIN32)
/* Windows' precise clocks, declared as `windows.h` declares them (a unit that opens a socket
 * includes it later): the wall clock in 100 ns ticks since 1601, and the monotonic counter.
 * `time()` counts whole seconds there, so `now()` read 0, 1000, 2000 … where the interpreter
 * reads milliseconds; `clock()` is no monotonic clock on a host whose CRT follows the standard. */
struct _FILETIME;
union _LARGE_INTEGER;
__declspec(dllimport) void __stdcall GetSystemTimePreciseAsFileTime(struct _FILETIME *ft);
__declspec(dllimport) int __stdcall QueryPerformanceCounter(union _LARGE_INTEGER *count);
__declspec(dllimport) int __stdcall QueryPerformanceFrequency(union _LARGE_INTEGER *freq);

/* Milliseconds since the Unix epoch. */
static int64_t loft_win_wall_ms(loft_cx *cx) {
    unsigned long long ticks = 0; /* a FILETIME: the low word, then the high one */
    GetSystemTimePreciseAsFileTime((struct _FILETIME *) &ticks);
    return (int64_t) ((ticks - 116444736000000000ull) / 10000ull);
}
#endif

static int64_t loft_now_us(loft_cx *cx) {
#if defined(LOFT_POSIX)
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t) t.tv_sec * 1000000 + t.tv_nsec / 1000;
#elif defined(_WIN32)
    static long long known = 0;
    long long freq, count = 0;
    LOFT_PUB_GET(known, freq);
    if (!freq) {
        QueryPerformanceFrequency((union _LARGE_INTEGER *) &freq);
        LOFT_PUB_SET(known, freq);
    }
    QueryPerformanceCounter((union _LARGE_INTEGER *) &count);
    return (int64_t) (count / freq * 1000000 + count % freq * 1000000 / freq);
#else
    return (int64_t) ((double) clock() * 1000000.0 / CLOCKS_PER_SEC);
#endif
}

/* A number of bytes as a limit is written and shown: for the heap's limit, and for a download's, which
 * the `net` component holds too. */
static void loft_heap_human(loft_cx *cx, char *out, uint64_t b) {
    if (b >= ((uint64_t) 1 << 30)) sprintf(out, "%.1f GiB", (loft_fword) b / (loft_fword) ((uint64_t) 1 << 30));
    else if (b >= ((uint64_t) 1 << 20)) sprintf(out, "%.1f MiB", (loft_fword) b / (loft_fword) ((uint64_t) 1 << 20));
    else if (b >= ((uint64_t) 1 << 10)) sprintf(out, "%.1f KiB", (loft_fword) b / (loft_fword) ((uint64_t) 1 << 10));
    else sprintf(out, "%llu B", (unsigned long long) b);
}

/* `parse_limit`: `2G`, `512M`, `4k`, a bare number of bytes, an optional `B`; 0 when the text is
 * no size, with `*ok` cleared. */
static uint64_t loft_heap_parse_limit(loft_cx *cx, const char *t, int *ok) {
    size_t n = strlen(t);
    uint64_t scale = 1, v = 0;
    *ok = 0;
    while (n && (t[n - 1] == ' ' || t[n - 1] == '\t')) n--;
    while (n && (*t == ' ' || *t == '\t')) { t++; n--; }
    if (n && (t[n - 1] == 'b' || t[n - 1] == 'B')) n--;
    if (n && (t[n - 1] == 'k' || t[n - 1] == 'K')) { scale = (uint64_t) 1 << 10; n--; }
    else if (n && (t[n - 1] == 'm' || t[n - 1] == 'M')) { scale = (uint64_t) 1 << 20; n--; }
    else if (n && (t[n - 1] == 'g' || t[n - 1] == 'G')) { scale = (uint64_t) 1 << 30; n--; }
    if (!n) return 0;
    for (size_t i = 0; i < n; i++) {
        if (t[i] < '0' || t[i] > '9') return 0;
        if (v > (UINT64_MAX - 9) / 10) return 0;
        v = v * 10 + (uint64_t) (t[i] - '0');
    }
    if (v && scale > UINT64_MAX / v) return 0;
    *ok = 1;
    return v * scale;
}

/* ── `LOFT_NET_PROFILE` (`@I76`, `src/net_profile.rs`) ─────────────────────────────────────
 * Runtime socket profiler for `--interpret`, `--native`, `engine_host`, and `loft debug --serve`.
 * `LOFT_NET_PROFILE=1` prints the summary table (or an explicit empty-capture notice naming the
 * runtime sites) at exit; `=trace` also emits per-event wall-clock microsecond lines so client
 * and server traces from separate processes merge onto one timeline. */
#define LOFT_NP_OK 0
#define LOFT_NP_TIMED_OUT 1
#define LOFT_NP_FAILED 2

typedef struct {
    char *site;
    uint64_t calls;
    uint64_t total_us;
    uint64_t max_us;
    uint64_t timed_out;
    uint64_t failed;
    uint64_t near_misses;
    uint64_t budget_us;
    uint64_t bytes;
    uint64_t first_start_us;
    uint64_t last_end_us;
} loft_np_site;

LOFT_STATE int loft_np_cached_mode LOFT_INIT(-1);
LOFT_STATE int loft_np_lock LOFT_INIT(0);
LOFT_STATE int loft_np_announced LOFT_INIT(0);
LOFT_STATE int loft_np_atexit_armed LOFT_INIT(0);
LOFT_STATE uint64_t loft_np_events LOFT_INIT(0);
LOFT_STATE loft_np_site *loft_np_sites LOFT_INIT(0);
LOFT_STATE size_t loft_np_nsites LOFT_INIT(0);
LOFT_STATE size_t loft_np_cap LOFT_INIT(0);
LOFT_STATE FILE *loft_np_trace_stream LOFT_INIT(0);

static inline void loft_net_prof_report(void);

static inline int loft_np_eq_nocase(const char *a, const char *b) {
    while (*a && *b) {
        unsigned char ca = (unsigned char) *a++;
        unsigned char cb = (unsigned char) *b++;
        if (ca >= 'A' && ca <= 'Z') ca = (unsigned char) (ca - 'A' + 'a');
        if (cb >= 'A' && cb <= 'Z') cb = (unsigned char) (cb - 'A' + 'a');
        if (ca != cb) return 0;
    }
    return *a == 0 && *b == 0;
}

static inline void loft_np_acquire(void) {
    int taken;
    do { LOFT_PUB_SWAP(loft_np_lock, 1, taken); } while (taken);
}

static inline void loft_np_release(void) {
    LOFT_PUB_SET(loft_np_lock, 0);
}

static inline void loft_net_prof_reset(void) {
    loft_np_cached_mode = -1;
    loft_np_announced = 0;
}

static inline void loft_net_prof_clear_all(void) {
    loft_np_acquire();
    for (size_t i = 0; i < loft_np_nsites; i++) free(loft_np_sites[i].site);
    free(loft_np_sites);
    loft_np_sites = 0;
    loft_np_nsites = 0;
    loft_np_cap = 0;
    loft_np_events = 0;
    loft_np_announced = 0;
    loft_np_cached_mode = -1;
    loft_np_release();
}

static inline int loft_net_prof_mode(void) {
    int m = loft_np_cached_mode;
    if (m >= 0) return m;
    const char *v = getenv("LOFT_NET_PROFILE");
    if (!v) m = 0;
    else if (loft_np_eq_nocase(v, "trace")) m = 2;
    else m = 1;
    loft_np_cached_mode = m;
    return m;
}

static inline int loft_net_prof_enabled(void) {
    return loft_net_prof_mode() != 0;
}

static inline void loft_net_prof_arm_atexit(void) {
    if (loft_net_prof_enabled() && !loft_np_atexit_armed) {
        loft_np_atexit_armed = 1;
        atexit(loft_net_prof_report);
    }
}

static inline uint64_t loft_net_prof_wall_us(void) {
#if defined(LOFT_POSIX)
    struct timespec t;
    if (clock_gettime(CLOCK_REALTIME, &t) == 0) {
        return (uint64_t) t.tv_sec * 1000000ull + (uint64_t) t.tv_nsec / 1000ull;
    }
    return (uint64_t) time(0) * 1000000ull;
#elif defined(_WIN32)
    unsigned long long ticks = 0;
    GetSystemTimePreciseAsFileTime((struct _FILETIME *) &ticks);
    return ticks > 116444736000000000ull ? (uint64_t) ((ticks - 116444736000000000ull) / 10ull) : 0;
#else
    return (uint64_t) time(0) * 1000000ull;
#endif
}

static inline uint64_t loft_net_prof_mono_us(void) {
    loft_word u = loft_now_us(0);
    return u > 0 ? (uint64_t) u : 0;
}

static inline void loft_net_prof_record(const char *site, uint64_t dur_us, int outcome,
                                        uint64_t budget_us, uint64_t bytes) {
    int mode = loft_net_prof_mode();
    if (!mode || !site) return;
    uint64_t end_us = loft_net_prof_wall_us();
    uint64_t start_us = end_us >= dur_us ? end_us - dur_us : 0;
    const char *oname = outcome == LOFT_NP_TIMED_OUT ? "TimedOut"
                      : outcome == LOFT_NP_FAILED ? "Failed" : "Ok";
    loft_np_acquire();
    loft_np_events++;
    if (mode == 2) {
        FILE *tf = loft_np_trace_stream ? loft_np_trace_stream : stderr;
        fprintf(tf, "[net] start=%llu end=%llu dur=%lluus %s %s",
                (unsigned long long) start_us,
                (unsigned long long) end_us,
                (unsigned long long) dur_us,
                site,
                oname);
        if (budget_us > 0) fprintf(tf, " budget=%lluus", (unsigned long long) budget_us);
        if (bytes > 0) fprintf(tf, " bytes=%llu", (unsigned long long) bytes);
        fputc('\n', tf);
    }
    size_t lo = 0, hi = loft_np_nsites;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        int cmp = strcmp(loft_np_sites[mid].site, site);
        if (cmp == 0) {
            lo = mid;
            break;
        }
        if (cmp < 0) lo = mid + 1;
        else hi = mid;
    }
    if (lo == loft_np_nsites || strcmp(loft_np_sites[lo].site, site) != 0) {
        if (loft_np_nsites == loft_np_cap) {
            size_t ncap = loft_np_cap ? loft_np_cap * 2 : 16;
            loft_np_site *grown = (loft_np_site *) realloc(loft_np_sites, ncap * sizeof *grown);
            if (!grown) {
                loft_np_release();
                return;
            }
            loft_np_sites = grown;
            loft_np_cap = ncap;
        }
        size_t slen = strlen(site);
        char *dup = (char *) malloc(slen + 1);
        if (!dup) {
            loft_np_release();
            return;
        }
        memcpy(dup, site, slen + 1);
        if (lo < loft_np_nsites) {
            memmove(&loft_np_sites[lo + 1], &loft_np_sites[lo],
                    (loft_np_nsites - lo) * sizeof *loft_np_sites);
        }
        memset(&loft_np_sites[lo], 0, sizeof loft_np_sites[lo]);
        loft_np_sites[lo].site = dup;
        loft_np_nsites++;
    }
    loft_np_site *e = &loft_np_sites[lo];
    e->calls++;
    e->total_us += dur_us;
    if (dur_us > e->max_us) e->max_us = dur_us;
    e->bytes += bytes;
    if (e->first_start_us == 0) e->first_start_us = start_us;
    e->last_end_us = end_us;
    if (outcome == LOFT_NP_TIMED_OUT) e->timed_out++;
    else if (outcome == LOFT_NP_FAILED) e->failed++;
    if (budget_us > 0) {
        e->budget_us = budget_us;
        if (outcome == LOFT_NP_OK && dur_us >= (budget_us + 1) / 2) {
            e->near_misses++;
        }
    }
    loft_np_release();
}

static inline void loft_net_prof_report_to(FILE *out) {
    if (!loft_net_prof_enabled() || !out) return;
    loft_np_acquire();
    if (loft_np_events == 0) {
        if (loft_np_announced) {
            loft_np_release();
            return;
        }
        loft_np_announced = 1;
        loft_np_release();
        fputs("\n[net-profile] armed, and no socket operation was recorded.\n", out);
        fputs("  It records at the sockets the RUNTIME owns \xe2\x80\x94 engine_host, `loft debug --serve`, and placed-library workers.\n", out);
        fputs("  A library that opens its own sockets is not covered by arming the switch: "
              "its Rust bridge joins this report by calling "
              "`loft::net_profile::time(site, budget, || \xe2\x80\xa6)` around its own accept / read / "
              "write, which puts it on this timeline with these budgets.\n", out);
        return;
    }
    fputs("\n[net-profile] socket operations by site\n", out);
    fprintf(out, "  %-30s %6s %9s %9s %7s %6s %10s %10s %12s\n",
            "site", "calls", "avg_us", "max_us", "t/out", "fail", "near-miss", "bytes", "span_ms");
    size_t risky = 0;
    for (size_t i = 0; i < loft_np_nsites; i++) {
        const loft_np_site *e = &loft_np_sites[i];
        uint64_t avg = e->calls ? e->total_us / e->calls : 0;
        uint64_t span_ms = e->last_end_us > e->first_start_us
                         ? (e->last_end_us - e->first_start_us) / 1000ull : 0;
        char near_buf[40];
        if (e->budget_us == 0) {
            strcpy(near_buf, "-");
        } else {
            snprintf(near_buf, sizeof near_buf, "%llu /%lluus",
                     (unsigned long long) e->near_misses,
                     (unsigned long long) e->budget_us);
        }
        fprintf(out, "  %-30s %6llu %9llu %9llu %7llu %6llu %10s %10llu %12llu\n",
                e->site,
                (unsigned long long) e->calls,
                (unsigned long long) avg,
                (unsigned long long) e->max_us,
                (unsigned long long) e->timed_out,
                (unsigned long long) e->failed,
                near_buf,
                (unsigned long long) e->bytes,
                (unsigned long long) span_ms);
        if (e->near_misses > 0) risky++;
    }
    if (risky > 0) {
        fprintf(out, "  \xe2\x9a\xa0 %zu site(s) completed within 50%% of a deadline \xe2\x80\x94 a slower machine misses these\n",
                risky);
    }
    loft_np_release();
}

static inline void loft_net_prof_report(void) {
    loft_net_prof_report_to(stderr);
}
