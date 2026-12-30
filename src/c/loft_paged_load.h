/* ── The working-set loaders (Stores::load_keys, load_key_text, load_prefix, load_box,
 * load_range in src/database/allocation.rs) ──────────────────────────────────────────────
 * Each finds its entries in an image a page at a time (loft_paged.h) and copies them into the
 * local collection: the entry's bytes verbatim, then every `text`, vector and nested record it
 * points at copied into the local store (`relocate_ptr_fields`), then the entry linked in by the
 * collection's own insert — never a bucket or a node built here.  Which collections a loader
 * serves and which element types it can copy is decided when the program is written to C, by the
 * Rust store's own checks; a loader it cannot serve still runs, and answers 0 after saying why,
 * as the interpreter does.  The Rust loaders' batched warms only order the page reads, and are
 * not ported. */

#define LOFT_PG_HASH 0
#define LOFT_PG_TRIE 1
#define LOFT_PG_RADIX 2

/* `LOFT_LOADER_STATS=1`: what a load asked its source for, as the interpreter's loaders say it
 * (DATABASE.md § the working-set loaders) — `head` names the call and its answer, then the bytes
 * and requests the reader fetched (loft_paged.h) and the image's size.  A load by keys (`keyed`) also
 * says how often it waited, and the bytes fetched once or more; one of many keys (2), its reads. */
static void loft_pg_stats(loft_cx *cx, const loft_pg *r, const char *head, int keyed) {
    if (!getenv("LOFT_LOADER_STATS")) return;
    fprintf(stderr, "%s bytes_fetched=%llu requests=%llu", head, (unsigned long long) r->fetched, (unsigned long long) r->requests);
    if (keyed) fprintf(stderr, " depth=%llu distinct=%llu", (unsigned long long) r->depth, (unsigned long long) r->distinct);
    fprintf(stderr, " file=%llu", (unsigned long long) r->size);
    if (keyed > 1 && r->reads) {
        const char *sep = "";
        fputs(" reads=[", stderr);
        for (int k = 0; k < 32; k++) {
            if (r->reads[k][0] == 0) continue;
            fprintf(stderr, "%s(%d, %llu, %llu)", sep, k, (unsigned long long) r->reads[k][0], (unsigned long long) r->reads[k][1]);
            sep = ", ";
        }
        fputs("]", stderr);
    }
    fputc('\n', stderr);
}

/* Stores::refuse_paged: a refusal, which reads as 0 like an absent key, said on stderr. */
static void loft_pg_refuse(loft_cx *cx, const char *path, const char *reason) {
    fprintf(stderr, "store loader: refusing %s — %s; loaded NOTHING (a refusal, not an absent key)\n", path, reason);
    loft_pg_record(cx, path, reason);
}

#ifdef LOFT_NET
static int loft_net_gate(loft_cx *cx, const char *u, const loft_sidecar *sc, const char *who, long *recorded, int convert);
#endif

/* What every loader does before it reads (layout_gate_ok, PageSource::open, the store's
 * recorded type, then the refusal the emitter found): 1 with the reader open, else 0.  A URL is
 * gated by its fetched sidecar (`check_sidecar`) and read by range. */
static int loft_pg_begin(loft_cx *cx, loft_pg *r, loft_ref local, loft_str path, const loft_sidecar *sc, const char *refusal) {
    memset(r, 0, sizeof *r);
    if (local.store_nr == 0xFFFF || local.store_nr >= cx->nstores) return 0;
    char *p = loft_cpath(cx, path, 0);
    int url = loft_pg_is_url(cx, p);
    if (url) loft_pg_note_plain_http(p);
    if (!url && loft_path_refused(cx, path)) {
        free(p);
        return 0;
    }
    uint16_t known = LOFT_KNOWN(cx->stores[local.store_nr]);
    char err[1100] = "";
    cx->gate_paged = 1;
    cx->gate_trie_v1 = 0;
    cx->gate_legacy_nul = 0;
    cx->gate_lost = 0;
#ifdef LOFT_NET
    int ok = known == 0xFFFF || (url ? loft_net_gate(cx, p, sc, 0, 0, 0) : loft_image_gate(cx, p, sc, 0, 0));
#else
    int ok = known == 0xFFFF || (!url && loft_image_gate(cx, p, sc, 0, 0));
    if (url && !ok) loft_pg_refuse(cx, p, "this build has no HTTP transport, so it cannot range-read it");
#endif
    cx->gate_paged = 0;
    if (ok && !loft_pg_open(cx, r, p, err, sizeof err)) {
        /* The open's own reason after the loader's line when it gave one (a size this build
         * cannot address, the connection error): the program reads it from store_lazy_error. */
        char why[1200];
        snprintf(why, sizeof why, "it cannot be opened as a paged source%s%s", err[0] ? ": " : "", err);
        loft_pg_refuse(cx, p, why);
        ok = 0;
    } else if (ok && known == 0xFFFF) {
        loft_pg_refuse(cx, p, "the target collection's store has no recorded type");
        ok = 0;
    } else if (ok && refusal) {
        loft_pg_refuse(cx, p, refusal);
        ok = 0;
    }
    r->lost = cx->gate_lost;
    cx->gate_lost = 0;
    if (!ok) loft_pg_close(cx, r);
    else {
        r->trie_v1 = cx->gate_trie_v1;
        r->legacy_nul = cx->gate_legacy_nul;
        r->path = p;
        p = 0;
    }
    free(p);
    return ok;
}

