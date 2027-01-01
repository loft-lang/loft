#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Take the loft-in-loft check tools from GitHub instead of building them (minutes each).

    scripts/lil_tools_fetch.py              fetch what fits this checkout; every check then finds it
    scripts/lil_tools_fetch.py loft         put the compiler of these sources at target/release/loft,
                                            without a Rust build; the tree's own stays as it is
    scripts/lil_tools_fetch.py --list       say per tool which GitHub build fits, download nothing
    scripts/lil_tools_fetch.py --ship       install the tools `ship-compare.yml` built with `--ship`,
                                            for `perf`: in target/ship-tools, apart from the others
    scripts/lil_tools_fetch.py --same-port  also accept a build whose loft sources are equal while
                                            the Rust compiler differs (prints the exports to use)

`loft` is offered by the stamp of its sources (`build.rs`, `scratch.source_stamp`), so it is there
for a checkout whose `src/`, `default/`, `loft-ffi/src`, `Cargo.toml` and `Cargo.lock` are those
of a commit of the `integration` branch.  Where it is not, the build for users of `main` is asked:
the public pre-release `daily` (`scripts/daily_release.py`), which holds the first merge of a day,
then the artifacts of the newest commits of `main`, through `gh`.  It is Linux x86_64 only.

A check that misses a tool does this by itself (`selfhost/bench/scratch.py`, `from_github`); by
hand it fetches ahead.  Two places are asked:

1. The `tools` pre-release: Linux x86_64 builds of a checked tree, uploaded by
   `scripts/lil_tools_publish.py`.  A file is named by the tool's key (`scratch.tool_digest`), so
   one download without a login answers it.
2. The artifacts of the `loft-in-loft` workflow, through `gh`.  A tool FITS when everything it is
   built from is the same here as in the commit GitHub built: each loft source it uses, the
   manifests, `selfhost/crt`, and the compiler, whose binary here must carry the stamp of this
   checkout's sources.  Only runs of this repository's own branches are read, never a pull
   request's: such a run builds a merge commit, or a fork's code.

The `--ship` tools are for measuring, never for a check: no check looks in `target/ship-tools`.
They come from the newest run that kept them, of a branch of this repository.  So their commit is
often not the checkout's; each line tells which it is and how many source files differ here.
`scripts/ship_compare.py --tools target/ship-tools` times them against the Rust loft.

