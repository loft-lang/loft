import re, sys
USAGE = "dead_work.py <unit.c> <out.c> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
src_path, out_path = sys.argv[1], sys.argv[2]
src = open(src_path, encoding="utf-8").read().split("\n")
starts = [i for i,l in enumerate(src) if re.match(r"^(static|LOFT_HOT_INLINE|static inline).*\)\s*\{$", l)] + [len(src)]
n_removed = 0
for a, b in zip(starts, starts[1:]):
    seg = src[a:b]
    for l in seg:
        m = re.search(r"loft_text (v\d+___work\w*) = loft_wpark_take\(cx, &(\w+)\);", l)
        if not m: continue
        v, slot = m.group(1), m.group(2)
        uses = [x for x in seg if v in x and "wpark" not in x and "LOFT_HOLD" not in x and 'loft_lit(cx, "", 0)' not in x]
        if uses: continue
        for i in range(a, b):
            s = src[i]
            if f"loft_wpark_take(cx, &{slot})" in s:
                src[i] = s.replace(f"loft_wpark_take(cx, &{slot})", "(loft_text){ 0, 0, 0 }"); n_removed += 1
            elif s.strip() in (f"loft_wpark_put(cx, &{slot}, &{v});", f'loft_text_set(cx, &{v}, loft_lit(cx, "", 0));'):
                src[i] = ""; n_removed += 1
open(out_path, "w", encoding="utf-8").write("\n".join(src))
print("edited lines", n_removed)
