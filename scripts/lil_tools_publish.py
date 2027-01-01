#!/usr/bin/env python3
"""Offer checked Linux builds of loft and the loft-in-loft check tools to every machine.

    scripts/lil_tools_publish.py              upload what this checkout has built, by its key
    scripts/lil_tools_publish.py --dry-run    say what would be uploaded
    scripts/lil_tools_publish.py --prune 4    remove the files uploaded more than 4 days ago, and no more

    scripts/lil_tools_publish.py --ready      say of loft, each tool and each state whether the build
                                              this commit needs is offered: exit 0 when all are, 3
                                              when one is missing, 1 when that is not known

What `.github/workflows/tools-build.yml` runs, one machine per tool (NAME: loft, or a tool with a
`tools/<name>/scripts.toml`):

    scripts/lil_tools_publish.py --offered loft     exit 0 when loft for these sources is offered
    scripts/lil_tools_publish.py --get-loft FILE    download that loft
    scripts/lil_tools_publish.py --build NAME       build one tool, unless it is offered already
    scripts/lil_tools_publish.py --only NAME        upload one

The files go to the `tools` pre-release of the loft repository, which is no release of loft: its
files are replaced as the integration branch moves.  Each is named for what it was built from,
`<tool>-<key>-linux-x86_64.tar.gz`: a tool's key is `scratch.tool_digest`.  The archive holds all
the tool needs to start, its program and the libraries it opens; one that does not start from an
empty directory is refused, and so is one that fails the tests beside it, `tools/<tool>/tests/`
(`selfhost/bench/tool_tests.py`) or has none.  Offered is only from the oldest
system the builds have to run on, which `tools-build.yml` states, and a program that asks for a newer
C library than that system has is refused.  `loft-<stamp>-linux-x86_64.gz` is loft alone, under the stamp of its
sources (`build.rs`, `scratch.source_stamp`).  One name is one content, so a file that is there already is
never replaced.  Run it after the checks of the joined tree passed: being listed says checked.

Beside a tool built file by file lies `<tool>-<key>-linux-x86_64.times.tsv`: what each file cost,
as `scripts/unit_times.py` reads it.

And `state-<tool>-<stamp>-linux-x86_64.tar.gz`: the per-file state of the newest build of the tool
with the loft of that source stamp (`selfhost/bench/tool_state.py`).  With it a checkout that
edited the tool builds the edited files alone.

And `objects-<tool>-linux-x86_64.tar.gz`: the objects the newest build of the tool linked.  A
build in the workflow starts with those of all tools, and takes over those of a build beside it as
soon as they are offered, so C that did not change, or that another tool came to before, is not
compiled again.  They are offered before the tool is tested: an object is found by the C it was
made from, so it holds whether the tool does or not.  These two are the names whose content is
replaced.

Refused: a checkout with uncommitted changes, a commit that is not pushed, a compiler built from
other sources, and a file that names the home directory it was built in.
"""
import argparse
import contextlib
import datetime
import glob
import gzip
import json
import os
import re
import shutil
import sys
import tarfile
import tempfile
import threading
import time
import urllib.error
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lil_tools_fetch  # noqa: E402
from lil_tools_fetch import (ROOT, REPO, Refused, _no_start, _out, asset_of, download, get_loft,  # noqa: E402
                             objects_asset, scratch, state_asset, version_of)
import tool_state  # noqa: E402
import tool_tests  # noqa: E402

TAG = "tools"
ENV = {"LOFT_NO_WARNINGS": "1"}
LOOK_AGAIN_SECONDS = 20  # between two looks for the objects of a build beside this one


def is_offered(key):
    return is_there(asset_of(key))


def is_there(asset):
    """Asked of the public address, so a build needs no token."""
    url = f"{lil_tools_fetch.OFFERS}/{asset}"
    try:
        with urllib.request.urlopen(urllib.request.Request(url, method="HEAD"), timeout=30):
            return True
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return False
        raise