Exit: 0 all asked for is ready, 3 something still has to be built here, 1 an error.
"""
import argparse
import concurrent.futures as cf
import contextlib
import gzip
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import urllib.error
import urllib.request
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "selfhost", "bench"))
import scratch  # noqa: E402

REPO = "loft-lang/loft"
WORKFLOW = "loft-in-loft.yml"
EVENTS = ("push", "workflow_dispatch")
MAIN_WORKFLOW = "daily-build.yml"
SHIP_WORKFLOW = "ship-compare.yml"
SHIP_ARTIFACT = "ship-tool-"
SHIP_DIR = os.path.join("target", "ship-tools")
LOOKUP_SECONDS = 10
DOWNLOAD_SECONDS = 300
KEEP_RUNS = 3
DAILY_WAITS = (5, 10)
SOURCES = "selfhost and lib sources"
OFFERS = f"https://github.com/{REPO}/releases/download/tools"
DAILY = f"https://github.com/{REPO}/releases/download/daily"
DAILY_NAME = "x86_64-unknown-linux-gnu"
OFFER_LIST = f"https://api.github.com/repos/{REPO}/releases/tags/tools"
_LISTED = {}
_LIST_GUARD = threading.Lock()


class Refused(Exception):
    """No tool from GitHub, and why, in one line."""


class Unreachable(Refused):
    """GitHub does not answer at all: asking for another tool costs the same wait again."""


def _open(url):
    """The answer to a plain request of `url`, or `None` where nothing is there.  A thread of its
    own keeps the whole wait, the name lookup too, within `LOOKUP_SECONDS`."""
    got = {}

    def ask():
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "loft-tools"})
            got["answer"] = urllib.request.urlopen(req, timeout=LOOKUP_SECONDS)
        except Exception as e:  # noqa: BLE001 - told below, by kind
            got["error"] = e

    t = threading.Thread(target=ask, daemon=True)
    t.start()
    t.join(LOOKUP_SECONDS)
    e = got.get("error")
    if isinstance(e, urllib.error.HTTPError):
        if e.code == 404:
            return None
        raise Refused(f"GitHub answered {e.code}")
    if e is not None:
        raise Unreachable(f"GitHub is not reached: {getattr(e, 'reason', e)}")
    if "answer" not in got:
        raise Unreachable(f"GitHub did not answer within {LOOKUP_SECONDS} s")
    return got["answer"]


def _listed_sha(asset):
    """GitHub's own sha256 of the offered file, or `None` where it does not say: the list is
    asked once, and may be refused to a machine that asked often."""
    with _LIST_GUARD:
        if not _LISTED:
            _LISTED[""] = None
            try:
                with _open(OFFER_LIST) as fh:
                    _LISTED.update({a["name"]: a.get("digest") for a in json.load(fh)["assets"]})
            except (Refused, OSError, ValueError, KeyError, AttributeError, TypeError):
                pass
        return _LISTED.get(asset)


def download(asset, dest, replaced=False, base=None):
    """The file `asset` of the pre-release to the file `dest`: whether there is one.  GitHub's list
    of sha256 is a minute old at times, so it says nothing of a name whose content is `replaced`."""
    answer = _open(f"{base or OFFERS}/{asset}")
    if answer is None:
        return False
    ends = time.monotonic() + DOWNLOAD_SECONDS
    sha = hashlib.sha256()
    try:
        with answer, open(dest, "wb") as out:
            while chunk := answer.read(1 << 16):
                sha.update(chunk)
                out.write(chunk)
                if time.monotonic() > ends:
                    raise Refused(f"the download of {asset} took over {DOWNLOAD_SECONDS} s")
    except OSError as e:
        raise Refused(f"{asset} did not arrive whole: {e}")
    told = None if replaced else _listed_sha(asset)
    if told and told != f"sha256:{sha.hexdigest()}":
        raise Refused(f"{asset} is not the file GitHub lists")
    return True


def version_of(asset):
    """What tells one content of a replaced name from the next, or `None` where nothing is offered."""
    answer = _open(f"{OFFERS}/{asset}")
    if answer is None:
        return None
    with answer:
        return answer.headers.get("ETag") or answer.headers.get("Last-Modified") or ""


def linux():
    """Whether this machine is of the one kind the pre-release has files for."""
    return (platform.system(), platform.machine()) == ("Linux", "x86_64")


def state_asset(name, stamp):
    """The per-file state of the tool `name` for the loft of the source stamp `stamp`: one name,
    so the newest build's takes the place of the one before."""
    return f"state-{name}-{stamp}-linux-x86_64.tar.gz"


def objects_asset(name):
    """The objects of the newest build of the tool `name`, for any build that comes to the same C."""
    return f"objects-{name}-linux-x86_64.tar.gz"


def asset_of(key):
    """The file that offers the build `key`: loft is a program alone, a tool an archive of its
    program and the libraries it opens beside itself when it starts."""
    return f"{key}-linux-x86_64{'.gz' if key.startswith('loft-') else '.tar.gz'}"


def offered(entry, exe):
    """Download the tool the pre-release offers as `entry` (`<tool>-<key>`) to the file `exe`, its
    libraries beside it: whether there is one.  One that is not whole or does not start is refused."""
    asset, packed = asset_of(entry), exe + ".packed"
    if not linux() or not download(asset, packed):
        return False
    try:
        with tarfile.open(packed) as tar:
            tar.extractall(os.path.dirname(exe), filter="data")
        os.unlink(packed)
        os.chmod(exe, 0o755)
    except (OSError, EOFError, tarfile.TarError, zlib.error) as e:
        raise Refused(f"{asset} did not arrive whole: {e}")
    if why := _no_start(exe):
        raise Refused(f"{asset} does not start on this system: {why}")
    return True


