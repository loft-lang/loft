#ifdef LOFT_UPGRADE
/* ── The store upgrade (src/database/upgrade_map.rs, upgrade.rs, layout_parse.rs; @PLN196) ──────
 * A whole-image load of a store written under another layout CONVERTS it, as the interpreter
 * does (`@FR-L-Sound`, STORE_MODEL.md D30): the store's `.dschema` dump is read back into a
 * layout description, the program's own description is read from the text the emitter wrote
 * (`loft_upgrade`), the two give the upgrade map — where every new field's value comes from, how
 * each collection is rebuilt, or the first change it refuses and why — and the converter builds
 * a NEW store record by record: old bytes read only through the old description, new records
 * written only through the program's own allocate-and-file pair (`loft_pw_new`, `loft_pw_finish`,
 * the parse writer's `record_new` / `record_finish`).  An added field whose default is not a
 * constant is owed to the program's drain (`__upgrade_drain`, the `store_upgrade_owed_*`
 * natives), as is each `upgrade` routine call.  A refusal leaves the loaded value as it was. */

/* ── A growable byte buffer for the texts the map builds (paths, reasons, closures); its type
 * is declared beside the loader (`loft_image.h`) ── */

static void loft_ub_put(loft_cx *cx, loft_ub *b, const char *s, size_t n) {
    if (b->n + n + 1 > b->cap) {
        b->cap = (b->n + n + 1) * 2 + 32;
        b->p = (char *) realloc(b->p, b->cap);
        if (!b->p) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    memcpy(b->p + b->n, s, n);
    b->n += n;
    b->p[b->n] = 0;
}

static void loft_ub_puts(loft_cx *cx, loft_ub *b, const char *s) { loft_ub_put(cx, b, s, strlen(s)); }

static void loft_ub_printf(loft_cx *cx, loft_ub *b, const char *fmt, ...) {
    char small[256];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(small, sizeof small, fmt, ap);
    va_end(ap);
    if (n < 0) return;
    if ((size_t) n < sizeof small) { loft_ub_put(cx, b, small, (size_t) n); return; }
    char *big = (char *) malloc((size_t) n + 1);
    if (!big) { fputs("loft: out of memory\n", stderr); abort(); }
    va_start(ap, fmt);
    vsnprintf(big, (size_t) n + 1, fmt, ap);
    va_end(ap);
    loft_ub_put(cx, b, big, (size_t) n);
    free(big);
}

static const char *loft_ub_str(loft_cx *cx, const loft_ub *b) { return b->p ? b->p : ""; }
static void loft_ub_free(loft_cx *cx, loft_ub *b) { free(b->p); memset(b, 0, sizeof *b); }

static char *loft_up_dup(loft_cx *cx, const char *s, size_t n) {
    char *d = (char *) malloc(n + 1);
    if (!d) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(d, s, n);
    d[n] = 0;
    return d;
}

/* ── A layout description (`LayoutDesc`, src/database/descriptor.rs) ── */
#define LOFT_LN_NAME 0 /* a name with no node: a reference target outside the closure */
#define LOFT_LN_BASE 1
#define LOFT_LN_RECORD 2
#define LOFT_LN_EVALUE 3
#define LOFT_LN_CHOICES 4
#define LOFT_LN_BYTE 5
#define LOFT_LN_SHORT 6
#define LOFT_LN_INT 7
#define LOFT_LN_SHORTRAW 8
#define LOFT_LN_INTRAW 9
#define LOFT_LN_VECTOR 10
#define LOFT_LN_ARRAY 11
#define LOFT_LN_ITER 12
#define LOFT_LN_REF 13
#define LOFT_LN_CHILD 14

/* `BaseKind`, numbered as the seven seed rows of every type table. */
#define LOFT_LB_INTEGER 0
#define LOFT_LB_LONG 1
#define LOFT_LB_SINGLE 2
#define LOFT_LB_FLOAT 3
#define LOFT_LB_BOOLEAN 4
#define LOFT_LB_TEXT 5
#define LOFT_LB_CHARACTER 6

/* `Iterated`'s kinds. */
#define LOFT_LI_SORTED 0
#define LOFT_LI_ORDERED 1
#define LOFT_LI_HASH 2
#define LOFT_LI_INDEX 3
#define LOFT_LI_RADIX 4
#define LOFT_LI_TRIE 5

#define LOFT_LD_NONE 0xFFFFu

/* `LayoutField`. */
typedef struct {
    char *name;
    uint16_t pos, content, target;
    uint8_t nullable, elem_null; /* bit n: its elements n + 1 levels in are nullable */
    uint16_t *group;
    uint16_t ngroup;
} loft_lf;

/* One `LayoutNode`, with its name, size, dump line and the facts beside it. */
typedef struct {
    char *name;
    char *line;      /* its dump line, as the sidecar wrote it */
    char *placement; /* a keyed collection's placement token when it is not this build's */
    char *fns;       /* the functions a function value here may be, `918 save,921 buttons::save`; 0 for any other node */
    uint8_t kind, base, ikind, nullable, tag, linked, old_order;
    int32_t start;
    uint16_t size, elem;
    loft_lf *f;
    uint16_t nf;
    uint16_t *vt; /* a value enum's variant types (LOFT_LD_NONE for a unit variant) */
    char **vn;    /* … and names */
    uint16_t nv;
    uint16_t *keys; /* a keyed collection's key fields */
    uint8_t *asc;
    uint16_t nk;
    uint16_t prog; /* the program's type number of this node (the program's description only) */
} loft_ln;

typedef struct { loft_ln *n; uint16_t count; } loft_ld;

static void loft_ld_free(loft_cx *cx, loft_ld *d) {
    for (uint16_t i = 0; i < d->count; i++) {
        loft_ln *n = &d->n[i];
        free(n->name);
        free(n->line);
        free(n->placement);
        free(n->fns);
        for (uint16_t k = 0; k < n->nf; k++) { free(n->f[k].name); free(n->f[k].group); }
        free(n->f);
        free(n->vt);
        for (uint16_t k = 0; k < n->nv; k++) free(n->vn[k]);
        free(n->vn);
        free(n->keys);
        free(n->asc);
    }
    free(d->n);
    memset(d, 0, sizeof *d);
}

static uint16_t loft_ld_id(loft_cx *cx, const loft_ld *d, const char *name, size_t len) {
    for (uint16_t i = 0; i < d->count; i++)
        if (strlen(d->n[i].name) == len && memcmp(d->n[i].name, name, len) == 0) return i;
    return LOFT_LD_NONE;
}

static uint16_t loft_ld_add_name(loft_cx *cx, loft_ld *d, const char *name, size_t len) {
    d->n = (loft_ln *) realloc(d->n, ((size_t) d->count + 1) * sizeof *d->n);
    if (!d->n) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_ln *n = &d->n[d->count];
    memset(n, 0, sizeof *n);
    n->name = loft_up_dup(cx, name, len);
    n->elem = LOFT_LD_NONE;
    n->prog = LOFT_LD_NONE;
    return d->count++;
}

/* `matching`: the index of the closer of an opener before `s[from..]`; `->` closes nothing. */
static long loft_ld_matching(loft_cx *cx, const char *s, size_t len, size_t from) {
    int depth = 0;
    for (size_t i = from; i < len; i++) {
        char c = s[i];
        if (c == '<' || c == '[' || c == '(' || c == '{') depth++;
        else if (c == '>' && i > 0 && s[i - 1] == '-') continue;
        else if (c == '>' || c == ']' || c == ')' || c == '}') {
            if (depth == 0) return (long) i;
            depth--;
        }
    }
    return -1;
}

/* `split_top`: the parts of `s` split at every `, ` outside brackets, as (start, len) pairs. */
typedef struct { size_t at, len; } loft_span;

static loft_span *loft_ld_split(loft_cx *cx, const char *s, size_t len, size_t *count) {
    size_t cap = 4, n = 0, start = 0;
    loft_span *out = (loft_span *) malloc(cap * sizeof *out);
    if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
    int depth = 0;
    for (size_t i = 0; i < len; i++) {
        char c = s[i];
        if (c == '<' || c == '[' || c == '(' || c == '{') depth++;
        else if (c == '>' && i > 0 && s[i - 1] == '-') {}
        else if (c == '>' || c == ']' || c == ')' || c == '}') depth--;
        else if (c == ',' && depth == 0 && i + 1 < len && s[i + 1] == ' ') {
            if (n == cap) { cap *= 2; out = (loft_span *) realloc(out, cap * sizeof *out); }
            if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
            out[n].at = start;
            out[n].len = i - start;
            n++;
            start = i + 2;
            i++;
        }
    }
    if (n == cap) { cap++; out = (loft_span *) realloc(out, cap * sizeof *out); }
    if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
    out[n].at = start;
    out[n].len = len - start;
    *count = n + 1;
    return out;
}

static int loft_ld_prefix(loft_cx *cx, const char *s, size_t len, const char *pre) {
    size_t p = strlen(pre);
    return len >= p && memcmp(s, pre, p) == 0;
}

static int loft_ld_suffix(loft_cx *cx, const char *s, size_t len, const char *suf) {
    size_t p = strlen(suf);
    return len >= p && memcmp(s + len - p, suf, p) == 0;
}

/* A decimal number spanning exactly `s[0..len]`. */
static int loft_ld_num(loft_cx *cx, const char *s, size_t len, long long *out) {
    if (len == 0 || len > 20) return 0;
    char b[24];
    memcpy(b, s, len);
    b[len] = 0;
    char *end = 0;
    long long v = strtoll(b, &end, 10);
    if (!end || *end != 0) return 0;
    *out = v;
    return 1;
}

/* The parse of one dump: the line being read, and why it did not read. */
typedef struct { loft_ld *d; const char *line; loft_ub *err; } loft_ldp;

static int loft_ldp_fail(loft_cx *cx, loft_ldp *p, const char *what) {
    if (p->err->n == 0) loft_ub_printf(cx, p->err, "the store's layout line `%s` %s", p->line, what);
    return 0;
}

static int loft_ldp_type(loft_cx *cx, loft_ldp *p, const char *s, size_t len, uint16_t *out) {
    uint16_t id = loft_ld_id(cx, p->d, s, len);
    if (id == LOFT_LD_NONE) return loft_ldp_fail(cx, p, "names a type the dump does not describe");
    *out = id;
    return 1;
}

/* `Cx::fields`: `name@pos:type, …`. */
static int loft_ldp_fields(loft_cx *cx, loft_ldp *p, loft_ln *n, const char *s, size_t len) {
    if (len == 0) return 1;
    size_t count = 0;
    loft_span *sp = loft_ld_split(cx, s, len, &count);
    n->f = (loft_lf *) calloc(count, sizeof *n->f);
    if (!n->f) { fputs("loft: out of memory\n", stderr); abort(); }
    n->nf = (uint16_t) count;
    int ok = 1;
    for (size_t i = 0; i < count && ok; i++) {
        const char *f = s + sp[i].at;
        size_t fl = sp[i].len;
        const char *at = (const char *) memchr(f, '@', fl);
        const char *colon = at ? (const char *) memchr(at, ':', fl - (size_t) (at - f)) : 0;
        long long pos;
        if (!at || !colon || !loft_ld_num(cx, at + 1, (size_t) (colon - at - 1), &pos) || pos < 0 || pos > 0xFFFF) {
            ok = loft_ldp_fail(cx, p, "has a field that does not read");
            break;
        }
        loft_lf *lf = &n->f[i];
        lf->name = loft_up_dup(cx, f, (size_t) (at - f));
        lf->pos = (uint16_t) pos;
        lf->target = LOFT_LD_NONE;
        const char *tp = colon + 1;
        size_t tl = fl - (size_t) (tp - f);
        if (tl == 6 && memcmp(tp, "#65535", 6) == 0) lf->content = LOFT_LD_NONE;
        else ok = loft_ldp_type(cx, p, tp, tl, &lf->content);
    }
    free(sp);
    return ok;
}

/* `[0, 2]`. */
static int loft_ldp_plain_keys(loft_cx *cx, loft_ldp *p, loft_ln *n, const char *s, size_t len) {
    if (len < 2 || s[0] != '[' || s[len - 1] != ']') return loft_ldp_fail(cx, p, "has keys that are not a list");
    s++;
    len -= 2;
    n->keys = (uint16_t *) malloc((len / 3 + 2) * sizeof *n->keys);
    n->asc = (uint8_t *) malloc(len / 3 + 2);
    if (!n->keys || !n->asc) { fputs("loft: out of memory\n", stderr); abort(); }
    if (len == 0) return 1;
    size_t i = 0;
    while (i <= len) {
        size_t j = i;
        while (j < len && s[j] != ',') j++;
        long long k;
        if (!loft_ld_num(cx, s + i, j - i, &k) || k < 0 || k > 0xFFFF) return loft_ldp_fail(cx, p, "has a key that is not a field");
        n->keys[n->nk] = (uint16_t) k;
        n->asc[n->nk++] = 1;
        if (j >= len) break;
        i = j + 2;
    }
    return 1;
}

/* `[(0, true), (1, false)]`. */
static int loft_ldp_flagged_keys(loft_cx *cx, loft_ldp *p, loft_ln *n, const char *s, size_t len) {
    if (len < 2 || s[0] != '[' || s[len - 1] != ']') return loft_ldp_fail(cx, p, "has keys that are not a list");
    s++;
    len -= 2;
    n->keys = (uint16_t *) malloc((len / 8 + 2) * sizeof *n->keys);
    n->asc = (uint8_t *) malloc(len / 8 + 2);
    if (!n->keys || !n->asc) { fputs("loft: out of memory\n", stderr); abort(); }
    size_t i = 0;
    while (i < len) {
        if (s[i] != '(') return loft_ldp_fail(cx, p, "has a key that is not a pair");
        size_t j = i + 1;
        while (j < len && s[j] != ',') j++;
        long long k;
        if (j + 2 > len || !loft_ld_num(cx, s + i + 1, j - i - 1, &k) || k < 0 || k > 0xFFFF)
            return loft_ldp_fail(cx, p, "has a key that is not a field");
        const char *flag = s + j + 2;
        size_t rest = len - (j + 2);
        int asc;
        if (rest >= 5 && memcmp(flag, "true)", 5) == 0) { asc = 1; i = j + 2 + 5; }
        else if (rest >= 6 && memcmp(flag, "false)", 6) == 0) { asc = 0; i = j + 2 + 6; }
        else return loft_ldp_fail(cx, p, "has a key order that is not a boolean");
        n->keys[n->nk] = (uint16_t) k;
        n->asc[n->nk++] = (uint8_t) asc;
        if (i < len) {
            if (i + 2 > len || s[i] != ',' || s[i + 1] != ' ') return loft_ldp_fail(cx, p, "has keys that are not a list");
            i += 2;
        }
    }
    return 1;
}

/* This build's placement token of each keyed kind (`crate::placement`), and the baseline that
 * renders as no suffix. */
#define LOFT_PL_BASELINE "1"
#define LOFT_PL_INDEX "2"
#define LOFT_PL_RADIX "1"
#define LOFT_PL_TRIE "2"
/* LOFT_PL_HASH lives in loft_hash.h, beside the layout it names: the image gate reads it too. */

/* `placement_of`: 1 with `*foreign` set to a malloc'd token when the suffix records another
 * build's placement (0 when it is this build's), 0 when the suffix is malformed. */
static int loft_ld_placement(loft_cx *cx, const char *suffix, size_t len, const char *own, char **foreign) {
    *foreign = 0;
    int own_base = strcmp(own, LOFT_PL_BASELINE) == 0;
    if (len == 0) {
        if (!own_base) *foreign = loft_up_dup(cx, LOFT_PL_BASELINE, 1);
        return 1;
    }
    if (!loft_ld_prefix(cx, suffix, len, ",placement=")) return 0;
    const char *tok = suffix + 11;
    size_t tl = len - 11;
    if (!(tl == strlen(own) && memcmp(tok, own, tl) == 0) || own_base) *foreign = loft_up_dup(cx, tok, tl);
    return 1;
}

#define LOFT_KEY_ORDER ",order=1"

/* `Cx::collection`: `kind<E>(args)`. */
static int loft_ldp_collection(loft_cx *cx, loft_ldp *p, loft_ln *n, const char *s, size_t len) {
    const char *lt = (const char *) memchr(s, '<', len);
    if (!lt) return loft_ldp_fail(cx, p, "has parts this build does not know");
    size_t kl = (size_t) (lt - s);
    const char *rest = lt + 1;
    size_t rl = len - kl - 1;
    long close = loft_ld_matching(cx, rest, rl, 0);
    if (close < 0) return loft_ldp_fail(cx, p, "has an unbalanced `<`");
    if (!loft_ldp_type(cx, p, rest, (size_t) close, &n->elem)) return 0;
    const char *args = rest + close + 1;
    size_t al = rl - (size_t) close - 1;
    if (al < 2 || args[0] != '(' || args[al - 1] != ')') return loft_ldp_fail(cx, p, "misses its `(…)`");
    args++;
    al -= 2;
    if ((kl == 6 && memcmp(s, "vector", 6) == 0) || (kl == 5 && memcmp(s, "array", 5) == 0)) {
        if (!loft_ld_prefix(cx, args, al, "elem_size=")) return loft_ldp_fail(cx, p, "misses its elem_size");
        n->kind = kl == 6 ? LOFT_LN_VECTOR : LOFT_LN_ARRAY;
        return 1;
    }
    if (!loft_ld_prefix(cx, args, al, "keys=")) return loft_ldp_fail(cx, p, "misses its keys");
    const char *keys = args + 5;
    const char *es = 0;
    for (const char *q = keys; q + 11 <= args + al; q++)
        if (memcmp(q, ",elem_size=", 11) == 0) { es = q; break; }
    if (!es) return loft_ldp_fail(cx, p, "misses its keys");
    size_t keys_len = (size_t) (es - keys);
    const char *size_and_tag = es + 11;
    size_t st = al - (size_t) (size_and_tag - args);
    if (loft_ld_suffix(cx, size_and_tag, st, LOFT_KEY_ORDER)) st -= strlen(LOFT_KEY_ORDER);
    const char *comma = (const char *) memchr(size_and_tag, ',', st);
    const char *tag = comma ? comma : size_and_tag + st;
    size_t tag_len = comma ? st - (size_t) (comma - size_and_tag) : 0;
    const char *own = "";
    int flagged = 1;
    n->kind = LOFT_LN_ITER;
    if (kl == 6 && memcmp(s, "sorted", 6) == 0) n->ikind = LOFT_LI_SORTED;
    else if (kl == 7 && memcmp(s, "ordered", 7) == 0) n->ikind = LOFT_LI_ORDERED;
    else if (kl == 4 && memcmp(s, "hash", 4) == 0) { n->ikind = LOFT_LI_HASH; own = LOFT_PL_HASH; flagged = 0; }
    else if (kl == 5 && memcmp(s, "index", 5) == 0) { n->ikind = LOFT_LI_INDEX; own = LOFT_PL_INDEX; }
    else if (kl == 7 && memcmp(s, "spatial", 7) == 0) { n->ikind = LOFT_LI_RADIX; own = LOFT_PL_RADIX; flagged = 0; }
    else return loft_ldp_fail(cx, p, "has a collection kind this build does not know");
    if (!(flagged ? loft_ldp_flagged_keys(cx, p, n, keys, keys_len) : loft_ldp_plain_keys(cx, p, n, keys, keys_len))) return 0;
    if (!*own) {
        if (tag_len) return loft_ldp_fail(cx, p, "carries a placement on a sorted collection");
        return 1;
    }
    if (!loft_ld_placement(cx, tag, tag_len, own, &n->placement)) return loft_ldp_fail(cx, p, "has a malformed placement");
    return 1;
}

/* `Cx::parts`: one line's layout part. */
static int loft_ldp_parts(loft_cx *cx, loft_ldp *p, loft_ln *n, const char *s, size_t len) {
    if (len == 4 && memcmp(s, "base", 4) == 0) {
        static const char *const names[] = { "integer", "long", "single", "float", "boolean", "text", "character" };
        for (int b = 0; b < 7; b++)
            if (strcmp(n->name, names[b]) == 0) {
                n->kind = LOFT_LN_BASE;
                n->base = (uint8_t) b;
                return 1;
            }
        return loft_ldp_fail(cx, p, "is `base` but not one of the seven base types");
    }
    if (len == 7 && memcmp(s, "dbref12", 7) == 0) { n->kind = LOFT_LN_REF; return 1; }
    if (loft_ld_prefix(cx, s, len, "struct{") && s[len - 1] == '}') {
        n->kind = LOFT_LN_RECORD;
        return loft_ldp_fields(cx, p, n, s + 7, len - 8);
    }
    if (loft_ld_prefix(cx, s, len, "enumvalue[")) {
        const char *q = s + 10;
        const char *close = (const char *) memchr(q, ']', len - 10);
        long long tag;
        if (!close || close + 1 >= s + len || close[1] != '{' || s[len - 1] != '}' ||
            !loft_ld_num(cx, q, (size_t) (close - q), &tag) || tag < 0 || tag > 255)
            return loft_ldp_fail(cx, p, "is a malformed enumvalue");
        n->kind = LOFT_LN_EVALUE;
        n->tag = (uint8_t) tag;
        return loft_ldp_fields(cx, p, n, close + 2, (size_t) (s + len - 1 - (close + 2)));
    }
    if (loft_ld_prefix(cx, s, len, "enum{") && s[len - 1] == '}') {
        n->kind = LOFT_LN_CHOICES;
        const char *inner = s + 5;
        size_t il = len - 6;
        if (il == 0) return 1;
        size_t count = 0;
        loft_span *sp = loft_ld_split(cx, inner, il, &count);
        n->vt = (uint16_t *) malloc(count * sizeof *n->vt);
        n->vn = (char **) malloc(count * sizeof *n->vn);
        if (!n->vt || !n->vn) { fputs("loft: out of memory\n", stderr); abort(); }
        for (size_t i = 0; i < count; i++) {
            n->vt[i] = LOFT_LD_NONE;
            n->vn[i] = loft_up_dup(cx, inner + sp[i].at, sp[i].len); /* resolved after the last line */
        }
        n->nv = (uint16_t) count;
        free(sp);
        return 1;
    }
    static const char *const narrow[] = { "int4raw(", "shortraw(", "int4(", "short(", "byte(" };
    static const uint8_t nkind[] = { LOFT_LN_INTRAW, LOFT_LN_SHORTRAW, LOFT_LN_INT, LOFT_LN_SHORT, LOFT_LN_BYTE };
    for (int k = 0; k < 5; k++) {
        if (!loft_ld_prefix(cx, s, len, narrow[k]) || s[len - 1] != ')') continue;
        const char *q = s + strlen(narrow[k]);
        size_t ql = (size_t) (s + len - 1 - q);
        const char *null = 0;
        for (const char *r = q; r + 6 <= q + ql; r++)
            if (memcmp(r, ",null=", 6) == 0) { null = r; break; }
        long long start;
        if (!loft_ld_prefix(cx, q, ql, "start=") || !null || !loft_ld_num(cx, q + 6, (size_t) (null - q - 6), &start))
            return loft_ldp_fail(cx, p, "is a malformed narrow integer");
        size_t fl = ql - (size_t) (null + 6 - q);
        if (fl == 4 && memcmp(null + 6, "true", 4) == 0) n->nullable = 1;
        else if (!(fl == 5 && memcmp(null + 6, "false", 5) == 0)) return loft_ldp_fail(cx, p, "has a null flag that is not a boolean");
        n->kind = nkind[k];
        n->start = (int32_t) start;
        return 1;
    }
    if (loft_ld_prefix(cx, s, len, "childrec<") && s[len - 1] == '>') {
        n->kind = LOFT_LN_CHILD;
        return loft_ldp_type(cx, p, s + 9, len - 10, &n->elem);
    }
    if (loft_ld_prefix(cx, s, len, "trie<")) {
        const char *rest = s + 5;
        size_t rl = len - 5;
        long close = loft_ld_matching(cx, rest, rl, 0);
        if (close < 0) return loft_ldp_fail(cx, p, "is a malformed trie");
        const char *open = 0;
        for (long i = close - 1; i >= 0; i--)
            if (rest[i] == '[') { open = rest + i; break; }
        long long key;
        if (!open || rest[close - 1] != ']' || !loft_ld_num(cx, open + 1, (size_t) (rest + close - 1 - open - 1), &key) || key < 0)
            return loft_ldp_fail(cx, p, "has a malformed trie key");
        n->kind = LOFT_LN_ITER;
        n->ikind = LOFT_LI_TRIE;
        n->keys = (uint16_t *) malloc(sizeof *n->keys);
        n->asc = (uint8_t *) malloc(1);
        if (!n->keys || !n->asc) { fputs("loft: out of memory\n", stderr); abort(); }
        n->keys[0] = (uint16_t) key;
        n->asc[0] = 1;
        n->nk = 1;
        if (!loft_ldp_type(cx, p, rest, (size_t) (open - rest), &n->elem)) return 0;
        if (!loft_ld_placement(cx, rest + close + 1, rl - (size_t) close - 1, LOFT_PL_TRIE, &n->placement))
            return loft_ldp_fail(cx, p, "has a malformed trie placement");
        return 1;
    }
    return loft_ldp_collection(cx, p, n, s, len);
}

/* `LayoutDesc::key_orders` / `orders`: does a key over `elem` order by `placement::KEY_ORDER`? */
static int loft_ld_orders(loft_cx *cx, const loft_ld *d, uint16_t t, int depth) {
    if (t >= d->count) return 0;
    const char *nm = d->n[t].name;
    if (strcmp(nm, "float") == 0 || strcmp(nm, "single") == 0 || strcmp(nm, "text") == 0) return 1;
    if (d->n[t].kind == LOFT_LN_RECORD && depth < 8)
        for (uint16_t i = 0; i < d->n[t].nf; i++)
            if (loft_ld_orders(cx, d, d->n[t].f[i].content, depth + 1)) return 1;
    return 0;
}

static int loft_ld_key_orders(loft_cx *cx, const loft_ld *d, const loft_ln *n) {
    if (n->elem >= d->count) return 0;
    const loft_ln *e = &d->n[n->elem];
    if (e->kind != LOFT_LN_RECORD && e->kind != LOFT_LN_EVALUE) return 0;
    for (uint16_t k = 0; k < n->nk; k++)
        if (n->keys[k] < e->nf && loft_ld_orders(cx, d, e->f[n->keys[k]].content, 0)) return 1;
    return 0;
}

/* Whether a type that is held takes room; `err` set when it does not. */
static int loft_ld_sized(loft_cx *cx, const loft_ld *d, uint16_t t, loft_ub *err) {
    if (t >= d->count || d->n[t].size != 0) return 1;
    loft_ub_printf(cx, err, "the store's layout type `%s` has no size", d->n[t].name);
    return 0;
}

/* `LayoutDesc::sizes_hold` (`@FR-S-Sound` for the layout an image is read through): a field's and
 * an element's type takes room, a field and a variant lie inside the type that holds them, and no
 * type holds itself other than through a collection.  A reader follows these offsets as they are,
 * and an element's size is what bounds how many of them a file can hold.  A variant without
 * fields (its room and tag are its enum's) and a type nothing holds take no room of their own. */
static int loft_ld_sizes_hold(loft_cx *cx, const loft_ld *d, loft_ub *err) {
    /* In how many places each type is held, and the types nothing holds, to be taken away. */
    uint32_t *held = (uint32_t *) calloc((size_t) d->count + 1, sizeof *held);
    uint16_t *freed = (uint16_t *) malloc(((size_t) d->count + 1) * sizeof *freed);
    if (!held || !freed) { fputs("loft: out of memory\n", stderr); abort(); }
    uint32_t nfreed = 0, taken = 0;
    int ok = 1;
    for (uint16_t id = 0; ok && id < d->count; id++) {
        const loft_ln *n = &d->n[id];
        if (!loft_ld_sized(cx, d, n->elem, err)) {
            ok = 0;
            break;
        }
        int choices = n->kind == LOFT_LN_CHOICES;
        uint16_t parts = choices ? n->nv : n->kind == LOFT_LN_RECORD || n->kind == LOFT_LN_EVALUE ? n->nf : 0;
        for (uint16_t i = 0; i < parts; i++) {
            uint16_t part = choices ? n->vt[i] : n->f[i].content;
            uint32_t at = choices ? 0 : n->f[i].pos;
            if (part >= d->count) continue;
            if (!choices && !loft_ld_sized(cx, d, part, err)) {
                ok = 0;
                break;
            }
            if (at + d->n[part].size > n->size) {
                loft_ub_printf(cx, err, "the store's layout type `%s` at byte %u does not lie inside `%s`, which takes %u",
                               d->n[part].name, at, n->name, (unsigned) n->size);
                ok = 0;
                break;
            }
            held[part]++;
        }
    }
    for (uint16_t id = 0; ok && id < d->count; id++)
        if (held[id] == 0) freed[nfreed++] = id;
    while (ok && taken < nfreed) {
        const loft_ln *n = &d->n[freed[taken++]];
        int choices = n->kind == LOFT_LN_CHOICES;
        uint16_t parts = choices ? n->nv : n->kind == LOFT_LN_RECORD || n->kind == LOFT_LN_EVALUE ? n->nf : 0;
        for (uint16_t i = 0; i < parts; i++) {
            uint16_t part = choices ? n->vt[i] : n->f[i].content;
            if (part < d->count && --held[part] == 0) freed[nfreed++] = part;
        }
    }
    /* The types of a ring are never free. */
    for (uint16_t id = 0; ok && id < d->count; id++)
        if (held[id] != 0) {
            loft_ub_printf(cx, err, "the store's layout type `%s` holds itself", d->n[id].name);
            ok = 0;
        }
    free(held);
    free(freed);
    return ok;
}

/* `LayoutDesc::from_dump`: the dump (from its `@endian` line) read into `d`; 0 with `err` set when
 * a line does not read.  Ids are given in line order. */
static int loft_ld_parse(loft_cx *cx, loft_ld *d, const char *dump, loft_ub *err) {
    memset(d, 0, sizeof *d);
    const char *own = "@endian\tlittle";
    {
        uint16_t probe = 1;
        if (*(const uint8_t *) &probe == 0) own = "@endian\tbig";
    }
    const char *nl = strchr(dump, '\n');
    size_t first = nl ? (size_t) (nl - dump) : strlen(dump);
    if (first != strlen(own) || memcmp(dump, own, first) != 0) {
        loft_ub_printf(cx, err, "the store was written on a host of the other byte order");
        return 0;
    }
    /* Pass 1: every type's name, so a part can name a type whose line comes later. */
    const char *at = nl ? nl + 1 : dump + first;
    const char *lines = at;
    while (*at) {
        const char *end = strchr(at, '\n');
        size_t len = end ? (size_t) (end - at) : strlen(at);
        if (len) {
            const char *tab = (const char *) memchr(at, '\t', len);
            if (!tab) {
                loft_ub_printf(cx, err, "the store's layout has a line that is not a layout line");
                return 0;
            }
            if (loft_ld_id(cx, d, at, (size_t) (tab - at)) != LOFT_LD_NONE) {
                loft_ub_printf(cx, err, "the store's layout describes `%.*s` twice", (int) (tab - at), at);
                return 0;
            }
            uint16_t id = loft_ld_add_name(cx, d, at, (size_t) (tab - at));
            d->n[id].line = loft_up_dup(cx, at, len);
        }
        if (!end) break;
        at = end + 1;
    }
    (void) lines;
    /* Pass 2: each line's size and parts. */
    for (uint16_t id = 0; id < d->count; id++) {
        loft_ln *n = &d->n[id];
        const char *line = n->line;
        const char *t1 = strchr(line, '\t');
        const char *t2 = t1 ? strchr(t1 + 1, '\t') : 0;
        long long size;
        loft_ldp p = { d, line, err };
        if (!t2 || !loft_ld_prefix(cx, t1 + 1, (size_t) (t2 - t1 - 1), "size=") ||
            !loft_ld_num(cx, t1 + 6, (size_t) (t2 - t1 - 6), &size) || size < 0 || size > 0xFFFF)
            return loft_ldp_fail(cx, &p, "has no size");
        n->size = (uint16_t) size;
        if (!loft_ldp_parts(cx, &p, &d->n[id], t2 + 1, strlen(t2 + 1))) return 0;
    }
    /* `resolve_variants`: a struct-enum's variants are all types (an `enumvalue` whose tag is its
     * position plus one, or a record holding only the tag field), a value enum's none. */
    for (uint16_t id = 0; id < d->count; id++) {
        loft_ln *n = &d->n[id];
        if (n->kind != LOFT_LN_CHOICES) continue;
        int explicit_ = 0, all = 1;
        for (uint16_t i = 0; i < n->nv; i++) {
            char *v = n->vn[i];
            char *eq = strchr(v, '=');
            const char *ty = v;
            size_t tl = strlen(v);
            if (eq) {
                explicit_ = 1;
                ty = eq + 1;
                tl = strlen(ty);
            }
            uint16_t t = loft_ld_id(cx, d, ty, tl);
            int typed = 0;
            if (t != LOFT_LD_NONE) {
                const loft_ln *tn = &d->n[t];
                if (tn->kind == LOFT_LN_EVALUE) typed = tn->tag == i + 1;
                else if (tn->kind == LOFT_LN_RECORD) typed = tn->nf > 0 && strcmp(tn->f[0].name, "enum") == 0;
            }
            if (!typed) t = LOFT_LD_NONE;
            all &= t != LOFT_LD_NONE;
            if (eq) *eq = 0;
            n->vt[i] = t;
        }
        if (!all) {
            if (explicit_) {
                loft_ub_printf(cx, err, "the store's layout type `%s` names a variant type that is not one of its variants", n->name);
                return 0;
            }
            for (uint16_t i = 0; i < n->nv; i++) n->vt[i] = LOFT_LD_NONE;
        }
    }
    /* loft#2237 — a keyed line without the key-order suffix its key takes was written under the
     * old order. */
    for (uint16_t id = 0; id < d->count; id++) {
        loft_ln *n = &d->n[id];
        if (n->kind != LOFT_LN_ITER || !(n->ikind == LOFT_LI_SORTED || n->ikind == LOFT_LI_ORDERED || n->ikind == LOFT_LI_INDEX))
            continue;
        int ordered = loft_ld_suffix(cx, n->line, strlen(n->line), LOFT_KEY_ORDER ")");
        int takes = loft_ld_key_orders(cx, d, n);
        if (takes && !ordered) n->old_order = 1;
        else if (!takes && ordered) {
            loft_ub_printf(cx, err, "the store's layout type `%s` carries a key order its key does not take", n->name);
            return 0;
        }
    }
    return loft_ld_sizes_hold(cx, d, err);
}

/* `LayoutDesc::apply_facts`: the facts the dump does not render — linked types, nullable fields,
 * reference targets (a target outside the closure is a name with no node) and index groups. */
static int loft_ld_facts(loft_cx *cx, loft_ld *d, const char *facts, loft_ub *err) {
    const char *at = facts;
    while (at && *at) {
        const char *end = strchr(at, '\n');
        size_t len = end ? (size_t) (end - at) : strlen(at);
        if (len) {
            const char *tab = (const char *) memchr(at, '\t', len);
            if (!tab) {
                loft_ub_printf(cx, err, "the store's layout has a fact that does not read");
                return 0;
            }
            const char *what = at;
            size_t wl = (size_t) (tab - at);
            const char *fact = tab + 1;
            size_t fl = len - wl - 1;
            if (fl == 6 && memcmp(fact, "linked", 6) == 0) {
                uint16_t id = loft_ld_id(cx, d, what, wl);
                if (id == LOFT_LD_NONE) {
                    loft_ub_printf(cx, err, "the store's layout facts name no type `%.*s`", (int) wl, what);
                    return 0;
                }
                d->n[id].linked = 1;
            } else if (loft_ld_prefix(cx, fact, fl, "functions=")) {
                uint16_t id = loft_ld_id(cx, d, what, wl);
                if (id == LOFT_LD_NONE) {
                    loft_ub_printf(cx, err, "the store's layout facts name no type `%.*s`", (int) wl, what);
                    return 0;
                }
                free(d->n[id].fns);
                d->n[id].fns = loft_up_dup(cx, fact + 10, fl - 10);
            } else {
                /* The field is after the last top-level dot. */
                long dot = -1;
                int depth = 0;
                for (size_t i = 0; i < wl; i++) {
                    char c = what[i];
                    if (c == '<' || c == '[' || c == '(' || c == '{') depth++;
                    else if (c == '>' || c == ']' || c == ')' || c == '}') depth--;
                    else if (c == '.' && depth == 0) dot = (long) i;
                }
                if (dot < 0) {
                    loft_ub_printf(cx, err, "the store's layout fact `%.*s` names no field", (int) wl, what);
                    return 0;
                }
                uint16_t id = loft_ld_id(cx, d, what, (size_t) dot);
                if (id == LOFT_LD_NONE) {
                    loft_ub_printf(cx, err, "the store's layout facts name no type `%.*s`", (int) dot, what);
                    return 0;
                }
                uint16_t target = LOFT_LD_NONE;
                if (loft_ld_prefix(cx, fact, fl, "target=")) {
                    target = loft_ld_id(cx, d, fact + 7, fl - 7);
                    if (target == LOFT_LD_NONE) target = loft_ld_add_name(cx, d, fact + 7, fl - 7);
                }
                loft_ln *n = &d->n[id];
                if (n->kind != LOFT_LN_RECORD && n->kind != LOFT_LN_EVALUE) {
                    loft_ub_printf(cx, err, "the store's layout type `%s` has no fields", n->name);
                    return 0;
                }
                const char *fname = what + dot + 1;
                size_t fnl = wl - (size_t) dot - 1;
                loft_lf *f = 0;
                for (uint16_t i = 0; i < n->nf && !f; i++)
                    if (strlen(n->f[i].name) == fnl && memcmp(n->f[i].name, fname, fnl) == 0) f = &n->f[i];
                if (!f) {
                    loft_ub_printf(cx, err, "the store's layout type `%s` has no field `%.*s`", n->name, (int) fnl, fname);
                    return 0;
                }
                if (fl == 8 && memcmp(fact, "nullable", 8) == 0) f->nullable = 1;
                else if (loft_ld_prefix(cx, fact, fl, "elements=")) {
                    long long v;
                    if (!loft_ld_num(cx, fact + 9, fl - 9, &v) || v < 0 || v > 0xFF) {
                        loft_ub_printf(cx, err, "the store's layout has a bad elements `%.*s`", (int) (fl - 9), fact + 9);
                        return 0;
                    }
                    f->elem_null = (uint8_t) v;
                }
                else if (target != LOFT_LD_NONE) f->target = target;
                else if (loft_ld_prefix(cx, fact, fl, "group=")) {
                    const char *g = fact + 6;
                    size_t gl = fl - 6, i = 0;
                    /* A second `group=` for one field replaces the first, as the interpreter's
                     * reader does: the count starts again with the room. */
                    free(f->group);
                    f->ngroup = 0;
                    f->group = (uint16_t *) malloc((gl / 2 + 2) * sizeof *f->group);
                    if (!f->group) { fputs("loft: out of memory\n", stderr); abort(); }
                    while (i <= gl) {
                        size_t j = i;
                        while (j < gl && g[j] != ',') j++;
                        long long v;
                        if (!loft_ld_num(cx, g + i, j - i, &v) || v < 0 || v > 0xFFFF) {
                            loft_ub_printf(cx, err, "the store's layout has a bad group `%.*s`", (int) gl, g);
                            return 0;
                        }
                        f->group[f->ngroup++] = (uint16_t) v;
                        if (j >= gl) break;
                        i = j + 1;
                    }
                } else {
                    loft_ub_printf(cx, err, "the store's layout has an unknown fact `%.*s`", (int) fl, fact);
                    return 0;
                }
            }
        }
        if (!end) break;
        at = end + 1;
    }
    return 1;
}

/* `recorded_layout` over a whole `.dschema` text: its description with its facts, the root it
 * names (a version-1 sidecar names none: the one type nothing refers to), the release that wrote
 * it and the slot its references name (-1: none recorded).  0 with `err` set otherwise. */
typedef struct { uint16_t root; long slot; char version[64]; } loft_ld_head;

static int loft_ld_unreferenced(loft_cx *cx, const loft_ld *d, uint16_t *root) {
    uint8_t *ref = (uint8_t *) calloc(d->count ? d->count : 1, 1);
    if (!ref) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint16_t i = 0; i < d->count; i++) {
        const loft_ln *n = &d->n[i];
        for (uint16_t k = 0; k < n->nf; k++) if (n->f[k].content < d->count) ref[n->f[k].content] = 1;
        for (uint16_t k = 0; k < n->nv; k++) if (n->vt[k] < d->count) ref[n->vt[k]] = 1;
        if (n->elem < d->count) ref[n->elem] = 1;
    }
    int found = 0;
    for (uint16_t i = 0; i < d->count; i++)
        if (d->n[i].kind != LOFT_LN_NAME && !ref[i]) { *root = i; found++; }
    free(ref);
    return found == 1;
}

