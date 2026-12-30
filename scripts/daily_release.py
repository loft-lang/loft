#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The daily release: the build of main after the first merge of a day (UTC).

    scripts/daily_release.py --dir DIR            # DIR/<target>/ holds what each system built
    scripts/daily_release.py --dir DIR --dry-run  # say what would be put there, change nothing
    scripts/daily_release.py --mark               # version and first=yes|no of HEAD, and its tag
    scripts/daily_release.py --plan 7             # the commit each of the last 7 days has

`daily-build.yml` runs it after a push to main, never for a pull request.  A build is named after
the day of its commit, `<YYYY.M of the last release>.<yyyymmdd>` (`build.rs`), so a day has one
daily: the commit whose parent on main is of an earlier day.  A later merge of that day changes
nothing here.  The files go to two places:

`daily-<version>`, a pre-release of its own.  Its files are never replaced.  A system whose build
failed, or never got a machine, is missing until that job is started again, and the text of the page
names it until then; its tag names that commit, and no other one is let in.

`daily`, a pre-release whose links stay the same: the files of the newest daily, byte for byte.  A
system that daily misses keeps the files it had, and the text names it and their version.  A target that already holds a commit after this
one is left alone, so a run that ends late takes nothing back.

Both have the same names, per target:

    loft-<target>.zip             the bundle, as a release has it
    loft-<target>.zip.sha256      its checksum
    loft-runtime-<target>.tar.gz  the binary and the standard library alone, where it is built
    loft-<target>.txt             commit, version, build time, stamp of the sources, checksums

The `.txt` comes last: a target that has it is complete.  On `daily` GitHub replaces one file at a
time.  The new files are uploaded under another name first and then renamed one after the other, so
for a few seconds a target can hold files of two commits, or miss one.  A reader compares the
checksum it downloaded with the file and asks again when they differ (`install.sh --daily`,
`lil_tools_fetch.py`).

Exit: 0 done or nothing to do, 1 an error.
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
# What a daily holds when every build ended (the targets of `daily-build.yml`), as its text names them.
SYSTEMS = {"x86_64-unknown-linux-gnu": "Linux (x86_64)", "aarch64-apple-darwin": "macOS (Apple silicon)",
           "x86_64-pc-windows-msvc": "Windows (x86_64)"}
FILES = """- `loft-<system>.zip` is all you need: unpack it and run `bin/loft`. The Linux build runs on any \
system with glibc 2.28 or newer.
- `loft-<system>.txt` names the version and the commit each file was built from, and when.
- `loft-runtime-<system>.tar.gz` is the program and its standard library alone.
- `loft-<system>.zip.sha256` is the checksum."""
NOTES = f"""The newest daily build of `main`: made after the first merge of a day (UTC). **Not a release:** it \
has not been through the release checklist. For anything you depend on, take the latest release.

These links stay the same and always give the newest daily build. Each daily build also has a page of \
its own, named after its version, whose files never change.

{FILES} If it differs from your download, the build was being replaced at that moment: download both again.
"""
DAY_NOTES = """The build of `main` after its first merge of {day} (UTC), commit {commit}. **Not a release:** it has \
not been through the release checklist. For anything you depend on, take the latest release.

`loft --version` says {version}. The files on this page are never replaced.

{files}
"""


def out_of(cmd):
    p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True)
    if p.returncode:
        raise SystemExit(f"daily_release: {' '.join(cmd[:4])}: {(p.stderr or p.stdout).strip()[:300]}")
    return p.stdout


def sha256(path):
    with open(path, "rb") as fh:
        return hashlib.file_digest(fh, "sha256").hexdigest()


def git(*args):
    p = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, env={**os.environ, "TZ": "UTC"})
    return p.stdout.strip() if p.returncode == 0 else ""


def day_of(commit):
    """The day `commit` was made, `yyyymmdd` in UTC, as `build.rs` counts it."""
    return git("log", "-1", "--format=%cd", "--date=format-local:%Y%m%d", commit)


def first_of_day(commit):
    """Whether `commit` is the first of its day on the line of main."""
    return day_of(commit) != day_of(f"{commit}^")


def version_of(commit):
    """What a loft built from `commit` answers.  The base is the last release BEFORE the commit, so a
    release tag put on the commit itself, during the build or after it, does not change the name."""
    base = git("describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", f"{commit}^")
    found = re.match(r"v(\d+\.\d+)\.", base)
    if not found:
        raise SystemExit(f"daily_release: no release tag before {commit[:10]}: fetch the tags and the history")
    return f"{found[1]}.{day_of(commit)}"


def plan(days, tip="origin/main"):
    """A line per merge of the last `days` days: the daily it makes, or that its day has one."""
    since = (datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=days)).strftime("%Y-%m-%dT00:00:00Z")
    for commit in git("log", "--first-parent", "--reverse", f"--since={since}", "--format=%H", tip).split():
        told = git("log", "-1", "--format=%cd %h %s", "--date=format-local:%Y-%m-%d %H:%M", commit)
        print(f"{'daily-' + version_of(commit) if first_of_day(commit) else 'the day has one':24} {told[:100]}")