/* paged_reader::key_compare_reader: the probe against the entry at (rec, pos) — below 0, 0 or
 * above as the probe sorts before, with or after it.  An integer probe reads an integer key by its
 * width, a text probe a text key; any other pairing sorts after, so it never matches. */
static int loft_pg_key_cmp(loft_cx *cx, loft_pg *r, const loft_kv *kv, int n, uint32_t rec, uint32_t pos, const loft_key *keys) {
    for (int i = 0; i < n; i++) {
        const loft_key *k = &keys[i];
        int t = k->type < 0 ? -k->type : k->type, c;
        uint32_t p = pos + k->pos;
        if (kv[i].kind == LOFT_KV_INT && (t == 1 || t == 2 || (t >= 8 && t <= 12))) {
            int64_t v = loft_pg_field_value(cx, r, rec, p, k);
            c = kv[i].i < v ? -1 : kv[i].i > v;
        } else if (kv[i].kind == LOFT_KV_TEXT && t == 6) {
            loft_str e = loft_pg_text_at(cx, r, loft_pg_u32(cx, r, rec, p));
            r->krec = UINT32_MAX;
            c = loft_str_cmp(cx, kv[i].s, e);
            c = c < 0 ? -1 : c > 0;
        } else {
            return 1;
        }
        if (c != 0) return k->type < 0 ? -c : c;
    }
    return 0;
}

/* paged_reader::entry_at: where an arena table's slot puts its entry; a slot naming a record
 * (a table that borrows them) is that record's payload. */
static void loft_pg_entry_at(loft_cx *cx, loft_pg *r, uint32_t claim, uint32_t slot, uint32_t stride, uint32_t *rec, uint32_t *pos) {
    uint32_t k, off;
    *rec = *pos = 0;
    if (stride == 0 || (slot & LOFT_H_SLOT_RECORD)) {
        *rec = slot & ~LOFT_H_SLOT_RECORD;
        *pos = 8;
        return;
    }
    uint32_t dir = loft_pg_u32(cx, r, claim, LOFT_AR_DIR_FLD), dir_words = loft_pg_record_extent(cx, r, dir);
    if (dir_words == 0) return;
    loft_ar_locate(cx, slot, stride, &k, &off);
    if (k >= (dir_words - 1) * 2) return;
    uint32_t chunk = loft_pg_u32(cx, r, dir, LOFT_AR_DIR0 + 4 * k);
    if (chunk != 0) {
        *rec = chunk;
        *pos = off;
    }
}

/* A hash of the image, as its table says it is laid out. */
typedef struct {
    uint32_t claim, sb, stride, elms, places;
    int narrow, inl, dense;
    uint64_t seed;
} loft_pg_table;

/* The table at `(root_rec, root_pos)`; 0 when the image does not hold one whole. */
static int loft_pg_hash_table(loft_cx *cx, loft_pg *r, uint32_t root_rec, uint32_t root_pos, loft_pg_table *h) {
    uint32_t claim = h->claim = loft_pg_u32(cx, r, root_rec, root_pos), room = loft_pg_record_extent(cx, r, claim);
    if (room < LOFT_H_RESERVED) return 0;
    uint32_t flags = loft_pg_u32(cx, r, claim, LOFT_H_STRIDE_FLD);
    /* `(S-Inline)`: a narrow inline table's bucket is 4 bytes, a tag byte above the entry number. */
    h->narrow = (flags & LOFT_H_NARROW) != 0;
    h->sb = (flags & LOFT_H_TAGGED) && !h->narrow ? 8 : LOFT_H_SLOT_BYTES;
    h->stride = flags & LOFT_H_STRIDE_MASK;
    h->inl = (flags & LOFT_H_INLINE) != 0;
    h->dense = (flags & LOFT_H_DENSE) != 0;
    h->elms = h->inl ? 1u << ((flags >> LOFT_H_COUNT_SHIFT) & 31) : loft_h_slots_in(cx, room - LOFT_H_RESERVED, h->sb);
    h->places = h->dense ? loft_h_inline_capacity(cx, h->elms) : h->elms;
    /* An inline table's count comes from its flags: its buckets and entries must fit the record.
     * A dense one keeps entry number `slot` (`(S-Inline)`); one written before, at its bucket. */
    if (h->inl && LOFT_H_BUCKET0 + (uint64_t) h->elms * h->sb + (uint64_t) h->places * h->stride > (uint64_t) room * 8) return 0;
    h->seed = (uint64_t) loft_pg_i64(cx, r, claim, LOFT_H_SEED_FLD);
    return 1;
}

/* Where the entry that bucket `index` names as `slot` lies: its record, 0 for none. */
static uint32_t loft_pg_hash_place(loft_cx *cx, loft_pg *r, const loft_pg_table *h, uint32_t index, uint32_t slot, uint32_t *pos) {
    uint32_t rec = 0;
    *pos = 0;
    if (!h->inl) {
        loft_pg_entry_at(cx, r, h->claim, slot, h->stride, &rec, pos);
    } else if (slot != LOFT_H_TOMB && !(h->dense && slot > h->places)) {
        rec = h->claim;
        *pos = h->dense ? loft_h_inline_pos(cx, loft_h_ent0(cx, h->elms, h->sb), slot, h->stride)
                        : loft_h_ent0(cx, h->elms, h->sb) + index * h->stride;
    }
    return rec;
}

/* paged_reader::find_hash_entry: hash::find over the image (`@FR-S-Digest`, `@FR-S-Probe`) — the
 * entry's record and byte position, 0 when the key is absent. */
