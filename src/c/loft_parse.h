#ifdef LOFT_PARSE
/* ── `T.parse(text)` (database/format.rs `record_from_text`, structures.rs `read_into` and
 * `walk_parsed_into`) ─────────────────────────────────────────────────────────────────────
 * The text is read in the lenient dialect and written into a new store as it is read: a
 * collection from an array element by element, a record from an object member by member,
 * every other value through the tree `loft_json_parse` builds.  What a type accepts, and what
 * an absent or misfit value leaves in its slot, is read from a table the emitter writes from
 * the program's own types (`loft_ptype`), one row per type the parse reaches. */
#define LOFT_P_INT 0
#define LOFT_P_LONG 1
#define LOFT_P_SINGLE 2
#define LOFT_P_FLOAT 3
#define LOFT_P_BOOL 4
#define LOFT_P_TEXT 5
#define LOFT_P_CHAR 6
#define LOFT_P_BYTE 7
#define LOFT_P_SHORT 8
#define LOFT_P_SHORTRAW 9
#define LOFT_P_NINT 10
#define LOFT_P_NINTRAW 11
#define LOFT_P_RECORD 12
#define LOFT_P_ENUM 13
#define LOFT_P_VECTOR 14
#define LOFT_P_DBREF 15
#define LOFT_P_CHILD 16
#define LOFT_P_OTHER 17
#define LOFT_P_KEYED 18
/* The slot of a function value: a text names the function (`@FR-D-Function`). */
#define LOFT_P_FN 19
/* The `keyed` of a linked vector's slot list (`Parts::Array`): its records are its own. */
#define LOFT_P_ARRAY 6

/* A declared default (`Field::default`), as the literal the walk reads it from. */
#define LOFT_PD_NONE 0
#define LOFT_PD_INT 1
#define LOFT_PD_BOOL 2
#define LOFT_PD_NUMBER 3
#define LOFT_PD_STR 4
/* Beside one of the kinds: the program computes the default (`Field::computed`), and the kind is
 * what the field takes where no expression runs. */
#define LOFT_PD_COMPUTED 128
#define LOFT_PD_KIND(d) ((d) & 127)

typedef struct {
    const char *name;
    uint16_t content, pos;
    uint8_t nullable;
    uint8_t skip;     /* written by no absent pass: the `enum` tag */
    uint8_t type_tag; /* the `type` field at 0 that a prefill stamps with the record's type */
    uint8_t dkind;
    int64_t di;
    uint64_t dbits; /* a NUMBER default's bits */
    const char *ds;
    size_t dslen;
    /* A member of a linked group: its members, itself first, the record type, whether a vector
     * member holds the records and whether they are `vector<S?>` elements. */
    const loft_member *grp;
    uint8_t ngrp;
    uint16_t gelem;
    uint8_t gheld, gnull;
    /* `@FR-F-Read-Ref` — a stored reference field: the record type it names (0: none). */
    uint16_t target;
    /* `Field::range`: the declared bounds of its number, or of its vector's elements, where
     * `ranged` says the storage codes more (`@FR-L-Narrow-Spare`). */
    uint8_t ranged;
    loft_word low, high, absent; /* `absent`: `NumberRange::absent`, INT64_MIN for none */
    uint8_t elem_null; /* `Field::elem_null`: bit n for a list's elements n + 1 levels in */
} loft_pfield;

typedef struct {
    uint8_t kind;
    uint16_t size;
    uint16_t elem;               /* a collection's content */
    int32_t min;                 /* a narrow integer's lowest value */
    uint8_t nullable;            /* a narrow integer's nullable encoding */
    uint16_t n;                  /* fields, or variants */
    const loft_pfield *fields;
    const char *const *vnames;   /* an enum's variant names, by value from 1 */
    const uint16_t *vtypes;      /* their record types, 0xFFFF for a unit variant */
    uint8_t strict_enum;         /* an enum a program declares: no `__nullable<S>`, no `JsonValue` */
    uint8_t dflt;                /* the tag an enum defaults to, 0 for one with no default (`Type::default_tag`) */
    uint8_t zero_default;        /* its default is all zero bytes */
    const uint8_t *prefill;      /* a record's prefill image (`Stores::set_default_value`) */
    uint8_t variant;             /* a record that is an enum's variant (`Parts::EnumValue`) */
    const char *name;            /* the type's name, as a JsonValue walk's message says it */
    uint8_t keyed;               /* a keyed collection's kind (`LOFT_KEYED_*`) */
    const loft_key *keys;        /* its key parts */
    uint8_t nk;
    uint8_t linked;              /* its record type is linked (`loft_hash_entry`) */
    uint8_t some;                /* a `__nullable<S>`'s `Some` value; 0 for any other enum */
    uint16_t payload_tp, payload_pos; /* the `Some` variant's `payload` field */
    uint8_t refs;                /* a value of it can hold a stored reference (`@FR-F-Read-Ref`) */
    uint8_t owes;                /* a value of it can hold a field with a computed default */
} loft_ptype;

/* ── What a load of another layout or a read of a text owes the program's drain (`Owed`,
 * src/database/upgrade.rs, src/database/owed.rs) ── */
typedef struct loft_uowe { loft_ref rec; int64_t key; loft_ref old; } loft_uowe;
/* What a read left for the end of its drain: the record, its type table and its errors. */
typedef struct loft_uread { loft_ref into; const loft_ptype *tab; loft_text *errs; size_t n; } loft_uread;
/* The list of a drain that waits for one inside it. */
typedef struct loft_uouter {
    loft_uowe *uo;
    size_t n, cap, at;
    loft_ref from;
    int scratch;
    loft_uread *read;
    struct loft_uouter *outer;
} loft_uouter;
/* An owed entry nothing is done for: the text gave its field a value after all. */
#define LOFT_UO_DROPPED (-1)

