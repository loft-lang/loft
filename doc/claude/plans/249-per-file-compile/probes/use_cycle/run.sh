#!/bin/sh
# @PLN249 B15: emit the program in both `use` orders and diff the C function by function (the
# order the functions are emitted in and the entry file's name are no difference).  Empty
# output = the order does not reach the text.  Usage: run.sh LOFT
case "${1:-}" in -h|--help) sed -n '2,3p' "$0" | sed 's/^# \{0,1\}//'; exit 0;; esac
set -e
L=${1:-loft}; here=$(cd "$(dirname "$0")" && pwd); w=$(mktemp -d)
cp -r "$here/lib" "$w/"; cp "$here/main.loft" "$w/a.loft"
sed '1s/use cyc_w;/use cyc_s;/;2s/use cyc_s;/use cyc_w;/' "$here/main.loft" > "$w/b.loft"
cd "$w"
LOFT_NO_CACHE=1 "$L" --native --native-emit a.c --lib lib a.loft >/dev/null
LOFT_NO_CACHE=1 "$L" --native --native-emit b.c --lib lib b.loft >/dev/null
python3 - a.c b.c <<'PY'
import re, sys, difflib
def fns(path):
    out, cur, buf = {}, None, []
    for line in open(path, encoding="utf-8").read().replace("b.loft", "a.loft").split("\n"):
        m = re.match(r"^\S.*\b([nt]_\w+)\(.*\)\s*\{\s*$", line)
        if m:
            cur, buf = m.group(1), [line]
        elif cur is not None:
            buf.append(line)
            if line == "}":
                out[cur] = [l for l in buf if not re.match(r"^\s*case INT64_C", l)]
                cur = None
    return out
a, b = fns(sys.argv[1]), fns(sys.argv[2])
for name in sorted(set(a) | set(b)):
    if a.get(name) != b.get(name):
        for l in difflib.unified_diff(a.get(name, []), b.get(name, []), name, name, lineterm="", n=0):
            print(l)
PY
rm -rf "$w"