static uint32_t loft_pg_hash_find(loft_cx *cx, loft_pg *r, uint32_t root_rec, uint32_t root_pos, const loft_kv *kv, int n,
                                  const loft_key *keys, uint32_t *pos_out) {
    loft_pg_table h;
    uint32_t rec, pos;
    if (!loft_pg_hash_table(cx, r, root_rec, root_pos, &h)) return 0;
    uint32_t index = loft_h_home(cx, loft_kv_digest(cx, kv, n, h.seed), h.elms);
    uint32_t slot = loft_h_bucket_seq(loft_pg_u32(cx, r, h.claim, LOFT_H_BUCKET0 + index * h.sb), h.narrow);
    for (uint32_t i = 0; i < h.elms; i++) {
        if (slot == 0) return 0;
        rec = loft_pg_hash_place(cx, r, &h, index, slot, &pos);
        if (rec != 0 && loft_pg_key_cmp(cx, r, kv, n, rec, pos, keys) == 0) {
            *pos_out = pos;
            return rec;
        }
        index = (index + 1) % h.elms;
        slot = loft_h_bucket_seq(loft_pg_u32(cx, r, h.claim, LOFT_H_BUCKET0 + index * h.sb), h.narrow);
    }
    return 0;
}

/* What the lookups of `n` keys in a hash will read, fetched ahead of them (`loft_pg_warm`): the bucket
 * of each, which its digest gives; then the entry each bucket names; then the text a key is compared by. */
static void loft_pg_warm_keys(loft_cx *cx, loft_pg *r, uint32_t root_rec, uint32_t root_pos, const loft_kv *kv, loft_word n,
                              const loft_key *keys, int nk) {
    loft_pg_table h;
    if (!r->url || n < 2 || !loft_pg_hash_table(cx, r, root_rec, root_pos, &h) || h.elms == 0) return;
    loft_pg_spans s = { 0, 0, 0 };
    for (loft_word i = 0; i < n; i++) {
        uint32_t index = loft_h_home(cx, loft_kv_digest(cx, &kv[i], 1, h.seed), h.elms);
        loft_pg_span_add(cx, &s, (uint64_t) h.claim * 8 + LOFT_H_BUCKET0 + (uint64_t) index * h.sb, h.sb);
    }
    loft_pg_warm(cx, r, &s);
    size_t buckets = s.n;
    for (size_t i = 0; i < buckets; i++) {
        uint32_t index = (uint32_t) ((s.p[i].off - (uint64_t) h.claim * 8 - LOFT_H_BUCKET0) / h.sb), pos;
        uint32_t slot = loft_h_bucket_seq(loft_pg_u32(cx, r, h.claim, LOFT_H_BUCKET0 + index * h.sb), h.narrow);
        uint32_t rec = slot == 0 ? 0 : loft_pg_hash_place(cx, r, &h, index, slot, &pos);
        s.p[i] = (loft_pg_span) { rec ? (uint64_t) rec * 8 + pos : 0, rec ? (h.stride < 8 ? 8 : h.stride) : 0 };
    }
    loft_pg_warm(cx, r, &s);
    if (nk > 0 && keys[0].type == 6) {
        for (size_t i = 0; i < buckets; i++) {
            if (s.p[i].len == 0) continue;
            uint32_t text;
            loft_pg_read(cx, r, s.p[i].off + keys[0].pos, &text, 4);
            s.p[i] = (loft_pg_span) { (uint64_t) text * 8, text ? 8 : 0 };
        }
        loft_pg_warm(cx, r, &s);
    }
    free(s.p);
}

/* paged_reader::trie_find_rec: the record whose text key is `key`, by one descent; 0 for none. */
static uint32_t loft_pg_trie_find(loft_cx *cx, loft_pg *r, uint32_t root_rec, uint32_t root_pos, loft_str key, const loft_key *keys) {
    if (keys[0].type != 6) return 0;
    uint32_t t = loft_pg_tree(cx, r, root_rec, root_pos);
    if (t == 0) return 0;
    loft_rx_key probe;
    memset(&probe, 0, sizeof probe);
    probe.keys = keys;
    probe.nk = 1;
    probe.text = 1;
    probe.bytes = (const uint8_t *) key.p;
    probe.len = key.len;
    /* A token-1 image filed its null key in the tree, as the one byte its null text was. */
    if (r->trie_v1 && loft_str_is_null(cx, key)) {
        probe.bytes = (const uint8_t *) "";
        probe.len = 1;
    }
    /* A null key is filed in the slot ahead of the tree (`@FR-Col-Trie`); a token-1 image has
     * none, and reads its keys raw. */
    if (!r->trie_v1 && loft_rx_null_key(cx, probe.bytes, probe.len)) {
        uint32_t w = loft_pg_u32(cx, r, t, LOFT_RX_SLOT);
        return (w & LOFT_RX_SLOT_TAG) ? w & ~LOFT_RX_SLOT_TAG : 0;
    }
    loft_rx_text_bits(cx, &probe, !r->trie_v1);
    return loft_prx_get(cx, r, t, &probe);
}

/* The copy (Stores::copy_flat_subrecord): a string or a vector of scalars — no pointers inside —
 * claimed as long as its LENGTH needs, never its source's spare capacity, its bytes from @4.
 * 0, an absent field, for a source the image does not hold whole or whose length runs past it,
 * and for a `text` whose bytes are not UTF-8 (`@FR-S-Sound`, as the whole-image walk refuses it). */
