/* ── Store images: a store written to a file and read back (src/database, src/store.rs) ────────
 * loft's own image format: a store's words as they stand, from word 0 (the signature) to past
 * its last live record, then one free block to at least LOFT_IMG_MIN_WORDS — and beside it a
 * `.dschema` sidecar naming the layout and the slot the image's references point into.  An image
 * is written REBUILT (`Stores::persist_copy`): the collection's root copied into a fresh store
 * record by record, its trees laid out for paging, so the live store is left as it was
 * (`@FR-S-Frame`, `@FR-S-Image`, `@FR-S-Sidecar`, `@FR-S-Gate`). */

#define LOFT_IMG_MIN_WORDS 1024u

/* What a converting load needs of the program (`loft_upgrade.h`, @PLN196): its own layout
 * description of the store's root, each `upgrade` routine's `old` struct and the `Release` —
 * the dump with its facts after a `--facts--` line, the type number of every name in it — and
 * its release.  The records are built through the parse table (`loft_up_ptypes`). */
typedef struct loft_upgrade_s {
    const char *desc;
    const char *const *names;
    const uint16_t *types;
    uint32_t n;
    const char *version;
} loft_upgrade;

/* One persisted type's sidecar text (`LayoutIdentity::of_store(..).to_sidecar()`), split where
 * the slot line goes, and the layout the loader gates on (`classify`): the hash and the dump. */
typedef struct {
    uint16_t tp;
    const char *before_slot, *after_slot;
    uint64_t hash;
    const char *dump;
    const char *oldest;
    /* `data_bridge`: the release a store older than `oldest` is sent to (empty: none named). */
    const char *bridge;
    /* The type can hold a stored reference, which a load re-points at its slot (`types` walks it). */
    const loft_tdesc *types;
    /* The type holds a collection whose key order moved (`placement::KEY_ORDER`): an image written
     * before it is converted by a whole load (`loft_rekey_walk` over these `rekey_n` rows). */
    const loft_tdesc *rekey;
    uint32_t rekey_n;
    /* A whole load of an image of another layout converts it (`loft_up_load`); 0 refuses it. */
    const loft_upgrade *up;
} loft_sidecar;

#ifdef LOFT_UPGRADE
/* The converter (`loft_upgrade.h`), and the text buffer its reasons are written in. */
typedef struct { char *p; size_t n, cap; } loft_ub;
static void loft_ub_puts(loft_cx *cx, loft_ub *b, const char *s);
static const char *loft_ub_str(loft_cx *cx, const loft_ub *b);
static void loft_ub_free(loft_cx *cx, loft_ub *b);
static int loft_up_load(loft_cx *cx, loft_ref r, const loft_sidecar *sc, const char *sidecar, uint8_t *bytes, size_t n,
                        const char *what, loft_ub *why);
static uint16_t loft_up_rebuild(loft_cx *cx, uint16_t slot, const loft_sidecar *sc, loft_ub *why);
static int loft_up_fills_null(loft_cx *cx, const loft_sidecar *sc, const char *sidecar);
/* Where an image read page by page holds a null this program's types have no room for
 * (`paged_nulls.rs`). */
typedef struct loft_lost_s loft_lost;
static loft_lost *loft_lost_nulls(loft_cx *cx, const loft_sidecar *sc, const char *sidecar);
static int loft_lost_refusable(const loft_lost *l);
static int loft_lost_fill(loft_cx *cx, const loft_lost *l, const char *path, loft_ref at, uint16_t tp, loft_ub *why);
static void loft_lost_free(loft_cx *cx, loft_lost *l);
#endif

/* ── radix_tree::rtree_relayout: the nodes renumbered in van Emde Boas order ── */

static uint32_t loft_rx_dfs(loft_cx *cx, loft_store_t *s, uint32_t t, uint32_t *out) {
    uint32_t nodes = loft_u32(cx, s, t, LOFT_RX_NODES), n = 0, depth = 0;
    uint32_t *stack = (uint32_t *) malloc(((size_t) nodes + 2) * 4);
    if (!stack) { fputs("loft: out of memory\n", stderr); abort(); }
    int32_t top = loft_rx_top(cx, s, t);
    if (LOFT_RX_NODE(top)) stack[depth++] = LOFT_RX_NODE_ID(top);
    while (depth > 0) {
        uint32_t node = stack[--depth];
        if (n >= nodes) break;
        out[n++] = node;
        for (int dir = 1; dir >= 0; dir--) {
            int32_t c = loft_rx_child(cx, s, t, node, dir);
            if (LOFT_RX_NODE(c) && depth < nodes + 1) stack[depth++] = LOFT_RX_NODE_ID(c);
        }
    }
    free(stack);
    return n;
}

typedef struct { uint32_t *out, n, cap; const uint32_t *heights; } loft_veb;

static void loft_veb_emit(loft_cx *cx, loft_store_t *s, uint32_t t, loft_veb *v, uint32_t root, uint32_t h) {
    if (v->n >= v->cap) return;
    if (h <= 1) {
        v->out[v->n++] = root;
        return;
    }
    uint32_t top_h = (h + 1) / 2, bot_h = h - top_h;
    loft_veb_emit(cx, s, t, v, root, top_h);
    uint32_t *level = (uint32_t *) malloc(((size_t) v->cap + 1) * 4), *next = (uint32_t *) malloc(((size_t) v->cap + 1) * 4);
    if (!level || !next) { fputs("loft: out of memory\n", stderr); abort(); }
    uint32_t nl = 1;
    level[0] = root;
    for (uint32_t step = 0; step < top_h; step++) {
        uint32_t nn = 0;
        for (uint32_t i = 0; i < nl; i++) {
            for (int dir = 0; dir < 2; dir++) {
                int32_t c = loft_rx_child(cx, s, t, level[i], dir);
                if (LOFT_RX_NODE(c)) {
                    if (nn >= v->cap) {
                        free(level);
                        free(next);
                        return;
                    }
                    next[nn++] = LOFT_RX_NODE_ID(c);
                }
            }
        }
        uint32_t *swap = level;
        level = next;
        next = swap;
        nl = nn;
    }
    for (uint32_t i = 0; i < nl; i++) {
        uint32_t b = level[i], hb = v->heights[b];
        loft_veb_emit(cx, s, t, v, b, bot_h < hb ? bot_h : hb);
    }
    free(level);
    free(next);
}

/* radix_tree::rtree_relayout: 0 when the walk does not account for every live node. */
static int loft_rx_relayout(loft_cx *cx, loft_store_t *s, uint32_t t) {
    uint32_t nodes = loft_u32(cx, s, t, LOFT_RX_NODES), len = loft_rx_len(cx, s, t);
    uint32_t *dfs = (uint32_t *) malloc(((size_t) nodes + 2) * 4);
    uint32_t *heights = (uint32_t *) calloc((size_t) nodes + 2, 4);
    uint32_t *order = (uint32_t *) malloc(((size_t) nodes + 2) * 4);
    if (!dfs || !heights || !order) { fputs("loft: out of memory\n", stderr); abort(); }
    uint32_t nd = loft_rx_dfs(cx, s, t, dfs);
    for (uint32_t i = nd; i-- > 0;) {
        uint32_t best = 1;
        for (int dir = 0; dir < 2; dir++) {
            int32_t c = loft_rx_child(cx, s, t, dfs[i], dir);
            if (LOFT_RX_NODE(c) && heights[LOFT_RX_NODE_ID(c)] + 1 > best) best = heights[LOFT_RX_NODE_ID(c)] + 1;
        }
        heights[dfs[i]] = best;
    }
    loft_veb v = { order, 0, nodes, heights };
    int32_t top = loft_rx_top(cx, s, t);
    if (LOFT_RX_NODE(top)) loft_veb_emit(cx, s, t, &v, LOFT_RX_NODE_ID(top), heights[LOFT_RX_NODE_ID(top)]);
    int ok = v.n == (len > 0 ? len - 1 : 0);
    if (ok && v.n == 0) {
        loft_set_u32(cx, s, t, LOFT_RX_NODES, 0);
        loft_set_u32(cx, s, t, LOFT_RX_FREE, 0);
    } else if (ok) {
        uint32_t *new_id = (uint32_t *) calloc((size_t) nodes + 2, 4);
        uint32_t *body = (uint32_t *) malloc((size_t) v.n * 16);
        if (!new_id || !body) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint32_t i = 0; i < v.n; i++) new_id[order[i]] = i + 1;
#define LOFT_RX_MOVED(c) (LOFT_RX_NODE(c) ? -(int32_t) new_id[LOFT_RX_NODE_ID(c)] : (c))
        for (uint32_t i = 0; i < v.n; i++) {
            uint32_t n = order[i], parent = loft_rx_node_parent(cx, s, t, n);
            body[i * 4] = loft_rx_node_bit(cx, s, t, n);
            body[i * 4 + 1] = parent == 0 ? 0 : new_id[parent];
            body[i * 4 + 2] = (uint32_t) LOFT_RX_MOVED(loft_rx_child(cx, s, t, n, 0));
            body[i * 4 + 3] = (uint32_t) LOFT_RX_MOVED(loft_rx_child(cx, s, t, n, 1));
        }
        for (uint32_t i = 0; i < v.n; i++) {
            for (uint32_t w = 0; w < 4; w++) loft_set_u32(cx, s, t, loft_rx_node_off(cx, i + 1) + 4 * w, body[i * 4 + w]);
        }
        loft_set_u32(cx, s, t, LOFT_RX_TOP, (uint32_t) LOFT_RX_MOVED(top));
#undef LOFT_RX_MOVED
        loft_set_u32(cx, s, t, LOFT_RX_NODES, v.n);
        loft_set_u32(cx, s, t, LOFT_RX_FREE, 0);
        free(new_id);
        free(body);
    }
    free(dfs);
    free(heights);
    free(order);
    return ok;
}

/* Stores::type_has_tree: can a value of `tp` hold a spatial or a trie at all? */
static int loft_type_has_tree_seen(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t tp, uint8_t *seen) {
    if (tp >= ntypes || seen[tp]) return 0;
    seen[tp] = 1;
    const loft_tdesc *d = &T[tp];
    switch (d->kind) {
    case LOFT_T_RADIX:
    case LOFT_T_TRIE:
        return 1;
    case LOFT_T_STRUCT:
        for (uint16_t i = 0; i < d->n; i++)
            if (loft_type_has_tree_seen(cx, T, ntypes, d->fields[i].type, seen)) return 1;
        return 0;
    case LOFT_T_ENUM:
        for (uint16_t i = 0; i < d->n; i++)
            if (d->variants[i] != 0xFFFF && loft_type_has_tree_seen(cx, T, ntypes, d->variants[i], seen)) return 1;
        return 0;
    case LOFT_T_VECTOR:
    case LOFT_T_CHILD:
    case LOFT_T_HASH:
    case LOFT_T_INDEX:
    case LOFT_T_ORDERED:
        return loft_type_has_tree_seen(cx, T, ntypes, d->elem, seen);
    default:
        return 0;
    }
}

static int loft_type_has_tree(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t tp, int depth) {
    (void) depth;
    if (tp >= ntypes || ntypes == 0) return 0;
    uint8_t *seen = (uint8_t *) calloc(ntypes, 1);
    if (!seen) return 0;
    int ans = loft_type_has_tree_seen(cx, T, ntypes, tp, seen);
    free(seen);
    return ans;
}

/* Stores::type_is_compactable's `Parts::DbRef` arm: can a value of `tp` hold a stored reference?
 * The image writer's deep copy moves records within one store and rewrites no pointer, so a
 * reference would still name the LIVE store and no reader could load the image.  The Rust
 * writer carries a same-store reference through the converter at the program's own layout
 * (`upgrade_store`, @PLN203 C3), which this runtime does not have yet. */
static int loft_type_has_dbref_seen(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t tp, uint8_t *seen) {
    if (tp >= ntypes || seen[tp]) return 0;
    seen[tp] = 1;
    const loft_tdesc *d = &T[tp];
    switch (d->kind) {
    case LOFT_T_DBREF:
        return 1;
    case LOFT_T_STRUCT:
        for (uint16_t i = 0; i < d->n; i++)
            if (loft_type_has_dbref_seen(cx, T, ntypes, d->fields[i].type, seen)) return 1;
        return 0;
    case LOFT_T_ENUM:
        for (uint16_t i = 0; i < d->n; i++)
            if (d->variants[i] != 0xFFFF && loft_type_has_dbref_seen(cx, T, ntypes, d->variants[i], seen)) return 1;
        return 0;
    case LOFT_T_VECTOR:
    case LOFT_T_CHILD:
    case LOFT_T_HASH:
    case LOFT_T_INDEX:
    case LOFT_T_ORDERED:
    case LOFT_T_RADIX:
    case LOFT_T_TRIE:
        return loft_type_has_dbref_seen(cx, T, ntypes, d->elem, seen);
    default:
        return 0;
    }
}

static int loft_type_has_dbref(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t tp, int depth) {
    (void) depth;
    if (tp >= ntypes || ntypes == 0) return 0;
    uint8_t *seen = (uint8_t *) calloc(ntypes, 1);
    if (!seen) return 0;
    int ans = loft_type_has_dbref_seen(cx, T, ntypes, tp, seen);
    free(seen);
    return ans;
}

/* Stores::relayout_trees' walk (`tree_roots`): every spatial or trie field the value at `r`
 * holds, each laid out where it stands.  `*budget` bounds the walk as the Rust one bounds it. */
static uint32_t loft_relayout_walk(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t tp, loft_ref r, uint32_t *budget) {
    if (*budget == 0 || tp >= ntypes || r.rec == 0) return 0;
    (*budget)--;
    const loft_tdesc *d = &T[tp];
    loft_store_t *s = loft_store_of(cx, r);
    uint32_t done = 0, cur;
    switch (d->kind) {
    case LOFT_T_RADIX:
    case LOFT_T_TRIE:
        cur = loft_u32(cx, s, r.rec, r.pos);
        if (cur != 0 && cur != 0xFFFFFFFFu && loft_rx_relayout(cx, s, cur)) done++;
        return done;
    case LOFT_T_STRUCT:
        for (uint16_t i = 0; i < d->n; i++) {
            if (!T[d->fields[i].type].owns_heap) continue;
            done += loft_relayout_walk(cx, T, ntypes, d->fields[i].type, loft_field(cx, r, d->fields[i].pos), budget);
        }
        return done;
    case LOFT_T_ENUM: {
        int e = (int) *loft_at(cx, s, r.rec, r.pos) - 1;
        if (e >= 0 && e < d->n && d->variants[e] != 0xFFFF) done += loft_relayout_walk(cx, T, ntypes, d->variants[e], r, budget);
        return done;
    }
    case LOFT_T_VECTOR: {
        cur = loft_collection_rec(cx, s, r.rec, r.pos);
        if (cur == 0) return 0;
        uint32_t len = loft_u32(cx, s, cur, 4), size = T[d->elem].size;
        for (uint32_t i = 0; i < len; i++) {
            loft_ref e = { r.store_nr, cur, 8 + i * size, 0 };
            done += loft_relayout_walk(cx, T, ntypes, d->elem, e, budget);
        }
        return done;
    }
    case LOFT_T_CHILD: {
        cur = loft_u32(cx, s, r.rec, r.pos);
        loft_ref e = { r.store_nr, cur, 8, 0 };
        return cur == 0 ? 0 : loft_relayout_walk(cx, T, ntypes, d->elem, e, budget);
    }
    case LOFT_T_HASH: {
        uint32_t n;
        loft_hent *all = loft_h_entries_of(cx, r, &n);
        for (uint32_t i = 0; i < n; i++) done += loft_relayout_walk(cx, T, ntypes, d->elem, all[i].e, budget);
        free(all);
        return done;
    }
    case LOFT_T_INDEX: {
        uint32_t n;
        uint32_t *recs = loft_bt_records(cx, r, &n);
        for (uint32_t i = 0; i < n; i++) {
            loft_ref e = { r.store_nr, recs[i], 8, 0 };
            done += loft_relayout_walk(cx, T, ntypes, d->elem, e, budget);
        }
        free(recs);
        return done;
    }
    case LOFT_T_ORDERED: {
        cur = loft_collection_rec(cx, s, r.rec, r.pos);
        if (cur == 0) return 0;
        for (uint32_t i = 0; i < loft_u32(cx, s, cur, 4); i++) {
            loft_ref e = { r.store_nr, loft_u32(cx, s, cur, 8 + 4 * i), 8, 0 };
            if (e.rec != 0) done += loft_relayout_walk(cx, T, ntypes, d->elem, e, budget);
        }
        return done;
    }
    default:
        return 0;
    }
}

/* `placement::key_orders`: a key part of this kind orders by `@FR-E-NullArg`'s rule since loft#2237
 * — a null `float`, `single` or `text` first — where an image written before put it last (after
 * `""` for a text). */
static int loft_key_reorders(loft_cx *cx, const loft_key *k, int nk) {
    for (int i = 0; i < nk; i++) {
        int t = k[i].type < 0 ? -k[i].type : k[i].type;
        if (t == 3 || t == 4 || t == 6) return 1;
    }
    return 0;
}

/* The entries `idx[0..n)` of a keyed sequence in this build's key order, stable (a merge sort):
 * entry i is the element at byte `base + i * stride` of record `vrec` (`ind` 0), or the record
 * whose number sits there (`ind` 1, its key read at byte 8). */
static int loft_rekey_cmp(loft_cx *cx, loft_store_t *s, uint32_t vrec, uint32_t stride, int ind, uint32_t a, uint32_t b,
                          const loft_key *keys, int nk) {
    uint32_t pa = 8 + a * stride, pb = 8 + b * stride;
    if (!ind) return loft_key_cmp_recs(cx, s, vrec, pa, vrec, pb, keys, nk);
    return loft_key_cmp_recs(cx, s, loft_u32(cx, s, vrec, pa), 8, loft_u32(cx, s, vrec, pb), 8, keys, nk);
}