def check_loft(loft):
    stale = scratch.loft_not_of_tree(ROOT, loft)
    if stale:
        sys.exit(stale)


def key_of(name, loft, ship):
    return scratch.local_builds(ROOT, loft, name)[1 if ship else 0][0]


@contextlib.contextmanager
def loft_of_tree(loft):
    """`loft` where it is this tree's own, else the one offered for it, for as long as it is asked;
    `None` where there is neither.  It lies beside `loft`, where it finds its standard library."""
    if not scratch.loft_not_of_tree(ROOT, loft):
        yield loft
        return
    offered = f"{loft}.offered-{os.getpid()}"
    try:
        yield offered if get_loft(offered) else None
    finally:
        if os.path.exists(offered):
            os.unlink(offered)


def ready(loft):
    """Whether everything a checkout of this commit fetches is offered: the exit code.  All is
    asked before a line is written, so an answer that fails leaves no list that looks whole."""
    if out_of(["git", "status", "--porcelain", "--untracked-files=no"]).strip():
        raise Refused("uncommitted changes: what is offered is offered for a commit")
    rows = [("loft", is_offered(f"loft-{scratch.source_stamp(ROOT)}"))]
    with loft_of_tree(loft) as own:
        for name, row in scratch.tools().items():
            ship = row["tier"] == "ship"  # built as one program: it leaves no state per file
            # A tool's name holds its loft's identity, so without a loft none can fit.
            rows.append((name, own is not None and is_offered(key_of(name, own, ship))))
            if not ship:
                rows.append((f"state of {name}", is_there(os.path.basename(state_file(name)))))
    for what, there in rows:
        print(f"{what}: {'offered' if there else 'missing'}")
    return 0 if all(there for _, there in rows) else 3


def build(name, loft):
    check_loft(loft)
    src, env, opts = scratch.tool_spec(ROOT, name, ENV)
    key = key_of(name, loft, opts["ship"])
    if is_offered(key) and (opts["ship"] or is_there(os.path.basename(state_file(name)))):
        print(f"{key}: offered already, not built")
        return
    begin = time.monotonic()
    with objects_of_others(name) if os.environ.get("CI") and not opts["ship"] else contextlib.nullcontext():
        begin = time.monotonic()
        exe = scratch.cached_tool(ROOT, loft, src, {**env, "LOFT_BUILD_TIMES": "1"}, timeout=3600, **opts)
        seconds = time.monotonic() - begin
    if os.path.basename(os.path.dirname(exe)) != key:
        sys.exit(f"{exe} was built under another key than {key}")
    print(f"{key}: built")
    if os.environ.get("CI"):
        keep_times(name, key, seconds)
        if not opts["ship"]:
            keep_state(name)
            keep_objects(name)


def state_file(name):
    return os.path.join(ROOT, "target", "tool-state", state_asset(name, scratch.source_stamp(ROOT)))


def keep_state(name):
    """The per-file state this build left, to upload beside the tool."""
    os.makedirs(os.path.dirname(state_file(name)), exist_ok=True)
    try:
        tool_state.pack(ROOT, scratch.tools()[name]["source"], state_file(name))
    except (tool_state.Unfit, OSError) as e:  # the tool is offered without it
        print(f"{name}: no per-file state kept: {e}")


def objects_file(name):
    return os.path.join(ROOT, "target", "tool-state", objects_asset(name))


def take_objects(name, tools, seen):
    """Lay the offered objects of `tools` where the build of `name` looks for its own, before each
    compile; `seen` says for each tool which file was taken already."""
    with tempfile.TemporaryDirectory() as tmp:
        for tool in tools:
            packed = os.path.join(tmp, tool)
            try:
                version = version_of(objects_asset(tool))
                if tool in seen and version == seen[tool]:
                    continue
                if version is not None and download(objects_asset(tool), packed, replaced=True):
                    count = tool_state.place_objects(ROOT, scratch.tools()[name]["source"], packed)
                    print(f"{name}: {count} objects more from the last build of {tool}", flush=True)
                else:
                    print(f"{name}: no objects of {tool} are offered", flush=True)
                seen[tool] = version
            except (Refused, tool_state.Unfit, OSError) as e:  # they are compiled here
                print(f"{name}: no objects of {tool}: {e}", flush=True)


