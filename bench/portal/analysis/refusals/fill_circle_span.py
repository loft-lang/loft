import sys
s=open(sys.argv[1]).read()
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
open(sys.argv[2],"w").write(s)