static int loft_ld_read_sidecar(loft_cx *cx, loft_ld *d, const char *text, const char *what, loft_ld_head *h, loft_ub *err) {
    memset(h, 0, sizeof *h);
    h->slot = -1;
    h->root = LOFT_LD_NONE;
    const char *fence = strstr(text, "\n--\n");
    if (!fence || strncmp(text, "LOFT-DSCHEMA v", 14) != 0) {
        loft_ub_printf(cx, err, "%s.dschema is not a layout file", what);
        return 0;
    }
    const char *root = 0;
    size_t root_len = 0;
    for (const char *line = strchr(text, '\n'); line && line < fence;) {
        const char *start = line + 1, *end = strchr(start, '\n');
        if (!end || end > fence) end = fence;
        size_t len = (size_t) (end - start);
        if (loft_ld_prefix(cx, start, len, "root=")) { root = start + 5; root_len = len - 5; }
        else if (loft_ld_prefix(cx, start, len, "slot=")) {
            long long v;
            if (loft_ld_num(cx, start + 5, len - 5, &v)) h->slot = (long) v;
        } else if (loft_ld_prefix(cx, start, len, "version=")) {
            size_t vl = len - 8 < sizeof h->version - 1 ? len - 8 : sizeof h->version - 1;
            memcpy(h->version, start + 8, vl);
            h->version[vl] = 0;
        }
        line = end < fence ? end : 0;
    }
    const char *dump = fence + 4;
    const char *facts = strstr(dump, "--facts--\n");
    char *dtext = loft_up_dup(cx, dump, facts ? (size_t) (facts - dump) : strlen(dump));
    int ok = loft_ld_parse(cx, d, dtext, err);
    free(dtext);
    if (ok && facts) ok = loft_ld_facts(cx, d, facts + 10, err);
    if (!ok) return 0;
    if (root && root_len) h->root = loft_ld_id(cx, d, root, root_len);
    if (h->root == LOFT_LD_NONE && !loft_ld_unreferenced(cx, d, &h->root)) h->root = LOFT_LD_NONE;
    if (h->root == LOFT_LD_NONE) {
        loft_ub_printf(cx, err, "%s.dschema does not say which of its types is the store's root", what);
        return 0;
    }
    /* `@FR-S-Sound`: the root is held by the store itself. */
    return loft_ld_sized(cx, d, h->root, err);
}

