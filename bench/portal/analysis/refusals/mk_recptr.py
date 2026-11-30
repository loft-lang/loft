import sys
USAGE = "mk_recptr.py <unit.c> <out.c> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
t = open(sys.argv[1], encoding="utf-8").read()
def rep(a, b):
    global t
    assert t.count(a) == 1, a
    t = t.replace(a, b)
# n_get: the view n's address taken at the bind, n.val read through it after unlink/push_front
rep("""        t3 = LOFT_PLAIN_NEG(INT64_C(1), "R-Range:n_get");
        return t3;
    }
""", """        t3 = LOFT_PLAIN_NEG(INT64_C(1), "R-Range:n_get");
        return t3;
    }
    uint8_t *pa_n = loft_rec_ptr(cx, v2_n);
""")
rep("    t5 = loft_get_int(cx, v2_n, 8);\n    return t5;", "    t5 = loft_pa_i64(cx, pa_n, 8);\n    return t5;")
# n_lru_mixed walk: p.key through the address
rep("        t13 = loft_get_int(cx, v11_p, 0);", "        t13 = loft_pa_i64(cx, loft_rec_ptr(cx, v11_p), 0);")
# n_put: t.key read through t's address taken at its bind
rep("        v5_old = loft_get_int(cx, v4_t, 0);", "        v5_old = loft_pa_i64(cx, loft_rec_ptr(cx, v4_t), 0);")
open(sys.argv[2], "w", encoding="utf-8").write(t)