def _offered_loft(exe):
    """Download the loft offered for this checkout's sources to `exe`: whether there is one."""
    return offered_loft(scratch.source_stamp(ROOT), exe)


def offered_loft(stamp, exe):
    """Download the loft offered for the sources of `stamp` to `exe`: whether there is one."""
    asset, packed = asset_of(f"loft-{stamp}"), exe + ".gz"
    if not linux() or not download(asset, packed):
        return False
    try:
        with gzip.open(packed) as src, open(exe, "wb") as dst:
            shutil.copyfileobj(src, dst)
    except (OSError, EOFError, zlib.error) as e:
        raise Refused(f"{asset} did not arrive whole: {e}")
    os.unlink(packed)
    os.chmod(exe, 0o755)
    if not _loads(exe):
        raise Refused(f"{asset} does not start on this system")
    return True


class Found:
    """What GitHub has for one tool: the run that fits, or `why` none does."""

    def __init__(self, run=0, sha="", why="", port=None):
        self.run, self.sha, self.why, self.port = run, sha, why, port


def _out(cmd, root, seconds, **kw):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, cwd=root, timeout=max(0.1, seconds), **kw)
    except subprocess.TimeoutExpired:
        raise Refused(f"{cmd[0]} did not answer within its time")
    except OSError as e:
        raise Refused(f"{cmd[0]} does not run: {e.strerror}")
    if p.returncode:
        said = (p.stderr.strip() or f"exit {p.returncode}").splitlines()[0]
        raise Refused(f"{cmd[0]}: {said[:160]}")
    return p.stdout


def _candidates(root, left):
    """The runs of this repository's own branches that hold a tool or may yet: `(run, sha, going,
    {artifact names})`, newest first."""
    api = lambda path: json.loads(_out(["gh", "api", f"repos/{REPO}/actions/{path}"], root, left()))
    names = sorted({t["artifact"] for t in scratch.tools().values()})
    with cf.ThreadPoolExecutor(len(EVENTS) + len(names)) as ex:
        runs = [ex.submit(api, f"workflows/{WORKFLOW}/runs?per_page=10&event={e}") for e in EVENTS]
        arts = [ex.submit(api, f"artifacts?per_page=50&name={n}") for n in names]
        held = {}
        for f in arts:
            for a in f.result()["artifacts"]:
                if not a["expired"]:
                    held.setdefault(a["workflow_run"]["id"], set()).add(a["name"])
        out = []
        for f in runs:
            for r in f.result()["workflow_runs"]:
                own = (r.get("head_repository") or {}).get("full_name") == REPO
                going = r["status"] != "completed"
                if own and r["event"] in EVENTS and (going or r["id"] in held):
                    out.append((r["created_at"], r["id"], r["head_sha"], going, held.get(r["id"], set())))
    return [c[1:] for c in sorted(out, reverse=True)]


def _tree(root, sha, left):
    """`{path: blob}` of commit `sha`, below what a tool is built from."""
    if subprocess.run(["git", "cat-file", "-e", f"{sha}^{{commit}}"], cwd=root, capture_output=True).returncode:
        _out(["git", "fetch", "-q", "origin", sha], root, left())
    out = {}
    for line in _out(["git", "ls-tree", "-r", sha, "--", "selfhost", "lib", *scratch.STAMP_INPUTS],
                     root, left()).splitlines():
        meta, path = line.split("\t", 1)
        out[path] = meta.split()[2]
    return out


