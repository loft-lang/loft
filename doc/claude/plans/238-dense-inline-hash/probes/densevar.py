"""Plan @PLN238 probe. Write a DENSE variant of an emitted unit: an inline hash entry lives at its insertion number
(seq - 1) in an entries area of count/2 slots, instead of at its bucket's position.  Probe only."""
import sys
if len(sys.argv) != 3 or sys.argv[1] in ("-h", "--help"):
    print(__doc__ + "\nusage: densevar.py <unit.c> <out.c>")
    sys.exit(0 if sys.argv[1:2] in (["-h"], ["--help"]) else 2)
src, out = sys.argv[1], sys.argv[2]
s = open(src, encoding='utf-8').read()
def sub(a, b, n=1):
    global s
    c = s.count(a)
    assert c == n, (a[:80], c)
    s = s.replace(a, b)
# sizing: buckets count*8, entries (count/2)*stride
sub('uint32_t n = (uint32_t) ((uint64_t) words * 8 / (8 + stride));',
    'uint32_t n = (uint32_t) ((uint64_t) words * 16 / (16 + stride));')
sub('return LOFT_H_RESERVED + count * (8 + stride) / 8;',
    'return LOFT_H_RESERVED + (count * 8 + (count / 2) * stride + 7) / 8;')
# lookups through the bucket's first word
sub('*pos = e->ent0 + at * e->stride;', '*pos = e->ent0 + (slot - 1) * e->stride;')
sub('const uint8_t *ep = eb + (size_t) at * hd.stride;', 'const uint8_t *ep = eb + (size_t) (slot - 1) * hd.stride;')
sub('loft_ref e = { c.store_nr, claim, loft_h_ent0(cx, count) + at * hd.stride, 0 };',
    'loft_ref e = { c.store_nr, claim, loft_h_ent0(cx, count) + (slot - 1) * hd.stride, 0 };')
# filing
sub('''    e.pos = loft_h_ent0(cx, h.count) + at * h.stride;
    if (zero)''', '''    if (seq > h.count / 2) { fputs("dense overflow\\n", stderr); abort(); }
    e.pos = loft_h_ent0(cx, h.count) + (seq - 1) * h.stride;
    if (zero)''')
# walks over every live entry
sub('uint32_t old_pos = e0 + at * h.stride;', 'uint32_t old_pos = e0 + (seq - 1) * h.stride;')
sub('out[*n].e.pos = e0 + at * h.stride;', 'out[*n].e.pos = e0 + (seq - 1) * h.stride;')
sub('p->pos = e0 + at * h.stride;', 'p->pos = e0 + (seq - 1) * h.stride;')
# rebuild: compact, renumbering in insertion order
sub('''    uint32_t mask = new_count - 1, old0 = loft_h_ent0(cx, h.count), new0 = loft_h_ent0(cx, new_count);
    for (uint32_t i = 0; i < h.count; i++) {''', '''    uint32_t mask = new_count - 1, old0 = loft_h_ent0(cx, h.count), new0 = loft_h_ent0(cx, new_count);
    uint32_t onext = loft_u32(cx, s, claim, LOFT_AR_NEXT_FLD);
    if (onext < 1) onext = 1;
    if (loft_u32(cx, s, claim, LOFT_AR_FREE_FLD) == 0 && !cx->nscratches) {
        /* No removal since the last rebuild: insertion numbers 1..onext-1 are all live, so the
         * dense block moves in one copy and only the buckets are re-filed. */
        if (onext - 1 > new_count / 2) { fputs("dense overflow at rebuild\\n", stderr); abort(); }
        memcpy(s->buf + (size_t) grown * 8 + new0, s->buf + (size_t) claim * 8 + old0, (size_t) (onext - 1) * h.stride);
        for (uint32_t i = 0; i < h.count; i++) {
            uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 8);
            if (seq == 0 || seq == LOFT_H_TOMB) continue;
            uint32_t tag = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 8 + 4);
            uint32_t at = tag & mask;
            while (loft_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8) != 0) at = (at + 1) & mask;
            loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8, seq);
            loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8 + 4, tag);
        }
        loft_set_u32(cx, s, grown, LOFT_AR_NEXT_FLD, onext);
        loft_h_install_table(cx, c, claim, grown);
        return grown;
    }
    uint32_t *rank = (uint32_t *) calloc((size_t) onext + 1, 4);
    if (!rank) abort();
    for (uint32_t i = 0; i < h.count; i++) {
        uint32_t q = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + i * 8);
        if (q != 0 && q != LOFT_H_TOMB) rank[q] = 1;
    }
    uint32_t live_n = 0;
    for (uint32_t q = 1; q <= onext; q++) if (rank[q]) rank[q] = ++live_n;
    if (live_n > new_count / 2) { fputs("dense overflow at rebuild\\n", stderr); abort(); }
    for (uint32_t i = 0; i < h.count; i++) {''')
sub('''        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8, seq);
        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8 + 4, tag);''',
    '''        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8, rank[seq]);
        loft_set_u32(cx, s, grown, LOFT_H_BUCKET0 + at * 8 + 4, tag);''')
sub('uint32_t old_pos = old0 + i * h.stride, new_pos = new0 + at * h.stride;',
    'uint32_t old_pos = old0 + (seq - 1) * h.stride, new_pos = new0 + (rank[seq] - 1) * h.stride;')
sub('''            loft_replace_in_scratches(cx, c, old_e, new_e);
        }
    }
    loft_h_install_table(cx, c, claim, grown);
    return grown;''', '''            loft_replace_in_scratches(cx, c, old_e, new_e);
        }
    }
    free(rank);
    loft_set_u32(cx, s, grown, LOFT_AR_NEXT_FLD, live_n + 1);
    loft_h_install_table(cx, c, claim, grown);
    return grown;''')
# removal: the entry's bucket found by its key's walk
sub('''static uint32_t loft_h_inline_remove(loft_cx *cx, loft_store_t *s, uint32_t claim, loft_ref rec) {''',
    '''static uint32_t loft_h_inline_remove(loft_cx *cx, loft_store_t *s, uint32_t claim, loft_ref rec, const loft_key *keys, int nk) {''')
sub('''    uint32_t at = (rec.pos - base) / h.stride;
    if (at >= h.count) return 0;
    uint32_t seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 8);
    if (seq == 0 || seq == LOFT_H_TOMB) return 0;''', '''    uint32_t want = (rec.pos - base) / h.stride + 1;
    if (want > h.count / 2) return 0;
    uint32_t mask = h.count - 1;
    uint32_t at = (uint32_t) loft_ref_digest(cx, rec, keys, nk, loft_h_read_seed(cx, s, claim)) & mask, seq;
    for (;;) {
        seq = loft_u32(cx, s, claim, LOFT_H_BUCKET0 + at * 8);
        if (seq == 0) return 0;
        if (seq == want) break;
        at = (at + 1) & mask;
    }''')
sub('return loft_h_inline_remove(cx, s, claim, rec);', 'return loft_h_inline_remove(cx, s, claim, rec, keys, nk);')
open(out, 'w', encoding='utf-8').write(s)
print(out, 'ok')
