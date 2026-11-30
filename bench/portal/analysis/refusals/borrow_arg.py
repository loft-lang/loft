import re, sys
USAGE = "borrow_arg.py <unit.c> <out.c> <mode> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
src_path, out_path, mode = sys.argv[1], sys.argv[2], sys.argv[3]
L = open(src_path, encoding="utf-8").read().split("\n")
a = next(i for i,l in enumerate(L) if "if (v3_toks.store_nr != v1_argv.store_nr) {" in l)
b = next(i for i in range(a, len(L)) if "t75 = loft_text_own" in L[i])
b = max(i for i in range(a, b) if L[i].strip() == "} else {")
# declare the view at the function head (after the v8_arg declaration)
d = max(i for i in range(0, a) if L[i].strip() == "loft_text v8_arg = { 0, 0, 0 };")
L[d] += "\n    loft_str v8_argv = { 0, 0 };"
n = 0
slices = ["v12_body", "v24_lname", "v25_lval", "v35_cluster", "v45_rest", "v39__for_text_1"] if mode == "slices" else []
for s in slices:
    L[d] += f"\n    loft_str {s}_v = {{ 0, 0 }};"
for i in range(a, b):
    s = L[i]
    m = re.match(r"(\s*)t2 = loft_text_own\(cx, (.*)\);$", s)
    if m:
        L[i] = f"{m.group(1)}v8_argv = {m.group(2)};"; n += 1; continue
    if s.strip() == "loft_text_move(cx, &v8_arg, &t2);":
        L[i] = ""; n += 1; continue
    if "loft_view(cx, &v8_arg)" in s:
        L[i] = s.replace("loft_view(cx, &v8_arg)", "v8_argv"); n += 1; s = L[i]
    for v in slices:
        m = re.match(rf"(\s*)loft_text_set\(cx, &{v}, (.*)\);$", s)
        if m:
            L[i] = f"{m.group(1)}{v}_v = {m.group(2)};"; n += 1; s = L[i]
        if f"loft_view(cx, &{v})" in s:
            L[i] = s.replace(f"loft_view(cx, &{v})", f"{v}_v"); n += 1; s = L[i]
open(out_path, "w", encoding="utf-8").write("\n".join(L))
print("region", a+1, b+1, "edits", n)
# report any remaining uses of the owned slices in the region
for v in slices:
    rest = [i+1 for i in range(a,b) if re.search(rf"&{v}\b", L[i]) and "loft_text_free" not in L[i]]
    if rest: print("remaining", v, rest)