static uint32_t loft_pg_copy_flat(loft_cx *cx, loft_pg *r, uint16_t store_nr, uint32_t src, uint32_t esize, int text) {
    uint32_t len, ssz = loft_pg_head(cx, r, src, &len), want;
    if (ssz == 0) return 0;
    if (esize > 0 && 8 + (uint64_t) len * esize > (uint64_t) ssz * 8) return 0;
    /* PagedReader::take: each record has one holder (`@FR-S-Sound`), so an entry's copies
     * together take no more than the image holds. */
    r->taken += ((uint64_t) len * esize + 7) / 8 + 1;
    if (r->taken * 8 > r->size) return 0;
    want = ssz;
    if (esize > 0) {
        uint64_t words = (8 + (uint64_t) len * esize + 7) / 8;
        if (words < ssz) want = (uint32_t) words;
    }
    size_t body = want * 8 > 4 ? (size_t) want * 8 - 4 : 0;
    uint8_t *buf = (uint8_t *) malloc(body ? body : 1);
    if (!buf) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_pg_read(cx, r, (uint64_t) src * 8 + 4, buf, body);
    if (text && !loft_utf8_valid(cx, buf + 4, len)) {
        free(buf);
        return 0;
    }
    loft_store_t *s = &cx->stores[store_nr];
    uint32_t nrec = loft_st_claim(cx, s, want < 2 ? 2 : want);
    loft_zero_fill(cx, s, nrec);
    for (uint32_t at = 4; at + 4 <= want * 8; at += 4) {
        uint32_t w;
        memcpy(&w, buf + at - 4, 4);
        loft_set_u32(cx, s, nrec, at, w);
    }
    free(buf);
    return nrec;
}

static uint32_t loft_pg_copy_vector(loft_cx *cx, loft_pg *r, const loft_tdesc *T, uint16_t store_nr, uint32_t src, uint16_t elem);

/* Stores::relocate_ptr_fields: the pointers of a struct of type `tp`, its bytes already copied to
 * byte `dst_fb` of `dst_rec`, each copied into the local store — a string or a vector of
 * scalars flat, a nested struct field by field, an enum by the variant it holds, a vector of
 * structs element by element.  The
 * source pointer is read from the local copy, which holds the image's own words. */
static void loft_pg_relocate(loft_cx *cx, loft_pg *r, const loft_tdesc *T, uint16_t store_nr, uint32_t dst_rec, uint32_t dst_fb,
                             uint16_t tp) {
    const loft_tdesc *d = &T[tp];
    if (d->kind != LOFT_T_STRUCT) return;
    /* The handle a `File` of the image names is not this program's (`@FR-H-Handle`). */
    if (d->file == 2) loft_set_u32(cx, &cx->stores[store_nr], dst_rec, dst_fb + 28, 0x80000000u);
    for (uint32_t i = 0; i < d->n; i++) {
        const loft_fld *f = &d->fields[i];
        const loft_tdesc *ft = &T[f->type];
        uint32_t at = dst_fb + f->pos, sub, nrec;
        if (ft->kind == LOFT_T_TEXT || (ft->kind == LOFT_T_VECTOR && T[ft->elem].kind == LOFT_T_SCALAR)) {
            sub = loft_u32(cx, &cx->stores[store_nr], dst_rec, at);
            /* An image before sidecar version 3 may hold a null text as a NUL record: it lands
             * as the unset handle (`@FR-L-Null-Text`). */
            if (sub != 0 && ft->kind == LOFT_T_TEXT && r->legacy_nul &&
                loft_str_is_null(cx, loft_pg_text_at(cx, r, sub))) {
                loft_set_u32(cx, &cx->stores[store_nr], dst_rec, at, 0);
            } else if (sub != 0 && sub != 0xFFFFFFFFu) {
                nrec = loft_pg_copy_flat(cx, r, store_nr, sub, ft->kind == LOFT_T_TEXT ? 1 : T[ft->elem].size, ft->kind == LOFT_T_TEXT);
                loft_set_u32(cx, &cx->stores[store_nr], dst_rec, at, nrec);
            }
        } else if (ft->kind == LOFT_T_STRUCT) {
            loft_pg_relocate(cx, r, T, store_nr, dst_rec, at, f->type);
        } else if (ft->kind == LOFT_T_SCALAR && ft->enum_top) {
            /* A plain enum's byte that names no variant reads as null (`@FR-S-Paged`). */
            uint8_t *b = loft_at(cx, &cx->stores[store_nr], dst_rec, at);
            if (*b != 255 && *b > ft->enum_top) *b = 0;
        } else if (ft->kind == LOFT_T_ENUM) {
            /* An enum: its tag byte (1 is the first variant, 0 null), and a struct-enum
             * variant's payload at the same position, as `copy_claims` walks it; a tag that
             * names no variant reads as null. */
            uint8_t *b = loft_at(cx, &cx->stores[store_nr], dst_rec, at);
            int e = (int) *b - 1;
            if (e >= 0 && e < (int) ft->n && ft->variants[e] != 0xFFFF)
                loft_pg_relocate(cx, r, T, store_nr, dst_rec, at, ft->variants[e]);
            else if (*b != 255 && e >= (int) ft->n) *b = 0;
        } else if (ft->kind == LOFT_T_VECTOR) {
            sub = loft_u32(cx, &cx->stores[store_nr], dst_rec, at);
            if (sub != 0 && sub != 0xFFFFFFFFu) {
                nrec = loft_pg_copy_vector(cx, r, T, store_nr, sub, ft->elem);
                loft_set_u32(cx, &cx->stores[store_nr], dst_rec, at, nrec);
            }
        }
    }
}

