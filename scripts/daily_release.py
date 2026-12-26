#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Put the builds of a commit of main on the public pre-release `daily`.

    scripts/daily_release.py --dir DIR            # DIR/<target>/ holds what each system built
    scripts/daily_release.py --dir DIR --dry-run  # say what would be replaced, change nothing

`daily-build.yml` runs it after a push to main, never for a pull request.  Every name is fixed, so
a link stays the same from build to build.  Per target:

    loft-<target>.zip             the bundle, as a release has it
    loft-<target>.zip.sha256      its checksum
    loft-runtime-<target>.tar.gz  the binary and the standard library alone, where it is built
    loft-<target>.txt             commit, build time, stamp of the sources, checksum of each file

A target whose build failed has no directory here and keeps the files it had, with the commit its
`.txt` names.  A target that already holds a commit after this one is left alone, so a run that ends
late takes nothing back.

GitHub replaces one file at a time.  The new files are uploaded under another name first and then
renamed one after the other, the `.txt` last, so for a few seconds a target can hold files of two
commits, or miss one.  A reader compares the checksum it downloaded with the file and asks again
when they differ (`install.sh --daily`, `lil_tools_fetch.py`).

Exit: 0 done or nothing newer, 1 an error.
"""
import argparse
import datetime
import glob
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "selfhost", "bench"))
import scratch  # noqa: E402

REPO = "loft-lang/loft"
TAG = "daily"
NEW = "new."  # the start of a name while its file is not in place yet
TITLE = "Daily build (not a release)"
NOTES = """The newest build of `main` for every system, made after each merge. **Not a release:** it has \
not been through the release checklist. For anything you depend on, take the latest release.

- `loft-<system>.zip` is all you need: unpack it and run `bin/loft`. The Linux build runs on any \
system with glibc 2.28 or newer.
- `loft-<system>.txt` names the commit each file was built from, and when.
- `loft-<system>.zip.sha256` is the checksum. If it differs from your download, the build was being \
replaced at that moment: download both again.
- `loft-runtime-<system>.tar.gz` is the program and its standard library alone.
"""


def out_of(cmd):
    p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True)
    if p.returncode:
        raise SystemExit(f"daily_release: {' '.join(cmd[:4])}: {(p.stderr or p.stdout).strip()[:300]}")
    return p.stdout


def sha256(path):
    with open(path, "rb") as fh:
        return hashlib.file_digest(fh, "sha256").hexdigest()


def gather(top, target, commit, stamp, to):
    """The files of `target` under their fixed names in the directory `to`, its `.txt` last."""
    found = glob.glob(os.path.join(top, "**", f"loft-*{target}.zip"), recursive=True)
    if len(found) != 1:
        raise SystemExit(f"daily_release: {target}: {len(found)} bundles in {top}, one is expected")
    names = [f"loft-{target}.zip"]
    shutil.copyfile(found[0], os.path.join(to, names[0]))
    for path in glob.glob(os.path.join(top, "**", f"loft-runtime-{target}.tar.gz"), recursive=True):
        names.append(os.path.basename(path))
        shutil.copyfile(path, os.path.join(to, names[-1]))
    sums = [(sha256(os.path.join(to, n)), n) for n in names]
    with open(os.path.join(to, names[0] + ".sha256"), "w", encoding="utf-8", newline="\n") as fh:
        fh.write(f"{sums[0][0]}  {names[0]}\n")
    now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    with open(os.path.join(to, f"loft-{target}.txt"), "w", encoding="utf-8", newline="\n") as fh:
        fh.write(f"commit: {commit}\nbuilt: {now}\nsources: {stamp}\n")
        fh.writelines(f"sha256: {digest}  {name}\n" for digest, name in sums)
    return [*names, names[0] + ".sha256", f"loft-{target}.txt"]


def after(commit, other):
    """Whether `other` is `commit` or holds it.  A commit this clone does not have is not after it."""
    return subprocess.run(["git", "merge-base", "--is-ancestor", commit, other],
                          cwd=ROOT, capture_output=True).returncode == 0


class Release:
    """The pre-release `daily`, through `gh`."""

    def __init__(self):
        p = subprocess.run(["gh", "api", f"repos/{REPO}/releases/tags/{TAG}"], capture_output=True, text=True)
        if p.returncode and "404" not in p.stderr + p.stdout:
            raise SystemExit(f"daily_release: {p.stderr.strip()[:300]}")
        self.there = not p.returncode
        told = json.loads(p.stdout) if self.there else {"assets": [], "body": NOTES}
        self.assets = {a["name"]: a["id"] for a in told["assets"]}
        self.stale = told["body"].replace("\r\n", "\n").strip() != NOTES.strip()

    def commit(self, target):
        """The commit the files of `target` are from, or `None`."""
        name = f"loft-{target}.txt"
        if name not in self.assets:
            return None
        text = out_of(["gh", "release", "download", TAG, "-R", REPO, "-p", name, "-O", "-"])
        said = re.search(r"^commit: ([0-9a-f]{40})$", text, re.M)
        return said and said[1]

    def create(self, commit):
        out_of(["gh", "release", "create", TAG, "-R", REPO, "--target", commit, "--prerelease", "--latest=false",
                "--title", TITLE, "--notes", NOTES])

    def drop(self, name):
        out_of(["gh", "api", "-X", "DELETE", f"repos/{REPO}/releases/assets/{self.assets.pop(name)}"])

    def put(self, where, names):
        """Upload `names` of the directory `where`, then let them take the places of the old ones."""
        for name in names:
            if NEW + name in self.assets:  # a run that was stopped left it
                self.drop(NEW + name)
        for name in names:
            os.rename(os.path.join(where, name), os.path.join(where, NEW + name))
        out_of(["gh", "release", "upload", TAG, "-R", REPO, *(os.path.join(where, NEW + n) for n in names)])
        ids = {a["name"]: a["id"]
               for a in json.loads(out_of(["gh", "api", f"repos/{REPO}/releases/tags/{TAG}"]))["assets"]}
        for name in names:
            if name in self.assets:
                self.drop(name)
            out_of(["gh", "api", "-X", "PATCH", f"repos/{REPO}/releases/assets/{ids[NEW + name]}", "-f", f"name={name}"])
            self.assets[name] = ids[NEW + name]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--dir", required=True, help="one directory per target that was built")
    ap.add_argument("--dry-run", action="store_true")
    o = ap.parse_args()
    commit, stamp = out_of(["git", "rev-parse", "HEAD"]).strip(), scratch.source_stamp(ROOT)
    if not o.dry_run and not after(commit, "origin/main"):
        raise SystemExit(f"daily_release: {commit[:10]} is not on main")
    targets = sorted(d for d in os.listdir(o.dir) if os.path.isdir(os.path.join(o.dir, d)))
    if not targets:
        print("nothing was built: every target keeps the files it has")
        return 0
    release = Release()
    if not o.dry_run and not release.there:
        release.create(commit)
    elif not o.dry_run and release.stale:
        out_of(["gh", "release", "edit", TAG, "-R", REPO, "--notes", NOTES])
    for target in targets:
        old = release.commit(target)
        if old and after(commit, old):
            print(f"{target}: left alone, it holds {old[:10]}, which is this commit or a later one")
            continue
        with tempfile.TemporaryDirectory() as tmp:
            names = gather(os.path.join(o.dir, target), target, commit, stamp, tmp)
            if not o.dry_run:
                release.put(tmp, names)
        print(f"{target}: {'would be' if o.dry_run else 'is'} {commit[:10]}, was {old[:10] if old else 'empty'}: {', '.join(names)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