def _sources(root, loft):
    """`(what each tool is built from, what the compiler is built from)`: the paths, and per tool
    the names it uses, so that a file only the other commit has is seen too."""
    per = {}
    for name in scratch.tools():
        src, env, opts = scratch.tool_spec(root, name, {})
        inputs, _ = scratch.tool_inputs(root, loft, src, env, **opts)
        if "elsewhere" in inputs["options"]:
            raise Refused(f"{name} uses a library outside the checkout")
        std = {os.path.join("default", p): sha for p, sha in inputs["default/"].items()}
        here = {p: scratch._file_facts(os.path.join(root, p))[0] for p in
                (os.path.relpath(f, root) for f in scratch._tree_files(os.path.join(root, "default")))}
        if std != here:
            raise Refused(f"{loft} reads another checkout's default/")
        files = {*inputs[SOURCES], *inputs["selfhost/crt"]}
        stems = {u for p in files if p.endswith(".loft") for u in scratch._file_facts(os.path.join(root, p))[1]}
        per[name] = (files, stems)
    rust = [p.replace(os.sep, "/") for p in scratch.stamp_files(root)]
    return per, rust


def _moved(tree, here, files, stems, dirs):
    """The files a tool reads that differ between the commit and the checkout."""
    out = [f for f in files if tree.get(f) != here[f]]
    for path in tree:
        d, _, fn = path.rpartition("/")
        crt = path.startswith("selfhost/crt/") and not path.startswith("selfhost/crt/tests/")
        if path not in files and ((d in dirs and fn.endswith(".loft") and fn[:-5] in stems)
                                  or (crt and fn.endswith(scratch.SOURCE_EXTS))):
            out.append(path)
    return sorted(out)


def look(root, loft, seconds=LOOKUP_SECONDS):
    """`{tool: Found}`: which kept GitHub build fits this checkout, asked within `seconds`."""
    root = os.path.abspath(root)
    if not shutil.which("gh"):
        raise Refused("gh is not installed")
    stale = scratch.loft_not_of_tree(root, loft)
    if stale:
        raise Refused(stale)
    per, rust = _sources(root, loft)
    paths = sorted({f for files, _ in per.values() for f in files} | set(rust))
    here = dict(zip(paths, _out(["git", "hash-object", "--stdin-paths"], root, 60,
                                input="".join(f"{p}\n" for p in paths)).split()))
    dirs = {os.path.relpath(d, root).replace(os.sep, "/") for d in scratch.selfhost_lib_dirs(root)}
    dirs |= {os.path.dirname(t["source"]) for t in scratch.tools().values()}
    ends = time.monotonic() + seconds
    left = lambda: ends - time.monotonic()
    found, near, going_on, port = {}, {}, {}, {}
    late = ""
    in_rust = tuple(p if "." in p else p + "/" for p in scratch.STAMP_INPUTS)
    try:
        for run, sha, going, arts in _candidates(root, left):
            if len(found) == len(per):
                break
            tree = _tree(root, sha, left)
            old = {p: b for p, b in tree.items() if p.startswith(in_rust)}
            compiler = sorted(p for p in {*old, *rust} if old.get(p) != here.get(p))
            for name, (files, stems) in per.items():
                if name in found:
                    continue
                kept = scratch.tools()[name]["artifact"] in arts
                loft_moved = _moved(tree, here, files, stems, dirs)
                moved = loft_moved + compiler
                if not moved and kept:
                    found[name] = Found(run, sha)
                elif not moved and going:
                    going_on.setdefault(name, (run, sha))
                elif moved and kept:
                    if name not in near or len(moved) < len(near[name][1]):
                        near[name] = (sha, moved)
                    if not loft_moved and not any(p.startswith("default/") for p in compiler):
                        port.setdefault(name, (run, sha))
    except Refused as e:
        # What was found before the time ran out still serves.
        if not found:
            raise
        late = str(e)
    for name in per:
        if name in found:
            continue
        if name in going_on:
            run, sha = going_on[name]
            why = f"GitHub is still building {sha[:10]}, which fits (run {run})"
        elif late:
            why = late
        elif name in near:
            sha, moved = near[name]
            more = f" and {len(moved) - 3} more" if len(moved) > 3 else ""
            why = f"nearest on GitHub is {sha[:10]}, {len(moved)} files differ: {', '.join(moved[:3])}{more}"
        else:
            why = "GitHub keeps no build of it"
        found[name] = Found(why=why, port=port.get(name))
    return found