/* Stores::collect_sub_records: where in the image each string and vector lies that a struct of type `tp`
 * points at, its bytes already copied to byte `fb` of `rec`: what `loft_pg_relocate` reads next. */
static void loft_pg_heads(loft_cx *cx, const loft_tdesc *T, uint16_t store_nr, uint32_t rec, uint32_t fb, uint16_t tp, loft_pg_spans *out) {
    const loft_tdesc *d = &T[tp];
    if (d->kind != LOFT_T_STRUCT) return;
    for (uint32_t i = 0; i < d->n; i++) {
        const loft_tdesc *ft = &T[d->fields[i].type];
        uint32_t at = fb + d->fields[i].pos;
        if (ft->kind == LOFT_T_STRUCT) {
            loft_pg_heads(cx, T, store_nr, rec, at, d->fields[i].type, out);
        } else if (ft->kind == LOFT_T_ENUM) {
            int e = (int) *(uint8_t *) loft_at(cx, &cx->stores[store_nr], rec, at) - 1;
            if (e >= 0 && e < (int) ft->n && ft->variants[e] != 0xFFFF) loft_pg_heads(cx, T, store_nr, rec, at, ft->variants[e], out);
        } else if (ft->kind == LOFT_T_TEXT || ft->kind == LOFT_T_VECTOR) {
            uint32_t sub = loft_u32(cx, &cx->stores[store_nr], rec, at);
            if (sub != 0 && sub != 0xFFFFFFFFu) loft_pg_span_add(cx, out, (uint64_t) sub * 8, 8);
        }
    }
}

/* Stores::copy_vector_of_struct: the elements' bytes flat, then each element's pointers. */
static uint32_t loft_pg_copy_vector(loft_cx *cx, loft_pg *r, const loft_tdesc *T, uint16_t store_nr, uint32_t src, uint16_t elem) {
    uint32_t esize = T[elem].size;
    uint32_t nrec = loft_pg_copy_flat(cx, r, store_nr, src, esize, 0);
    uint32_t length = loft_pg_u32(cx, r, src, 4);
    if (esize == 0 || nrec == 0) return nrec;
    if (r->url) {
        loft_pg_spans heads = { 0, 0, 0 };
        for (uint32_t i = 0; i < length; i++) loft_pg_heads(cx, T, store_nr, nrec, 8 + i * esize, elem, &heads);
        loft_pg_warm(cx, r, &heads);
        free(heads.p);
    }
    for (uint32_t i = 0; i < length; i++) loft_pg_relocate(cx, r, T, store_nr, nrec, 8 + i * esize, elem);
    return nrec;
}

#ifdef LOFT_UPGRADE
/* The entry of type `tp` at `at`, just read, given what the null it holds owes; 0, refused. */
static int loft_pg_lost_fill(loft_cx *cx, loft_pg *r, loft_ref at, uint16_t tp) {
    loft_ub why = { 0, 0, 0 };
    int ok = loft_lost_fill(cx, (const loft_lost *) r->lost, r->path, at, tp, &why);
    if (!ok) loft_pg_refuse(cx, r->path, loft_ub_str(cx, &why));
    loft_ub_free(cx, &why);
    return ok;
}
#endif

/* Stores::paged_nulls_fill: can every entry of `at`, each a record and the place in it, be given
 * what it needs?  Asked before the first is filed, of copies in a store of their own; 0, refused by
 * the field's name, where one cannot. */
static int loft_pg_nulls_fill(loft_cx *cx, loft_pg *r, const loft_tdesc *T, const loft_u32s *at, uint16_t content) {
#ifdef LOFT_UPGRADE
    const loft_lost *lost = (const loft_lost *) r->lost;
    if (!lost || !loft_lost_refusable(lost)) return 1;
    uint32_t bytes = T[content].size, words = (8 + bytes + 7) / 8;
    uint16_t nr = loft_store_scratch(cx, words);
    int fits = 1;
    uint8_t *buf = (uint8_t *) malloc((size_t) bytes + 4);
    if (!buf) { fputs("loft: out of memory\n", stderr); abort(); }
    for (size_t i = 0; fits && i + 1 < at->n; i += 2) {
        if (at->p[i] == 0) continue;
        r->taken = 0;
        loft_ref e = { nr, loft_st_claim(cx, &cx->stores[nr], words), 8, 0 };
        loft_zero_fill(cx, &cx->stores[nr], e.rec);
        loft_pg_read(cx, r, (uint64_t) at->p[i] * 8 + at->p[i + 1], buf, bytes);
        memcpy(loft_at(cx, &cx->stores[nr], e.rec, e.pos), buf, bytes);
        loft_pg_relocate(cx, r, T, nr, e.rec, e.pos, content);
        fits = loft_pg_lost_fill(cx, r, e, content);
    }
    free(buf);
    loft_store_drop(cx, nr);
    return fits;
#else
    (void) T;
    (void) at;
    (void) content;
    return 1;
#endif
}

static int loft_pg_nulls_fill_records(loft_cx *cx, loft_pg *r, const loft_tdesc *T, const loft_u32s *found, uint16_t content) {
    loft_u32s at = loft_u32s_new(cx, found->n * 2);
    for (size_t i = 0; i < found->n; i++) {
        loft_u32s_push(cx, &at, found->p[i]);
        loft_u32s_push(cx, &at, 8);
    }
    int fits = loft_pg_nulls_fill(cx, r, T, &at, content);
    free(at.p);
    return fits;
}

