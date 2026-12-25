#!/usr/bin/env python3
"""Take the loft-in-loft check tools from GitHub instead of building them (minutes each).

    scripts/lil_tools_fetch.py              fetch what fits this checkout; lil_check then finds it
    scripts/lil_tools_fetch.py --list       say per tool which GitHub build fits, download nothing
    scripts/lil_tools_fetch.py --same-port  also accept a build whose loft sources are equal while
                                            the Rust compiler differs (prints the exports to use)

The `loft-in-loft` workflow builds `lil_elab`, `lil_middle`, `lil_vm` and `cgen` and keeps them as
artifacts.  A tool FITS when everything its cache key covers (`scratch.tool_digest`) is the same
here as in the commit GitHub built: each loft source it uses, the manifests, `selfhost/crt`, and
the compiler, whose stamp is a hash of its own sources.  A fitting tool goes into this checkout's
tool cache under that key, so `lil_check.py` finds it with no further setting and any later edit
makes it build again.  Only runs of this repository's own branches are read, never a pull
request's: such a run builds a merge commit, or a fork's code.

Exit: 0 every tool is ready, 3 something still has to be built here, 1 an error.
"""
import argparse
import fcntl
import json
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "selfhost", "bench"))
import scratch  # noqa: E402

REPO = "loft-lang/loft"
WORKFLOW = "loft-in-loft.yml"
STAGES = ("lil_elab", "lil_middle", "lil_vm")
# tool: (source, artifact, built at the shipped tier).  CI builds `cgen` with `--ship`.
TOOLS = {n: (f"selfhost/bench/{n}.loft", "lil-bin-runner", False) for n in STAGES}
TOOLS["cgen"] = ("selfhost/front/cgen.loft", "lil-bin-cgen", True)
# What the compiler's stamp hashes (`build.rs`, `source_stamp`).
RUST_INPUTS = ("src", "default", "loft-ffi/src", "Cargo.toml", "Cargo.lock")
KEEP_DOWNLOADS = 5


def out_of(cmd, **kw):
    p = subprocess.run(cmd, capture_output=True, text=True, cwd=ROOT, **kw)
    if p.returncode:
        raise RuntimeError(f"{' '.join(cmd[:4])}: {p.stderr.strip() or p.returncode}")
    return p.stdout


def builds(limit):
    """The latest runs that still hold tools, newest first: `(run id, commit, {artifact names})`."""
    runs = json.loads(out_of(["gh", "api", f"repos/{REPO}/actions/workflows/{WORKFLOW}/runs?per_page={limit}"]))
    for r in runs["workflow_runs"]:
        if r["event"] not in ("push", "workflow_dispatch"):
            continue
        if (r.get("head_repository") or {}).get("full_name") != REPO:
            continue
        arts = json.loads(out_of(["gh", "api", f"repos/{REPO}/actions/runs/{r['id']}/artifacts?per_page=100"]))
        names = {a["name"] for a in arts["artifacts"] if not a["expired"]}
        if names & {t[1] for t in TOOLS.values()}:
            yield r["id"], r["head_sha"], names


def have_commit(sha):
    seen = subprocess.run(["git", "cat-file", "-e", f"{sha}^{{commit}}"], cwd=ROOT, capture_output=True)
    if seen.returncode:
        out_of(["git", "fetch", "-q", "origin", sha])


def loft_inputs(src, libs):
    """The files of the tool's key that are loft's own, relative to the root."""
    files = set(scratch.transitive_loft_sources(ROOT, os.path.join(ROOT, src), libs))
    for m in ("selfhost/loft.toml", *(f"lib/{p}/loft.toml" for p in scratch.COMPILER_LIB_PKGS)):
        if os.path.isfile(os.path.join(ROOT, m)):
            files.add(os.path.join(ROOT, m))
    return sorted(os.path.relpath(f, ROOT) for f in files)


def differing(sha, files):
    """Which of `files` are not, here, what they are in `sha`."""
    tree = {}
    for line in out_of(["git", "ls-tree", "-r", sha, "--", "selfhost", "lib", "default"]).splitlines():
        meta, path = line.split("\t", 1)
        tree[path] = meta.split()[2]
    here = out_of(["git", "hash-object", "--stdin-paths"], input="".join(f"{f}\n" for f in files)).split()
    return [f for f, h in zip(files, here) if tree.get(f) != h]


def dir_differs(sha, paths):
    """Tracked changes against `sha`, and new files git does not know yet."""
    changed = out_of(["git", "diff", "--name-only", sha, "--", *paths]).split()
    return changed + out_of(["git", "ls-files", "--others", "--exclude-standard", "--", *paths]).split()


def source_stamp():
    """The stamp a compiler built from this checkout carries: `source_stamp` of `build.rs`."""
    paths = []
    for top in RUST_INPUTS:
        full = os.path.join(ROOT, top)
        if os.path.isfile(full):
            paths.append(top)
        for dp, _, names in os.walk(full):
            paths += [os.path.relpath(os.path.join(dp, n), ROOT) for n in names]
    h = 0xCBF2_9CE4_8422_2325
    for path in sorted(paths, key=lambda f: f.split(os.sep)):  # the order of Rust's `Path`
        with open(os.path.join(ROOT, path), "rb") as fh:
            body = fh.read()
        for b in path.replace(os.sep, "/").encode() + len(body).to_bytes(8, "little") + body:
            h = (h ^ b) * 0x100_0000_01B3 & 0xFFFF_FFFF_FFFF_FFFF
    return f"{h:016x}"