static void loft_rekey_sort(loft_cx *cx, loft_store_t *s, uint32_t vrec, uint32_t stride, int ind, const loft_key *keys, int nk) {
    uint32_t n = loft_u32(cx, s, vrec, 4);
    if (n < 2) return;
    uint32_t *idx = (uint32_t *) malloc((size_t) n * 4), *tmp = (uint32_t *) malloc((size_t) n * 4);
    uint8_t *buf = (uint8_t *) malloc((size_t) n * stride);
    if (!idx || !tmp || !buf) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint32_t i = 0; i < n; i++) idx[i] = i;
    for (uint32_t w = 1; w < n; w *= 2) {
        for (uint32_t lo = 0; lo < n; lo += 2 * w) {
            uint32_t mid = lo + w < n ? lo + w : n, hi = lo + 2 * w < n ? lo + 2 * w : n, i = lo, j = mid, k = lo;
            while (i < mid && j < hi)
                tmp[k++] = loft_rekey_cmp(cx, s, vrec, stride, ind, idx[j], idx[i], keys, nk) < 0 ? idx[j++] : idx[i++];
            while (i < mid) tmp[k++] = idx[i++];
            while (j < hi) tmp[k++] = idx[j++];
        }
        uint32_t *t = idx;
        idx = tmp;
        tmp = t;
    }
    uint8_t *base = loft_at(cx, s, vrec, 8);
    for (uint32_t i = 0; i < n; i++) memcpy(buf + (size_t) i * stride, base + (size_t) idx[i] * stride, stride);
    memcpy(base, buf, (size_t) n * stride);
    free(idx);
    free(tmp);
    free(buf);
}

/* `@FR-L-Sound` for loft#2237 (STORE_MODEL D30): every `sorted`, `ordered` and `index` the value at
 * `r` holds whose key orders by the moved rule is filed again in this build's order — a sorted's
 * and an ordered's entries sorted where they stand, an index's records added to a fresh tree —
 * after a whole load of an image written in the old one (`UpgradeMap`'s rebuild, for this one
 * change).  The walk is `loft_relayout_walk`'s; `*budget` bounds it the same way. */
static void loft_rekey_walk(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t tp, loft_ref r, uint32_t *budget) {
    if (*budget == 0 || tp >= ntypes || r.rec == 0) return;
    (*budget)--;
    const loft_tdesc *d = &T[tp];
    loft_store_t *s = loft_store_of(cx, r);
    uint32_t cur;
    switch (d->kind) {
    case LOFT_T_STRUCT:
        for (uint16_t i = 0; i < d->n; i++) {
            if (!T[d->fields[i].type].owns_heap) continue;
            loft_rekey_walk(cx, T, ntypes, d->fields[i].type, loft_field(cx, r, d->fields[i].pos), budget);
        }
        return;
    case LOFT_T_ENUM: {
        int e = (int) *loft_at(cx, s, r.rec, r.pos) - 1;
        if (e >= 0 && e < d->n && d->variants[e] != 0xFFFF) loft_rekey_walk(cx, T, ntypes, d->variants[e], r, budget);
        return;
    }
    case LOFT_T_VECTOR: {
        cur = loft_collection_rec(cx, s, r.rec, r.pos);
        if (cur == 0) return;
        uint32_t size = T[d->elem].size;
        /* A `sorted` is a vector row with key parts. */
        if (d->nk && loft_key_reorders(cx, d->keys, d->nk)) loft_rekey_sort(cx, s, cur, size, 0, d->keys, d->nk);
        uint32_t len = loft_u32(cx, s, cur, 4);
        for (uint32_t i = 0; i < len; i++) {
            loft_ref e = { r.store_nr, cur, 8 + i * size, 0 };
            loft_rekey_walk(cx, T, ntypes, d->elem, e, budget);
        }
        return;
    }
    case LOFT_T_CHILD: {
        cur = loft_u32(cx, s, r.rec, r.pos);
        loft_ref e = { r.store_nr, cur, 8, 0 };
        if (cur != 0) loft_rekey_walk(cx, T, ntypes, d->elem, e, budget);
        return;
    }
    case LOFT_T_HASH: {
        uint32_t n;
        loft_hent *all = loft_h_entries_of(cx, r, &n);
        for (uint32_t i = 0; i < n; i++) loft_rekey_walk(cx, T, ntypes, d->elem, all[i].e, budget);
        free(all);
        return;
    }
    case LOFT_T_INDEX: {
        uint32_t n;
        uint32_t *recs = loft_bt_records(cx, r, &n);
        cur = loft_u32(cx, s, r.rec, r.pos);
        if (d->nk && loft_key_reorders(cx, d->keys, d->nk) && cur != 0 && cur != 0xFFFFFFFFu) {
            loft_st_delete(cx, s, cur);
            loft_set_u32(cx, s, r.rec, r.pos, 0);
            for (uint32_t i = 0; i < n; i++) (void) loft_bt_add(cx, r, recs[i], d->keys, d->nk);
        }
        for (uint32_t i = 0; i < n; i++) {
            loft_ref e = { r.store_nr, recs[i], 8, 0 };
            loft_rekey_walk(cx, T, ntypes, d->elem, e, budget);
        }
        free(recs);
        return;
    }
    case LOFT_T_ORDERED: {
        cur = loft_collection_rec(cx, s, r.rec, r.pos);
        if (cur == 0) return;
        if (d->nk && loft_key_reorders(cx, d->keys, d->nk)) loft_rekey_sort(cx, s, cur, 4, 1, d->keys, d->nk);
        for (uint32_t i = 0; i < loft_u32(cx, s, cur, 4); i++) {
            loft_ref e = { r.store_nr, loft_u32(cx, s, cur, 8 + 4 * i), 8, 0 };
            if (e.rec != 0) loft_rekey_walk(cx, T, ntypes, d->elem, e, budget);
        }
        return;
    }
    default:
        return;
    }
}

/* A fresh store of `words` zeroed words in the lowest free slot, uncounted (`adopt_store`). */
static uint16_t loft_store_scratch(loft_cx *cx, uint32_t words) {
    uint32_t nr = loft_store_make(cx, 0);
    loft_store_t *s = &cx->stores[nr];
    loft_heap_moved(cx, s, s->size, words < 4 ? 4 : words);
    free(s->buf);
    s->size = words < 4 ? 4 : words;
    s->buf = (uint8_t *) calloc(s->size, 8);
    if (!s->buf) { fputs("loft: out of memory\n", stderr); abort(); }
    s->defined = 1;
    loft_st_init(cx, s);
    return (uint16_t) nr;
}

/* `take_store` + `release_slot`: the slot is free again, holding the freed sentinel
 * (`Store::new_freed_sentinel`, four words, parking on) its next store is made in. */
static void loft_store_drop(loft_cx *cx, uint16_t nr) {
#ifdef LOFT_HOSTED
    if (cx->host_stores) {
        loft_hosted->store_free(cx->host_stores, nr);
        loft_host_sync(cx);
        return;
    }
#endif
    loft_store_t *s = &cx->stores[nr];
    if (s->mapped) loft_map_release_hook(cx, s);
    loft_heap_moved(cx, s, s->size, 4);
    free(s->buf);
    s->size = 4;
    s->buf = (uint8_t *) malloc((size_t) s->size * 8);
    if (!s->buf) { fputs("loft: out of memory\n", stderr); abort(); }
    s->live = 0;
    loft_store_freed(cx, nr);
#ifdef LOFT_STRICT_STORES
    if (LOFT_STRICT_ON && nr + 1u == cx->strict_floor)
        while (cx->strict_floor > 0 && !cx->stores[cx->strict_floor - 1].live) cx->strict_floor--;
#endif
    s->defined = 0;
    s->no_park = 0;
}

/* store_image_live_end: the word past the last live record, 0 when the blocks do not chain to
 * the end. */
static uint32_t loft_image_live_end(loft_cx *cx, const loft_store_t *s) {
    uint32_t rec = 1, live_end = 1;
    while (rec < s->size) {
        int32_t sz = loft_st_i32(cx, s, rec, 0);
        if (sz == 0) return 0;
        rec += (uint32_t) (sz < 0 ? -sz : sz);
        if (sz > 0) live_end = rec;
    }
    return rec == s->size ? live_end : 0;
}

/* FIPS 180-4 SHA-256: the 32-byte digest of `p`. */
static void loft_sha256(loft_cx *cx, const uint8_t *p, size_t n, uint8_t out[32]) {
    static const uint32_t k[64] = {
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2 };
    uint32_t h[8] = { 0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19 };
    size_t total = ((n + 9 + 63) / 64) * 64;
    uint8_t *m = (uint8_t *) calloc(total, 1);
    if (!m) { fputs("loft: out of memory\n", stderr); abort(); }
    if (n) memcpy(m, p, n);
    m[n] = 0x80;
    uint64_t bits = (uint64_t) n * 8;
    for (int i = 0; i < 8; i++) m[total - 1 - i] = (uint8_t) (bits >> (8 * i));
#define LOFT_ROR(x, r) (((x) >> (r)) | ((x) << (32 - (r))))
    for (size_t off = 0; off < total; off += 64) {
        uint32_t w[64];
        for (int i = 0; i < 16; i++)
            w[i] = (uint32_t) m[off + 4 * i] << 24 | (uint32_t) m[off + 4 * i + 1] << 16 | (uint32_t) m[off + 4 * i + 2] << 8 |
                   (uint32_t) m[off + 4 * i + 3];
        for (int i = 16; i < 64; i++) {
            uint32_t s0 = LOFT_ROR(w[i - 15], 7) ^ LOFT_ROR(w[i - 15], 18) ^ (w[i - 15] >> 3);
            uint32_t s1 = LOFT_ROR(w[i - 2], 17) ^ LOFT_ROR(w[i - 2], 19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16] + s0 + w[i - 7] + s1;
        }
        uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
        for (int i = 0; i < 64; i++) {
            uint32_t t1 = hh + (LOFT_ROR(e, 6) ^ LOFT_ROR(e, 11) ^ LOFT_ROR(e, 25)) + ((e & f) ^ (~e & g)) + k[i] + w[i];
            uint32_t t2 = (LOFT_ROR(a, 2) ^ LOFT_ROR(a, 13) ^ LOFT_ROR(a, 22)) + ((a & b) ^ (a & c) ^ (b & c));
            hh = g;
            g = f;
            f = e;
            e = d + t1;
            d = c;
            c = b;
            b = a;
            a = t1 + t2;
        }
        h[0] += a; h[1] += b; h[2] += c; h[3] += d; h[4] += e; h[5] += f; h[6] += g; h[7] += hh;
    }
#undef LOFT_ROR
    free(m);
    for (int i = 0; i < 8; i++)
        for (int j = 0; j < 4; j++) out[4 * i + j] = (uint8_t) (h[i] >> (24 - 8 * j));
}

/* `integrity::sha256_hex`: the digest of `p` as 64 lowercase hex digits. */
static void loft_sha256_hex(loft_cx *cx, const uint8_t *p, size_t n, char hex[65]) {
    uint8_t d[32];
    loft_sha256(cx, p, n, d);
    for (int i = 0; i < 32; i++) snprintf(hex + 2 * i, 3, "%02x", d[i]);
}

/* Whether the SHA-256 of `p[0..n)` is the 64 hex digits `want` names, in either case, and
 * nothing after them: a pin is all or nothing. */
static int loft_sha256_matches(loft_cx *cx, const uint8_t *p, size_t n, const char *want) {
    char hex[65];
    loft_sha256_hex(cx, p, n, hex);
    size_t i = 0;
    while (want[i] && i < 64) {
        char c = want[i];
        if (c >= 'A' && c <= 'Z') c = (char) (c - 'A' + 'a');
        if (c != hex[i]) return 0;
        i++;
    }
    return i == 64 && want[64] == 0;
}

/* ── The guard beside an image (`store_guard`, `@FR-S-Guard`) ────────────────────────────────
 * `<image>.guard`: what the image and its sidecar hashed to when they were written, checked
 * before a loader reads either.  A reader takes the lines it knows and passes over the rest:
 *     LOFT-GUARD v1
 *     image=<SHA-256 of the image, 64 hex digits>
 *     sidecar=<SHA-256 of the .dschema sidecar>
 * It says whether these are the bytes that were written — not who may change them: a file
 * whose guard was removed loads as any unguarded one. */
static uint8_t *loft_guard_slurp(loft_cx *cx, const char *path, size_t *n) {
    FILE *f = fopen(path, "rb");
    if (!f) return 0;
    size_t cap = 1 << 12, len = 0, got;
    uint8_t *b = (uint8_t *) malloc(cap);
    if (!b) { fputs("loft: out of memory\n", stderr); abort(); }
    while ((got = fread(b + len, 1, cap - len, f)) > 0) {
        len += got;
        if (len == cap) {
            cap *= 2;
            b = (uint8_t *) realloc(b, cap);
            if (!b) { fputs("loft: out of memory\n", stderr); abort(); }
        }
    }
    fclose(f);
    *n = len;
    return b;
}

/* The value of the guard line that starts with `key`, trimmed: its start and length, 0 when the
 * guard has no such line. */
static const char *loft_guard_line(loft_cx *cx, const char *text, size_t n, const char *key, size_t *vn) {
    size_t kn = strlen(key);
    for (size_t at = 0; at < n;) {
        size_t end = at;
        while (end < n && text[end] != '\n') end++;
        if (end - at >= kn && memcmp(text + at, key, kn) == 0) {
            size_t a = at + kn, b = end;
            while (a < b && (text[a] == ' ' || text[a] == '\t' || text[a] == '\r')) a++;
            while (b > a && (text[b - 1] == ' ' || text[b - 1] == '\t' || text[b - 1] == '\r')) b--;
            *vn = b - a;
            return text + a;
        }
        at = end + 1;
    }
    return 0;
}

/* Whether `hex`, as a guard spells it in either case, is the SHA-256 of `bytes`. */
static int loft_guard_same(loft_cx *cx, const uint8_t *bytes, size_t n, const char *hex, size_t hn) {
    char own[65];
    loft_sha256_hex(cx, bytes, n, own);
    if (hn != 64) return 0;
    for (size_t i = 0; i < 64; i++) {
        char c = hex[i];
        if (c >= 'A' && c <= 'F') c = (char) (c - 'A' + 'a');
        if (c != own[i]) return 0;
    }
    return 1;
}

/* `store_guard::check`: 1 when `bytes`, read from `path`, are what the guard beside it was
 * written for, and when there is no guard; 0 with `why` saying what does not match. */
static int loft_guard_holds(loft_cx *cx, const char *path, const uint8_t *bytes, size_t n, char *why, size_t cap) {
    size_t pn = strlen(path);
    char *gp = (char *) malloc(pn + 9);
    if (!gp) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(gp, path, pn);
    memcpy(gp + pn, ".guard", 7);
    size_t gn = 0, sn = 0, vn = 0;
    const char *bad = 0;
    FILE *probe = fopen(gp, "rb");
    if (!probe && errno == ENOENT) {
        free(gp);
        return 1;
    }
    if (probe) fclose(probe);
    char *text = (char *) loft_guard_slurp(cx, gp, &gn);
    uint8_t *side = 0;
    const char *v;
    if (!text) bad = "its guard cannot be read";
    else if (gn < 12 || memcmp(text, "LOFT-GUARD v", 12) != 0) bad = "its guard is not a guard file";
    else if (!(v = loft_guard_line(cx, text, gn, "image=", &vn))) bad = "its guard names no image";
    else if (!loft_guard_same(cx, bytes, n, v, vn)) bad = "it is not the file its guard was written for: damaged, cut short, or changed since";
    else if ((v = loft_guard_line(cx, text, gn, "sidecar=", &vn))) {
        char *sp = (char *) malloc(pn + 9);
        if (!sp) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(sp, path, pn);
        memcpy(sp + pn, ".dschema", 9);
        side = loft_guard_slurp(cx, sp, &sn);
        free(sp);
        if (!side) bad = "its layout sidecar cannot be read";
        else if (!loft_guard_same(cx, side, sn, v, vn)) bad = "its layout sidecar is not the one its guard was written for";
    }
    if (bad) snprintf(why, cap, "%s", bad);
    free(side);
    free(text);
    free(gp);
    return !bad;
}

/* A loader's path a name check refuses (`file_access`: a control character, a device name …),
 * said once on stderr as file I/O says it (`loft_normalize`'s check, in loft_io.h). */
static char *loft_normalize(loft_cx *cx, loft_str raw, const char *base, int check);
static int loft_path_refused(loft_cx *cx, loft_str p) {
    char *checked = loft_normalize(cx, p, "", 1);
    if (!checked) return 1;
    loft_path_free(cx, checked);
    return 0;
}

static char *loft_cpath(loft_cx *cx, loft_str p, const char *suffix) {
    size_t extra = suffix ? strlen(suffix) : 0;
    char *c = (char *) malloc(p.len + extra + 1);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    if (p.len) memcpy(c, p.p, p.len);
    if (extra) memcpy(c + p.len, suffix, extra);
    c[p.len + extra] = 0;
    return c;
}

static uint8_t loft_store_verify_image(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r, uint16_t tp, long recorded);

/* `Stores::rebuild_into_scratch`: what is rooted in store `nr`, whose root record is `header` words,
 * copied into a scratch store, one record behind the other.  The root stands at record 1 there too.
 * 0xFFFF when the scratch does not hand that record out. */
static uint16_t loft_image_rebuild(loft_cx *cx, const loft_tdesc *T, uint16_t nr, uint16_t tp, uint32_t header) {
    uint16_t dst = loft_store_scratch(cx, header + 2);
    loft_store_t *d = &cx->stores[dst];
    if (loft_st_claim(cx, d, header) != 1) {
        loft_store_drop(cx, dst);
        return 0xFFFF;
    }
    int32_t dst_header = loft_st_i32(cx, d, 1, 0);
    memcpy(d->buf + 8, cx->stores[nr].buf + 8, (size_t) header * 8);
    loft_st_set_i32(cx, d, 1, 0, dst_header);
    loft_ref src = { nr, 1, 8, 0 }, to = { dst, 1, 8, 0 };
    loft_copy_claims(cx, T, tp, src, to);
    return dst;
}

/* Stores::persist_copy (`store_persist_copy`): the collection rooted in `r`'s store rebuilt into
 * a scratch store, its trees laid out, written to `path` sized to its content, and the sidecar
 * beside it.  0 on a store with no root, a type no sidecar was prepared for, or an I/O error. */