/* ── The upgrade map (`UpgradeMap::derive_with`, src/database/upgrade_map.rs) ── */
#define LOFT_HOW_SAME 0
#define LOFT_HOW_RECORD 1
#define LOFT_HOW_WIDEN 2
#define LOFT_HOW_VARIANTS 3
#define LOFT_HOW_REFERENCE 4
#define LOFT_HOW_ELEMENTS 5
#define LOFT_HOW_CHILD 6
#define LOFT_HOW_FUNCTION 7

#define LOFT_FF_OLD 0
#define LOFT_FF_DEFAULT 1
#define LOFT_FF_GROUP 2
#define LOFT_FF_LAYOUT 3
#define LOFT_FF_PRESENT 4 /* a stored null takes the default (@FR-L-Upgrade-Null) */

/* `FieldFrom`. */
typedef struct { uint8_t from; uint16_t field, source; uint32_t pair; } loft_ff;

/* `Held`: where a layout holds a value that may be absent — a record of its own the field names,
 * the enum in the field, a nullable struct in the field (tag `some` and the struct `at` bytes
 * in), or a struct the field always holds.  Record 0 and tag 0 are absent. */
#define LOFT_HELD_OUT 0
#define LOFT_HELD_INLINE 1
#define LOFT_HELD_TAGGED 2
#define LOFT_HELD_PLAIN 3
typedef struct { uint8_t kind, some; uint16_t at; } loft_held;

/* `Pair`: an (old, new) pair of description ids and how a value crosses it. */
typedef struct {
    uint16_t old, nw;
    uint8_t how;
    loft_ff *plan;
    uint16_t nplan;
    int32_t *vto;   /* per old variant its new discriminant index, -1 when it is gone */
    int64_t *vpair; /* per old variant the pair of its fields, -1 for none */
    uint16_t nv;
    uint32_t elem;
    uint8_t fill;   /* LOFT_HOW_ELEMENTS: a null element takes its type's default */
    loft_held was, now; /* LOFT_HOW_CHILD: where each layout holds the value */
} loft_upair;

typedef struct { uint16_t old, nw; uint32_t at; } loft_umemo;

typedef struct {
    const loft_ld *od, *nd;
    /* `routines`: per new record type with an `upgrade` routine, its `old` struct (new ids). */
    const uint16_t *rt_new, *rt_old;
    uint32_t nrt;
    loft_upair *p;
    uint32_t np, cap;
    loft_umemo *memo;
    uint32_t nm, mcap;
    /* `projections`: per new record type, the pair filling its routine's `old`. */
    uint16_t *proj_new;
    uint32_t *proj_pair;
    uint32_t nproj;
    char **cl_old, **cl_new;
    /* `whole_copies`: an unchanged record or collection may be copied as it is; off, only a
     * leaf is, and everything else is carried through the description. */
    int whole_copies;
    /* `UpgradeMap::fills_null`: a field, or the elements of one, lost its `?`. */
    int fills_null;
    /* `Deriver::lost`: the `?`s the value of the next pair lost, bit 0 its own, bit n that of its
     * elements n levels in. */
    uint32_t lost;
    /* The first refusal, `path: reason`; the converter runs no map that has one. */
    loft_ub refusal;
} loft_upmap;

static void loft_um_free(loft_cx *cx, loft_upmap *m) {
    for (uint32_t i = 0; i < m->np; i++) { free(m->p[i].plan); free(m->p[i].vto); free(m->p[i].vpair); }
    free(m->p);
    free(m->memo);
    free(m->proj_new);
    free(m->proj_pair);
    if (m->cl_old) for (uint16_t i = 0; i < m->od->count; i++) free(m->cl_old[i]);
    if (m->cl_new) for (uint16_t i = 0; i < m->nd->count; i++) free(m->cl_new[i]);
    free(m->cl_old);
    free(m->cl_new);
    loft_ub_free(cx, &m->refusal);
}

static const loft_ld *loft_um_desc(loft_cx *cx, const loft_upmap *m, int nw) { return nw ? m->nd : m->od; }

static int loft_um_has_node(loft_cx *cx, const loft_ld *d, uint16_t id) { return id < d->count && d->n[id].kind != LOFT_LN_NAME; }

/* `Deriver::name`: a type's name, `#<id>` for one the description has none for. */
static void loft_um_name(loft_cx *cx, const loft_upmap *m, int nw, uint16_t id, loft_ub *out) {
    const loft_ld *d = loft_um_desc(cx, m, nw);
    if (id < d->count) loft_ub_puts(cx, out, d->n[id].name);
    else loft_ub_printf(cx, out, "#%u", (unsigned) id);
}

static const char *loft_um_name_of(loft_cx *cx, const loft_upmap *m, int nw, uint16_t id) {
    const loft_ld *d = loft_um_desc(cx, m, nw);
    return id < d->count ? d->n[id].name : "?";
}

static int loft_um_same_name(loft_cx *cx, const loft_upmap *m, uint16_t old, uint16_t nw) {
    if (old >= m->od->count || nw >= m->nd->count) return 0;
    return strcmp(m->od->n[old].name, m->nd->n[nw].name) == 0;
}

static int loft_um_strcmp(const void *a, const void *b) { return strcmp(*(char *const *) a, *(char *const *) b); }

/* The next of the functions `l` lists (`loft_ln.fns`), from `*l` on: its number and its name. */
static int loft_fnl_next(const char **l, uint32_t *nr, const char **name, size_t *len) {
    const char *at = *l, *sp = at ? strchr(at, ' ') : 0;
    if (!sp) return 0;
    *nr = (uint32_t) strtoul(at, 0, 10);
    *name = sp + 1;
    *len = strcspn(sp + 1, ",");
    *l = sp + 1 + *len + (sp[1 + *len] == ',');
    return 1;
}

/* `How::Function`: the number `now` gives the function that `was` gives `nr`; 0 when `now` has none
 * of that name.  `name` is what `was` calls it, 0 for a function without a name. */
static int loft_fnl_move(const char *was, const char *now, uint32_t nr, uint32_t *to, const char **name, size_t *len) {
    uint32_t k;
    const char *n;
    size_t nl;
    *to = 0;
    *name = 0;
    *len = 0;
    if (nr == 0) return 1;
    while (loft_fnl_next(&was, &k, &n, &nl))
        if (k == nr) { *name = n; *len = nl; break; }
    if (!*name) return 0;
    while (loft_fnl_next(&now, &k, &n, &nl))
        if (nl == *len && memcmp(n, *name, nl) == 0) { *to = k; return 1; }
    return 0;
}

/* `Stores::lost_function`: what a load says of a stored function this program does not have at
 * `place`. */
static void loft_fnl_lost(loft_cx *cx, loft_ub *out, const char *place, const char *name, size_t len) {
    loft_ub_printf(cx, out, "%s: the store holds ", place);
    if (name) loft_ub_printf(cx, out, "the function `%.*s`, which this program does not have there", (int) len, name);
    else loft_ub_puts(cx, out, "a function without a name");
    loft_ub_puts(cx, out, ". It takes its default.\n");
}

/* `Deriver::closure`: the dump lines of `id`'s whole closure, sorted, with the facts the dump
 * does not render; equal for two types iff a value of one can be copied as the other. */
static const char *loft_um_closure(loft_cx *cx, loft_upmap *m, int nw, uint16_t id) {
    const loft_ld *d = loft_um_desc(cx, m, nw);
    char ***cache = nw ? &m->cl_new : &m->cl_old;
    if (!*cache) {
        *cache = (char **) calloc(d->count ? d->count : 1, sizeof(char *));
        if (!*cache) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    if (id < d->count && (*cache)[id]) return (*cache)[id];
    uint8_t *seen = (uint8_t *) calloc(d->count ? d->count : 1, 1);
    /* A type is marked when it is PUSHED, so it is pushed once and the stack never holds more
     * than the layout has types — however many fields name one type.  A number that is not one
     * of the layout's types is not followed. */
    uint16_t *stack = (uint16_t *) malloc(((size_t) d->count + 1) * sizeof *stack);
    if (!seen || !stack) { fputs("loft: out of memory\n", stderr); abort(); }
    size_t sp = 0;
#define LOFT_UP_REACH(t) do { uint16_t loft_t_ = (t); \
        if (loft_t_ != LOFT_LD_NONE && loft_t_ < d->count && !seen[loft_t_]) { seen[loft_t_] = 1; stack[sp++] = loft_t_; } } while (0)
    LOFT_UP_REACH(id);
    while (sp) {
        const loft_ln *n = &d->n[stack[--sp]];
        switch (n->kind) {
        case LOFT_LN_RECORD:
        case LOFT_LN_EVALUE:
            for (uint16_t k = 0; k < n->nf; k++) LOFT_UP_REACH(n->f[k].content);
            break;
        case LOFT_LN_CHOICES:
            for (uint16_t k = 0; k < n->nv; k++) LOFT_UP_REACH(n->vt[k]);
            break;
        case LOFT_LN_VECTOR:
        case LOFT_LN_ARRAY:
        case LOFT_LN_CHILD:
        case LOFT_LN_ITER:
            LOFT_UP_REACH(n->elem);
            break;
        default: break;
        }
    }
#undef LOFT_UP_REACH
    size_t cap = 16, nl = 0;
    char **lines = (char **) malloc(cap * sizeof *lines);
    if (!lines) { fputs("loft: out of memory\n", stderr); abort(); }
#define LOFT_UM_LINE(s)                                                                          \
    do {                                                                                         \
        if (nl == cap) { cap *= 2; lines = (char **) realloc(lines, cap * sizeof *lines); }      \
        if (!lines) { fputs("loft: out of memory\n", stderr); abort(); }                         \
        lines[nl++] = (s);                                                                       \
    } while (0)
    int has_ref = 0;
    for (uint16_t t = 0; t < d->count; t++) has_ref |= seen[t] && d->n[t].kind == LOFT_LN_REF;
    if (has_ref) LOFT_UM_LINE(loft_up_dup(cx, nw ? "@ref new" : "@ref old", 8));
    for (uint16_t t = 0; t < d->count; t++) {
        if (!seen[t]) continue;
        const loft_ln *n = &d->n[t];
        /* A `File` names a handle of the process that wrote it, which the conversion of its
         * record drops (`@FR-H-Handle`): a closure holding one is never copied whole either. */
        if (strcmp(n->name, "File") == 0) LOFT_UM_LINE(loft_up_dup(cx, nw ? "@file new" : "@file old", 9));
        if (n->kind != LOFT_LN_NAME) LOFT_UM_LINE(loft_up_dup(cx, n->line, strlen(n->line)));
        if (n->fns) {
            loft_ub b = { 0, 0, 0 };
            loft_ub_printf(cx, &b, "%s=%s", n->name, n->fns);
            LOFT_UM_LINE(b.p);
        }
        if (n->kind == LOFT_LN_RECORD || n->kind == LOFT_LN_EVALUE)
            for (uint16_t k = 0; k < n->nf; k++) {
                loft_ub b = { 0, 0, 0 };
                if (n->f[k].nullable) {
                    loft_ub_printf(cx, &b, "%s.%s?", n->name, n->f[k].name);
                    LOFT_UM_LINE(b.p);
                }
                if (n->f[k].elem_null) {
                    loft_ub e = { 0, 0, 0 };
                    loft_ub_printf(cx, &e, "%s.%s[%x]?", n->name, n->f[k].name, (unsigned) n->f[k].elem_null);
                    LOFT_UM_LINE(e.p);
                }
                if (n->f[k].target != LOFT_LD_NONE) {
                    loft_ub c = { 0, 0, 0 };
                    loft_ub_printf(cx, &c, "%s.%s->", n->name, n->f[k].name);
                    loft_um_name(cx, m, nw, n->f[k].target, &c);
                    LOFT_UM_LINE(c.p);
                }
            }
    }
#undef LOFT_UM_LINE
    qsort(lines, nl, sizeof *lines, loft_um_strcmp);
    loft_ub all = { 0, 0, 0 };
    loft_ub_puts(cx, &all, "");
    for (size_t i = 0; i < nl; i++) {
        if (i) loft_ub_puts(cx, &all, "\n");
        loft_ub_puts(cx, &all, lines[i]);
        free(lines[i]);
    }
    free(lines);
    free(seen);
    free(stack);
    if (id < d->count) (*cache)[id] = all.p;
    else {
        /* An id the description has no row for: cached nowhere, so freed by the next call. */
        free(cx->upgrade_loose);
        cx->upgrade_loose = all.p;
    }
    return all.p;
}

static void loft_um_refuse(loft_cx *cx, loft_upmap *m, const char *path, const char *reason) {
    if (m->refusal.n) return;
    loft_ub_printf(cx, &m->refusal, "%s: %s", path, reason);
}

