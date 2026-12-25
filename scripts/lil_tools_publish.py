#!/usr/bin/env python3
"""Offer checked Linux builds of loft and the loft-in-loft check tools to every machine.

    scripts/lil_tools_publish.py              upload what this checkout has built, by its key
    scripts/lil_tools_publish.py --dry-run    say what would be uploaded
    scripts/lil_tools_publish.py --prune 14   also remove files uploaded more than 14 days ago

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

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lil_tools_fetch as fetch  # noqa: E402
from lil_tools_fetch import ROOT, REPO, TOOLS, out_of, scratch  # noqa: E402

TAG = "tools"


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


def candidates(loft):
    """`(asset name, file)` of each build this checkout holds."""
    stamp = fetch.source_stamp()
    if f"|{stamp}/" not in scratch.loft_compiler_identity(ROOT, loft):
        sys.exit(f"{loft} was not built from this checkout's sources")
    yield f"loft-{stamp}", loft
    libs = scratch.selfhost_lib_dirs(ROOT)
    for name, (src, _, _) in TOOLS.items():
        for ship in (False, True):
            env = {"LOFT_NO_WARNINGS": "1", **({"LOFT_C_SPLIT_SHIP": "1"} if ship else {})}
            key = scratch.tool_digest(ROOT, loft, os.path.join(ROOT, src), env, ship=ship, split_ship=ship,
                                      libs=libs)[:16]
            exe = os.path.join(fetch.cache_base(), f"{name}-{key}", name)
            if os.path.isfile(exe):
                yield f"{name}-{key}", exe


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--prune", type=int, metavar="DAYS")
    o = ap.parse_args()
    if out_of(["git", "status", "--porcelain", "--untracked-files=no"]).strip():
        sys.exit("uncommitted changes: a build is offered for a pushed commit only")
    head = out_of(["git", "rev-parse", "HEAD"]).strip()
    if not out_of(["git", "branch", "-r", "--contains", head]).strip():
        sys.exit(f"{head[:10]} is not pushed")
    there = json.loads(out_of(["gh", "release", "view", TAG, "-R", REPO, "--json", "assets"]))["assets"]
    names = {a["name"] for a in there}
    refused = 0
    with tempfile.TemporaryDirectory() as tmp:
        for key, exe in candidates(os.path.abspath(o.loft)):
            asset = f"{key}-linux-x86_64.gz"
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
            out_of(["gh", "release", "upload", TAG, packed, "-R", REPO])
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