static void loft_uo_push(loft_cx *cx, loft_ref rec, int64_t key, loft_ref old) {
    if (cx->uo_n == cx->uo_cap) {
        cx->uo_cap = cx->uo_cap ? cx->uo_cap * 2 : 32;
        cx->uo = (loft_uowe *) realloc(cx->uo, cx->uo_cap * sizeof *cx->uo);
        if (!cx->uo) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    loft_uowe o = { rec, key, old };
    cx->uo[cx->uo_n++] = o;
}

/* `reset_owed`: forget what a drain still owed, releasing the routines' scratch store. */
static void loft_uo_reset(loft_cx *cx) {
    cx->uo_n = 0;
    cx->uo_at = 0;
    cx->uo_from = loft_ref_null(cx);
    if (cx->uo_scratch >= 0) loft_store_drop(cx, (uint16_t) cx->uo_scratch);
    cx->uo_scratch = -1;
}

/* `begin_owed`: a list of its own for a call that can owe.  A list the drain is walking stands by
 * until this one is finished: the call is made by a fill or a routine of it. */
static void loft_uo_begin(loft_cx *cx) {
    if (cx->uo_at > 0) {
        loft_uouter *o = (loft_uouter *) malloc(sizeof *o);
        if (!o) { fputs("loft: out of memory\n", stderr); abort(); }
        o->uo = cx->uo;
        o->n = cx->uo_n;
        o->cap = cx->uo_cap;
        o->at = cx->uo_at;
        o->from = cx->uo_from;
        o->scratch = cx->uo_scratch;
        o->read = cx->uo_read;
        o->outer = cx->uo_outer;
        cx->uo_outer = o;
        cx->uo = 0;
        cx->uo_cap = 0;
        cx->uo_scratch = -1;
    }
    loft_uo_reset(cx);
    cx->uo_read = 0;
}

/* `owed_key` / `routine_key`: the key a drain matches an owed fill by. */
static int64_t loft_uo_key(loft_cx *cx, uint16_t tp, uint16_t field) {
    (void) cx;
    return ((int64_t) tp << 16) | field;
}
/* `file_key`: the key of an entry the drain files into field `field` of a record of type `tp`. */
static int64_t loft_uo_file_key(loft_cx *cx, uint16_t tp, uint16_t field) { return -2 - loft_uo_key(cx, tp, field); }

static void loft_uo_file(loft_cx *cx, loft_ref rec, int64_t key, loft_ref to);

static int64_t loft_store_upgrade_owed_next(loft_cx *cx) {
    while (cx->uo_at < cx->uo_n) {
        loft_uowe o = cx->uo[cx->uo_at++];
        if (o.key >= 0) return o.key;
        if (o.key != LOFT_UO_DROPPED) loft_uo_file(cx, o.rec, o.key, o.old);
    }
    return -1;
}

static loft_ref loft_store_upgrade_owed_record(loft_cx *cx) {
    return cx->uo_at > 0 && cx->uo_at <= cx->uo_n ? cx->uo[cx->uo_at - 1].rec : loft_ref_null(cx);
}

static loft_ref loft_store_upgrade_owed_old(loft_cx *cx) {
    return cx->uo_at > 0 && cx->uo_at <= cx->uo_n ? cx->uo[cx->uo_at - 1].old : loft_ref_null(cx);
}

static loft_ref loft_store_upgrade_owed_from(loft_cx *cx) { return cx->uo_from; }

static uint8_t loft_store_upgrade_owed_finish(loft_cx *cx) {
    loft_uo_reset(cx);
    loft_uread *r = cx->uo_read;
    if (r) {
        /* What the read said stays said: a fill may have read a text of its own. */
        loft_jerr_clear(cx);
        for (size_t i = 0; i < r->n; i++) loft_jerr_take(cx, r->errs[i]);
        cx->uo_parsed = r->into;
        cx->uo_read = 0;
        free(r->errs);
        free(r);
    }
    if (cx->uo_outer) {
        loft_uouter *o = cx->uo_outer;
        free(cx->uo);
        cx->uo = o->uo;
        cx->uo_n = o->n;
        cx->uo_cap = o->cap;
        cx->uo_at = o->at;
        cx->uo_from = o->from;
        cx->uo_scratch = o->scratch;
        cx->uo_read = o->read;
        cx->uo_outer = o->outer;
        free(o);
    }
    return 1;
}

/* The program's type table (`loft_types`), which a keyed collection's insert releases a
 * displaced record through; written after the runtime, beside `loft_ptypes`. */
static const loft_tdesc *loft_parse_types(loft_cx *cx);

/* `WalkErr`: the offset an error reports and its path, segments in the order they were put in
 * front (the innermost first). */
typedef struct {
    size_t at;
    loft_text *seg;
    size_t n, cap;
    loft_text why; /* what the value should have been, where its place alone does not say it */
} loft_werr;
typedef struct { loft_werr *e; size_t n, cap; } loft_werrs;

static loft_werr *loft_werrs_push(loft_cx *cx, loft_werrs *l, size_t at) {
    if (l->n == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 4;
        l->e = (loft_werr *) realloc(l->e, l->cap * sizeof *l->e);
        if (!l->e) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    loft_werr *e = &l->e[l->n++];
    memset(e, 0, sizeof *e);
    e->at = at;
    return e;
}

/* The path's next segment out: `e.path.insert(0, seg)`. */
static void loft_werr_front(loft_cx *cx, loft_werr *e, const char *seg, size_t n) {
    if (e->n == e->cap) {
        e->cap = e->cap ? e->cap * 2 : 4;
        e->seg = (loft_text *) realloc(e->seg, e->cap * sizeof *e->seg);
        if (!e->seg) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    loft_text t = { 0, 0, 0 };
    loft_push(cx, &t, seg, n);
    e->seg[e->n++] = t;
}

static void loft_werr_index(loft_cx *cx, loft_werr *e, size_t idx) {
    char b[32];
    int n = snprintf(b, sizeof b, "[%zu]", idx);
    loft_werr_front(cx, e, b, (size_t) n);
}

static void loft_werrs_free(loft_cx *cx, loft_werrs *l) {
    for (size_t i = 0; i < l->n; i++) {
        for (size_t k = 0; k < l->e[i].n; k++) loft_text_free(cx, &l->e[i].seg[k]);
        free(l->e[i].seg);
        loft_text_free(cx, &l->e[i].why);
    }
    free(l->e);
    memset(l, 0, sizeof *l);
}

/* `format_walk_err`: "line L:C path:" and the path, a field joined by `.`, an index not. */
static void loft_walk_err_text(loft_cx *cx, loft_text *out, const uint8_t *text, size_t len, size_t at, const loft_werr *e) {
    size_t line, col;
    loft_line_col(text, len, at, &line, &col);
    char b[96];
    int n = snprintf(b, sizeof b, "line %zu:%zu path:", line, col);
    loft_push(cx, out, b, (size_t) n);
    if (!e) return;
    for (size_t k = e->n; k > 0; k--) {
        const loft_text *s = &e->seg[k - 1];
        if (k < e->n && !(s->len && s->p[0] == '[')) loft_push_char(cx, out, '.');
        loft_push(cx, out, s->p, s->len);
    }
    if (e->why.len) {
        loft_push_cstr(cx, out, ": ");
        loft_push(cx, out, e->why.p, e->why.len);
    }
}

/* `Stores::read_slot`: the place a value is being read into, as the field that declares it (0:
 * none), how many lists in from that field's own value, and whether it is a list that is the whole
 * of a text, which a text `null` leaves null. */
typedef struct { const loft_pfield *field; uint8_t level, whole; } loft_pslot;

/* The walk's state: the type table, and the field a non-null enum the text left empty
 * (`parse_unfilled`). */
typedef struct {
    const loft_ptype *P;
    const char *unfilled;
    loft_pslot slot;
    /* `parse_checked`: `text as T?`, where a name no variant has is a misfit wherever it stands. */
    int checked;
} loft_pw;

/* `ReadSlot::nulls`, `@FR-N-Dense`: whether the value being read may be null. */
static int loft_pw_may_be_null(const loft_pw *w) {
    const loft_pfield *f = w->slot.field;
    if (w->slot.whole) return 1;
    return f && (((f->nullable != 0) | (f->elem_null << 1)) >> w->slot.level) & 1;
}
/* `ReadSlot::element`: the slot of an element of the list `s` holds. */
static loft_pslot loft_pw_elem_slot(loft_pslot s) {
    s.level++;
    s.whole = 0;
    return s;
}

/* `@FR-D-Json`: `JsonValue`, the one enum whose default is a variant (`JNull`, tag 1). */
#define LOFT_P_JNULL 1
static int loft_p_is_json(loft_cx *cx, const loft_pw *w, uint16_t tp) {
    return tp != 0xFFFF && w->P[tp].kind == LOFT_P_ENUM && strcmp(w->P[tp].name, "JsonValue") == 0;
}

static int loft_p_coll(loft_cx *cx, const loft_pw *w, uint16_t tp) {
    return tp != 0xFFFF && (w->P[tp].kind == LOFT_P_VECTOR || w->P[tp].kind == LOFT_P_KEYED);
}

/* `field_ref`: field `field` of the `rec_tp` at `to`; `to` itself for no field. */
static loft_ref loft_p_field_ref(loft_cx *cx, const loft_pw *w, loft_ref to, uint16_t rec_tp, uint16_t field) {
    if (field == 0xFFFF || rec_tp == 0xFFFF || w->P[rec_tp].kind != LOFT_P_RECORD) return to;
    to.pos += w->P[rec_tp].fields[field].pos;
    return to;
}

static int loft_p_field_nullable(loft_cx *cx, const loft_pw *w, uint16_t rec_tp, uint16_t field) {
    if (rec_tp == 0xFFFF || field == 0xFFFF || w->P[rec_tp].kind != LOFT_P_RECORD) return 1;
    return field >= w->P[rec_tp].n || w->P[rec_tp].fields[field].nullable;
}

static void loft_p_u32(loft_cx *cx, loft_ref r, uint32_t v) {
    loft_set_u32(cx, loft_store_of(cx, r), r.rec, r.pos, v);
}

static void loft_p_bytes(loft_cx *cx, loft_ref r, const void *v, size_t n) {
    memcpy(loft_at(cx, loft_store_of(cx, r), r.rec, r.pos), v, n);
}

static int loft_pw_walk(loft_cx *cx, loft_pw *w, const loft_jv *v, uint16_t tp, uint16_t rec_tp, uint16_t field, loft_ref to,
                        size_t at, loft_werrs *errs);

/* `write_declared_default`: the field's declared default walked into `slot` as if the text
 * had spelled it; 0 for a field without one, or one its type does not take. */
static int loft_pw_declared(loft_cx *cx, loft_pw *w, uint16_t rec_tp, uint16_t field, loft_ref slot) {
    if (rec_tp == 0xFFFF || field == 0xFFFF || w->P[rec_tp].kind != LOFT_P_RECORD || field >= w->P[rec_tp].n)
        return 0;
    const loft_pfield *f = &w->P[rec_tp].fields[field];
    if (LOFT_PD_KIND(f->dkind) == LOFT_PD_NONE) return 0;
    /* A function's default is its number: the declaration names it, and may name one that a text
     * cannot. */
    if (w->P[f->content].kind == LOFT_P_FN) {
        loft_p_u32(cx, slot, (uint32_t) f->di);
        return 1;
    }
    loft_jv v;
    memset(&v, 0, sizeof v);
    switch (LOFT_PD_KIND(f->dkind)) {
    case LOFT_PD_INT: v.kind = LOFT_JV_INT; v.i = f->di; break;
    case LOFT_PD_BOOL: v.kind = LOFT_JV_BOOL; v.b = f->di != 0; break;
    case LOFT_PD_NUMBER: v.kind = LOFT_JV_NUMBER; memcpy(&v.n, &f->dbits, 8); break;
    default: v.kind = LOFT_JV_STR; loft_push(cx, &v.s, f->ds, f->dslen); break;
    }
    loft_werrs errs = { 0, 0, 0 };
    /* The declaration was checked where it stands. */
    loft_pslot around = w->slot;
    memset(&w->slot, 0, sizeof w->slot);
    int ok = loft_pw_walk(cx, w, &v, f->content, rec_tp, field, slot, 0, &errs);
    w->slot = around;
    loft_werrs_free(cx, &errs);
    loft_jv_free(cx, &v);
    return ok;
}

/* The distance from `min` to 0, or to the value nearest to it of a slot that codes `span` more. */
static loft_word loft_pw_zero_code(loft_word min, loft_word span) { return min >= 0 ? 0 : -min < span ? -min : span; }

/* `set_default_value_nullable`: the absent value of `tp` at `rec`, the prefill's when `final`
 * is 0, the value a parse hands out (`Absent::Final`) otherwise. */
static void loft_pw_default(loft_cx *cx, loft_pw *w, uint16_t tp, int nullable, int final, loft_ref rec) {
    if (tp == 0xFFFF || rec.rec == 0 || rec.store_nr == 0xFFFF) return;
    const loft_ptype *t = &w->P[tp];
    switch (t->kind) {
    case LOFT_P_INT:
    case LOFT_P_LONG: {
        int64_t v = nullable ? INT64_MIN : 0;
        loft_p_bytes(cx, rec, &v, 8);
        return;
    }
    case LOFT_P_CHAR: {
        int32_t v = 0;
        loft_p_bytes(cx, rec, &v, 4);
        return;
    }
    case LOFT_P_SINGLE: {
        float v = nullable ? NAN : 0.0f;
        loft_p_bytes(cx, rec, &v, 4);
        return;
    }
    case LOFT_P_FLOAT: {
        double v = nullable ? NAN : 0.0;
        loft_p_bytes(cx, rec, &v, 8);
        return;
    }
    case LOFT_P_BOOL: *loft_at(cx, loft_store_of(cx, rec), rec.rec, rec.pos) = nullable ? 255 : 0; return;
    case LOFT_P_TEXT:
        /* A plain text a parse hands out holds the empty text, not the null (loft#875). */
        if (!nullable && final) loft_set_text(cx, rec, 0, loft_lit(cx, "", 0));
        else loft_p_u32(cx, rec, 0);
        return;
    case LOFT_P_ENUM: {
        /* A struct-enum's slot is written whole: its null is tested on more than the tag
         * (loft#2189).  One that may not be null defaults to a variant (`@FR-D-Enum`); a prefill,
         * which the caller overwrites, writes only `JNull`. */
        uint8_t tag = !nullable && (final || loft_p_is_json(cx, w, tp)) ? t->dflt : 0;
        if (t->size > 1) {
            memset(loft_at(cx, loft_store_of(cx, rec), rec.rec, rec.pos), 0, t->size);
            uint16_t vt = tag ? t->vtypes[tag - 1] : 0xFFFF;
            if (vt != 0xFFFF && w->P[vt].size > 1) loft_pw_default(cx, w, vt, 0, final, rec);
        }
        *loft_at(cx, loft_store_of(cx, rec), rec.rec, rec.pos) = tag;
        return;
    }
    /* The value that stays is 0, or the value nearest to it that the slot can code
     * (`@FR-E-Uncomp-NN`); a prefill, which the caller overwrites, is the zero byte. */
    case LOFT_P_BYTE:
        *loft_at(cx, loft_store_of(cx, rec), rec.rec, rec.pos) =
            t->nullable ? 255 : final ? (uint8_t) loft_pw_zero_code(t->min, 255) : 0;
        return;
    case LOFT_P_SHORT: {
        uint16_t v = t->nullable ? 0 : final ? (uint16_t) (loft_pw_zero_code(t->min, 65534) + 1) : 1;
        loft_p_bytes(cx, rec, &v, 2);
        return;
    }
    case LOFT_P_SHORTRAW: {
        uint16_t v = t->nullable ? 0xFFFF : final ? (uint16_t) loft_pw_zero_code(t->min, 65535) : 0;
        loft_p_bytes(cx, rec, &v, 2);
        return;
    }
    case LOFT_P_NINT: {
        int32_t v = t->nullable ? INT32_MIN : 0;
        loft_p_bytes(cx, rec, &v, 4);
        return;
    }
    case LOFT_P_NINTRAW: loft_p_u32(cx, rec, t->nullable ? 0xFFFFFFFFu : 0); return;
    case LOFT_P_FN: loft_p_u32(cx, rec, 0); return;
    case LOFT_P_RECORD:
        if (t->zero_default) {
            memset(loft_at(cx, loft_store_of(cx, rec), rec.rec, rec.pos), 0, t->size);
            if (!final) return;
        }
        if (!final && t->prefill) {
            loft_p_bytes(cx, rec, t->prefill, t->size);
            return;
        }
        for (uint16_t f = 0; f < t->n; f++) {
            const loft_pfield *fd = &t->fields[f];
            loft_ref slot = rec;
            slot.pos += fd->pos;
            if (fd->type_tag) {
                uint16_t v = (uint16_t) (tp + 1);
                loft_p_bytes(cx, slot, &v, 2);
                continue;
            }
            if (final && loft_pw_declared(cx, w, tp, f, slot)) continue;
            loft_pw_default(cx, w, fd->content, fd->nullable, final, slot);
        }
        return;
    case LOFT_P_DBREF: {
        uint32_t z[3] = { 0, 0, 0 };
        loft_p_bytes(cx, rec, z, 12);
        return;
    }
    case LOFT_P_CHILD: {
        /* `@FR-L-OutOfLine`: a value held in a record of its own gets that record. */
        uint32_t nr = 0;
        if (!nullable && final && t->elem != 0xFFFF && (w->P[t->elem].kind != LOFT_P_ENUM || w->P[t->elem].dflt)) {
            uint32_t words = 1 + (w->P[t->elem].size + 7u) / 8u;
            nr = loft_claim(cx, loft_store_of(cx, rec), words);
            loft_ref held = { rec.store_nr, nr, 8, 0 };
            memset(loft_at(cx, loft_store_of(cx, rec), nr, 8), 0, (words - 1) * 8);
            loft_pw_default(cx, w, t->elem, 0, final, held);
        }
        loft_p_u32(cx, rec, nr);
        return;
    }
    case LOFT_P_VECTOR:
    case LOFT_P_KEYED:
        /* An absent `vector<T>?` a parse hands out is the absent collection (loft#917). */
        loft_p_u32(cx, rec, nullable && final ? 0xFFFFFFFFu : 0);
        return;
    default: return;
    }
}

static void loft_pw_absent_element(loft_cx *cx, loft_pw *w, uint16_t tp, loft_ref slot);

/* `write_absent_value`: what a slot the text gave no usable value holds — the field's declared
 * default, else its type's absent value for the field's declared nullability. */
static void loft_pw_absent(loft_cx *cx, loft_pw *w, uint16_t tp, uint16_t rec_tp, uint16_t field, loft_ref slot) {
    if (loft_pw_declared(cx, w, rec_tp, field, slot)) return;
    int nullable = loft_p_field_nullable(cx, w, rec_tp, field);
    /* `@FR-D-Json`: a `JsonValue` the text gives no value holds `JNull`, unless it is a field
     * declared `JsonValue?`. */
    if (loft_p_is_json(cx, w, tp) && !(rec_tp != 0xFFFF && field != 0xFFFF && nullable)) {
        *loft_at(cx, loft_store_of(cx, slot), slot.rec, slot.pos) = LOFT_P_JNULL;
        return;
    }
    /* `@FR-D-Enum`: a non-null field of an enum that has no default has no value to take; the
     * parse made none. */
    if (!nullable && !w->unfilled
        && !(cx->uo_reading && field != 0xFFFF && (w->P[rec_tp].fields[field].dkind & LOFT_PD_COMPUTED)) && tp != 0xFFFF && w->P[tp].kind == LOFT_P_ENUM && w->P[tp].strict_enum && !w->P[tp].dflt)
        w->unfilled = w->P[rec_tp].fields[field].name;
    if (field == 0xFFFF) loft_pw_absent_element(cx, w, tp, slot);
    else loft_pw_default(cx, w, tp, nullable, 1, slot);
}

/* `write_absent_at`: a collection field's absent marker goes to the field's own slot. */
static void loft_pw_absent_at(loft_cx *cx, loft_pw *w, uint16_t tp, uint16_t rec_tp, uint16_t field, loft_ref to) {
    loft_ref slot = loft_p_coll(cx, w, tp) ? loft_p_field_ref(cx, w, to, rec_tp, field) : to;
    loft_pw_absent(cx, w, tp, rec_tp, field, slot);
}

/* `@FR-Col-Group`: a member the text named filled field `f`'s whole group, the owner with it. */
static int loft_pw_group_found(const loft_ptype *t, uint16_t f, const uint8_t *found) {
    const loft_pfield *me = &t->fields[f];
    for (uint8_t m = 0; m < me->ngrp; m++)
        for (uint16_t o = 0; o < t->n; o++)
            if (found[o] && t->fields[o].pos == me->grp[m].pos && t->fields[o].ngrp) return 1;
    return 0;
}

/* `owe_whole`: the value of type `tp` at `to` was given its default as a whole, so the computed
 * ones in it are owed: a record's, those of the variant an enum holds, and of a value held out of
 * line.  A field's own comes after those of the value in it. */
static void loft_pw_owe_whole(loft_cx *cx, const loft_pw *w, uint16_t tp, loft_ref to) {
    if (!cx->uo_reading || tp == 0xFFFF || !w->P[tp].owes) return;
    const loft_ptype *t = &w->P[tp];
    loft_store_t *s = loft_store_of(cx, to);
    if (t->kind == LOFT_P_CHILD) {
        loft_ref child = to;
        child.rec = loft_u32(cx, s, to.rec, to.pos);
        child.pos = 8;
        if (child.rec != 0 && child.rec != 0xFFFFFFFF) loft_pw_owe_whole(cx, w, t->elem, child);
    } else if (t->kind == LOFT_P_ENUM) {
        uint8_t tag = *loft_at(cx, s, to.rec, to.pos);
        if (tag != 0 && tag <= t->n) loft_pw_owe_whole(cx, w, t->vtypes[tag - 1], to);
    } else if (t->kind == LOFT_P_RECORD) {
        for (uint16_t f = 0; f < t->n; f++) {
            loft_ref at = to;
            at.pos += t->fields[f].pos;
            loft_pw_owe_whole(cx, w, t->fields[f].content, at);
            if (t->fields[f].dkind & LOFT_PD_COMPUTED) loft_uo_push(cx, to, loft_uo_key(cx, tp, f), loft_ref_null(cx));
        }
    }
}

/* `owe_absent`: field `field` of the `rec_tp` at `base` was given its absent value. */
static void loft_pw_owe_absent(loft_cx *cx, const loft_pw *w, loft_ref base, uint16_t rec_tp, uint16_t field) {
    if (!cx->uo_reading) return;
    const loft_pfield *f = &w->P[rec_tp].fields[field];
    if (f->dkind & LOFT_PD_COMPUTED) {
        loft_uo_push(cx, base, loft_uo_key(cx, rec_tp, field), loft_ref_null(cx));
        return;
    }
    base.pos += f->pos;
    loft_pw_owe_whole(cx, w, f->content, base);
}

/* `owe_absent_at`: `owe_absent` for the value `loft_pw_absent_at` wrote.  A collection field
 * arrives with the record itself, any other with its own slot. */
static void loft_pw_owe_absent_at(loft_cx *cx, const loft_pw *w, uint16_t tp, uint16_t rec_tp, uint16_t field, loft_ref to) {
    if (!cx->uo_reading) return;
    if (field == 0xFFFF || rec_tp == 0xFFFF) {
        loft_pw_owe_whole(cx, w, tp, to);
        return;
    }
    if (w->P[rec_tp].kind != LOFT_P_RECORD || field >= w->P[rec_tp].n) return;
    if (!loft_p_coll(cx, w, tp)) to.pos -= w->P[rec_tp].fields[field].pos;
    loft_pw_owe_absent(cx, w, to, rec_tp, field);
}

/* What each member of a record under way owes, for a name the text writes twice: the last one
 * stands (`owed_member`). */
typedef struct { uint16_t field; size_t from, to; } loft_uspan;
typedef struct { loft_uspan *e; size_t n, cap; } loft_uspans;

static void loft_uo_member(loft_cx *cx, loft_uspans *by, uint16_t field, size_t mark) {
    if (!cx->uo_reading) return;
    size_t keep = 0;
    for (size_t i = 0; i < by->n; i++) {
        if (by->e[i].field != field) { by->e[keep++] = by->e[i]; continue; }
        for (size_t k = by->e[i].from; k < by->e[i].to; k++) cx->uo[k].key = LOFT_UO_DROPPED;
    }
    by->n = keep;
    if (cx->uo_n <= mark) return;
    if (by->n == by->cap) {
        by->cap = by->cap ? by->cap * 2 : 4;
        by->e = (loft_uspan *) realloc(by->e, by->cap * sizeof *by->e);
        if (!by->e) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    by->e[by->n++] = (loft_uspan) { field, mark, cx->uo_n };
}

/* `write_absent_fields`: every field of `tp` at `base` no member named (`found`, one flag per
 * field, or none at all).  `last`: no member is read after this, so a default the program computes
 * is owed. */
static void loft_pw_absent_fields(loft_cx *cx, loft_pw *w, uint16_t tp, loft_ref base, const uint8_t *found, int last) {
    const loft_ptype *t = &w->P[tp];
    for (uint16_t f = 0; f < t->n; f++) {
        if (t->fields[f].skip || (found && (found[f] || loft_pw_group_found(t, f, found)))) continue;
        loft_ref slot = base;
        slot.pos += t->fields[f].pos;
        loft_pw_absent(cx, w, t->fields[f].content, tp, f, slot);
        if (last) loft_pw_owe_absent(cx, w, base, tp, f);
    }
}

static int loft_pw_unfilled_record(loft_cx *cx, const loft_pw *w, uint16_t rec_tp, uint16_t field) {
    return field != 0xFFFF && loft_p_field_nullable(cx, w, rec_tp, field);
}

/* `record_new` / `record_finish` on a plain vector: the slot of one more element, and the
 * element counted. */
/* `record_new`: an element of the collection at field `field` of the `rec_tp` at `to` — a
 * vector's appended slot, a sorted's staged one past its end, a hash's entry, an index's or a
 * tree's record of its own. */
static loft_ref loft_pw_new(loft_cx *cx, loft_pw *w, loft_ref to, uint16_t rec_tp, uint16_t field) {
    uint16_t coll = field == 0xFFFF ? rec_tp : w->P[rec_tp].fields[field].content;
    const loft_ptype *c = &w->P[coll];
    loft_ref d = loft_p_field_ref(cx, w, to, rec_tp, field);
    uint32_t size = w->P[c->elem].size;
    if (c->kind != LOFT_P_KEYED) return loft_vec_append(cx, d, size);
    if (c->keyed == LOFT_KEYED_SORTED) return loft_sorted_new(cx, d, size);
    if (c->keyed == LOFT_KEYED_HASH) return loft_hash_entry(cx, d, size, c->linked);
    return loft_entry_new(cx, d, size);
}

/* `record_finish`: element `rec` filed — a vector's length taken, a keyed collection's record
 * put under its key (`@FR-Col-Insert`: an equal key's element is replaced and released). */
static void loft_pw_finish(loft_cx *cx, loft_pw *w, loft_ref to, uint16_t rec_tp, uint16_t field, loft_ref rec) {
    uint16_t coll = field == 0xFFFF ? rec_tp : w->P[rec_tp].fields[field].content;
    const loft_ptype *c = &w->P[coll];
    loft_ref d = loft_p_field_ref(cx, w, to, rec_tp, field);
    const loft_tdesc *T = loft_parse_types(cx);
    /* A member of a linked group: the record enters every member (`link_siblings`). */
    if (field != 0xFFFF && rec_tp != 0xFFFF && w->P[rec_tp].kind == LOFT_P_RECORD
        && w->P[rec_tp].fields[field].ngrp) {
        const loft_pfield *g = &w->P[rec_tp].fields[field];
        if (c->kind != LOFT_P_KEYED) loft_vec_finish(cx, d);
        loft_group_finish(cx, T, g->gelem, g->gheld, g->gnull, to, rec, g->grp, g->ngrp);
        return;
    }
    if (c->kind != LOFT_P_KEYED) {
        loft_vec_finish(cx, d);
        return;
    }
    switch (c->keyed) {
    case LOFT_KEYED_SORTED: loft_sorted_finish(cx, d, w->P[c->elem].size, c->keys, c->nk); break;
    case LOFT_KEYED_HASH: (void) loft_hash_insert(cx, T, c->elem, d, rec, c->keys, c->nk, 0); break;
    case LOFT_KEYED_INDEX: (void) loft_ix_insert(cx, T, c->elem, d, rec, c->keys, c->nk, 0); break;
    case LOFT_KEYED_ORDERED: (void) loft_ordered_insert(cx, T, c->elem, d, rec, c->keys, c->nk, 0); break;
    case LOFT_P_ARRAY: loft_array_append(cx, d, rec); break;
    default:
        (void) loft_rx_insert_record(cx, T, c->elem, d, rec, c->keys, c->nk, c->keyed == LOFT_KEYED_TRIE, 0);
        break;
    }
}

/* `Parsed::as_whole` (@FR-N-Json): a number within 0.000001 of a whole one is that whole
 * number; a fraction, and one outside `integer`, is none. */
static int loft_jv_whole(loft_cx *cx, const loft_jv *v, int64_t *out) {
    if (v->kind == LOFT_JV_INT) { *out = v->i; return v->i != INT64_MIN; }
    if (v->kind != LOFT_JV_NUMBER) return 0;
    double whole = round(v->n);
    if (!(fabs(v->n - whole) <= 0.000001) || !(fabs(whole) < 9223372036854775808.0)) return 0;
    *out = (int64_t) whole;
    return 1;
}

/* `Parsed::as_f64`. */
static int loft_jv_f64(loft_cx *cx, const loft_jv *v, double *out) {
    if (v->kind == LOFT_JV_NUMBER) { *out = v->n; return 1; }
    if (v->kind == LOFT_JV_INT) { *out = (double) v->i; return 1; }
    return 0;
}

/* The code point a valid UTF-8 text holds at `*k`, `*k` moved past it. */
static uint32_t loft_utf8_next(loft_cx *cx, const uint8_t *s, size_t len, size_t *k) {
    uint32_t c = s[*k];
    size_t n = c < 0x80 ? 1 : c < 0xE0 ? 2 : c < 0xF0 ? 3 : 4;
    if (*k + n > len) n = len - *k;
    if (n > 1) c &= 0xFFu >> (n + 1);
    for (size_t i = 1; i < n; i++) c = (c << 6) | (s[*k + i] & 0x3Fu);
    *k += n;
    return c;
}

#define LOFT_PW_MISFIT(errs, at) (loft_werrs_push(cx, (errs), (at)), 0)

/* `walk_primitive_into`. */
static int loft_pw_primitive(loft_cx *cx, const loft_pw *w, const loft_jv *v, uint16_t kind, loft_ref to, size_t at, loft_werrs *errs) {
    int64_t n;
    double x;
    switch (kind) {
    case LOFT_P_INT:
    case LOFT_P_LONG:
        if (!loft_jv_whole(cx, v, &n)) return LOFT_PW_MISFIT(errs, at);
        if (n != INT64_MIN && w->slot.field && w->slot.field->ranged && (n < w->slot.field->low || n > w->slot.field->high))
            return LOFT_PW_MISFIT(errs, at);
        loft_p_bytes(cx, to, &n, 8);
        return 1;
    case LOFT_P_CHAR: {
        uint32_t cp;
        if (v->kind == LOFT_JV_STR) {
            /* One character, as `to_json` writes it. */
            const uint8_t *s = (const uint8_t *) v->s.p;
            size_t len = v->s.len, k = 0;
            if (!len) return LOFT_PW_MISFIT(errs, at);
            cp = loft_utf8_next(cx, s, len, &k);
            if (k != len) return LOFT_PW_MISFIT(errs, at);
        } else {
            if (!loft_jv_whole(cx, v, &n) || n < 0 || n > 0xFFFFFFFFll) return LOFT_PW_MISFIT(errs, at);
            cp = (uint32_t) n;
        }
        /* Code 0 is the null of a `character`, and not every number is a code. */
        if (cp == 0 || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) return LOFT_PW_MISFIT(errs, at);
        loft_p_bytes(cx, to, &cp, 4);
        return 1;
    }
    case LOFT_P_SINGLE: {
        if (!loft_jv_f64(cx, v, &x)) return LOFT_PW_MISFIT(errs, at);
        float f = (float) x;
        loft_p_bytes(cx, to, &f, 4);
        return 1;
    }
    case LOFT_P_FLOAT:
        if (!loft_jv_f64(cx, v, &x)) return LOFT_PW_MISFIT(errs, at);
        loft_p_bytes(cx, to, &x, 8);
        return 1;
    case LOFT_P_BOOL:
        if (v->kind != LOFT_JV_BOOL) return LOFT_PW_MISFIT(errs, at);
        *loft_at(cx, loft_store_of(cx, to), to.rec, to.pos) = (uint8_t) (v->b != 0);
        return 1;
    case LOFT_P_TEXT:
        if (v->kind != LOFT_JV_STR) return LOFT_PW_MISFIT(errs, at);
        loft_set_text(cx, to, 0, loft_view(cx, &v->s));
        return 1;
    default: return LOFT_PW_MISFIT(errs, at);
    }
}

/* `write_narrow_value`: `n` through the slot's encoding (a value out of range takes the
 * type's default, as the setters do); the wide null is every width's null (`@FR-L-Null`). */
/* A number outside 32 bits fits none of these widths (loft#984: it stores the type's default),
 * so it reaches a narrow setter as a value outside that setter's range, never as its low 32 bits
 * (loft#2373) — the interpreter's `Stores::write_narrow_value`. */
static int64_t loft_pw_out_of(loft_cx *cx, int32_t from, int64_t span) {
    return (int64_t) from + span + 1 <= INT32_MAX ? (int64_t) from + span + 1 : (int64_t) from - 1;
}
/* `Stores::narrow_fits`: whether `n` fits the narrow encoding of `t`.  A value read from a
 * document has no author to name its fallback (`@FR-L-Narrow-Spare`), so a walker reads one that
 * does not fit as a misfit, as it reads a string in that field.  The wide null fits every width. */
static int loft_pw_fits(loft_cx *cx, const loft_ptype *t, loft_word n) {
    if (n == INT64_MIN) return 1;
    int narrow = n > INT32_MIN && n <= INT32_MAX;
    switch (t->kind) {
    /* The nullable byte spends its top code on null. */
    case LOFT_P_BYTE: return narrow && n >= t->min && n <= (loft_word) t->min + (t->nullable ? 254 : 255);
    case LOFT_P_SHORT: return narrow && n >= t->min && n <= (loft_word) t->min + 65534;
    case LOFT_P_SHORTRAW: return narrow && n >= t->min && n <= (loft_word) t->min + 65535;
    case LOFT_P_NINT: return narrow && n >= t->min;
    default: return n >= t->min && n <= (loft_word) 0xFFFFFFFFu && !(t->nullable && n == (loft_word) 0xFFFFFFFFu);
    }
}
static void loft_pw_narrow(loft_cx *cx, const loft_ptype *t, int64_t n, loft_ref to) {
    int wide = n != INT64_MIN && (n < INT32_MIN || n > INT32_MAX);
    int32_t v = n == INT64_MIN ? INT32_MIN : (int32_t) (uint32_t) (uint64_t) n;
    /* A nullable narrow field answers a misfit with its null (loft#984), as `as u8?` does. */
    int64_t span = t->kind == LOFT_P_BYTE ? 255 : t->kind == LOFT_P_SHORT ? 65534 : 65535;
    if (t->nullable && v != INT32_MIN && (t->kind == LOFT_P_BYTE || t->kind == LOFT_P_SHORT || t->kind == LOFT_P_SHORTRAW)
        && (wide || (int64_t) v < t->min || (int64_t) v > (int64_t) t->min + span))
        v = INT32_MIN;
    switch (t->kind) {
    /* The byte encoding reads its null as the 32-bit `INT32_MIN` (`loft_byte_raw`, which takes
     * the low 32 bits of `LOFT_NULL` as 0, a live value). */
    case LOFT_P_BYTE: loft_set_byte_v(cx, to, 0, t->min, v == INT32_MIN ? (int64_t) INT32_MIN : wide ? loft_pw_out_of(cx, t->min, 255) : v); break;
    case LOFT_P_SHORT: loft_set_short(cx, to, 0, t->min, v == INT32_MIN ? LOFT_NULL : wide ? loft_pw_out_of(cx, t->min, 65534) : v); break;
    case LOFT_P_SHORTRAW: loft_set_short_raw(cx, to, 0, t->min, v == INT32_MIN ? LOFT_NULL : wide ? loft_pw_out_of(cx, t->min, 65535) : v); break;
    case LOFT_P_NINT:
        if (wide) v = t->nullable ? INT32_MIN : t->min;
        loft_p_bytes(cx, to, &v, 4);
        break;
    default: {
        /* The nullable encoding spends 0xFFFFFFFF on absence, so there it does not fit either;
         * a non-null `u32` holds it. */
        int misfit = n != INT64_MIN && (n < 0 || n > (int64_t) 0xFFFFFFFFu);
        int absent = n == INT64_MIN || (t->nullable && (misfit || n == (int64_t) 0xFFFFFFFFu));
        loft_p_u32(cx, to, absent ? 0xFFFFFFFFu : misfit ? (uint32_t) t->min : (uint32_t) (uint64_t) n);
        break;
    }
    }
}

/* `Stores::number_fits`: whether the type of the slot `n` is read into has that number. */
static int loft_pw_number_fits(loft_cx *cx, const loft_pw *w, const loft_ptype *t, loft_word n) {
    const loft_pfield *f = w->slot.field;
    if (n != INT64_MIN && f && f->ranged && (n < f->low || n > f->high)) return 0;
    return t->kind == LOFT_P_INT || t->kind == LOFT_P_LONG || loft_pw_fits(cx, t, n);
}

/* `write_element_without_value`: null where the element may be, else its default, within the
 * range of the field `f` that holds the list. */
static void loft_pw_element(loft_cx *cx, loft_pw *w, uint16_t tp, int nullable, const loft_pfield *f, loft_ref slot) {
    loft_pw_default(cx, w, tp, nullable, 1, slot);
    if (tp == 0xFFFF || !f || !f->ranged || f->absent == INT64_MIN) return;
    switch (w->P[tp].kind) {
    case LOFT_P_INT: case LOFT_P_LONG:
        loft_p_bytes(cx, slot, &f->absent, 8);
        break;
    case LOFT_P_BYTE: case LOFT_P_SHORT: case LOFT_P_SHORTRAW: case LOFT_P_NINT: case LOFT_P_NINTRAW:
        loft_pw_narrow(cx, &w->P[tp], f->absent, slot);
        break;
    default: break;
    }
}

/* `write_absent_element`: a list's element without a value, null where the list says its elements
 * may be, else the default, within the declared range of the numbers. */
static void loft_pw_absent_element(loft_cx *cx, loft_pw *w, uint16_t tp, loft_ref slot) {
    loft_pw_element(cx, w, tp, loft_pw_may_be_null(w), w->slot.field, slot);
}

/* `holds_entries`: does an entry of the collection of type `coll` lie in the collection's own
 * record? */
static int loft_pw_holds(const loft_pw *w, uint16_t coll) {
    const loft_ptype *c = &w->P[coll];
    return c->kind != LOFT_P_KEYED || c->keyed == LOFT_KEYED_SORTED || (c->keyed == LOFT_KEYED_HASH && !c->linked);
}

/* `new_entry`: the record the next entry is read into, one of its own when `staged` — the entry
 * may need a computed field for its key, and moves when the collection grows. */
static loft_ref loft_pw_entry(loft_cx *cx, loft_pw *w, int staged, loft_ref to, uint16_t rec_tp, uint16_t field) {
    uint16_t coll = field == 0xFFFF ? rec_tp : w->P[rec_tp].fields[field].content;
    if (!staged || !loft_pw_holds(w, coll)) return loft_pw_new(cx, w, to, rec_tp, field);
    uint32_t nr = loft_claim(cx, loft_store_of(cx, to), 1 + (w->P[w->P[coll].elem].size + 7u) / 8u);
    loft_zero_fill(cx, loft_store_of(cx, to), nr);
    return (loft_ref) { to.store_nr, nr, 8, 0 };
}

/* `finish_entry`: the entry filed, or put off to the drain when `staged`. */
static void loft_pw_entry_end(loft_cx *cx, loft_pw *w, int staged, loft_ref to, uint16_t rec_tp, uint16_t field, loft_ref rec) {
    if (staged) loft_uo_push(cx, rec, loft_uo_file_key(cx, rec_tp, field), to);
    else loft_pw_finish(cx, w, to, rec_tp, field, rec);
}

/* `file_owed`: a staged entry into the collection its key names, in the record `to`. */
static void loft_uo_file(loft_cx *cx, loft_ref rec, int64_t key, loft_ref to) {
    int64_t of = -2 - key;
    uint16_t rec_tp = (uint16_t) (of >> 16), field = (uint16_t) (of & 0xFFFF);
    loft_pw w;
    memset(&w, 0, sizeof w);
    w.P = cx->uo_read->tab;
    uint16_t coll = field == 0xFFFF ? rec_tp : w.P[rec_tp].fields[field].content;
    if (!loft_pw_holds(&w, coll)) {
        loft_pw_finish(cx, &w, to, rec_tp, field, rec);
        return;
    }
    loft_ref entry = loft_pw_new(cx, &w, to, rec_tp, field);
    loft_store_t *s = loft_store_of(cx, to);
    memcpy(loft_at(cx, s, entry.rec, entry.pos), loft_at(cx, s, rec.rec, rec.pos), w.P[w.P[coll].elem].size);
    loft_pw_finish(cx, &w, to, rec_tp, field, entry);
    loft_st_delete(cx, loft_store_of(cx, to), rec.rec);
}

/* One member or element of a tree walked one level deeper: `@FR-F-Render-Child` — past a segment
 * the walk goes on over a fresh stack (`loft_deep_call`). */
typedef struct {
    loft_cx *cx;
    loft_pw *w;
    const loft_jv *v;
    uint16_t tp, rec_tp, field;
    loft_ref to;
    size_t at;
    loft_werrs *errs;
    int ok;
} loft_pw_nest;
static void loft_pw_nest_run(void *a) {
    loft_pw_nest *n = (loft_pw_nest *) a;
    n->cx->deep_level++;
    n->ok = loft_pw_walk(n->cx, n->w, n->v, n->tp, n->rec_tp, n->field, n->to, n->at, n->errs);
    n->cx->deep_level--;
}
static int loft_pw_nested(loft_cx *cx, loft_pw *w, const loft_jv *v, uint16_t tp, uint16_t rec_tp, uint16_t field, loft_ref to,
                          size_t at, loft_werrs *errs) {
    if (!v->nkids) return loft_pw_walk(cx, w, v, tp, rec_tp, field, to, at, errs);
    loft_pw_nest n = { cx, w, v, tp, rec_tp, field, to, at, errs, 0 };
    if (!loft_deep_turn(cx)) loft_pw_nest_run(&n);
    else if (!loft_deep_call(loft_pw_nest_run, &n)) {
        fputs("loft: out of memory: no stack to read a document nested this deep\n", stderr);
        abort();
    }
    return n.ok;
}

/* `walk_parsed_struct`: an object's members into the record of `tp` at `to`. */
static int loft_pw_struct(loft_cx *cx, loft_pw *w, const loft_jv *v, uint16_t tp, loft_ref to, size_t at, loft_werrs *errs) {
    if (v->kind != LOFT_JV_OBJECT) return LOFT_PW_MISFIT(errs, at);
    const loft_ptype *t = &w->P[tp];
    uint32_t fld = to.rec == 0 ? 0 : to.pos;
    uint32_t rec = to.rec == 0 ? loft_claim(cx, loft_store_of(cx, to), (t->size + 7u) / 8u) : to.rec;
    uint8_t *found = (uint8_t *) calloc(t->n ? t->n : 1, 1);
    if (!found) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_uspans by = { 0, 0, 0 };
    for (size_t m = 0; m < v->nkids; m++) {
        const loft_text *name = &v->keys[m];
        for (uint16_t f = 0; f < t->n; f++) {
            const loft_pfield *fd = &t->fields[f];
            if (strlen(fd->name) != name->len || memcmp(fd->name, name->p, name->len) != 0) continue;
            loft_ref target = to;
            if (!loft_p_coll(cx, w, fd->content)) {
                target.rec = rec;
                target.pos = fld + fd->pos;
            }
            size_t seen = errs->n, owed = cx->uo_n;
            loft_pslot around = w->slot;
            w->slot = (loft_pslot) { fd, 0, 0 };
            loft_pw_nested(cx, w, &v->kids[m], fd->content, tp, f, target, v->key_offs[m], errs);
            w->slot = around;
            /* The member itself did not fit when an error's path is still empty: it is absent. */
            found[f] = 1;
            for (size_t k = seen; k < errs->n; k++) {
                if (errs->e[k].n == 0) found[f] = 0;
                loft_werr_front(cx, &errs->e[k], name->p, name->len);
            }
            if (!found[f] && cx->uo_reading) cx->uo_n = owed;
            loft_uo_member(cx, &by, f, owed);
            break;
        }
    }
    loft_ref base = to;
    base.rec = rec;
    base.pos = fld;
    loft_pw_absent_fields(cx, w, tp, base, found, 1);
    free(by.e);
    free(found);
    return 1;
}

/* `is_strict_enum_field`: a field of an enum that may not be null and declares no value, so that
 * a `null` the text writes for it does not fit (`@FR-N-Cast?`). */
static int loft_pw_strict_enum_field(const loft_pw *w, uint16_t tp, uint16_t rec_tp, uint16_t field) {
    if (rec_tp == 0xFFFF || field == 0xFFFF || w->P[rec_tp].kind != LOFT_P_RECORD || field >= w->P[rec_tp].n) return 0;
    const loft_pfield *f = &w->P[rec_tp].fields[field];
    if (f->nullable || LOFT_PD_KIND(f->dkind)) return 0;
    if (w->P[tp].kind == LOFT_P_CHILD) tp = w->P[tp].elem;
    return tp != 0xFFFF && w->P[tp].kind == LOFT_P_ENUM && w->P[tp].strict_enum;
}

/* The value of the variant of enum `t` a text names, qualified (`Enum.Variant`, matched on its
 * last segment) or not, with its record type in `rec`; 0 for a name the enum does not have. */
static uint8_t loft_p_variant(loft_cx *cx, const loft_ptype *t, const char *name, size_t len, uint16_t *rec) {
    (void) cx;
    *rec = 0xFFFF;
    for (size_t i = len; i > 0; i--)
        if (name[i - 1] == '.') { name += i; len -= i; break; }
    for (uint16_t k = 0; k < t->n; k++)
        if (strlen(t->vnames[k + 1]) == len && memcmp(t->vnames[k + 1], name, len) == 0) {
            *rec = t->vtypes[k];
            return (uint8_t) (k + 1);
        }
    return 0;
}

/* `to_exact_json`: `v` as a text that reads back as the same tree, a whole double as `3.0`. */
static void loft_jv_exact(loft_cx *cx, loft_text *out, const loft_jv *v) {
    switch (v->kind) {
    case LOFT_JV_BOOL: loft_push_cstr(cx, out, v->b ? "true" : "false"); return;
    case LOFT_JV_INT: loft_push_i64(cx, out, v->i); return;
    case LOFT_JV_NUMBER: {
        if (v->s.len) { loft_text_append(cx, out, loft_view(cx, &v->s)); return; }
        if (!isfinite(v->n)) { loft_push_cstr(cx, out, "null"); return; }
        size_t from = out->len;
        loft_push_shortest(cx, out, v->n, 0);
        for (size_t k = from; k < out->len; k++)
            if (out->p[k] == '.' || out->p[k] == 'e') return;
        loft_push_cstr(cx, out, ".0");
        return;
    }
    case LOFT_JV_STR: case LOFT_JV_IDENT: loft_push_json(cx, out, loft_view(cx, &v->s)); return;
    case LOFT_JV_ARRAY: case LOFT_JV_OBJECT: {
        int obj = v->kind == LOFT_JV_OBJECT;
        loft_push_char(cx, out, obj ? '{' : '[');
        for (size_t k = 0; k < v->nkids; k++) {
            if (k) loft_push_char(cx, out, ',');
            if (obj) {
                loft_push_json(cx, out, loft_view(cx, &v->keys[k]));
                loft_push_char(cx, out, ':');
            }
            loft_jv_exact(cx, out, &v->kids[k]);
        }
        loft_push_char(cx, out, obj ? '}' : ']');
        return;
    }
    default: loft_push_cstr(cx, out, "null"); return;
    }
}

/* `read_function`: the slot `to` of a function value takes the function the text names in full.
 * Nothing else is one: the error says what the text should name. */
static int loft_pw_function(loft_cx *cx, const loft_jv *v, uint16_t tp, const char *type, loft_ref to, size_t at, loft_werrs *errs) {
    if (v->kind == LOFT_JV_STR)
        for (const loft_fnname *f = loft_parse_types(cx)[tp].fns; f->name; f++)
            if (strlen(f->name) == v->s.len && memcmp(f->name, v->s.p, v->s.len) == 0) {
                loft_p_u32(cx, to, f->nr);
                return 1;
            }
    loft_text *why = &loft_werrs_push(cx, errs, at)->why;
    int64_t n;
    loft_jv_exact(cx, why, v);
    if (loft_jv_whole(cx, v, &n)) {
        loft_push_cstr(cx, why, " is not the name of a function. Write this text again with this loft, or put the function's name there.");
    } else {
        /* The type as the program writes it (`Type::function_type`). */
        loft_push_cstr(cx, why, " is not the name of a function of type `");
        loft_push(cx, why, type, strcspn(type, "#"));
        loft_push_cstr(cx, why, "`.");
    }
    return 0;
}

/* `walk_parsed_into`: tree `v` into the `tp` at `to`; each misfit in `errs`, and 0 when `v` itself
 * does not fit. */
static int loft_pw_walk(loft_cx *cx, loft_pw *w, const loft_jv *v, uint16_t tp, uint16_t rec_tp, uint16_t field, loft_ref to,
                        size_t at, loft_werrs *errs) {
    if (v->kind == LOFT_JV_NULL) {
        int misfit = w->checked && loft_pw_strict_enum_field(w, tp, rec_tp, field);
        loft_pw_absent_at(cx, w, tp, rec_tp, field, to);
        loft_pw_owe_absent_at(cx, w, tp, rec_tp, field, to);
        return misfit ? LOFT_PW_MISFIT(errs, at) : 1;
    }
#ifdef LOFT_JV_SIZE
    /* `@FR-D-Json`: a `JsonValue` holds whatever JSON stands there; a tag of its own names the
     * variant, as for any enum. */
    if (loft_p_is_json(cx, w, tp) && v->kind != LOFT_JV_IDENT && v->kind != LOFT_JV_CTOR) {
        loft_jv_into(cx, to, v);
        return 1;
    }
#endif
    const loft_ptype *t = &w->P[tp];
    int64_t n;
    switch (t->kind) {
    case LOFT_P_INT: case LOFT_P_LONG: case LOFT_P_SINGLE: case LOFT_P_FLOAT:
    case LOFT_P_BOOL: case LOFT_P_TEXT: case LOFT_P_CHAR:
        return loft_pw_primitive(cx, w, v, t->kind, to, at, errs);
    case LOFT_P_VECTOR:
    case LOFT_P_KEYED: {
        if (v->kind != LOFT_JV_ARRAY) return LOFT_PW_MISFIT(errs, at);
        loft_p_u32(cx, loft_p_field_ref(cx, w, to, rec_tp, field), 0);
        loft_pslot list = w->slot;
        int staged = cx->uo_reading && w->P[t->elem].owes;
        for (size_t i = 0; i < v->nkids; i++) {
            loft_ref res = loft_pw_entry(cx, w, staged, to, rec_tp, field);
            size_t owed = cx->uo_n;
            w->slot = loft_pw_elem_slot(list);
            size_t seen = errs->n;
            loft_pw_nested(cx, w, &v->kids[i], t->elem, t->elem, 0xFFFF, res, at, errs);
            int misfit = 0;
            for (size_t k = seen; k < errs->n; k++) {
                if (errs->e[k].n == 0) misfit = 1;
                loft_werr_index(cx, &errs->e[k], i);
            }
            w->slot = loft_pw_elem_slot(list);
            if (misfit) {
                loft_pw_absent_element(cx, w, t->elem, res);
                if (cx->uo_reading) cx->uo_n = owed;
                loft_pw_owe_whole(cx, w, t->elem, res);
            }
            loft_pw_entry_end(cx, w, staged, to, rec_tp, field, res);
        }
        w->slot = list;
        return 1;
    }
    case LOFT_P_CHILD: {
        /* `@FR-L-OutOfLine` (walk_parsed_into's ChildRec arm): the value read into a fresh
         * child record of the host's store, through the content's own walk. */
        if (t->elem == 0xFFFF) return LOFT_PW_MISFIT(errs, at);
        const loft_tdesc *T = loft_parse_types(cx);
        uint32_t old = loft_u32(cx, loft_store_of(cx, to), to.rec, to.pos);
        if (old != 0) {
            loft_ref o = { to.store_nr, old, 8, 0 };
            loft_remove_claims(cx, T, t->elem, o);
            loft_st_delete(cx, loft_store_of(cx, to), old);
        }
        uint32_t nr = loft_claim(cx, loft_store_of(cx, to), 1 + (w->P[t->elem].size + 7u) / 8u);
        loft_ref ch = { to.store_nr, nr, 8, 0 };
        loft_set_u32(cx, loft_store_of(cx, to), to.rec, to.pos, nr);
        loft_pw_default(cx, w, t->elem, 0, 0, ch);
        return loft_pw_walk(cx, w, v, t->elem, 0xFFFF, 0xFFFF, ch, at, errs);
    }
    case LOFT_P_RECORD: {
        /* A `Type{…}` reads as its body: the schema fixes the type. */
        const loft_jv *body = v->kind == LOFT_JV_CTOR ? &v->kids[0] : v;
        if (body->kind == LOFT_JV_OBJECT && loft_pw_unfilled_record(cx, w, rec_tp, field))
            loft_pw_absent_fields(cx, w, tp, to, 0, 0);
        return loft_pw_struct(cx, w, body, tp, to, at, errs);
    }
    case LOFT_P_ENUM: {
        /* @PLN25 E2: a `vector<S?>` element reads a present object as the `Some` variant, the
         * object S's fields in its `payload`. */
        if (t->some && (v->kind == LOFT_JV_OBJECT || v->kind == LOFT_JV_CTOR)) {
            *loft_at(cx, loft_store_of(cx, to), to.rec, to.pos) = t->some;
            loft_ref payload_to = to;
            payload_to.pos += t->payload_pos;
            return loft_pw_walk(cx, w, v, t->payload_tp, rec_tp, field, payload_to, at, errs);
        }
        const char *name;
        size_t len;
        const loft_jv *payload = 0;
        if (v->kind == LOFT_JV_STR || v->kind == LOFT_JV_IDENT) {
            name = v->s.p ? v->s.p : "";
            len = v->s.len;
        } else if (v->kind == LOFT_JV_CTOR) {
            name = v->s.p ? v->s.p : "";
            len = v->s.len;
            payload = &v->kids[0];
        } else if (v->kind == LOFT_JV_OBJECT && v->nkids == 1) {
            name = v->keys[0].p ? v->keys[0].p : "";
            len = v->keys[0].len;
            payload = &v->kids[0];
        } else {
            return LOFT_PW_MISFIT(errs, at);
        }
        if (!payload && len == 4 && memcmp(name, "null", 4) == 0) {
            loft_jv null;
            memset(&null, 0, sizeof null);
            null.kind = LOFT_JV_NULL;
            return loft_pw_walk(cx, w, &null, tp, rec_tp, field, to, at, errs);
        }
        uint16_t enum_tp;
        uint8_t val = loft_p_variant(cx, t, name, len, &enum_tp);
        /* A name the enum does not have is a value that does not fit, wherever it stands. */
        if (val == 0) {
            if (field != 0xFFFF && rec_tp != 0xFFFF) loft_pw_absent_at(cx, w, tp, rec_tp, field, to);
            return LOFT_PW_MISFIT(errs, at);
        }
        *loft_at(cx, loft_store_of(cx, to), to.rec, to.pos) = val;
        if (enum_tp != 0xFFFF && w->P[enum_tp].size > 1) {
            loft_pw_absent_fields(cx, w, enum_tp, to, 0, !payload);
            if (payload) return loft_pw_walk(cx, w, payload, enum_tp, rec_tp, field, to, at, errs);
        }
        return 1;
    }
    case LOFT_P_BYTE: case LOFT_P_SHORT: case LOFT_P_SHORTRAW: case LOFT_P_NINT: case LOFT_P_NINTRAW:
        if (!loft_jv_whole(cx, v, &n) || !loft_pw_number_fits(cx, w, t, n)) return LOFT_PW_MISFIT(errs, at);
        loft_pw_narrow(cx, t, n, to);
        return 1;
    case LOFT_P_FN: return loft_pw_function(cx, v, tp, t->name, to, at, errs);
    default: return LOFT_PW_MISFIT(errs, at);
    }
}

/* `JParser::opening`. */
#define LOFT_OPEN_ARRAY 0
#define LOFT_OPEN_OBJECT 1
#define LOFT_OPEN_WORD 2
#define LOFT_OPEN_OTHER 3
/* `@FR-F-Read-Ref` (structures.rs `ReadRefs`) — what one top-level text read of a type that can
 * hold a reference knows: the path it is at, the record each pointer names (first one wins),
 * and every reference field read so far as (its slot, its pointer, the type it names), written
 * once the whole document is read. */
typedef struct loft_rd_place { size_t at, len; loft_ref r; uint16_t tp; } loft_rd_place;
/* The records this read marked as named (`@FR-H-Removed`), so the marks no reference ends up
 * needing are taken back when the read ends. */
typedef struct loft_rd_pend { loft_ref slot; size_t at, len; uint16_t tp; } loft_rd_pend;

static void loft_rd_push_raw(loft_cx *cx, const char *seg, size_t n) {
    if (!cx->rd_on) return;
    if (cx->rd_nmarks == cx->rd_cmarks) {
        cx->rd_cmarks = cx->rd_cmarks ? cx->rd_cmarks * 2 : 32;
        cx->rd_marks = (size_t *) realloc(cx->rd_marks, cx->rd_cmarks * sizeof(size_t));
        if (!cx->rd_marks) abort();
    }
    cx->rd_marks[cx->rd_nmarks++] = cx->rd_path.len;
    loft_push_char(cx, &cx->rd_path, '/');
    for (size_t i = 0; i < n; i++) {
        if (seg[i] == '~') loft_push(cx, &cx->rd_path, "~0", 2);
        else if (seg[i] == '/') loft_push(cx, &cx->rd_path, "~1", 2);
        else loft_push_char(cx, &cx->rd_path, seg[i]);
    }
}

static void loft_rd_push_index(loft_cx *cx, size_t i) {
    if (!cx->rd_on) return;
    char b[24];
    int n = snprintf(b, sizeof b, "%zu", i);
    loft_rd_push_raw(cx, b, (size_t) n);
}

static void loft_rd_pop(loft_cx *cx) {
    if (cx->rd_on && cx->rd_nmarks) cx->rd_path.len = cx->rd_marks[--cx->rd_nmarks];
}

static size_t loft_rd_hash(loft_cx *cx, const char *p, size_t n) {
    uint64_t h = 1469598103934665603ULL;
    for (size_t i = 0; i < n; i++) { h ^= (uint8_t) p[i]; h *= 1099511628211ULL; }
    return (size_t) h;
}

/* The record pointer `p` (without its '#') names, or NULL. */
static const loft_rd_place *loft_rd_find(loft_cx *cx, const char *p, size_t n) {
    if (!cx->rd_ctab) return 0;
    size_t m = cx->rd_ctab - 1;
    for (size_t i = loft_rd_hash(cx, p, n) & m;; i = (i + 1) & m) {
        size_t k = cx->rd_tab[i];
        if (k == 0) return 0;
        const loft_rd_place *e = &cx->rd_at[k - 1];
        if (e->len == n && (n == 0 || memcmp(cx->rd_pool.p + e->at, p, n) == 0)) return e;
    }
}

static int loft_rd_removed(loft_cx *cx, loft_ref r) {
    return r.store_nr < cx->nstores && cx->stores[r.store_nr].live && loft_st_is_removed(cx, &cx->stores[r.store_nr], r.rec);
}

/* `@FR-H-Removed` — a pointer may name this record before the read ends, so it is marked as
 * named now: a removal during the read then keeps its position, no later record takes it, and
 * the pointer finds a removed record instead of a stranger. */
static void loft_rd_mark(loft_cx *cx, loft_ref r) {
    if (r.store_nr >= cx->nstores || !cx->stores[r.store_nr].live) return;
    loft_store_t *s = &cx->stores[r.store_nr];
    if (r.rec < LOFT_ST_PRIMARY || r.rec >= s->size || loft_bits_contains(cx, &s->referenced, r.rec)) return;
    loft_bits_insert(cx, &s->referenced, r.rec);
    if (cx->rd_nmarked == cx->rd_cmarked) {
        cx->rd_cmarked = cx->rd_cmarked ? cx->rd_cmarked * 2 : 64;
        cx->rd_marked = (loft_ref *) realloc(cx->rd_marked, cx->rd_cmarked * sizeof(loft_ref));
        if (!cx->rd_marked) abort();
    }
    cx->rd_marked[cx->rd_nmarked++] = r;
}

/* A record of type `tp` is read here: the path names it.  The first record read at a path
 * keeps it, unless that record has been removed since — a member the document states twice
 * replaces what the first one built — and then the path names the record that took its place
 * (`Stores::read_place`). */
static void loft_rd_record(loft_cx *cx, loft_ref r, uint16_t tp) {
    if (!cx->rd_on) return;
    const char *p = cx->rd_path.len ? cx->rd_path.p : "";
    size_t n = cx->rd_path.len;
    loft_rd_place *had = (loft_rd_place *) loft_rd_find(cx, p, n);
    if (had) {
        if (!loft_rd_removed(cx, had->r)) return;
        had->r = r;
        had->tp = tp;
        loft_rd_mark(cx, r);
        return;
    }
    loft_rd_mark(cx, r);
    if (cx->rd_nat == cx->rd_cat) {
        cx->rd_cat = cx->rd_cat ? cx->rd_cat * 2 : 64;
        cx->rd_at = (loft_rd_place *) realloc(cx->rd_at, cx->rd_cat * sizeof(loft_rd_place));
        if (!cx->rd_at) abort();
    }
    if (2 * (cx->rd_nat + 1) > cx->rd_ctab) {
        size_t c = cx->rd_ctab ? cx->rd_ctab * 2 : 128;
        free(cx->rd_tab);
        cx->rd_tab = (size_t *) calloc(c, sizeof(size_t));
        if (!cx->rd_tab) abort();
        cx->rd_ctab = c;
        for (size_t k = 0; k < cx->rd_nat; k++) {
            const loft_rd_place *e = &cx->rd_at[k];
            size_t i = loft_rd_hash(cx, e->len ? cx->rd_pool.p + e->at : "", e->len) & (c - 1);
            while (cx->rd_tab[i]) i = (i + 1) & (c - 1);
            cx->rd_tab[i] = k + 1;
        }
    }
    loft_rd_place e = { cx->rd_pool.len, n, r, tp };
    if (n) loft_push(cx, &cx->rd_pool, p, n);
    cx->rd_at[cx->rd_nat++] = e;
    size_t i = loft_rd_hash(cx, p, n) & (cx->rd_ctab - 1);
    while (cx->rd_tab[i]) i = (i + 1) & (cx->rd_ctab - 1);
    cx->rd_tab[i] = cx->rd_nat;
}

/* A reference field's pointer, parked until the document is read: `ptr` is the text after '#'. */
static void loft_rd_park(loft_cx *cx, loft_ref slot, const char *ptr, size_t n, uint16_t tp) {
    if (cx->rd_npend == cx->rd_cpend) {
        cx->rd_cpend = cx->rd_cpend ? cx->rd_cpend * 2 : 16;
        cx->rd_pending = (loft_rd_pend *) realloc(cx->rd_pending, cx->rd_cpend * sizeof(loft_rd_pend));
        if (!cx->rd_pending) abort();
    }
    loft_rd_pend e = { slot, cx->rd_pool.len, n, tp };
    if (n) loft_push(cx, &cx->rd_pool, ptr, n);
    cx->rd_pending[cx->rd_npend++] = e;
}

static void loft_rd_start(loft_cx *cx) {
    cx->rd_on = 1;
    cx->rd_path.len = 0;
    cx->rd_nmarks = 0;
    cx->rd_nat = 0;
    cx->rd_nmarked = 0;
    cx->rd_npend = 0;
    cx->rd_pool.len = 0;
    if (cx->rd_ctab) memset(cx->rd_tab, 0, cx->rd_ctab * sizeof(size_t));
}

/* `resolve_read_refs`: every parked reference takes the record its pointer names, or a misfit
 * for a pointer that names no record, a record of another type than the reference's, or one
 * the document itself replaced.  A reference is stored through `loft_set_dbref`, as every
 * other one is, so its record is marked as named. */
static void loft_rd_resolve(loft_cx *cx, loft_werrs *errs) {
    for (size_t k = 0; k < cx->rd_npend; k++) {
        const loft_rd_pend *e = &cx->rd_pending[k];
        const char *ptr = e->len ? cx->rd_pool.p + e->at : "";
        const loft_rd_place *t = 0;
        if (e->len >= 1 && ptr[0] == '#') t = loft_rd_find(cx, ptr + 1, e->len - 1);
        const char *why = 0;
        if (!t) why = "\" names no record of the document";
        else if (t->tp != e->tp) why = "\" names a record of another type";
        else if (loft_rd_removed(cx, t->r)) why = "\" names a record the document replaced";
        if (!why) {
            loft_set_dbref(cx, e->slot, 0, t->r);
            /* Named now: taken out of the marks this read gives back below. */
            for (size_t i = 0; i < cx->rd_nmarked; i++) {
                if (cx->rd_marked[i].store_nr == t->r.store_nr && cx->rd_marked[i].rec == t->r.rec) cx->rd_marked[i].rec = 0;
            }
        } else {
            loft_werr *we = loft_werrs_push(cx, errs, 0);
            loft_text m = { 0, 0, 0 };
            loft_push_cstr(cx, &m, "$ref \"");
            if (e->len) loft_push(cx, &m, ptr, e->len);
            loft_push_cstr(cx, &m, why);
            loft_werr_front(cx, we, m.p, m.len);
            loft_text_free(cx, &m);
        }
    }
    /* A record no reference came to name gives its mark back: it is removed as any other
     * record is.  One removed during the read keeps its position. */
    for (size_t i = 0; i < cx->rd_nmarked; i++) {
        loft_ref r = cx->rd_marked[i];
        if (r.rec != 0 && r.store_nr < cx->nstores && cx->stores[r.store_nr].live && !loft_rd_removed(cx, r))
            loft_bits_remove(cx, &cx->stores[r.store_nr].referenced, r.rec);
    }
    cx->rd_nmarked = 0;
    cx->rd_on = 0;
}

static int loft_jp_opening(loft_cx *cx, const loft_jp *p) {
    if (loft_jp_is(cx, p, '[')) return LOFT_OPEN_ARRAY;
    if (loft_jp_at_object(cx, p)) return LOFT_OPEN_OBJECT;
    if (p->pk.kind == LOFT_JT_IDENT && p->lenient) return LOFT_OPEN_WORD;
    return LOFT_OPEN_OTHER;
}

static int loft_pr_into(loft_cx *cx, loft_pw *w, loft_jp *p, loft_werrs *errs, size_t value_at, uint16_t tp, uint16_t rec_tp,
                        uint16_t field, loft_ref to, size_t at, loft_jfault *f);

/* `@FR-F-Read-Ref` (`read_reference_field`) — a reference field's member `{"$ref": "#/…"}` is
 * parked until the whole document is read (its target may come later), the slot holding null
 * meanwhile; any other object is a misfit of the field.  0 leaves a member that is no object
 * (a `null`) to the ordinary read. */
static int loft_rd_reference_field(loft_cx *cx, loft_jp *p, loft_werrs *errs, const loft_pfield *fd, loft_ref slot,
                                   size_t value_at, size_t key_at, int *ok, loft_jfault *f) {
    *ok = 1;
    if (loft_jp_opening(cx, p) != LOFT_OPEN_OBJECT) return 0;
    loft_jv v;
    memset(&v, 0, sizeof v);
    if (!loft_jp_value(cx, p, value_at, &v, f)) { loft_jv_free(cx, &v); *ok = 0; return 1; }
    uint32_t nul[3] = { 0xFFFFu, 0, 0 };
    memcpy(loft_at(cx, loft_store_of(cx, slot), slot.rec, slot.pos), nul, 12);
    const char *ptr = 0;
    size_t plen = 0;
    if (v.kind == LOFT_JV_OBJECT && v.nkids == 1 && v.keys[0].len == 4 && memcmp(v.keys[0].p, "$ref", 4) == 0
        && v.kids[0].kind == LOFT_JV_STR) {
        ptr = v.kids[0].s.p ? v.kids[0].s.p : "";
        plen = v.kids[0].s.len;
    }
    if (ptr) {
        loft_rd_park(cx, slot, ptr, plen, fd->target);
    } else {
        loft_werr *we = loft_werrs_push(cx, errs, key_at);
        loft_werr_front(cx, we, fd->name, strlen(fd->name));
    }
    loft_jv_free(cx, &v);
    return 1;
}

/* `read_refs_list`: a top-level `$refs` list — each entry the target of the pointers naming
 * `#/$refs/i`, built as a fresh record of the type they expect in `to`'s store (the result's
 * own, so it lives and dies with the result); an entry nothing points at is read past. */
static int loft_rd_refs_list(loft_cx *cx, loft_pw *w, loft_jp *p, loft_werrs *errs, loft_ref to, size_t list_at, loft_jfault *f) {
    if (loft_jp_opening(cx, p) != LOFT_OPEN_ARRAY) {
        loft_jv skip;
        memset(&skip, 0, sizeof skip);
        int r = loft_jp_value(cx, p, list_at, &skip, f);
        loft_jv_free(cx, &skip);
        return r;
    }
    size_t start, next;
    if (loft_jp_too_deep(cx, p, f)) return 0;
    int more = loft_jp_open_array(cx, p, &start, &next);
    size_t idx = 0;
    while (more) {
        char want[40];
        int wn = snprintf(want, sizeof want, "#/$refs/%zu", idx);
        uint16_t tp = 0xFFFF;
        for (size_t k = 0; k < cx->rd_npend; k++) {
            const loft_rd_pend *e = &cx->rd_pending[k];
            if (e->len == (size_t) wn && memcmp(cx->rd_pool.p + e->at, want, (size_t) wn) == 0) { tp = e->tp; break; }
        }
        if (tp != 0 && tp != 0xFFFF && w->P[tp].kind == LOFT_P_RECORD) {
            uint32_t nr = loft_claim(cx, loft_store_of(cx, to), 1 + (w->P[tp].size + 7u) / 8u);
            loft_ref rec = { to.store_nr, nr, 8, 0 };
            loft_pw_default(cx, w, tp, 0, 0, rec);
            cx->rd_path.len = 0;
            cx->rd_nmarks = 0;
            loft_rd_push_raw(cx, "$refs", 5);
            loft_rd_push_index(cx, idx);
            if (!loft_pr_into(cx, w, p, errs, next, tp, tp, 0xFFFF, rec, next, f)) return 0;
        } else {
            loft_jv skip;
            memset(&skip, 0, sizeof skip);
            int r = loft_jp_value(cx, p, next, &skip, f);
            loft_jv_free(cx, &skip);
            if (!r) return 0;
        }
        int r = loft_jp_next_item(cx, p, start, &next, f);
        if (r < 0) return 0;
        more = r;
        idx++;
    }
    cx->rd_path.len = 0;
    cx->rd_nmarks = 0;
    return 1;
}

/* `names_value`: the text opens as the wrapper `{"$value": …`. */
static int loft_rd_names_value(loft_cx *cx, const uint8_t *b, size_t len) {
    size_t i = loft_jl_ws(cx, b, len, 0);
    if (i >= len || b[i] != '{') return 0;
    i = loft_jl_ws(cx, b, len, i + 1);
    return len - i >= 8 && memcmp(b + i, "\"$value\"", 8) == 0;
}

/* `read_value_wrapper`: `{"$value": …, "$refs": […]}`, the form a value that is no object takes
 * when it brings targets along. */
static int loft_rd_value_wrapper(loft_cx *cx, loft_pw *w, loft_jp *p, loft_werrs *errs, uint16_t tp, loft_ref to, loft_jfault *f) {
    size_t start;
    int more = loft_jp_open_object(cx, p, &start);
    while (more) {
        loft_text name = { 0, 0, 0 };
        size_t key_at, value_at;
        if (!loft_jp_member(cx, p, start, &name, &key_at, &value_at, f)) { loft_text_free(cx, &name); return 0; }
        int ok;
        if (name.len == 6 && memcmp(name.p, "$value", 6) == 0) {
            cx->rd_path.len = 0;
            cx->rd_nmarks = 0;
            loft_rd_push_raw(cx, "$value", 6);
            ok = loft_pr_into(cx, w, p, errs, value_at, tp, tp, 0xFFFF, to, value_at, f);
            cx->rd_path.len = 0;
            cx->rd_nmarks = 0;
        } else if (name.len == 5 && memcmp(name.p, "$refs", 5) == 0) {
            ok = loft_rd_refs_list(cx, w, p, errs, to, value_at, f);
        } else {
            loft_jv skip;
            memset(&skip, 0, sizeof skip);
            ok = loft_jp_value(cx, p, value_at, &skip, f);
            loft_jv_free(cx, &skip);
        }
        loft_text_free(cx, &name);
        if (!ok) return 0;
        int r = loft_jp_next_member(cx, p, start, f);
        if (r < 0) return 0;
        more = r;
    }
    return 1;
}

/* One array element read one level deeper: `@FR-F-Render-Child` — every nesting a typed read
 * recurses through passes an array, so this is where it moves to a fresh stack
 * (`loft_deep_call`). */
typedef struct {
    loft_cx *cx;
    loft_pw *w;
    loft_jp *p;
    loft_werrs *errs;
    size_t next, at;
    uint16_t content;
    loft_ref res;
    loft_jfault *f;
    int ok;
} loft_pr_nest;
static void loft_pr_nest_run(void *a) {
    loft_pr_nest *n = (loft_pr_nest *) a;
    n->cx->deep_level++;
    n->ok = loft_pr_into(n->cx, n->w, n->p, n->errs, n->next, n->content, n->content, 0xFFFF, n->res, n->at, n->f);
    n->cx->deep_level--;
}

/* `read_array`: the `[` is at the cursor. */
static int loft_pr_array(loft_cx *cx, loft_pw *w, loft_jp *p, loft_werrs *errs, uint16_t tp, uint16_t content, uint16_t rec_tp,
                         uint16_t field, loft_ref to, size_t at, loft_jfault *f) {
    size_t start, next;
    if (loft_jp_too_deep(cx, p, f)) return 0;
    int more = loft_jp_open_array(cx, p, &start, &next);
    loft_p_u32(cx, loft_p_field_ref(cx, w, to, rec_tp, field), 0);
    (void) tp;
    size_t idx = 0;
    loft_pslot list = w->slot;
    int staged = cx->uo_reading && w->P[content].owes;
    while (more) {
        loft_ref res = loft_pw_entry(cx, w, staged, to, rec_tp, field);
        size_t owed = cx->uo_n;
        w->slot = loft_pw_elem_slot(list);
        size_t seen = errs->n;
        /* `@FR-F-Read-Ref` — an element's position is its segment of the path. */
        loft_rd_push_index(cx, idx);
        loft_pr_nest n;
        n.cx = cx;
        n.w = w;
        n.p = p;
        n.errs = errs;
        n.next = next;
        n.at = at;
        n.content = content;
        n.res = res;
        n.f = f;
        n.ok = 0;
        if (!loft_deep_turn(cx)) loft_pr_nest_run(&n);
        else if (!loft_deep_call(loft_pr_nest_run, &n))
            return loft_jfail(cx, f, (size_t) -1, "a document nested this deep could not be given a stack to read it in");
        if (!n.ok) return 0;
        loft_rd_pop(cx);
        /* The element itself did not fit when an error's path is still empty. */
        int misfit = 0;
        for (size_t k = seen; k < errs->n; k++) {
            if (errs->e[k].n == 0) misfit = 1;
            loft_werr_index(cx, &errs->e[k], idx);
        }
        w->slot = loft_pw_elem_slot(list);
        if (misfit) {
            loft_pw_absent_element(cx, w, content, res);
            if (cx->uo_reading) cx->uo_n = owed;
            loft_pw_owe_whole(cx, w, content, res);
        }
        loft_pw_entry_end(cx, w, staged, to, rec_tp, field, res);
        int r = loft_jp_next_item(cx, p, start, &next, f);
        if (r < 0) return 0;
        more = r;
        idx++;
    }
    w->slot = list;
    return 1;
}

/* `read_struct`: the `{` is at the cursor.
 *
 * `@FR-F-Render-Child`: a member that is an out-of-line CHILD — a record written `{…}`, or an
 * enum written `{"Tag":{…}}` — is read by this same loop rather than a recursive call: the frame
 * waits while the child's frame is read, so a chain of children takes no stack per link
 * (D-fmt-7).  Every other member reads through `loft_pr_into`, as before. */
typedef struct {
    uint16_t tp, rec_tp, field;
    loft_ref to;
    uint32_t fld, rec;
    size_t start;
    uint8_t found_local[64];
    uint8_t *found_heap;   /* a record of more than 64 fields; a frame moves, so no self-pointer */
    uint16_t next;
    int more, wrap;
    size_t wrap_start;   /* an enum child's `{"Tag": … }` wrapper, closed after the payload */
    size_t wrap_at;      /* where that wrapper's value starts: a misfit is reported there */
    /* the member a child is being read for */
    loft_text name;
    size_t seen, owed;
    uint16_t hit;
    loft_uspans by;      /* what the members read so far owe */
    uint8_t top;         /* `@FR-F-Read-Ref`: the document's top record, which may hold `$refs` */
} loft_pr_frame;

static void loft_pr_frame_open(loft_cx *cx, loft_pw *w, loft_pr_frame *fr, loft_jp *p, uint16_t tp, uint16_t rec_tp,
                               uint16_t field, loft_ref to, int wrap) {
    memset(fr, 0, sizeof *fr);
    fr->tp = tp;
    fr->rec_tp = rec_tp;
    fr->field = field;
    fr->to = to;
    fr->wrap = wrap;
    fr->hit = 0xFFFF;
    fr->more = loft_jp_open_object(cx, p, &fr->start);
    if (loft_pw_unfilled_record(cx, w, rec_tp, field)) loft_pw_absent_fields(cx, w, tp, to, 0, 0);
    const loft_ptype *t = &w->P[tp];
    fr->fld = to.rec == 0 ? 0 : to.pos;
    fr->rec = to.rec == 0 ? loft_claim(cx, loft_store_of(cx, to), (t->size + 7u) / 8u) : to.rec;
    /* `@FR-F-Read-Ref` — this record's pointer is the path it is read at, first one wins. */
    if (cx->rd_on) {
        loft_ref me = { to.store_nr, fr->rec, fr->fld, 0 };
        loft_rd_record(cx, me, tp);
        fr->top = cx->rd_path.len == 0;
    }
    if (t->n > sizeof fr->found_local) {
        fr->found_heap = (uint8_t *) calloc(t->n, 1);
        if (!fr->found_heap) { fputs("loft: out of memory\n", stderr); abort(); }
    }
}

static uint8_t *loft_pr_found(loft_cx *cx, loft_pr_frame *fr) {
    return fr->found_heap ? fr->found_heap : fr->found_local;
}

static void loft_pr_frame_close(loft_cx *cx, loft_pr_frame *fr) {
    free(fr->found_heap);
    free(fr->by.e);
    loft_text_free(cx, &fr->name);
}

/* A fresh child record in the out-of-line field `slot`, the old one released (`new_child_rec`). */
static loft_ref loft_pr_child(loft_cx *cx, loft_pw *w, uint16_t elem, loft_ref slot) {
    const loft_tdesc *T = loft_parse_types(cx);
    uint32_t old = loft_u32(cx, loft_store_of(cx, slot), slot.rec, slot.pos);
    if (old != 0) {
        loft_ref o = { slot.store_nr, old, 8, 0 };
        loft_remove_claims(cx, T, elem, o);
        loft_st_delete(cx, loft_store_of(cx, slot), old);
    }
    uint32_t nr = loft_claim(cx, loft_store_of(cx, slot), 1 + (w->P[elem].size + 7u) / 8u);
    loft_ref ch = { slot.store_nr, nr, 8, 0 };
    loft_set_u32(cx, loft_store_of(cx, slot), slot.rec, slot.pos, nr);
    loft_pw_default(cx, w, elem, 0, 0, ch);
    return ch;
}

static int loft_pr_struct(loft_cx *cx, loft_pw *w, loft_jp *p, loft_werrs *errs, uint16_t tp, uint16_t rec_tp, uint16_t field,
                          loft_ref to, loft_jfault *f) {
    if (loft_jp_too_deep(cx, p, f)) return 0;
    /* The first eight frames in this call's own frame; a deeper nesting moves them to the heap. */
    loft_pr_frame room[8];
    size_t cap = 8, depth = 1;
    loft_pr_frame *st = room;
    loft_pr_frame_open(cx, w, &st[0], p, tp, rec_tp, field, to, 0);
    int ok = 1;
    while (ok && depth > 0) {
        loft_pr_frame *fr = &st[depth - 1];
        const loft_ptype *t = &w->P[fr->tp];
        if (fr->hit != 0xFFFF) {
            /* A child's frame has closed: this member's bookkeeping, then the next member. */
            int misfit = 0;
            for (size_t k = fr->seen; k < errs->n; k++) {
                if (errs->e[k].n == 0) misfit = 1;
                loft_werr_front(cx, &errs->e[k], fr->name.p, fr->name.len);
            }
            if (!misfit) loft_pr_found(cx, fr)[fr->hit] = 1;
            else if (cx->uo_reading) cx->uo_n = fr->owed;
            loft_uo_member(cx, &fr->by, fr->hit, fr->owed);
            fr->hit = 0xFFFF;
            loft_text_free(cx, &fr->name);
            loft_rd_pop(cx);
            int r = loft_jp_next_member(cx, p, fr->start, f);
            if (r < 0) { ok = 0; break; }
            fr->more = r;
            continue;
        }
        if (!fr->more) {
            loft_ref base = fr->to;
            base.rec = fr->rec;
            base.pos = fr->fld;
            loft_pw_absent_fields(cx, w, fr->tp, base, loft_pr_found(cx, fr), 1);
            int wrap = fr->wrap;
            size_t wrap_start = fr->wrap_start, wrap_at = fr->wrap_at;
            loft_pr_frame_close(cx, fr);
            depth--;
            /* An enum child's `{"Tag": … }` wrapper closes after its payload; a second member
             * names no single variant — a misfit at the value, the rest read past. */
            if (wrap) {
                int r = loft_jp_next_member(cx, p, wrap_start, f);
                if (r > 0) loft_werrs_push(cx, errs, wrap_at);
                while (r > 0) {
                    loft_text k = { 0, 0, 0 };
                    size_t kat, vat;
                    loft_jv skip;
                    memset(&skip, 0, sizeof skip);
                    int okm = loft_jp_member(cx, p, wrap_start, &k, &kat, &vat, f) && loft_jp_value(cx, p, vat, &skip, f);
                    loft_text_free(cx, &k);
                    loft_jv_free(cx, &skip);
                    r = okm ? loft_jp_next_member(cx, p, wrap_start, f) : -1;
                }
                if (r < 0) ok = 0;
            }
            continue;
        }
        loft_text name = { 0, 0, 0 };
        size_t key_at, value_at;
        if (!loft_jp_member(cx, p, fr->start, &name, &key_at, &value_at, f)) { loft_text_free(cx, &name); ok = 0; break; }
        /* `@FR-F-Read-Ref` — the document's `$refs` list, its targets built in the result. */
        if (fr->top && name.len == 5 && memcmp(name.p, "$refs", 5) == 0) {
            loft_text_free(cx, &name);
            if (!loft_rd_refs_list(cx, w, p, errs, fr->to, value_at, f)) { ok = 0; break; }
            int r = loft_jp_next_member(cx, p, fr->start, f);
            if (r < 0) { ok = 0; break; }
            fr->more = r;
            continue;
        }
        uint16_t hit = 0xFFFF;
        for (uint16_t j = 0; j < t->n; j++) {
            uint16_t k = (uint16_t) (fr->next + j < t->n ? fr->next + j : fr->next + j - t->n);
            if (strlen(t->fields[k].name) == name.len && memcmp(t->fields[k].name, name.p, name.len) == 0) {
                hit = k;
                fr->next = (uint16_t) (k + 1 < t->n ? k + 1 : 0);
                break;
            }
        }
        if (hit == 0xFFFF) {
            loft_jv skip;
            memset(&skip, 0, sizeof skip);
            int r = loft_jp_value(cx, p, value_at, &skip, f);
            loft_jv_free(cx, &skip);
            loft_text_free(cx, &name);
            if (!r) { ok = 0; break; }
            r = loft_jp_next_member(cx, p, fr->start, f);
            if (r < 0) { ok = 0; break; }
            fr->more = r;
            continue;
        }
        const loft_pfield *fd = &t->fields[hit];
        loft_ref target = fr->to;
        if (!loft_p_coll(cx, w, fd->content)) {
            target.rec = fr->rec;
            target.pos = fr->fld + fd->pos;
        }
        size_t seen = errs->n, owed = cx->uo_n;
        const loft_ptype *ct = &w->P[fd->content];
        /* `@FR-F-Read-Ref` — the member's name is its segment of the path. */
        loft_rd_push_raw(cx, name.p ? name.p : "", name.len);
        if (cx->rd_on && ct->kind == LOFT_P_DBREF) {
            int okr;
            if (loft_rd_reference_field(cx, p, errs, fd, target, value_at, key_at, &okr, f)) {
                loft_text_free(cx, &name);
                loft_rd_pop(cx);
                if (!okr) { ok = 0; break; }
                loft_pr_found(cx, fr)[hit] = 1;
                int r = loft_jp_next_member(cx, p, fr->start, f);
                if (r < 0) { ok = 0; break; }
                fr->more = r;
                continue;
            }
        }
        if (ct->kind == LOFT_P_CHILD && ct->elem != 0xFFFF && loft_jp_opening(cx, p) == LOFT_OPEN_OBJECT) {
            const loft_ptype *et = &w->P[ct->elem];
            if (et->kind == LOFT_P_RECORD
                || (et->kind == LOFT_P_ENUM && et->strict_enum && !et->some && !loft_p_is_json(cx, w, ct->elem))) {
                loft_ref ch = loft_pr_child(cx, w, ct->elem, target);
                uint16_t body_tp = ct->elem;
                int wrap = 0;
                size_t wrap_start = 0;
                if (et->kind == LOFT_P_ENUM) {
                    /* `{"Tag":{…}}`: the tag picks the variant, whose payload is a record. */
                    size_t wstart, wkey, wat;
                    loft_text tag = { 0, 0, 0 };
                    if (loft_jp_too_deep(cx, p, f)) { loft_text_free(cx, &name); ok = 0; break; }
                    int wmore = loft_jp_open_object(cx, p, &wstart);
                    if (!wmore || !loft_jp_member(cx, p, wstart, &tag, &wkey, &wat, f)) { loft_text_free(cx, &tag); loft_text_free(cx, &name); ok = 0; break; }
                    uint8_t val = loft_p_variant(cx, et, tag.p ? tag.p : "", tag.len, &body_tp);
                    loft_text_free(cx, &tag);
                    if (val == 0 || body_tp == 0xFFFF || w->P[body_tp].kind != LOFT_P_RECORD
                        || loft_jp_opening(cx, p) != LOFT_OPEN_OBJECT) {
                        /* No chain to follow: an unknown tag does not fit, which leaves the child
                         * to the absent pass; a payload that is no record reads through the walk. */
                        if (val == 0) loft_werrs_push(cx, errs, key_at);
                        else *loft_at(cx, loft_store_of(cx, ch), ch.rec, ch.pos) = val;
                        loft_jv pv;
                        memset(&pv, 0, sizeof pv);
                        int r = loft_jp_value(cx, p, wat, &pv, f);
                        if (r && val != 0 && body_tp != 0xFFFF && w->P[body_tp].size > 1) {
                            loft_pw_absent_fields(cx, w, body_tp, ch, 0, 0);
                            loft_pw_walk(cx, w, &pv, body_tp, 0xFFFF, 0xFFFF, ch, key_at, errs);
                        }
                        loft_jv_free(cx, &pv);
                        /* the wrapper closes after its one member */
                        if (r) r = loft_jp_next_member(cx, p, wstart, f) == 0;
                        if (!r) { loft_text_free(cx, &name); ok = 0; break; }
                        int misfit = 0;
                        for (size_t k = seen; k < errs->n; k++) {
                            if (errs->e[k].n == 0) misfit = 1;
                            loft_werr_front(cx, &errs->e[k], name.p, name.len);
                        }
                        if (!misfit) loft_pr_found(cx, fr)[hit] = 1;
                        else if (cx->uo_reading) cx->uo_n = owed;
                        loft_uo_member(cx, &fr->by, hit, owed);
                        loft_text_free(cx, &name);
                        loft_rd_pop(cx);
                        int nx = loft_jp_next_member(cx, p, fr->start, f);
                        if (nx < 0) { ok = 0; break; }
                        fr->more = nx;
                        continue;
                    }
                    *loft_at(cx, loft_store_of(cx, ch), ch.rec, ch.pos) = val;
                    loft_pw_absent_fields(cx, w, body_tp, ch, 0, 0);
                    wrap = 1;
                    wrap_start = wstart;
                }
                if (loft_jp_too_deep(cx, p, f)) { loft_text_free(cx, &name); ok = 0; break; }
                fr->name = name;
                fr->seen = seen;
                fr->owed = owed;
                fr->hit = hit;
                if (depth == cap) {
                    size_t got;
                    st = (loft_pr_frame *) loft_scratch_grow(cx, st, room, cap * sizeof *st, 2 * cap * sizeof *st, &got);
                    cap = got / sizeof *st;
                }
                loft_pr_frame_open(cx, w, &st[depth], p, body_tp, 0xFFFF, 0xFFFF, ch, wrap);
                st[depth].wrap_start = wrap_start;
                st[depth].wrap_at = key_at;
                depth++;
                continue;
            }
        }
        loft_pslot around = w->slot;
        w->slot = (loft_pslot) { fd, 0, 0 };
        int read = loft_pr_into(cx, w, p, errs, value_at, fd->content, fr->tp, hit, target, key_at, f);
        w->slot = around;
        if (!read) {
            loft_text_free(cx, &name);
            ok = 0;
            break;
        }
        int misfit = 0;
        for (size_t k = seen; k < errs->n; k++) {
            if (errs->e[k].n == 0) misfit = 1;
            loft_werr_front(cx, &errs->e[k], name.p, name.len);
        }
        if (!misfit) loft_pr_found(cx, fr)[hit] = 1;
        else if (cx->uo_reading) cx->uo_n = owed;
        loft_uo_member(cx, &fr->by, hit, owed);
        loft_text_free(cx, &name);
        loft_rd_pop(cx);
        int r = loft_jp_next_member(cx, p, fr->start, f);
        if (r < 0) { ok = 0; break; }
        fr->more = r;
    }
    while (depth > 0) loft_pr_frame_close(cx, &st[--depth]);
    loft_scratch_end(cx, st, room, cap * sizeof *st);
    return ok;
}

/* `read_into`: the value at the cursor into the `tp` at `to`, written as it is read; 0 for a
 * document that is not well-formed (the fault in `f`). */
static int loft_pr_into(loft_cx *cx, loft_pw *w, loft_jp *p, loft_werrs *errs, size_t value_at, uint16_t tp, uint16_t rec_tp,
                        uint16_t field, loft_ref to, size_t at, loft_jfault *f) {
    const loft_ptype *t = &w->P[tp];
    int open = loft_jp_opening(cx, p);
    int record = t->kind == LOFT_P_RECORD;
    if ((t->kind == LOFT_P_VECTOR || t->kind == LOFT_P_KEYED) && open == LOFT_OPEN_ARRAY)
        return loft_pr_array(cx, w, p, errs, tp, t->elem, rec_tp, field, to, at, f);
    if (record && open == LOFT_OPEN_OBJECT) return loft_pr_struct(cx, w, p, errs, tp, rec_tp, field, to, f);
    /* `@FR-F-Render-Child`: a struct-enum written `{"Tag":{…}}` streams too — the tag picks the
     * variant and its payload reads through `loft_pr_struct`, so an enum whose variants hold the
     * enum (a chain) takes no stack per link.  The walk's enum arm is the oracle. */
    if (t->kind == LOFT_P_ENUM && t->strict_enum && !t->some && !loft_p_is_json(cx, w, tp)
        && open == LOFT_OPEN_OBJECT) {
        size_t wstart, wkey, wat;
        loft_text tag = { 0, 0, 0 };
        if (loft_jp_too_deep(cx, p, f)) return 0;
        if (!loft_jp_open_object(cx, p, &wstart)) {
            /* `{}` names no variant: a misfit, as the walk answers, in a well-formed document. */
            loft_werrs_push(cx, errs, at);
            return 1;
        }
        if (!loft_jp_member(cx, p, wstart, &tag, &wkey, &wat, f)) { loft_text_free(cx, &tag); return 0; }
        uint16_t vt;
        uint8_t val = loft_p_variant(cx, t, tag.p ? tag.p : "", tag.len, &vt);
        loft_text_free(cx, &tag);
        int ok = 1;
        if (val == 0) {
            if (field != 0xFFFF && rec_tp != 0xFFFF) loft_pw_absent_at(cx, w, tp, rec_tp, field, to);
            loft_werrs_push(cx, errs, at);
            loft_jv skip;
            memset(&skip, 0, sizeof skip);
            ok = loft_jp_value(cx, p, wat, &skip, f);
            loft_jv_free(cx, &skip);
        } else {
            *loft_at(cx, loft_store_of(cx, to), to.rec, to.pos) = val;
            if (vt != 0xFFFF && w->P[vt].size > 1) {
                loft_pw_absent_fields(cx, w, vt, to, 0, 0);
                if (w->P[vt].kind == LOFT_P_RECORD && loft_jp_opening(cx, p) == LOFT_OPEN_OBJECT) {
                    ok = loft_pr_struct(cx, w, p, errs, vt, rec_tp, field, to, f);
                } else {
                    loft_jv pv;
                    memset(&pv, 0, sizeof pv);
                    ok = loft_jp_value(cx, p, wat, &pv, f);
                    if (ok) loft_pw_walk(cx, w, &pv, vt, rec_tp, field, to, at, errs);
                    loft_jv_free(cx, &pv);
                }
            } else {
                loft_jv skip;
                memset(&skip, 0, sizeof skip);
                ok = loft_jp_value(cx, p, wat, &skip, f);
                loft_jv_free(cx, &skip);
            }
        }
        if (!ok) return 0;
        int r = loft_jp_next_member(cx, p, wstart, f);
        if (r < 0) return 0;
        if (r > 0) {
            /* More than one member names no single variant: a misfit at the value, as the
             * walk answers, the rest of the object read past. */
            if (val != 0) loft_werrs_push(cx, errs, at);
            while (r > 0) {
                loft_text k = { 0, 0, 0 };
                size_t kat, vat;
                loft_jv skip;
                memset(&skip, 0, sizeof skip);
                int okm = loft_jp_member(cx, p, wstart, &k, &kat, &vat, f) && loft_jp_value(cx, p, vat, &skip, f);
                loft_text_free(cx, &k);
                loft_jv_free(cx, &skip);
                if (!okm) return 0;
                r = loft_jp_next_member(cx, p, wstart, f);
                if (r < 0) return 0;
            }
        }
        return 1;
    }
    /* A number into a numeric field: read straight into the slot through the writer the walk
     * would reach (`loft_pw_primitive`); the number reader sets only the kind and the value,
     * so the general value is neither cleared nor freed. */
    if ((t->kind == LOFT_P_INT || t->kind == LOFT_P_LONG || t->kind == LOFT_P_FLOAT || t->kind == LOFT_P_SINGLE)
        && (p->pk.kind == LOFT_JT_NUM || (p->pk.kind == LOFT_JT_TOK && p->pk.tok == '-'))) {
        loft_jv n;
        n.kind = LOFT_JV_NULL;
        n.i = 0;
        n.n = 0.0;
        if (!loft_jp_number(cx, p, &n, f)) return 0;
        loft_pw_primitive(cx, w, &n, t->kind, to, at, errs);
        return 1;
    }
    loft_jv v;
    memset(&v, 0, sizeof v);
    if (record && open == LOFT_OPEN_WORD) {
        size_t off;
        /* The tag is informational for a record: its type is the schema's. */
        if (loft_jp_word(cx, p, &v, &off)) {
            loft_jv_free(cx, &v);
            return loft_pr_struct(cx, w, p, errs, tp, rec_tp, field, to, f);
        }
    } else if (!loft_jp_value(cx, p, value_at, &v, f)) {
        loft_jv_free(cx, &v);
        return 0;
    }
    loft_pw_walk(cx, w, &v, tp, rec_tp, field, to, at, errs);
    loft_jv_free(cx, &v);
    return 1;
}


static void loft_perrs_clear(loft_cx *cx, loft_perrs *pe) {
    for (size_t i = 0; i < pe->n; i++) loft_text_free(cx, &pe->e[i]);
    free(pe->e);
    pe->e = 0;
    pe->n = 0;
    pe->tp = 0xFFFF;
}

static loft_perrs *loft_perrs_of(loft_cx *cx, uint16_t store_nr) {
    if (store_nr >= cx->store_nperrs) {
        size_t n = (size_t) store_nr + 16;
        cx->store_perrs = (loft_perrs *) realloc(cx->store_perrs, n * sizeof *cx->store_perrs);
        if (!cx->store_perrs) { fputs("loft: out of memory\n", stderr); abort(); }
        for (size_t i = cx->store_nperrs; i < n; i++) {
            cx->store_perrs[i].e = 0;
            cx->store_perrs[i].n = 0;
            cx->store_perrs[i].tp = 0xFFFF;
        }
        cx->store_nperrs = n;
    }
    return &cx->store_perrs[store_nr];
}

static void loft_perrs_reset(loft_cx *cx, uint16_t nr) {
    if (nr < cx->store_nperrs) loft_perrs_clear(cx, &cx->store_perrs[nr]);
}

static void loft_perrs_swap(loft_cx *cx, uint16_t a, uint16_t b) {
    loft_perrs_of(cx, a > b ? a : b);
    loft_perrs t = cx->store_perrs[a];
    cx->store_perrs[a] = cx->store_perrs[b];
    cx->store_perrs[b] = t;
}

/* `deliver_parse_errors`: a write of a whole `tp` record into another store's root brings the
 * errors of the parse that built it, or none when no parse did.  `fresh`: the root was just
 * minted for this copy (a bind), so it is a `tp` by construction. */
static void loft_perrs_deliver(loft_cx *cx, loft_ref data, loft_ref to, uint16_t tp, int fresh) {
    if (data.store_nr == to.store_nr || data.store_nr >= cx->nstores || to.store_nr >= cx->nstores) return;
    if (to.rec != 1 || to.pos != 8) return;
    loft_perrs_of(cx, to.store_nr > data.store_nr ? to.store_nr : data.store_nr);
    loft_perrs *dest = &cx->store_perrs[to.store_nr];
    uint16_t known = LOFT_KNOWN(cx->stores[to.store_nr]);
    uint16_t root = known == 0xFFFF ? dest->tp : known;
    if (!fresh && root != tp) return;
    loft_perrs *src = &cx->store_perrs[data.store_nr];
    int parsed = data.rec == 1 && data.pos == 8 && src->tp == tp;
    loft_text *copy = 0;
    size_t n = parsed ? src->n : 0;
    if (n) {
        copy = (loft_text *) calloc(n, sizeof *copy);
        for (size_t i = 0; i < n; i++) copy[i] = loft_text_own(cx, loft_view(cx, &src->e[i]));
    }
    loft_perrs_clear(cx, dest);
    dest->e = copy;
    dest->n = n;
    dest->tp = parsed ? tp : 0xFFFF;
}

/* The parse table the last parse read, for the deliveries that ask a store's parsed type. */
LOFT_STATE const loft_ptype *loft_ptab LOFT_INIT(0);

/* Whether type `tp` is a vector variable's own store (`main_vector<T>`), emitted with the
 * table. */
static int loft_is_main_vector(loft_cx *cx, uint16_t tp);

/* `parsed_vector`: the vector type a parse built `db`'s store for, when `db` is its root. */
static uint16_t loft_parsed_vector(loft_cx *cx, loft_ref db) {
    if (db.store_nr == 0xFFFF || db.store_nr >= cx->store_nperrs || db.rec != 1 || !loft_ptab) return 0xFFFF;
    uint16_t tp = cx->store_perrs[db.store_nr].tp;
    return tp != 0xFFFF && loft_ptab[tp].kind == LOFT_P_VECTOR ? tp : 0xFFFF;
}

/* `deliver_vector_parse_errors`: `to`, a vector variable's whole value, given the content of
 * `data`.  A whole write takes the incoming value's errors or none; an append only when it
 * fills an empty vector no parse built from a whole parsed one. */
static void loft_perrs_deliver_vector(loft_cx *cx, loft_ref data, loft_ref to, int whole) {
    if (data.store_nr == to.store_nr || to.store_nr == 0xFFFF || to.store_nr >= cx->nstores || to.rec != 1) return;
    if (!cx->stores[to.store_nr].live) return;
    if (loft_parsed_vector(cx, to) == 0xFFFF && !loft_is_main_vector(cx, LOFT_KNOWN(cx->stores[to.store_nr]))) return;
    uint16_t parsed = loft_parsed_vector(cx, data);
    loft_perrs *dest = loft_perrs_of(cx, to.store_nr);
    if (!whole && (parsed == 0xFFFF || dest->tp != 0xFFFF || loft_vec_len(cx, to) != 0)) return;
    loft_text *copy = 0;
    size_t n = 0;
    if (parsed != 0xFFFF) {
        loft_perrs *src = &cx->store_perrs[data.store_nr];
        n = src->n;
        if (n) copy = (loft_text *) calloc(n, sizeof *copy);
        for (size_t i = 0; i < n; i++) copy[i] = loft_text_own(cx, loft_view(cx, &src->e[i]));
    }
    loft_perrs_clear(cx, dest);
    dest->e = copy;
    dest->n = n;
    dest->tp = parsed;
}


/* `text_target`: the store a parse fills, its root holding the type's final defaults. */
static loft_ref loft_text_target(loft_cx *cx, loft_pw *w, uint16_t tp) {
    uint32_t words = 1 + ((uint32_t) w->P[tp].size + 7) / 8;
    if (words < 8) words = 8;
    loft_ref r = loft_ref_null(cx);
    loft_database(cx, &r, (words - 1) * 8);
    /* The store's root is a `tp` record, which `known` says (STORE_MODEL D48): the interpreter
     * reads it for a store it frees, a hosted unit's stores included. */
    LOFT_SET_KNOWN(cx->stores[r.store_nr], tp);
    loft_perrs_clear(cx, loft_perrs_of(cx, r.store_nr));
    loft_pw_default(cx, w, tp, 1, 1, r);
    return r;
}

#ifdef LOFT_JV_SIZE
static loft_text loft_jv_misfit(loft_cx *cx, const loft_ptype *P, const loft_jv *v, uint16_t tp, const loft_werr *e);
#endif

/* `read_record`: `text` read into a new `tp`; a misfit is said by its line, or, for a text
 * written from the tree `tree`, by its record type and kinds.  `checked` is
 * `loft_record_from_text`'s. */
static loft_ref loft_read_record(loft_cx *cx, const loft_ptype *P, loft_str text, uint16_t tp, int checked, const loft_jv *tree) {
    loft_pw w;
    w.P = P;
    w.unfilled = 0;
    w.checked = checked;
    memset(&w.slot, 0, sizeof w.slot);
    loft_ptab = P;
    const uint8_t *b = (const uint8_t *) text.p;
    if (checked) {
        /* The text `null` is no `T`, and no fault to name either. */
        size_t lo = 0, hi = text.len;
        while (lo < hi && (b[lo] == ' ' || (b[lo] >= '\t' && b[lo] <= '\r' && b[lo] != '\v'))) lo++;
        while (hi > lo && (b[hi - 1] == ' ' || (b[hi - 1] >= '\t' && b[hi - 1] <= '\r' && b[hi - 1] != '\v'))) hi--;
        if (hi - lo == 4 && memcmp(b + lo, "null", 4) == 0) return loft_ref_null(cx);
    }
    /* `Stores::text_shape`: a list's wrapper stands for the list and the range of its numbers. */
    const loft_pfield *list = P[tp].kind == LOFT_P_RECORD && P[tp].n == 1 && !strncmp(P[tp].name, "main_vector<", 12) ? P[tp].fields : 0;
    if (list) tp = list->content;
    loft_ref into = loft_text_target(cx, &w, tp);
    w.slot = (loft_pslot) { list, 0, loft_p_coll(cx, &w, tp) != 0 };
    loft_werrs errs = { 0, 0, 0 };
    loft_jfault f;
    loft_jp p;
    size_t value_at = loft_jp_open(cx, &p, b, text.len, 1);
    p.typed = 1;
    /* `@FR-F-Read-Ref` — a type that can hold a reference reads pointers, `$refs` and the
     * `$value` wrapper a value that is no object takes. */
    int refs = P[tp].refs;
    if (refs) loft_rd_start(cx);
    /* A tuple is written `(…)`, no object either, and its JSON form is one: the key tells. */
    int record = P[tp].kind == LOFT_P_RECORD && !(P[tp].name && strncmp(P[tp].name, "__tuple<", 8) == 0 && loft_rd_names_value(cx, b, text.len));
    int read = refs && !record && loft_jp_opening(cx, &p) == LOFT_OPEN_OBJECT
                   ? loft_rd_value_wrapper(cx, &w, &p, &errs, tp, into, &f)
                   : loft_pr_into(cx, &w, &p, &errs, value_at, tp, tp, 0xFFFF, into, 0, &f);
    if (refs) loft_rd_resolve(cx, &errs);
    int ok = read && loft_jp_finish(cx, &p, &f);
    loft_jp_close(cx, &p);
    loft_text *msgs = 0;
    size_t nmsg = 0;
    if (!ok) {
        /* A document that is not well-formed answers the type's defaults, as if none of it
         * had been read. */
        loft_free_ref(cx, into);
        into = loft_text_target(cx, &w, tp);
        if (cx->uo_reading) cx->uo_n = 0;
        loft_pw_owe_whole(cx, &w, tp, into);
        msgs = (loft_text *) calloc(2, sizeof *msgs);
        /* A fault of no place is the machine's, not the text's: it says what it is. */
        if (f.at == (size_t) -1) loft_push_cstr(cx, &msgs[0], f.msg);
        else loft_walk_err_text(cx, &msgs[0], b, text.len, f.at, 0);
        nmsg = 1;
    } else if (errs.n) {
        int whole = 0;
        for (size_t i = 0; i < errs.n; i++) whole |= errs.e[i].n == 0;
        if (whole && cx->uo_reading) {
            cx->uo_n = 0;
            loft_pw_owe_whole(cx, &w, tp, into);
        }
        msgs = (loft_text *) calloc(errs.n + 1, sizeof *msgs);
        for (size_t i = 0; i < errs.n; i++) {
#ifdef LOFT_JV_SIZE
            if (tree) { msgs[i] = loft_jv_misfit(cx, P, tree, tp, &errs.e[i]); continue; }
#endif
            loft_walk_err_text(cx, &msgs[i], b, text.len, errs.e[i].at, &errs.e[i]);
        }
        nmsg = errs.n;
    }
    loft_werrs_free(cx, &errs);
    if (w.unfilled) {
        loft_free_ref(cx, into);
        msgs = (loft_text *) realloc(msgs, (nmsg + 1) * sizeof *msgs);
        loft_text m = { 0, 0, 0 };
        loft_push_cstr(cx, &m, "field `");
        loft_push_cstr(cx, &m, w.unfilled);
        loft_push_cstr(cx, &m, "` has no value and no default — the parse answers null");
        msgs[nmsg++] = m;
        for (size_t i = 0; i < nmsg; i++) {
            loft_jerr_push(cx, loft_view(cx, &msgs[i]));
            loft_text_free(cx, &msgs[i]);
        }
        free(msgs);
        return loft_ref_null(cx);
    }
    for (size_t i = 0; i < nmsg; i++) loft_jerr_push(cx, loft_view(cx, &msgs[i]));
    if (checked && nmsg) {
        loft_free_ref(cx, into);
        for (size_t i = 0; i < nmsg; i++) loft_text_free(cx, &msgs[i]);
        free(msgs);
        return loft_ref_null(cx);
    }
    loft_perrs *pe = loft_perrs_of(cx, into.store_nr);
    loft_perrs_clear(cx, pe);
    pe->e = msgs;
    pe->n = nmsg;
    pe->tp = tp;
    return into;
}

/* `record_from_text`: a new store holding the `tp` the text describes, its errors filed under
 * the record's `#errors` and `json_errors()`; the null reference for a non-null enum field the
 * text left without a value, and for a text that is no `tp` as it stands where `checked`
 * (`text as T?`, `@FR-N-Cast?`): then only `json_errors()` says why. */
static loft_ref loft_record_from_text(loft_cx *cx, const loft_ptype *P, loft_str text, uint16_t tp, int checked) {
    loft_jerr_clear(cx);
    return loft_read_record(cx, P, text, tp, checked, 0);
}

/* `take_parsed`: the record the last `loft_store_parse_ahead` read, complete. */
static loft_ref loft_take_parsed(loft_cx *cx) { return cx->uo_parsed; }

/* `parse_ahead` around a read: its computed defaults go to the drain, and the record waits for the
 * cast (`loft_take_parsed`). */
static void loft_read_ahead_begin(loft_cx *cx) {
    loft_uo_begin(cx);
    cx->uo_reading = 1;
}
static uint8_t loft_read_ahead_end(loft_cx *cx, const loft_ptype *P, loft_ref into) {
    cx->uo_reading = 0;
    if (into.store_nr == 0xFFFF) cx->uo_n = 0;
    loft_uread *r = (loft_uread *) calloc(1, sizeof *r);
    if (!r) { fputs("loft: out of memory\n", stderr); abort(); }
    r->into = into;
    r->tab = P;
    r->n = cx->jerr_n;
    if (r->n) {
        r->errs = (loft_text *) malloc(r->n * sizeof *r->errs);
        if (!r->errs) { fputs("loft: out of memory\n", stderr); abort(); }
        for (size_t i = 0; i < r->n; i++) r->errs[i] = loft_text_own(cx, loft_view(cx, &cx->jerr[i]));
    }
    cx->uo_read = r;
    return 1;
}
static uint8_t loft_store_parse_ahead(loft_cx *cx, const loft_ptype *P, loft_str text, uint16_t tp, int checked) {
    loft_read_ahead_begin(cx);
    return loft_read_ahead_end(cx, P, loft_record_from_text(cx, P, text, tp, checked));
}

/* `parse_errors_vector`: the errors of the parse that built the store `of` lives in, as a
 * fresh `vector<text>`. */
static loft_ref loft_parse_errors_of(loft_cx *cx, loft_ref of) {
    loft_ref vec = loft_ref_null(cx);
    loft_database(cx, &vec, 4 * 8 - 8);
    loft_set_u32(cx, loft_store_of(cx, vec), vec.rec, vec.pos, 0);
    if (of.store_nr == 0xFFFF || of.store_nr >= cx->nstores || !cx->stores[of.store_nr].live) return vec;
    loft_perrs *pe = loft_perrs_of(cx, of.store_nr);
    for (size_t i = 0; i < pe->n; i++) {
        loft_ref e = loft_vec_append(cx, vec, 4);
        loft_set_text(cx, e, 0, loft_view(cx, &pe->e[i]));
        loft_vec_finish(cx, vec);
    }
    return vec;
}

#ifdef LOFT_JV_SIZE
/* ── `T.parse(JsonValue)` (`Stores::record_from_json_value`) ───────────────────────────────
 * The tree written as JSON and read as a text, each misfit said by its record type and kinds
 * ("`U.id: expected JNumber, got JString`"): a tree has no lines.  The messages are the record's
 * `#errors`, and join `json_errors()` without clearing it. */

/* `payload_type`: the value and the type the members of `v`, read as a `tp`, belong to. */
static const loft_jv *loft_jv_payload(loft_cx *cx, const loft_ptype *P, const loft_jv *v, uint16_t *tp) {
    while (P[*tp].kind == LOFT_P_CHILD && P[*tp].elem != 0xFFFF) *tp = P[*tp].elem;
    const loft_ptype *t = &P[*tp];
    if (t->kind != LOFT_P_ENUM || v->kind != LOFT_JV_OBJECT) return v;
    if (t->some) { *tp = t->payload_tp; return v; }
    if (v->nkids != 1) return v;
    for (uint16_t k = 0; k < t->n; k++)
        if (t->vtypes[k] != 0xFFFF && strlen(t->vnames[k + 1]) == v->keys[0].len && !memcmp(t->vnames[k + 1], v->keys[0].p, v->keys[0].len)) {
            *tp = t->vtypes[k];
            return &v->kids[0];
        }
    return v;
}

/* `json_value_misfit`: why the value the error `e` names in the document `v`, read as a `tp`,
 * did not fit.  The place is named from the innermost record around it. */
static loft_text loft_jv_misfit(loft_cx *cx, const loft_ptype *P, const loft_jv *v, uint16_t tp, const loft_werr *e) {
    uint16_t owner = tp;
    loft_jv_payload(cx, P, v, &owner);
    size_t from = e->n; /* the first segment of the place, counted from the innermost */
    for (size_t k = e->n; k > 0; k--) {
        const loft_text *seg = &e->seg[k - 1];
        uint16_t inner = tp;
        const loft_jv *at = loft_jv_payload(cx, P, v, &inner), *next = 0;
        if (at->kind == LOFT_JV_ARRAY && seg->len && seg->p[0] == '[') {
            size_t i = 0;
            for (size_t d = 1; d < seg->len && seg->p[d] >= '0' && seg->p[d] <= '9'; d++) i = i * 10 + (size_t) (seg->p[d] - '0');
            if (i < at->nkids) { next = &at->kids[i]; tp = P[inner].elem; }
        } else if (at->kind == LOFT_JV_OBJECT && P[inner].kind == LOFT_P_RECORD) {
            for (size_t m = 0; m < at->nkids; m++)
                if (at->keys[m].len == seg->len && !memcmp(at->keys[m].p, seg->p, seg->len)) next = &at->kids[m];
            uint16_t f = 0;
            while (f < P[inner].n && !(strlen(P[inner].fields[f].name) == seg->len && !memcmp(P[inner].fields[f].name, seg->p, seg->len))) f++;
            if (f == P[inner].n) next = 0;
            if (next) { tp = P[inner].fields[f].content; owner = inner; from = k; }
        }
        if (!next) {
            /* What the reader says of a reference (`@FR-F-Read-Ref`) names no member. */
            loft_text m = { 0, 0, 0 };
            loft_push_cstr(cx, &m, P[tp].name);
            loft_push_cstr(cx, &m, ": ");
            for (size_t j = k; j > 0; j--) {
                if (j < k) loft_push_char(cx, &m, '.');
                loft_push(cx, &m, e->seg[j - 1].p, e->seg[j - 1].len);
            }
            return m;
        }
        v = next;
    }
    loft_text m = { 0, 0, 0 };
    loft_push_cstr(cx, &m, P[owner].name);
    for (size_t k = from; k > 0; k--) {
        const loft_text *seg = &e->seg[k - 1];
        if (seg->len && seg->p[0] != '[') loft_push_char(cx, &m, '.');
        loft_push(cx, &m, seg->p, seg->len);
    }
    if (e->why.len) {
        loft_push_cstr(cx, &m, ": ");
        loft_push(cx, &m, e->why.p, e->why.len);
        return m;
    }
    v = loft_jv_payload(cx, P, v, &tp);
    uint8_t kind = P[tp].kind;
    const char *want = kind == LOFT_P_RECORD || kind == LOFT_P_DBREF ? "JObject" : kind == LOFT_P_ENUM || kind == LOFT_P_TEXT ? "JString"
        : kind == LOFT_P_BOOL ? "JBool" : kind == LOFT_P_VECTOR || kind == LOFT_P_KEYED ? "JArray" : "JNumber";
    static const char *const got[] = { "JNull", "JBool", "JNumber", "JInteger", "JString", "JString", "JArray", "JObject", "JObject" };
    const char *is = v->kind == LOFT_JV_INT ? "JNumber" : got[v->kind];
    if (!strcmp(is, want) || (kind == LOFT_P_CHAR && v->kind == LOFT_JV_STR) || (kind == LOFT_P_ENUM && v->kind == LOFT_JV_OBJECT)) {
        loft_push_cstr(cx, &m, ": ");
        loft_jv_exact(cx, &m, v);
        loft_push_cstr(cx, &m, " does not fit");
    } else {
        loft_push_cstr(cx, &m, ": expected ");
        loft_push_cstr(cx, &m, want);
        loft_push_cstr(cx, &m, ", got ");
        loft_push_cstr(cx, &m, got[v->kind]);
    }
    return m;
}

static loft_ref loft_struct_from_jsonvalue(loft_cx *cx, const loft_ptype *P, loft_ref src, uint16_t kt) {
    loft_jv tree;
    loft_jv_read(cx, src, &tree);
    loft_text text = { 0, 0, 0 };
    loft_jv_exact(cx, &text, &tree);
    loft_ref r = loft_read_record(cx, P, loft_view(cx, &text), kt, 0, &tree);
    loft_text_free(cx, &text);
    loft_jv_free(cx, &tree);
    return r;
}
static uint8_t loft_store_parse_ahead_json(loft_cx *cx, const loft_ptype *P, loft_ref src, uint16_t kt) {
    loft_read_ahead_begin(cx);
    return loft_read_ahead_end(cx, P, loft_struct_from_jsonvalue(cx, P, src, kt));
}
#endif
#endif