static int loft_image_write(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, loft_ref r, loft_str path, const loft_sidecar *sc) {
    if (r.store_nr == 0xFFFF || r.store_nr >= cx->nstores || !cx->stores[r.store_nr].live) return 0;
    uint16_t tp = LOFT_KNOWN(cx->stores[r.store_nr]);
    int32_t header = loft_st_i32(cx, &cx->stores[r.store_nr], 1, 0);
    if (tp == 0xFFFF || header <= 0 || sc == 0 || sc->tp != tp) return 0;
    uint16_t dst;
    loft_ref to = { 0, 1, 8, 0 };
    if (loft_type_has_dbref(cx, T, ntypes, tp, 0)) {
        /* The deep copy below moves records and rewrites no pointer, so a stored reference
         * would still name the LIVE store: such a type is carried through the converter at the
         * program's own layout instead (`image_rebuild`), and refused where there is none. */
#ifdef LOFT_UPGRADE
        if (!sc->up) return 0;
        loft_ub why = { 0, 0, 0 };
        /* `@FR-S-Sound`: the store is held to what every loader asks of the image, before the
         * conversion follows a number of it.  A save that answered true for less left a file
         * no loader takes: a reference to a value kept inside another one. */
        loft_ref live = { r.store_nr, LOFT_ST_PRIMARY, 8, 0 };
        if (loft_store_verify_image(cx, T, ntypes, live, tp, r.store_nr)) {
            dst = loft_up_rebuild(cx, r.store_nr, sc, &why);
        } else {
            dst = 0xFFFF;
            loft_ub_puts(cx, &why, "a number inside the stored image does not hold (the lines above say which)");
        }
        if (dst == 0xFFFF && getenv("LOFT_LOADER_STATS"))
            fprintf(stderr, "store_persist_copy: not written \xe2\x80\x94 %s\n", loft_ub_str(cx, &why));
        loft_ub_free(cx, &why);
        if (dst == 0xFFFF) return 0;
        to.store_nr = dst;
#else
        return 0;
#endif
    } else {
        dst = loft_image_rebuild(cx, T, r.store_nr, tp, (uint32_t) header);
        if (dst == 0xFFFF) return 0;
        to.store_nr = dst;
    }
    loft_store_t *d = &cx->stores[dst];
    LOFT_SET_KNOWN(*d, tp);
    uint32_t laid = 0;
    if (loft_type_has_tree(cx, T, ntypes, tp, 0)) {
        uint32_t budget = 200000;
        laid = loft_relayout_walk(cx, T, ntypes, tp, to, &budget);
    }
    d = &cx->stores[dst];
    uint32_t live_end = loft_image_live_end(cx, d);
    int ok = 0;
    if (live_end != 0) {
        uint32_t target = live_end > LOFT_IMG_MIN_WORDS ? live_end : LOFT_IMG_MIN_WORDS;
        uint8_t *img = (uint8_t *) calloc(target, 8);
        if (!img) { fputs("loft: out of memory\n", stderr); abort(); }
        memcpy(img, d->buf, (size_t) live_end * 8);
        if (target > live_end) {
            int32_t free_words = -(int32_t) (target - live_end);
            memcpy(img + (size_t) live_end * 8, &free_words, 4);
        }
        /* `(S-Frame)`: the image records its own length (loft#2200). */
        memcpy(img + 4, &target, 4);
        /* `@FR-S-Pair`: the image and its sidecar are both staged beside the target, and
         * only when both are written are they renamed into place, as persist_copy does. */
        char *p = loft_cpath(cx, path, 0), *ptmp = loft_cpath(cx, path, ".tmp");
        char *side = loft_cpath(cx, path, ".dschema"), *stmp = loft_cpath(cx, path, ".dschema.tmp");
        size_t scap = strlen(sc->before_slot) + strlen(sc->after_slot) + 32;
        char *stext = (char *) malloc(scap);
        if (!stext) { fputs("loft: out of memory\n", stderr); abort(); }
        size_t slen = (size_t) snprintf(stext, scap, "%sslot=%u\n%s", sc->before_slot, (unsigned) dst, sc->after_slot);
        FILE *f = fopen(ptmp, "wb");
        if (f) {
            ok = fwrite(img, 8, target, f) == target;
            ok = fclose(f) == 0 && ok;
        }
        free(img);
        if (ok) {
            FILE *g = fopen(stmp, "wb");
            ok = g != 0;
            if (g) {
                ok = fwrite(stext, 1, slen, g) == slen;
                ok = fclose(g) == 0 && ok;
                if (!ok) (void) remove(stmp);
            }
        }
        int told = getenv("LOFT_LOADER_STATS") != 0;
        if (!ok) {
            (void) remove(ptmp);
            if (told) fprintf(stderr, "store_persist_copy: not written \xe2\x80\x94 %s\n", p);
        } else ok = loft_rename(cx, ptmp, p) == 0 && loft_rename(cx, stmp, side) == 0;
        if (ok && told)
            fprintf(stderr, "store_persist_copy: wrote %llu bytes, laid out %u tree(s) for paging\n",
                    (unsigned long long) target * 8, (unsigned) laid);
        /* `@FR-S-Guard`: a guard is written by whoever wants one, not by a save: the one an
         * earlier writer left names another image now, and goes. */
        if (ok) {
            char *guard = loft_cpath(cx, path, ".guard");
            (void) remove(guard);
            free(guard);
        }
        free(stext);
        free(p);
        free(ptmp);
        free(side);
        free(stmp);
    }
    loft_store_drop(cx, dst);
    return ok;
}

/* release::version_triple: `X`, `X.Y` or `X.Y.Z`, missing parts 0; 0 when it is not one. */
static int loft_version_triple(loft_cx *cx, const char *v, size_t n, unsigned long t[3]) {
    size_t i = 0;
    int part = 0;
    t[0] = t[1] = t[2] = 0;
    if (n == 0) return 0;
    while (i < n) {
        if (part > 2 || v[i] < '0' || v[i] > '9') return 0;
        while (i < n && v[i] >= '0' && v[i] <= '9') t[part] = t[part] * 10 + (unsigned long) (v[i++] - '0');
        if (i < n) {
            if (v[i] != '.') return 0;
            i++;
            part++;
        }
    }
    return 1;
}

/* The schema gate (`check_beside`, `classify`, `Release::admits`): the sidecar beside `path`
 * against the layout the program reads its store as.  1 when the image may be read as it is: its
 * sidecar names this layout.  `who` names the caller in what a refusal says. */
/* `Stores::paged_refusal`: the last refusal a loader made, which a lazy fetch reads back as the
 * reason its source could not serve it (loft#802). */

static void loft_pg_record(loft_cx *cx, const char *path, const char *reason) {
    size_t n = strlen(path) + strlen(reason) + 32;
    free(cx->pg_refusal);
    cx->pg_refusal = (char *) malloc(n);
    if (!cx->pg_refusal) { fputs("loft: out of memory\n", stderr); abort(); }
    snprintf(cx->pg_refusal, n, "refusing %s — %s", path, reason);
}

/* A refusal of the gate: said on stderr, and recorded as a loader's is.  A paged loader (no
 * `who`) says it as `Stores::refuse_paged` does — a refusal reads as 0, like an absent key. */
static void loft_gate_refuse(loft_cx *cx, const char *who, const char *path, const char *reason) {
    if (who) fprintf(stderr, "%s: refusing %s — %s.\n", who, path, reason);
    else fprintf(stderr, "store loader: refusing %s — %s; loaded NOTHING (a refusal, not an absent key)\n", path, reason);
    loft_pg_record(cx, path, reason);
}

/* Does the image's layout `dump` differ from the program's `want` only by the key order a
 * collection gained (`placement::KEY_ORDER`, loft#2237)?  `want` with every `,order=1` taken out
 * must read as `dump`, and `want` must carry one. */
static int loft_dump_old_order(loft_cx *cx, const char *dump, const char *want) {
    static const char tok[] = ",order=1";
    const size_t tl = sizeof tok - 1;
    if (!strstr(want, tok)) return 0;
    for (;;) {
        const char *hit = strstr(want, tok);
        size_t run = hit ? (size_t) (hit - want) : strlen(want);
        if (strncmp(dump, want, run) != 0) return 0;
        dump += run;
        if (!hit) return *dump == 0;
        want = hit + tl;
    }
}

/* placement::TRIE's tag, and the gate's two per-thread flags for a PAGED read (loft#2241): a
 * paged loader asks (`cx->gate_paged`) whether an image whose only difference is a trie
 * written under placement token 1 may be read as it was written, and is told so
 * (`cx->gate_trie_v1`).  A whole load converts nothing here, so it refuses such an image. */
#define LOFT_TRIE_TAG ",placement=2"

/* placement::trie_read_as_own: `dump` with each trie part of token 1 (rendered with no tag) given
 * this build's tag — a row's layout part is its last tab-separated column.  malloc'd. */
static char *loft_trie_read_as_own(loft_cx *cx, const char *dump) {
    size_t n = strlen(dump), lines = 1;
    for (size_t i = 0; i < n; i++) lines += dump[i] == '\n';
    char *out = (char *) malloc(n + lines * strlen(LOFT_TRIE_TAG) + 1);
    if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
    size_t o = 0;
    for (const char *line = dump; line;) {
        const char *end = strchr(line, '\n');
        size_t len = end ? (size_t) (end - line) : strlen(line);
        memcpy(out + o, line, len);
        o += len;
        const char *tab = 0;
        for (const char *q = line; q < line + len; q++) if (*q == '\t') tab = q;
        int tagged = 0;
        for (const char *q = tab ? tab + 1 : line + len; q + 11 <= line + len && !tagged; q++) tagged = strncmp(q, ",placement=", 11) == 0;
        if (tab && strncmp(tab + 1, "trie<", 5) == 0 && line[len - 1] == '>' && !tagged) {
            memcpy(out + o, LOFT_TRIE_TAG, strlen(LOFT_TRIE_TAG));
            o += strlen(LOFT_TRIE_TAG);
        }
        if (end) out[o++] = '\n';
        line = end ? end + 1 : 0;
    }
    out[o] = 0;
    return out;
}

/* placement::read_as_own: `dump` with each hash part written under a token this build reads
 * (`placement::HASH_READS`: 2, 3, 4) given this build's own — the dump the same types have when
 * written now, so an image that differs only there is read as it was written: a paged read
 * reads such a table in place, a whole load's walk converts it (`loft_h_inline_densify`).
 * malloc'd. */
static char *loft_hash_read_as_own(loft_cx *cx, const char *dump) {
    size_t n = strlen(dump);
    char *out = (char *) malloc(n + 1);
    if (!out) { fputs("loft: out of memory\n", stderr); abort(); }
    size_t o = 0, from = 0, at = 0;
    for (;;) {
        const char *hit = strstr(dump + at, "hash<");
        if (!hit) break;
        size_t start = (size_t) (hit - dump);
        at = start + 5;
        /* A row names its hash type and then lays it out: both reach the same part, rewritten once. */
        char before = start > 0 ? dump[start - 1] : ' ';
        int word = (before >= '0' && before <= '9') || (before >= 'a' && before <= 'z') || (before >= 'A' && before <= 'Z');
        if (start < from || word) continue;
        const char *e = strstr(dump + start, ",elem_size=");
        if (!e) break;
        size_t end = (size_t) (e - dump) + 11;
        while (end < n && dump[end] >= '0' && dump[end] <= '9') end++;
        if (strncmp(dump + end, ",placement=", 11) != 0) continue;
        const char *tok = dump + end + 11, *close = strchr(tok, ')');
        if (!close) continue;
        size_t tl = (size_t) (close - tok);
        if (!((tl == 1 && (*tok == '2' || *tok == '3' || *tok == '4')))) continue;
        memcpy(out + o, dump + from, end - from);
        o += end - from;
        memcpy(out + o, ",placement=" LOFT_PL_HASH, 11 + strlen(LOFT_PL_HASH));
        o += 11 + strlen(LOFT_PL_HASH);
        from = end + 11 + tl;
        at = from;
    }
    memcpy(out + o, dump + from, n - from);
    out[o + n - from] = 0;
    return out;
}

/* `classify` over a sidecar's TEXT (`verdict_for_sidecar_text`): its layout must be this
 * program's for the type, else the image is refused, saying why; `text` is consumed.  1 when it
 * may be read as it is; 2 when `convert` (a whole load) and it differs only by the key order
 * (`loft_dump_old_order`), which the loader converts after adopting it (`loft_rekey_walk`). */
static int loft_image_gate_text(loft_cx *cx, const char *path, char *text, const loft_sidecar *sc, const char *who, int convert) {
    /* `LayoutIdentity::from_sidecar`: the magic, the header lines, the `--` fence, the dump. */
    int ok = 0, ver = 0;
    unsigned long long hash = 0;
    int has_hash = 0;
    const char *version = "";
    size_t version_len = 0;
    char *fence = strstr(text, "\n--\n");
    if (fence && strncmp(text, "LOFT-DSCHEMA v", 14) == 0) {
        *fence = 0;
        ver = atoi(text + 14);
        ok = ver >= 1 && ver <= 3;
        /* Before version 3 a null text may be a record holding one NUL byte. */
        cx->gate_legacy_nul = ok && ver < 3;
        for (char *line = strchr(text, '\n'); ok && line && line < fence;) {
            char *start = line + 1, *end = strchr(start, '\n');
            if (!end) end = fence;
            if (strncmp(start, "hash=", 5) == 0) {
                hash = strtoull(start + 5, 0, 10);
                has_hash = 1;
            } else if (strncmp(start, "version=", 8) == 0 && ver >= 2) {
                version = start + 8;
                version_len = (size_t) (end - version);
            } else if (!(strncmp(start, "schema=", 7) == 0 || (ver >= 2 && (strncmp(start, "root=", 5) == 0 || strncmp(start, "slot=", 5) == 0)))) {
                ok = start >= fence;
            }
            line = end < fence ? end : 0;
        }
        /* From version 2 the facts follow the dump: a text cut off before them is not whole. */
        ok = ok && has_hash && (ver < 2 || strstr(fence + 4, "--facts--\n"));
    }
    if (!ok) {
        loft_gate_refuse(cx, who, path, "its layout sidecar cannot be read");
        free(text);
        return 0;
    }
    char *dump = fence + 4;
    char *facts = ver >= 2 ? strstr(dump, "--facts--\n") : 0;
    if (facts) *facts = 0;
    unsigned long w[3], o[3];
    if (sc->oldest[0] && loft_version_triple(cx, version, version_len, w) &&
        loft_version_triple(cx, sc->oldest, strlen(sc->oldest), o) &&
        (w[0] < o[0] || (w[0] == o[0] && (w[1] < o[1] || (w[1] == o[1] && w[2] < o[2]))))) {
        char why[512];
        /* `Release::admits`: the bridge release by name when the manifest gives one. */
        snprintf(why, sizeof why,
                 "this store was written by %.*s, and this program reads stores from %s on; open it once with %s, "
                 "then with this one",
                 (int) version_len, version, sc->oldest, sc->bridge[0] ? sc->bridge : "a release that reads both");
        loft_gate_refuse(cx, who, path, why);
        free(text);
        return 0;
    }
    ok = hash == sc->hash && strcmp(dump, sc->dump) == 0;
    cx->gate_trie_v1 = 0;
    /* A hash written under placement token 2 or 3, and a trie under token 1, read as this
     * build's (`placement::HASH_READS`, loft#2241): a paged read reads either as written; a whole
     * load's walk makes an older inline table dense (`loft_h_inline_densify`) and converts a trie
     * once it can walk the type (`sc->types`, loft_trie_refile).  The key-order verdict is asked
     * of the dump with those parts read as this build's, so an image old in both ways converts
     * in both. */
    if (!ok) {
        /* A hash part needs no walk of the type to be read as this build's; a trie part does. */
        char *hash_own = loft_hash_read_as_own(cx, dump);
        char *own = cx->gate_paged || sc->types ? loft_trie_read_as_own(cx, hash_own) : hash_own;
        int trie_v1 = own != hash_own && strcmp(own, hash_own) != 0, older = strcmp(own, dump) != 0;
        if (older && strcmp(own, sc->dump) == 0) ok = 1;
        else if (convert && sc->rekey && loft_dump_old_order(cx, own, sc->dump)) ok = 2;
        cx->gate_trie_v1 = ok && trie_v1;
        if (own != hash_own) free(own);
        free(hash_own);
    }
    /* Any other layout is converted by a whole load that carries the program's own description
     * (`layout_changed`, then `load_upgraded`); 3 says so. */
    if (!ok && convert && sc->up) {
        free(text);
        return 3;
    }
#ifdef LOFT_UPGRADE
    /* The same layout, and a field that lost its `?` (`Stores::converts`,
     * `@FR-L-Upgrade-Null`): converted too. */
    if (ok && convert && sc->up && facts) {
        *fence = '\n';
        *facts = '-';
        if (loft_up_fills_null(cx, sc, text)) ok = 3;
    }
    if (ok && cx->gate_paged && sc->up && facts) {
        *fence = '\n';
        *facts = '-';
        cx->gate_lost = loft_lost_nulls(cx, sc, text);
    }
#endif
    if (!ok) loft_gate_refuse(cx, who, path, "it was written with a different layout, and it cannot be converted to this program's");
    free(text);
    return ok;
}

/* A malloc'd copy of a NUL-terminated text. */
static char *loft_up_dup_text(loft_cx *cx, const char *t) {
    size_t n = strlen(t);
    char *c = (char *) malloc(n + 1);
    if (!c) { fputs("loft: out of memory\n", stderr); abort(); }
    memcpy(c, t, n + 1);
    return c;
}

/* The sidecar `<path>.dschema` read whole, malloc'd and NUL-terminated, or 0. */
static char *loft_image_sidecar(loft_cx *cx, const char *path) {
    char *side = (char *) malloc(strlen(path) + 9);
    if (!side) { fputs("loft: out of memory\n", stderr); abort(); }
    sprintf(side, "%s.dschema", path);
    FILE *f = fopen(side, "rb");
    free(side);
    if (!f) return 0;
    size_t cap = 4096, n = 0, got;
    char *text = (char *) malloc(cap + 1);
    if (!text) { fputs("loft: out of memory\n", stderr); abort(); }
    while ((got = fread(text + n, 1, cap - n, f)) > 0) {
        n += got;
        if (n == cap) {
            cap *= 2;
            text = (char *) realloc(text, cap + 1);
            if (!text) { fputs("loft: out of memory\n", stderr); abort(); }
        }
    }
    fclose(f);
    text[n] = 0;
    return text;
}

/* The layout gate of an image at `path` (`layout_gate_ok`): its sidecar must say it was written
 * with this program's layout for the type; an image with none is never read raw (`@FR-S-Gate`). */
