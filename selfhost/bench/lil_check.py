#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The loft-in-loft list: the programs the loft-written toolchain carries, held as a gate.

A program on the list (`loft_in_loft.list` beside this file) must pass both halves of the
loft-written toolchain (@PLN91, doc/claude/plans/91-self-host/scope-pass-port.md):

  interpreter  the whole loft path — the elaborator, the scope pass, the IR passes, the
               bytecode writer and the runner, all loft (`run_front.loft`, the `front` layer of
               `run_image_survey.py`) — prints what `loft --interpret` prints and leaves no
               store the interpreter does not;
  compiler     the C generator in loft (`selfhost/front/cgen.loft`) writes the unit the Rust
               writer writes, byte for byte, and that unit builds and runs as the interpreter
               does (`cgen_survey.py --run`).

  lil_check.py [--jobs N] [--shard K/N]         check listed programs (or shard K of N): exit 1 on
                                                any that no longer passes both, naming the half
  lil_check.py [FILE…] [--candidates FILE…] [--write] [--jobs N]
                                                check specific candidate or listed programs;
                                                --write merges newly passing plain corpus programs
                                                into loft_in_loft.list
  lil_check.py --build-tool {runner,cgen} [--out DIR]
                                                build one self-host tool into DIR and exit
  lil_check.py --discover [--write] [--jobs N]  run the whole corpus: the programs that pass both
                                                and are not listed, and listed ones that fail;
                                                --write re-pins the list to what passes

