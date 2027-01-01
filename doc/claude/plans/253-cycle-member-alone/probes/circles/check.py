#!/usr/bin/env python3
"""Run each program of this folder on both backends and compare its last line with its header.

    python3 check.py [path/to/loft]     # default: `loft` on the PATH

`// EXPECT: <line>` is the answer, `// REFUSED: <words>` a part of the message.
`// TODAY: <line>` is a wrong answer that is known: it is named, and the exit is 0.  A program that gives
neither line makes the exit 1.
"""
import argparse, concurrent.futures, os, pathlib, re, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
PARSER = argparse.ArgumentParser(description="Run the programs of this folder on both backends.")
PARSER.add_argument("loft", nargs="?", help="the loft to run (default: the one on the PATH)")
GIVEN = PARSER.parse_args().loft
LOFT = os.path.abspath(GIVEN) if GIVEN else "loft"


def run(job):
    prog, mode = job
    text = prog.read_text(encoding="utf-8")
    args = re.search(r"^// @ARGS: (.*)$", text, re.M)
    cmd = [LOFT, mode, *(args.group(1).split() if args else []), prog.name]
    env = dict(os.environ, LOFT_TIMEOUT="50", LOFT_LEAK_CHECK="1")
    r = subprocess.run(cmd, cwd=HERE, env=env, capture_output=True, text=True, encoding="utf-8")
    out = r.stdout + r.stderr
    want = re.search(r"^// (EXPECT|REFUSED): (.*)$", text, re.M)
    if want.group(1) == "REFUSED":
        ok, got = r.returncode != 0 and want.group(2) in out, out.strip()[:200]
    else:
        lines = r.stdout.strip().splitlines()
        got = lines[-1] if lines else out.strip()[:200]
        ok = got == want.group(2) and r.returncode == 0 and "leak" not in out
    today = re.search(r"^// TODAY: (.*)$", text, re.M)
    known = bool(today) and not ok and got == today.group(1)
    return ok, prog.stem, mode, want.group(2), got, known


jobs = [(p, m) for p in sorted(HERE.glob("?*.loft")) for m in ("--interpret", "--native")]
with concurrent.futures.ThreadPoolExecutor(6) as pool:
    done = list(pool.map(run, jobs))
for ok, name, mode, want, got, known in done:
    if not ok:
        print(f"{'KNOWN  ' if known else 'DIFFERS'} {name} {mode}: want {want!r}, got {got!r}")
print(f"{sum(d[0] for d in done)} of {len(done)} as written")
sys.exit(not all(d[0] or d[5] for d in done))