static int loft_image_gate(loft_cx *cx, const char *path, const loft_sidecar *sc, const char *who, int convert) {
    char *text = loft_image_sidecar(cx, path);
    if (!text) {
        /* An image that is not there has no sidecar either: name the image (the interpreter's
         * `NO_IMAGE`), still refusing, so an image that appears before the read is not read raw. */
        FILE *img = fopen(path, "rb");
        if (!img) {
            loft_gate_refuse(cx, who, path, "the image cannot be opened");
            return 0;
        }
        fclose(img);
        loft_gate_refuse(cx, who, path, "it has no layout sidecar (`.dschema`) beside it, so nothing records the "
                         "layout its records were written with; write it with store_persist_copy, which writes both");
        return 0;
    }
    return loft_image_gate_text(cx, path, text, sc, who, convert);
}

/* Why `n` bytes are not a whole store image, or 0 when they are (`image_words` and
 * `Store::validate_structure`, the same words): the signature, the header, whole words — every
 * writer pads an image to its last block's end, so a file that is not whole words was cut short
 * (loft#2200) — the length the image records at bytes 4..8 where it records one (0 or 1 is an
 * older writer's, or a live store's: none), and a block chain that tiles the file (`(S-Frame)`).
 * With `starts` (a zeroed bit per word) the same pass marks the words a claimed block starts
 * at — the set `loft_vc_begin` reads off the chain, which on an image this accepts is the same. */
static const char *loft_image_refusal(loft_cx *cx, const uint8_t *bytes, size_t n, char *why, size_t cap, uint64_t *starts) {
    uint32_t sig, pos = LOFT_ST_PRIMARY, words;
    if (n < 16) return "it is too small to be a store image";
    memcpy(&sig, bytes, 4);
    if (sig != LOFT_ST_SIGNATURE) return "it has no store signature";
    if (n % 8 != 0) {
        snprintf(why, cap, "its %lu bytes are not whole words \xe2\x80\x94 the image was cut short", (unsigned long) n);
        return why;
    }
    words = (uint32_t) (n / 8);
    {
        uint32_t recorded;
        memcpy(&recorded, bytes + 4, 4);
        if (recorded > 1 && recorded != words) {
            snprintf(why, cap, "it records %lu words and the file holds %lu \xe2\x80\x94 the image was cut short or added to",
                     (unsigned long) recorded, (unsigned long) words);
            return why;
        }
    }
    while (pos < words) {
        int32_t claim;
        memcpy(&claim, bytes + (size_t) pos * 8, 4);
        uint32_t span = claim < 0 ? (uint32_t) -(int64_t) claim : (uint32_t) claim;
        if (span == 0) {
            snprintf(why, cap, "zero-size block header at record %lu", (unsigned long) pos);
            return why;
        }
        if ((uint64_t) pos + span > words) {
            snprintf(why, cap, "record %lu claims %lu words, past the %lu-word store", (unsigned long) pos,
                     (unsigned long) span, (unsigned long) words);
            return why;
        }
        if (starts && claim > 0) starts[pos >> 6] |= (uint64_t) 1 << (pos & 63);
        pos += span;
    }
    return 0;
}

/* `store_load` (`load_path`): an image whose block structure or numbers do not hold is rejected
 * before it is adopted (`@FR-S-Sound`, every load walks: @C178), and the slot keeps the store it
 * had. */
/* `schema_sidecar::nul_is_null`: a sidecar before version 3, whose image may hold a null text
 * as a record of one NUL byte. */
static int loft_sidecar_legacy_nul(loft_cx *cx, const char *text) {
    return text && strncmp(text, "LOFT-DSCHEMA v", 14) == 0 && atoi(text + 14) < 3;
}

/* `LayoutIdentity::from_sidecar`'s slot: the `slot=` line of a v2 sidecar, -1 for none. */
static long loft_sidecar_slot(loft_cx *cx, const char *text) {
    if (!text || strncmp(text, "LOFT-DSCHEMA v", 14) != 0 || atoi(text + 14) < 2) return -1;
    const char *fence = strstr(text, "\n--\n");
    for (const char *line = strchr(text, '\n'); line && (!fence || line < fence); line = strchr(line + 1, '\n')) {
        if (strncmp(line + 1, "slot=", 5) == 0) {
            long v = strtol(line + 6, 0, 10);
            return v >= 0 && v <= 0xFFFF ? v : -1;
        }
    }
    return -1;
}

/* `stored_ref_slots`: every stored reference the `tp` at `at` reaches, through its fields,
 * variants, child records and the elements of its collections. */
typedef struct { loft_ref *p; size_t n, cap; uint16_t *tp; } loft_refs;

/* `tp` the slot's type, kept beside it once a walk asks for one (`loft_refs_typed`). */
static void loft_refs_push_tp(loft_cx *cx, loft_refs *o, loft_ref r, uint16_t tp) {
    if (o->n == o->cap) {
        o->cap = o->cap ? o->cap * 2 : 16;
        o->p = (loft_ref *) realloc(o->p, o->cap * sizeof *o->p);
        if (!o->p) { fputs("loft: out of memory\n", stderr); abort(); }
        if (o->tp) {
            o->tp = (uint16_t *) realloc(o->tp, o->cap * sizeof *o->tp);
            if (!o->tp) { fputs("loft: out of memory\n", stderr); abort(); }
        }
    }
    if (o->tp) o->tp[o->n] = tp;
    o->p[o->n++] = r;
}

static void loft_refs_push(loft_cx *cx, loft_refs *o, loft_ref r) { loft_refs_push_tp(cx, o, r, 0xFFFF); }

/* The slots of kind `want` the `tp` at `at` reaches: its stored references (LOFT_T_DBREF), or
 * its tries (LOFT_T_TRIE, each pushed before its own elements are walked). */
static void loft_kind_slots(loft_cx *cx, const loft_tdesc *T, uint16_t tp, loft_ref at, loft_refs *out, int depth, int want) {
    const loft_tdesc *d = &T[tp];
    if (depth > 64 || at.rec == 0) return;
    loft_store_t *s = loft_store_of(cx, at);
    switch (d->kind) {
    case LOFT_T_DBREF:
        if (want == LOFT_T_DBREF) loft_refs_push(cx, out, at);
        return;
    case LOFT_T_STRUCT:
        for (uint16_t i = 0; i < d->n; i++) {
            const loft_fld *f = &d->fields[i];
            /* A stored reference field is pushed with its target's type, for a walk that
             * follows it (`loft_par_move_rows`). */
            if (want == LOFT_T_DBREF && T[f->type].kind == LOFT_T_DBREF)
                loft_refs_push_tp(cx, out, loft_field(cx, at, f->pos), f->target);
            else
                loft_kind_slots(cx, T, f->type, loft_field(cx, at, f->pos), out, depth + 1, want);
        }
        return;
    case LOFT_T_ENUM: {
        int e = (int) *loft_at(cx, s, at.rec, at.pos) - 1;
        if (e >= 0 && e < d->n && d->variants[e] != 0xFFFF) loft_kind_slots(cx, T, d->variants[e], at, out, depth + 1, want);
        return;
    }
    default: break;
    }
    uint32_t cur = loft_u32(cx, s, at.rec, at.pos);
    if (cur == 0 || cur == 0xFFFFFFFFu) return;
    if (d->kind == want) loft_refs_push_tp(cx, out, at, tp);
    if (d->kind == LOFT_T_CHILD) {
        loft_ref c = { at.store_nr, cur, 8, 0 };
        loft_kind_slots(cx, T, d->elem, c, out, depth + 1, want);
    } else if (d->kind == LOFT_T_VECTOR) {
        uint32_t len = loft_u32(cx, s, cur, 4), size = T[d->elem].size;
        for (uint32_t i = 0; i < len; i++) {
            loft_ref e = { at.store_nr, cur, 8 + i * size, 0 };
            loft_kind_slots(cx, T, d->elem, e, out, depth + 1, want);
        }
    } else if (d->kind == LOFT_T_ORDERED) {
        uint32_t len = loft_u32(cx, s, cur, 4);
        for (uint32_t i = 0; i < len; i++) {
            loft_ref e = { at.store_nr, loft_u32(cx, loft_store_of(cx, at), cur, 8 + 4 * i), 8, 0 };
            loft_kind_slots(cx, T, d->elem, e, out, depth + 1, want);
        }
    } else if (d->kind == LOFT_T_HASH) {
        uint32_t n = 0;
        loft_hent *all = loft_h_entries_of(cx, at, &n);
        for (uint32_t i = 0; i < n; i++) loft_kind_slots(cx, T, d->elem, all[i].e, out, depth + 1, want);
        free(all);
    } else if (d->kind == LOFT_T_INDEX || d->kind == LOFT_T_RADIX || d->kind == LOFT_T_TRIE) {
        uint32_t n = 0, *ids = d->kind == LOFT_T_INDEX ? loft_bt_records(cx, at, &n) : loft_rx_records(cx, at, &n);
        for (uint32_t i = 0; i < n; i++) {
            loft_ref e = { at.store_nr, ids[i], 8, 0 };
            loft_kind_slots(cx, T, d->elem, e, out, depth + 1, want);
        }
        free(ids);
    }
}

static void loft_ref_slots(loft_cx *cx, const loft_tdesc *T, uint16_t tp, loft_ref at, loft_refs *out, int depth) {
    loft_kind_slots(cx, T, tp, at, out, depth, LOFT_T_DBREF);
}

/* loft#2241 — a whole load of an image whose tries were written under placement token 1 files
 * each trie's records again, in the walk's order: a key with a 0x00/0x01 byte sits where the
 * escape would not look, and an old null key goes to the slot.  The walk is key-free and an old
 * tree's slot word carries no tag, so the old tree reads as one with no null record. */
static void loft_trie_refile(loft_cx *cx, const loft_tdesc *T, uint16_t tp, uint16_t nr) {
    loft_ref root = { nr, LOFT_ST_PRIMARY, 8, 0 };
    loft_refs tries = { 0, 0, 0, 0 };
    tries.tp = (uint16_t *) malloc(16 * sizeof *tries.tp);
    if (!tries.tp) { fputs("loft: out of memory\n", stderr); abort(); }
    tries.cap = 0;
    loft_kind_slots(cx, T, tp, root, &tries, 0, LOFT_T_TRIE);
    loft_store_t *s = &cx->stores[nr];
    for (size_t i = 0; i < tries.n; i++) {
        loft_ref c = tries.p[i];
        const loft_tdesc *d = &T[tries.tp[i]];
        uint32_t n = 0, *recs = loft_rx_records(cx, c, &n), old = loft_u32(cx, s, c.rec, c.pos);
        loft_set_u32(cx, s, c.rec, c.pos, 0);
        for (uint32_t k = 0; k < n; k++) loft_rx_add(cx, c, recs[k], d->keys, d->nk, 1);
        loft_st_delete(cx, s, old);
        free(recs);
    }
    free(tries.p);
    free(tries.tp);
}

/* `rebase_stored_refs`: the image now in slot `nr` names the slot it was written from
 * (`recorded`); its stored references into that slot are made to name `nr`.  0 with `why` set,
 * nothing rewritten, for a reference into any other store — not part of the file — or for
 * references a sidecar recording no slot cannot tell apart. */
static int loft_rebase_refs(loft_cx *cx, const loft_sidecar *sc, uint16_t nr, long recorded, const char **why) {
    loft_ref root = { nr, LOFT_ST_PRIMARY, 8, 0 };
    loft_refs all = { 0, 0, 0, 0 };
    loft_ref_slots(cx, sc->types, sc->tp, root, &all, 0);
    loft_store_t *s = &cx->stores[nr];
    int ok = 1;
    size_t live = 0;
    for (size_t i = 0; i < all.n; i++) {
        uint32_t st = loft_u32(cx, s, all.p[i].rec, all.p[i].pos), rec = loft_u32(cx, s, all.p[i].rec, all.p[i].pos + 4);
        if ((uint16_t) st == 0xFFFF && rec == 0) continue;
        live++;
        if (recorded < 0) {
            *why = "it holds references, and it was written by a version of loft that did not record which of them "
                   "point into the store itself";
            ok = 0;
            break;
        }
        if ((long) (uint16_t) st != recorded) {
            *why = "it holds a reference into another store, which is not part of the file";
            ok = 0;
            break;
        }
    }
    if (ok && live)
        for (size_t i = 0; i < all.n; i++) {
            uint32_t st = loft_u32(cx, s, all.p[i].rec, all.p[i].pos), rec = loft_u32(cx, s, all.p[i].rec, all.p[i].pos + 4);
            if ((uint16_t) st == 0xFFFF && rec == 0) continue;
            loft_set_u32(cx, s, all.p[i].rec, all.p[i].pos, nr);
        }
    free(all.p);
    return ok;
}

static uint8_t loft_store_verify(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r);
static uint8_t loft_store_verify_begun(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r);
static uint8_t loft_store_verify_begun_as(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r, uint16_t tp);
static uint8_t loft_store_verify_image(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r, uint16_t tp, long recorded);
/* What a stored reference's store number is read against (`image_sound::Own`): -2 for a value
 * in use, whose own references carry its store's number; otherwise an image that is not
 * adopted yet, whose references still carry the slot it was written from — that slot, or -1
 * for an image that records none. */
static int loft_image_adopt(loft_cx *cx, loft_ref r, uint8_t *bytes, size_t n, const loft_sidecar *sc,
                            long recorded, const char *what, const char *who);

/* An image the gate admitted in the old key order (`gate == 2`), adopted at `r`: every collection
 * whose key order moved filed again in this build's (`loft_rekey_walk` from the root). */
static void loft_rekey_image(loft_cx *cx, const loft_sidecar *sc, loft_ref r) {
    uint32_t budget = 1u << 30;
    loft_ref root = { r.store_nr, 1, 8, 0 };
    loft_rekey_walk(cx, sc->rekey, sc->rekey_n, sc->tp, root, &budget);
}

/* `Stores::intra_record_slack`: unused growth capacity inside live vector, sorted and inline
 * hash records reachable from `root`, walked on a heap list so deep chains never overflow the
 * call stack (`@FR-S-Sound`). */
typedef struct { loft_ref r; uint16_t tp; } loft_slack_item;

static void loft_slack_push(loft_slack_item **work, size_t *len, size_t *cap, loft_ref r, uint16_t tp) {
    if (*len == *cap) {
        size_t ncap = *cap ? *cap * 2 : 64;
        loft_slack_item *nw = (loft_slack_item *) realloc(*work, ncap * sizeof *nw);
        if (!nw) { fputs("loft: out of memory\n", stderr); abort(); }
        *work = nw;
        *cap = ncap;
    }
    (*work)[(*len)++] = (loft_slack_item) { r, tp };
}

static uint32_t loft_intra_record_slack(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t tp, loft_ref root, uint32_t *budget) {
    if (!T || tp >= ntypes || root.rec == 0 || *budget == 0) return 0;
    uint32_t total = 0;
    loft_slack_item *work = 0;
    size_t len = 0, cap = 0;
    loft_slack_push(&work, &len, &cap, root, tp);
    while (*budget > 0 && len > 0) {
        loft_slack_item cur = work[--len];
        if (cur.tp >= ntypes || cur.r.rec == 0) continue;
        (*budget)--;
        const loft_tdesc *d = &T[cur.tp];
        loft_store_t *s = loft_store_of(cx, cur.r);
        switch (d->kind) {
        case LOFT_T_STRUCT:
            for (uint16_t i = 0; i < d->n; i++) {
                if (T[d->fields[i].type].owns_heap)
                    loft_slack_push(&work, &len, &cap, loft_field(cx, cur.r, d->fields[i].pos), d->fields[i].type);
            }
            break;
        case LOFT_T_ENUM: {
            int e = (int) *loft_at(cx, s, cur.r.rec, cur.r.pos) - 1;
            if (e >= 0 && e < d->n && d->variants[e] != 0xFFFF)
                loft_slack_push(&work, &len, &cap, cur.r, d->variants[e]);
            break;
        }
        case LOFT_T_VECTOR: {
            uint32_t vrec = loft_collection_rec(cx, s, cur.r.rec, cur.r.pos);
            if (vrec == 0) break;
            uint32_t vlen = loft_u32(cx, s, vrec, 4), esize = T[d->elem].size;
            uint32_t need = 1u + (uint32_t) (((uint64_t) esize * (uint64_t) vlen + 7u) / 8u);
            uint32_t have = loft_rec_words(cx, s, vrec);
            if (have > need) total += have - need;
            if (T[d->elem].owns_heap) {
                uint32_t lim = vlen < *budget ? vlen : *budget;
                for (uint32_t i = 0; i < lim; i++) {
                    loft_ref er = { cur.r.store_nr, vrec, 8 + esize * i, 0 };
                    loft_slack_push(&work, &len, &cap, er, d->elem);
                }
            }
            break;
        }
        case LOFT_T_CHILD: {
            uint32_t crec = loft_u32(cx, s, cur.r.rec, cur.r.pos);
            if (crec != 0 && crec != 0xFFFFFFFFu && T[d->elem].owns_heap) {
                loft_ref er = { cur.r.store_nr, crec, 8, 0 };
                loft_slack_push(&work, &len, &cap, er, d->elem);
            }
            break;
        }
        case LOFT_T_HASH: {
            uint32_t hrec = loft_collection_rec(cx, s, cur.r.rec, cur.r.pos);
            if (hrec != 0) total += loft_h_inline_slack(cx, s, hrec);
            if (T[d->elem].owns_heap) {
                uint32_t n = 0;
                loft_hent *all = loft_h_entries_of(cx, cur.r, &n);
                for (uint32_t i = 0; i < n; i++) loft_slack_push(&work, &len, &cap, all[i].e, d->elem);
                free(all);
            }
            break;
        }
        case LOFT_T_INDEX: {
            if (T[d->elem].owns_heap) {
                uint32_t n = 0;
                uint32_t *recs = loft_bt_records(cx, cur.r, &n);
                for (uint32_t i = 0; i < n; i++) {
                    loft_ref er = { cur.r.store_nr, recs[i], 8, 0 };
                    loft_slack_push(&work, &len, &cap, er, d->elem);
                }
                free(recs);
            }
            break;
        }
        case LOFT_T_ORDERED: {
            if (T[d->elem].owns_heap) {
                uint32_t orec = loft_collection_rec(cx, s, cur.r.rec, cur.r.pos);
                if (orec != 0) {
                    uint32_t olen = loft_u32(cx, s, orec, 4);
                    for (uint32_t i = 0; i < olen; i++) {
                        uint32_t erec = loft_u32(cx, s, orec, 8 + 4 * i);
                        if (erec != 0) {
                            loft_ref er = { cur.r.store_nr, erec, 8, 0 };
                            loft_slack_push(&work, &len, &cap, er, d->elem);
                        }
                    }
                }
            }
            break;
        }
        default:
            break;
        }
    }
    free(work);
    return total;
}