@contextlib.contextmanager
def objects_of_others(name):
    """The objects of every tool's newest build, and while the block runs those each other build
    offers meanwhile: the tools share most of their files, and are built at the same time."""
    # One built as one program leaves no objects per file.
    tools = [tool for tool, row in scratch.tools().items() if row["tier"] != "ship"]
    seen, done = {}, threading.Event()
    take_objects(name, tools, seen)

    def watch():
        while not done.wait(LOOK_AGAIN_SECONDS):
            take_objects(name, [tool for tool in tools if tool != name], seen)

    watcher = threading.Thread(target=watch, daemon=True)
    watcher.start()
    try:
        yield
    finally:
        done.set()
        watcher.join()


def keep_objects(name):
    """The objects this build linked, to upload for the next build of any tool."""
    os.makedirs(os.path.dirname(objects_file(name)), exist_ok=True)
    count = tool_state.pack_objects(ROOT, scratch.tools()[name]["source"], objects_file(name))
    print(f"{name}: {count} objects kept for the next build")


def times_file(key):
    return os.path.join(ROOT, "target", "tool-times", f"{key}-linux-x86_64.times.tsv")


def times_rows(tops):
    """The rows of every `times.tsv` a build left below `tops`, one per file, named from the root."""
    rows = {}
    for path in sorted(p for top in tops for p in glob.glob(f"{top}/**/times.tsv", recursive=True, include_hidden=True)):
        with open(path, encoding="utf-8") as fh:
            next(fh, None)
            for line in fh:
                cells = line.rstrip("\n").split("\t")
                if len(cells) != 7:
                    continue
                file = cells[0].removeprefix(ROOT + os.sep)
                row = rows.setdefault(file, ["", "", "", "", ""])
                for i in range(5):
                    row[i] = cells[1 + i] or row[i]
    return rows


def keep_times(name, key, seconds):
    """What each file of this build cost: a table to upload beside the tool, and the costliest files
    on the run's page.  On a runner alone: elsewhere the tables hold rows of other builds too."""
    rows = times_rows([os.path.join(ROOT, "selfhost")])
    text = [f"### {key}: built in {seconds:.0f} s"]
    if rows:
        os.makedirs(os.path.dirname(times_file(key)), exist_ok=True)
        with open(times_file(key), "w", encoding="utf-8") as fh:
            fh.write("file\tfront_ms\tfront_kib\tcc_ms\tcc_kib\tunit_bytes\tprogram\n")
            for file, row in sorted(rows.items()):
                fh.write("\t".join([file, *row, name]) + "\n")
        cost = sorted(((*(int(c or 0) for c in (r[2], r[0], r[3], r[4])), f) for f, r in rows.items()), reverse=True)
        text += ["", f"{len(rows)} files, {sum(c[0] for c in cost) / 1000:.0f} s of C compiles and "
                 f"{sum(c[1] for c in cost) / 1000:.0f} s of front end by file.", "",
                 "| file | C compile | its peak memory | front end | size of its C |", "|---|---|---|---|---|"]
        text += [f"| `{f}` | {ms / 1000:.1f} s | {kib >> 10} MiB | {front / 1000:.1f} s | {size >> 10} KB |"
                 for ms, front, kib, size, f in cost[:15]]
    else:
        text += ["", "Built as one program: no figures per file."]
    page = os.environ.get("GITHUB_STEP_SUMMARY")
    with open(page, "a", encoding="utf-8") if page else contextlib.nullcontext(sys.stdout) as out:
        print("\n".join(text), file=out)


def out_of(cmd):
    return _out(cmd, ROOT, 600)