def _download(root, run, artifact):
    base = os.path.join(os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "loft-lil-tools")
    dest = os.path.join(base, f"{run}-{artifact}")
    if not os.path.isdir(dest):
        os.makedirs(base, mode=0o700, exist_ok=True)
        tmp = tempfile.mkdtemp(prefix=".get-", dir=base)
        try:
            _out(["gh", "run", "download", str(run), "-R", REPO, "-n", artifact, "-D", tmp], root, DOWNLOAD_SECONDS)
            for top, _, names in os.walk(tmp):
                for n in names:  # an artifact drops the executable bit
                    os.chmod(os.path.join(top, n), 0o755)
            try:
                os.replace(tmp, dest)
            except OSError:
                if not os.path.isdir(dest):  # else another run was first
                    raise
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        # A run's artifacts, one per tool, are kept and dropped together: a check fetches them side
        # by side.
        newest = {}
        for d in os.listdir(base):
            if not d.startswith("."):
                with contextlib.suppress(FileNotFoundError):  # another run dropped it
                    at = os.path.getmtime(os.path.join(base, d))
                    newest[d.split("-")[0]] = max(at, newest.get(d.split("-")[0], 0))
        kept = sorted(newest, key=newest.get, reverse=True)[:KEEP_RUNS]
        for d in os.listdir(base):
            if not d.startswith(".") and d.split("-")[0] not in kept:
                shutil.rmtree(os.path.join(base, d), ignore_errors=True)
    os.utime(dest)
    return dest


def _ship_runs(api):
    """`{tool: (run, commit)}`: the newest run that keeps each shipped tool.  A pull request's run is
    taken where its branch is this repository's own; a fork's code is never downloaded."""
    found = {}
    for r in sorted(api(f"workflows/{SHIP_WORKFLOW}/runs?per_page=20")["workflow_runs"],
                    key=lambda r: r["created_at"], reverse=True):
        if (r.get("head_repository") or {}).get("full_name") != REPO:
            continue
        for a in api(f"runs/{r['id']}/artifacts?per_page=100")["artifacts"]:
            if a["name"].startswith(SHIP_ARTIFACT) and not a["expired"]:
                found.setdefault(a["name"][len(SHIP_ARTIFACT):], (r["id"], r["head_sha"]))
    return found


def _install_ship(got, tool, dest):
    """Put the shipped `tool` of the download `got` at `dest/<tool>` and answer its `about.json`, or
    refuse it: one that was not built, or does not start here, leaves what stood there."""
    part = os.path.join(got, tool)
    try:
        with open(os.path.join(part, "about.json"), encoding="utf-8") as fh:
            about = json.load(fh)
    except (OSError, ValueError) as e:
        raise Refused(f"its about.json is not read: {e}")
    if about.get("not built"):
        raise Refused(f"GitHub could not build it: {about['not built']}")
    exe = os.path.join(part, tool)
    if not os.path.isfile(exe):
        raise Refused("the run holds no program")
    if why := _no_start(exe):
        raise Refused(f"it does not start on this system: {why}")
    os.makedirs(dest, exist_ok=True)
    new, old = (tempfile.mkdtemp(prefix=f".{tool}-", dir=dest) for _ in range(2))
    try:
        shutil.copytree(part, os.path.join(new, tool))
        at = os.path.join(dest, tool)
        if os.path.isdir(at):
            os.rename(at, os.path.join(old, tool))
        os.rename(os.path.join(new, tool), at)
    finally:
        shutil.rmtree(new, ignore_errors=True)
        shutil.rmtree(old, ignore_errors=True)
    return about


