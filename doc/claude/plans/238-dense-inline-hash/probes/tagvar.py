"""Plan @PLN238 follow-up probe: write a variant of an emitted unit to price the inline bucket's width.

  W  today's 8-byte bucket (seq32, tag32); lookup and typed removal walk an inline table in a
     tight in-place loop, as they already walk an arena table.  Prices the code path alone.
  N2 N whose rebuild, when nothing was removed since the last one (every insertion number
     live), reads the entries in insertion order instead of through the buckets.
  N3 N whose rebuild ALWAYS reads the live entries in insertion order: after removals, one pass
     over the buckets marks the live numbers first (the rank the rebuild already computes).
  RT today's 8-byte bucket whose rebuild re-hashes each live TEXT key from its entry, in
     insertion order, instead of reading the stored tag: the re-hash cost alone, an upper
     bound on what a narrow bucket costs a text-keyed table.
  N  W with a 4-byte bucket: `tag8 << 24 | seq24` (tag8 = bits 24-31 of the digest), the entry
     area at `count*4`, and a rebuild that re-hashes each live key from its entry (a 4-byte
     bucket has no room for the full digest that gives an entry its home).  Prices the width.

Probe only: inline tables of ONE key (an integer, or a text for RT), its entry offset read from the
unit's only hash key table; every hash
path N leaves unpatched aborts if reached, so a missed site cannot pass silently."""
import sys
if len(sys.argv) != 4 or sys.argv[1] not in ("W", "N", "N2", "N3", "RT"):
    print(__doc__ + "\nusage: tagvar.py W|N|N2|N3|RT <unit.c> <out.c>")
    sys.exit(0 if sys.argv[1:2] in (["-h"], ["--help"]) else 2)
mode, src, out = sys.argv[1], sys.argv[2], sys.argv[3]
s = open(src, encoding='utf-8').read()
import re
_keys = re.findall(r'static const loft_key loft_keys_hash_\w+\[\] = \{ \{ (\d+), (\d+), \d+ \} \};', s)
assert len(_keys) == 1, _keys
KTYPE, KPOS = int(_keys[0][0]), int(_keys[0][1])


def sub(a, b, n=1):
    global s
    c = s.count(a)
    assert c == n, (a[:90], c)
    s = s.replace(a, b)


N = mode in ("N", "N2", "N3")
W8 = "4" if N else "8"  # bucket bytes in the tight loops
SEQ = "(v & 0xFFFFFFu)" if N else "v"
TAGOK = "(v >> 24) == (tag >> 24)" if N else "t == tag"
LOADT = "" if N else "uint32_t t; memcpy(&t, b + (size_t) at * 8 + 4, 4);"


def tight(on_found):
    return f'''if (ents.inl && loft_is_pow2(cx, count)) {{
        loft_hhdr hd = loft_h_hdr(cx, s, claim);
        const uint8_t *b = loft_at(cx, s, claim, LOFT_H_BUCKET0);
        uint32_t e0 = loft_h_ent0(cx, count), mask = count - 1, at = index;
        const uint8_t *eb = loft_at(cx, s, claim, e0);
        for (uint32_t i = 0; i < count; i++, at = (at + 1) & mask) {{
            uint32_t v;
            memcpy(&v, b + (size_t) at * {W8}, 4);
            if (v == 0) break;
            if (v == LOFT_H_TOMB) continue;
            {LOADT}
            if (!({TAGOK})) continue;
            uint32_t seq = {SEQ};
            int64_t have;
            memcpy(&have, eb + (size_t) (seq - 1) * hd.stride + kpos, 8);
            if (have == key) {{ {on_found} }}
        }}
        {'return loft_ref_null(cx);' if 'return' in on_found else ''}
    }}
'''