/* The pair `(old, nw)` is met as from here on. */
static void loft_um_memo(loft_cx *cx, loft_upmap *m, uint16_t old, uint16_t nw, uint32_t at) {
    for (uint32_t i = 0; i < m->nm; i++)
        if (m->memo[i].old == old && m->memo[i].nw == nw) { m->memo[i].at = at; return; }
    if (m->nm == m->mcap) {
        m->mcap = m->mcap ? m->mcap * 2 : 16;
        m->memo = (loft_umemo *) realloc(m->memo, m->mcap * sizeof *m->memo);
        if (!m->memo) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    m->memo[m->nm].old = old;
    m->memo[m->nm].nw = nw;
    m->memo[m->nm].at = at;
    m->nm++;
}

static uint32_t loft_um_push(loft_cx *cx, loft_upmap *m, uint16_t old, uint16_t nw, uint8_t how) {
    if (m->np == m->cap) {
        m->cap = m->cap ? m->cap * 2 : 16;
        m->p = (loft_upair *) realloc(m->p, m->cap * sizeof *m->p);
        if (!m->p) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    loft_upair *p = &m->p[m->np];
    memset(p, 0, sizeof *p);
    p->old = old;
    p->nw = nw;
    p->how = how;
    uint32_t at = m->np++;
    loft_um_memo(cx, m, old, nw, at);
    return at;
}

static void loft_um_unmemo(loft_cx *cx, loft_upmap *m, uint16_t old, uint16_t nw) {
    for (uint32_t i = 0; i < m->nm; i++)
        if (m->memo[i].old == old && m->memo[i].nw == nw) { m->memo[i] = m->memo[--m->nm]; return; }
}

static int loft_um_routine(loft_cx *cx, const loft_upmap *m, uint16_t nw, uint16_t *old) {
    for (uint32_t i = 0; i < m->nrt; i++)
        if (m->rt_new[i] == nw) { if (old) *old = m->rt_old[i]; return 1; }
    return 0;
}

static int loft_um_projected(loft_cx *cx, const loft_upmap *m, uint16_t nw) {
    for (uint32_t i = 0; i < m->nproj; i++) if (m->proj_new[i] == nw) return 1;
    return 0;
}

/* `number_range`: the values a number's encoding holds; 0 for a type that is not a number. */
static int loft_um_range(loft_cx *cx, const loft_ln *n, int64_t *lo, int64_t *hi, int *nullable) {
    int64_t s = n->start;
    switch (n->kind) {
    case LOFT_LN_BASE:
        if (n->base != LOFT_LB_INTEGER && n->base != LOFT_LB_LONG) return 0;
        *lo = INT64_MIN + 1; *hi = INT64_MAX; *nullable = 1; return 1;
    case LOFT_LN_BYTE: *lo = s; *hi = s + 255 - n->nullable; *nullable = n->nullable; return 1;
    case LOFT_LN_SHORT: *lo = s; *hi = s + 65534; *nullable = n->nullable; return 1;
    case LOFT_LN_SHORTRAW: *lo = s; *hi = s + 65535 - n->nullable; *nullable = n->nullable; return 1;
    case LOFT_LN_INT: *lo = (int64_t) INT32_MIN + 1; *hi = INT32_MAX; *nullable = n->nullable; return 1;
    case LOFT_LN_INTRAW: *lo = 0; *hi = (int64_t) UINT32_MAX - n->nullable; *nullable = n->nullable; return 1;
    default: return 0;
    }
}

/* `kind_word`. */
static const char *loft_um_kind_word(loft_cx *cx, const loft_ln *n) {
    switch (n->kind) {
    case LOFT_LN_BASE:
        switch (n->base) {
        case LOFT_LB_TEXT: return "text";
        case LOFT_LB_BOOLEAN: return "boolean";
        case LOFT_LB_CHARACTER: return "character";
        case LOFT_LB_SINGLE:
        case LOFT_LB_FLOAT: return "a float";
        default: return "an integer";
        }
    case LOFT_LN_BYTE:
    case LOFT_LN_SHORT:
    case LOFT_LN_SHORTRAW:
    case LOFT_LN_INT:
    case LOFT_LN_INTRAW: return "an integer";
    case LOFT_LN_RECORD: return "a struct";
    case LOFT_LN_EVALUE: return "an enum variant";
    case LOFT_LN_CHOICES: return "an enum";
    case LOFT_LN_VECTOR:
    case LOFT_LN_ARRAY: return "a vector";
    case LOFT_LN_ITER:
        switch (n->ikind) {
        case LOFT_LI_SORTED:
        case LOFT_LI_ORDERED: return "a sorted";
        case LOFT_LI_HASH: return "a hash";
        case LOFT_LI_INDEX: return "an index";
        case LOFT_LI_RADIX: return "a spatial";
        default: return "a trie";
        }
    case LOFT_LN_REF: return "a reference";
    case LOFT_LN_CHILD: return "an out-of-line record";
    default: return "nothing";
    }
}

/* `upgrade_map::change_why`: the two kinds, or the one kind when no plan pairs two nodes of it. */
static void loft_um_change_why(loft_cx *cx, loft_ub *why, const loft_ln *on, const loft_ln *nn) {
    const char *o = loft_um_kind_word(cx, on);
    const char *n = loft_um_kind_word(cx, nn);
    if (strcmp(o, n) == 0)
        loft_ub_printf(cx, why, "holds %s, which an upgrade does not convert", o);
    else
        loft_ub_printf(cx, why, "changes from %s to %s", o, n);
}

static int loft_um_is_data(loft_cx *cx, const loft_lf *f) {
    return strcmp(f->name, "enum") != 0 && f->pos != 0xFFFF && f->name[0] != '#';
}

static int64_t loft_um_pair_as(loft_cx *cx, loft_upmap *m, uint16_t old, uint16_t nw, const char *path, int whole);
static int64_t loft_um_pair(loft_cx *cx, loft_upmap *m, uint16_t old, uint16_t nw, const char *path) {
    return loft_um_pair_as(cx, m, old, nw, path, 1);
}

/* `Deriver::reference_target_kept`. */
static int loft_um_ref_kept(loft_cx *cx, loft_upmap *m, const char *record, const loft_lf *of, const loft_lf *nf, const char *path) {
    loft_ub at = { 0, 0, 0 };
    loft_ub_printf(cx, &at, "%s.%s", path, nf->name);
    int ok = 1;
    if (of->target == LOFT_LD_NONE) {
        loft_ub why = { 0, 0, 0 };
        loft_ub_printf(cx, &why,
                       "the store's recorded layout does not say what `%s.%s` points at \xe2\x80\x94 it was written "
                       "before stores recorded it; load and save it once with the program that wrote it",
                       record, of->name);
        loft_um_refuse(cx, m, loft_ub_str(cx, &at), loft_ub_str(cx, &why));
        loft_ub_free(cx, &why);
        ok = 0;
    } else {
        loft_ub was = { 0, 0, 0 }, now = { 0, 0, 0 };
        loft_um_name(cx, m, 0, of->target, &was);
        loft_um_name(cx, m, 1, nf->target, &now);
        if (strcmp(loft_ub_str(cx, &was), loft_ub_str(cx, &now)) != 0) {
            loft_ub why = { 0, 0, 0 };
            loft_ub_printf(cx, &why, "now points at a `%s` where the stored references point at a `%s`", loft_ub_str(cx, &now),
                           loft_ub_str(cx, &was));
            loft_um_refuse(cx, m, loft_ub_str(cx, &at), loft_ub_str(cx, &why));
            loft_ub_free(cx, &why);
            ok = 0;
        }
        loft_ub_free(cx, &was);
        loft_ub_free(cx, &now);
    }
    loft_ub_free(cx, &at);
    return ok;
}

/* `Deriver::added_and_dropped`: 0 when a record loses and gains fields in one upgrade with no
 * routine to carry a moved value — refused as a rename. */
static int loft_um_added_dropped(loft_cx *cx, loft_upmap *m, const char *name, uint16_t new_id, const loft_ln *on, const loft_ln *nn,
                                 const char *path) {
    loft_ub added = { 0, 0, 0 }, dropped = { 0, 0, 0 };
    for (uint16_t i = 0; i < nn->nf; i++) {
        if (!loft_um_is_data(cx, &nn->f[i])) continue;
        int found = 0;
        for (uint16_t k = 0; k < on->nf && !found; k++)
            found = loft_um_is_data(cx, &on->f[k]) && strcmp(on->f[k].name, nn->f[i].name) == 0;
        if (!found) { if (added.n) loft_ub_puts(cx, &added, ", "); loft_ub_puts(cx, &added, nn->f[i].name); }
    }
    for (uint16_t k = 0; k < on->nf; k++) {
        if (!loft_um_is_data(cx, &on->f[k])) continue;
        int found = 0;
        for (uint16_t i = 0; i < nn->nf && !found; i++)
            found = loft_um_is_data(cx, &nn->f[i]) && strcmp(on->f[k].name, nn->f[i].name) == 0;
        if (!found) { if (dropped.n) loft_ub_puts(cx, &dropped, ", "); loft_ub_puts(cx, &dropped, on->f[k].name); }
    }
    int ok = 1;
    if (added.n && dropped.n && !loft_um_routine(cx, m, new_id, 0)) {
        loft_ub why = { 0, 0, 0 };
        loft_ub_printf(cx, &why,
                       "`%s` loses %s and gains %s in one upgrade, which looks like a rename; keep the old field, "
                       "give the new one a default that reads it (`new: T = $.old`), upgrade, then remove the old one",
                       name, loft_ub_str(cx, &dropped), loft_ub_str(cx, &added));
        loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
        loft_ub_free(cx, &why);
        ok = 0;
    }
    loft_ub_free(cx, &added);
    loft_ub_free(cx, &dropped);
    return ok;
}

static int loft_um_old_index(loft_cx *cx, const loft_ln *on, const loft_lf *f) {
    for (uint16_t k = 0; k < on->nf; k++)
        if (loft_um_is_data(cx, &on->f[k]) && strcmp(on->f[k].name, f->name) == 0) return k;
    return -1;
}

/* `Deriver::type_loses_null`: old type `oe` can hold null by itself, and new type `ne` cannot. */
static int loft_um_type_loses_null(loft_cx *cx, const loft_upmap *m, uint16_t oe, uint16_t ne) {
    if (!loft_um_has_node(cx, m->od, oe) || !loft_um_has_node(cx, m->nd, ne)) return 0;
    const loft_ln *on = &m->od->n[oe], *nn = &m->nd->n[ne];
    loft_word lo, hi;
    int onull, nnull;
    if (loft_um_range(cx, on, &lo, &hi, &onull) && loft_um_range(cx, nn, &lo, &hi, &nnull))
        return onull && !nnull && on->kind != LOFT_LN_BASE;
    return nn->kind == LOFT_LN_RECORD && strncmp(on->name, "__nullable<", 11) == 0;
}

/* `Deriver::nulls_lost` (@C216): the `?`s field `nw` lost since it was stored as `old`. */
static uint32_t loft_um_nulls_lost(loft_cx *cx, loft_upmap *m, const loft_lf *old, const loft_lf *nw) {
    uint32_t own = !nw->nullable && (old->nullable || loft_um_type_loses_null(cx, m, old->content, nw->content));
    if (own) m->fills_null = 1;
    return own | ((uint32_t) (old->elem_null & (uint8_t) ~nw->elem_null) << 1);
}

/* `Deriver::is_vector`: new type `tp` holds its elements in the order they came. */
static int loft_um_is_vector(loft_cx *cx, const loft_upmap *m, uint16_t tp) {
    return loft_um_has_node(cx, m->nd, tp) && (m->nd->n[tp].kind == LOFT_LN_VECTOR || m->nd->n[tp].kind == LOFT_LN_ARRAY);
}

/* `Deriver::record`: the per-field plan of a record whose name did not change. */
static int loft_um_record(loft_cx *cx, loft_upmap *m, const char *name, uint16_t new_id, const loft_ln *on, const loft_ln *nn,
                          const char *path, loft_ff **plan_out, uint16_t *nplan) {
    if (!loft_um_added_dropped(cx, m, name, new_id, on, nn, path)) return 0;
    loft_ff *plan = (loft_ff *) calloc(nn->nf ? nn->nf : 1, sizeof *plan);
    if (!plan) { fputs("loft: out of memory\n", stderr); abort(); }
    int ok = 1;
    uint16_t np = 0;
    for (uint16_t at = 0; at < nn->nf; at++) {
        const loft_lf *f = &nn->f[at];
        if (!loft_um_is_data(cx, f)) { plan[np++].from = LOFT_FF_LAYOUT; continue; }
        /* In each index group ONE member with stored data is converted, a vector before a keyed
         * one, as the vector owns the group's records; the others receive them by filing. */
        long first = -1;
        for (int g = -1; g < (int) f->ngroup; g++) {
            uint16_t mbr = g < 0 ? at : f->group[g];
            if (mbr == 0xFFFF || mbr >= nn->nf) continue;
            if (loft_um_old_index(cx, on, &nn->f[mbr]) < 0) continue;
            int before = first >= 0 ? loft_um_is_vector(cx, m, nn->f[mbr].content) - loft_um_is_vector(cx, m, nn->f[first].content) : 1;
            if (before > 0 || (before == 0 && mbr < first)) first = mbr;
        }
        if (first >= 0 && first != at) {
            plan[np].from = LOFT_FF_GROUP;
            plan[np++].source = (uint16_t) first;
            continue;
        }
        int i = loft_um_old_index(cx, on, f);
        if (i < 0) { plan[np++].from = LOFT_FF_DEFAULT; continue; }
        if (on->f[i].content < m->od->count && m->od->n[on->f[i].content].kind == LOFT_LN_REF &&
            !loft_um_ref_kept(cx, m, name, &on->f[i], f, path)) {
            ok = 0;
            continue;
        }
        int whole = 1;
        for (uint16_t g = 0; g < f->ngroup; g++) whole &= f->group[g] == 0xFFFF;
        uint32_t lost = loft_um_nulls_lost(cx, m, &on->f[i], f);
        m->lost = lost;
        loft_ub fp = { 0, 0, 0 };
        loft_ub_printf(cx, &fp, "%s.%s", path, f->name);
        int64_t pair = loft_um_pair_as(cx, m, on->f[i].content, f->content, loft_ub_str(cx, &fp), whole);
        loft_ub_free(cx, &fp);
        if (pair < 0) { ok = 0; continue; }
        plan[np].from = lost & 1 ? LOFT_FF_PRESENT : LOFT_FF_OLD;
        plan[np].field = (uint16_t) i;
        plan[np++].pair = (uint32_t) pair;
    }
    if (!ok) { free(plan); return 0; }
    *plan_out = plan;
    *nplan = np;
    return 1;
}

/* `Deriver::project`: the pair filling an `upgrade` routine's `old` struct `o` from a stored
 * record of old type `old`. */
static int64_t loft_um_project(loft_cx *cx, loft_upmap *m, uint16_t old, const loft_ln *on, uint16_t o, const char *path) {
    if (!loft_um_has_node(cx, m->nd, o) || m->nd->n[o].kind != LOFT_LN_RECORD) {
        loft_um_refuse(cx, m, path, "an upgrade routine's `old` is not a struct");
        return -1;
    }
    const loft_ln *nn = &m->nd->n[o];
    uint32_t at = loft_um_push(cx, m, old, o, LOFT_HOW_SAME);
    loft_um_unmemo(cx, m, old, o);
    loft_ff *plan = (loft_ff *) calloc(nn->nf ? nn->nf : 1, sizeof *plan);
    if (!plan) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint16_t k = 0; k < nn->nf; k++) {
        const loft_lf *f = &nn->f[k];
        if (!loft_um_is_data(cx, f)) { plan[k].from = LOFT_FF_LAYOUT; continue; }
        loft_ub fp = { 0, 0, 0 };
        loft_ub_printf(cx, &fp, "%s.%s", path, f->name);
        if (f->content < m->nd->count && m->nd->n[f->content].kind == LOFT_LN_REF) {
            loft_ub why = { 0, 0, 0 };
            loft_ub_printf(cx, &why, "`%s.%s` is a reference, which an upgrade routine cannot read from the old store",
                           nn->name, f->name);
            loft_um_refuse(cx, m, loft_ub_str(cx, &fp), loft_ub_str(cx, &why));
            loft_ub_free(cx, &why);
            loft_ub_free(cx, &fp);
            free(plan);
            return -1;
        }
        int i = loft_um_old_index(cx, on, f);
        if (i >= 0) {
            uint32_t lost = loft_um_nulls_lost(cx, m, &on->f[i], f);
            m->lost = lost;
            int64_t pair = loft_um_pair_as(cx, m, on->f[i].content, f->content, loft_ub_str(cx, &fp), 0);
            if (pair < 0) { loft_ub_free(cx, &fp); free(plan); return -1; }
            plan[k].from = lost & 1 ? LOFT_FF_PRESENT : LOFT_FF_OLD;
            plan[k].field = (uint16_t) i;
            plan[k].pair = (uint32_t) pair;
        } else {
            plan[k].from = LOFT_FF_DEFAULT;
        }
        loft_ub_free(cx, &fp);
    }
    m->p[at].how = LOFT_HOW_RECORD;
    m->p[at].plan = plan;
    m->p[at].nplan = nn->nf;
    return at;
}

/* `Deriver::variants`. */
static int loft_um_variants(loft_cx *cx, loft_upmap *m, uint32_t at, const loft_ln *on, const loft_ln *nn, const char *path) {
    int32_t *to = (int32_t *) malloc(((size_t) on->nv + 1) * sizeof *to);
    int64_t *pairs = (int64_t *) malloc(((size_t) on->nv + 1) * sizeof *pairs);
    if (!to || !pairs) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint16_t v = 0; v < on->nv; v++) {
        int i = -1;
        for (uint16_t k = 0; k < nn->nv && i < 0; k++) if (strcmp(nn->vn[k], on->vn[v]) == 0) i = k;
        to[v] = i;
        pairs[v] = -1;
        if (i < 0) continue;
        uint16_t ot = on->vt[v], nt = nn->vt[i];
        loft_ub vp = { 0, 0, 0 };
        loft_ub_printf(cx, &vp, "%s.%s", path, on->vn[v]);
        if (ot != LOFT_LD_NONE && nt != LOFT_LD_NONE) {
            int64_t pr = loft_um_pair(cx, m, ot, nt, loft_ub_str(cx, &vp));
            if (pr < 0) { loft_ub_free(cx, &vp); free(to); free(pairs); return 0; }
            pairs[v] = pr;
        } else if (ot != nt) {
            loft_um_refuse(cx, m, loft_ub_str(cx, &vp), "a variant gains or loses its fields");
            loft_ub_free(cx, &vp);
            free(to);
            free(pairs);
            return 0;
        }
        loft_ub_free(cx, &vp);
    }
    m->p[at].how = LOFT_HOW_VARIANTS;
    m->p[at].vto = to;
    m->p[at].vpair = pairs;
    m->p[at].nv = on->nv;
    return 1;
}

static int loft_um_sorted_kind(loft_cx *cx, uint8_t k) { return k == LOFT_LI_SORTED || k == LOFT_LI_ORDERED; }

