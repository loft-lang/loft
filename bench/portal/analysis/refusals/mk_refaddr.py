# Price a reference-field clause of R-RecPtr: the record parameters c and n of unlink/push_front
# read and write their reference fields (prev/next/head/tail) through one address each, taken at
# entry; the tombstone test on a read and the referenced mark on a write are kept.
import re, sys
USAGE = "mk_refaddr.py <unit.c> <out.c> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
t = open(sys.argv[1], encoding="utf-8").read()
helpers = r'''
LOFT_HOT_INLINE loft_ref loft_pa_dbref(loft_cx *cx, const uint8_t *p, uint32_t off) {
    if (!p) return loft_ref_null(cx);
    uint32_t w[3];
    memcpy(w, p + off, 12);
    loft_ref x = {0};
    x.store_nr = (uint16_t) w[0]; x.rec = w[1]; x.pos = w[2];
    if (loft_record_removed(cx, x)) return loft_ref_null(cx);
    return x;
}
LOFT_HOT_INLINE void loft_pa_set_dbref(loft_cx *cx, uint8_t *p, uint32_t off, loft_ref x) {
    uint32_t w[3] = { x.store_nr, x.rec, x.pos };
    memcpy(p + off, w, 12);
    if (x.rec != 0 && x.store_nr < cx->nstores && cx->stores[x.store_nr].live) loft_st_note_referenced(cx, &cx->stores[x.store_nr], x.rec);
}
#define PA_SET(P, LK, R, OFF, X, LINE) do { if ((P) && !(LK)) loft_pa_set_dbref(cx, (P), (OFF), (X)); else loft_set_dbref_at(cx, (R), (OFF), (X), "bench.loft", (LINE)); } while (0)
'''
def body(name):
    s = t.index(name)
    e = t.index("\n}\n", s) + 3
    return s, e
for name in ("static void n_unlink__fr(loft_cx *cx, loft_ref v0_c__in, loft_ref v1_n__in) {",
             "LOFT_HOT_INLINE void n_push_front__fr(loft_cx *cx, loft_ref v0_c__in, loft_ref v1_n__in) {"):
    s, e = body(name)
    b = t[s:e]
    b = b.replace("    LOFT_REF_IN(v1_n);\n", "    LOFT_REF_IN(v1_n);\n    uint8_t *pc = loft_rec_ptr(cx, v0_c), *pn = loft_rec_ptr(cx, v1_n);\n    int lkc = loft_rec_locked(cx, v0_c), lkn = loft_rec_locked(cx, v1_n);\n", 1)
    b = re.sub(r"loft_get_dbref\(cx, v1_n, (\d+)\)", r"loft_pa_dbref(cx, pn, \1)", b)
    b = re.sub(r"loft_get_dbref\(cx, v0_c, (\d+)\)", r"loft_pa_dbref(cx, pc, \1)", b)
    b = re.sub(r"loft_set_dbref_at\(cx, v1_n, (\d+), (\w+), \"bench.loft\", (\d+)\);", r"PA_SET(pn, lkn, v1_n, \1, \2, \3);", b)
    b = re.sub(r"loft_set_dbref_at\(cx, v0_c, (\d+), (\w+), \"bench.loft\", (\d+)\);", r"PA_SET(pc, lkc, v0_c, \1, \2, \3);", b)
    t = t[:s] + b + t[e:]
s = t.index("static void n_unlink__fr(loft_cx *cx, loft_ref v0_c__in, loft_ref v1_n__in) {")
t = t[:s] + helpers + t[s:]
open(sys.argv[2], "w", encoding="utf-8").write(t)