The list only grows: a program leaves it in the commit whose change makes it fail, with the
reason in the message, as every baseline here moves.  Tools are cached by content digest under
`target/selfhost-tools/` (`LOFT_NO_TOOL_CACHE=1` rebuilds); `LOFT_LIL_RUNNER=<exe>` and
`LOFT_LIL_CGEN=<exe>` override with explicit binaries.
"""
import argparse, concurrent.futures as cf, os, shutil, sys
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

LIST = os.path.join(HERE, "loft_in_loft.list")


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
    """The file a listed name names: `loft-suite/…` under the suite checkout, the rest under the tree."""
    if name.startswith("loft-suite/"):
        return os.path.join(suite, name[len("loft-suite/"):])
    return os.path.join(ROOT, name)


def read_list():
    if not os.path.exists(LIST):
        return []
    with open(LIST, encoding="utf-8") as fh:
        return [l.strip() for l in fh if l.strip() and not l.startswith("#")]


def write_list(names):
    with open(LIST, "w", encoding="utf-8") as fh:
        fh.write("# The programs the loft-written toolchain carries: the whole loft interpreter path runs\n"
                 "# each as `loft --interpret` does, and the C generator in loft writes the Rust writer's\n"
                 "# unit for it, which runs alike.  Checked by selfhost/bench/lil_check.py; re-pinned by\n"
                 "# `lil_check.py --discover --write` in the commit that moves it.\n")
        for n in sorted(names):
            fh.write(n + "\n")


def _fmt_comp(cv, cwhat):
    return "pass" if cv == "pass" and cwhat.startswith("=") else (
        "pass, unit differs" if cv == "pass" else f"{cv} {cwhat.splitlines()[0] if cwhat else ''}".strip())


def check(f, loft, runner, cgen, std, tmp, env, timeout, *, cacheable_cgen=True, skip_cgen_on_hold=False):
    """(interpreter verdict, compiler verdict): `agree`/`pass` when the half holds, else what it read."""
    # A listed program the suite this tree pins does not have (the list was re-pinned against a
    # newer suite) fails as itself, named, rather than stopping the shard on its open.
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


def resolve_candidates(raw_items, suite, listed_set):
    """Resolve CLI paths or listed names to `(eligible_names, skipped_rows)`."""
    corpus_set = {baseline.name_of(os.path.abspath(f), ROOT, suite)
                  for f in census.corpus(ROOT, suite if os.path.isdir(suite) else None, [], False)
                  if os.path.isfile(f) and census.plain(f)}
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
        if name not in listed_set and name not in corpus_set:
            skipped.append(name)
            continue
        names.append(name)
    return names, skipped


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("files", nargs="*", help="candidate or listed programs to check")
    ap.add_argument("--candidates", nargs="+", action="extend", default=[],
                    help="candidate or listed programs to check (merges into list with --write)")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--jobs", type=int, default=min(os.cpu_count() or 4, 6))
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--shard", default=None, help="K/N: check every N-th listed program from offset K")
    ap.add_argument("--build-tool", choices=("runner", "cgen"), default=None,
                    help="build only one self-host tool into --out and exit")
    ap.add_argument("--out", default=None, help="output directory for --build-tool")
    ap.add_argument("--discover", action="store_true", help="run the whole corpus, not only the list")
    ap.add_argument("--both-halves", action="store_true",
                    help="with candidates or --discover: also build/run cgen when the interpreter half holds")
    ap.add_argument("--no-verdict-cache", action="store_true", help="bypass the cross-tool verdict cache")
    ap.add_argument("--write", action="store_true", help="with --discover or candidates: update the list")
    o = ap.parse_args()
    if o.no_verdict_cache:
        os.environ["LOFT_NO_VERDICT_CACHE"] = "1"
    cand_args = list(o.files) + list(o.candidates)
    if o.shard and (o.discover or cand_args):
        sys.exit("--shard cannot be combined with --discover or candidate files")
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
    listed = read_list()
    listed_set = set(listed)
    skipped = []
    if cand_args:
        names, skipped = resolve_candidates(cand_args, suite, listed_set)
        for s in skipped:
            print(f"skip\t{s}\tnot a plain corpus program")
        if not names:
            print("0 eligible plain corpus candidates to check")
            return 0
    elif o.discover:
        names = [baseline.name_of(os.path.abspath(f), ROOT, suite)
                 for f in census.corpus(ROOT, suite if os.path.isdir(suite) else None, [], False)
                 if os.path.isfile(f) and census.plain(f)]
    else:
        if not listed:
            sys.exit(f"{os.path.relpath(LIST, ROOT)} lists no program: take it with --discover --write")
        names = [n for i, n in enumerate(listed) if i % shard[1] == shard[0]] if shard else listed
    tmp = scratch.run_dir("loft-lil-")
    try:
        # The interpreter path holds the elaborator, which an optimised build compiles past a CI
        # runner's memory (`elab-gate.yml`); the C generator builds optimised, as its survey does.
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
                    skip_cgen_on_hold=(n not in listed_set and not o.both_halves),
                ): n
                for n in names
            }
            for fut in cf.as_completed(futs):
                results[futs[fut]] = fut.result()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    passing = {n for n, (fr, co) in results.items() if fr == "agree" and co == "pass"}
    listed_set = set(listed)
    checked_listed = names if shard else [n for n in listed if n in results]
    failing = sorted(n for n in checked_listed if n not in passing)
    for n in failing:
        fr, co = results[n]
        print(f"FAIL\t{n}\tinterpreter: {fr}\tcompiler: {co}")
    if cand_args:
        new = sorted(passing - listed_set)
        unready = sorted(n for n in names if n not in listed_set and n not in passing)
        for n in new:
            print(f"new\t{n}")
        for n in unready:
            fr, co = results[n]
            print(f"hold\t{n}\tinterpreter: {fr}\tcompiler: {co}")
        print(f"{len(passing)} of {len(names)} candidate(s) pass both halves; {len(new)} new, "
              f"{len(failing)} listed that fail" + (f", {len(skipped)} skipped" if skipped else ""))
        if o.write and (new or failing):
            updated = (listed_set - set(results)) | passing
            write_list(updated)
            print(f"{os.path.relpath(LIST, ROOT)}: {len(updated)} programs")
    elif o.discover:
        new = sorted(passing - listed_set)
        for n in new:
            print(f"new\t{n}")
        print(f"{len(passing)} of {len(names)} programs pass both halves; {len(new)} not listed, "
              f"{len(failing)} listed that fail")
        if o.write:
            updated = passing | (listed_set - set(results))
            write_list(updated)
            print(f"{os.path.relpath(LIST, ROOT)}: {len(updated)} programs")
    else:
        suffix = f" (shard {shard[0]}/{shard[1]})" if shard else ""
        print(f"{len(checked_listed) - len(failing)} of {len(checked_listed)} listed programs pass both halves{suffix}")
    return 1 if failing else 0


if __name__ == "__main__":
    sys.exit(main())
