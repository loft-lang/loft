#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Which programs the loft bytecode runner runs, and what stops the rest.

@PLN91, doc/claude/plans/91-self-host/1b-fill-port.md.  For every plain program of the coverage
census's corpus (`selfhost/cover/census.py`: tests/scripts and the language suite): its run
image is written (`loft --emit-run-image`), run on the runner built `--native-c --ship` from
selfhost/bench/run_image_run.loft, and its standard output compared with `loft --interpret`'s.
A program is counted as `agree`; `stores` (equal but for a `store_memory()` report: the store
table is the C runtime's); `leak` (the same output, another count of stores left at exit than
the interpreter reports); `differ`; `stopped` (an operator or native not carried, named in the
ranking); `fault` (the run stopped for another reason, or crashed); `noimage`.

`--functions` runs the corpus's test files too (`fn test_*()` and no `main`): each test function
as a program of its own — the file with a `main` calling that one test, written to a scratch
directory and run from the file's own directory, `tests/lib` on `--lib` — so a run image, which
starts at `main`, covers what `loft --tests` runs.

    python3 selfhost/bench/run_image_survey.py [--scripts-only] [--functions] [--jobs N] [--top 30]
    python3 selfhost/bench/run_image_survey.py [--written] [--functions] --check BASELINE
    python3 selfhost/bench/run_image_survey.py [--written] [--functions] --write-baseline BASELINE