static int loft_um_ident(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_'; }

/* The next character of `s` from `*i` with its library qualifiers skipped (`unqualified` in
 * src/database/upgrade_map.rs): an `ident::` whose identifier starts lower-case or with `_` and
 * follows no identifier character.  0 at the end. */
static char loft_um_unq_next(const char *s, size_t *i) {
    for (;;) {
        size_t at = *i;
        if (!s[at]) return 0;
        if ((at == 0 || !loft_um_ident(s[at - 1])) && ((s[at] >= 'a' && s[at] <= 'z') || s[at] == '_')) {
            size_t j = at;
            while (s[j] && loft_um_ident(s[j])) j++;
            if (s[j] == ':' && s[j + 1] == ':') { *i = j + 2; continue; }
        }
        *i = at + 1;
        return s[at];
    }
}

/* `same_type_name`: two layout names of one type — equal, or equal once every library qualifier
 * is removed.  The qualifier only separates two libraries' same-named types in one program's
 * table (the first definer keeps the bare name), so the name a store recorded depends on what
 * its writer loaded; the fields are compared after this. */
static int loft_um_one_type(const char *a, const char *b) {
    if (strcmp(a, b) == 0) return 1;
    size_t i = 0, j = 0;
    for (;;) {
        char x = loft_um_unq_next(a, &i), y = loft_um_unq_next(b, &j);
        if (x != y) return 0;
        if (!x) return 1;
    }
}

/* `upgrade_map::is_closure`: the record of a captured closure, whose fields name functions by a
 * number only the program that wrote the store can read. */
static int loft_um_closure_name(const char *s) {
    const char *at = s;
    for (const char *q = s; (q = strstr(q, "::")) != 0; q += 2) at = q + 2;
    return strncmp(at, "__closure_", 10) == 0;
}

/* `upgrade_map::holder`: the value node `id` holds and how, or LOFT_LD_NONE for a node whose value
 * is never held out of line. */
static uint16_t loft_um_holder(loft_cx *cx, const loft_ld *d, uint16_t id, loft_held *h) {
    const loft_ln *n = &d->n[id];
    memset(h, 0, sizeof *h);
    if (n->kind == LOFT_LN_CHILD) { h->kind = LOFT_HELD_OUT; return n->elem; }
    if (n->kind == LOFT_LN_RECORD) { h->kind = LOFT_HELD_PLAIN; return id; }
    if (n->kind != LOFT_LN_CHOICES) return LOFT_LD_NONE;
    h->kind = LOFT_HELD_INLINE;
    if (strncmp(n->name, "__nullable<", 11) != 0) return id;
    h->kind = LOFT_HELD_TAGGED;
    uint16_t held = LOFT_LD_NONE;
    for (uint16_t k = 0; k < n->nv; k++) {
        if (n->vt[k] == LOFT_LD_NONE || !loft_um_has_node(cx, d, n->vt[k])) continue;
        const loft_ln *v = &d->n[n->vt[k]];
        uint16_t f = 0;
        while (f < v->nf && strcmp(v->f[f].name, "payload") != 0) f++;
        if (f == v->nf) continue;
        h->some = v->tag;
        h->at = v->f[f].pos;
        held = v->f[f].content;
    }
    return held;
}

/* `upgrade_map::one_record`: two records name one type, or are tuples of as many members, whose
 * members decide. */
static int loft_um_one_record(const loft_ln *on, const loft_ln *nn) {
    if (loft_um_one_type(on->name, nn->name)) return 1;
    return strncmp(on->name, "__tuple<", 8) == 0 && strncmp(nn->name, "__tuple<", 8) == 0 && on->nf == nn->nf;
}

/* `Deriver::elements_lose_null`: an element stored as `oe` may be null where one of `ne` may not. */
static int loft_um_elements_lose_null(loft_cx *cx, const loft_upmap *m, uint16_t oe, uint16_t ne, uint32_t lost) {
    return (lost & 2) || loft_um_type_loses_null(cx, m, oe, ne);
}

/* `Deriver::elements`: pair `at` is a collection at `path` rebuilt from elements `oe` into `ne`. */
static int loft_um_elements(loft_cx *cx, loft_upmap *m, uint32_t at, uint16_t oe, uint16_t ne, const char *path, uint32_t lost) {
    int fill = loft_um_elements_lose_null(cx, m, oe, ne, lost);
    if (fill) m->fills_null = 1;
    loft_ub ep = { 0, 0, 0 };
    loft_ub_printf(cx, &ep, "%s[]", path);
    m->lost = lost >> 1 | (uint32_t) fill;
    loft_word e = loft_um_pair(cx, m, oe, ne, loft_ub_str(cx, &ep));
    loft_ub_free(cx, &ep);
    if (e < 0) return 0;
    m->p[at].how = LOFT_HOW_ELEMENTS;
    m->p[at].elem = (uint32_t) e;
    m->p[at].fill = (uint8_t) fill;
    return 1;
}

/* `Deriver::how`: how a value of old node `on` becomes one of new node `nn`, written into pair
 * `at`; 0 when refused. */
static int loft_um_how(loft_cx *cx, loft_upmap *m, uint32_t at, uint16_t old, uint16_t nw, const char *path, uint32_t lost) {
    const loft_ln *on = &m->od->n[old], *nn = &m->nd->n[nw];
    const char *old_name = on->name, *new_name = nn->name;
    if ((on->kind == LOFT_LN_RECORD && nn->kind == LOFT_LN_RECORD) || (on->kind == LOFT_LN_EVALUE && nn->kind == LOFT_LN_EVALUE)) {
        if (!loft_um_one_record(on, nn)) {
            loft_ub why = { 0, 0, 0 };
            loft_ub_printf(cx, &why, "now holds a `%s` where the store holds a `%s`", new_name, old_name);
            loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
            loft_ub_free(cx, &why);
            return 0;
        }
        loft_ff *plan = 0;
        uint16_t np = 0;
        if (!loft_um_record(cx, m, new_name, nw, on, nn, path, &plan, &np)) return 0;
        m->p[at].how = LOFT_HOW_RECORD;
        m->p[at].plan = plan;
        m->p[at].nplan = np;
        uint16_t o;
        if (loft_um_routine(cx, m, nw, &o) && !loft_um_projected(cx, m, nw)) {
            loft_ub up = { 0, 0, 0 };
            loft_ub_printf(cx, &up, "%s (upgrade)", path);
            int64_t pr = loft_um_project(cx, m, old, on, o, loft_ub_str(cx, &up));
            loft_ub_free(cx, &up);
            if (pr < 0) return 0;
            m->proj_new = (uint16_t *) realloc(m->proj_new, ((size_t) m->nproj + 1) * sizeof *m->proj_new);
            m->proj_pair = (uint32_t *) realloc(m->proj_pair, ((size_t) m->nproj + 1) * sizeof *m->proj_pair);
            if (!m->proj_new || !m->proj_pair) { fputs("loft: out of memory\n", stderr); abort(); }
            m->proj_new[m->nproj] = nw;
            m->proj_pair[m->nproj++] = (uint32_t) pr;
        }
        return 1;
    }
    if (on->kind == LOFT_LN_CHOICES && nn->kind == LOFT_LN_CHOICES) {
        if (!loft_um_one_type(old_name, new_name)) {
            loft_ub why = { 0, 0, 0 };
            loft_ub_printf(cx, &why, "now holds a `%s` where the store holds a `%s`", new_name, old_name);
            loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
            loft_ub_free(cx, &why);
            return 0;
        }
        return loft_um_variants(cx, m, at, on, nn, path);
    }
    if (on->kind == LOFT_LN_BASE && on->base == LOFT_LB_SINGLE && nn->kind == LOFT_LN_BASE && nn->base == LOFT_LB_FLOAT) {
        m->p[at].how = LOFT_HOW_WIDEN;
        return 1;
    }
    if ((on->kind == LOFT_LN_VECTOR || on->kind == LOFT_LN_ARRAY) && (nn->kind == LOFT_LN_VECTOR || nn->kind == LOFT_LN_ARRAY))
        return loft_um_elements(cx, m, at, on->elem, nn->elem, path, lost);
    if (on->kind == LOFT_LN_ITER && nn->kind == LOFT_LN_ITER) {
        int same = on->ikind == nn->ikind || (loft_um_sorted_kind(cx, on->ikind) && loft_um_sorted_kind(cx, nn->ikind));
        if (!same) {
            loft_ub why = { 0, 0, 0 };
            loft_um_change_why(cx, &why, on, nn);
            loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
            loft_ub_free(cx, &why);
            return 0;
        }
        return loft_um_elements(cx, m, at, on->elem, nn->elem, path, 0);
    }
    if (on->kind == LOFT_LN_CHILD || nn->kind == LOFT_LN_CHILD || (on->kind == LOFT_LN_RECORD) != (nn->kind == LOFT_LN_RECORD)) {
        /* `Deriver::held_out`: both hold one type, one of them out of line or as a `S?`, and it is
         * no captured closure. */
        loft_held was, now;
        uint16_t oe = loft_um_holder(cx, m->od, old, &was), ne = loft_um_holder(cx, m->nd, nw, &now);
        if (oe != LOFT_LD_NONE && ne != LOFT_LD_NONE && loft_um_one_type(loft_um_name_of(cx, m, 0, oe), loft_um_name_of(cx, m, 1, ne)) &&
            !loft_um_closure_name(loft_um_name_of(cx, m, 0, oe))) {
            loft_word e = loft_um_pair(cx, m, oe, ne, path);
            if (e < 0) return 0;
            m->p[at].how = LOFT_HOW_CHILD;
            m->p[at].elem = (uint32_t) e;
            m->p[at].was = was;
            m->p[at].now = now;
            return 1;
        }
    }
    if (on->kind == LOFT_LN_REF && nn->kind == LOFT_LN_REF) {
        m->p[at].how = LOFT_HOW_REFERENCE;
        return 1;
    }
    int64_t olo, ohi, nlo, nhi;
    int onull, nnull;
    /* `@FR-D-Function` — a function goes by its name.  A store before the names, or one whose field
     * held a number, names none. */
    if (nn->fns && loft_um_range(cx, on, &olo, &ohi, &onull)) {
        m->p[at].how = LOFT_HOW_FUNCTION;
        m->fills_null = 1;
        return 1;
    }
    if (on->fns) {
        loft_ub why = { 0, 0, 0 };
        loft_ub_printf(cx, &why, "changes from a function to %s", loft_um_kind_word(cx, nn));
        loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
        loft_ub_free(cx, &why);
        return 0;
    }
    if (loft_um_range(cx, on, &olo, &ohi, &onull) && loft_um_range(cx, nn, &nlo, &nhi, &nnull)) {
        loft_ub why = { 0, 0, 0 };
        if (nlo > olo || nhi < ohi)
            loft_ub_printf(cx, &why, "narrows from `%s` to `%s`: a stored value may not fit", old_name, new_name);
        else if (onull && !nnull && !(lost & 1))
            loft_ub_printf(cx, &why, "`%s` cannot hold null, and the stored `%s` can", new_name, old_name);
        if (why.n) {
            loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
            loft_ub_free(cx, &why);
            return 0;
        }
        m->p[at].how = LOFT_HOW_WIDEN;
        return 1;
    }
    loft_ub why = { 0, 0, 0 };
    if (on->kind == LOFT_LN_CHILD && nn->kind == LOFT_LN_CHILD && loft_um_closure_name(loft_um_name_of(cx, m, 0, on->elem)))
        loft_ub_printf(cx, &why, "the variables this function captures changed, so it can no longer be read back");
    else loft_um_change_why(cx, &why, on, nn);
    loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
    loft_ub_free(cx, &why);
    return 0;
}

static int loft_um_leaf(loft_cx *cx, const loft_ln *n) {
    switch (n->kind) {
    case LOFT_LN_BASE:
    case LOFT_LN_BYTE:
    case LOFT_LN_SHORT:
    case LOFT_LN_SHORTRAW:
    case LOFT_LN_INT:
    case LOFT_LN_INTRAW: return 1;
    case LOFT_LN_CHOICES:
        for (uint16_t k = 0; k < n->nv; k++) if (n->vt[k] != LOFT_LD_NONE) return 0;
        return 1;
    default: return 0;
    }
}

/* `placement::hash_reads` / `trie_reads`: a keyed collection of another build's placement this
 * build can still walk. */
static int loft_um_readable(loft_cx *cx, const loft_ln *n) {
    if (!n->placement || n->kind != LOFT_LN_ITER) return 0;
    if (n->ikind == LOFT_LI_HASH)
        return strcmp(n->placement, LOFT_PL_HASH) == 0 || strcmp(n->placement, "4") == 0 || strcmp(n->placement, "3") == 0 ||
               strcmp(n->placement, "2") == 0;
    if (n->ikind == LOFT_LI_TRIE) return strcmp(n->placement, LOFT_PL_TRIE) == 0 || strcmp(n->placement, "1") == 0;
    return 0;
}

/* `Deriver::pair_as`: pair `old` with `nw` at `path`; its index, or -1 when refused.  `whole` off
 * never copies the value whole (a group's source member is filed record by record). */
static int64_t loft_um_pair_as(loft_cx *cx, loft_upmap *m, uint16_t old, uint16_t nw, const char *path, int whole) {
    uint32_t lost = m->lost;
    m->lost = 0;
    whole = whole && lost == 0;
    if (whole)
        for (uint32_t i = 0; i < m->nm; i++)
            if (m->memo[i].old == old && m->memo[i].nw == nw) return m->memo[i].at;
    if (!loft_um_has_node(cx, m->od, old) || !loft_um_has_node(cx, m->nd, nw)) {
        loft_um_refuse(cx, m, path, "the layout does not describe this type");
        return -1;
    }
    const loft_ln *on = &m->od->n[old], *nn = &m->nd->n[nw];
    if (on->placement && !loft_um_readable(cx, on)) {
        loft_ub why = { 0, 0, 0 };
        loft_ub_printf(cx, &why,
                       "the store's %s was written by a build that lays it out differently (placement %s), which "
                       "this build cannot read",
                       loft_um_kind_word(cx, on), on->placement);
        loft_um_refuse(cx, m, path, loft_ub_str(cx, &why));
        loft_ub_free(cx, &why);
        return -1;
    }
    if (loft_um_same_name(cx, m, old, nw) && ((m->whole_copies && whole) || loft_um_leaf(cx, on)) &&
        strcmp(loft_um_closure(cx, m, 0, old), loft_um_closure(cx, m, 1, nw)) == 0)
        return loft_um_push(cx, m, old, nw, LOFT_HOW_SAME);
    (void) nn;
    /* The slot is reserved first, so a recursive type pairs with itself. */
    loft_word kept = -1;
    for (uint32_t i = 0; i < m->nm; i++)
        if (m->memo[i].old == old && m->memo[i].nw == nw) kept = m->memo[i].at;
    uint32_t at = loft_um_push(cx, m, old, nw, LOFT_HOW_SAME);
    if (lost) {
        /* Another field of these types holds its nulls: it is judged for itself, by the pair the
         * types had before this one. */
        loft_um_unmemo(cx, m, old, nw);
        if (kept >= 0) loft_um_memo(cx, m, old, nw, (uint32_t) kept);
    }
    int ok = loft_um_how(cx, m, at, old, nw, path, lost);
    return ok ? (loft_word) at : -1;
}

/* `UpgradeMap::derive_with` from `old` (rooted at `old_root`) to `nw` (at `new_root`). */
static void loft_um_derive(loft_cx *cx, loft_upmap *m, const loft_ld *old, uint16_t old_root, const loft_ld *nw, uint16_t new_root,
                           const uint16_t *rt_new, const uint16_t *rt_old, uint32_t nrt, int whole_copies) {
    memset(m, 0, sizeof *m);
    m->whole_copies = whole_copies;
    m->od = old;
    m->nd = nw;
    m->rt_new = rt_new;
    m->rt_old = rt_old;
    m->nrt = nrt;
    loft_ub root = { 0, 0, 0 };
    const char *nn = loft_um_name_of(cx, m, 1, new_root);
    if (strcmp(loft_um_name_of(cx, m, 0, old_root), nn) == 0) loft_ub_puts(cx, &root, nn);
    else loft_ub_printf(cx, &root, "%s (now %s)", loft_um_name_of(cx, m, 0, old_root), nn);
    (void) loft_um_pair(cx, m, old_root, new_root, loft_ub_str(cx, &root));
    loft_ub_free(cx, &root);
}

/* The parse table the converter builds records through, written after it (`loft_ptypes`). */
static const loft_ptype *loft_up_ptypes(loft_cx *cx);

/* The `upgrade` routines the drain's wrapper registered (`Stores::upgrade_routine`). */
static void loft_store_upgrade_routine(loft_cx *cx, int64_t tp, int64_t old, int64_t version) {
    /* A program can call this itself: numbers that name no type register nothing. */
    if (tp < 0 || old < 0 || version < 0 || tp >= (int64_t) loft_ntn || old >= (int64_t) loft_ntn ||
        version >= (int64_t) loft_ntn)
        return;
    for (size_t i = 0; i < cx->ur_n; i++)
        if (cx->ur_tp[i] == tp) { cx->ur_old[i] = (uint16_t) old; cx->ur_ver[i] = (uint16_t) version; return; }
    cx->ur_tp = (uint16_t *) realloc(cx->ur_tp, (cx->ur_n + 1) * sizeof *cx->ur_tp);
    cx->ur_old = (uint16_t *) realloc(cx->ur_old, (cx->ur_n + 1) * sizeof *cx->ur_old);
    cx->ur_ver = (uint16_t *) realloc(cx->ur_ver, (cx->ur_n + 1) * sizeof *cx->ur_ver);
    if (!cx->ur_tp || !cx->ur_old || !cx->ur_ver) { fputs("loft: out of memory\n", stderr); abort(); }
    cx->ur_tp[cx->ur_n] = (uint16_t) tp;
    cx->ur_old[cx->ur_n] = (uint16_t) old;
    cx->ur_ver[cx->ur_n++] = (uint16_t) version;
}

/* ── The converter (`Stores::upgrade_store_run`) ── */

/* Where a collection's elements are filed: field `f` of the `tp` record `rec`, or the
 * collection `rec` of type `tp` itself (`f` 0xFFFF). */
typedef struct { loft_ref rec; uint16_t tp, f; } loft_ucont;

typedef struct { uint32_t old; loft_ref nw; } loft_urec;
typedef struct { loft_ref holder; uint32_t sn, rec, pos; } loft_ufix;
/* A conversion put off: `loft_uc_convert`'s arguments, and whether it fills a routine's `old`. */
typedef struct { uint32_t pair; loft_ref from, to; loft_ucont into; int projecting; const loft_pfield *ranged; } loft_ulater;
/* How many nested values the conversion follows on its own stack. */
#define LOFT_UC_MAX_DEPTH 1000

typedef struct {
    const loft_upmap *m;
    const loft_ld *od, *nd;
    const loft_ptype *P;
    const loft_tdesc *T;
    loft_pw w;
    long self_slot;
    uint16_t old_nr, dst_nr;
    /* old record number → the new record converted from it (open addressing; 0 is empty) */
    loft_urec *recs;
    size_t rcap, rn;
    loft_ufix *fix;
    size_t nfix, fcap;
    int projecting;
    /* The field whose range the numbers of the collection being converted have, or 0. */
    const loft_pfield *ranged;
    /* How many values deep the conversion is, and the collections and children put off because
     * they lie `LOFT_UC_MAX_DEPTH` down (`loft_uc_later`). */
    uint32_t depth;
    loft_ulater *later;
    size_t nlater, lcap;
    const char *from; /* the release the store records */
    loft_ub err;
    loft_ub said; /* what was said of functions this program does not have, each once */
} loft_urun;

static void loft_uc_fail(loft_cx *cx, loft_urun *r, const char *why) {
    if (!r->err.n) loft_ub_puts(cx, &r->err, why);
}

static loft_urec *loft_uc_rec_slot(loft_cx *cx, loft_urun *r, uint32_t old) {
    size_t i = ((size_t) old * 2654435761u) & (r->rcap - 1);
    while (r->recs[i].old != 0 && r->recs[i].old != old) i = (i + 1) & (r->rcap - 1);
    return &r->recs[i];
}

static void loft_uc_rec_put(loft_cx *cx, loft_urun *r, uint32_t old, loft_ref nw) {
    if ((r->rn + 1) * 2 > r->rcap) {
        loft_urec *was = r->recs;
        size_t wcap = r->rcap;
        r->rcap = r->rcap ? r->rcap * 2 : 64;
        r->recs = (loft_urec *) calloc(r->rcap, sizeof *r->recs);
        if (!r->recs) { fputs("loft: out of memory\n", stderr); abort(); }
        for (size_t i = 0; i < wcap; i++) if (was[i].old) *loft_uc_rec_slot(cx, r, was[i].old) = was[i];
        free(was);
    }
    loft_urec *s = loft_uc_rec_slot(cx, r, old);
    if (s->old == 0) r->rn++;
    s->old = old;
    s->nw = nw;
}

static loft_urec *loft_uc_rec_get(loft_cx *cx, loft_urun *r, uint32_t old) {
    if (!r->rcap || old == 0) return 0;
    loft_urec *s = loft_uc_rec_slot(cx, r, old);
    return s->old == old ? s : 0;
}

static uint16_t loft_uc_prog(loft_cx *cx, const loft_urun *r, uint16_t nid) { return nid < r->nd->count ? r->nd->n[nid].prog : 0xFFFF; }

static int loft_uc_convert(loft_cx *cx, loft_urun *r, uint32_t pair, loft_ref from, loft_ref to, loft_ucont into);

/* `widen`: a number read through the old encoding and written through the new one. */
static void loft_uc_widen(loft_cx *cx, loft_urun *r, const loft_ln *on, const loft_ln *nn, loft_ref from, loft_ref to) {
    loft_store_t *os = &cx->stores[from.store_nr], *ns = loft_store_of(cx, to);
    uint8_t *src = loft_at(cx, os, from.rec, from.pos), *dst = loft_at(cx, ns, to.rec, to.pos);
    (void) r;
    if (on->kind == LOFT_LN_BASE && on->base == LOFT_LB_SINGLE) {
        float g;
        memcpy(&g, src, 4);
        double f = (double) g;
        memcpy(dst, &f, 8);
        return;
    }
    int64_t v;
    uint8_t b;
    uint16_t h;
    int32_t i;
    uint32_t u;
    switch (on->kind) {
    case LOFT_LN_BYTE:
        b = src[0];
        v = on->nullable && b == 255 ? INT64_MIN : (int64_t) b + on->start;
        break;
    case LOFT_LN_SHORT:
        memcpy(&h, src, 2);
        v = on->nullable && h == 0 ? INT64_MIN : h == 0 ? (int64_t) INT32_MIN : (int64_t) h + on->start - 1;
        break;
    case LOFT_LN_SHORTRAW:
        memcpy(&h, src, 2);
        v = on->nullable && h == 0xFFFF ? INT64_MIN : (int64_t) h + on->start;
        break;
    case LOFT_LN_INT:
        memcpy(&i, src, 4);
        v = on->nullable && i == INT32_MIN ? INT64_MIN : (int64_t) i;
        break;
    case LOFT_LN_INTRAW:
        memcpy(&u, src, 4);
        v = on->nullable && u == UINT32_MAX ? INT64_MIN : (int64_t) u;
        break;
    default: memcpy(&v, src, 8); break;
    }
    /* `write_narrow_value`: the value as the new encoding stores it; null is the wide null. */
    int32_t n32 = v == INT64_MIN ? INT32_MIN : (int32_t) v;
    int32_t min = nn->start;
    switch (nn->kind) {
    case LOFT_LN_BYTE:
        dst[0] = n32 == INT32_MIN ? 255 : (n32 >= min && n32 <= min + 255) ? (uint8_t) (n32 - min) : 0;
        return;
    case LOFT_LN_SHORT:
        h = n32 == INT32_MIN ? 0 : (n32 >= min && n32 <= min + 65534) ? (uint16_t) (n32 - min + 1) : 0;
        memcpy(dst, &h, 2);
        return;
    case LOFT_LN_SHORTRAW:
        h = n32 == INT32_MIN ? 0xFFFF : (n32 >= min && n32 <= min + 65535) ? (uint16_t) (n32 - min) : 0;
        memcpy(dst, &h, 2);
        return;
    case LOFT_LN_INT:
        memcpy(dst, &n32, 4);
        return;
    case LOFT_LN_INTRAW:
        u = v == INT64_MIN ? UINT32_MAX : (uint32_t) v;
        memcpy(dst, &u, 4);
        return;
    default: memcpy(dst, &v, 8); return;
    }
}

/* `old_elements`: the elements of the old collection at `from` (`loft_ref`s to their payloads),
 * in the order the new collection receives them; 0 with `*absent` set for an absent collection. */
static int loft_uc_ref_by_place(const void *a, const void *b) {
    const loft_ref *x = (const loft_ref *) a, *y = (const loft_ref *) b;
    if (x->rec != y->rec) return x->rec < y->rec ? -1 : 1;
    return x->pos < y->pos ? -1 : x->pos > y->pos;
}

static loft_ref *loft_uc_old_elements(loft_cx *cx, loft_urun *r, const loft_ln *on, loft_ref from, uint32_t *n, int *absent) {
    loft_store_t *s = &cx->stores[from.store_nr];
    uint32_t cur = loft_u32(cx, s, from.rec, from.pos);
    *n = 0;
    *absent = cur == 0xFFFFFFFFu;
    if (cur == 0 || *absent) return 0;
    loft_ref *out = 0;
    int k = on->kind == LOFT_LN_ITER ? on->ikind + 100 : on->kind;
    if (k == LOFT_LN_VECTOR || k == LOFT_LI_SORTED + 100) {
        uint32_t size = on->elem < r->od->count ? r->od->n[on->elem].size : 0, len = loft_u32(cx, s, cur, 4);
        out = (loft_ref *) malloc(((size_t) len + 1) * sizeof *out);
        if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint32_t i = 0; i < len; i++) { loft_ref e = { from.store_nr, cur, 8 + size * i, 0 }; out[i] = e; }
        *n = len;
    } else if (k == LOFT_LN_ARRAY || k == LOFT_LI_ORDERED + 100) {
        uint32_t len = loft_u32(cx, s, cur, 4);
        out = (loft_ref *) malloc(((size_t) len + 1) * sizeof *out);
        if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint32_t i = 0; i < len; i++) { loft_ref e = { from.store_nr, loft_u32(cx, s, cur, 8 + 4 * i), 8, 0 }; out[i] = e; }
        *n = len;
    } else if (k == LOFT_LI_HASH + 100) {
        /* In the source's own record order; an inline table lists its entries in insertion
         * order already (`(Col-Inline)`). */
        uint32_t cnt = 0;
        loft_hent *all = loft_h_entries_of(cx, from, &cnt);
        out = (loft_ref *) malloc(((size_t) cnt + 1) * sizeof *out);
        if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint32_t i = 0; i < cnt; i++) out[i] = all[i].e;
        free(all);
        if (!loft_h_hdr(cx, s, cur).inl) qsort(out, cnt, sizeof *out, loft_uc_ref_by_place);
        *n = cnt;
    } else if (k == LOFT_LI_INDEX + 100 || k == LOFT_LI_RADIX + 100 || k == LOFT_LI_TRIE + 100) {
        uint32_t cnt = 0, *recs = k == LOFT_LI_INDEX + 100 ? loft_bt_records(cx, from, &cnt) : loft_rx_records(cx, from, &cnt);
        out = (loft_ref *) malloc(((size_t) cnt + 1) * sizeof *out);
        if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint32_t i = 0; i < cnt; i++) { loft_ref e = { from.store_nr, recs[i], 8, 0 }; out[i] = e; }
        free(recs);
        *n = cnt;
    }
    return out;
}

/* `collection_count`: how many elements the new collection at `slot` of type `tp` holds. */
static int64_t loft_uc_count(loft_cx *cx, const loft_urun *r, loft_ref slot, uint16_t tp) {
    const loft_ptype *c = &r->P[tp];
    loft_store_t *s = loft_store_of(cx, slot);
    if (c->kind == LOFT_P_VECTOR || (c->kind == LOFT_P_KEYED && (c->keyed == LOFT_KEYED_SORTED || c->keyed == LOFT_KEYED_ORDERED || c->keyed == LOFT_P_ARRAY))) {
        uint32_t cur = loft_collection_rec(cx, s, slot.rec, slot.pos);
        return cur ? loft_u32(cx, s, cur, 4) : 0;
    }
    if (c->kind != LOFT_P_KEYED) return 0;
    if (c->keyed == LOFT_KEYED_HASH) return loft_hash_len(cx, slot);
    if (c->keyed == LOFT_KEYED_INDEX) return loft_bt_len(cx, slot);
    return loft_rx_count(cx, slot);
}

/* A ref inside the element staged at `stage` now names the filed element `filed`, at the same
 * offset into it. */
static void loft_uc_moved(loft_cx *cx, loft_ref *d, loft_ref stage, loft_ref filed) {
    if (d->store_nr == stage.store_nr && d->rec == stage.rec && d->pos >= stage.pos) {
        d->store_nr = filed.store_nr;
        d->pos = filed.pos + (d->pos - stage.pos);
        d->rec = filed.rec;
    }
}

/* The key of `rec` under the collection's keys, as the duplicate refusal spells it. */
static void loft_uc_key_text(loft_cx *cx, loft_ub *b, loft_ref rec, const loft_key *keys, int nk) {
    loft_store_t *s = loft_store_of(cx, rec);
    for (int i = 0; i < nk; i++) {
        if (i) loft_ub_puts(cx, b, ", ");
        loft_kv kv = loft_key_get(cx, s, rec.rec, rec.pos, &keys[i]);
        if (kv.kind == LOFT_KV_TEXT) {
            loft_ub_puts(cx, b, "\"");
            loft_ub_put(cx, b, kv.s.p ? kv.s.p : "", kv.s.len);
            loft_ub_puts(cx, b, "\"");
        } else if (kv.kind == LOFT_KV_INT) {
            loft_ub_printf(cx, b, "%lld", (long long) kv.i);
        } else {
            loft_text t = { 0, 0, 0 };
            loft_push_shortest(cx, &t, kv.kind == LOFT_KV_SINGLE ? (double) kv.g : kv.f, kv.kind == LOFT_KV_SINGLE);
            loft_ub_put(cx, b, t.p ? t.p : "", t.len);
            loft_text_free(cx, &t);
        }
    }
}

/* `owe_record_defaults`: the value of type `tp` at `to` was given its default as a whole, so each
 * of its fields is owed as an added one is: a record's, those of the variant an enum took, and of
 * a value held out of line.  A field's own comes after those of the value in it, which it
 * replaces. */
static void loft_uc_owe_record(loft_cx *cx, loft_urun *r, uint16_t tp, loft_ref to) {
    if (tp == 0xFFFF) return;
    const loft_ptype *t = &r->P[tp];
    loft_store_t *s = loft_store_of(cx, to);
    if (t->kind == LOFT_P_CHILD) {
        loft_ref child = to;
        child.rec = loft_u32(cx, s, to.rec, to.pos);
        child.pos = 8;
        if (child.rec != 0 && child.rec != 0xFFFFFFFF) loft_uc_owe_record(cx, r, t->elem, child);
    } else if (t->kind == LOFT_P_ENUM) {
        uint8_t tag = *loft_at(cx, s, to.rec, to.pos);
        if (tag != 0 && tag <= t->n) loft_uc_owe_record(cx, r, t->vtypes[tag - 1], to);
    } else if (t->kind == LOFT_P_RECORD) {
        for (uint16_t f = 0; f < t->n; f++) {
            loft_ref at = to;
            at.pos += t->fields[f].pos;
            loft_uc_owe_record(cx, r, t->fields[f].content, at);
            loft_uo_push(cx, to, loft_uo_key(cx, tp, f), loft_ref_null(cx));
        }
    }
}