# --- W and N: the tight inline walk in the typed lookup and the typed removal
sub('''    loft_hents ents = loft_h_entries(cx, s, claim, c.store_nr);
    if (sb == 8 && !ents.inl && loft_is_pow2(cx, count)) {''',
    '''    loft_hents ents = loft_h_entries(cx, s, claim, c.store_nr);
    ''' + tight('loft_ref e = { c.store_nr, claim, loft_h_inline_pos(cx, e0, seq, hd.stride), 0 }; return e;') + '''
    if (sb == 8 && !ents.inl && loft_is_pow2(cx, count)) {''')
sub('''    loft_ref e = loft_ref_null(cx);
    uint32_t val = 0;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t slot = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + index * sb);''',
    '''    loft_ref e = loft_ref_null(cx);
    uint32_t val = 0;
    ''' + tight('e.store_nr = c.store_nr; e.rec = claim; e.pos = loft_h_inline_pos(cx, e0, seq, hd.stride); '
                'val = seq; index = at; break;') + '''
    if (!ents.inl) for (uint32_t i = 0; i < count; i++) {
        uint32_t slot = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + index * sb);''')

if N:
    # sizing: 4-byte buckets
    sub('LOFT_HOT_INLINE uint32_t loft_h_ent0(loft_cx *cx, uint32_t count) { return LOFT_H_BUCKET0 + count * 8; }',
        'LOFT_HOT_INLINE uint32_t loft_h_ent0(loft_cx *cx, uint32_t count) { return LOFT_H_BUCKET0 + count * 4; }')
    sub('return LOFT_H_RESERVED + (count * 8 + loft_h_inline_capacity(cx, count) * stride + 7) / 8;',
        'return LOFT_H_RESERVED + (count * 4 + loft_h_inline_capacity(cx, count) * stride + 7) / 8;')
    sub('uint32_t n = (uint32_t) ((uint64_t) words * 16 / (16 + stride));',
        'uint32_t n = (uint32_t) ((uint64_t) words * 16 / (8 + stride));')
    # filing
    sub('''    loft_h_put_slot(cx, s, claim, 8, at, seq, tag);
    loft_set_u32(cx, s, claim, LOFT_H_INLINE_LEN_FLD''',
        '''    if (seq >= 0xFFFFFFu) { fputs("narrow: seq overflow\\n", stderr); abort(); }
    loft_set_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 4, (tag >> 24) << 24 | seq);
    loft_set_u32(cx, s, claim, LOFT_H_INLINE_LEN_FLD''')
    sub('''    uint32_t at = tag & mask;
    while (loft_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 8) != 0) at = (at + 1) & mask;
    *at_out = at;''', '''    uint32_t at = tag & mask;
    while (loft_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 4) != 0) at = (at + 1) & mask;
    *at_out = at;''')
    # the typed filing walk
    sub('''            uint32_t slot, t;
            memcpy(&slot, b + (size_t) at * 8, 4);
            if (slot == 0) {
                bucket = LOFT_H_BUCKET0 + at * 8;
                break;
            }
            if (slot == LOFT_H_TOMB) continue;
            memcpy(&t, b + (size_t) at * 8 + 4, 4);
            if (t != tag) continue;''', '''            uint32_t slot;
            memcpy(&slot, b + (size_t) at * 4, 4);
            if (slot == 0) {
                bucket = LOFT_H_BUCKET0 + at * 4;
                break;
            }
            if (slot == LOFT_H_TOMB) continue;
            if ((slot >> 24) != (tag >> 24)) continue;
            slot &= 0xFFFFFFu;''')
    # the integer filing's bucket number (the text filing below aborts instead)
    sub('''        uint32_t iat = (bucket - LOFT_H_BUCKET0) / 8;
        uint32_t used = loft_u32(cx, s, claim, LOFT_H_INLINE_LEN_FLD) + loft_u32(cx, s, claim, LOFT_AR_FREE_FLD);
        if (LOFT_UNLIKELY(loft_h_inline_full(cx, used, count))) claim = loft_h_inline_slot_for(cx, c, claim, tag, &iat);
        e = loft_h_inline_file(cx, s, c.store_nr, claim, iat, tag, 1);
        for (int k = 0; k < n; k++)''', '''        uint32_t iat = (bucket - LOFT_H_BUCKET0) / 4;
        uint32_t used = loft_u32(cx, s, claim, LOFT_H_INLINE_LEN_FLD) + loft_u32(cx, s, claim, LOFT_AR_FREE_FLD);
        if (LOFT_UNLIKELY(loft_h_inline_full(cx, used, count))) claim = loft_h_inline_slot_for(cx, c, claim, tag, &iat);
        e = loft_h_inline_file(cx, s, c.store_nr, claim, iat, tag, 1);
        for (int k = 0; k < n; k++)''')
    # rebuild: 4-byte buckets, each live key re-hashed from its entry
    sub('''            uint32_t q = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 8);
            if (q != 0 && q != LOFT_H_TOMB && q <= handed) rank[q] = 1;''',
        '''            uint32_t q = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 4);
            if (q != 0 && q != LOFT_H_TOMB) q &= 0xFFFFFFu;
            if (q != 0 && q != LOFT_H_TOMB && q <= handed) rank[q] = 1;''')
    sub('''        uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 8);
        if (seq == 0 || seq == LOFT_H_TOMB) continue;
        uint32_t tag = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 8 + 4);
        uint32_t at = tag & mask, now = rank ? rank[seq] : seq;
        while (loft_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8) != 0) at = (at + 1) & mask;
        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8, now);
        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8 + 4, tag);''',
        f'''        uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 4);
        if (seq == 0 || seq == LOFT_H_TOMB) continue;
        seq &= 0xFFFFFFu;
        int64_t key_;
        memcpy(&key_, s->buf + (size_t) claim * 8 + loft_h_inline_pos(cx, old0, seq, h.stride) + {KPOS}, 8);
        uint32_t tag = (uint32_t) loft_digest_i64(cx, seed_, key_);
        uint32_t at = tag & mask, now = rank ? rank[seq] : seq;
        while (loft_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 4) != 0) at = (at + 1) & mask;
        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 4, (tag >> 24) << 24 | now);''')
    sub('''    uint32_t handed = loft_u32(cx, s, claim, LOFT_AR_NEXT_FLD);
    handed = handed ? handed - 1 : 0;
    uint32_t *rank = NULL, filed = handed;''', '''    uint32_t handed = loft_u32(cx, s, claim, LOFT_AR_NEXT_FLD);
    handed = handed ? handed - 1 : 0;
    uint64_t seed_ = loft_h_read_seed(cx, s, claim);
    uint32_t *rank = NULL, filed = handed;''')
    # tombstone
    sub('''    uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 8);
    loft_set_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 8, LOFT_H_TOMB);''',
        '''    uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 4) & 0xFFFFFFu;
    loft_set_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 4, LOFT_H_TOMB);''')
    # every other inline bucket reader stops the run if reached
    for head in ('static int loft_h_inline_densify(loft_cx *cx, loft_store_t *s, uint32_t claim) {',
                 'static loft_ref *loft_hash_sorted_inline(loft_cx *cx, loft_ref c, const loft_key *keys, int nk, uint32_t *n) {',
                 'static loft_hent *loft_h_entries_of(loft_cx *cx, loft_ref c, uint32_t *n) {',
                 'static loft_ref loft_h_entry_text(loft_cx *cx, loft_ref c, const loft_key *keys, loft_str key) {'):
        sub(head, head + f'\n    fputs("narrow: unpatched path {head.split("(")[0].split()[-1]}\\n", stderr); abort();')