def tag_commit(tag):
    """The commit `tag` names on GitHub, or `None`."""
    p = subprocess.run(["gh", "api", f"repos/{REPO}/git/ref/tags/{tag}"], capture_output=True, text=True)
    if p.returncode:
        if "404" in p.stderr + p.stdout:
            return None
        raise SystemExit(f"daily_release: {p.stderr.strip()[:300]}")
    return json.loads(p.stdout)["object"]["sha"]


def free_or_ours(tag, commit):
    """Whether `tag` is there already, for `commit`.  One of another commit is an error."""
    holds = tag_commit(tag)
    if holds not in (None, commit):
        raise SystemExit(f"daily_release: {tag} is the build of {holds[:10]}, not of {commit[:10]}")
    return holds is not None


def mark(commit, dry_run):
    """Print what `daily-build.yml` needs to know of `commit`, and tag it where it makes a daily.

    The tag is made before the build: GitHub refuses a workflow's token a tag on a commit whose
    workflow files differ from the newest main, which a later merge can bring about."""
    first, version = first_of_day(commit), version_of(commit)
    tag = f"{TAG}-{version}"
    if first and not dry_run and not free_or_ours(tag, commit):
        out_of(["gh", "api", f"repos/{REPO}/git/refs", "-f", f"ref=refs/tags/{tag}", "-f", f"sha={commit}"])
    print(f"version={version}\nfirst={'yes' if first else 'no'}")


def gather(top, target, commit, version, stamp, to):
    """The files of `target` under their fixed names in the directory `to`, its `.txt` last."""
    found = glob.glob(os.path.join(top, "**", f"loft-{version}-{target}.zip"), recursive=True)
    if len(found) != 1:
        raise SystemExit(f"daily_release: {target}: {len(found)} bundles of {version} in {top}, one is expected")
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
        fh.write(f"commit: {commit}\nversion: {version}\nbuilt: {now}\nsources: {stamp}\n")
        fh.writelines(f"sha256: {digest}  {name}\n" for digest, name in sums)
    return [*names, names[0] + ".sha256", f"loft-{target}.txt"]


def after(commit, other):
    """Whether `other` is `commit` or holds it.  A commit this clone does not have is not after it."""
    return subprocess.run(["git", "merge-base", "--is-ancestor", commit, other],
                          cwd=ROOT, capture_output=True).returncode == 0


class Release:
    """The pre-release `tag`, through `gh`."""

    def __init__(self, tag, title, notes):
        self.tag, self.title, self.notes = tag, title, notes
        p = subprocess.run(["gh", "api", f"repos/{REPO}/releases/tags/{tag}"], capture_output=True, text=True)
        if p.returncode and "404" not in p.stderr + p.stdout:
            raise SystemExit(f"daily_release: {p.stderr.strip()[:300]}")
        self.there = not p.returncode
        told = json.loads(p.stdout) if self.there else {"assets": [], "body": ""}
        self.assets = {a["name"]: a["id"] for a in told["assets"]}
        self.body = told["body"] or ""

    def about(self, target, what):
        """What the `.txt` of `target` says of `what`, or `None` where the target is not complete."""
        name = f"loft-{target}.txt"
        if name not in self.assets:
            return None
        text = out_of(["gh", "release", "download", self.tag, "-R", REPO, "-p", name, "-O", "-"])
        said = re.search(rf"^{what}: (\S+)$", text, re.M)
        return said and said[1]

    def ready(self, commit):
        """Make the release where it is not there yet."""
        if not self.there:
            out_of(["gh", "release", "create", self.tag, "-R", REPO, "--target", commit, "--prerelease",
                    "--latest=false", "--title", self.title, "--notes", self.notes])
            self.there, self.body = True, self.notes

    def say(self, *more):
        """Give the release its text, and after it the lines `more`."""
        text = "\n".join([self.notes, *more]).strip()
        if self.body.replace("\r\n", "\n").strip() != text:
            out_of(["gh", "release", "edit", self.tag, "-R", REPO, "--notes", text])
            self.body = text

    def upload(self, where, names):
        out_of(["gh", "release", "upload", self.tag, "-R", REPO, *(os.path.join(where, n) for n in names)])
        self.assets.update(dict.fromkeys(names))  # there now; its number is asked for where it is needed

    def add(self, where, names):
        """The files of a target that is not complete here; the last one says that it is."""
        for name in names:
            if name in self.assets:  # a run that was stopped left it
                self.drop(name)
        self.upload(where, names[:-1])
        self.upload(where, names[-1:])

    def fetch(self, target, to):
        """The files of the complete `target`, in the directory `to`, its `.txt` last."""
        text = f"loft-{target}.txt"
        names = [*(n for n in self.assets if target in n and n != text), text]
        for name in names:
            out_of(["gh", "release", "download", self.tag, "-R", REPO, "-p", name, "-D", to])
        return names

    def drop(self, name):
        out_of(["gh", "api", "-X", "DELETE", f"repos/{REPO}/releases/assets/{self.assets.pop(name)}"])

    def put(self, where, names):
        """Upload `names` of the directory `where`, then let them take the places of the old ones."""
        for name in names:
            if NEW + name in self.assets:  # a run that was stopped left it
                self.drop(NEW + name)
        for name in names:
            os.rename(os.path.join(where, name), os.path.join(where, NEW + name))
        self.upload(where, [NEW + n for n in names])
        ids = {a["name"]: a["id"]
               for a in json.loads(out_of(["gh", "api", f"repos/{REPO}/releases/tags/{self.tag}"]))["assets"]}
        for name in names:
            if name in self.assets:
                self.drop(name)
            out_of(["gh", "api", "-X", "PATCH", f"repos/{REPO}/releases/assets/{ids[NEW + name]}", "-f", f"name={name}"])
            self.assets[name] = ids[NEW + name]