/* `Stores::takes_default`: has a value of type `tp` a default? */
static int loft_uc_has_default(loft_cx *cx, const loft_urun *r, uint16_t tp) {
    if (tp == 0xFFFF) return 1;
    const loft_ptype *t = &r->P[tp];
    if (t->kind == LOFT_P_DBREF) return 0;
    if (t->kind == LOFT_P_ENUM) return t->dflt || !t->strict_enum;
    if (t->kind == LOFT_P_CHILD) return t->elem != 0xFFFF && (r->P[t->elem].kind != LOFT_P_ENUM || r->P[t->elem].dflt);
    if (t->kind != LOFT_P_RECORD || t->variant) return 1;
    for (uint16_t f = 0; f < t->n; f++)
        if (!t->fields[f].nullable && LOFT_PD_KIND(t->fields[f].dkind) == LOFT_PD_NONE && !loft_uc_has_default(cx, r, t->fields[f].content)) return 0;
    return 1;
}

/* `Stores::needs_routine`: the stored null at field `field` of `rec`, an element of it for `elems`,
 * has no default to become. */
static void loft_uc_needs_routine(loft_cx *cx, loft_urun *r, const char *rec, const char *field, int elems) {
    loft_ub why = { 0, 0, 0 };
    loft_ub_printf(cx, &why, "`%s%s%s%s` holds no null and has no default, and the store holds a null there: "
                             "declare a default, or give it a value in an `upgrade` routine",
                   rec, field ? "." : "", field ? field : "", elems && field ? "[]" : "");
    loft_uc_fail(cx, r, loft_ub_str(cx, &why));
    loft_ub_free(cx, &why);
}

/* `Stores::stored_null` over the old image: does the slot at `at`, of old node `n`, hold null? */
static int loft_uc_null(loft_cx *cx, const loft_ln *n, loft_ref at) {
    loft_store_t *s = &cx->stores[at.store_nr];
    const uint8_t *src = loft_at(cx, s, at.rec, at.pos);
    loft_word v;
    uint16_t h;
    uint32_t u;
    float g;
    loft_fword d;
    switch (n->kind) {
    case LOFT_LN_BASE:
        switch (n->base) {
        case LOFT_LB_INTEGER:
        case LOFT_LB_LONG: memcpy(&v, src, 8); return v == INT64_MIN;
        case LOFT_LB_SINGLE: memcpy(&g, src, 4); return g != g;
        case LOFT_LB_FLOAT: memcpy(&d, src, 8); return d != d;
        case LOFT_LB_BOOLEAN: return src[0] > 1;
        case LOFT_LB_TEXT: return loft_str_is_null(cx, loft_get_text(cx, at, 0));
        case LOFT_LB_CHARACTER: memcpy(&u, src, 4); return u == 0;
        default: return 0;
        }
    case LOFT_LN_BYTE: return n->nullable && src[0] == 255;
    case LOFT_LN_SHORT: memcpy(&h, src, 2); return n->nullable && h == 0;
    case LOFT_LN_SHORTRAW: memcpy(&h, src, 2); return n->nullable && h == 0xFFFF;
    case LOFT_LN_INT: memcpy(&u, src, 4); return n->nullable && u == 0x80000000u;
    case LOFT_LN_INTRAW: memcpy(&u, src, 4); return n->nullable && u == UINT32_MAX;
    case LOFT_LN_CHOICES: return src[0] == 0 || src[0] == 255;
    case LOFT_LN_CHILD: memcpy(&u, src, 4); return u == 0 || u == UINT32_MAX;
    case LOFT_LN_VECTOR:
    case LOFT_LN_ARRAY:
    case LOFT_LN_ITER: memcpy(&u, src, 4); return u == UINT32_MAX;
    default: return 0;
    }
}

/* `convert_elements`: the old collection at `from` rebuilt element by element, each filed
 * through the program's own allocate-and-file pair. */
static int loft_uc_elements(loft_cx *cx, loft_urun *r, uint32_t elem, int fill, loft_ref from, const loft_ln *on, loft_ucont into) {
    loft_ref parent = into.rec;
    uint16_t parent_tp = into.tp, field = into.f;
    loft_ref slot = into.f == 0xFFFF ? into.rec : loft_p_field_ref(cx, &r->w, into.rec, into.tp, into.f);
    uint16_t coll = field == 0xFFFF ? parent_tp : r->P[parent_tp].fields[field].content;
    const loft_ptype *c = &r->P[coll];
    uint32_t n = 0;
    int absent = 0;
    loft_ref *els = loft_uc_old_elements(cx, r, on, from, &n, &absent);
    if (absent) {
        loft_set_u32(cx, loft_store_of(cx, slot), slot.rec, slot.pos, 0xFFFFFFFFu);
        return 1;
    }
    uint32_t esize = c->elem != 0xFFFF ? r->P[c->elem].size : 0;
    int hash = c->kind == LOFT_P_KEYED && c->keyed == LOFT_KEYED_HASH;
    /* Sized for the whole collection first, nothing moves while it fills, so a reference taken
     * to an element — an owed fill, a mapped record — stays true. */
    if (n && hash) loft_hash_reserve(cx, r->T, coll, slot, n);
    else if (n && (c->kind == LOFT_P_VECTOR || (c->kind == LOFT_P_KEYED && c->keyed == LOFT_KEYED_SORTED)))
        loft_vec_reserve(cx, slot, (int64_t) n + 1, esize);
    if (field != 0xFFFF) r->ranged = &r->P[parent_tp].fields[field];
    const loft_pfield *ranged = r->ranged;
    const loft_upair *ep = &r->m->p[elem];
    uint16_t elem_tp = loft_uc_prog(cx, r, ep->nw);
    int ok = 1;
    for (uint32_t i = 0; i < n && ok; i++) {
        loft_ref src = els[i];
        int64_t before = loft_uc_count(cx, r, slot, coll);
        loft_ref rec = loft_pw_new(cx, &r->w, parent, parent_tp, field);
        if (rec.rec == 0) { loft_uc_fail(cx, r, "a collection of the new store could not take an element"); ok = 0; break; }
        if (esize) memset(loft_at(cx, loft_store_of(cx, rec), rec.rec, rec.pos), 0, esize);
        if (src.pos == 8 && !r->projecting) loft_uc_rec_put(cx, r, src.rec, rec);
        size_t owed_from = cx->uo_n, fix_from = r->nfix, later_from = r->nlater;
        loft_ucont at = { rec, elem_tp, 0xFFFF };
        if (fill && loft_uc_null(cx, &r->od->n[ep->old], src)) {
            if (!r->projecting && !loft_uc_has_default(cx, r, elem_tp)) {
                loft_uc_needs_routine(cx, r, r->P[parent_tp].name, field == 0xFFFF ? 0 : r->P[parent_tp].fields[field].name, 1);
                ok = 0;
                break;
            }
            loft_pw_element(cx, &r->w, elem_tp, 0, ranged, rec);
            loft_uc_owe_record(cx, r, elem_tp, rec);
        } else {
            r->ranged = ranged;
            if (!loft_uc_convert(cx, r, elem, src, rec, at)) { ok = 0; break; }
        }
        /* The key, copied before filing: an inline table moves the staged entry into itself. */
        loft_kv kv[8];
        char *own[8];
        int nk = c->nk > 8 ? 8 : c->nk;
        if (hash && !c->linked)
            for (int k = 0; k < nk; k++) {
                kv[k] = loft_key_get(cx, loft_store_of(cx, rec), rec.rec, rec.pos, &c->keys[k]);
                own[k] = 0;
                if (kv[k].kind == LOFT_KV_TEXT) {
                    own[k] = loft_up_dup(cx, kv[k].s.p ? kv[k].s.p : "", kv[k].s.len);
                    kv[k].s.p = own[k];
                }
            }
        loft_pw_finish(cx, &r->w, parent, parent_tp, field, rec);
        loft_ref filed = rec;
        if (hash && !c->linked) {
            loft_ref found = loft_h_find(cx, slot, c->keys, kv, nk);
            if (found.rec != 0) filed = found;
            for (int k = 0; k < nk; k++) free(own[k]);
        }
        if (filed.rec != rec.rec || filed.pos != rec.pos || filed.store_nr != rec.store_nr) {
            for (size_t k = owed_from; k < cx->uo_n; k++) {
                loft_uc_moved(cx, &cx->uo[k].rec, rec, filed);
                loft_uc_moved(cx, &cx->uo[k].old, rec, filed);
            }
            for (size_t k = fix_from; k < r->nfix; k++) loft_uc_moved(cx, &r->fix[k].holder, rec, filed);
            for (size_t k = later_from; k < r->nlater; k++) {
                loft_uc_moved(cx, &r->later[k].to, rec, filed);
                loft_uc_moved(cx, &r->later[k].into.rec, rec, filed);
            }
            loft_urec *m = src.pos == 8 ? loft_uc_rec_get(cx, r, src.rec) : 0;
            if (m) loft_uc_moved(cx, &m->nw, rec, filed);
        }
        if (loft_uc_count(cx, r, slot, coll) == before) {
            loft_ub why = { 0, 0, 0 };
            if (field != 0xFFFF) loft_ub_printf(cx, &why, "%s.%s", loft_tn[parent_tp], r->P[parent_tp].fields[field].name);
            else loft_ub_puts(cx, &why, loft_tn[coll]);
            loft_ub_puts(cx, &why, ": two stored records share the key [");
            loft_uc_key_text(cx, &why, filed, c->keys, c->nk);
            loft_ub_puts(cx, &why, "] under the new definition, so one of them would be lost");
            loft_uc_fail(cx, r, loft_ub_str(cx, &why));
            loft_ub_free(cx, &why);
            ok = 0;
        }
    }
    free(els);
    return ok;
}

/* `version_triple` of the store's release, (0, 0, 0) when it is none. */
static void loft_uc_triple(loft_cx *cx, const char *v, int64_t t[3]) {
    unsigned long u[3] = { 0, 0, 0 };
    if (!loft_version_triple(cx, v, strlen(v), u)) u[0] = u[1] = u[2] = 0;
    for (int i = 0; i < 3; i++) t[i] = (int64_t) u[i];
}

/* `upgrade_scratch`: the store of the routines' records, made on first use with the `Release`
 * of the store's release as its first record. */
static uint16_t loft_uc_scratch(loft_cx *cx, loft_urun *r, uint16_t version_tp) {
    if (cx->uo_scratch >= 0) return (uint16_t) cx->uo_scratch;
    uint32_t words = (8 + r->P[version_tp].size + 7) / 8;
    if (words < 2) words = 2;
    uint16_t nr = loft_store_scratch(cx, words + 3);
    loft_store_t *s = &cx->stores[nr];
    uint32_t rec = loft_st_claim(cx, s, words);
    loft_zero_fill(cx, s, rec);
    int64_t t[3];
    loft_uc_triple(cx, r->from, t);
    const loft_ptype *vt = &r->P[version_tp];
    for (uint16_t f = 0; f < vt->n && f < 3; f++) {
        uint8_t *at = loft_at(cx, s, rec, 8 + vt->fields[f].pos);
        if (r->P[vt->fields[f].content].size == 4) { int32_t v = (int32_t) t[f]; memcpy(at, &v, 4); }
        else memcpy(at, &t[f], 8);
    }
    LOFT_SET_KNOWN(*s, version_tp);
    cx->uo_scratch = nr;
    loft_ref from = { nr, rec, 8, 0 };
    cx->uo_from = from;
    return nr;
}

/* `owe_routine`: the `old` record of `item`'s routine filled from the stored record at `from`
 * through projection pair `proj`, and the routine call owed to the drain. */
static int loft_uc_owe_routine(loft_cx *cx, loft_urun *r, uint32_t proj, loft_ref from, loft_ref item, uint16_t tp, uint16_t nid) {
    uint16_t old_tp = 0xFFFF, version_tp = 0xFFFF;
    (void) nid;
    for (size_t i = 0; i < cx->ur_n; i++)
        if (cx->ur_tp[i] == tp) { old_tp = cx->ur_old[i]; version_tp = cx->ur_ver[i]; }
    if (old_tp == 0xFFFF || version_tp == 0xFFFF) return 1;
    uint16_t sc = loft_uc_scratch(cx, r, version_tp);
    loft_store_t *s = &cx->stores[sc];
    uint32_t words = (8 + r->P[old_tp].size + 7) / 8;
    if (words < 2) words = 2;
    uint32_t rec = loft_st_claim(cx, s, words);
    loft_zero_fill(cx, &cx->stores[sc], rec);
    loft_ref old = { sc, rec, 8, 0 };
    int was = r->projecting;
    r->projecting = 1;
    loft_ucont at = { old, old_tp, 0xFFFF };
    int ok = loft_uc_convert(cx, r, proj, from, old, at);
    r->projecting = was;
    if (!ok) return 0;
    loft_uo_push(cx, item, loft_uo_key(cx, tp, 0xFFFF), old);
    return 1;
}

static int loft_uc_convert_at(loft_cx *cx, loft_urun *r, uint32_t pair, loft_ref from, loft_ref to, loft_ucont into);

/* `convert`: the value at `from` (old layout) through pair `pair` into `to` (new layout), or put
 * off (`r->later`) where it lies deep and is a collection or a child: no key is either, so the
 * record that holds it is filed the same without it. */
static int loft_uc_convert(loft_cx *cx, loft_urun *r, uint32_t pair, loft_ref from, loft_ref to, loft_ucont into) {
    uint8_t how = r->m->p[pair].how;
    if (r->depth >= LOFT_UC_MAX_DEPTH && (how == LOFT_HOW_ELEMENTS || how == LOFT_HOW_CHILD)) {
        if (r->nlater == r->lcap) {
            r->lcap = r->lcap ? r->lcap * 2 : 16;
            r->later = (loft_ulater *) realloc(r->later, r->lcap * sizeof *r->later);
            if (!r->later) { fputs("loft: out of memory\n", stderr); abort(); }
        }
        loft_ulater l = { pair, from, to, into, r->projecting, r->ranged };
        r->later[r->nlater++] = l;
        return 1;
    }
    r->depth++;
    int ok = loft_uc_convert_at(cx, r, pair, from, to, into);
    r->depth--;
    return ok;
}

/* `convert_later`: everything put off, and what that puts off in turn.  What a value put off
 * owes goes BEFORE what is owed already, from `owed_from` on: a record's routine runs after
 * everything below it is filled (`@FR-L-Upgrade-Old`).  So the blocks are turned round. */
static int loft_uc_later(loft_cx *cx, loft_urun *r, size_t owed_from) {
    if (r->nlater == 0) return 1;
    size_t nends = 0, cap = 0, *ends = 0;
    int ok = 1;
    for (;;) {
        if (nends == cap) {
            cap = cap ? cap * 2 : 16;
            ends = (size_t *) realloc(ends, cap * sizeof *ends);
            if (!ends) { fputs("loft: out of memory\n", stderr); abort(); }
        }
        ends[nends++] = cx->uo_n;
        if (!ok || r->nlater == 0) break;
        loft_ulater l = r->later[--r->nlater];
        r->projecting = l.projecting;
        r->ranged = l.ranged;
        ok = loft_uc_convert(cx, r, l.pair, l.from, l.to, l.into);
    }
    r->projecting = 0;
    size_t n = cx->uo_n - owed_from;
    if (ok && n) {
        loft_uowe *turned = (loft_uowe *) malloc(n * sizeof *turned);
        if (!turned) { fputs("loft: out of memory\n", stderr); abort(); }
        size_t at = 0;
        for (size_t b = nends; b-- > 0;) {
            size_t start = b ? ends[b - 1] : owed_from;
            memcpy(turned + at, cx->uo + start, (ends[b] - start) * sizeof *turned);
            at += ends[b] - start;
        }
        memcpy(cx->uo + owed_from, turned, n * sizeof *turned);
        free(turned);
    }
    free(ends);
    return ok;
}

/* `convert_function`: the function at `from`, held by its number in the program that wrote the
 * store, into the slot `to` under this program's number.  One this program does not have leaves
 * the default of the field that holds it, and is named on stderr once for a field. */
static void loft_uc_function(loft_cx *cx, loft_urun *r, const loft_ln *on, const loft_ln *nn, loft_ref from, loft_ref to, loft_ucont into) {
    uint32_t nr = loft_u32(cx, &cx->stores[from.store_nr], from.rec, from.pos), now;
    const char *name;
    size_t len;
    int known = loft_fnl_move(on->fns, nn->fns, nr, &now, &name, &len);
    loft_p_u32(cx, to, now);
    if (known) return;
    loft_ub place = { 0, 0, 0 }, said = { 0, 0, 0 };
    if (into.f != 0xFFFF) {
        const loft_ptype *t = &r->P[into.tp];
        loft_pw_absent(cx, &r->w, t->fields[into.f].content, into.tp, into.f, to);
        loft_uo_push(cx, into.rec, loft_uo_key(cx, into.tp, into.f), loft_ref_null(cx));
        loft_ub_printf(cx, &place, "%s.%s", t->name, t->fields[into.f].name);
    } else loft_ub_puts(cx, &place, "an element");
    loft_fnl_lost(cx, &said, loft_ub_str(cx, &place), name, len);
    if (!r->said.n || !strstr(loft_ub_str(cx, &r->said), loft_ub_str(cx, &said))) {
        fputs(loft_ub_str(cx, &said), stderr);
        loft_ub_puts(cx, &r->said, loft_ub_str(cx, &said));
    }
    loft_ub_free(cx, &place);
    loft_ub_free(cx, &said);
}

