#!/usr/bin/env python3
"""A write behind a `-> &T` call beside an operand that moves the list its place lies in (@FR-E-Place).

    python3 run_grid.py LOFT TREE OUT.tsv [--native] [--no-effect | --plain] [--only PREFIX] [--list FILE] [--jobs N]
    python3 run_grid.py --compare A.tsv B.tsv

`gen.py` writes 2313 programs, `<holder>-<write>-<slot>-<mover>`: eight holders (a list, hash, index,
sorted, either member of a linked group, a list in a tuple, a list in an enum), each write to the element
or the record, the mover in the key (`k`), the value (`v`) or both (`b`), and thirteen ways to move the
outer list.  `expected.json.gz` holds for each the output with the path written out (`e.ds[0]!`) and one call
counted, and the output of the program without the write.
`oracle.py` made those of the movers that change which record an index names, and of the link writes.

A verdict: RIGHT, REFUSED (an error at compile time), RUNS n (right, but the call ran n times), LOST
(as if nothing was written), DAMAGE (it stopped, or wrote something else).  Only RIGHT and REFUSED are good.
`--no-effect` takes the counter out of `pick`, `--plain` writes the path out in place of the call.  `ve-tx-v-inl` and `ve-txa-v-inl` read DAMAGE while they are
right: a block in a format string is text.

Every program runs under 8 GB of address space, a 2 GB store and 60 s.
"""
import collections, gzip, json, os, resource, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))


def limits():
    resource.setrlimit(resource.RLIMIT_AS, (8 << 30, 8 << 30))


def run(loft, tree, mode, path):
    env = {**os.environ, "LOFT_MEMORY_LIMIT": str(2 << 30), "LOFT_TIMEOUT": "60", "LOFT_NO_CACHE": "1",
           "LOFT_NO_WARNINGS": "1", "LOFT_LEAK_CHECK": "1", "LOFT_NATIVE_LEAK_CHECK": "1",
           "LOFT_STRICT_STORES": "1", "LOFT_REFREE_FAILS": "1"}
    try:
        r = subprocess.run([loft, mode, "--path", tree, path], capture_output=True, text=True,
                           errors="replace", env=env, preexec_fn=limits, timeout=90)
    except subprocess.TimeoutExpired:
        return "X time limit"
    lines = (r.stdout + r.stderr).split("\n")
    errors = [x for x in lines if x.startswith("error")]
    if errors and "crashed" not in errors[0]:
        return "E " + errors[0]
    stops = [x for x in lines if "panicked" in x or "crashed" in x or "leak" in x.lower() or "re-free" in x]
    if r.returncode or stops:
        return "X " + (stops or [f"exit {r.returncode}"])[0]
    return "O " + r.stdout.strip()


def verdict(got, want, base, effect):
    if got[0] == "E":
        return ("DAMAGE stop " if "panic:" in got else "REFUSED ") + got[2:]
    if got[0] == "X":
        return "DAMAGE stop " + got[2:]

    def without_count(s):
        parts = s[2:].split(" ", 1)
        return parts[1] if len(parts) > 1 else ""

    def uncounted(s):
        return s if effect or s[0] != "O" else "O 0 " + without_count(s)

    want, base = uncounted(want), uncounted(base)
    count = got[2:].split(" ")[0]
    if got == want:
        return "RIGHT"
    if without_count(got) == without_count(want):
        return "RUNS " + count
    if without_count(got) == without_count(base) and count in "01234":
        return "LOST " + count
    return "DAMAGE other " + got[2:]


def read(path):
    return dict(x.rstrip("\n").split("\t", 1) for x in open(path) if "\t" in x)


def kinds(rows):
    return dict(collections.Counter(v.split(" ")[0] for v in rows.values()))


def compare(a, b):
    before, now = read(a), read(b)
    print("before", kinds(before), "\nnow   ", kinds(now))
    good = ("RIGHT", "REFUSED")
    for name in sorted(now):
        x, y = (r.get(name, "?").split(" ")[0] for r in (before, now))
        if x == "RIGHT" and y != "RIGHT" or y == "DAMAGE" and x != "DAMAGE" or x in good and y not in good:
            print(f"{name}\t{x} -> {now[name][:100]}")


def main():
    args = sys.argv[1:]
    if args[:1] == ["--compare"]:
        return compare(*args[1:3])
    loft, tree, out = args[:3]
    rest = args[3:]
    mode = "--native" if "--native" in rest else "--interpret"
    plain = "--plain" in rest
    effect = not plain and "--no-effect" not in rest
    only = rest[rest.index("--only") + 1] if "--only" in rest else ""
    jobs = int(rest[rest.index("--jobs") + 1]) if "--jobs" in rest else 4
    want = json.load(gzip.open(os.path.join(HERE, "expected.json.gz")))
    with tempfile.TemporaryDirectory() as work:
        subprocess.run([sys.executable, os.path.join(HERE, "gen.py"), work], check=True, stdout=subprocess.DEVNULL)

        def cell(name):
            path = os.path.join(work, name + ".w.loft")
            if plain:
                text = open(path).read().replace("pick(e, 0)", "e.ds[0]!")
                open(path, "w").write(text)
            elif not effect:
                text = open(path).read().replace("-> &D { e.hits += 1; ", "-> &D { ")
                open(path, "w").write(text)
            expected, _, base = want[name]
            return name, verdict(run(loft, tree, mode, path), expected, base, effect)

        names = sorted(n for n in want if n.startswith(only))
        if "--list" in rest:
            chosen = set(open(rest[rest.index("--list") + 1]).read().split())
            names = [n for n in names if n in chosen]
        with ThreadPoolExecutor(jobs) as pool, open(out, "w") as o:
            rows = {}
            for name, v in pool.map(cell, names):
                rows[name] = v
                o.write(f"{name}\t{v[:160]}\n")
    print(kinds(rows))


if __name__ == "__main__":
    main()