/* `Stores::compact_slot` (`@FR-H-LongRef`, `@PLN123`): rebuild the collection rooted in `slot`
 * into a densely packed store and swap it in when interior free space plus intra-record slack
 * exceeds an eighth of `live_end_words`.  Sets `*why` on decline (0 when compacted) and answers
 * the words returned. */
static uint32_t loft_compact_slot(loft_cx *cx, const loft_tdesc *T, uint32_t ntypes, uint16_t slot, const char **why) {
    *why = 0;
    if (slot >= cx->nstores) { *why = "slot out of range"; return 0; }
    loft_store_t *s = &cx->stores[slot];
    if (!s->live) { *why = "store is free"; return 0; }
    if (s->read_only || s->mapped != 0
#ifdef LOFT_FOREIGN
        || s->foreign.span.owner != 0
#endif
    ) {
        *why = "store is read-only or borrowed";
        return 0;
    }
    uint16_t tp = LOFT_KNOWN(*s);
    if (tp == 0xFFFF || !T || tp >= ntypes) {
        *why = "store records no type, so there is no schema to walk";
        return 0;
    }
    int32_t header = loft_st_i32(cx, s, LOFT_ST_PRIMARY, 0);
    if (header <= 0) { *why = "the root block is free or malformed"; return 0; }
    uint32_t before_words = s->size, root_words = (uint32_t) header;
    if (loft_type_has_dbref(cx, T, ntypes, tp, 0)) {
        *why = "the collection holds a shape the rebuild cannot carry";
        return 0;
    }
    loft_usage u = loft_st_usage(cx, s);
    if (!u.walk_complete) { *why = "the block chain does not tile the store"; return 0; }
    if (u.live_end_words <= LOFT_MIN_BOUND_WORDS) {
        *why = "the store is at or below the image floor";
        return 0;
    }
    uint32_t interior = u.live_end_words > u.claimed_words ? u.live_end_words - u.claimed_words : 0;
    uint32_t budget = 200000;
    loft_ref root = { slot, LOFT_ST_PRIMARY, 8, 0 };
    uint32_t slack = loft_intra_record_slack(cx, T, ntypes, tp, root, &budget);
    if (((uint64_t) interior + (uint64_t) slack) * 8u <= (uint64_t) u.live_end_words) {
        *why = "free space between records and slack inside them are together under the eighth the image format already allows";
        return 0;
    }
    uint16_t dst = loft_store_scratch(cx, root_words + LOFT_ST_PRIMARY + 1u);
    loft_store_t *d = &cx->stores[dst];
    if (loft_st_claim(cx, d, root_words) != LOFT_ST_PRIMARY) {
        loft_store_drop(cx, dst);
        *why = "a fresh store did not hand out PRIMARY first";
        return 0;
    }
    int32_t dst_header = loft_st_i32(cx, d, LOFT_ST_PRIMARY, 0);
    memcpy(d->buf + 8, cx->stores[slot].buf + 8, (size_t) root_words * 8);
    loft_st_set_i32(cx, d, LOFT_ST_PRIMARY, 0, dst_header);
    LOFT_SET_KNOWN(*d, tp);
    loft_ref to = { dst, LOFT_ST_PRIMARY, 8, 0 };
    loft_copy_claims(cx, T, tp, root, to);
    d = &cx->stores[dst];
    loft_usage mark = loft_st_usage(cx, d);
    if (mark.walk_complete) {
        uint32_t target = mark.live_end_words + mark.live_end_words / 8u;
        if (target < mark.live_end_words) target = UINT32_MAX;
        (void) loft_st_shrink_to(cx, d, target);
    }
    uint32_t after_words = d->size;
    if (after_words >= before_words) {
        loft_store_drop(cx, dst);
        *why = "already dense";
        return 0;
    }
    s = &cx->stores[slot];
    {
        uint8_t *tbuf = s->buf; s->buf = d->buf; d->buf = tbuf;
        uint32_t tsz = s->size; s->size = d->size; d->size = tsz;
        loft_bits tb;
        tb = s->claims; s->claims = d->claims; d->claims = tb;
        tb = s->referenced; s->referenced = d->referenced; d->referenced = tb;
        tb = s->removed; s->removed = d->removed; d->removed = tb;
        tb = s->lazy_free; s->lazy_free = d->lazy_free; d->lazy_free = tb;
        tb = s->parked_set; s->parked_set = d->parked_set; d->parked_set = tb;
    }
    s->serial = d->serial;
    s->released_root = d->released_root;
    memcpy(s->parked_heads, d->parked_heads, sizeof s->parked_heads);
    s->parked_count = d->parked_count;
    s->claimed_end = d->claimed_end;
    s->free_root = d->free_root;
    s->wild = d->wild;
    s->dead_words = d->dead_words;
    s->needs_coalesce = d->needs_coalesce;
    s->lazy = d->lazy;
    s->defined = d->defined;
    s->no_park = d->no_park;
    s->nplaced = 0;
    loft_h_reshaped(cx, s);
    loft_store_drop(cx, dst);
    return before_words - after_words;
}


static int loft_image_load(loft_cx *cx, loft_ref r, loft_str path, const loft_sidecar *sc) {
    const char *who = "store_load";
    if (r.store_nr == 0xFFFF || r.store_nr >= cx->nstores || loft_path_refused(cx, path)) return 0;
    char *p = loft_cpath(cx, path, 0);
    cx->gate_trie_v1 = 0;
    cx->gate_legacy_nul = 0;
    int gate = sc && LOFT_KNOWN(cx->stores[r.store_nr]) == sc->tp ? loft_image_gate(cx, p, sc, who, 1) : 1;
    if (p[0] == 0 || gate == 0) {
        free(p);
        return 0;
    }
    int trie_v1 = cx->gate_trie_v1;
    int legacy_nul = cx->gate_legacy_nul;
    cx->gate_trie_v1 = 0;
    cx->gate_legacy_nul = 0;
    FILE *f = fopen(p, "rb");
    free(p);
    if (!f) return 0;
    size_t cap = 1 << 16, n = 0, got;
    uint8_t *bytes = (uint8_t *) malloc(cap);
    if (!bytes) { fputs("loft: out of memory\n", stderr); abort(); }
    while ((got = fread(bytes + n, 1, cap - n, f)) > 0) {
        n += got;
        if (n == cap) {
            cap *= 2;
            bytes = (uint8_t *) realloc(bytes, cap);
            if (!bytes) { fputs("loft: out of memory\n", stderr); abort(); }
        }
    }
    fclose(f);
    {
        /* `@FR-S-Guard`: before the image or its sidecar is read for what it holds. */
        char *q = loft_cpath(cx, path, 0);
        char why[200];
        if (!loft_guard_holds(cx, q, bytes, n, why, sizeof why)) {
            /* Read with a warning: a guard a write did not know of would otherwise cost a good
             * save, and the walk below still holds the image to its numbers. */
            fprintf(stderr, "%s: %s \xe2\x80\x94 %s; it is loaded as it is.  Remove %s.guard if the change was meant.\n", who, q, why, q);
        }
        free(q);
    }
    /* `store_load` asks for at least the header before it reads (`image_at_least`): a shorter
     * file is no image and says nothing. */
    if (n < 16) {
        free(bytes);
        return 0;
    }
#ifdef LOFT_UPGRADE
    if (gate == 3) {
        /* `load_upgraded`: converted in memory; the file is left as it is. */
        char *q = loft_cpath(cx, path, 0);
        char *text = loft_image_sidecar(cx, q);
        loft_ub why = { 0, 0, 0 };
        int ok = text && loft_up_load(cx, r, sc, text, bytes, n, q, &why);
        if (!text) {
            free(bytes);
            loft_ub_puts(cx, &why, "its layout sidecar could not be read again");
        }
        if (!ok) {
            fprintf(stderr, "%s: refusing %s \xe2\x80\x94 it was written with a different layout, and it cannot be converted to this program's: %s.\n",
                    who, q, loft_ub_str(cx, &why));
        }
        loft_ub_free(cx, &why);
        free(text);
        free(q);
        return ok;
    }
#else
    /* No converter in this unit: an image of another layout is never read raw. */
    if (gate == 3) {
        free(bytes);
        return 0;
    }
#endif
    long recorded = -1;
    if (sc && sc->types) {
        char *q = loft_cpath(cx, path, 0);
        char *text = loft_image_sidecar(cx, q);
        recorded = loft_sidecar_slot(cx, text);
        free(text);
        free(q);
    }
    char *what = loft_cstr_own(cx, path);
    int ok = loft_image_adopt(cx, r, bytes, n, sc, recorded, what, "store_load");
    free(what);
    if (ok) cx->stores[r.store_nr].legacy_nul = (uint8_t) legacy_nul;
    if (ok && trie_v1) loft_trie_refile(cx, sc->types, sc->tp, r.store_nr);
    if (ok && gate == 2) loft_rekey_image(cx, sc, r);
    if (ok && !getenv("LOFT_NO_COMPACT_ON_LOAD")) {
        const char *cwhy = 0;
        uint32_t saved = loft_compact_slot(cx, loft_T, loft_T_n, r.store_nr, &cwhy);
        if (getenv("LOFT_LOADER_STATS")) {
            if (!cwhy)
                fprintf(stderr, "store_load: compacted #%u \xe2\x80\x94 %u words returned\n", (unsigned) r.store_nr, (unsigned) saved);
            else
                fprintf(stderr, "store_load: not compacted #%u \xe2\x80\x94 %s\n", (unsigned) r.store_nr, cwhy);
        }
    }
    return ok;
}

/* `load_bytes_from` / `Store::load`: image `bytes` (malloc'd, `n` long, taken over) adopted as the
 * store `r` names — a store keeps its type and its liveness, its allocator state re-derived from
 * the image's own blocks; with `validate` an image whose block structure does not hold is
 * rejected first and the slot keeps the store it had. */
static int loft_image_adopt(loft_cx *cx, loft_ref r, uint8_t *bytes, size_t n, const loft_sidecar *sc,
                            long recorded, const char *what, const char *who) {
    char reason[160];
    /* The walk below reads which words start a claimed block; the frame check marks them in
     * the pass it makes over the chain anyway. */
    int walks = loft_T && LOFT_KNOWN(cx->stores[r.store_nr]) != 0xFFFF;
    uint64_t *starts = 0;
    if (walks) {
        starts = (uint64_t *) calloc(n / 8 / 64 + 2, sizeof *starts);
        if (!starts) { fputs("loft: out of memory\n", stderr); abort(); }
    }
    const char *bad = loft_image_refusal(cx, bytes, n, reason, sizeof reason, starts);
    if (bad) {
        fprintf(stderr, "%s: refusing %s \xe2\x80\x94 %s.\n", who, what, bad);
        free(starts);
        free(bytes);
        return 0;
    }
    uint32_t words = (uint32_t) (n / 8), unrecorded = 1;
    /* `@FR-S-Sound` at every load (@C178) — the loader asks the walk before anything follows a
     * number the image holds, the rebase below included, so no store a program holds has a
     * length that lies and the accesses reading it need not test one.  The image stands in the
     * slot for the walk and is taken out again: nothing is adopted yet. */
    if (walks) {
        loft_store_t *t = &cx->stores[r.store_nr];
        uint8_t *held_buf = t->buf;
        uint32_t held_size = t->size;
        /* The slot's removed records are the held buffer's; an image has none (`@FR-S-Side`). */
        loft_bits held_removed = t->removed;
        memset(&t->removed, 0, sizeof t->removed);
        t->buf = bytes;
        t->size = words;
        loft_ref root = { r.store_nr, LOFT_ST_PRIMARY, 8, 0 };
        cx->vc_own = recorded >= 0 ? recorded : -1L;
        free(cx->vc_starts);
        cx->vc_starts = starts;
        cx->vc_words = words;
        int sound = loft_store_verify_begun(cx, loft_T, loft_T_n, root);
        cx->vc_own = LOFT_VC_LIVE;
        t->buf = held_buf;
        t->size = held_size;
        t->removed = held_removed;
        if (!sound) {
            fprintf(stderr, "%s: refusing %s \xe2\x80\x94 a number inside it does not hold (the lines above say which).\n", who, what);
            free(bytes);
            return 0;
        }
    }
    /* A store in memory records no length: only a written image does (`(S-Frame)`). */
    memcpy(bytes + 4, &unrecorded, 4);
    loft_store_t *s = &cx->stores[r.store_nr];
    /* `adopt_image`: the image's references re-pointed at this slot, read off its own bytes; a
     * refusal leaves the store as it was. */
    if (sc && sc->types && LOFT_KNOWN(cx->stores[r.store_nr]) == sc->tp) {
        uint8_t *old_buf = s->buf;
        uint32_t old_size = s->size;
        s->buf = bytes;
        s->size = words;
        const char *why = 0;
        int ok = loft_rebase_refs(cx, sc, r.store_nr, recorded, &why);
        s->buf = old_buf;
        s->size = old_size;
        if (!ok) {
            fprintf(stderr, "%s: refusing %s — %s.\n", who, what, why);
            free(bytes);
            return 0;
        }
    }
    if (s->mapped) loft_map_release_hook(cx, s);
    loft_heap_moved(cx, s, s->size, words);
    free(s->buf);
    s->buf = bytes;
    s->size = words;
    s->defined = 1;
    s->no_park = 1;
    s->lazy = 0;
    s->nplaced = 0;
    s->needs_coalesce = 0;
    s->claimed_end = 0;
    s->serial = 0;
    loft_bits_clear(cx, &s->referenced);
    loft_bits_clear(cx, &s->removed);
    loft_st_resync(cx, s);
    return 1;
}

/* ── store_verify (Stores::verify_graph_ok, validate_claims, `@FR-S-Sound`) ─────────────────
 * The ONE walk that says whether a store's numbers hold, asked by `store_verify` and by the
 * loaders for a file from elsewhere: a value followed under its type, every number guarded
 * before it is followed — a record number must name a claimed block that STARTS there, and what
 * each kind keeps in a block must lie inside it.  A problem is reported on stderr and counted,
 * and the walk stops past eight.  The report names the value as `store_verify`: the C's type
 * table carries no field names. */

/* The store the walk is in: which of its words start a claimed block, read off its chain once
 * (the claim set is the allocator's, and an image standing in a slot has none yet), and how
 * deep the walk is. */
#define LOFT_VC_MAX_DEPTH 4096

static void loft_vc_begin(loft_cx *cx, const loft_store_t *s) {
    cx->vc_words = s->size;
    cx->vc_depth = 0;
    cx->vc_starts = (uint64_t *) calloc(((size_t) s->size + 63) / 64 + 1, sizeof *cx->vc_starts);
    if (!cx->vc_starts) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint32_t pos = LOFT_ST_PRIMARY; pos < s->size;) {
        int32_t h;
        memcpy(&h, s->buf + (size_t) pos * 8, 4);
        if (h > 0) cx->vc_starts[pos >> 6] |= (uint64_t) 1 << (pos & 63);
        if (h == 0 || h == INT32_MIN) break;
        uint32_t n = (uint32_t) (h < 0 ? -h : h);
        if (n > s->size - pos) break;
        pos += n;
    }
}

/* The words of the claimed block that starts at `rec`; 0 for a number that is past the store,
 * inside a block, or a free block's. */
static uint32_t loft_vc_block(loft_cx *cx, const loft_store_t *s, uint32_t rec) {
    if (rec < LOFT_ST_PRIMARY || rec >= cx->vc_words || !((cx->vc_starts[rec >> 6] >> (rec & 63)) & 1)) return 0;
    int32_t h;
    memcpy(&h, s->buf + (size_t) rec * 8, 4);
    return h > 0 ? (uint32_t) h : 0;
}

/* Whether a value of `tp` holds anything the walk reads: a vector of plain numbers is sound by
 * its length alone. */
static int loft_vc_holds_numbers(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp) {
    if (tp >= nt) return 1;
    const loft_tdesc *d = &T[tp];
    if (d->kind == LOFT_T_SCALAR) return d->enum_top != 0;
    if (d->kind != LOFT_T_STRUCT) return 1;
    for (uint16_t i = 0; i < d->n; i++) {
        if (loft_vc_holds_numbers(cx, T, nt, d->fields[i].type)) return 1;
    }
    return 0;
}

/* What the walk does with a value of each type, worked out once for a type table (`loft_T` is
 * the unit's, fixed) and kept in `cx->vc_kind` across walks: nothing to read, a text checked
 * in place, or a value walked under its type.  A type past the table is walked, and reported. */
#define LOFT_VC_NONE 0
#define LOFT_VC_TEXT 1
#define LOFT_VC_WALK 2
static void loft_vc_prepare(loft_cx *cx, const loft_tdesc *T, uint32_t nt) {
    if (cx->vc_kind_of == T && cx->vc_kind_n == nt) return;
    free(cx->vc_kind);
    cx->vc_kind = (uint8_t *) malloc(nt ? nt : 1);
    if (!cx->vc_kind) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint32_t i = 0; i < nt; i++)
        cx->vc_kind[i] = !loft_vc_holds_numbers(cx, T, nt, (uint16_t) i) ? LOFT_VC_NONE
                         : T[i].kind == LOFT_T_TEXT                    ? LOFT_VC_TEXT
                                                                       : LOFT_VC_WALK;
    /* Each struct's fields that hold something to read, in order, so a record visits only
     * those: a record of numbers and one text checks the text and nothing else. */
    size_t total = 0;
    for (uint32_t i = 0; i < nt; i++)
        if (T[i].kind == LOFT_T_STRUCT) total += T[i].n;
    free(cx->vc_fields);
    free(cx->vc_field_at);
    cx->vc_fields = (loft_vc_field *) malloc((total ? total : 1) * sizeof *cx->vc_fields);
    cx->vc_field_at = (uint32_t *) malloc(((size_t) nt + 1) * sizeof *cx->vc_field_at);
    if (!cx->vc_fields || !cx->vc_field_at) { fputs("loft: out of memory\n", stderr); abort(); }
    uint32_t at = 0;
    for (uint32_t i = 0; i < nt; i++) {
        cx->vc_field_at[i] = at;
        if (T[i].kind != LOFT_T_STRUCT) continue;
        for (uint16_t f = 0; f < T[i].n; f++) {
            uint16_t ft = T[i].fields[f].type;
            uint8_t k = ft < nt ? cx->vc_kind[ft] : LOFT_VC_WALK;
            if (k == LOFT_VC_NONE) continue;
            cx->vc_fields[at].pos = T[i].fields[f].pos;
            cx->vc_fields[at].type = ft;
            cx->vc_fields[at].target = T[i].fields[f].target;
            /* A layout read from an image's sidecar may predate the record of which collections
             * form a linked group, so there those of one struct value may share elements of
             * one type: the conversion files each collection's own copy. */
            cx->vc_fields[at].group = T == (const loft_tdesc *) loft_T ? T[i].fields[f].group : 1;
            cx->vc_fields[at].kind = k;
            at++;
        }
    }
    cx->vc_field_at[nt] = at;
    cx->vc_kind_of = T;
    cx->vc_kind_n = nt;
}
#define LOFT_VC_KIND(tp) ((tp) < nt ? cx->vc_kind[tp] : LOFT_VC_WALK)