if mode == "N2":
    sub('''    for (uint32_t i = 0; i < h.count; i++) {
        uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 4);''', '''    if (!rank && !cx->nscratches) {
        const uint8_t *oe = s->buf + (size_t) claim * 8 + old0;
        for (uint32_t q = 1; q <= handed; q++) {
            int64_t key_;
            memcpy(&key_, oe + (size_t) (q - 1) * h.stride + ''' + str(KPOS) + ''', 8);
            uint32_t tag = (uint32_t) loft_digest_i64(cx, seed_, key_), at = tag & mask;
            while (loft_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 4) != 0) at = (at + 1) & mask;
            loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 4, (tag >> 24) << 24 | q);
        }
    } else for (uint32_t i = 0; i < h.count; i++) {
        uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 4);''')


def in_order(width, rehash):
    """The rebuild's re-filing loop over the live entries in insertion order (rank or not)."""
    if width == 4:
        put = 'loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 4, (tag >> 24) << 24 | now);'
    else:
        put = ('loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8, now);\n'
               '        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8 + 4, tag);')
    return f'''    for (uint32_t q = 1; q <= handed; q++) {{
        uint32_t now = rank ? rank[q] : q;
        if (now == 0) continue;
        uint32_t old_pos = loft_h_inline_pos(cx, old0, q, h.stride), new_pos = loft_h_inline_pos(cx, new0, now, h.stride);
        {rehash}
        uint32_t at = tag & mask;
        while (loft_u32(cx, s, grown, LOFT_H_BUCKET0 + at * {width}) != 0) at = (at + 1) & mask;
        {put}
        if (rank) {{
            uint8_t *to = s->buf + (size_t) grown * 8 + new_pos;
            const uint8_t *from = s->buf + (size_t) claim * 8 + old_pos;
            if ((h.stride & 7) == 0 && h.stride <= 64) {{
                for (uint32_t w = 0; w < h.stride; w += 8) memcpy(to + w, from + w, 8);
            }} else {{
                memcpy(to, from, h.stride);
            }}
        }}
        if (cx->nscratches) {{
            loft_ref old_e = {{ c.store_nr, claim, old_pos, 0 }};
            loft_ref new_e = {{ c.store_nr, grown, new_pos, 0 }};
            loft_replace_in_scratches(cx, c, old_e, new_e);
        }}
    }}
    free(rank);'''


