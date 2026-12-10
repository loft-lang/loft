/* ── Text: the runtime's byte strings, and the clock (`loft_rt.h` builds on these) ─────────────
 * `loft_str` is a view, `loft_text` an owned, growable buffer; both hold bytes, not necessarily
 * UTF-8.  One home for what the C runtime and the components loft ships (@PLN205, `libloft_net`)
 * both use, so neither carries a copy: `loft_cc.h` comes first, then this. */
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
static char *loft_tp_take(loft_cx *cx, size_t cap) {
#ifdef LOFT_TP_OFF
    return (char *) malloc(cap);
#endif
    /* No context (a component built without the program's runtime): no pool. */
    if (!cx) return (char *) malloc(cap);
    int c = loft_tp_class(cx, cap);
    if (c >= 0 && cx->tp_n[c]) return cx->tp_blocks[c][--cx->tp_n[c]];
    return (char *) malloc(cap);
}
static void loft_tp_give(loft_cx *cx, char *p, size_t cap) {
#ifdef LOFT_TP_OFF
    free(p);
    return;
#endif
    if (!cx) {
        free(p);
        return;
    }
    int c = loft_tp_class(cx, cap);
    if (c >= 0 && cx->tp_n[c] < LOFT_TP_DEPTH) {
        cx->tp_blocks[c][cx->tp_n[c]++] = p;
        return;
    }
    free(p);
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
    char *p = loft_tp_take(cx, cap);
    if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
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
static void *loft_scratch(void *room, size_t room_size, size_t need) {
    if (need <= room_size) return room;
    void *p = malloc(need);
    if (!p) { fputs("loft: out of memory\n", stderr); abort(); }
    return p;
}

/* The scratch `p` grown from `had` to `need` bytes, its content kept: off the frame onto the
 * heap the first time, `realloc` after that. */
static void *loft_scratch_grow(void *p, void *room, size_t had, size_t need) {
    void *q = p == room ? malloc(need) : realloc(p, need);
    if (!q) { fputs("loft: out of memory\n", stderr); abort(); }
    if (p == room && had) memcpy(q, room, had);
    return q;
}

/* The end of a scratch: the heap's back to the heap, the frame's goes with the frame. */
static void loft_scratch_end(void *p, const void *room) {
    if (p != room) free(p);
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
 * argument, ended with `loft_scratch_end` after the call. */
static char *loft_cstr_in(loft_cx *cx, loft_str s, char *room, size_t room_size) {
    char *c = (char *) loft_scratch(room, room_size, s.len + 1);
    if (s.len) memcpy(c, s.p, s.len);
    c[s.len] = 0;
    return c;
}

static void loft_push_cstr(loft_cx *cx, loft_text *s, const char *p) {
    loft_push(cx, s, p, strlen(p));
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