def private(path):
    """What in the file names this machine's user, or None: the file is public once uploaded."""
    if os.environ.get("CI"):  # a runner's home is nobody's
        return None
    home = os.path.expanduser("~").encode()
    with open(path, "rb") as fh:
        body = fh.read()
    for word in (home, os.path.basename(home)):
        if word in body:
            return f"{body.count(word)} times {word.decode()}"
    return None


def oldest_system():
    """`(the Ubuntu version offered builds have to run on, the one here)`."""
    with open(os.path.join(ROOT, ".github", "workflows", "tools-build.yml"), encoding="utf-8") as fh:
        stated = re.search(r"^  loft:\n(?:    .*\n)*?    runs-on: ubuntu-([0-9.]+)$", fh.read(), re.M)
    try:
        with open("/etc/os-release", encoding="utf-8") as fh:
            here = dict(line.rstrip().replace('"', "").split("=", 1) for line in fh if "=" in line)
    except OSError:
        here = {}
    return stated[1], here.get("VERSION_ID") if here.get("ID") == "ubuntu" else None


def too_new(path):
    """Why the program or library at `path` does not start with this system's C library, or `None`.
    Read from the names of the versions it asks for."""
    has = tuple(map(int, os.confstr("CS_GNU_LIBC_VERSION").split()[1].split(".")))
    with open(path, "rb") as fh:
        asked = {tuple(map(int, v.split(b"."))) for v in re.findall(rb"GLIBC_(\d+\.\d+)", fh.read())}
    newest = max(asked, default=has)
    return f"it asks for glibc {'.'.join(map(str, newest))}" if newest > has else None


def pack(key, exe, packed):
    """Write the build `key`, whose program is `exe`, to the file `packed`: why it is not to be
    offered, or `None`."""
    if key.startswith("loft-"):
        with open(exe, "rb") as src, gzip.GzipFile(packed, "wb", 9, mtime=0) as dst:
            shutil.copyfileobj(src, dst)
        why = private(exe)
        return f"it holds {why}" if why else too_new(exe)
    top = os.path.dirname(exe)
    # Not the `.loft/` a tool that ran leaves beside itself (its log).
    names = [n for n in sorted(os.listdir(top)) if n != scratch.MANIFEST and os.path.isfile(os.path.join(top, n))]
    for n in names:
        why = private(os.path.join(top, n))
        if why:
            return f"{n} holds {why}"
        why = too_new(os.path.join(top, n))
        if why:
            return f"{n}: {why}"
    with tarfile.open(packed, "w:gz", compresslevel=9) as tar:
        for n in names:
            tar.add(os.path.join(top, n), n)
    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(packed) as tar:
            tar.extractall(tmp, filter="data")
        if why := _no_start(os.path.join(tmp, os.path.basename(exe))):
            return f"it does not start from an empty directory: {why}"
    return None


def candidates(loft, only):
    """`(key, file)` of each build this checkout holds."""
    check_loft(loft)
    if only in (None, "loft"):
        yield f"loft-{scratch.source_stamp(ROOT)}", loft
    for name in scratch.tools():
        if only in (None, name):
            yield from ((key, exe) for key, exe in scratch.local_builds(ROOT, loft, name) if os.path.isfile(exe))


def replace(name, packed, o, head):
    """Upload the file `packed` of the tool `name`, where there is one, in the place of the one before."""
    if o.only not in (None, name) or not os.path.isfile(packed):
        return
    said = f"{os.path.basename(packed)}: {os.path.getsize(packed) >> 20} MB"
    if o.dry_run:
        print(f"{said}, would be uploaded")
        return
    try:
        out_of(["gh", "release", "upload", TAG, packed, "-R", REPO, "--clobber"])
        print(f"{said}, uploaded for {head[:10]}", flush=True)
    except Refused as e:  # the tool itself is offered: no failed build
        print(f"{said}, not uploaded: {e}", flush=True)


