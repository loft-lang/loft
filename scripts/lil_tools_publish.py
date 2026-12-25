#!/usr/bin/env python3
"""Offer checked Linux builds of loft and the loft-in-loft check tools to every machine.

    scripts/lil_tools_publish.py              upload what this checkout has built, by its key
    scripts/lil_tools_publish.py --dry-run    say what would be uploaded
    scripts/lil_tools_publish.py --prune 14   also remove files uploaded more than 14 days ago

What `.github/workflows/tools-build.yml` runs, one machine per tool (NAME: loft, lil_elab,
lil_middle, lil_vm or cgen):

    scripts/lil_tools_publish.py --offered loft     exit 0 when loft for these sources is offered
    scripts/lil_tools_publish.py --get-loft FILE    download that loft
    scripts/lil_tools_publish.py --build NAME       build one tool, unless it is offered already
    scripts/lil_tools_publish.py --only NAME        upload one

The files go to the `tools` pre-release of the loft repository, which is no release of loft: its
files are replaced as the integration branch moves.  Each is named for what it was built from,
`<tool>-<key>-linux-x86_64.gz`: a tool's key is `scratch.tool_digest`, loft's is the stamp of its
sources (`build.rs`, `source_stamp`).  One name is one content, so a file that is there already is
never replaced.  Run it after the checks of the joined tree passed: being listed says checked.

Refused: a checkout with uncommitted changes, a commit that is not pushed, a compiler built from
other sources, and a file that names the home directory it was built in.
"""
import argparse
import datetime
import gzip
import json
import os
import shutil
import sys
import tempfile
import urllib.error
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lil_tools_fetch as fetch  # noqa: E402
from lil_tools_fetch import ROOT, REPO, TOOLS, out_of, scratch  # noqa: E402

TAG = "tools"
ENV = {"LOFT_NO_WARNINGS": "1"}


def asset_of(key):
    return f"{key}-linux-x86_64.gz"


def url_of(key):
    return f"https://github.com/{REPO}/releases/download/{TAG}/{asset_of(key)}"


def is_offered(key):
    """Asked of the public address, so a build needs no token."""
    try:
        with urllib.request.urlopen(urllib.request.Request(url_of(key), method="HEAD"), timeout=30):
            return True
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return False
        raise


def get_loft(dest):
    os.makedirs(os.path.dirname(os.path.abspath(dest)), exist_ok=True)
    with urllib.request.urlopen(url_of(f"loft-{fetch.source_stamp()}"), timeout=60) as src:
        with gzip.GzipFile(fileobj=src) as body, open(dest, "wb") as dst:
            shutil.copyfileobj(body, dst)
    os.chmod(dest, 0o755)


def key_of(name, loft, ship):
    env = {**ENV, **({"LOFT_C_SPLIT_SHIP": "1"} if ship else {})}
    return f"{name}-" + scratch.tool_digest(ROOT, loft, os.path.join(ROOT, TOOLS[name][0]), env, ship=ship,
                                            split_ship=ship, libs=scratch.selfhost_lib_dirs(ROOT))[:16]


def check_loft(loft):
    stamp = fetch.source_stamp()
    if f"|{stamp}/" not in scratch.loft_compiler_identity(ROOT, loft):
        sys.exit(f"{loft} was not built from this checkout's sources")
    return stamp


def build(name, loft):
    check_loft(loft)
    src, _, ship = TOOLS[name]
    key = key_of(name, loft, ship)
    if is_offered(key):
        print(f"{key}: offered already, not built")
        return
    exe = scratch.cached_tool(ROOT, loft, os.path.join(ROOT, src), ENV, ship=ship, split_ship=ship,
                              libs=scratch.selfhost_lib_dirs(ROOT), timeout=3600)
    if os.path.basename(os.path.dirname(exe)) != key:
        sys.exit(f"{exe} was built under another key than {key}")
    print(f"{key}: built")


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


def candidates(loft, only):
    """`(key, file)` of each build this checkout holds."""
    stamp = check_loft(loft)
    if only in (None, "loft"):
        yield f"loft-{stamp}", loft
    for name in TOOLS:
        for ship in (False, True) if only in (None, name) else ():
            key = key_of(name, loft, ship)
            exe = os.path.join(fetch.cache_base(), key, name)
            if os.path.isfile(exe):
                yield key, exe


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--prune", type=int, metavar="DAYS")
    ap.add_argument("--offered", choices=("loft",))
    ap.add_argument("--get-loft", metavar="FILE")
    ap.add_argument("--build", choices=tuple(TOOLS))
    ap.add_argument("--only", choices=("loft", *TOOLS))
    o = ap.parse_args()
    if o.offered:
        return 0 if is_offered(f"loft-{fetch.source_stamp()}") else 1
    if o.get_loft:
        return get_loft(o.get_loft)
    if o.build:
        return build(o.build, os.path.abspath(o.loft))
    if out_of(["git", "status", "--porcelain", "--untracked-files=no"]).strip():
        sys.exit("uncommitted changes: a build is offered for a pushed commit only")
    head = out_of(["git", "rev-parse", "HEAD"]).strip()
    if not out_of(["git", "branch", "-r", "--contains", head]).strip():
        sys.exit(f"{head[:10]} is not pushed")
    there = json.loads(out_of(["gh", "release", "view", TAG, "-R", REPO, "--json", "assets"]))["assets"]
    names = {a["name"] for a in there}
    refused = 0
    with tempfile.TemporaryDirectory() as tmp:
        for key, exe in candidates(os.path.abspath(o.loft), o.only):
            asset = asset_of(key)
            if asset in names:
                print(f"{key}: offered already")
                continue
            why = private(exe)
            if why:
                print(f"{key}: refused, it holds {why}")
                refused = 1
                continue
            if o.dry_run:
                print(f"{key}: would be uploaded")
                continue
            packed = os.path.join(tmp, asset)
            with open(exe, "rb") as src, gzip.GzipFile(packed, "wb", 9, mtime=0) as dst:
                shutil.copyfileobj(src, dst)
            try:
                out_of(["gh", "release", "upload", TAG, packed, "-R", REPO])
            except RuntimeError:
                if not is_offered(key):  # else another run offered the same content first
                    raise
            print(f"{key}: uploaded, {os.path.getsize(packed) >> 20} MB, for {head[:10]}")
    if o.prune:
        limit = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=o.prune)
        for a in there:
            if datetime.datetime.fromisoformat(a["createdAt"].replace("Z", "+00:00")) < limit:
                print(f"{a['name']}: {'would be ' if o.dry_run else ''}removed, older than {o.prune} days")
                if not o.dry_run:
                    out_of(["gh", "release", "delete-asset", TAG, a["name"], "-R", REPO, "--yes"])
    return refused


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, OSError) as e:
        sys.exit(f"lil_tools_publish: {e}")