/* Stores::copy_entry: the located entry `(src_rec, src_pos)` copied into `local` — a hash entry
 * into a slot the local table hands out, a tree's into a record of its own — its pointers
 * relocated, and filed by the collection's own insert. */
static int loft_pg_copy_entry(loft_cx *cx, loft_pg *r, const loft_tdesc *T, loft_ref local, uint16_t content, const loft_key *keys,
                              int nk, int kind, uint32_t src_rec, uint32_t src_pos) {
    loft_store_t *s = &cx->stores[local.store_nr];
    uint32_t bytes;
    loft_ref e = {0};
    r->taken = 0;
    if (kind == LOFT_PG_HASH) {
        bytes = loft_h_stride_for(cx, T[content].size);
        e = loft_hash_entry(cx, local, T[content].size, T[content].linked);
        if (e.rec == 0) return 0;
    } else {
        uint32_t size = loft_pg_record_extent(cx, r, src_rec);
        /* A record with less room than its element takes is not an entry (`@FR-S-Paged`). */
        if ((uint64_t) size * 8 < 8 + (uint64_t) (T[content].size ? T[content].size : 1)) return 0;
        e.store_nr = local.store_nr;
        e.rec = loft_st_claim(cx, s, size);
        e.pos = 8;
        loft_zero_fill(cx, s, e.rec);
        bytes = size * 8 - 8;
    }
    uint8_t *buf = (uint8_t *) malloc(bytes ? bytes : 1);
    if (!buf) { fputs("loft: out of memory\n", stderr); abort(); }
    loft_pg_read(cx, r, (uint64_t) src_rec * 8 + src_pos, buf, bytes);
    for (uint32_t off = 0; off + 4 <= bytes; off += 4) {
        uint32_t w;
        memcpy(&w, buf + off, 4);
        loft_set_u32(cx, s, e.rec, e.pos + off, w);
    }
    free(buf);
    loft_pg_relocate(cx, r, T, local.store_nr, e.rec, e.pos, content);
#ifdef LOFT_UPGRADE
    /* A null the stored field had room for and this one has not becomes the default, before the
     * entry is filed under its key. */
    if (r->lost && !loft_pg_lost_fill(cx, r, e, content)) return 0;
#endif
    if (kind == LOFT_PG_HASH) (void) loft_h_add(cx, local, e, keys, nk);
    else loft_rx_add(cx, local, e.rec, keys, nk, kind == LOFT_PG_TRIE);
    return 1;
}

/* Stores::locate_one: one key's entry — a hash's by its digest, a trie's by its text — as its
 * record, 0 where the key is absent, and the place in it. */
static uint32_t loft_pg_locate_one(loft_cx *cx, loft_pg *r, loft_ref local, const loft_key *keys, int kind, const loft_kv *kv,
                                   uint32_t *at) {
    uint32_t rec = 0, pos = 0;
    if (kind == LOFT_PG_HASH) {
        rec = loft_pg_hash_find(cx, r, local.rec, local.pos, kv, 1, keys, &pos);
    } else if (kind == LOFT_PG_TRIE && kv->kind == LOFT_KV_TEXT) {
        rec = loft_pg_trie_find(cx, r, local.rec, local.pos, kv->s, keys);
        pos = 8;
    }
    *at = pos;
    return rec;
}

/* store_load_key / store_load_keys / store_load_key_text / store_load_keys_text: each key's
 * entry, through one reader; the count found.  `label` names the call in the loader stats — the
 * single text key's line names its key, as the interpreter's does — and 0 says nothing. */
static loft_word loft_pg_load_keys_as(loft_cx *cx, const loft_tdesc *T, loft_ref local, loft_str path, const loft_sidecar *sc,
                                    const char *refusal, uint16_t content, const loft_key *keys, int nk, int kind,
                                    const loft_kv *kv, loft_word n, const char *label) {
    loft_pg r;
    int64_t loaded = 0;
    if (!loft_pg_begin(cx, &r, local, path, sc, refusal)) return 0;
    loft_u32s at = loft_u32s_new(cx, (size_t) n * 2);
    if (kind == LOFT_PG_HASH) loft_pg_warm_keys(cx, &r, local.rec, local.pos, kv, n, keys, nk);
    for (int64_t i = 0; i < n; i++) {
        uint32_t pos;
        loft_u32s_push(cx, &at, loft_pg_locate_one(cx, &r, local, keys, kind, &kv[i], &pos));
        loft_u32s_push(cx, &at, pos);
    }
    if (loft_pg_nulls_fill(cx, &r, T, &at, content))
        for (size_t i = 0; i < at.n; i += 2)
            loaded += at.p[i] != 0 && loft_pg_copy_entry(cx, &r, T, local, content, keys, nk, kind, at.p[i], at.p[i + 1]);
    free(at.p);
    if (label) {
        char head[256];
        if (strcmp(label, "store_load_key_text") == 0 && n == 1 && kv[0].kind == LOFT_KV_TEXT)
            snprintf(head, sizeof head, "%s: key=\"%.*s\" found=%s", label, (int) (kv[0].s.len > 128 ? 128 : kv[0].s.len),
                     kv[0].s.p, loaded ? "true" : "false");
        else
            snprintf(head, sizeof head, "%s: asked=%lld loaded=%lld", label, (long long) n, (long long) loaded);
        loft_pg_stats(cx, &r, head, strcmp(label, "store_load_key_text") == 0 && n == 1 ? 1 : 2);
    }
    loft_pg_close(cx, &r);
    return loaded;
}