#define LOFT_VC_BAD(...) do { fprintf(stderr, "[cr-check] store_verify: " __VA_ARGS__); fputc('\n', stderr); (*problems)++; } while (0)

/* Who holds a record of an image: `LOFT_VC_PRIVATE`, one slot (a text, a vector's body, a
 * table, a tree), or `LOFT_VC_VALUE`, the record is one value of type `tp`, held at `at`. */
#define LOFT_VC_PRIVATE 1
#define LOFT_VC_VALUE 2
typedef struct loft_vc_held_s { loft_vc_place at; uint16_t tp; uint8_t kind; } loft_vc_held;
static const loft_vc_place loft_vc_nowhere = { 0, 0, 0 };

static uint32_t loft_vc_ones(loft_cx *cx, uint64_t v) {
    (void) cx;
    v = v - ((v >> 1) & 0x5555555555555555ull);
    v = (v & 0x3333333333333333ull) + ((v >> 2) & 0x3333333333333333ull);
    return (uint32_t) ((((v + (v >> 4)) & 0x0F0F0F0F0F0F0F0Full) * 0x0101010101010101ull) >> 56);
}

/* Room for the holder of every record that starts in `cx->vc_starts`. */
static void loft_vc_held_begin(loft_cx *cx) {
    uint32_t groups = (uint32_t) (((uint64_t) cx->vc_words + 63) / 64), n = 0;
    cx->vc_rank = (uint32_t *) malloc(((size_t) groups + 1) * sizeof *cx->vc_rank);
    if (!cx->vc_rank) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint32_t i = 0; i < groups; i++) {
        cx->vc_rank[i] = n;
        n += loft_vc_ones(cx, cx->vc_starts[i]);
    }
    cx->vc_held = (loft_vc_held *) calloc((size_t) n + 1, sizeof *cx->vc_held);
    if (!cx->vc_held) { fputs("loft: out of memory\n", stderr); abort(); }
    cx->vc_values = 0;
}

/* The holder of record `rec`, a block that starts there (`loft_vc_block`). */
static loft_vc_held *loft_vc_held_at(loft_cx *cx, uint32_t rec) {
    uint64_t below = cx->vc_starts[rec >> 6] & (((uint64_t) 1 << (rec & 63)) - 1);
    return &cx->vc_held[cx->vc_rank[rec >> 6] + loft_vc_ones(cx, below)];
}

/* Record `rec` of an image is one slot's alone, and this is its first use: 0, and reported,
 * where another holds it already (`Stores::hold`). */
static int loft_vc_hold(loft_cx *cx, uint32_t rec, uint32_t *problems) {
    if (!cx->vc_held) return 1;
    loft_vc_held *h = loft_vc_held_at(cx, rec);
    if (h->kind) {
        LOFT_VC_BAD("record %u is held by two values", rec);
        return 0;
    }
    h->kind = LOFT_VC_PRIVATE;
    return 1;
}

/* Record `rec` of an image is a value of type `tp`, held at `at`.  1 at its first use, so that
 * it is walked once.  A second one is sound only from a later collection of the same linked
 * group of the same struct value (`@FR-Col-Group`): those share their elements
 * (`Stores::hold_value`). */
static int loft_vc_hold_value(loft_cx *cx, uint32_t rec, uint16_t tp, loft_vc_place at, uint32_t *problems) {
    if (!cx->vc_held) return 1;
    loft_vc_held *h = loft_vc_held_at(cx, rec);
    loft_vc_held was = *h;
    *h = (loft_vc_held) { at, tp, LOFT_VC_VALUE };
    if (!was.kind) return 1;
    if (was.kind != LOFT_VC_VALUE || was.tp != tp || at.group == 0 || was.at.value != at.value
        || was.at.group != at.group || was.at.field >= at.field)
        LOFT_VC_BAD("record %u is held by two values", rec);
    return 0;
}

/* A text slot at `pos` of record `rec`, the slot already known to lie inside the store: the
 * record it names is a claimed block that holds its length, and the bytes are UTF-8. */
static void loft_vc_text(loft_cx *cx, loft_store_t *s, uint32_t rec, uint32_t pos, uint32_t *problems) {
    uint32_t cur = loft_u32(cx, s, rec, pos);
    /* 0 and the forms above INT32_MAX name no record. */
    if (cur == 0 || cur > (uint32_t) INT32_MAX) return;
    uint32_t words = loft_vc_block(cx, s, cur);
    if (!words) {
        LOFT_VC_BAD("text record %u is not a record", cur);
        return;
    }
    if (!loft_vc_hold(cx, cur, problems)) return;
    uint32_t len = loft_u32(cx, s, cur, 4);
    if ((uint64_t) 8 + len > (uint64_t) words * 8) LOFT_VC_BAD("text record %u says %u bytes and is %u words", cur, len, words);
    else if (!loft_utf8_valid(cx, s->buf + (size_t) cur * 8 + 8, len)) LOFT_VC_BAD("text record %u is not UTF-8", cur);
}

static void loft_validate_claims(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp, loft_ref r, uint32_t *problems);

/* Whether a stored reference with store number `sn`, read in store `walked`, names a place of
 * that same store: an image not adopted yet still carries the slot it was written from. */
static int loft_vc_here(loft_cx *cx, uint32_t sn, uint16_t walked) {
    return cx->vc_own == LOFT_VC_LIVE ? sn == walked : (cx->vc_own >= 0 && sn == (uint32_t) cx->vc_own);
}

typedef struct loft_vc_target_s { loft_ref at; uint16_t tp; } loft_vc_target;
/* A value the walk left for later, and the records entered on the way to it. */
typedef struct loft_vc_deeper_s { loft_ref at; uint16_t tp; uint32_t records; loft_vc_place place; } loft_vc_deeper;

static uint32_t loft_vc_target_hash(loft_ref at, uint16_t tp, uint32_t cap) {
    uint64_t k = ((uint64_t) at.rec << 32 ^ (uint64_t) at.pos << 16 ^ tp ^ (uint64_t) at.store_nr << 48) * 0x9E3779B97F4A7C15ull;
    return (uint32_t) (k >> 32) & (cap - 1);
}

/* Queue the place `at` to be walked as a `tp`, once per place and type. */
static void loft_vc_target_push(loft_cx *cx, loft_ref at, uint16_t tp) {
    if (((uint64_t) cx->vc_tq_n + 1) * 2 > cx->vc_th_cap) {
        uint32_t cap = cx->vc_th_cap ? cx->vc_th_cap * 2 : 64;
        uint32_t *th = (uint32_t *) calloc(cap, sizeof *th);
        if (!th) { fputs("loft: out of memory\n", stderr); abort(); }
        for (uint32_t i = 0; i < cx->vc_tq_n; i++) {
            uint32_t h = loft_vc_target_hash(cx->vc_tq[i].at, cx->vc_tq[i].tp, cap);
            while (th[h]) h = (h + 1) & (cap - 1);
            th[h] = i + 1;
        }
        free(cx->vc_th);
        cx->vc_th = th;
        cx->vc_th_cap = cap;
    }
    uint32_t h = loft_vc_target_hash(at, tp, cx->vc_th_cap);
    for (; cx->vc_th[h]; h = (h + 1) & (cx->vc_th_cap - 1)) {
        const loft_vc_target *t = &cx->vc_tq[cx->vc_th[h] - 1];
        if (t->tp == tp && t->at.store_nr == at.store_nr && t->at.rec == at.rec && t->at.pos == at.pos) return;
    }
    if (cx->vc_tq_n == cx->vc_tq_cap) {
        uint32_t cap = cx->vc_tq_cap ? cx->vc_tq_cap * 2 : 32;
        loft_vc_target *q = (loft_vc_target *) realloc(cx->vc_tq, (size_t) cap * sizeof *q);
        if (!q) { fputs("loft: out of memory\n", stderr); abort(); }
        cx->vc_tq = q;
        cx->vc_tq_cap = cap;
    }
    cx->vc_tq[cx->vc_tq_n] = (loft_vc_target) { at, tp };
    cx->vc_th[h] = ++cx->vc_tq_n;
}

/* The place the stored reference at `field` names, when it is one of this store's and the
 * reference's own checks (`LOFT_T_DBREF`) passed: a whole `target` must lie inside the record
 * from that byte, and the place is queued to be walked as a `target`.  A reference that fails
 * its own checks was reported there, and is not followed. */
static void loft_vc_queue_target(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref field, uint16_t target, uint32_t *problems) {
    if (target >= nt) return;
    loft_store_t *s = &cx->stores[field.store_nr];
    uint32_t sn = loft_u32(cx, s, field.rec, field.pos);
    uint32_t to = loft_u32(cx, s, field.rec, field.pos + 4);
    uint32_t at_byte = loft_u32(cx, s, field.rec, field.pos + 8);
    if (to == 0 || !loft_vc_here(cx, sn, field.store_nr)) return;
    uint32_t words = loft_vc_block(cx, s, to);
    if (!words || at_byte < 8 || (uint64_t) at_byte >= (uint64_t) words * 8) return;
    if ((uint64_t) at_byte + T[target].size > (uint64_t) words * 8) {
        LOFT_VC_BAD("stored reference names byte %u of record %u, which holds %u words: no room for its %u-byte target", at_byte, to, words,
                    (unsigned) T[target].size);
        return;
    }
    loft_ref at = { field.store_nr, to, at_byte, 0 };
    loft_vc_target_push(cx, at, target);
}

/* The fields of struct type `tp` at `r` that hold something to read (`loft_vc_prepare`'s
 * list), the record already found to hold the whole struct — so every field it lays out lies
 * inside the store: a text field is checked in place, anything else that holds a number is
 * walked. */
static void loft_vc_fields(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp, loft_ref r, uint32_t *problems) {
    loft_store_t *s = &cx->stores[r.store_nr];
    /* The handle a `File` of an image names was the writing process's: it names none here, and
     * the record opens its own on first use (`@FR-H-Handle`). */
    if (T[tp].file == 2 && cx->vc_own != LOFT_VC_LIVE) loft_set_u32(cx, s, r.rec, r.pos + 28, 0x80000000u);
    const loft_vc_field *f = cx->vc_fields + cx->vc_field_at[tp], *end = cx->vc_fields + cx->vc_field_at[tp + 1];
    uint32_t value = ++cx->vc_values;
    for (uint16_t field = 1; f < end; f++, field++) {
        if (f->kind == LOFT_VC_TEXT) {
            loft_vc_text(cx, s, r.rec, r.pos + f->pos, problems);
            continue;
        }
        loft_ref e = { r.store_nr, r.rec, r.pos + f->pos, 0 };
        cx->vc_at = (loft_vc_place) { value, f->group, field };
        loft_validate_claims(cx, T, nt, f->type, e, problems);
        /* A stored reference is a field (a vector cannot hold one), so its target type is known
         * only here: the place it names must hold a whole value of it, and is walked as one. */
        if (f->target != 0xFFFF && f->type < nt && T[f->type].kind == LOFT_T_DBREF)
            loft_vc_queue_target(cx, T, nt, e, f->target, problems);
    }
}

static void loft_validate_claims_at(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp, loft_ref r, uint32_t *problems);

/* `arena::sound` — the arena of table record `table` at `stride` bytes a slot: a directory that
 * is a record, a chunk for every index below the append cursor, each chunk a record of at least
 * its chunk's words, no record named twice (by two chunks, or by a chunk and the table or the
 * directory).  1 with the cursor in `*next`, or 0 with the first number that does not hold
 * reported. */
static int loft_vc_arena_sound(loft_cx *cx, loft_store_t *s, uint32_t table, uint32_t stride, uint32_t *next, uint32_t *problems) {
    uint32_t dir = loft_u32(cx, s, table, LOFT_AR_DIR_FLD), cursor = loft_u32(cx, s, table, LOFT_AR_NEXT_FLD);
    if (cursor < 1) cursor = 1;
    *next = 1;
    if (dir == 0) {
        if (cursor > 1 || loft_u32(cx, s, table, LOFT_AR_FREE_FLD) != 0) {
            LOFT_VC_BAD("hash arena of table %u has handed out entries and has no directory", table);
            return 0;
        }
        return 1;
    }
    uint32_t words = loft_vc_block(cx, s, dir);
    if (!words) {
        LOFT_VC_BAD("hash arena directory %u is not a record", dir);
        return 0;
    }
    uint32_t cap = (words - 1) * 2;
    int has_last = cursor >= 2;
    uint32_t last = has_last ? loft_ar_chunk_of(cx, cursor - 2) : 0;
    if (has_last && last >= cap) {
        LOFT_VC_BAD("hash arena directory %u holds %u chunks; the table has handed out %u entries", dir, cap, cursor - 1);
        return 0;
    }
    uint32_t *named = (uint32_t *) malloc(((size_t) cap + 2) * sizeof(uint32_t)), nn = 0;
    if (!named) { fputs("loft: out of memory\n", stderr); abort(); }
    named[nn++] = table;
    named[nn++] = dir;
    for (uint32_t k = 0; k < cap; k++) {
        uint32_t rec = loft_u32(cx, s, dir, LOFT_AR_DIR0 + 4 * k);
        if (rec == 0) {
            if (has_last && k <= last) {
                LOFT_VC_BAD("hash arena chunk %u is missing; the table has handed out %u entries", k, cursor - 1);
                free(named);
                return 0;
            }
            continue;
        }
        uint32_t need = loft_ar_chunk_words(cx, k, stride), w = loft_vc_block(cx, s, rec);
        if (!w || w < need) {
            LOFT_VC_BAD("hash arena chunk %u is record %u, which is not a record of %u words", k, rec, need);
            free(named);
            return 0;
        }
        named[nn++] = rec;
    }
    qsort(named, nn, sizeof *named, loft_cmp_u32);
    for (uint32_t i = 1; i < nn; i++) {
        if (named[i] == named[i - 1]) {
            LOFT_VC_BAD("hash arena of table %u names record %u twice", table, named[i]);
            free(named);
            return 0;
        }
    }
    /* The directory and the chunks are this table's alone; the table was held before. */
    for (uint32_t i = 0; i < nn; i++) {
        if (named[i] != table && !loft_vc_hold(cx, named[i], problems)) {
            free(named);
            return 0;
        }
    }
    free(named);
    *next = cursor;
    return 1;
}

/* `hash::sound` — the layout of the table in record `claim`, a claimed block of `room` words
 * holding `size`-byte elements: the stride is the element's (0 on an arena table that borrows);
 * an inline table's buckets and entries lie inside its record; no more buckets are in use than
 * the counts say (an inline table's tombstones included) and the counts are no more than the
 * buckets; an arena is sound (`loft_vc_arena_sound`), each bucket names an index below its
 * cursor, once, or a record that holds an element, and its free list runs through the indices
 * no bucket names.  The entries it names as (record, byte) pairs, `*n` of them (the caller's to
 * free), the byte with `LOFT_VC_OWN_RECORD` set where the entry is a record of its own, or NULL with the first number that does not hold reported. */
