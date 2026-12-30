#!/usr/bin/env python3
"""The expected answers of the movers `LATE` in gen.py and of the link writes, added to expected.json.gz:  oracle.py LOFT TREE DIR

DIR holds the programs `gen.py DIR` wrote.  The twin writes through the path written out, then moves the list."""
import gzip, json, os, re, sys
from concurrent.futures import ThreadPoolExecutor
import run_grid
loft, tree, d = sys.argv[1:4]
want = json.load(gzip.open("expected.json.gz"))
def one(name):
    out = []
    for kind in "tb":
        p = f"{d}/{name}.{kind}.loft"
        h, m = open(p).read().split("  e = E { ds:")
        if "-lnk-" in name:
            m = re.sub(r"r = &(.*)!; r.l = 9", r"\1!.l = 9", m)
        if kind == "t":
            m = m.replace("pick(e, 0)", "e.ds[0]!").replace('  o = "";', '  e.hits += 1; o = "";')
        q = f"{d}/{name}.{kind}o.loft"
        open(q, "w").write(h + "  e = E { ds:" + m)
        out.append(run_grid.run(loft, tree, "--interpret", q))
    return name, [out[0], "", out[1]]
names = sorted(x[:-7] for x in os.listdir(d) if x.endswith(".w.loft") and x.rsplit("-", 1)[1][:-7] in ("front", "cutf", "rev", "sort", "set") and x[:2] in ("gh", "gv"))
with ThreadPoolExecutor(4) as pool:
    new = dict(pool.map(one, names))
bad = {n: v for n, v in new.items() if v[0][0] != "O" or v[2][0] != "O"}
print(len(new), "bad", len(bad), list(bad.items())[:4])
want.update(new)
want = {n: v for n, v in want.items() if os.path.exists(f'{d}/{n}.w.loft')}
gzip.open("expected.json.gz", "wt").write(json.dumps(want))