def prune(days, dry_run):
    """Remove what was uploaded more than `days` ago: GitHub holds 1,000 files in one release, and refuses
    the next.  It runs ahead of a pass's builds, so a tool that did not change since is built again there."""
    there = json.loads(out_of(["gh", "release", "view", TAG, "-R", REPO, "--json", "assets"]))["assets"]
    limit = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=days)
    old = [a["name"] for a in there if datetime.datetime.fromisoformat(a["createdAt"].replace("Z", "+00:00")) < limit]
    for name in old:
        if dry_run:
            print(f"{name}: would be removed")
            continue
        try:
            out_of(["gh", "release", "delete-asset", TAG, name, "-R", REPO, "--yes"])
        except Refused as e:  # gone already, or left for the next pass
            print(f"{name}: not removed: {e}", flush=True)
    print(f"{len(there)} files offered, {len(old)} of them older than {days} days")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--prune", type=int, metavar="DAYS")
    ap.add_argument("--ready", action="store_true")
    ap.add_argument("--offered", choices=("loft",))
    ap.add_argument("--get-loft", metavar="FILE")
    ap.add_argument("--build", choices=tuple(scratch.tools()))
    ap.add_argument("--only", choices=("loft", *scratch.tools()))
    o = ap.parse_args()
    if o.ready:
        return ready(os.path.abspath(o.loft))
    if o.offered:
        return 0 if is_offered(f"loft-{scratch.source_stamp(ROOT)}") else 1
    if o.get_loft:
        return 0 if get_loft(os.path.abspath(o.get_loft)) else sys.exit("no loft is offered for these sources")
    if o.build:
        return build(o.build, os.path.abspath(o.loft))
    if o.prune:
        return prune(o.prune, o.dry_run)
    if out_of(["git", "status", "--porcelain", "--untracked-files=no"]).strip():
        sys.exit("uncommitted changes: a build is offered for a pushed commit only")
    head = out_of(["git", "rev-parse", "HEAD"]).strip()
    if not out_of(["git", "branch", "-r", "--contains", head]).strip():
        sys.exit(f"{head[:10]} is not pushed")
    oldest, here = oldest_system()
    if here != oldest and not o.dry_run:
        sys.exit(f"a build is offered from Ubuntu {oldest}, the oldest system it has to run on, where it is tested")
    there = json.loads(out_of(["gh", "release", "view", TAG, "-R", REPO, "--json", "assets"]))["assets"]
    names = {a["name"] for a in there}
    for name in scratch.tools():
        replace(name, objects_file(name), o, head)  # first: a build beside this one waits for none
    refused, held = 0, set()
    with tempfile.TemporaryDirectory() as tmp:
        for key, exe in candidates(os.path.abspath(o.loft), o.only):
            asset = asset_of(key)
            if asset in names:
                print(f"{key}: offered already")
                continue
            packed = os.path.join(tmp, asset)
            name = os.path.basename(exe)
            fails = name in scratch.tools() and tool_tests.report(name, exe, o.loft)
            why = "its tests fail" if fails else pack(key, exe, packed)
            if why:
                print(f"{key}: refused, {why}")
                refused = 1
                held.add(name)
                continue
            if o.dry_run:
                print(f"{key}: would be uploaded")
                continue
            try:
                out_of(["gh", "release", "upload", TAG, packed, "-R", REPO])
            except Refused:
                if not is_offered(key):  # else another run offered the same content first
                    raise
            print(f"{key}: uploaded, {os.path.getsize(packed) >> 20} MB, for {head[:10]}")
            table = times_file(key)
            if os.path.isfile(table) and os.path.basename(table) not in names:
                try:
                    out_of(["gh", "release", "upload", TAG, table, "-R", REPO])
                    print(f"{key}: its times uploaded")
                except Refused as e:  # a figure lost is no failed build
                    print(f"{key}: its times were not uploaded: {e}")
    for name in scratch.tools():
        if name not in held:
            replace(name, state_file(name), o, head)
    return refused


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (Refused, OSError) as e:
        sys.exit(f"lil_tools_publish: {e}")