The position is gated by a committed baseline (`run_image_survey.baseline.tsv` beside this file,
in `baseline.py`'s format):
per LAYER — `image` (the run image's own code), `written` (the code the loft writer writes),
each with `-functions` when the test functions run too — the agree count and every program
that does not agree yet, with its verdict.  `--write-baseline` replaces its own layer's block
and keeps the others; `--check` exits 1 on a DROP (a program the block does not list stops
agreeing, a program new to the corpus does not agree, or the agree count falls) and on any
`differ`, which is a wrong answer whether or not it is listed.  A listed program that agrees now
is printed as a re-pin and does not fail: the baseline moves only in the commit whose change
moves it, with the reason in the message.  Both need the whole corpus (no `--chapter`,
`--scripts-only`) and the language suite at the commit `tests/loft-suite.pin` names, which the
baseline records: a suite checkout at another commit is another corpus, and is refused by name.
"""
import argparse, collections, concurrent.futures as cf, hashlib, os, re, shutil, subprocess, sys, tempfile
import scratch  # noqa: E402

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "cover"))
import census  # noqa: E402  the corpus and the plain-program filter are the census's own
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import baseline  # noqa: E402  one baseline format for every survey
import verdict_cache  # noqa: E402
sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "front"))
import elab_gate  # noqa: E402  the front layer takes gate E's library directories

ROOT_DIR = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def pinned_suite(root):
    """The language suite at the commit `tests/loft-suite.pin` names (`scripts/suite_pin.py`):
    a sibling `../loft-suite` on another commit lists cells the pin lacks or misses the ones it
    has.  An explicit LOFT_SUITE_DIR, as CI sets, is kept."""
    sys.path.insert(0, os.path.join(root, "scripts"))
    import suite_pin
    return suite_pin.ensure(quiet=True)


def proc(cmd, env, timeout, cwd=None):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=timeout, cwd=cwd)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return -9, "", "timeout"


TEST_FN = re.compile(r"^fn (test\w*)\s*\(\s*\)", re.M)


def test_functions(files):
    """(file, test) for every test function of the files that have no `main`."""
    out = []
    for f in files:
        src = open(f, encoding="utf-8", errors="replace").read()
        if census.SKIP.search(src) or re.search(r"^\s*fn main\s*\(", src, re.M):
            continue
        out += [(f, t) for t in TEST_FN.findall(src)]
    return out


def _fast_verify_via_elab(f, loft, runner, libs, front_std, job_tmp, env, timeout):
    """When `D_backend` already passed `run_front` on Rust's exact pre-scope IR for `f`, check
    `runner --elab` first; if pre-scope IR, `[contract]`, and `[state]` still match Rust, skip
    `scope_check` / `ir_passes` / `bgen` / bytecode execution."""
    ok_oc, img_pair, r_stderr, dr_out, dr_err = verdict_cache.parsed_oracle(
        ROOT_DIR, loft, [runner, "--defs"], f, libs, front_std, env)
    if not ok_oc:
        return None
    pimg = os.path.join(job_tmp, "parsed.store")
    verdict_cache.write_image_pair(pimg, img_pair)
    eenv = {**env, "LOFT_ELAB_LIB": ":".join(libs), "LOFT_REPORT_CONTRACT": "1",
            "LOFT_REPORT_STATE": "1", "LOFT_TRACE_VARFLAGS": "*"}
    rc, out, err = proc([runner, "--elab", pimg, f, front_std], eenv, timeout)
    lines = out.splitlines()
    refused = [l[len("refused: "):] for l in lines if l.startswith("refused: ")]
    if refused:
        verdict_cache.set_elab_verdict(ROOT_DIR, loft, env, f, libs, "refused", refused[0])
        verdict_cache.set_front_verdict(ROOT_DIR, loft, env, f, libs, "refused", [refused[0][:100]])
        return "refused", [refused[0][:100]]
    if rc != 0:
        return None
    mine = [l for l in lines if not l.startswith(("refused: ", "refused-in: "))]
    want = dr_out.splitlines()
    if mine == want:
        own = {mm.group(1) for mm in (re.match(r"^#\d+ (\S+) type=[145] ", l) for l in want) if mm}
        cdiff, _ = elab_gate.contract_compare(elab_gate.contract_facts(r_stderr), elab_gate.contract_facts(err), own)
        sdiff = elab_gate.state_compare(elab_gate.state_table(dr_err), elab_gate.state_table(err), own)
        if not cdiff and not sdiff:
            verdict_cache.set_elab_verdict(ROOT_DIR, loft, env, f, libs, "agree", "")
            verdict_cache.set_front_verdict(ROOT_DIR, loft, env, f, libs, "agree", [""], exact_elab=True)
            return "agree", [""]
    return None


def one(f, loft, runner, tmp, env, timeout, written=False, test=None, libargs=(), front_std=None, stages=None):
    libs = ()
    if front_std and not test:
        # The front layer runs what gate E elaborated, so both front ends see the libraries gate E
        # gives them: the `--lib` directories of the program's own `@ARGS` line.  A blanket
        # `tests/lib` would let a trigger (`Disp-Trigger`) load a package into Rust's image that
        # the loft elaborator was never shown.
        with open(f, encoding="utf-8", errors="replace") as fh:
            libs = tuple(elab_gate.lib_dirs(fh.read()))
            libargs = tuple(a for d in libs for a in ("--lib", d))
        if verdict_cache.enabled():
            cfv, cwhat = verdict_cache.get_front_verdict(ROOT_DIR, loft, env, f, libs)
            if cfv is not None:
                return f, cfv, cwhat
    src_dir = os.path.dirname(f)
    # A temporary directory of its own: the test functions of one file run at once here, where
    # `loft test` runs them one after another, and a test that keeps a fixed file under
    # `temp_dir()` (a trace, a scratch store) would read another test's.
    job_tmp = tempfile.mkdtemp(prefix="job-", dir=tmp)
    try:
        jenv = {**env, "TMPDIR": job_tmp}
        elab_exe, mid_exe, vm_exe = stages if stages else (None, None, None)
        if front_std and not test and verdict_cache.enabled() and verdict_cache.can_fast_verify_via_elab(ROOT_DIR, loft, env, f, libs):
            fast = _fast_verify_via_elab(f, loft, elab_exe or runner, libs, front_std, job_tmp, env, timeout)
            if fast is not None:
                return f, fast[0], fast[1]
        if test:
            # The test file with a `main` that calls the one test, in the job's own directory, where
            # it runs.
            stem = "t" + hashlib.sha1(f"{f}::{test}".encode()).hexdigest()[:16]
            prog = os.path.join(job_tmp, stem + ".loft")
            libargs = (*libargs, "--lib", os.path.dirname(f))
            with open(prog, "w", encoding="utf-8") as fh:
                fh.write(open(f, encoding="utf-8", errors="replace").read() + f"\n\nfn main() {{\n  {test}();\n}}\n")
            f = prog
            src_dir = job_tmp
        stem = re.sub(r"[^A-Za-z0-9]", "_", f)
        if len(stem) > 150:
            stem = stem[-120:] + "_" + hashlib.sha1(stem.encode()).hexdigest()[:12]
        img = f[:-5] + ".run" if test else os.path.join(job_tmp, stem + ".run")
        run_env = {**jenv, "LOFT_NATIVE_LEAK_CHECK": "1", "PWD": src_dir}
        run_cmd = [runner, img]
        raw_sha = ""
        closed_sha = ""
        if front_std:
            store = img[:-4] + ".store"
            if not test and verdict_cache.enabled():
                ok_img, run_pair, store_pair, err_tail = verdict_cache.front_images_oracle(
                    ROOT_DIR, loft, f, libs, src_dir, jenv, timeout)
                if not ok_img:
                    return f, "noimage", [err_tail]
                verdict_cache.write_image_pair(img, run_pair)
                verdict_cache.write_image_pair(store, store_pair)
            else:
                rc, _, err = proc([loft, *libargs, "--emit-run-image", img, f], jenv, timeout, cwd=src_dir)
                if rc != 0:
                    return f, "noimage", err.strip().splitlines()[-1:] or [""]
                rc, _, err = proc([loft, *libargs, "--emit-image", store, f], jenv, timeout, cwd=src_dir)
                if rc != 0:
                    return f, "noimage", err.strip().splitlines()[-1:] or [""]
            run_cmd = [runner, img, f, store, front_std]
        else:
            rc, _, err = proc([loft, *libargs, "--emit-run-image", img, f], jenv, timeout, cwd=src_dir)
            if rc != 0:
                return f, "noimage", err.strip().splitlines()[-1:] or [""]
            if written:
                store = img[:-4] + ".store"
                rc, _, err = proc([loft, *libargs, "--emit-image", store, f], jenv, timeout, cwd=src_dir)
                if rc != 0:
                    return f, "noimage", err.strip().splitlines()[-1:] or [""]
                run_env["LOFT_RUN_PROGRAM"] = store
        if front_std and not test and elab_exe and mid_exe and vm_exe:
            raw_p = os.path.join(job_tmp, "p.raw.store")
            closed_p = os.path.join(job_tmp, "p.closed.store")
            leg_hit = verdict_cache.get_legacy_raw_artifact(ROOT_DIR, loft, env, f, libs) if verdict_cache.enabled() else None
            if leg_hit is not None:
                rc2, err2, rpair, raw_sha = leg_hit
                got = ""
                if rc2 == 0 and rpair is not None:
                    verdict_cache.write_image_pair(raw_p, rpair)
            else:
                rc2, got, err2 = proc([elab_exe, "--legacy-raw", raw_p, f, store, front_std], run_env, timeout, cwd=src_dir)
                if verdict_cache.enabled():
                    has_r = (rc2 == 0 and os.path.isfile(raw_p))
                    rpair = verdict_cache.read_image_pair(raw_p) if has_r else None
                    raw_sha = verdict_cache.image_pair_sha(raw_p) if has_r else ""
                    verdict_cache.set_legacy_raw_artifact(ROOT_DIR, loft, env, f, libs, rc2, err2, rpair, raw_sha)
            if rc2 == 0 and os.path.isfile(raw_p):
                if verdict_cache.enabled():
                    if not raw_sha:
                        raw_sha = verdict_cache.image_pair_sha(raw_p)
                    bfv, bwhat = verdict_cache.get_legacy_by_raw(ROOT_DIR, loft, env, f, libs, raw_sha)
                    if bfv is not None:
                        verdict_cache.set_front_verdict(ROOT_DIR, loft, env, f, libs, bfv, bwhat)
                        return f, bfv, bwhat
                rc2, got, err2 = proc([mid_exe, "--close", "--legacy", raw_p, closed_p, front_std], run_env, timeout, cwd=src_dir)
                if rc2 == 0 and os.path.isfile(closed_p):
                    if verdict_cache.enabled():
                        closed_sha = verdict_cache.image_pair_sha(closed_p)
                        cfv2, cwhat2 = verdict_cache.get_legacy_by_closed(ROOT_DIR, loft, env, f, libs, closed_sha)
                        if cfv2 is not None:
                            verdict_cache.set_front_verdict(ROOT_DIR, loft, env, f, libs, cfv2, cwhat2)
                            verdict_cache.set_legacy_by_raw(ROOT_DIR, loft, env, f, libs, raw_sha, cfv2, cwhat2)
                            return f, cfv2, cwhat2
                    rc2, got, err2 = proc([vm_exe, "--legacy-run", img, closed_p], run_env, timeout, cwd=src_dir)
            if rc2 in (4, 5, 6):
                rc, want, err = 0, "", ""
            elif verdict_cache.enabled():
                rc, want, err = verdict_cache.interpret_oracle(
                    ROOT_DIR, loft, f, libs, src_dir, (), jenv, timeout, job_tmp=job_tmp)
            else:
                rc, want, err = proc([loft, *libargs, "--interpret", f], jenv, timeout, cwd=src_dir)
        else:
            if front_std and not test and verdict_cache.enabled():
                rc, want, err = verdict_cache.interpret_oracle(
                    ROOT_DIR, loft, f, libs, src_dir, (), jenv, timeout, job_tmp=job_tmp)
            else:
                rc, want, err = proc([loft, *libargs, "--interpret", f], jenv, timeout, cwd=src_dir)
            rc2, got, err2 = proc(run_cmd, run_env, timeout, cwd=src_dir)
        if front_std and rc2 == 4:
            verdict, what = "refused", [(err2.strip().splitlines() or [""])[0][len("refused: "):][:100]]
        elif front_std and rc2 == 5:
            verdict, what = "unscoped", [(err2.strip().splitlines() or [""])[0][len("unscoped: "):].split(": ", 1)[-1][:100]]
        elif front_std and rc2 == 6:
            verdict, what = "unpassed", [(err2.strip().splitlines() or [""])[0][len("unpassed: "):].split(": ", 1)[-1][:100]]
        elif "stopped: not carried by the bytecode writer in loft" in err2:
            verdict, what = "unwritten", [""]
        else:
            m = re.search(r"stopped: not carried: ([^\n]+)", err2)
            if m:
                verdict, what = "stopped", [m.group(1).strip()[:100]]
            elif rc2 == -9:
                verdict, what = "fault", ["timeout"]
            elif rc2 not in (0, rc):
                m = re.search(r"stopped: (.*)", err2)
                msg = re.sub(r"^/[^\s:]+/[^/\s:]+\.loft:?\s*", "", m.group(1)) if m else f"exit {rc2}"
                verdict, what = "fault", [msg[:90]]
            elif got != want:
                if STORE_REPORT.sub("", got) == STORE_REPORT.sub("", want):
                    verdict, what = "stores", [""]
                else:
                    a, b = want.splitlines(), got.splitlines()
                    k = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
                    verdict, what = "differ", [
                        f"line {k}: {(a[k] if k < len(a) else '(end)')[:60]!r} / {(b[k] if k < len(b) else '(end)')[:60]!r}"
                        + (f" (stderr: {err2.strip().splitlines()[-1][:80]})" if err2.strip() else "")
                    ]
            else:
                leaked = [int(m.group(1)) if m else 0
                          for m in (re.search(r"(\d+) stores not freed at program exit", e) for e in (err, err2))]
                if leaked[0] != leaked[1]:
                    verdict, what = "leak", [f"interpreter {leaked[0]}, runner {leaked[1]}"]
                else:
                    verdict, what = "agree", [""]
        if front_std and not test and verdict_cache.enabled() and verdict in (
            "agree", "refused", "unscoped", "unpassed", "unwritten", "stopped", "fault", "leak", "stores"
        ) and what != ["timeout"]:
            verdict_cache.set_front_verdict(ROOT_DIR, loft, env, f, libs, verdict, what)
            if raw_sha:
                verdict_cache.set_legacy_by_raw(ROOT_DIR, loft, env, f, libs, raw_sha, verdict, what)
            if closed_sha:
                verdict_cache.set_legacy_by_closed(ROOT_DIR, loft, env, f, libs, closed_sha, verdict, what)
        return f, verdict, what
    finally:
        shutil.rmtree(job_tmp, ignore_errors=True)


STORE_REPORT = re.compile(r"^(stores: \d+ live|  #\d+ ).*\n", re.M)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--loft", default=None, help="the loft binary (default: target/release/loft)")
    ap.add_argument("--jobs", type=int, default=min(os.cpu_count() or 6, 16))
    ap.add_argument("--scripts-only", action="store_true", help="tests/scripts only, not the language suite")
    ap.add_argument("--functions", action="store_true",
                    help="also every test function of the test files, each as a program of its own")
    ap.add_argument("--chapter", action="append", default=[], help="a suite chapter (repeatable)")
    ap.add_argument("--top", type=int, default=30)
    ap.add_argument("--timeout", type=int, default=60)
    ap.add_argument("--written", action="store_true",
                    help="run the code the bytecode writer in loft writes (bgen_image.loft), not the image's")
    ap.add_argument("--front", action="store_true",
                    help="run from the loft FRONT END's own definitions (run_front.loft): elaborated, "
                         "scoped by the loft scope pass, written and run in loft")
    ap.add_argument("--show", action="append", default=[],
                    help="list the programs of a verdict (agree, stores, leak, differ, stopped, fault, noimage, refused, unscoped, unpassed; repeatable)")
    ap.add_argument("--check", metavar="BASELINE", help="exit 1 on a drop against BASELINE or any differ")
    ap.add_argument("--write-baseline", metavar="BASELINE", help="write this layer's block of BASELINE")
    scratch.add_tools_flag(ap)
    o = ap.parse_args()
    if (o.check or o.write_baseline) and (o.chapter or o.scripts_only):
        sys.exit("--check and --write-baseline read the whole corpus: drop --chapter and --scripts-only")
    layer = ("front" if o.front else "written" if o.written else "image") + ("-functions" if o.functions else "")
    root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    loft = o.loft or os.path.join(root, "target", "release", "loft")
    suite = pinned_suite(root)
    if o.check or o.write_baseline:
        pin = baseline.require_pin(root, suite, o.check)
    env = {**os.environ, "LOFT_NO_WARNINGS": "1"}
    if o.written or o.front:
        # The loft writer holds every text local as its own text; the image's tables are
        # written for that same form.  The front layer runs the same writer over the same
        # tables, so its images are taken in that form too.
        env["LOFT_NO_TEXT_BORROW"] = "1"
    tmp = scratch.run_dir("loft-runimg-")
    try:
        out = os.path.join(tmp, "runner")
        os.makedirs(out, exist_ok=True)
        # The front runner holds the elaborator beside the writer and the runner: its optimised
        # build needs more than the 9 GB the C compiler is allowed here (`virtual memory
        # exhausted`), so it is a development build — a measurement, not what ships.
        # `LOFT_RUNNER_BIN`: a runner already built from this tree (the build is minutes).
        prebuilt = os.environ.get("LOFT_RUNNER_BIN")
        libs = scratch.selfhost_lib_dirs(root)
        if prebuilt:
            runner = prebuilt
        elif o.front:
            runner = scratch.unified_front_tool(root, loft, "run_front", env, timeout=1800)
        else:
            runner = scratch.cached_tool(root, loft, os.path.join(root, "selfhost", "bench", "run_image_run.loft"),
                                         env, ship=True, libs=libs, timeout=1800)
        # Absolute: each program runs from its own directory, where a path relative to the
        # working directory (a relative LOFT_SUITE_DIR) does not resolve.
        corpus = [os.path.abspath(f) for f in census.corpus(root, suite if os.path.isdir(suite) else None,
                                                            o.chapter, o.scripts_only) if os.path.isfile(f)]
        files = [f for f in corpus if census.plain(f)]
        jobs = [(f, None) for f in files]
        if o.functions:
            jobs += test_functions([f for f in corpus if not census.plain(f)])
        libargs = ("--lib", os.path.join(root, "tests", "lib"))
        # The compiler keeps a warm cache that does not know `LOFT_NO_TEXT_BORROW`: the first
        # emission after the switch changed reads what the other setting left.  One emission
        # of each kind first, so every program's two images come from one setting.
        if files:
            for flag in ("--emit-image", "--emit-run-image"):
                subprocess.run([loft, flag, os.path.join(tmp, "warm"), files[0]], capture_output=True,
                               text=True, env=env, timeout=300)
        # The front layer's library counts: what an empty program's image holds (as gate E).
        front_std = None
        if o.front:
            front_std = os.path.join(tmp, "std.store")
            if not verdict_cache.ensure_std_store(root, loft, env, front_std):
                sys.exit("the empty program wrote no image")
        counts = collections.Counter()
        ops = collections.Counter()
        shown = []
        results = {}
        with cf.ThreadPoolExecutor(o.jobs) as ex:
            for (src, test), (f, verdict, what) in zip(jobs, ex.map(
                    lambda j: one(j[0], loft, runner, tmp, env, o.timeout, o.written, j[1], libargs, front_std), jobs)):
                counts[verdict] += 1
                name = baseline.name_of(src, root, suite) + (f"::{test}" if test else "")
                results[name] = verdict
                if verdict in o.show:
                    shown.append(f"{verdict}\t{name}\t{what[0]}")
                if verdict in ("stopped", "unscoped", "unpassed"):
                    ops[(verdict + ": " + what[0]) if verdict != "stopped" else what[0]] += 1
        print(f"{counts['agree']} of {len(jobs)} programs agree; " +
              ", ".join(f"{counts[k]} {k}" for k in ("stores", "leak", "stopped", "unwritten", "differ", "fault", "noimage", "refused",
                                          "unscoped", "unpassed") if counts[k]))
        for line in sorted(shown):
            print(line)
        if ops:
            print("first operator or native not carried, by programs it stops:")
            for name, n in ops.most_common(o.top):
                print(f"  {n:5d}  {name}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    if o.write_baseline:
        baseline.write(o.write_baseline, pin, layer, counts["agree"], len(jobs),
                       {p: v for p, v in results.items() if v != "agree"})
    if o.check:
        fails, repins = baseline.check(layer, baseline.read(o.check), counts["agree"], len(jobs), results)
        baseline.report(layer, o.check, fails, repins)

if __name__ == "__main__":
    main()