def _apart(sha):
    """How far this checkout's compiler, in Rust and in loft, is from commit `sha`, in words."""
    if subprocess.run(["git", "cat-file", "-e", f"{sha}^{{commit}}"], cwd=ROOT, capture_output=True).returncode:
        try:
            _out(["git", "fetch", "-q", "origin", sha], ROOT, 60)
        except Refused:
            return "a commit this checkout cannot fetch"
    n = len(_out(["git", "diff", "--name-only", sha, "--", "selfhost/src", "selfhost/crt", "lib", *scratch.STAMP_INPUTS],
                 ROOT, 60).splitlines())
    return f"{n} source files differ here" if n else "the same sources as here"


def ship_command(only_list, seconds):
    """`lil_tools_fetch.py --ship`: the exit code."""
    import ship_compare
    if not shutil.which("gh"):
        raise Refused("gh is not installed")
    api = lambda path: json.loads(_out(["gh", "api", f"repos/{REPO}/actions/{path}"], ROOT, seconds))
    runs, dest, short = _ship_runs(api), os.path.join(ROOT, SHIP_DIR), 0
    for tool in ship_compare.TOOLS:
        if tool not in runs:
            print(f"{tool}: no run on GitHub keeps one")
            short = 3
            continue
        run, sha = runs[tool]
        if only_list:
            print(f"{tool}: GitHub keeps {sha[:10]} (run {run})")
            continue
        try:
            with tempfile.TemporaryDirectory(prefix="loft-ship-") as got:
                _out(["gh", "run", "download", str(run), "-R", REPO, "-n", SHIP_ARTIFACT + tool, "-D", got],
                     ROOT, DOWNLOAD_SECONDS)
                exe = os.path.join(got, tool, tool)
                if os.path.isfile(exe):  # an artifact drops the executable bit
                    os.chmod(exe, 0o755)
                about = _install_ship(got, tool, dest)
        except Refused as e:
            print(f"{tool}: not installed, {e} (run {run})")
            short = 3
            continue
        at = os.path.join(SHIP_DIR, tool, tool)
        print(f"{tool}: {at}, built with --ship from {about['commit']}: {_apart(sha)}")
    return short


