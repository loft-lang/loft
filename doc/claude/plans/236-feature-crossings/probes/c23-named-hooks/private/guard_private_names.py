#!/usr/bin/env python3
# @PLN236 C23 probe — the namespace guard of mechanism 1 (c23-internal-names.md):
# a program that defines every stdlib function not marked `pub`, each answering its index,
# and sums them.  Under C23-R4 it compiles and prints the sum; today each definition is
# refused as "reserved".  Usage: guard_private_names.py OUT.loft  (prints the expected sum)
import re, sys, glob, os
if sys.argv[1:2] in (["--help"], ["-h"]):
    print(__doc__ or open(__file__, encoding="utf-8").read().split("\nimport", 1)[0])
    sys.exit(0)
root = os.path.join(os.path.dirname(os.path.abspath(__file__)), *[".."] * 7)
names = set()
for f in sorted(glob.glob(os.path.join(root, "default", "*.loft"))):
    for line in open(f, encoding="utf-8"):
        m = re.match(r"fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*[(<]", line)
        if m:
            names.add(m.group(1))
names = sorted(names)
out = [f"fn {n}() -> integer {{ {i} }}" for i, n in enumerate(names)]
out.append("fn main() { t = 0;")
out += [f"  t += {n}();" for n in names]
out.append('  println("{t}"); }')
open(sys.argv[1], "w", encoding="utf-8").write("\n".join(out) + "\n")
print(f"{len(names)} names; EXPECT: {sum(range(len(names)))}")