#define LOFT_VC_OWN_RECORD 0x80000000u
static uint32_t *loft_vc_hash_entries(loft_cx *cx, loft_store_t *s, uint32_t claim, uint32_t room, uint32_t size, uint32_t *n, uint32_t *problems) {
    *n = 0;
    if (room < LOFT_H_RESERVED) {
        LOFT_VC_BAD("hash table record %u is %u words, too small", claim, room);
        return 0;
    }
    uint32_t flags = loft_u32(cx, s, claim, LOFT_H_STRIDE_FLD);
    uint32_t stride = flags & LOFT_H_STRIDE_MASK, want = loft_h_stride_for(cx, size);
    int inl = (flags & LOFT_H_INLINE) != 0;
    if (stride != want && (stride != 0 || inl)) {
        LOFT_VC_BAD("hash table record %u says entries of %u bytes; its elements take %u", claim, stride, want);
        return 0;
    }
    uint64_t used = 0;
    if (inl) {
        /* A table without `DENSE` is read as it was written, each entry at its bucket. */
        int dense = (flags & LOFT_H_DENSE) != 0, narrow = (flags & LOFT_H_NARROW) != 0;
        uint32_t count = 1u << ((flags >> LOFT_H_COUNT_SHIFT) & 31), sb = narrow ? 4 : 8;
        if (narrow && (!dense || count > LOFT_H_NARROW_MAX)) {
            LOFT_VC_BAD("hash table record %u says narrow buckets with %u buckets%s", claim, count,
                        dense ? "" : " and entries at their buckets");
            return 0;
        }
        uint32_t places = dense ? loft_h_inline_capacity(cx, count) : count;
        if ((uint64_t) LOFT_H_RESERVED + ((uint64_t) count * sb + (uint64_t) places * stride + 7) / 8 > room) {
            LOFT_VC_BAD("hash table record %u says %u buckets and is %u words", claim, count, room);
            return 0;
        }
        uint32_t *out = (uint32_t *) malloc(((size_t) count + 1) * 2 * sizeof(uint32_t));
        uint8_t *named = dense ? (uint8_t *) calloc((size_t) places + 1, 1) : NULL;
        if (!out || (dense && !named)) { fputs("loft: out of memory\n", stderr); abort(); }
        uint32_t e0 = loft_h_ent0(cx, count, sb), last = 0;
        for (uint32_t at = 0; at < count; at++) {
            uint32_t seq = loft_h_bucket_seq(loft_u32(cx, s, claim, LOFT_H_BUCKET0 + at * sb), narrow);
            if (seq != 0) used++;
            if (seq == 0 || seq == LOFT_H_TOMB) continue;
            if (dense && (seq > places || named[seq])) {
                LOFT_VC_BAD("hash table record %u names entry %u twice or past its %u places", claim, seq, places);
                free(out);
                free(named);
                *n = 0;
                return 0;
            }
            if (dense) named[seq] = 1;
            if (seq > last) last = seq;
            out[2 * *n] = claim;
            out[2 * *n + 1] = dense ? loft_h_inline_pos(cx, e0, seq, stride) : e0 + at * stride;
            (*n)++;
        }
        free(named);
        uint32_t live = loft_u32(cx, s, claim, LOFT_H_INLINE_LEN_FLD), tombs = loft_u32(cx, s, claim, LOFT_AR_FREE_FLD);
        uint64_t said = (uint64_t) live + tombs;
        /* An insert takes an empty bucket, never a tombstone's, and a removal leaves its bucket
         * in use: the two counts name every bucket in use, so no entry goes unwalked. */
        if (used != said || said > places) {
            LOFT_VC_BAD("hash table record %u has %llu buckets in use of %u and says %u entries and %u removed", claim,
                        (unsigned long long) used, count, live, tombs);
            free(out);
            *n = 0;
            return 0;
        }
        /* The next insertion number follows the ones handed out: an insert files at it, so one
         * past the entry area would write outside the record. */
        uint32_t next = loft_u32(cx, s, claim, LOFT_AR_NEXT_FLD);
        if (dense && (uint64_t) (next ? next : 1) - 1 != said) {
            LOFT_VC_BAD("hash table record %u hands out entry %u next and says %llu filed", claim, next, (unsigned long long) said);
            free(out);
            *n = 0;
            return 0;
        }
        if (dense && last > said) {
            LOFT_VC_BAD("hash table record %u names entry %u; it has handed out %llu", claim, last, (unsigned long long) said);
            free(out);
            *n = 0;
            return 0;
        }
        return out;
    }
    uint32_t sb = (flags & LOFT_H_TAGGED) ? 8 : LOFT_H_SLOT_BYTES;
    uint32_t count = loft_h_slots_in(cx, room - LOFT_H_RESERVED, sb);
    uint32_t dir = loft_u32(cx, s, claim, LOFT_AR_DIR_FLD), next = 1, k, off;
    if (stride != 0 && !loft_vc_arena_sound(cx, s, claim, stride, &next, problems)) return 0;
    uint8_t *taken = (uint8_t *) calloc(next, 1);
    uint32_t *out = (uint32_t *) malloc(((size_t) count + 1) * 2 * sizeof(uint32_t));
    if (!taken || !out) { fputs("loft: out of memory\n", stderr); abort(); }
    for (uint32_t i = 0; i < count; i++) {
        uint32_t slot = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * sb);
        if (slot == 0) continue;
        used++;
        if (stride == 0 || (slot & LOFT_H_SLOT_RECORD) != 0) {
            uint32_t rec = slot & ~LOFT_H_SLOT_RECORD, w = loft_vc_block(cx, s, rec);
            if (!w || 8 + (uint64_t) size > (uint64_t) w * 8) {
                LOFT_VC_BAD("hash entry record %u is not a record that holds an element", rec);
                goto refuse;
            }
            out[2 * *n] = rec;
            out[2 * *n + 1] = 8 | LOFT_VC_OWN_RECORD;
            (*n)++;
            continue;
        }
        if (slot >= next) {
            LOFT_VC_BAD("hash bucket %u names entry %u; the table has handed out %u", i, slot, next - 1);
            goto refuse;
        }
        if (taken[slot]) {
            LOFT_VC_BAD("hash entry %u is named by two buckets", slot);
            goto refuse;
        }
        taken[slot] = 1;
        loft_ar_locate(cx, slot, stride, &k, &off);
        out[2 * *n] = loft_ar_chunk_rec(cx, s, dir, k);
        out[2 * *n + 1] = off;
        (*n)++;
    }
    uint32_t len = loft_u32(cx, s, claim, LOFT_H_LEN_FLD);
    if (used > len || len > count) {
        LOFT_VC_BAD("hash table record %u has %llu buckets in use of %u and says %u entries", claim, (unsigned long long) used, count,
                    len);
        goto refuse;
    }
    for (uint32_t at = stride != 0 ? loft_u32(cx, s, claim, LOFT_AR_FREE_FLD) : 0; at != 0;) {
        if (at >= next) {
            LOFT_VC_BAD("hash arena free list names entry %u; the table has handed out %u", at, next - 1);
            goto refuse;
        }
        if (taken[at]) {
            LOFT_VC_BAD("hash arena free list names entry %u, which is in use or listed twice", at);
            goto refuse;
        }
        taken[at] = 1;
        loft_ar_locate(cx, at, stride, &k, &off);
        at = loft_u32(cx, s, loft_ar_chunk_rec(cx, s, dir, k), off);
    }
    free(taken);
    return out;
refuse:
    free(taken);
    free(out);
    *n = 0;
    return 0;
}

/* `radix_tree::sound` — the shape of the tree in record `tree`, a claimed block of `words`
 * words: every node id is one the tree minted, no node is reached twice, a node has both
 * children, points back at the node above it and tests a later bit than that one, the leaves
 * and nodes are as many as the header says, the free nodes form a list.  No call stack per
 * level: a trie is as deep as its longest key.  The records its leaves name, in key order, then
 * a trie's null-key record (`*n` of them, the caller's to free), or NULL with the first number
 * that does not hold reported. */
static uint32_t *loft_vc_tree_recs(loft_cx *cx, loft_store_t *s, uint32_t tree, uint32_t words, int trie, uint32_t *n, uint32_t *problems) {
    if ((uint64_t) words * 8 < LOFT_RX_HDR) {
        LOFT_VC_BAD("tree record %u holds %u words, less than its header", tree, words);
        return 0;
    }
    uint32_t room = (words * 8 - LOFT_RX_HDR) / LOFT_RX_NODE_SIZE;
    uint32_t minted = loft_u32(cx, s, tree, LOFT_RX_NODES), len = loft_u32(cx, s, tree, LOFT_RX_LEN);
    if (minted > room) {
        LOFT_VC_BAD("tree record %u says %u nodes; it has room for %u", tree, minted, room);
        return 0;
    }
    typedef struct { int32_t slot; uint32_t above_bit, above; uint8_t has_bit; } loft_vc_todo;
    uint8_t *seen = (uint8_t *) calloc((size_t) minted + 1, 1);
    /* A node pushes two and pops one, so the stack never holds more than a slot per node and
     * one; the records are a node's children at most. */
    loft_vc_todo *todo = (loft_vc_todo *) malloc(((size_t) minted + 2) * sizeof *todo);
    uint32_t *recs = (uint32_t *) malloc(((size_t) minted + 3) * sizeof(uint32_t));
    if (!seen || !todo || !recs) { fputs("loft: out of memory\n", stderr); abort(); }
    size_t ntodo = 0;
    uint32_t nrecs = 0, live = 0;
    int ok = 1;
    int32_t top;
    memcpy(&top, loft_at(cx, s, tree, LOFT_RX_TOP), 4);
    todo[ntodo++] = (loft_vc_todo){ top, 0, 0, 0 };
    while (ok && ntodo > 0) {
        loft_vc_todo t = todo[--ntodo];
        if (t.slot == 0) {
            if (t.above != 0) {
                LOFT_VC_BAD("tree node %u lacks a child", t.above);
                ok = 0;
            }
        } else if (t.slot > 0) {
            if (nrecs > minted + 1) {
                LOFT_VC_BAD("tree record %u leads to more records than its nodes can", tree);
                ok = 0;
            } else recs[nrecs++] = (uint32_t) t.slot;
        } else {
            uint32_t node = t.slot == INT32_MIN ? 0 : (uint32_t) -t.slot;
            if (node == 0 || node > minted) {
                LOFT_VC_BAD("tree node %u is not a node of its tree", node);
                ok = 0;
            } else if (seen[node]) {
                LOFT_VC_BAD("tree node %u is reached twice", node);
                ok = 0;
            } else {
                seen[node] = 1;
                live++;
                uint32_t bit = loft_u32(cx, s, tree, loft_rx_node_off(cx, node));
                int32_t f, tr;
                memcpy(&f, loft_at(cx, s, tree, loft_rx_child_off(cx, node, 0)), 4);
                memcpy(&tr, loft_at(cx, s, tree, loft_rx_child_off(cx, node, 1)), 4);
                if (t.has_bit && bit <= t.above_bit) {
                    LOFT_VC_BAD("tree node %u tests bit %u, no later than the node above it", node, bit);
                    ok = 0;
                } else if (loft_u32(cx, s, tree, loft_rx_node_off(cx, node) + 4) != t.above) {
                    LOFT_VC_BAD("tree node %u does not point back at the node above it", node);
                    ok = 0;
                } else {
                    /* The true side is pushed first, so the false side is walked first. */
                    todo[ntodo++] = (loft_vc_todo){ tr, bit, node, 1 };
                    todo[ntodo++] = (loft_vc_todo){ f, bit, node, 1 };
                }
            }
        }
    }
    if (ok && (nrecs != len || live != (len ? len - 1 : 0))) {
        LOFT_VC_BAD("tree record %u says it holds %u records; its %u nodes lead to %u", tree, len, live, nrecs);
        ok = 0;
    }
    uint32_t freed = 0;
    for (uint32_t f = loft_u32(cx, s, tree, LOFT_RX_FREE); ok && f != 0;) {
        if (f > minted || seen[f]) {
            LOFT_VC_BAD("tree record %u lists node %u as free, which it is not", tree, f);
            ok = 0;
            break;
        }
        seen[f] = 1;
        freed++;
        f = loft_u32(cx, s, tree, loft_rx_child_off(cx, f, 0));
    }
    if (ok && live + freed != minted) {
        LOFT_VC_BAD("tree record %u minted %u nodes; %u are in the tree and %u are free", tree, minted, live, freed);
        ok = 0;
    }
    free(seen);
    free(todo);
    if (!ok) {
        free(recs);
        return 0;
    }
    if (trie) {
        uint32_t w = loft_u32(cx, s, tree, LOFT_RX_SLOT);
        if (w & LOFT_RX_SLOT_TAG) recs[nrecs++] = w & ~LOFT_RX_SLOT_TAG;
    }
    *n = nrecs;
    return recs;
}

/* `btree::sound` — the shape of the tree in arena record `a`, a claimed block of `words` words:
 * every node number names a node of the arena, no node is reached twice, a node holds no more
 * slots than it has, the leaves are chained in the order the descent finds them, the free
 * nodes form a list.  The order of the keys is left alone: a badly sorted tree answers wrongly
 * and stays inside its store doing so. */
typedef struct {
    loft_store_t *s;
    uint32_t a, used;
    int text_key;
    uint8_t *seen;
    uint32_t *leaves, nleaves;
    uint32_t *recs, nrecs;
    uint32_t *problems;
} loft_vc_tree;

/* The subtree at `n`, `depth` levels above the leaves: 1 when it holds, its smallest record in
 * `least`. */
static int loft_vc_tree_node(loft_cx *cx, loft_vc_tree *t, uint32_t n, uint32_t depth, uint32_t *least) {
    uint32_t *problems = t->problems;
    if (n == 0 || n >= t->used) {
        LOFT_VC_BAD("index node %u is not a node of its arena", n);
        return 0;
    }
    if (t->seen[n]) {
        LOFT_VC_BAD("index node %u is reached twice", n);
        return 0;
    }
    t->seen[n] = 1;
    uint32_t c = loft_bt_count(cx, t->s, t->a, n);
    if (c > LOFT_BT_FANOUT) {
        LOFT_VC_BAD("index node %u says it holds %u slots", n, c);
        return 0;
    }
    uint32_t skip = loft_bt_get16(cx, t->s, t->a, n, LOFT_BT_N_SKIP);
    if (skip > LOFT_BT_MAX_SKIP || (skip > 0 && !t->text_key)) {
        LOFT_VC_BAD("index node %u keeps a %u-byte prefix", n, skip);
        return 0;
    }
    uint32_t kind = loft_bt_get16(cx, t->s, t->a, n, LOFT_BT_N_LEAF);
    if (depth == 0) {
        if (kind != 1) {
            LOFT_VC_BAD("index node %u at leaf depth is no leaf", n);
            return 0;
        }
        t->leaves[t->nleaves++] = n;
        for (uint32_t i = 0; i < c; i++) t->recs[t->nrecs++] = loft_bt_rec(cx, t->s, t->a, n, i);
        *least = c == 0 ? 0 : loft_bt_rec(cx, t->s, t->a, n, 0);
        return 1;
    }
    if (kind != 0 || c == 0) {
        LOFT_VC_BAD("index node %u above leaf depth is no inner node", n);
        return 0;
    }
    for (uint32_t i = 0; i < c; i++) {
        uint32_t min = 0;
        if (!loft_vc_tree_node(cx, t, loft_bt_child(cx, t->s, t->a, n, i), depth - 1, &min)) return 0;
        if (i == 0) *least = min;
        else if (loft_bt_rec(cx, t->s, t->a, n, i) != min) {
            LOFT_VC_BAD("index node %u slot %u names record %u, not the first record below it", n, i, loft_bt_rec(cx, t->s, t->a, n, i));
            return 0;
        }
    }
    return 1;
}

/* The records the leaves of arena `a` name, in order (`*n` of them, the caller's to free), or
 * NULL with the first number that does not hold reported. */
static uint32_t *loft_vc_index(loft_cx *cx, loft_store_t *s, uint32_t a, uint32_t words, int text_key, uint32_t *n, uint32_t *problems) {
    uint64_t fit = ((uint64_t) words * 8 - 8) / LOFT_BT_NODE;
    if (fit < LOFT_BT_FIRST_CAP) {
        LOFT_VC_BAD("index arena %u holds %u words, less than a tree needs", a, words);
        return 0;
    }
    uint32_t used = loft_bt_hdr(cx, s, a, LOFT_BT_H_USED), cap = loft_bt_hdr(cx, s, a, LOFT_BT_H_CAP);
    if (used < 2 || used > fit || cap > fit || used > cap) {
        LOFT_VC_BAD("index arena %u says %u of %u nodes are used; it has room for %llu", a, used, cap, (unsigned long long) fit);
        return 0;
    }
    uint32_t height = loft_bt_hdr(cx, s, a, LOFT_BT_H_HEIGHT);
    if (height > LOFT_BT_MAX_HEIGHT) {
        LOFT_VC_BAD("index arena %u says the tree is %u levels high", a, height);
        return 0;
    }
    loft_vc_tree t = { s, a, used, text_key, 0, 0, 0, 0, 0, problems };
    t.seen = (uint8_t *) calloc(used, 1);
    t.leaves = (uint32_t *) malloc((size_t) used * sizeof(uint32_t));
    t.recs = (uint32_t *) malloc(((size_t) used * LOFT_BT_FANOUT + 1) * sizeof(uint32_t));
    if (!t.seen || !t.leaves || !t.recs) { fputs("loft: out of memory\n", stderr); abort(); }
    uint32_t least = 0;
    int ok = loft_vc_tree_node(cx, &t, loft_bt_hdr(cx, s, a, LOFT_BT_H_ROOT), height, &least);
    if (ok && t.nrecs != loft_bt_hdr(cx, s, a, LOFT_BT_H_LEN)) {
        LOFT_VC_BAD("index arena %u says it holds %u records; its leaves hold %u", a, loft_bt_hdr(cx, s, a, LOFT_BT_H_LEN), t.nrecs);
        ok = 0;
    }
    if (ok && (loft_bt_hdr(cx, s, a, LOFT_BT_H_FIRST) != t.leaves[0] || loft_bt_hdr(cx, s, a, LOFT_BT_H_LAST) != t.leaves[t.nleaves - 1])) {
        LOFT_VC_BAD("index arena %u names another first or last leaf than its tree has", a);
        ok = 0;
    }
    for (uint32_t k = 0; ok && k < t.nleaves; k++) {
        uint32_t prev = k == 0 ? 0 : t.leaves[k - 1], next = k + 1 < t.nleaves ? t.leaves[k + 1] : 0;
        if (loft_bt_get(cx, s, a, t.leaves[k], LOFT_BT_N_PREV) != prev || loft_bt_get(cx, s, a, t.leaves[k], LOFT_BT_N_NEXT) != next) {
            LOFT_VC_BAD("index leaf %u is not chained to its neighbours", t.leaves[k]);
            ok = 0;
        }
    }
    /* The free nodes: a list through the next link, each a node the tree does not use. */
    for (uint32_t f = loft_bt_hdr(cx, s, a, LOFT_BT_H_FREE); ok && f != 0; f = loft_bt_get(cx, s, a, f, LOFT_BT_N_NEXT)) {
        if (f >= used || t.seen[f] || loft_bt_get16(cx, s, a, f, LOFT_BT_N_LEAF) != 2) {
            LOFT_VC_BAD("index arena %u lists node %u as free, which it is not", a, f);
            ok = 0;
            break;
        }
        t.seen[f] = 1;
    }
    free(t.seen);
    free(t.leaves);
    if (!ok) {
        free(t.recs);
        return 0;
    }
    *n = t.nrecs;
    return t.recs;
}

static void loft_validate_claims(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp, loft_ref r, uint32_t *problems) {
    if (*problems > 8) return;
    if (cx->vc_depth > LOFT_VC_MAX_DEPTH) {
        if (cx->vc_deep_n == cx->vc_deep_cap) {
            uint32_t cap = cx->vc_deep_cap ? cx->vc_deep_cap * 2 : 32;
            loft_vc_deeper *q = (loft_vc_deeper *) realloc(cx->vc_deep, (size_t) cap * sizeof *q);
            if (!q) { fputs("loft: out of memory\n", stderr); abort(); }
            cx->vc_deep = q;
            cx->vc_deep_cap = cap;
        }
        cx->vc_deep[cx->vc_deep_n++] = (loft_vc_deeper) { r, tp, cx->vc_records, cx->vc_at };
        return;
    }
    cx->vc_depth++;
    loft_validate_claims_at(cx, T, nt, tp, r, problems);
    cx->vc_depth--;
}

/* `loft_validate_claims` of a value in a record the walk enters.  A path that enters more
 * records than the store has words enters one twice: a ring of records naming each other. */
static void loft_vc_enter(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp, loft_ref r, uint32_t *problems) {
    if (cx->vc_records >= cx->stores[r.store_nr].size) {
        LOFT_VC_BAD("records that name each other%s", "");
        return;
    }
    cx->vc_records++;
    cx->vc_at = loft_vc_nowhere;
    loft_validate_claims(cx, T, nt, tp, r, problems);
    cx->vc_records--;
}