/* store_load_key / store_load_key_text: one key, the text form saying its stats line. */
static int64_t loft_pg_load_keys(loft_cx *cx, const loft_tdesc *T, loft_ref local, loft_str path, const loft_sidecar *sc,
                                 const char *refusal, uint16_t content, const loft_key *keys, int nk, int kind,
                                 const loft_kv *kv, int64_t n) {
    const char *label = n == 1 && kv[0].kind == LOFT_KV_TEXT ? "store_load_key_text" : 0;
    return loft_pg_load_keys_as(cx, T, local, path, sc, refusal, content, keys, nk, kind, kv, n, label);
}

/* The keys of a `vector<integer>` or a `vector<text>` argument (Stores::int_vector, str_vector),
 * malloc'd; a text key views the vector's own string. */
static loft_kv *loft_pg_key_list(loft_cx *cx, loft_ref v, int text, int64_t *n) {
    loft_store_t *s = loft_store_of(cx, v);
    uint32_t inner = v.rec == 0 ? 0 : loft_u32(cx, s, v.rec, v.pos);
    uint32_t len = inner == 0 ? 0 : loft_u32(cx, s, inner, 4);
    loft_kv *kv = (loft_kv *) malloc(((size_t) len + 1) * sizeof(loft_kv));
    if (!kv) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint32_t i = 0; i < len; i++) {
        if (text) {
            kv[i] = loft_kv_text(cx, loft_store_str(cx, s, loft_u32(cx, s, inner, 8 + i * 4)));
        } else {
            int64_t x;
            memcpy(&x, loft_at(cx, s, inner, 8 + i * 8), 8);
            kv[i] = loft_kv_int(cx, x);
        }
    }
    *n = len;
    return kv;
}

static int64_t loft_pg_load_key_list(loft_cx *cx, const loft_tdesc *T, loft_ref local, loft_str path, const loft_sidecar *sc,
                                     const char *refusal, uint16_t content, const loft_key *keys, int nk, int kind,
                                     loft_ref list, int text) {
    int64_t n;
    loft_kv *kv = loft_pg_key_list(cx, list, text, &n);
    loft_word got = loft_pg_load_keys_as(cx, T, local, path, sc, refusal, content, keys, nk, kind, kv, n,
                                       text ? "store_load_keys_text" : "store_load_keys");
    free(kv);
    return got;
}

/* store_load_prefix (Stores::load_prefix): every entry of a trie whose key starts with `pre`, the
 * walk capped at `limit` (a negative one: no cap); the count loaded. */
static int64_t loft_pg_load_prefix(loft_cx *cx, const loft_tdesc *T, loft_ref local, loft_str path, const loft_sidecar *sc,
                                   const char *refusal, uint16_t content, const loft_key *keys, int nk, loft_str pre,
                                   int64_t limit) {
    loft_pg r;
    int64_t loaded = 0;
    if (!loft_pg_begin(cx, &r, local, path, sc, refusal)) return 0;
    uint32_t t = keys[0].type == 6 ? loft_pg_tree(cx, &r, local.rec, local.pos) : 0;
    if (t != 0) {
        loft_u32s found = loft_u32s_new(cx, 16);
        loft_prx_prefix_walk(cx, &r, t, keys, pre, limit < 0 ? SIZE_MAX : (size_t) limit, &found);
        size_t n = loft_pg_nulls_fill_records(cx, &r, T, &found, content) ? found.n : 0;
        for (size_t i = 0; i < n; i++) loaded += loft_pg_copy_entry(cx, &r, T, local, content, keys, nk, LOFT_PG_TRIE, found.p[i], 8);
        free(found.p);
    }
    char head[256];
    snprintf(head, sizeof head, "store_load_prefix: \"%.*s\" limit=%lld loaded=%lld", (int) (pre.len > 128 ? 128 : pre.len), pre.p,
             (long long) limit, (long long) loaded);
    loft_pg_stats(cx, &r, head, 0);
    loft_pg_close(cx, &r);
    return loaded;
}

/* store_load_box (Stores::load_box): every entry of a spatial index inside the closed box between
 * two corners, the walk capped at `limit`; the count loaded. */
static int64_t loft_pg_load_box_kv(loft_cx *cx, const loft_tdesc *T, loft_ref local, loft_str path, const loft_sidecar *sc,
                                   const char *refusal, uint16_t content, const loft_key *keys, int nk,
                                   const loft_kv *f, int64_t nf, const loft_kv *t, int64_t nt, int64_t limit,
                                   const char *type_name, int stats) {
    loft_pg r;
    int64_t loaded = 0;
    if (!loft_pg_begin(cx, &r, local, path, sc, refusal)) return 0;
    if (nf < nk || nt < nk) {
        char why[256];
        snprintf(why, sizeof why,
                 "the box has %lld and %lld coordinates but `%s` has %d axes — a corner must name every one of them",
                 (long long) nf, (long long) nt, type_name, nk);
        char *p = loft_cpath(cx, path, 0);
        loft_pg_refuse(cx, p, why);
        free(p);
    } else {
        int text = 0;
        for (int a = 0; a < nk; a++) text |= keys[a].type == 6;
        uint32_t tree = nk > 0 && nk <= LOFT_RX_MAX_AXES && !text ? loft_pg_tree(cx, &r, local.rec, local.pos) : 0;
        if (tree != 0) {
            int64_t fa[LOFT_RX_MAX_AXES], ta[LOFT_RX_MAX_AXES];
            uint64_t qlo[LOFT_RX_MAX_AXES] = { 0, 0, 0 }, qhi[LOFT_RX_MAX_AXES] = { 0, 0, 0 };
            for (int a = 0; a < nk; a++) {
                fa[a] = f[a].i;
                ta[a] = t[a].i;
            }
            loft_rx_corners(cx, nk, fa, ta, qlo, qhi);
            loft_u32s found = loft_u32s_new(cx, 16);
            loft_prx_box_walk(cx, &r, tree, keys, nk, qlo, qhi, limit < 0 ? SIZE_MAX : (size_t) limit, &found);
            size_t n = loft_pg_nulls_fill_records(cx, &r, T, &found, content) ? found.n : 0;
            for (size_t i = 0; i < n; i++)
                loaded += loft_pg_copy_entry(cx, &r, T, local, content, keys, nk, LOFT_PG_RADIX, found.p[i], 8);
            free(found.p);
        }
    }
    if (stats) {
        char head[512];
        int at = snprintf(head, sizeof head, "store_load_box: [");
        for (loft_word a = 0; a < nf && at < 400; a++) at += snprintf(head + at, sizeof head - at, "%s%lld", a ? ", " : "", (long long) f[a].i);
        at += snprintf(head + at, sizeof head - at, "]..[");
        for (loft_word a = 0; a < nt && at < 450; a++) at += snprintf(head + at, sizeof head - at, "%s%lld", a ? ", " : "", (long long) t[a].i);
        snprintf(head + at, sizeof head - at, "] limit=%lld loaded=%lld", (long long) limit, (long long) loaded);
        loft_pg_stats(cx, &r, head, 0);
    }
    loft_pg_close(cx, &r);
    return loaded;
}

