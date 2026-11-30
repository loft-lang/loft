# Make priced variants of the emitted unit by script.  Usage: variants.py base.c out.c V1,V3,...
import sys, re
USAGE = "flow_layout_variants.py <unit.c> <out.c> <V1,V3,...> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
src = open(sys.argv[1], encoding="utf-8").read()
want = set(sys.argv[3].split(','))

def fn_span(text, header_prefix):
    i = text.index(header_prefix)
    while not text[i:text.index('\n', i)].endswith('{'):
        i = text.index(header_prefix, i + 1)
    j = text.index('\n}\n', i) + 3
    return i, j

def edit_fn(header_prefix, f):
    global src
    i, j = fn_span(src, header_prefix)
    body = src[i:j]
    nb = f(body)
    assert nb != body, header_prefix
    src = src[:i] + nb + src[j:]

def rep(body, old, new, count=None):
    n = body.count(old)
    assert n >= 1, old
    if count is not None:
        assert n == count, (old, n)
    return body.replace(old, new)

SR = 'static loft_ta_vec * n_slice_runs__tr0r__in(loft_cx *cx, loft_ref v0_d__in, int64_t v1_a, int64_t v2_b) {\n'
NL = 'static loft_tup_lllb n_next_line__fr('
TW = 'static double n_token_width__fr('

# V1 — (R-RecPtr) in the transient twin of slice_runs: the piece view `p` read through its address
# (the plain function admits it: "keeps `p` beside a growth of another store"); with (R-View) on
# d.pieces: the header taken once at entry.
if 'V1' in want:
    def f(b):
        b = rep(b, '        v9_p = loft_vec_get(cx, t2, 24, v8_i);\n',
                   '        v9_p = loft_vec_get(cx, t2, 24, v8_i);\n        uint8_t *pp9 = loft_rec_ptr(cx, v9_p);\n', 1)
        b = re.sub(r'loft_get_int\(cx, v9_p, (\d+)\)', r'loft_pa_i64(cx, pp9, \1)', b)
        return b
    edit_fn(SR, f)

# V3 — (R-RecPtr) on next_line's `tok` (refused: "no fusable field read or write of the view")
# with its twin clause into token_width: tok's bools and ints read through one address.
if 'V3' in want:
    def f(b):
        b = rep(b, '        if (loft_get_bool(cx, v11_tok, 18) == 1) {\n',
                   '        uint8_t *pt11 = loft_rec_ptr(cx, v11_tok);\n        if (loft_pa_bool(cx, pt11, 18) == 1) {\n', 1)
        b = rep(b, 'loft_get_bool(cx, v11_tok, 16)', 'loft_pa_bool(cx, pt11, 16)', 1)
        b = rep(b, 'n_token_width(cx, v0_d, v11_tok, v4_resolve, v5_measure, v18___ref_1)',
                   'n_token_width_pa(cx, v0_d, v11_tok, v4_resolve, v5_measure, v18___ref_1, pt11)', 1)
        return b
    edit_fn(NL, f)
    # a copy of token_width__fr taking the address (the twin clause's input)
    i, j = fn_span(src, TW)
    tw = src[i:j]
    tw2 = tw.replace('static double n_token_width__fr(loft_cx *cx, loft_ref v0_d__in, loft_ref v1_tok__in, loft_fn v2_resolve, loft_fn v3_measure, loft_ref v6___ref_1__in) {',
                     'static double n_token_width__fr_pa(loft_cx *cx, loft_ref v0_d__in, loft_ref v1_tok__in, loft_fn v2_resolve, loft_fn v3_measure, loft_ref v6___ref_1__in, const uint8_t *ptok) {')
    assert tw2 != tw
    tw2 = rep(tw2, 'loft_get_bool(cx, v1_tok, 17)', 'loft_pa_bool(cx, ptok, 17)', 1)
    tw2 = re.sub(r'loft_get_int\(cx, v1_tok, (\d+)\)', r'loft_pa_i64(cx, ptok, \1)', tw2)
    # insert the copy right before next_line__fr's definition
    k = src.index(NL + 'loft_cx *cx, loft_ref v0_d__in')
    wi, wj = fn_span(src, 'static double n_token_width(')
    wr = src[wi:wj].replace('static double n_token_width(', 'static double n_token_width_pa(').replace(
        'loft_ref v6___ref_1__in) {', 'loft_ref v6___ref_1__in, const uint8_t *ptok) {').replace(
        'n_token_width__fr(cx, v0_d, v1_tok, v2_resolve, v3_measure, v6___ref_1)', 'n_token_width__fr_pa(cx, v0_d, v1_tok, v2_resolve, v3_measure, v6___ref_1, ptok)')
    assert 'n_token_width__fr_pa(' in wr
    src = src[:k] + tw2 + '\n' + wr + '\n' + src[k:]

# V4 — the run's text copied into the arena straight from the parked work text, so the work
# buffer keeps its allocation (no move into `s`, no per-call claim and free).
if 'V4' in want:
    def f(b):
        b = rep(b, '            loft_text_move(cx, &v15_s, &v16___work_c1);\n', '', 1)
        b = rep(b, 'loft_ta_str(cx, loft_view(cx, &v15_s))', 'loft_ta_str(cx, loft_view(cx, &v16___work_c1))', 1)
        return b
    edit_fn(SR, f)

