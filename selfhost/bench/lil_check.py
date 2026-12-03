#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The loft-in-loft gate: plain corpus programs held through both self-hosted halves.

Every plain corpus program not listed in `loft_in_loft.fails.tsv` beside this file must pass
both halves of the loft-written toolchain (@PLN91, doc/claude/plans/91-self-host/scope-pass-port.md):

  interpreter  the whole loft path — the elaborator, the scope pass, the IR passes, the
               bytecode writer and the runner, all loft (`run_front.loft`, the `front` layer of
               `run_image_survey.py`) — prints what `loft --interpret` prints and leaves no
               store the interpreter does not;
  compiler     the C generator in loft (`selfhost/front/cgen.loft`) writes the unit the Rust
               writer writes, byte for byte, and that unit builds and runs as the interpreter
               does (`cgen_survey.py --run`).

`loft_in_loft.fails.tsv` records only the holdouts that do not pass both halves yet, with each
half's verdict (`<program>\\t<interpreter>\\t<compiler>`):

  lil_check.py [--jobs N] [--shard K/N]         check the plain corpus (or shard K of N): exit 1
                                                on any unlisted failure or wrong-answer regression;
                                                a listed holdout that now passes prints FIXED
  lil_check.py --only-failing [--write]         re-check only the listed holdouts; --write prunes
                                                newly passing ones and refreshes changed reasons
  lil_check.py [FILE…] [--candidates FILE…] [--write] [--jobs N]
                                                check specific programs; --write updates their
                                                entries in loft_in_loft.fails.tsv
  lil_check.py --write [--jobs N]               sweep the whole plain corpus and re-pin
                                                loft_in_loft.fails.tsv to what still fails
  lil_check.py --build-tool {runner,cgen} [--out DIR]
                                                build one self-host tool into DIR and exit