/* The walk over `r` and everything below it: what lies `LOFT_VC_MAX_DEPTH` levels down is walked
 * from `cx->vc_deep`, the last one first, so a list of any length is followed without a stack
 * as deep as it (`Stores::claims_walk_deeper`). */
static void loft_vc_walk(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp, loft_ref r, uint32_t *problems) {
    cx->vc_depth = 0;
    cx->vc_records = 0;
    cx->vc_at = loft_vc_nowhere;
    loft_validate_claims(cx, T, nt, tp, r, problems);
    while (*problems <= 8 && cx->vc_deep_n > 0) {
        loft_vc_deeper d = cx->vc_deep[--cx->vc_deep_n];
        cx->vc_depth = 0;
        cx->vc_records = d.records;
        cx->vc_at = d.place;
        loft_validate_claims(cx, T, nt, d.tp, d.at, problems);
    }
}

static void loft_validate_claims_at(loft_cx *cx, const loft_tdesc *T, uint32_t nt, uint16_t tp, loft_ref r, uint32_t *problems) {
    if (r.store_nr >= cx->nstores) {
        LOFT_VC_BAD("ref #%u.%u,%u \xe2\x80\x94 store out of range", (unsigned) r.store_nr, r.rec, r.pos);
        return;
    }
    loft_store_t *s = &cx->stores[r.store_nr];
    if (!s->live) {
        LOFT_VC_BAD("ref #%u.%u,%u \xe2\x80\x94 store FREED", (unsigned) r.store_nr, r.rec, r.pos);
        return;
    }
    uint32_t cap = s->size;
    if (tp >= nt) {
        LOFT_VC_BAD("type %u out of range", (unsigned) tp);
        return;
    }
    const loft_tdesc *d = &T[tp];
    /* Read before a value below this one is walked. */
    loft_vc_place at = cx->vc_at;
    /* The value itself lies inside the store, whatever it is: every arm reads it. */
    if (r.rec >= cap || (uint64_t) r.rec * 8 + r.pos + (d->size ? d->size : 1) > (uint64_t) cap * 8) {
        LOFT_VC_BAD("ref #%u.%u,%u \xe2\x80\x94 beyond store capacity (%u words)", (unsigned) r.store_nr, r.rec, r.pos, cap);
        return;
    }
    switch (d->kind) {
    case LOFT_T_TEXT:
        loft_vc_text(cx, s, r.rec, r.pos, problems);
        return;
    case LOFT_T_STRUCT:
        loft_vc_fields(cx, T, nt, tp, r, problems);
        return;
    /* Every collection's slot holds 0 for an empty one and 0xFFFFFFFF for a null one, and neither
     * names a record. */
    case LOFT_T_VECTOR: {
        uint32_t cur = loft_u32(cx, s, r.rec, r.pos);
        if (cur == 0 || cur == 0xFFFFFFFFu) return;
        uint32_t words = loft_vc_block(cx, s, cur);
        if (!words) {
            LOFT_VC_BAD("vector record %u is not a record", cur);
            return;
        }
        if (!loft_vc_hold(cx, cur, problems)) return;
        uint32_t len = loft_u32(cx, s, cur, 4), size = d->elem < nt ? T[d->elem].size : 0;
        if ((uint64_t) 8 + (uint64_t) len * size > (uint64_t) words * 8) {
            LOFT_VC_BAD("vector record %u says %u elements of %u bytes and is %u words", cur, len, size, words);
            return;
        }
        uint8_t k = LOFT_VC_KIND(d->elem);
        if (k == LOFT_VC_NONE) return;
        /* The length check above put every element inside the record: a text or a struct
         * element is checked in place, anything else walked. */
        if (k == LOFT_VC_TEXT) {
            for (uint32_t i = 0; i < len && *problems <= 8; i++) loft_vc_text(cx, s, cur, 8 + size * i, problems);
            return;
        }
        /* An element type outside the table (a vector typed before its element, 0xFFFF) has
         * no fields to read, as its size above is 0. */
        if (d->elem < nt && T[d->elem].kind == LOFT_T_STRUCT) {
            cx->vc_records++;
            for (uint32_t i = 0; i < len && *problems <= 8; i++) {
                loft_ref e = { r.store_nr, cur, 8 + size * i, 0 };
                loft_vc_fields(cx, T, nt, d->elem, e, problems);
            }
            cx->vc_records--;
            return;
        }
        for (uint32_t i = 0; i < len && *problems <= 8; i++) {
            loft_ref e = { r.store_nr, cur, 8 + size * i, 0 };
            loft_vc_enter(cx, T, nt, d->elem, e, problems);
        }
        return;
    }
    case LOFT_T_CHILD: {
        uint32_t c = loft_u32(cx, s, r.rec, r.pos);
        if (c == 0) return;
        uint32_t words = loft_vc_block(cx, s, c);
        if (!words) {
            LOFT_VC_BAD("child record %u is not a record", c);
            return;
        }
        if ((uint64_t) 8 + (d->elem < nt ? T[d->elem].size : 0) > (uint64_t) words * 8) {
            LOFT_VC_BAD("child record %u is %u words, too small for its type", c, words);
            return;
        }
        if (!loft_vc_hold_value(cx, c, d->elem, loft_vc_nowhere, problems)) return;
        loft_ref e = { r.store_nr, c, 8, 0 };
        loft_vc_enter(cx, T, nt, d->elem, e, problems);
        return;
    }
    case LOFT_T_ENUM: {
        uint8_t b = *loft_at(cx, s, r.rec, r.pos);
        int e = (int) b - 1;
        if (e >= 0 && e < d->n && d->variants[e] != 0xFFFF) loft_validate_claims(cx, T, nt, d->variants[e], r, problems);
        else if (b != 0 && b != 255 && e >= d->n) LOFT_VC_BAD("enum byte %u at record %u names no variant", (unsigned) b, r.rec);
        return;
    }
    case LOFT_T_SCALAR:
        /* A plain enum's byte names a variant or is null. */
        if (d->enum_top) {
            uint8_t b = *loft_at(cx, s, r.rec, r.pos);
            if (b != 0 && b != 255 && b > d->enum_top) LOFT_VC_BAD("enum byte %u at record %u names no variant", (unsigned) b, r.rec);
        }
        return;
    case LOFT_T_HASH: {
        /* The table's layout is checked whole before an entry of it is believed
         * (`loft_vc_hash_entries`): every entry it names then lies inside a record, and an insert
         * after the load writes only where the layout says. */
        uint32_t cur = loft_u32(cx, s, r.rec, r.pos);
        if (cur == 0 || cur == 0xFFFFFFFFu) return;
        uint32_t room = loft_vc_block(cx, s, cur);
        if (!room) {
            LOFT_VC_BAD("hash table record %u is not a record", cur);
            return;
        }
        if (!loft_vc_hold(cx, cur, problems)) return;
        uint32_t n, *ents = loft_vc_hash_entries(cx, s, cur, room, d->elem < nt ? T[d->elem].size : 0, &n, problems);
        for (uint32_t i = 0; i < n && *problems <= 8; i++) {
            loft_ref e = { r.store_nr, ents[2 * i], ents[2 * i + 1] & ~LOFT_VC_OWN_RECORD, 0 };
            if ((ents[2 * i + 1] & LOFT_VC_OWN_RECORD) && !loft_vc_hold_value(cx, e.rec, d->elem, at, problems)) continue;
            loft_vc_enter(cx, T, nt, d->elem, e, problems);
        }
        /* `(S-Inline)` — a table written with its entries at their buckets, sound as written, is
         * made dense before anything reads it through this build's placement. */
        if (ents && *problems == 0 && loft_h_written_at_buckets(cx, s, cur) && !loft_h_inline_densify(cx, s, cur))
            LOFT_VC_BAD("hash table record %u holds more entries than its buckets keep", cur);
        free(ents);
        return;
    }
    case LOFT_T_ORDERED: {
        uint32_t cur = loft_u32(cx, s, r.rec, r.pos);
        if (cur == 0 || cur == 0xFFFFFFFFu) return;
        uint32_t words = loft_vc_block(cx, s, cur);
        if (!words) {
            LOFT_VC_BAD("array record %u is not a record", cur);
            return;
        }
        if (!loft_vc_hold(cx, cur, problems)) return;
        uint32_t len = loft_u32(cx, s, cur, 4);
        if ((uint64_t) 8 + (uint64_t) len * 4 > (uint64_t) words * 8) {
            LOFT_VC_BAD("array record %u says %u elements and is %u words", cur, len, words);
            return;
        }
        for (uint32_t i = 0; i < len && *problems <= 8; i++) {
            uint32_t elm = loft_u32(cx, s, cur, 8 + 4 * i);
            if (elm == 0) continue;
            uint32_t ew = loft_vc_block(cx, s, elm);
            if (!ew || (uint64_t) 8 + (d->elem < nt ? T[d->elem].size : 0) > (uint64_t) ew * 8) {
                LOFT_VC_BAD("array element %u is said to be record %u, which is not one that holds it", i, elm);
                return;
            }
            if (!loft_vc_hold_value(cx, elm, d->elem, at, problems)) continue;
            loft_ref e = { r.store_nr, elm, 8, 0 };
            loft_vc_enter(cx, T, nt, d->elem, e, problems);
        }
        return;
    }
    case LOFT_T_RADIX:
    case LOFT_T_TRIE: {
        /* A spatial / trie slot names its tree record.  The tree's shape is checked whole
         * before a node of it is believed, and every record a leaf names — and the record a
         * trie keeps for its null key — is then a record that holds an element, walked as one. */
        uint32_t cur = loft_u32(cx, s, r.rec, r.pos);
        if (cur == 0 || cur == 0xFFFFFFFFu) return;
        uint32_t words = loft_vc_block(cx, s, cur);
        if (!words) {
            LOFT_VC_BAD("tree record %u is not a record", cur);
            return;
        }
        if (!loft_vc_hold(cx, cur, problems)) return;
        uint32_t n = 0, *rows = loft_vc_tree_recs(cx, s, cur, words, d->kind == LOFT_T_TRIE, &n, problems);
        if (!rows) return;
        uint64_t need = (uint64_t) 8 + (d->elem < nt ? T[d->elem].size : 0);
        for (uint32_t i = 0; i < n && *problems <= 8; i++) {
            uint32_t w = loft_vc_block(cx, s, rows[i]);
            if (!w) LOFT_VC_BAD("tree leaf record %u is not a record", rows[i]);
            else if (need > (uint64_t) w * 8) LOFT_VC_BAD("tree leaf record %u holds %u words, less than its element", rows[i], w);
            else if (loft_vc_hold_value(cx, rows[i], d->elem, at, problems)) {
                loft_ref e = { r.store_nr, rows[i], 8, 0 };
                loft_vc_enter(cx, T, nt, d->elem, e, problems);
            }
        }
        free(rows);
        return;
    }
    case LOFT_T_DBREF: {
        /* A stored reference: a store, a record and a place in it.  One into this store names
         * a record of it and a place inside that record, and the field that holds it has the
         * place walked as its target type (`loft_vc_queue_target`); one into another store is
         * checked for its store number — and an image that is not adopted yet holds none. */
        uint32_t sn = loft_u32(cx, s, r.rec, r.pos);
        uint32_t to = loft_u32(cx, s, r.rec, r.pos + 4);
        uint32_t at_byte = loft_u32(cx, s, r.rec, r.pos + 8);
        int here = loft_vc_here(cx, sn, r.store_nr);
        /* Null, or reads null: the record it named was removed (`@FR-H-Removed`). */
        if (to == 0 || (here && loft_st_is_removed(cx, s, to))) return;
        if (here) {
            uint32_t words = loft_vc_block(cx, s, to);
            if (!words) LOFT_VC_BAD("stored reference names record %u, which is not a record", to);
            else if (at_byte < 8 || (uint64_t) at_byte >= (uint64_t) words * 8)
                LOFT_VC_BAD("stored reference names byte %u of record %u, which holds %u words", at_byte, to, words);
        } else if (cx->vc_own != LOFT_VC_LIVE) {
            LOFT_VC_BAD("stored reference names store #%u, which is not part of the file", sn);
        } else if (sn != 0xFFFFu && sn >= cx->nstores) {
            LOFT_VC_BAD("stored DbRef names store #%u, out of range", sn);
        }
        return;
    }
    case LOFT_T_INDEX: {
        /* An index slot names the arena record its tree lives in.  The tree's shape is checked
         * whole before a node of it is believed, and every record a leaf names is then a
         * record that holds an element, walked as one. */
        uint32_t cur = loft_u32(cx, s, r.rec, r.pos);
        if (cur == 0 || cur == 0xFFFFFFFFu) return;
        uint32_t words = loft_vc_block(cx, s, cur);
        if (!words) {
            LOFT_VC_BAD("index arena %u is not a record", cur);
            return;
        }
        if (!loft_vc_hold(cx, cur, problems)) return;
        uint32_t n = 0, *rows = loft_vc_index(cx, s, cur, words, d->keys && loft_bt_is_text(cx, d->keys), &n, problems);
        if (!rows) return;
        uint64_t need = (uint64_t) 8 + (d->elem < nt ? T[d->elem].size : 0);
        for (uint32_t i = 0; i < n && *problems <= 8; i++) {
            uint32_t w = loft_vc_block(cx, s, rows[i]);
            if (!w) LOFT_VC_BAD("index record %u is not a record", rows[i]);
            else if (need > (uint64_t) w * 8) LOFT_VC_BAD("index record %u holds %u words, less than its element", rows[i], w);
            else if (loft_vc_hold_value(cx, rows[i], d->elem, at, problems)) {
                loft_ref e = { r.store_nr, rows[i], 8, 0 };
                loft_vc_enter(cx, T, nt, d->elem, e, problems);
            }
        }
        free(rows);
        return;
    }
    default:
        /* An index borrows its rows from the primary collection; a scalar holds no claim. */
        return;
    }
}
#undef LOFT_VC_BAD

/* store_verify (Stores::verify_graph_ok): the walk over what `r` points at — the type its
 * store was minted as, or the field of it at `r`'s offset (`type_at`) — false for a store
 * minted as no type. */
static uint8_t loft_store_verify(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r) {
    if (r.store_nr >= cx->nstores) return 0;
    uint16_t tp = LOFT_KNOWN(cx->stores[r.store_nr]);
    if (tp == 0xFFFF || tp >= nt) return 0;
    loft_vc_begin(cx, &cx->stores[r.store_nr]);
    return loft_store_verify_begun(cx, T, nt, r);
}

/* The walk over a store image already in slot `r.store_nr` as a `tp` of table `T` — a table
 * other than the program's when the image was written under another layout (the store upgrade's
 * old types) — its stored references naming `recorded`, the slot it was written from (-1: none).
 * The walk's per-type field table is dropped after it: `T` may not outlive the call. */
static uint8_t loft_store_verify_image(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r, uint16_t tp, long recorded) {
    if (r.store_nr >= cx->nstores || tp == 0xFFFF || tp >= nt) return 0;
    cx->vc_own = recorded >= 0 ? recorded : -1L;
    loft_vc_begin(cx, &cx->stores[r.store_nr]);
    uint8_t sound = loft_store_verify_begun_as(cx, T, nt, r, tp);
    cx->vc_own = LOFT_VC_LIVE;
    if (T != (const loft_tdesc *) loft_T) cx->vc_kind_of = 0;
    return sound;
}

/* The walk itself, the claimed-block starts already in `cx->vc_starts` (`loft_vc_begin`, or the
 * frame check's pass at a load); it frees them. */
static uint8_t loft_store_verify_begun(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r) {
    uint16_t tp = r.store_nr < cx->nstores ? LOFT_KNOWN(cx->stores[r.store_nr]) : 0xFFFF;
    if (tp != 0xFFFF && tp < nt && r.pos > 8 && T[tp].kind == LOFT_T_STRUCT) {
        for (uint16_t i = 0; i < T[tp].n; i++)
            if (T[tp].fields[i].pos == r.pos - 8 && !T[tp].fields[i].hidden) {
                tp = T[tp].fields[i].type;
                break;
            }
    }
    return loft_store_verify_begun_as(cx, T, nt, r, tp);
}

/* The walk over `r` as a `tp` of table `T` (`nt` rows), the claimed-block starts already in
 * `cx->vc_starts`; it frees them. */
static uint8_t loft_store_verify_begun_as(loft_cx *cx, const loft_tdesc *T, uint32_t nt, loft_ref r, uint16_t tp) {
    uint32_t problems = 1;
    if (tp != 0xFFFF && tp < nt) {
        problems = 0;
        loft_vc_prepare(cx, T, nt);
        if (cx->vc_own != LOFT_VC_LIVE) {
            loft_vc_held_begin(cx);
            if (loft_vc_block(cx, &cx->stores[r.store_nr], r.rec)) loft_vc_hold_value(cx, r.rec, tp, loft_vc_nowhere, &problems);
        }
        loft_vc_walk(cx, T, nt, tp, r, &problems);
        /* What a stored reference names is read as the type the reference says.  In an image
         * every record has its holder by now, so the reference must name a value held as that
         * type, which the walk has seen.  A value in use may be referenced inside another one:
         * that place is walked as the type. */
        while (problems <= 8 && cx->vc_tq_next < cx->vc_tq_n) {
            loft_vc_target t = cx->vc_tq[cx->vc_tq_next++];
            if (cx->vc_held) {
                const loft_vc_held *h = loft_vc_held_at(cx, t.at.rec);
                if (t.at.pos != 8 || h->kind != LOFT_VC_VALUE || h->tp != t.tp) {
                    fprintf(stderr, "[cr-check] store_verify: stored reference names byte %u of record %u, where no value of its type is kept\n",
                            t.at.pos, t.at.rec);
                    problems++;
                }
                continue;
            }
            loft_vc_walk(cx, T, nt, t.tp, t.at, &problems);
        }
    }
    free(cx->vc_starts);
    cx->vc_starts = 0;
    free(cx->vc_held);
    free(cx->vc_rank);
    cx->vc_held = 0;
    cx->vc_rank = 0;
    free(cx->vc_deep);
    cx->vc_deep = 0;
    cx->vc_deep_n = cx->vc_deep_cap = 0;
    free(cx->vc_tq);
    free(cx->vc_th);
    cx->vc_tq = 0;
    cx->vc_th = 0;
    cx->vc_tq_n = cx->vc_tq_cap = cx->vc_tq_next = cx->vc_th_cap = 0;
    return problems == 0;
}