/* `convert_at`: `loft_uc_convert` of a value that is converted now. */
static int loft_uc_convert_at(loft_cx *cx, loft_urun *r, uint32_t pair, loft_ref from, loft_ref to, loft_ucont into) {
    const loft_upair *p = &r->m->p[pair];
    const loft_ln *on = &r->od->n[p->old], *nn = &r->nd->n[p->nw];
    uint16_t new_tp = loft_uc_prog(cx, r, p->nw);
    if (new_tp == 0xFFFF) { loft_uc_fail(cx, r, "the program's layout names a type this build did not describe"); return 0; }
    switch (p->how) {
    case LOFT_HOW_SAME:
        loft_copy_bytes(cx, to, 0, from, 0, nn->size);
        loft_copy_claims(cx, r->T, new_tp, from, to);
        return 1;
    case LOFT_HOW_WIDEN: loft_uc_widen(cx, r, on, nn, from, to); return 1;
    case LOFT_HOW_FUNCTION: loft_uc_function(cx, r, on, nn, from, to, into); return 1;
    case LOFT_HOW_REFERENCE: {
        loft_store_t *s = &cx->stores[from.store_nr];
        uint32_t sn = loft_u32(cx, s, from.rec, from.pos), rec = loft_u32(cx, s, from.rec, from.pos + 4),
                 pos = loft_u32(cx, s, from.rec, from.pos + 8);
        loft_store_t *t = loft_store_of(cx, to);
        if ((uint16_t) sn == 0xFFFF && rec == 0) {
            loft_set_u32(cx, t, to.rec, to.pos, 0xFFFF);
            loft_set_u32(cx, t, to.rec, to.pos + 4, 0);
            loft_set_u32(cx, t, to.rec, to.pos + 8, 0);
            return 1;
        }
        if (r->nfix == r->fcap) {
            r->fcap = r->fcap ? r->fcap * 2 : 16;
            r->fix = (loft_ufix *) realloc(r->fix, r->fcap * sizeof *r->fix);
            if (!r->fix) { fputs("loft: out of memory\n", stderr); abort(); }
        }
        loft_ufix f = { to, sn, rec, pos };
        r->fix[r->nfix++] = f;
        return 1;
    }
    case LOFT_HOW_VARIANTS: {
        int raw = (int) *loft_at(cx, &cx->stores[from.store_nr], from.rec, from.pos);
        int i = raw - 1;
        uint8_t *dst = loft_at(cx, loft_store_of(cx, to), to.rec, to.pos);
        if (i >= 0 && i < (int) p->nv && p->vto[i] >= 0) {
            if (p->vpair[i] >= 0) return loft_uc_convert(cx, r, (uint32_t) p->vpair[i], from, to, into);
            *dst = (uint8_t) (p->vto[i] + 1);
        } else {
            *dst = 0;
        }
        return 1;
    }
    case LOFT_HOW_RECORD: {
        for (uint16_t i = 0; i < p->nplan; i++) {
            const loft_ff *ff = &p->plan[i];
            const loft_lf *nf = &nn->f[i];
            loft_ref field_to = to;
            field_to.pos += nf->pos;
            uint8_t how = ff->from;
            if (how == LOFT_FF_PRESENT) {
                /* A stored value is carried; a stored null takes the default. */
                const loft_lf *of = &on->f[ff->field];
                loft_ref at = from;
                at.pos += of->pos;
                how = loft_uc_null(cx, &r->od->n[of->content], at) ? LOFT_FF_DEFAULT : LOFT_FF_OLD;
                /* (`Stores::no_value`) */
                if (how == LOFT_FF_DEFAULT && !r->projecting && LOFT_PD_KIND(r->P[new_tp].fields[i].dkind) == LOFT_PD_NONE &&
                    !loft_um_projected(cx, r->m, p->nw) && !loft_uc_has_default(cx, r, loft_uc_prog(cx, r, nf->content))) {
                    loft_uc_needs_routine(cx, r, nn->name, nf->name, 0);
                    return 0;
                }
            }
            switch (how) {
            case LOFT_FF_OLD: {
                loft_ref field_from = from;
                field_from.pos += on->f[ff->field].pos;
                loft_ucont c = { to, new_tp, i };
                if (!loft_uc_convert(cx, r, ff->pair, field_from, field_to, c)) return 0;
                break;
            }
            case LOFT_FF_GROUP: break;
            case LOFT_FF_DEFAULT:
                /* Every added field is owed: the drain calls the fill of those whose default
                 * the program computes, and passes over the rest. */
                loft_pw_absent(cx, &r->w, loft_uc_prog(cx, r, nf->content), new_tp, i, field_to);
                loft_uc_owe_record(cx, r, loft_uc_prog(cx, r, nf->content), field_to);
                loft_uo_push(cx, to, loft_uo_key(cx, new_tp, i), loft_ref_null(cx));
                break;
            default:
                if (strcmp(nf->name, "enum") == 0 && nn->kind == LOFT_LN_EVALUE)
                    *loft_at(cx, loft_store_of(cx, field_to), field_to.rec, field_to.pos) = nn->tag;
                break;
            }
        }
        if (r->T[new_tp].file == 2) loft_set_u32(cx, loft_store_of(cx, to), to.rec, to.pos + 28, 0x80000000u);
        for (uint32_t k = 0; k < r->m->nproj; k++)
            if (r->m->proj_new[k] == p->nw) return loft_uc_owe_routine(cx, r, r->m->proj_pair[k], from, to, new_tp, p->nw);
        return 1;
    }
    case LOFT_HOW_ELEMENTS: return loft_uc_elements(cx, r, p->elem, p->fill, from, on, into);
    case LOFT_HOW_CHILD: {
        /* `convert_child`: from where the old layout holds the value to where the new one does. */
        const loft_upair *ep = &r->m->p[p->elem];
        loft_store_t *os = &cx->stores[from.store_nr], *t = loft_store_of(cx, to);
        loft_ref src = from, dst = to;
        int absent = 0;
        if (p->was.kind == LOFT_HELD_OUT) {
            src.rec = loft_u32(cx, os, from.rec, from.pos);
            src.pos = 8;
            absent = src.rec == 0 || src.rec == 0xFFFFFFFFu;
        } else if (p->was.kind == LOFT_HELD_TAGGED) {
            absent = *loft_at(cx, os, from.rec, from.pos) != p->was.some;
            src.pos += p->was.at;
        }
        if (!absent && ep->how == LOFT_HOW_VARIANTS) {
            int i = (int) *loft_at(cx, os, src.rec, src.pos) - 1;
            absent = i < 0 || i >= (int) ep->nv || ep->vto[i] < 0;
        }
        if (absent) {
            if (p->now.kind == LOFT_HELD_OUT) loft_set_u32(cx, t, to.rec, to.pos, 0);
            else if (p->now.kind != LOFT_HELD_PLAIN) *loft_at(cx, t, to.rec, to.pos) = 0;
            return 1;
        }
        uint16_t tp = loft_uc_prog(cx, r, ep->nw);
        if (tp == 0xFFFF) { loft_uc_fail(cx, r, "the program's layout names a type this build did not describe"); return 0; }
        if (p->now.kind == LOFT_HELD_OUT) {
            uint32_t size = r->T[tp].size;
            dst.rec = loft_claim(cx, t, 1 + (size + 7) / 8);
            dst.pos = 8;
            t = loft_store_of(cx, to);
            if (size) memset(loft_at(cx, t, dst.rec, dst.pos), 0, size);
            loft_set_u32(cx, t, to.rec, to.pos, dst.rec);
        } else if (p->now.kind == LOFT_HELD_TAGGED) {
            *loft_at(cx, t, to.rec, to.pos) = p->now.some;
            dst.pos += p->now.at;
        }
        if (p->now.kind == LOFT_HELD_OUT || p->now.kind == LOFT_HELD_TAGGED) { loft_ucont at = { dst, tp, 0xFFFF }; into = at; }
        if (p->was.kind == LOFT_HELD_OUT && !r->projecting) loft_uc_rec_put(cx, r, src.rec, dst);
        return loft_uc_convert(cx, r, p->elem, src, dst, into);
    }
    default: return 0;
    }
}

/* `Release::is_newer_than`: this program's release is after `written` (any release is after a
 * store that records none). */
static int loft_up_newer(loft_cx *cx, const char *mine, const char *written) {
    unsigned long me[3], w[3];
    if (!mine || !loft_version_triple(cx, mine, strlen(mine), me)) return 0;
    if (!loft_version_triple(cx, written, strlen(written), w)) return 1;
    return w[0] < me[0] || (w[0] == me[0] && (w[1] < me[1] || (w[1] == me[1] && w[2] < me[2])));
}

/* The program's own description (`loft_upgrade::desc`) read into `nd`, each type given its type
 * number, and its node for type `tp` in `*root`; 0 with `why` set. */
static int loft_up_own(loft_cx *cx, const loft_upgrade *up, uint16_t tp, loft_ld *nd, uint16_t *root, loft_ub *why) {
    const char *facts = strstr(up->desc, "--facts--\n");
    char *dtext = loft_up_dup(cx, up->desc, facts ? (size_t) (facts - up->desc) : strlen(up->desc));
    loft_ub perr = { 0, 0, 0 };
    int ok = loft_ld_parse(cx, nd, dtext, &perr) && (!facts || loft_ld_facts(cx, nd, facts + 10, &perr));
    free(dtext);
    if (!ok) {
        loft_ub_printf(cx, why, "this program's own layout does not read: %s", loft_ub_str(cx, &perr));
        loft_ub_free(cx, &perr);
        return 0;
    }
    loft_ub_free(cx, &perr);
    for (uint16_t i = 0; i < nd->count; i++)
        for (uint32_t k = 0; k < up->n; k++)
            if (strcmp(up->names[k], nd->n[i].name) == 0) { nd->n[i].prog = up->types[k]; break; }
    *root = LOFT_LD_NONE;
    for (uint16_t i = 0; i < nd->count && *root == LOFT_LD_NONE; i++)
        if (nd->n[i].prog == tp && nd->n[i].kind != LOFT_LN_NAME) *root = i;
    if (*root == LOFT_LD_NONE) {
        loft_ub_printf(cx, why, "this program does not describe the store's root type");
        return 0;
    }
    return 1;
}

/* `upgrade_into_new_store` with `repoint_references`' checks: the store `old_nr` (rooted at
 * `old_root` of `m`'s old description) converted into a fresh store of root type `tp`, answered;
 * 0xFFFF with `why` set and nothing left allocated.  The references are not written yet: the
 * caller names the store they land in (`loft_up_repoint`). */
static uint16_t loft_up_convert(loft_cx *cx, loft_urun *run, const loft_upmap *m, const loft_ld *od, const loft_ld *nd,
                                uint16_t new_root, uint16_t tp, uint16_t old_nr, long self_slot, const char *from,
                                loft_ub *why) {
    uint32_t words = (8 + (uint32_t) nd->n[new_root].size + 7) / 8;
    if (words < 2) words = 2;
    uint16_t dst_nr = loft_store_scratch(cx, words + 3);
    loft_store_t *d = &cx->stores[dst_nr];
    uint32_t root = loft_st_claim(cx, d, words);
    if (root != LOFT_ST_PRIMARY) {
        loft_ub_puts(cx, why, "a fresh store did not hand out its first record");
        loft_store_drop(cx, dst_nr);
        return 0xFFFF;
    }
    loft_zero_fill(cx, d, root);
    /* The root record's back-pointer word travels with it. */
    loft_set_u32(cx, d, root, 4, loft_u32(cx, &cx->stores[old_nr], LOFT_ST_PRIMARY, 4));
    run->m = m;
    run->od = od;
    run->nd = nd;
    run->P = loft_up_ptypes(cx);
    run->T = loft_parse_types(cx);
    run->w.P = run->P;
    run->w.unfilled = 0;
    run->w.checked = 0;
    memset(&run->w.slot, 0, sizeof run->w.slot);
    run->self_slot = self_slot;
    run->old_nr = old_nr;
    run->dst_nr = dst_nr;
    run->from = from;
    loft_ref src = { old_nr, LOFT_ST_PRIMARY, 8, 0 }, to = { dst_nr, LOFT_ST_PRIMARY, 8, 0 };
    loft_ucont at = { to, tp, 0xFFFF };
    size_t owed_from = cx->uo_n;
    int ok = loft_uc_convert(cx, run, 0, src, to, at) && loft_uc_later(cx, run, owed_from);
    if (!ok) loft_ub_puts(cx, why, run->err.n ? loft_ub_str(cx, &run->err) : "the conversion did not finish");
    /* Each converted reference must name a record the new store holds. */
    for (size_t i = 0; ok && i < run->nfix; i++) {
        loft_ufix *f = &run->fix[i];
        loft_ref named = { old_nr, f->rec, f->pos, 0 };
        if (loft_record_removed(cx, named)) { f->sn = 0xFFFFFFFFu; continue; }
        if (self_slot < 0 || (long) (uint16_t) f->sn != self_slot) {
            loft_ub_puts(cx, why, self_slot < 0 ? "the store holds references and does not record which store they name"
                                            : "the store holds a reference into another store");
            ok = 0;
        } else if (f->pos != 8) {
            loft_ub_puts(cx, why, "a reference names a field inside a record, which an upgrade does not carry yet");
            ok = 0;
        } else if (!loft_uc_rec_get(cx, run, f->rec)) {
            loft_ub_puts(cx, why, "a reference names a record the store no longer holds");
            ok = 0;
        }
    }
    if (!ok) {
        loft_store_drop(cx, dst_nr);
        return 0xFFFF;
    }
    LOFT_SET_KNOWN(cx->stores[dst_nr], tp);
    return dst_nr;
}

/* `repoint_references`: every converted reference written, its holder and the record it names
 * moved from the store they were built in (`built`) to the one they now live in (`lives`). */
static void loft_up_repoint(loft_cx *cx, loft_urun *run, uint16_t built, uint16_t lives) {
    for (size_t i = 0; i < run->nfix; i++) {
        loft_ufix *f = &run->fix[i];
        loft_ref holder = f->holder;
        if (holder.store_nr == built) holder.store_nr = lives;
        loft_ref target = loft_ref_null(cx);
        if (f->sn != 0xFFFFFFFFu) {
            target = loft_uc_rec_get(cx, run, f->rec)->nw;
            if (target.store_nr == built) target.store_nr = lives;
        }
        loft_set_dbref(cx, holder, 0, target);
    }
}

static void loft_up_run_free(loft_cx *cx, loft_urun *run) {
    free(run->recs);
    loft_ub_free(cx, &run->said);
    free(run->fix);
    free(run->later);
    loft_ub_free(cx, &run->err);
    memset(run, 0, sizeof *run);
}

/* `materialize_layout`'s twin for the walk (`@FR-S-Sound`, @C178): the old layout `od` as rows
 * of a type table, so the old image is walked under its own types before the conversion follows a
 * number of it.  The seven base rows are the program's own (a base type is laid out alike in every
 * build); node `i` that is not a base is row `7 + i`.  Only what the walk reads is filled in: the
 * kind, the size, the element, a struct's fields with their reference targets, a value enum's
 * variants, and whether an index's first key is a text. */
typedef struct { loft_tdesc *T; uint32_t nt; } loft_up_table;

static uint16_t loft_up_row(const loft_ld *od, uint16_t node) {
    if (node == LOFT_LD_NONE || node >= od->count) return 0xFFFF;
    return od->n[node].kind == LOFT_LN_BASE ? od->n[node].base : (uint16_t) (7 + node);
}

static loft_up_table loft_up_old_table(loft_cx *cx, const loft_ld *od) {
    loft_up_table t = { 0, 7u + od->count };
    t.T = (loft_tdesc *) calloc(t.nt, sizeof *t.T);
    if (!t.T || !loft_T) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint32_t b = 0; b < 7; b++) t.T[b] = loft_T[b];
    for (uint16_t i = 0; i < od->count; i++) {
        const loft_ln *n = &od->n[i];
        loft_tdesc *d = &t.T[7 + i];
        d->kind = LOFT_T_SCALAR;
        d->size = n->size;
        d->elem = loft_up_row(od, n->elem);
        switch (n->kind) {
        case LOFT_LN_RECORD:
        case LOFT_LN_EVALUE: {
            loft_fld *f = (loft_fld *) calloc(n->nf ? n->nf : 1, sizeof *f);
            if (!f) { fputs("loft: out of memory\n", stderr); abort(); }
            for (uint16_t j = 0; j < n->nf; j++) {
                f[j].pos = n->f[j].pos;
                f[j].type = loft_up_row(od, n->f[j].content);
                f[j].target = loft_up_row(od, n->f[j].target);
            }
            d->kind = LOFT_T_STRUCT;
            d->n = n->nf;
            d->fields = f;
            break;
        }
        case LOFT_LN_VECTOR: d->kind = LOFT_T_VECTOR; break;
        case LOFT_LN_ARRAY: d->kind = LOFT_T_ORDERED; break;
        case LOFT_LN_CHILD: d->kind = LOFT_T_CHILD; break;
        case LOFT_LN_REF: d->kind = LOFT_T_DBREF; break;
        case LOFT_LN_ITER:
            switch (n->ikind) {
            case LOFT_LI_SORTED: d->kind = LOFT_T_VECTOR; break;
            case LOFT_LI_ORDERED: d->kind = LOFT_T_ORDERED; break;
            case LOFT_LI_HASH: d->kind = LOFT_T_HASH; break;
            case LOFT_LI_RADIX: d->kind = LOFT_T_RADIX; break;
            case LOFT_LI_TRIE: d->kind = LOFT_T_TRIE; break;
            case LOFT_LI_INDEX: {
                d->kind = LOFT_T_INDEX;
                if (n->nk && n->elem < od->count && n->keys[0] < od->n[n->elem].nf) {
                    loft_key *k = (loft_key *) calloc(1, sizeof *k);
                    if (!k) { fputs("loft: out of memory\n", stderr); abort(); }
                    uint16_t c = od->n[n->elem].f[n->keys[0]].content;
                    int text = c < od->count && od->n[c].kind == LOFT_LN_BASE && od->n[c].base == 5;
                    k->type = (int8_t) ((text ? 6 : 1) * (n->asc[0] ? 1 : -1));
                    d->keys = k;
                    d->nk = 1;
                }
                break;
            }
            default: break;
            }
            break;
        case LOFT_LN_CHOICES: {
            int payload = 0;
            for (uint16_t v = 0; v < n->nv; v++) payload |= n->vt[v] != LOFT_LD_NONE;
            if (!payload) break;
            uint16_t *vs = (uint16_t *) malloc((n->nv ? n->nv : 1) * sizeof *vs);
            if (!vs) { fputs("loft: out of memory\n", stderr); abort(); }
            for (uint16_t v = 0; v < n->nv; v++) vs[v] = loft_up_row(od, n->vt[v]);
            d->kind = LOFT_T_ENUM;
            d->n = n->nv;
            d->variants = vs;
            break;
        }
        default: break; /* a narrow number or a name: nothing in it to follow */
        }
    }
    return t;
}

static void loft_up_table_free(loft_up_table *t) {
    for (uint32_t i = 7; i < t->nt; i++) {
        free((void *) t->T[i].fields);
        free((void *) t->T[i].variants);
        free((void *) t->T[i].keys);
    }
    free(t->T);
    t->T = 0;
}

/* `routines_for`: the registered routines that run on a store of release `written`, as ids of the
 * program's own description `nd`.  A store older than this program goes through them; one this
 * release or a later one wrote is converted by name alone.  Both arrays are the caller's. */
static uint32_t loft_up_routines(loft_cx *cx, const loft_upgrade *up, const loft_ld *nd, const char *written, uint16_t **rt_new,
                                 uint16_t **rt_old) {
    uint32_t nrt = 0;
    if (!cx->ur_n || !loft_up_newer(cx, up->version, written)) return 0;
    *rt_new = (uint16_t *) malloc(cx->ur_n * sizeof **rt_new);
    *rt_old = (uint16_t *) malloc(cx->ur_n * sizeof **rt_old);
    if (!*rt_new || !*rt_old) { fputs("loft: out of memory\n", stderr); abort(); }
    for (size_t i = 0; i < cx->ur_n; i++) {
        uint16_t a = LOFT_LD_NONE, b = LOFT_LD_NONE;
        for (uint16_t k = 0; k < nd->count; k++) {
            if (nd->n[k].kind == LOFT_LN_NAME) continue;
            if (nd->n[k].prog == cx->ur_tp[i]) a = k;
            if (nd->n[k].prog == cx->ur_old[i]) b = k;
        }
        if (a == LOFT_LD_NONE || b == LOFT_LD_NONE) continue;
        (*rt_new)[nrt] = a;
        (*rt_old)[nrt++] = b;
    }
    return nrt;
}

/* `Stores::fills_null`: must the store whose `.dschema` text is `sidecar`, of this program's own
 * layout, still be converted, because a field or the elements of one lost their `?`? */
static int loft_up_fills_null(loft_cx *cx, const loft_sidecar *sc, const char *sidecar) {
    const char *was = strstr(sidecar, "--facts--\n"), *is = strstr(sc->up->desc, "--facts--\n");
    if (!was || !is || strcmp(was, is) == 0) return 0;
    loft_ld od, nd;
    loft_ld_head h;
    memset(&od, 0, sizeof od);
    memset(&nd, 0, sizeof nd);
    loft_ub why = { 0, 0, 0 };
    uint16_t new_root = LOFT_LD_NONE, *rt_new = 0, *rt_old = 0;
    int fills = 0;
    if (loft_ld_read_sidecar(cx, &od, sidecar, "the store", &h, &why) && loft_up_own(cx, sc->up, sc->tp, &nd, &new_root, &why)) {
        uint32_t nrt = loft_up_routines(cx, sc->up, &nd, h.version, &rt_new, &rt_old);
        loft_upmap m;
        loft_um_derive(cx, &m, &od, h.root, &nd, new_root, rt_new, rt_old, nrt, 1);
        fills = m.fills_null && (nrt || !m.refusal.n);
        loft_um_free(cx, &m);
    }
    free(rt_new);
    free(rt_old);
    loft_ub_free(cx, &why);
    loft_ld_free(cx, &od);
    loft_ld_free(cx, &nd);
    return fills;
}

/* `load_upgraded_from`: the image `bytes` (`n` long, taken over), whose `.dschema` text is
 * `sidecar` and records another layout, converted into the store `r` names.  1 when it took;
 * 0 with `why` set, `r`'s store left as it was and nothing owed. */
