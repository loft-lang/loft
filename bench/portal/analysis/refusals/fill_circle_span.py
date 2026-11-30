import sys
USAGE = "fill_circle_span.py <unit.c> <out.c> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
s=open(sys.argv[1], encoding="utf-8").read()
old="""        for (size_t i = 0; i < n; i++) p[i] = v;                                               \\
    }
LOFT_FILL_TYPED(loft_fill8"""
assert s.count(old)==1, s.count(old)
new="""        name##_short(p, v, n);                                                                 \\
    }
LOFT_FILL_TYPED(loft_fill8"""
s=s.replace(old,new)
old2="""    static inline void name(uint8_t *dst, T v, size_t n) {                                     \\"""
new2="""    static LOFT_NOINLINE void name##_short(U *p, T v, size_t n) {                              \\
        for (size_t i = 0; i < n; i++) p[i] = v;                                               \\
    }                                                                                          \\
    static inline void name(uint8_t *dst, T v, size_t n) {                                     \\"""
assert s.count(old2)==1
s=s.replace(old2,new2)
open(sys.argv[2],"w", encoding="utf-8").write(s)