def missing(day):
    """A line per system the day's own release does not have."""
    return [f"**No {name} build:** it did not finish. It is added to this page once that build is run again."
            for target, name in SYSTEMS.items() if f"loft-{target}.txt" not in day.assets]


def behind(newest):
    """A line per system whose files on `daily` are not of the newest day there."""
    held = {}
    for target in SYSTEMS:
        commit = newest.about(target, "commit")  # a `.txt` of before dailies had versions names only that
        held[target] = commit and (newest.about(target, "version") or version_of(commit))
    last = max((v for v in held.values() if v), key=lambda v: v.rpartition(".")[2], default=None)
    return [f"**No {SYSTEMS[target]} build of {last}:** "
            + (f"the files here are still those of {version}." if version else "there are no files for it here yet.")
            for target, version in held.items() if version != last]


def publish(top, targets, commit, dry_run):
    """Put what was built in the directory `top` on the day's own release, then on `daily`."""
    version, stamp = version_of(commit), scratch.source_stamp(ROOT)
    tag = f"{TAG}-{version}"
    free_or_ours(tag, commit)
    when = datetime.datetime.strptime(day_of(commit), "%Y%m%d").strftime("%Y-%m-%d")
    day = Release(tag, f"Daily build {version} (not a release)",
                  DAY_NOTES.format(day=when, commit=commit, version=version, files=FILES))
    newest = Release(TAG, TITLE, NOTES)
    if not dry_run:
        day.ready(commit)
        newest.ready(commit)
    for target in targets:
        with tempfile.TemporaryDirectory() as tmp:
            if f"loft-{target}.txt" in day.assets:
                print(f"{target}: {tag} has its files, they stay")
                names = day.fetch(target, tmp)
            else:
                names = gather(os.path.join(top, target), target, commit, version, stamp, tmp)
                if not dry_run:
                    day.add(tmp, names)
                print(f"{target}: {'would be' if dry_run else 'is'} on {tag}: {', '.join(names)}")
            old = newest.about(target, "commit")
            if old and after(commit, old):
                print(f"{target}: {TAG} left alone, it holds {old[:10]}, which is this commit or a later one")
                continue
            if not dry_run:
                newest.put(tmp, names)
            print(f"{target}: {TAG} {'would be' if dry_run else 'is'} {commit[:10]}, was {old[:10] if old else 'empty'}")
        if not dry_run:  # after each system: a run that is stopped leaves a text that is true
            day.say(*missing(day))
    if not dry_run:
        day.say(*missing(day))
        newest.say(*behind(newest))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    what = ap.add_mutually_exclusive_group(required=True)
    what.add_argument("--dir", help="one directory per target that was built")
    what.add_argument("--mark", action="store_true", help="name HEAD's build, and tag it where it is a daily")
    what.add_argument("--plan", type=int, metavar="DAYS", help="which commit each of the last DAYS days has")
    ap.add_argument("--dry-run", action="store_true")
    o = ap.parse_args()
    if o.plan is not None:
        plan(o.plan)
        return 0
    commit = out_of(["git", "rev-parse", "HEAD"]).strip()
    if not o.dry_run and not after(commit, "origin/main"):
        raise SystemExit(f"daily_release: {commit[:10]} is not on main")
    if o.mark:
        mark(commit, o.dry_run)
        return 0
    if not first_of_day(commit):
        print(f"{commit[:10]} is not the first merge of its day: the daily of that day stays")
        return 0
    targets = sorted(d for d in os.listdir(o.dir) if os.path.isdir(os.path.join(o.dir, d)))
    if not targets:
        print("nothing was built: the day has no daily until this run is started again")
        return 0
    publish(o.dir, targets, commit, o.dry_run)
    return 0


if __name__ == "__main__":
    sys.exit(main())