Tools are cached by content digest under `target/selfhost-tools/` (`LOFT_NO_TOOL_CACHE=1`
rebuilds); `LOFT_LIL_RUNNER=<exe>` and `LOFT_LIL_CGEN=<exe>` override with explicit binaries.
"""
import argparse, concurrent.futures as cf, os, re, shutil, sys
import scratch  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "selfhost", "cover"))
import baseline  # noqa: E402
import census  # noqa: E402
import cgen_survey  # noqa: E402
import run_image_survey  # noqa: E402
import verdict_cache  # noqa: E402

FAILS = os.path.join(HERE, "loft_in_loft.fails.tsv")


def build_runner(loft, out, env):
    return scratch.unified_front_tool(ROOT, loft, "run_front", env, timeout=3600, out=out)


def build_cgen(loft, out, env):
    ship = os.environ.get("LOFT_CGEN_TOOL_BUILD") == "ship" or bool(os.environ.get("CI"))
    return scratch.cached_tool(
        ROOT, loft, os.path.join(ROOT, "selfhost", "front", "cgen.loft"), env,
        ship=ship, split_ship=ship,
        libs=(os.path.join(ROOT, "selfhost", "src"), os.path.join(ROOT, "selfhost", "crt", "src")),
        timeout=3600, out=out)


def path_of(name, suite):
    """The file a corpus name names: `loft-suite/…` under the suite checkout, the rest under the tree."""
    if name.startswith("loft-suite/"):
        return os.path.join(suite, name[len("loft-suite/"):])
    return os.path.join(ROOT, name)


def plain_corpus(suite):
    """Sorted machine-free names of every plain program in the corpus."""
    return sorted({
        baseline.name_of(os.path.abspath(f), ROOT, suite)
        for f in census.corpus(ROOT, suite if os.path.isdir(suite) else None, [], False)
        if os.path.isfile(f) and census.plain(f)
    })


def read_fails():
    """Return `{program: (interpreter_verdict, compiler_verdict)}` from `loft_in_loft.fails.tsv`."""
    out = {}
    if not os.path.exists(FAILS):
        return out
    with open(FAILS, encoding="utf-8") as fh:
        for raw in fh:
            line = raw.rstrip("\r\n")
            if not line.strip() or line.startswith("#"):
                continue
            parts = line.split("\t")
            prog = parts[0].strip()
            fr = parts[1].strip() if len(parts) > 1 else "unknown"
            co = parts[2].strip() if len(parts) > 2 else "unknown"
            out[prog] = (fr, co)
    return out


def _clean_cell(s):
    text = " ".join((s or "").replace("\t", " ").splitlines()).strip()
    return re.sub(r"/(?:home|tmp|var|private|Users)/[^\s:]+/([^/\s:]+)", r"\1", text)


def write_fails(rows):
    """Write `rows` (`{program: (interpreter_verdict, compiler_verdict)}`) sorted by program."""
    with open(FAILS, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("# Plain corpus programs that do not yet pass both halves of loft-in-loft:\n"
                 "#   <program> <TAB> <interpreter> <TAB> <compiler>\n"
                 "# Every plain corpus program not listed here must pass both halves (`agree` and `pass`).\n"
                 "# Checked by `selfhost/bench/lil_check.py`; updated by `lil_check.py --write`.\n")
        for n in sorted(rows):
            fr, co = rows[n]
            fh.write(f"{n}\t{_clean_cell(fr)}\t{_clean_cell(co)}\n")


def _fmt_comp(cv, cwhat):
    return "pass" if cv == "pass" and cwhat.startswith("=") else (
        "pass, unit differs" if cv == "pass" else f"{cv} {cwhat.splitlines()[0] if cwhat else ''}".strip())


def _is_wrong_answer(fr, co):
    return fr.startswith("differ") or co.startswith("fail")


def check(f, loft, runner, cgen, std, tmp, env, timeout, *, cacheable_cgen=True, skip_cgen_on_hold=False):
    """(interpreter verdict, compiler verdict): `agree`/`pass` when the half holds, else what it read."""
    if not os.path.isfile(f):
        return "missing: not in the suite this tree pins", "missing"
    front_env = {**env, "LOFT_NO_TEXT_BORROW": "1", "LOFT_SCOPE_PORT": "1"}
    _, fv, what = run_image_survey.one(f, loft, runner, tmp, front_env, timeout, front_std=std)
    front = "agree" if fv == "agree" else f"{fv} {what[0] if what else ''}".strip()
    if skip_cgen_on_hold and front != "agree":
        if cacheable_cgen and verdict_cache.enabled():
            ccv, ccwhat = verdict_cache.get_cgen_run_verdict(ROOT, loft, env, f)
            if ccv is not None:
                return front, _fmt_comp(ccv, ccwhat)
        return front, "skipped (front held)"
    _, cv, cwhat = cgen_survey.run_one(f, loft, cgen, tmp, env, timeout, cacheable_gen=cacheable_cgen)
    return front, _fmt_comp(cv, cwhat)


def parse_shard(spec):
    k_str, sep, n_str = spec.partition("/")
    if sep != "/":
        sys.exit(f"--shard expects K/N, got {spec!r}")
    try:
        k, n = int(k_str), int(n_str)
    except ValueError:
        sys.exit(f"--shard expects integer K/N, got {spec!r}")
    if n < 1 or not (0 <= k < n):
        sys.exit(f"--shard K/N requires 0 <= K < N and N >= 1, got {spec!r}")
    return k, n


def resolve_candidates(raw_items, suite, corpus_set, known_fails):
    """Resolve CLI paths or corpus names to `(eligible_names, skipped_rows)`."""
    names, skipped, seen = [], [], set()
    for raw in raw_items:
        if raw.startswith("loft-suite/") and os.path.isfile(path_of(raw, suite)):
            name = raw
        elif os.path.isfile(os.path.join(ROOT, raw)):
            name = baseline.name_of(os.path.realpath(os.path.join(ROOT, raw)), ROOT, suite)
        elif os.path.isfile(raw):
            name = baseline.name_of(os.path.realpath(raw), ROOT, suite)
        else:
            sys.exit(f"candidate not found: {raw}")
        if name in seen:
            continue
        seen.add(name)
        if name not in corpus_set and name not in known_fails:
            skipped.append(name)
            continue
        names.append(name)
    return names, skipped


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("files", nargs="*", help="candidate or corpus programs to check")
    ap.add_argument("--candidates", nargs="+", action="extend", default=[],
                    help="candidate or corpus programs to check (updates loft_in_loft.fails.tsv with --write)")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--jobs", type=int, default=min(os.cpu_count() or 4, 6))
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--shard", default=None, help="K/N: check every N-th plain corpus program from offset K")
    ap.add_argument("--only-failing", action="store_true",
                    help="re-check only the holdouts currently listed in loft_in_loft.fails.tsv")
    ap.add_argument("--build-tool", choices=("runner", "cgen"), default=None,
                    help="build only one self-host tool into --out and exit")
    ap.add_argument("--out", default=None, help="output directory for --build-tool")
    ap.add_argument("--discover", action="store_true",
                    help="check the whole plain corpus (default when no files or --shard are given)")
    ap.add_argument("--both-halves", action="store_true",
                    help="kept for CLI compatibility (both halves now run on holdouts too)")
    ap.add_argument("--skip-cgen-on-hold", action="store_true",
                    help="skip the compiler half when the interpreter half does not agree")
    ap.add_argument("--no-verdict-cache", action="store_true", help="bypass the cross-tool verdict cache")
    ap.add_argument("--write", action="store_true",
                    help="update loft_in_loft.fails.tsv (prune newly passing programs and refresh reasons)")
    o = ap.parse_args()
    if o.no_verdict_cache:
        os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
    cand_args = list(o.files) + list(o.candidates)
    if o.shard and (o.discover or o.only_failing or cand_args):
        sys.exit("--shard cannot be combined with --discover, --only-failing, or candidate files")
    if o.only_failing and (o.discover or cand_args):
        sys.exit("--only-failing cannot be combined with --discover or candidate files")
    if o.discover and cand_args:
        sys.exit("--discover cannot be combined with candidate files")
    shard = parse_shard(o.shard) if o.shard else None
    suite = os.path.realpath(run_image_survey.pinned_suite(ROOT))
    env = {**os.environ, "LOFT_NO_WARNINGS": "1"}
    if o.build_tool:
        out = os.path.abspath(o.out or scratch.run_dir("loft-lil-tool-"))
        if o.build_tool == "runner":
            print(build_runner(o.loft, out, env))
        else:
            print(build_cgen(o.loft, out, env))
        return 0
    corpus = plain_corpus(suite)
    corpus_set = set(corpus)
    known_fails = read_fails()
    skipped = []
    if cand_args:
        names, skipped = resolve_candidates(cand_args, suite, corpus_set, known_fails)
        for s in skipped:
            print(f"skip\t{s}\tnot a plain corpus program")
        if not names:
            print("0 eligible plain corpus candidates to check")
            return 0
    elif o.only_failing:
        names = [n for n in sorted(known_fails) if n in corpus_set]
        if not names:
            if o.write and known_fails:
                write_fails({})
            print("0 listed failing programs remain in the plain corpus")
            return 0
    else:
        names = [n for i, n in enumerate(corpus) if i % shard[1] == shard[0]] if shard else corpus
    tmp = scratch.run_dir("loft-lil-")
    try:
        pre_runner, pre_cgen = os.environ.get("LOFT_LIL_RUNNER"), os.environ.get("LOFT_LIL_CGEN")
        if pre_runner:
            os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
        with cf.ThreadPoolExecutor(int(os.environ.get("LOFT_LIL_BUILD_JOBS", "2"))) as ex:
            fr = None if pre_runner else ex.submit(build_runner, o.loft, None, env)
            fc = None if pre_cgen else ex.submit(build_cgen, o.loft, None, env)
            runner = pre_runner or fr.result()
            cgen = pre_cgen or fc.result()
        std = os.path.join(tmp, "std.store")
        if not verdict_cache.ensure_std_store(ROOT, o.loft, {**env, "LOFT_NO_TEXT_BORROW": "1"}, std):
            sys.exit("the empty program wrote no image")
        results = {}
        with cf.ThreadPoolExecutor(o.jobs) as ex:
            futs = {
                ex.submit(
                    check, os.path.abspath(path_of(n, suite)), o.loft, runner, cgen, std, tmp, env,
                    o.timeout, cacheable_cgen=not pre_cgen,
                    skip_cgen_on_hold=o.skip_cgen_on_hold,
                ): n
                for n in names
            }
            for fut in cf.as_completed(futs):
                results[futs[fut]] = fut.result()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    passing = {n for n, (fr, co) in results.items() if fr == "agree" and co == "pass"}
    unexpected = []
    fixed = []
    held = []
    for n in sorted(results):
        fr, co = results[n]
        if n in passing:
            if n in known_fails:
                fixed.append(n)
            continue
        if n not in known_fails:
            unexpected.append(n)
            continue
        old_fr, old_co = known_fails[n]
        if _is_wrong_answer(fr, co) and not _is_wrong_answer(old_fr, old_co):
            unexpected.append(n)
        else:
            held.append(n)

    for n in unexpected:
        fr, co = results[n]
        print(f"FAIL\t{n}\tinterpreter: {fr}\tcompiler: {co}")
    for n in fixed:
        old_fr, old_co = known_fails[n]
        print(f"FIXED\t{n}\twas interpreter: {old_fr}\tcompiler: {old_co}")
    if cand_args or o.only_failing:
        for n in held:
            fr, co = results[n]
            print(f"hold\t{n}\tinterpreter: {fr}\tcompiler: {co}")

    if o.write and not shard:
        if cand_args or o.only_failing:
            updated = {k: v for k, v in known_fails.items() if k in corpus_set and k not in results}
            for n, (fr, co) in results.items():
                if n in corpus_set and n not in passing:
                    updated[n] = (fr, co)
        else:
            updated = {n: results[n] for n in sorted(results) if n in corpus_set and n not in passing}
        write_fails(updated)
        print(f"{os.path.relpath(FAILS, ROOT)}: {len(updated)} failing program(s) recorded")
        return 0

    suffix = f" (shard {shard[0]}/{shard[1]})" if shard else ""
    extra = f", {len(skipped)} skipped" if skipped else ""
    print(f"{len(passing)} of {len(names)} program(s) pass both halves{suffix}; "
          f"{len(unexpected)} unexpected failure(s), {len(held)} known failing, {len(fixed)} newly fixed{extra}")
    return 1 if unexpected else 0


if __name__ == "__main__":
    sys.exit(main())
