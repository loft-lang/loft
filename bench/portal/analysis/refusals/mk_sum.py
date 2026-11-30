import re, sys
USAGE = "mk_sum.py <unit.c> <out.c> <variant> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
src, out, variant = sys.argv[1], sys.argv[2], sys.argv[3]
t = open(src, encoding="utf-8").read()
start = t.index("        uint64_t hs[8] = { 0 }, ss[8] = { 0 };")
end = t.index("        if (high != 0) break;", start)
bodies = {
# V1: one lane pair, gcc's own vectoriser picks the width
"v1": """        uint64_t high = 0, sum = 0;
        for (int64_t i = at; i < stop; i++) {
            int64_t x;
            memcpy(&x, base + (size_t) i * 8, 8);
            high |= ((uint64_t) x + (uint64_t) LOFT_SUM_BOUND) >> 41;
            sum += (uint64_t) x;
        }
""",
# V2: the shift taken once on the OR, not per element (OR of values < 2^41 is < 2^41 iff each is)
"v2": """        uint64_t high = 0, sum = 0;
        for (int64_t i = at; i < stop; i++) {
            int64_t x;
            memcpy(&x, base + (size_t) i * 8, 8);
            high |= (uint64_t) x + (uint64_t) LOFT_SUM_BOUND;
            sum += (uint64_t) x;
        }
        high >>= 41;
""",
# V3: V2 with four lanes (two xmm pairs), the unroll Rust's LLVM picks
"v3": """        uint64_t hs[4] = { 0 }, ss[4] = { 0 };
        int64_t i = at;
        for (; i + 4 <= stop; i += 4) {
            for (int j = 0; j < 4; j++) {
                int64_t x;
                memcpy(&x, base + (size_t) (i + j) * 8, 8);
                hs[j] |= (uint64_t) x + (uint64_t) LOFT_SUM_BOUND;
                ss[j] += (uint64_t) x;
            }
        }
        uint64_t high = 0, sum = 0;
        for (int j = 0; j < 4; j++) { high |= hs[j]; sum += ss[j]; }
        for (; i < stop; i++) {
            int64_t x;
            memcpy(&x, base + (size_t) i * 8, 8);
            high |= (uint64_t) x + (uint64_t) LOFT_SUM_BOUND;
            sum += (uint64_t) x;
        }
        high >>= 41;
""",
# V0b: current 8 lanes but shift once
"v0b": None,
# NOCHECK: the plain wrapping sum Rust does (NOT loft semantics: the floor)
"nocheck": """        uint64_t high = 0, sum = 0;
        for (int64_t i = at; i < stop; i++) {
            int64_t x;
            memcpy(&x, base + (size_t) i * 8, 8);
            sum += (uint64_t) x;
        }
""",
}

bodies["v4"] = bodies["v2"].replace("        for (int64_t i = at; i < stop; i++) {", "        _Pragma(\"GCC unroll 4\")\n        for (int64_t i = at; i < stop; i++) {", 1)
# v5: GCC/clang vector extension, two independent 2-lane accumulator pairs (what LLVM emits for Rust)
bodies["v5"] = """        typedef uint64_t loft_v2u __attribute__((vector_size(16)));
        loft_v2u h0 = { 0, 0 }, h1 = { 0, 0 }, s0 = { 0, 0 }, s1 = { 0, 0 };
        const loft_v2u bias = { (uint64_t) LOFT_SUM_BOUND, (uint64_t) LOFT_SUM_BOUND };
        int64_t i = at;
        for (; i + 4 <= stop; i += 4) {
            loft_v2u x0, x1;
            memcpy(&x0, base + (size_t) i * 8, 16);
            memcpy(&x1, base + (size_t) (i + 2) * 8, 16);
            s0 += x0; s1 += x1;
            h0 |= x0 + bias; h1 |= x1 + bias;
        }
        uint64_t high = h0[0] | h0[1] | h1[0] | h1[1], sum = s0[0] + s0[1] + s1[0] + s1[1];
        for (; i < stop; i++) {
            int64_t x;
            memcpy(&x, base + (size_t) i * 8, 8);
            high |= (uint64_t) x + (uint64_t) LOFT_SUM_BOUND;
            sum += (uint64_t) x;
        }
        high >>= 41;
"""

if variant == "v0b":
    seg = t[start:end]
    seg = seg.replace("hs[j] |= ((uint64_t) x + (uint64_t) LOFT_SUM_BOUND) >> 41;", "hs[j] |= (uint64_t) x + (uint64_t) LOFT_SUM_BOUND;")
    seg = seg.replace("high |= ((uint64_t) x + (uint64_t) LOFT_SUM_BOUND) >> 41;", "high |= (uint64_t) x + (uint64_t) LOFT_SUM_BOUND;")
    seg += "        high >>= 41;\n"
    assert seg.count("LOFT_SUM_BOUND;") == 2
else:
    seg = bodies[variant]
open(out, "w", encoding="utf-8").write(t[:start] + seg + t[end:])