static int loft_up_load(loft_cx *cx, loft_ref r, const loft_sidecar *sc, const char *sidecar, uint8_t *bytes, size_t n,
                        const char *what, loft_ub *why) {
    const loft_upgrade *up = sc->up;
    loft_uo_begin(cx);
    loft_ld od, nd;
    memset(&od, 0, sizeof od);
    memset(&nd, 0, sizeof nd);
    loft_ld_head h;
    loft_upmap m;
    memset(&m, 0, sizeof m);
    loft_urun run;
    memset(&run, 0, sizeof run);
    uint16_t *rt_new = 0, *rt_old = 0;
    uint32_t nrt = 0;
    int ok = 0, have_map = 0;
    uint16_t old_nr = 0xFFFF, dst_nr = 0xFFFF, new_root = LOFT_LD_NONE;
    if (!loft_ld_read_sidecar(cx, &od, sidecar, what, &h, why)) goto done;
    if (!loft_up_own(cx, up, sc->tp, &nd, &new_root, why)) goto done;
    nrt = loft_up_routines(cx, up, &nd, h.version, &rt_new, &rt_old);
    {
        char reason[160];
        if (loft_image_refusal(cx, bytes, n, reason, sizeof reason, 0)) {
            loft_ub_printf(cx, why, "%s is not a store image", what);
            goto done;
        }
    }
    loft_um_derive(cx, &m, &od, h.root, &nd, new_root, rt_new, rt_old, nrt, 1);
    have_map = 1;
    if (m.refusal.n) {
        loft_ub_puts(cx, why, loft_ub_str(cx, &m.refusal));
        goto done;
    }
    /* The old image in a slot of its own, read only through the old description. */
    old_nr = loft_store_scratch(cx, 4);
    {
        loft_ref o = { old_nr, LOFT_ST_PRIMARY, 8, 0 };
        uint8_t *own = bytes;
        bytes = 0;
        if (!loft_image_adopt(cx, o, own, n, 0, -1, what, "store upgrade")) {
            loft_ub_printf(cx, why, "%s is not a store image", what);
            goto done;
        }
        /* `@FR-S-Sound` (@C178): every loader walks what it loads, this one included — the old
         * image under its own layout, its stored references naming the slot it was written
         * from, before the conversion follows a number of it. */
        loft_up_table ot = loft_up_old_table(cx, &od);
        uint8_t sound = loft_store_verify_image(cx, ot.T, ot.nt, o, loft_up_row(&od, h.root), h.slot);
        loft_up_table_free(&ot);
        if (!sound) {
            loft_ub_printf(cx, why, "a number inside %s does not hold (the lines above say which)", what);
            goto done;
        }
        /* The conversion reads an older image's NUL-record null as null (`@FR-L-Null-Text`). */
        cx->stores[old_nr].legacy_nul = (uint8_t) loft_sidecar_legacy_nul(cx, sidecar);
    }
    dst_nr = loft_up_convert(cx, &run, &m, &od, &nd, new_root, sc->tp, old_nr, h.slot, h.version, why);
    if (dst_nr == 0xFFFF) goto done;
    loft_store_drop(cx, old_nr);
    old_nr = 0xFFFF;
    {
        /* `place_converted`: the new store's image adopted as `r`'s store, which keeps its type
         * and its liveness. */
        loft_store_t *d = &cx->stores[dst_nr];
        uint32_t live_end = loft_image_live_end(cx, d);
        if (live_end == 0) {
            loft_ub_puts(cx, why, "the converted store does not hold together");
            goto done;
        }
        uint32_t target = live_end > LOFT_IMG_MIN_WORDS ? live_end : LOFT_IMG_MIN_WORDS;
        uint8_t *img = (uint8_t *) calloc(target, 8);
        if (!img) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(img, d->buf, (size_t) live_end * 8);
        if (target > live_end) {
            int32_t free_words = -(int32_t) (target - live_end);
            memcpy(img + (size_t) live_end * 8, &free_words, 4);
        }
        if (!loft_image_adopt(cx, r, img, (size_t) target * 8, 0, -1, what, "store upgrade")) {
            loft_ub_puts(cx, why, "the converted store could not be adopted");
            goto done;
        }
    }
    loft_store_drop(cx, dst_nr);
    for (size_t i = 0; i < cx->uo_n; i++) {
        if (cx->uo[i].rec.store_nr == dst_nr) cx->uo[i].rec.store_nr = r.store_nr;
        if (cx->uo[i].old.store_nr == dst_nr) cx->uo[i].old.store_nr = r.store_nr;
    }
    loft_up_repoint(cx, &run, dst_nr, r.store_nr);
    dst_nr = 0xFFFF;
    ok = 1;
done:
    if (!ok) {
        /* `refusal_for`: a store older than this program names its release and the routine that
         * could carry it across. */
        if (have_map && h.version[0] && loft_up_newer(cx, up->version, h.version) && why->n) {
            loft_ub e = { 0, 0, 0 };
            loft_ub_printf(cx, &e,
                           "the store was written by %s: %s; a routine `fn upgrade(from: Release, old: <the old fields>, "
                           "item: <the type>)` can carry it across",
                           h.version, loft_ub_str(cx, why));
            loft_ub_free(cx, why);
            *why = e;
        }
        if (old_nr != 0xFFFF) loft_store_drop(cx, old_nr);
        if (dst_nr != 0xFFFF) loft_store_drop(cx, dst_nr);
        loft_uo_reset(cx);
    }
    free(bytes);
    free(rt_new);
    free(rt_old);
    loft_up_run_free(cx, &run);
    if (have_map) loft_um_free(cx, &m);
    loft_ld_free(cx, &od);
    loft_ld_free(cx, &nd);
    return ok;
}

/* `image_rebuild` for a type holding a stored reference: the live store `slot` carried through
 * the converter at the program's own layout, element by element (`whole_copies` off), so every
 * reference is re-pointed at the copy it lands in; the copy answered, 0xFFFF with `why` set. */
static uint16_t loft_up_rebuild(loft_cx *cx, uint16_t slot, const loft_sidecar *sc, loft_ub *why) {
    loft_ld od, nd;
    memset(&od, 0, sizeof od);
    memset(&nd, 0, sizeof nd);
    uint16_t old_root, new_root, dst = 0xFFFF;
    if (!loft_up_own(cx, sc->up, sc->tp, &od, &old_root, why) || !loft_up_own(cx, sc->up, sc->tp, &nd, &new_root, why)) {
        loft_ld_free(cx, &od);
        loft_ld_free(cx, &nd);
        return 0xFFFF;
    }
    loft_upmap m;
    loft_um_derive(cx, &m, &od, old_root, &nd, new_root, 0, 0, 0, 0);
    if (m.refusal.n) {
        loft_ub_puts(cx, why, loft_ub_str(cx, &m.refusal));
    } else {
        loft_urun run;
        memset(&run, 0, sizeof run);
        size_t owed = cx->uo_n;
        dst = loft_up_convert(cx, &run, &m, &od, &nd, new_root, sc->tp, slot, slot, "", why);
        if (dst != 0xFFFF) loft_up_repoint(cx, &run, dst, dst);
        /* The identity conversion adds no field, so it owes nothing. */
        cx->uo_n = owed;
        loft_up_run_free(cx, &run);
    }
    loft_um_free(cx, &m);
    loft_ld_free(cx, &od);
    loft_ld_free(cx, &nd);
    return dst;
}
/* ── `@FR-L-Upgrade-Null` for the loaders that read page by page (`paged_nulls.rs`) ──────────
 * A field, or the elements of one, that had a `?` when the store was written and has none now.
 * The two layouts are equal otherwise, so an entry is copied as it stands and a null found in the
 * copy becomes the default, before the entry is filed.  No expression runs here, so a default the
 * program computes (`Field::computed`) cannot be given: where a store can hold such a null, the
 * entries asked for are tried in a store of their own first (`loft_pg_nulls_fill`). */
struct loft_lost_s {
    loft_ld nd;      /* this program's description */
    char **was;      /* per node of a function value whose functions the store numbers otherwise,
                      * those of the store (`loft_ln.fns`); 0 for any other */
    uint32_t **bits; /* per node its fields' lost `?`s: bit 0 the field's own, bit n that of its
                      * elements n levels down; 0 for a node that lost none */
    uint8_t *reach;  /* the nodes a value of which can hold such a field */
    int refusable;   /* one of those nulls has no default a page loader can give it */
};

static void loft_lost_free(loft_cx *cx, loft_lost *l) {
    if (!l) return;
    for (uint16_t i = 0; l->bits && i < l->nd.count; i++) free(l->bits[i]);
    for (uint16_t i = 0; l->was && i < l->nd.count; i++) free(l->was[i]);
    free(l->was);
    free(l->bits);
    free(l->reach);
    loft_ld_free(cx, &l->nd);
    free(l);
}

static int loft_lost_holds(const loft_lost *l, const loft_ln *n) {
    for (uint16_t f = 0; f < n->nf; f++)
        if (n->f[f].content < l->nd.count && l->reach[n->f[f].content]) return 1;
    for (uint16_t v = 0; v < n->nv; v++)
        if (n->vt && n->vt[v] < l->nd.count && l->reach[n->vt[v]]) return 1;
    return n->kind == LOFT_LN_VECTOR && n->elem < l->nd.count && l->reach[n->elem];
}

/* `Stores::computes_default`: does the default of type `tp`, which has one, hold a field the
 * program computes? */
static int loft_lost_computes(const loft_ptype *P, uint16_t tp) {
    if (tp == 0xFFFF) return 0;
    const loft_ptype *t = &P[tp];
    if (t->kind == LOFT_P_CHILD) return loft_lost_computes(P, t->elem);
    if (t->kind == LOFT_P_ENUM) return t->dflt && t->dflt <= t->n && loft_lost_computes(P, t->vtypes[t->dflt - 1]);
    if (t->kind != LOFT_P_RECORD) return 0;
    for (uint16_t f = 0; f < t->n; f++)
        if ((t->fields[f].dkind & LOFT_PD_COMPUTED) ||
            (!t->fields[f].nullable && LOFT_PD_KIND(t->fields[f].dkind) == LOFT_PD_NONE && loft_lost_computes(P, t->fields[f].content)))
            return 1;
    return 0;
}

/* `Stores::lost_has_no_default` of one type: no default, or one a page loader cannot write. */
static int loft_lost_none(loft_cx *cx, const loft_urun *r, uint16_t tp) {
    return !loft_uc_has_default(cx, r, tp) || loft_lost_computes(r->P, tp);
}

static void loft_lost_run(loft_cx *cx, const loft_lost *l, loft_urun *run) {
    memset(run, 0, sizeof *run);
    run->nd = &l->nd;
    run->P = loft_up_ptypes(cx);
    run->T = loft_parse_types(cx);
    run->w.P = run->P;
}

/* `Stores::lost_has_no_default`, over every field of `l`. */
static int loft_lost_no_default(loft_cx *cx, const loft_lost *l) {
    loft_urun r;
    loft_lost_run(cx, l, &r);
    for (uint16_t i = 0; i < l->nd.count; i++) {
        const loft_ln *n = &l->nd.n[i];
        for (uint16_t f = 0; f < n->nf; f++)
            if (l->was[n->f[f].content] && (r.P[n->prog].fields[f].dkind & LOFT_PD_COMPUTED)) return 1;
        for (uint16_t f = 0; l->bits[i] && f < n->nf; f++) {
            const loft_pfield *pf = &r.P[n->prog].fields[f];
            uint16_t c = n->f[f].content;
            uint32_t bits = l->bits[i][f];
            if ((bits & 1) && ((pf->dkind & LOFT_PD_COMPUTED) ||
                               (LOFT_PD_KIND(pf->dkind) == LOFT_PD_NONE && loft_lost_none(cx, &r, l->nd.n[c].prog))))
                return 1;
            for (bits >>= 1; bits && l->nd.n[c].kind == LOFT_LN_VECTOR; bits >>= 1) {
                c = l->nd.n[c].elem;
                if ((bits & 1) && loft_lost_none(cx, &r, l->nd.n[c].prog)) return 1;
            }
        }
    }
    return 0;
}

static int loft_lost_refusable(const loft_lost *l) { return l->refusable; }

/* What the store holds that a field cannot take: a null, or a function (`needs_whole_load`). */
#define LOFT_LOST_NULL "holds no null, the store holds a null there"
#define LOFT_LOST_FN "holds a function this program does not have"

/* `Stores::needs_whole_load`: what the store holds at field `field` of `rec`, an element of it for
 * `elems`, leaves a default only the program computes. */
static void loft_lost_whole_load(loft_cx *cx, loft_urun *r, const char *path, const char *rec, const char *field, int elems, const char *holds) {
    loft_ub why = { 0, 0, 0 };
    loft_ub_printf(cx, &why, "`%s%s%s%s` %s, and its default is computed, "
                             "which a loader that reads page by page does not do: %s",
                   rec, field ? "." : "", field ? field : "", elems ? "[]" : "", holds,
                   strncmp(path, "http://", 7) == 0 || strncmp(path, "https://", 8) == 0
                       ? "whoever makes that store loads it whole once with `store_load`, saves it again with "
                         "`store_persist_copy` and serves the saved one"
                       : "load the store whole once with `store_load` and save it again with `store_persist_copy`");
    loft_uc_fail(cx, r, loft_ub_str(cx, &why));
    loft_ub_free(cx, &why);
}

/* `Stores::lost_nulls`: what the store whose `.dschema` text is `sidecar` holds nullable where the
 * types of `sc` are not; 0 when nothing. */
static loft_lost *loft_lost_nulls(loft_cx *cx, const loft_sidecar *sc, const char *sidecar) {
    const char *was = strstr(sidecar, "--facts--\n"), *is = strstr(sc->up->desc, "--facts--\n");
    if (!was || !is || strcmp(was, is) == 0) return 0;
    loft_ld od;
    loft_ld_head h;
    memset(&od, 0, sizeof od);
    loft_ub why = { 0, 0, 0 };
    loft_lost *l = (loft_lost *) calloc(1, sizeof *l);
    if (!l) { fputs("loft: out of memory\n", stderr); abort(); }
    uint16_t root = LOFT_LD_NONE;
    int any = 0;
    if (loft_ld_read_sidecar(cx, &od, sidecar, "the store", &h, &why) && loft_up_own(cx, sc->up, sc->tp, &l->nd, &root, &why)) {
        l->bits = (uint32_t **) calloc((size_t) l->nd.count + 1, sizeof *l->bits);
        l->reach = (uint8_t *) calloc((size_t) l->nd.count + 1, 1);
        l->was = (char **) calloc((size_t) l->nd.count + 1, sizeof *l->was);
        if (!l->bits || !l->reach || !l->was) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint16_t i = 0; i < l->nd.count; i++) {
            const loft_ln *n = &l->nd.n[i];
            uint16_t o = loft_ld_id(cx, &od, n->name, strlen(n->name));
            if (n->fns) {
                const char *had = o == LOFT_LD_NONE || !od.n[o].fns ? "" : od.n[o].fns;
                if (strcmp(had, n->fns) != 0) {
                    l->was[i] = loft_up_dup(cx, had, strlen(had));
                    l->reach[i] = 1;
                    any = 1;
                }
                continue;
            }
            if (o == LOFT_LD_NONE) continue;
            for (uint16_t f = 0; f < n->nf; f++)
                for (uint16_t k = 0; k < od.n[o].nf; k++) {
                    const loft_lf *of = &od.n[o].f[k], *nf = &n->f[f];
                    if (strcmp(of->name, nf->name) != 0) continue;
                    uint32_t lost = ((uint32_t) (of->nullable != 0) | ((uint32_t) of->elem_null << 1)) &
                                    ~((uint32_t) (nf->nullable != 0) | ((uint32_t) nf->elem_null << 1));
                    if (!lost) continue;
                    if (!l->bits[i]) l->bits[i] = (uint32_t *) calloc((size_t) n->nf, sizeof(uint32_t));
                    if (!l->bits[i]) { fputs("loft: out of memory\n", stderr); abort(); }
                    l->bits[i][f] = lost;
                    l->reach[i] = 1;
                    any = 1;
                }
        }
        for (int more = any; more;) {
            more = 0;
            for (uint16_t i = 0; i < l->nd.count; i++)
                if (!l->reach[i] && loft_lost_holds(l, &l->nd.n[i])) l->reach[i] = 1, more = 1;
        }
    }
    loft_ub_free(cx, &why);
    loft_ld_free(cx, &od);
    if (any) {
        l->refusable = loft_lost_no_default(cx, l);
        return l;
    }
    loft_lost_free(cx, l);
    return 0;
}

/* `renumber_function`: the function value of node `id` at `at`, just copied out of the store,
 * given this program's number of it.  One this program does not have is unset, named on stderr as
 * field `field` of `rec` (0: an element), and answered 0. */
static int loft_lost_function(loft_cx *cx, const loft_lost *l, loft_ref at, uint16_t id, const char *rec, const char *field) {
    uint32_t now;
    const char *name;
    size_t len;
    int known = loft_fnl_move(l->was[id], l->nd.n[id].fns, loft_u32(cx, loft_store_of(cx, at), at.rec, at.pos), &now, &name, &len);
    loft_p_u32(cx, at, now);
    if (known) return 1;
    loft_ub place = { 0, 0, 0 }, said = { 0, 0, 0 };
    if (field) loft_ub_printf(cx, &place, "%s.%s", rec, field);
    else loft_ub_puts(cx, &place, "an element");
    loft_fnl_lost(cx, &said, loft_ub_str(cx, &place), name, len);
    fputs(loft_ub_str(cx, &said), stderr);
    loft_ub_free(cx, &place);
    loft_ub_free(cx, &said);
    return 0;
}

/* `Stores::fill_lost`: the nulls of the value of node `id` at `at` given their defaults;
 * `elements` says which levels of its elements lost their `?`, and `rec`/`field` the field it
 * is.  0 with the reason in `r->err` where a type has none. */
static int loft_lost_fill_at(loft_cx *cx, const loft_lost *l, loft_urun *r, const char *path, loft_ref at, uint16_t id, uint32_t elements,
                             const loft_ptype *rec, uint16_t field) {
    if (id >= l->nd.count || (elements == 0 && !l->reach[id])) return 1;
    const loft_ln *n = &l->nd.n[id];
    if (n->nf) {
        const loft_ptype *t = &r->P[n->prog];
        for (uint16_t f = 0; f < n->nf; f++) {
            loft_ref slot = at;
            slot.pos += n->f[f].pos;
            uint16_t content = n->f[f].content;
            uint32_t bits = l->bits[id] ? l->bits[id][f] : 0;
            if (l->was[content]) {
                if (loft_lost_function(cx, l, slot, content, n->name, n->f[f].name)) continue;
                if (t->fields[f].dkind & LOFT_PD_COMPUTED) {
                    loft_lost_whole_load(cx, r, path, n->name, n->f[f].name, 0, LOFT_LOST_FN);
                    return 0;
                }
                loft_pw_absent(cx, &r->w, l->nd.n[content].prog, n->prog, f, slot);
                continue;
            }
            if ((bits & 1) && loft_uc_null(cx, &l->nd.n[content], slot)) {
                uint16_t ptp = l->nd.n[content].prog;
                if ((t->fields[f].dkind & LOFT_PD_COMPUTED) ||
                    (LOFT_PD_KIND(t->fields[f].dkind) == LOFT_PD_NONE && loft_uc_has_default(cx, r, ptp) && loft_lost_computes(r->P, ptp))) {
                    loft_lost_whole_load(cx, r, path, n->name, n->f[f].name, 0, LOFT_LOST_NULL);
                    return 0;
                }
                if (LOFT_PD_KIND(t->fields[f].dkind) == LOFT_PD_NONE && !loft_uc_has_default(cx, r, ptp)) {
                    loft_uc_needs_routine(cx, r, n->name, n->f[f].name, 0);
                    return 0;
                }
                memset(loft_at(cx, loft_store_of(cx, slot), slot.rec, slot.pos), 0, l->nd.n[content].size);
                loft_pw_absent(cx, &r->w, ptp, n->prog, f, slot);
            } else if (!loft_lost_fill_at(cx, l, r, path, slot, content, bits >> 1, t, f)) {
                return 0;
            }
        }
    } else if (n->nv && n->vt) {
        uint8_t tag = *loft_at(cx, loft_store_of(cx, at), at.rec, at.pos);
        if (tag != 0 && tag <= n->nv && n->vt[tag - 1] != LOFT_LD_NONE)
            return loft_lost_fill_at(cx, l, r, path, at, n->vt[tag - 1], 0, rec, field);
    } else if (l->was[id]) {
        /* An element, which has no default of its own. */
        loft_lost_function(cx, l, at, id, rec ? rec->name : "", 0);
    } else if (n->kind == LOFT_LN_VECTOR) {
        loft_store_t *s = loft_store_of(cx, at);
        uint32_t v = loft_u32(cx, s, at.rec, at.pos);
        if (v == 0 || v == 0xFFFFFFFFu) return 1;
        const loft_ln *e = &l->nd.n[n->elem];
        for (uint32_t i = 0, len = loft_u32(cx, s, v, 4); i < len; i++) {
            loft_ref slot = { at.store_nr, v, 8 + i * e->size, 0 };
            if ((elements & 1) && loft_uc_null(cx, e, slot)) {
                if (!loft_uc_has_default(cx, r, e->prog)) {
                    loft_uc_needs_routine(cx, r, rec ? rec->name : "", rec ? rec->fields[field].name : 0, 1);
                    return 0;
                }
                if (loft_lost_computes(r->P, e->prog)) {
                    loft_lost_whole_load(cx, r, path, rec ? rec->name : "", rec ? rec->fields[field].name : 0, 1, LOFT_LOST_NULL);
                    return 0;
                }
                memset(loft_at(cx, loft_store_of(cx, slot), slot.rec, slot.pos), 0, e->size);
                loft_pw_element(cx, &r->w, e->prog, 0, rec ? &rec->fields[field] : 0, slot);
            } else if (!loft_lost_fill_at(cx, l, r, path, slot, n->elem, elements >> 1, rec, field)) {
                return 0;
            }
        }
    }
    return 1;
}

/* `Stores::fill_lost_nulls`: the entry of type `tp` at `at`, just copied out of the store at
 * `path`; 0, with the reason in `why`, where a field cannot be given what it needs. */
static int loft_lost_fill(loft_cx *cx, const loft_lost *l, const char *path, loft_ref at, uint16_t tp, loft_ub *why) {
    uint16_t id = 0;
    while (id < l->nd.count && l->nd.n[id].prog != tp) id++;
    loft_urun run;
    loft_lost_run(cx, l, &run);
    int ok = loft_lost_fill_at(cx, l, &run, path, at, id, 0, 0, 0);
    if (!ok) loft_ub_puts(cx, why, loft_ub_str(cx, &run.err));
    loft_ub_free(cx, &run.err);
    return ok;
}

#else
#ifndef LOFT_PARSE
/* A unit that neither reads a text nor converts a store owes nothing (`Stores::owed_next` over an
 * empty list); the one that reads a text has its list in `loft_parse.h`. */
static int64_t loft_store_upgrade_owed_next(loft_cx *cx) { return -1; }
static loft_ref loft_store_upgrade_owed_record(loft_cx *cx) { return loft_ref_null(cx); }
static loft_ref loft_store_upgrade_owed_old(loft_cx *cx) { return loft_ref_null(cx); }
static loft_ref loft_store_upgrade_owed_from(loft_cx *cx) { return loft_ref_null(cx); }
static uint8_t loft_store_upgrade_owed_finish(loft_cx *cx) { return 1; }
#endif
static void loft_store_upgrade_routine(loft_cx *cx, int64_t tp, int64_t old, int64_t version) {
    (void) tp;
    (void) old;
    (void) version;
}
#endif
