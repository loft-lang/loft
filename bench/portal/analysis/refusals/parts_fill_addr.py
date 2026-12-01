import re,sys
USAGE = "parts_fill_addr.py <unit.c> <out.c> <mode> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
src=open(sys.argv[1], encoding="utf-8").read()
old_start = src.index("                v30__ncr_1 = (LOFT_PROVED(loft_vh_same(cx, h5, v4_parts), \"parts_fill:h5\"), loft_vh_at_ref(cx, h5, 32, v28_pi));")
old_end = src.index("                loft_pa29_9 = loft_rec_ptr(cx, v29_pt);\n", old_start) + len("                loft_pa29_9 = loft_rec_ptr(cx, v29_pt);\n")
mode = sys.argv[3]
if mode == "addr":
    new = "                loft_pa29_9 = loft_vh_at_addr(cx, h5, 32, v28_pi);\n"
    out = src[:old_start] + new + src[old_end:]
elif mode == "apart":
    new = "                loft_pa29_9 = (uint8_t *) pp_apart[v28_pi];\n"
    out = src[:old_start] + new + src[old_end:]
    anchor = "    h6 = loft_vh_of(cx, loft_field(cx, v5_cells, 40));\n"
    i = out.index(anchor, out.index("static int64_t n_parts_fill__rg__fr(loft_cx *cx")) + len(anchor)
    fill = ("    int64_t pp_apart[8][4];\n"
            "    if (h5.len > 8) abort();\n"
            "    for (int64_t pi = 0; pi < (int64_t) h5.len; pi++) { uint8_t *pa = loft_vh_at_addr(cx, h5, 32, pi); for (int k = 0; k < 4; k++) pp_apart[pi][k] = loft_pa_i64(cx, pa, 8 * k); }\n")
    out = out[:i] + fill + out[i:]
open(sys.argv[2],"w", encoding="utf-8").write(out)