def _no_start(exe):
    """Why the tool `exe` does not run here from its own directory, or `None`: told nothing to do, a
    tool answers with its usage (exit 2) or nothing (0).  It is run in an empty directory with an empty home, so
    a library that only this machine's user has does not hide that one is missing beside it."""
    with tempfile.TemporaryDirectory(prefix="loft-tool-start-") as empty:
        try:
            p = subprocess.run([os.path.abspath(exe)], cwd=empty, env={"PATH": os.defpath, "HOME": empty},
                               stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
        except (OSError, subprocess.TimeoutExpired) as e:
            return str(e)
    if p.returncode in (0, 2):
        return None
    said = " ".join((p.stderr + p.stdout).decode("utf-8", "replace").split())
    return f"exit {p.returncode}, it said: {said[-400:] or 'nothing'}"


def _loads(exe):
    """Whether the system can load `exe`: a build for a newer C library is refused here, not later."""
    try:
        p = subprocess.run(["ldd", exe], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return False
    return p.returncode == 0 and "not found" not in p.stdout + p.stderr


def fetch(root, name, found, inputs=None):
    """The directory of the tool `name` from the run `found` names, downloaded and checked: it
    loads here, and where the build kept its manifest, that names the `inputs` of this checkout."""
    row = scratch.tools()[name]
    try:
        got = _download(root, found.run, row["artifact"])
    except OSError as e:
        raise Refused(f"the download of run {found.run} was not kept: {e.strerror}")
    from_dir = os.path.normpath(os.path.join(got, row["in_artifact"]))
    exe = os.path.join(from_dir, name)
    if not os.path.isfile(exe):
        raise Refused(f"run {found.run} on GitHub holds no {name}")
    if why := _no_start(exe):
        raise Refused(f"GitHub's build of {found.sha[:10]} does not start on this system: {why}")
    manifest = os.path.join(from_dir, scratch.MANIFEST)
    if inputs is not None and os.path.isfile(manifest):
        with open(manifest, encoding="utf-8") as fh:
            theirs = json.load(fh)
        # The compilers' flags may differ; their sources are what the commit was compared on.
        if theirs["tool"] == name and any(theirs["inputs"].get(g) != inputs.get(g)
                                          for g in ("options", "default/", "selfhost/crt", SOURCES)):
            raise Refused(f"GitHub's build of {found.sha[:10]} names other inputs than its commit")
    return from_dir


def _daily_loft(exe):
    """Download `main`'s daily build to `exe` where it was made from this checkout's sources:
    whether it was.  Its files are replaced one by one, so one that differs from the checksum
    beside it is asked for again."""
    text, packed = exe + ".txt", exe + ".gz"
    asset = f"loft-runtime-{DAILY_NAME}.tar.gz"
    for wait in (0, *DAILY_WAITS):
        time.sleep(wait)
        if not linux() or not download(f"loft-{DAILY_NAME}.txt", text, True, DAILY):
            return False
        with open(text, encoding="utf-8") as fh:
            said = [line.split() for line in fh]
        if ["sources:", scratch.source_stamp(ROOT)] not in said:
            return False
        if download(asset, packed, True, DAILY):
            with open(packed, "rb") as fh:
                got = hashlib.sha256(fh.read()).hexdigest()
            if ["sha256:", got, asset] in said:
                break
    else:
        raise Refused("the daily build is being replaced on GitHub: ask again in a minute")
    return _unpack_runtime(packed, exe)


def _unpack_runtime(packed, exe):
    """The `loft` of the runtime archive `packed`, at `exe`."""
    asset = f"loft-runtime-{DAILY_NAME}.tar.gz"
    try:
        with tarfile.open(packed) as tar, open(exe, "wb") as dst:
            shutil.copyfileobj(tar.extractfile(f"loft-runtime-{DAILY_NAME}/bin/loft"), dst)
    except (OSError, EOFError, KeyError, tarfile.TarError, zlib.error) as e:
        raise Refused(f"{asset} did not arrive whole: {e}")
    os.chmod(exe, 0o755)
    if not _loads(exe):
        raise Refused(f"{asset} does not start on this system")
    return True


def _main_loft(exe):
    """Download the build of a newest commit of `main` to `exe`, from its run's artifacts, where that
    commit has this checkout's sources: whether one has.  `daily` holds only a day's first merge."""
    if not linux() or not shutil.which("gh"):
        return False
    asked = f"actions/workflows/{MAIN_WORKFLOW}/runs?branch=main&event=push&per_page=10"
    try:
        runs = json.loads(_out(["gh", "api", f"repos/{REPO}/{asked}"], ROOT, LOOKUP_SECONDS))["workflow_runs"]
    except Refused:  # a gh without a login: nothing is offered, and that is what is said
        return False
    for r in runs:
        known = subprocess.run(["git", "cat-file", "-e", f"{r['head_sha']}^{{commit}}"], cwd=ROOT, capture_output=True)
        if known.returncode or subprocess.run(["git", "diff", "--quiet", r["head_sha"], "--", *scratch.STAMP_INPUTS],
                                              cwd=ROOT, capture_output=True).returncode:
            continue
        got = _download(ROOT, r["id"], f"loft-daily-runtime-{DAILY_NAME}")
        return _unpack_runtime(os.path.join(got, f"loft-runtime-{DAILY_NAME}.tar.gz"), exe)
    return False


def get_loft(dest, find=None):
    """Put the `loft` offered for this checkout's sources at `dest`: whether one is offered.  It
    takes the place of `dest` whole, so a run of the old one goes on undisturbed.  `find` downloads
    it: from the `tools` pre-release unless told otherwise."""
    os.makedirs(os.path.dirname(os.path.abspath(dest)), exist_ok=True)
    new = f"{dest}.new-{os.getpid()}"
    try:
        if not (find or _offered_loft)(new):
            return False
        # Asked where it will lie, since a loft finds its standard library from there; and after
        # the download, since the sources may have been edited meanwhile.
        stale = scratch.loft_not_of_tree(ROOT, new)
        if stale:
            raise Refused(f"the loft offered does not fit: {stale}")
        os.replace(new, dest)
    finally:
        for left in (new, new + ".gz", new + ".txt"):
            if os.path.exists(left):
                os.unlink(left)
    return True


def loft_command(dest):
    """`lil_tools_fetch.py loft`: the exit code."""
    build = "build it: cargo build --release --bin loft"
    if not scratch.loft_not_of_tree(ROOT, dest):
        print(f"loft: ready here: {dest} is this checkout's own")
        return 0
    off = scratch.github_off()
    try:
        if off:
            raise Refused(f"nothing is fetched: {off}")
        if get_loft(dest):
            print(f"loft: fetched from GitHub's tools pre-release: {dest}")
            return 0
        if get_loft(dest, _daily_loft):
            print(f"loft: fetched from GitHub's daily build of main: {dest} "
                  "(the build for users: without LOFT_STRICT_STORES and LOFT_VERIFY_STACK)")
            return 0
        if get_loft(dest, _main_loft):
            print(f"loft: fetched from GitHub's build of a commit of main: {dest} "
                  "(the build for users: without LOFT_STRICT_STORES and LOFT_VERIFY_STACK)")
            return 0
        raise Refused(f"GitHub offers none for these sources ({scratch.source_stamp(ROOT)})")
    except Refused as e:
        print(f"loft: {e}; {build}")
        return 3


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("what", nargs="?", choices=("loft",), help="fetch the compiler, not the tools")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--same-port", action="store_true")
    ap.add_argument("--ship", action="store_true", help="the --ship tools, for measuring")
    ap.add_argument("--seconds", type=int, default=60, help="how long GitHub may take to answer")
    o = ap.parse_args()
    loft = os.path.abspath(o.loft)
    if o.what == "loft":
        return loft_command(loft)
    off = scratch.github_off()
    if off:
        sys.exit(f"nothing is fetched: {off}")
    if o.ship:
        return ship_command(o.list, o.seconds)
    global LOOKUP_SECONDS
    LOOKUP_SECONDS = o.seconds
    left, found = [], {}
    if not o.list:
        scratch.allow_offered_loft()
    for n in scratch.tools():
        src, env, opts = scratch.tool_spec(ROOT, n, os.environ)
        at = scratch.is_tool_cached(ROOT, loft, src, env, **opts)
        if at:
            print(f"{n}: ready here: {os.path.dirname(at)}")
            continue
        if not o.list:
            at, how = scratch.fetch_tool(ROOT, loft, n, os.environ)
            if at:
                print(f"{n}: {how}: {at}")
                continue
        else:
            entry = next((e for e in scratch.wanted(ROOT, loft, n, os.environ)
                          if _open(f"{OFFERS}/{asset_of(e)}")), None)
            if entry:
                print(f"{n}: GitHub's tools pre-release offers {entry}")
                continue
            found = found or look(ROOT, loft, o.seconds)
            how = found[n].why
            if not how:
                print(f"{n}: fits GitHub's build of {found[n].sha[:10]} (run {found[n].run})")
                continue
        left.append(n)
        print(f"{n}: must be built here; {how}")
    if o.list and left:
        print(f"note: {scratch.OFFERED_LOFT_NOTE}")
    if o.same_port and not o.list and left:
        found = look(ROOT, loft, o.seconds)
    ports = {found[n].port for n in left} if o.same_port and not o.list else ()
    if ports and None not in ports and "cgen" not in left:
        run, sha = found[left[0]].port
        got = [fetch(ROOT, n, Found(run, sha)) for n in scratch.STAGES]
        print(f"# same loft sources as {sha[:10]}, another Rust compiler: verdicts are not cached")
        print(f"export LOFT_LIL_STAGES={os.path.dirname(got[0])}")
        left = []
    return 3 if left else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (Refused, OSError) as e:
        sys.exit(f"lil_tools_fetch: {e}")
