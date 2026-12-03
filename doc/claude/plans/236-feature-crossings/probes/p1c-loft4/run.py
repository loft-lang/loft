"""Score @PLN236 P1c's probes of loft4's catalogue issues: each probe's first line is
`// EXPECT <kind>: <want>` — out (stdout lines joined by `|` equal), err (refused, stderr holds
it), warn (runs, stderr holds it), silent (runs, stderr lacks it), silentrun (runs, no warning).
Every probe runs on each given loft binary, interpreter and --native, with the leak checks on.

    run.py <loft> [<loft> …]        # e.g. ~/.local/bin/loft target/debug/loft
"""
import subprocess, sys, os, glob
P = os.path.dirname(os.path.abspath(__file__)) + "/claims"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(__doc__.strip())
    sys.exit(0)
BINS = {f"loft{i}": b for i, b in enumerate(sys.argv[1:])}
env = dict(os.environ, LOFT_STORES="warn", LOFT_NATIVE_LEAK_CHECK="1", LOFT_TIMEOUT="120")
for f in sorted(glob.glob(P + "/*.loft")):
    head = open(f, encoding="utf-8").readline()[len("// EXPECT "):].rstrip("\n")
    kind, want = head.split(": ", 1)
    row = []
    for b, exe in BINS.items():
        for m in ("--interpret", "--native"):
            r = subprocess.run([exe, m, f], capture_output=True, text=True, env=env, timeout=600)
            out = "|".join(l for l in r.stdout.splitlines())
            err = r.stderr
            leak = any(w in err.lower() for w in ("leak", "not freed", "still open"))
            if kind == "out": ok = out == want and r.returncode == 0
            elif kind == "err": ok = r.returncode != 0 and want in err
            elif kind == "warn": ok = want in err and r.returncode == 0
            elif kind in ("silent",): ok = want not in err and r.returncode == 0
            elif kind == "silentrun": ok = "warning" not in err and r.returncode == 0
            row.append((b, m[2:5], ok, leak, out, err.strip().splitlines()[:2]))
    verdict = "PASS" if all(x[2] and not x[3] for x in row) else "FAIL"
    print(f"{verdict} {os.path.basename(f)} [{kind}: {want}]")
    if verdict == "FAIL":
        for b, m, ok, leak, out, err in row:
            print(f"    {b}/{m} ok={ok} leak={leak} out={out!r} err={err}")