static int64_t loft_pg_load_box(loft_cx *cx, const loft_tdesc *T, loft_ref local, loft_str path, const loft_sidecar *sc,
                                const char *refusal, uint16_t content, const loft_key *keys, int nk, loft_ref from,
                                loft_ref till, int64_t limit, const char *type_name) {
    int64_t nf, nt;
    loft_kv *f = loft_pg_key_list(cx, from, 0, &nf), *t = loft_pg_key_list(cx, till, 0, &nt);
    loft_word loaded = loft_pg_load_box_kv(cx, T, local, path, sc, refusal, content, keys, nk, f, nf, t, nt, limit, type_name, 1);
    free(f);
    free(t);
    return loaded;
}

/* store_load_range (Stores::load_range): the entries of a sorted collection with an integer key in
 * [lo, hi] — a binary search to the first, a walk to the last (paged_reader::
 * sorted_range_positions) — built as the local vector in key order, each element's pointers
 * relocated; the count loaded. */
static int64_t loft_pg_load_range(loft_cx *cx, const loft_tdesc *T, loft_ref local, loft_str path, const loft_sidecar *sc,
                                  const char *refusal, uint16_t content, const loft_key *keys, int64_t lo, int64_t hi) {
    loft_pg r;
    uint32_t esize = T[content].size, count = 0;
    if (!loft_pg_begin(cx, &r, local, path, sc, refusal)) return 0;
    uint32_t inner = loft_pg_u32(cx, &r, local.rec, local.pos), words = loft_pg_record_extent(cx, &r, inner);
    uint32_t length = words == 0 ? 0 : loft_pg_u32(cx, &r, inner, 4);
    if (esize != 0 && words != 0 && 8 + (uint64_t) length * esize <= (uint64_t) words * 8) {
        loft_kv klo = loft_kv_int(cx, lo), khi = loft_kv_int(cx, hi);
        uint32_t left = 0, right = length;
        while (left < right) {
            uint32_t mid = left + (right - left) / 2;
            if (loft_pg_key_cmp(cx, &r, &klo, 1, inner, 8 + mid * esize, keys) > 0) left = mid + 1;
            else right = mid;
        }
        loft_u32s at = loft_u32s_new(cx, 16);
        for (uint32_t i = left; i < length; i++) {
            if (loft_pg_key_cmp(cx, &r, &khi, 1, inner, 8 + i * esize, keys) < 0) break;
            loft_u32s_push(cx, &at, 8 + i * esize);
        }
        loft_u32s each = loft_u32s_new(cx, at.n * 2);
        for (size_t i = 0; i < at.n; i++) {
            loft_u32s_push(cx, &each, inner);
            loft_u32s_push(cx, &each, at.p[i]);
        }
        count = loft_pg_nulls_fill(cx, &r, T, &each, content) ? (uint32_t) at.n : 0;
        free(each.p);
        if (count != 0) {
            loft_store_t *s = &cx->stores[local.store_nr];
            uint32_t words = (8 + count * esize + 7) / 8, vec;
            vec = loft_st_claim(cx, s, words < 2 ? 2 : words);
            loft_zero_fill(cx, s, vec);
            loft_set_u32(cx, s, vec, 4, count);
            loft_set_u32(cx, s, local.rec, local.pos, vec);
            for (uint32_t i = 0; i < count; i++) {
                uint32_t dst = 8 + i * esize;
                for (uint32_t b = 0; b + 4 <= esize; b += 4) loft_set_u32(cx, s, vec, dst + b, loft_pg_u32(cx, &r, inner, at.p[i] + b));
                loft_pg_relocate(cx, &r, T, local.store_nr, vec, dst, content);
            }
#ifdef LOFT_UPGRADE
            for (uint32_t i = 0; r.lost && i < count; i++) {
                loft_ref el = { local.store_nr, vec, 8 + i * esize, 0 };
                (void) loft_pg_lost_fill(cx, &r, el, content);
            }
#endif
        }
        free(at.p);
    }
    loft_pg_close(cx, &r);
    return count;
}