def replace_loop(width, new):
    global s
    head = ('    for (uint32_t i = 0; i < h.count; i++) {\n'
            f'        uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * {width});')
    assert s.count(head) == 1, head
    a = s.index(head)
    b = s.index('\n    free(rank);', a) + len('\n    free(rank);')
    s = s[:a] + new + s[b:]


REHASH_INT = (f'int64_t key_; memcpy(&key_, s->buf + (size_t) claim * 8 + old_pos + {KPOS}, 8); '
              'uint32_t tag = (uint32_t) loft_digest_i64(cx, seed_, key_);')
REHASH_TEXT = (f'loft_str k_ = loft_store_str(cx, s, loft_u32(cx, s, claim, old_pos + {KPOS})); '
               'loft_kv kv_ = loft_kv_text(cx, k_); uint32_t tag = (uint32_t) loft_kv_digest(cx, &kv_, 1, seed_);')
if mode == "N3":
    assert KTYPE != 6, "N3 prices an integer key"
    replace_loop(4, in_order(4, REHASH_INT))
if mode == "RT":
    sub('''    uint32_t handed = loft_u32(cx, s, claim, LOFT_AR_NEXT_FLD);
    handed = handed ? handed - 1 : 0;
    uint32_t *rank = NULL, filed = handed;''', '''    uint32_t handed = loft_u32(cx, s, claim, LOFT_AR_NEXT_FLD);
    handed = handed ? handed - 1 : 0;
    uint64_t seed_ = loft_h_read_seed(cx, s, claim);
    uint32_t *rank = NULL, filed = handed;''')
    replace_loop(8, in_order(8, REHASH_TEXT))
open(out, 'w', encoding='utf-8').write(s)
print(f"{mode}: written {out}")