def download(run, artifact):
    base = os.path.join(os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "loft-lil-tools")
    dest = os.path.join(base, f"{run}-{artifact}")
    if not os.path.isdir(dest):
        os.makedirs(base, exist_ok=True)
        tmp = tempfile.mkdtemp(prefix=".get-", dir=base)
        try:
            out_of(["gh", "run", "download", str(run), "-R", REPO, "-n", artifact, "-D", tmp])
            for top, _, names in os.walk(tmp):
                for n in names:  # an artifact drops the executable bit
                    os.chmod(os.path.join(top, n), 0o755)
            try:
                os.replace(tmp, dest)
            except OSError:
                if not os.path.isdir(dest):  # else another run of this script was first
                    raise
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        kept = sorted((os.path.join(base, d) for d in os.listdir(base) if not d.startswith(".")),
                      key=os.path.getmtime, reverse=True)
        for old in kept[KEEP_DOWNLOADS:]:
            shutil.rmtree(old, ignore_errors=True)
    os.utime(dest)
    return dest


def starts(exe):
    """Whether the system can load `exe`: a build for a newer C library is refused here, not later."""
    p = subprocess.run(["ldd", exe], capture_output=True, text=True)
    return p.returncode == 0 and "not found" not in p.stdout + p.stderr


def key_of(name, loft, libs):
    src, _, ship = TOOLS[name]
    env = {**os.environ, "LOFT_NO_WARNINGS": "1", **({"LOFT_C_SPLIT_SHIP": "1"} if ship else {})}
    return scratch.tool_digest(ROOT, loft, os.path.join(ROOT, src), env, ship=ship, split_ship=ship, libs=libs)[:16]


def cache_base():
    return os.environ.get("LOFT_TOOL_CACHE") or os.path.join(ROOT, "target", "selfhost-tools")


def install(name, key, from_dir):
    """Place the tool as `scratch.cached_tool` would have, under the same lock."""
    base = cache_base()
    os.makedirs(base, exist_ok=True)
    entry = os.path.join(base, f"{name}-{key}")
    with open(os.path.join(base, f".lock-{name}-{key}"), "wb") as lock:
        fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
        if os.path.isfile(os.path.join(entry, name)):
            return
        stage = tempfile.mkdtemp(prefix=f".fetch-{name}-", dir=base)
        try:
            shutil.copytree(from_dir, stage, dirs_exist_ok=True)
            os.replace(stage, entry)
        finally:
            shutil.rmtree(stage, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--same-port", action="store_true")
    ap.add_argument("--runs", type=int, default=15, help="how many of the latest runs to look at")
    o = ap.parse_args()
    loft = os.path.abspath(o.loft)
    if not os.access(loft, os.X_OK):
        sys.exit(f"no compiler at {loft}: build it first, the tools are keyed on it")
    # What follows compares the checkout's sources, so the compiler must have been built from them.
    if f"|{source_stamp()}/" not in scratch.loft_compiler_identity(ROOT, loft):
        sys.exit(f"{loft} was not built from this checkout's sources: rebuild it, then fetch again")
    libs = scratch.selfhost_lib_dirs(ROOT)
    keys = {n: key_of(n, loft, libs) for n in TOOLS}
    todo = [n for n in TOOLS if not os.path.isfile(os.path.join(cache_base(), f"{n}-{keys[n]}", n))]
    for n in TOOLS:
        if n not in todo:
            print(f"{n}: ready here already")
    files = {n: loft_inputs(TOOLS[n][0], libs) for n in todo}
    nearest, port_only = {}, {}
    for run, sha, arts in builds(o.runs) if todo else ():
        have_commit(sha)
        crt = dir_differs(sha, ["selfhost/crt"])
        rust = dir_differs(sha, RUST_INPUTS)
        for n in list(todo):
            if TOOLS[n][1] not in arts:
                continue
            diff = differing(sha, files[n]) + crt
            if diff or rust:
                if n not in nearest or len(diff) + len(rust) < nearest[n][0]:
                    nearest[n] = (len(diff) + len(rust), sha, diff + rust)
                if not diff and not any(f.startswith("default/") for f in rust):
                    port_only.setdefault(n, (run, sha))
                continue
            if o.list:
                print(f"{n}: fits the build of {sha[:10]} (run {run})")
                todo.remove(n)
                continue
            got = download(run, TOOLS[n][1])
            from_dir = os.path.join(got, "stages", n) if n in STAGES else got
            if not starts(os.path.join(from_dir, n)):
                print(f"{n}: the build of {sha[:10]} does not start on this system")
                continue
            install(n, keys[n], from_dir)
            print(f"{n}: fetched, built from {sha[:10]}")
            todo.remove(n)
    if "cgen" not in todo:
        print("cgen is the shipped tier: run lil_check.py with LOFT_CGEN_TOOL_BUILD=ship")
    if o.same_port and not o.list and all(n in port_only for n in STAGES if n in todo) and set(todo) & set(STAGES):
        run, sha = next(iter(port_only.values()))
        got = download(run, "lil-bin-runner")
        if all(starts(os.path.join(got, "stages", n, n)) for n in STAGES):
            print(f"# same loft sources as {sha[:10]}, another Rust compiler: verdicts are not cached")
            print(f"export LOFT_LIL_STAGES={os.path.join(got, 'stages')}")
            todo = [n for n in todo if n not in STAGES]
    for n in todo:
        if n not in nearest:
            print(f"{n}: must be built here; no GitHub build is kept")
            continue
        count, sha, diff = nearest[n]
        more = f" and {count - 3} more" if count > 3 else ""
        hint = "; --same-port can use it" if n in port_only and n in STAGES and not o.same_port else ""
        print(f"{n}: must be built here; nearest is {sha[:10]}, {count} files differ: {', '.join(diff[:3])}{more}{hint}")
    return 3 if todo else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, OSError) as e:
        sys.exit(f"lil_tools_fetch: {e}")