# V5 — token_width's lifted copy of r.str dropped: measure reads the arena text, as place_line's
# box loop already hands it.
if 'V5' in want:
    def f(b):
        b = rep(b, '        loft_text_concat(cx, &v13___work_p2_1, (*v10_r).t8);\n        loft_text_set(cx, &v18___lift_2, loft_view(cx, &v13___work_p2_1));\n', '', 1)
        b = rep(b, 'loft_call1(cx, v3_measure, loft_view(cx, &v18___lift_2), v17___lift_1)', 'loft_call1(cx, v3_measure, (*v10_r).t8, v17___lift_1)', 1)
        return b
    edit_fn(TW, f)
    if 'n_token_width_pa(' in src:
        def g(b):
            b = rep(b, '        loft_text_concat(cx, &v13___work_p2_1, (*v10_r).t8);\n        loft_text_set(cx, &v18___lift_2, loft_view(cx, &v13___work_p2_1));\n', '', 1)
            b = rep(b, 'loft_call1(cx, v3_measure, loft_view(cx, &v18___lift_2), v17___lift_1)', 'loft_call1(cx, v3_measure, (*v10_r).t8, v17___lift_1)', 1)
            return b
        edit_fn('static double n_token_width__fr_pa(', g)

# V6 — (R-RecPtr)'s parameter clause on default_style's hidden return buffer (refused: "the
# remainder rebinds the view" — the rebind is the buffer's null-discharge mint): the address
# taken after the mint, the four field writes through it.
if 'V6' in want:
    def f(b):
        b = rep(b, '        loft_database_typed(cx, &v0___retbuf, 32, 118);\n    }\n',
                   '        loft_database_typed(cx, &v0___retbuf, 32, 118);\n    }\n    uint8_t *prb = loft_rec_ptr(cx, v0___retbuf);\n    int plb = loft_rec_locked(cx, v0___retbuf);\n', 1)
        b = rep(b, 'loft_set_float_at(cx, v0___retbuf, 0, t4, "src/zttext.loft", 337);',
                   'loft_pa_set_at(cx, prb, plb, 0, &t4, sizeof(double), v0___retbuf, "src/zttext.loft", 337);', 1)
        b = rep(b, 'loft_set_int_at(cx, v0___retbuf, 8, INT64_C(0), "src/zttext.loft", 337);',
                   '{ int64_t z8 = 0; loft_pa_set_at(cx, prb, plb, 8, &z8, sizeof(int64_t), v0___retbuf, "src/zttext.loft", 337); }', 1)
        b = rep(b, 'loft_set_byte_at(cx, v0___retbuf, 24, (uint8_t) (0), "src/zttext.loft", 337);',
                   '{ uint8_t z24 = 0; loft_pa_set_at(cx, prb, plb, 24, &z24, sizeof(uint8_t), v0___retbuf, "src/zttext.loft", 337); }', 1)
        b = rep(b, 'loft_set_int_at(cx, v0___retbuf, 16, INT64_C(0), "src/zttext.loft", 337);',
                   '{ int64_t z16 = 0; loft_pa_set_at(cx, prb, plb, 16, &z16, sizeof(int64_t), v0___retbuf, "src/zttext.loft", 337); }', 1)
        return b
    edit_fn('static loft_ref n_default_style_in__fr(', f)

# V7 — the old F1 (context, not a refusal): place_line's height loop reads only `.style`, so its
# slice_runs call builds no text (a copy of the transient twin without the text).
if 'V7' in want:
    i, j = fn_span(src, SR)
    sr = src[i:j]
    nt = sr.replace('n_slice_runs__tr0r__in(', 'n_slice_runs__tr0r_nt__in(')
    nt = rep(nt, '            n_buf_slice_text__wr(cx, t4, t7, t8, &v16___work_c1);\n', '            (void) t4; (void) t7; (void) t8;\n', 1)
    wi, wj = fn_span(src, 'static loft_ta_vec * n_slice_runs__tr0r(loft_cx')
    wr = src[wi:wj].replace('n_slice_runs__tr0r(', 'n_slice_runs__tr0r_nt(').replace('n_slice_runs__tr0r__in(', 'n_slice_runs__tr0r_nt__in(')
    k = src.index('static loft_ref n_place_line__fr(loft_cx *cx, loft_ref v0_d__in')
    while not src[k:src.index('\n', k)].endswith('{'):
        k = src.index('static loft_ref n_place_line__fr(loft_cx *cx, loft_ref v0_d__in', k + 1)
    src = src[:k] + 'static loft_ta_vec * n_slice_runs__tr0r_nt__in(loft_cx *cx, loft_ref v0_d__in, int64_t v1_a, int64_t v2_b);\n' + wr + '\n' + nt + '\n' + src[k:]
    def g(b):
        return rep(b, 'v18_hruns = n_slice_runs__tr0r(cx, v0_d, t5, t6);', 'v18_hruns = n_slice_runs__tr0r_nt(cx, v0_d, t5, t6);', 1)
    edit_fn('static loft_ref n_place_line__fr(', g)

open(sys.argv[2], 'w', encoding="utf-8").write(src)
