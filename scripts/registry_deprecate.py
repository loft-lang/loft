#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Mark the registry releases this loft cannot build: DEPRECATED, or LIMITED to the lofts that can.

A deprecated release is held — an exact pin or a lock still resolves it, and it stays
downloadable — but no range lands on it, and building it is refused with the cure
(`registry_index::Version::deprecated`; PKG_REGISTRY.md § Deprecation).  That holds for every
loft, so it is for a release no supported loft builds.  One that a numbered release still builds
gets an upper limit on its `loft` range instead: it installs there, and a newer loft skips it.
What this script reads from the release itself:

- its native part is Rust only (`[native] crate` and no C part: no `[c]` shim, no prebuilt
  library, no component), which no supported loft builds: deprecated;
- its source writes a drop hook as `fn OpDrop`, which loft refuses (`hook-written-as-fn`) from
  `HOOK_REFUSED_FROM` on, so there no program that uses the release compiles: limited to the
  lofts before it, or deprecated where the release asks for a newer one.  Only the sources a
  dependant compiles are read (`src/`), not the release's tests.

A DEPENDANT of a deprecated release is not inferred deprecated: when nothing in its range's API
line is left, the range resolves to the newest release (@C166), and whether it works there is a
test result (registry validation), not something the line can say — drawing 0.5.0, whose graphics
line is all Rust-only, passes on graphics 0.12.1.

Usage:  registry_deprecate.py <index.json> [--write] [--manifests DIR] [--only PKG]
        registry_deprecate.py --self-test

Reads each release's `loft.toml` and sources from the local registry cache (`~/.loft/registry`) or from
its tarball (downloaded once into `--manifests`, default a temp directory), prints what it
would mark and why, and with `--write` writes the `deprecated` reasons and the limits into `index.json`
(two-space JSON, as the registry keeps it).  The registry PR it becomes is signed by the
maintainer: `scripts/registry-sign.sh --pr <N>`.
"""

import io
import json
import os
import re
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

RUST_ONLY = "its native part is Rust only, which loft does not build"
HOOK_AS_FN = "it writes a drop hook as `fn OpDrop`, which loft refuses"
# The first loft that refuses `fn OpDrop`.
HOOK_REFUSED_FROM = "2026.12.20261210"
UNREAD = []  # releases whose files could not be read: reported, never deprecated


def _key(v):
    return tuple(int(n) for n in re.findall(r"\d+", v))


def satisfies(version, constraint):
    """`registry_index::satisfies`, for the forms the index uses."""
    c = constraint.strip()
    if not c or c == "*":
        return True
    if "," in c:
        return all(satisfies(version, p) for p in c.split(","))
    v = _key(version)
    for op in (">=", "<=", ">", "<"):
        if c.startswith(op):
            b = _key(c[len(op):])
            return {">=": v >= b, "<=": v <= b, ">": v > b, "<": v < b}[op]
    if c[0] in "^~":
        parts = _key(c[1:]) + (0, 0)
        lo, hi = parts[:3], (parts[0], parts[1] + 1, 0)
        return lo <= v + (0,) * (3 - len(v)) < hi
    return v == _key(c.lstrip("="))


def line_floor(constraint):
    """`registry_index::api_line_floor`: the lower bound of `>=`, `^` or `~`."""
    if re.fullmatch(r"\s*=?\s*[\d.]+\s*", constraint):
        return None
    for part in constraint.split(","):
        m = re.fullmatch(r"\s*(?:>=|\^|~)\s*([\d.]+)\s*", part)
        if m:
            return _key(m.group(1))
    return None


def rust_only(manifest):
    """A `[native] crate` with no C part beside it."""
    crate = re.search(r"(?ms)^\[native\][^\[]*?^\s*crate\s*=", manifest)
    c_part = re.search(r"(?m)^\[c\]|^\[\[?components|^\s*prebuilt\s*=", manifest)
    return bool(crate) and not c_part


def hook_as_fn(source):
    """A declaration `fn OpDrop(` in loft source, comments left out."""
    return bool(re.search(r"(?m)^[^/\n\"]*\bfn\s+OpDrop\s*\(", source))


def _package_files(names, sub):
    """`(manifest, sources)` of the package in an archive's `names`: the `loft.toml` under `sub`
    where the archive holds the whole repository, else the one nearest the root (an archive of
    the package alone), and the `.loft` files under its `src/`.  `None` with no manifest."""
    every = [n for n in names if os.path.basename(n) == "loft.toml"]
    tomls = [n for n in every if sub and f"/{n}".endswith(f"/{sub}/loft.toml")] or every
    if not tomls:
        return None
    best = min(tomls, key=lambda n: n.count("/"))
    src = best[:-len("loft.toml")] + "src/"
    return best, sorted(n for n in names if n.startswith(src) and n.endswith(".loft"))


def _read(names, sub, read):
    found = _package_files(names, sub)
    if found is None:
        return None
    text = lambda n: read(n).decode("utf-8", "replace")
    return text(found[0]), "\n".join(text(n) for n in found[1])


def files_of(name, version, entry, cache_dir):
    """The release's `(loft.toml, sources)`: the local registry cache first, else its tarball."""
    local = os.path.expanduser(f"~/.loft/registry/{name}-{version}")
    if os.path.exists(f"{local}/loft.toml"):
        names = [os.path.join(d, f) for d, _, fs in os.walk(local) for f in fs]
        return _read(names, "", lambda n: open(n, "rb").read())
    saved = os.path.join(cache_dir, f"{name}-{version}.json")
    if os.path.exists(saved):
        return tuple(json.load(open(saved, encoding="utf-8")))
    try:
        with urllib.request.urlopen(entry["url"], timeout=120) as r:
            data = r.read()
    except OSError:
        return None
    sub = (entry.get("subpath") or "").strip("/")
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:*") as t:
            got = _read([m.name for m in t.getmembers() if m.isfile()], sub,
                        lambda n: t.extractfile(n).read())
    except tarfile.TarError:
        try:
            with zipfile.ZipFile(io.BytesIO(data)) as z:
                got = _read(z.namelist(), sub, z.read)
        except zipfile.BadZipFile:
            return None
    if got is not None:
        with open(saved, "w", encoding="utf-8") as f:
            json.dump(got, f)
    return got


def deprecations(packages, files):
    """{(name, version): reason} for every release to deprecate.  `files(name, version)`
    answers a release's `(loft.toml, sources)`, or `None`."""
    out = {}
    for name, pkg in packages.items():
        yanked = set(pkg.get("yanked") or []) if isinstance(pkg.get("yanked"), list) else set()
        for v in pkg["versions"]:
            if v in yanked or "-" in v:
                continue
            got = files(name, v)
            if got is None:
                UNREAD.append(f"{name}@{v}")
            elif rust_only(got[0]):
                out[(name, v)] = RUST_ONLY
            elif hook_as_fn(got[1]):
                out[(name, v)] = HOOK_AS_FN
    return out


def limited(entry):
    """The `loft` range of a release whose hook a newer loft refuses, with its upper limit; `None`
    where it asks for a loft from `HOOK_REFUSED_FROM` on, so that no loft builds it."""
    have = (entry.get("loft") or "").strip()
    floor = line_floor(have)
    if floor is not None and floor >= _key(HOOK_REFUSED_FROM):
        return None
    return have if "<" in have else ", ".join(filter(None, [have, f"<{HOOK_REFUSED_FROM}"]))


def split(packages, found):
    """`(deprecated, limits)`: the reasons to write, and the new `loft` ranges.  A release that is
    limited already is in neither."""
    dead, limits = {}, {}
    for (n, v), why in found.items():
        entry = packages[n]["versions"][v]
        to = limited(entry) if why == HOOK_AS_FN else None
        if to is None:
            dead[(n, v)] = why
        elif to != entry.get("loft"):
            limits[(n, v)] = to
    return dead, limits


def _self_test():
    pkgs = {
        "g": {"yanked": [], "versions": {
            "0.9.0": {}, "0.9.12": {"api_compatible_with": "0.4.2"},
            "0.12.1": {"api_compatible_with": "0.12.0"}}},
        "a": {"yanked": [], "versions": {
            "0.1.3": {"deps": {"g": ">=0.9.0"}}, "0.2.0": {"deps": {"g": ">=0.12.0"}}}},
        "p": {"yanked": [], "versions": {"1.0.0": {"deps": {"g": "0.9.12"}}}},
    }
    texts = {("g", "0.9.0"): '[native]\ncrate = "x"\n', ("g", "0.9.12"): '[native]\ncrate = "x"\n',
             ("g", "0.12.1"): '[c]\nshim = "c/g.c"\n'}
    sources = {("a", "0.2.0"): "struct D { n: integer }\n  pub fn OpDrop(self: D) {}\n",
               ("g", "0.12.1"): "// fn OpDrop(self: D) is what this was\noperator drop(self: D) {}\n"}
    got = deprecations(pkgs, lambda n, v: (texts.get((n, v), "[package]\n"),
                                           sources.get((n, v), "")))
    archive = ["r/loft.toml", "r/src/a.loft", "r/src/in/b.loft", "r/tests/t.loft", "r/x/loft.toml"]
    cases = [
        ("a Rust-only release is deprecated", ("g", "0.9.12") in got),
        ("a release with a C part is not", ("g", "0.12.1") not in got),
        ("a dependant is not inferred deprecated", ("a", "0.1.3") not in got),
        ("nor one pinned onto a deprecated release", ("p", "1.0.0") not in got),
        ("a release that writes its hook as a function is", got.get(("a", "0.2.0")) == HOOK_AS_FN),
        ("a Rust-only one keeps that reason", got.get(("g", "0.9.12")) == RUST_ONLY),
        ("a longer name is not the hook", not hook_as_fn("fn OpDropped(n: integer) {}\n")),
        ("the root package's sources are read, not its tests",
         _package_files(archive, "") == ("r/loft.toml", ["r/src/a.loft", "r/src/in/b.loft"])),
        ("an archive of the package alone has no subpath",
         _package_files(["g-1/loft.toml", "g-1/src/g.loft"], "g") == ("g-1/loft.toml", ["g-1/src/g.loft"])),
        ("an archive of the repository is read at its subpath",
         _package_files(archive, "x") == ("r/x/loft.toml", [])),
        ("an archive with no manifest is unread", _package_files(["r/a.loft"], "") is None),
        ("a crate beside a [c] shim is not Rust only",
         not rust_only('[native]\ncrate = "x"\n[c]\nshim = "s.c"\n')),
        ("a [native] table with no crate is not Rust only", not rust_only('[native]\n')),
        ("a hook as a function limits a release", limited({"loft": ">=2026.10.0"}) == ">=2026.10.0, <2026.12.20261210"),
        ("also one that names no loft", limited({}) == "<2026.12.20261210"),
        ("one that asks for a loft that refuses it is deprecated", limited({"loft": ">=2026.12.20261210"}) is None),
        ("a Rust-only release is deprecated, one with a hook limited",
         split(pkgs, got) == ({k: RUST_ONLY for k in [("g", "0.9.0"), ("g", "0.9.12")]}, {("a", "0.2.0"): "<2026.12.20261210"})),
        ("a limited release is left as it is",
         split({"g": {"versions": {"1.0.0": {"loft": ">=2026.10.0, <2026.12.20261210"}}}}, {("g", "1.0.0"): HOOK_AS_FN}) == ({}, {})),
        ("^ bounds the minor", satisfies("0.1.9", "^0.1") and not satisfies("0.2.0", "^0.1")),
    ]
    bad = [label for label, ok in cases if not ok]
    for label in bad:
        print(f"  FAIL {label}")
    print(f"  registry_deprecate self-test: {len(cases) - len(bad)}/{len(cases)} cases pass")
    return 1 if bad else 0


def main(argv):
    if argv[1:2] == ["--self-test"]:
        return _self_test()
    if argv[1:2] in (["-h"], ["--help"]):
        print(__doc__)
        return 0
    if len(argv) < 2:
        sys.stderr.write(__doc__)
        return 2
    path = argv[1]
    write = "--write" in argv
    cache = (argv[argv.index("--manifests") + 1] if "--manifests" in argv
             else tempfile.mkdtemp(prefix="loft_manifests_"))
    os.makedirs(cache, exist_ok=True)
    index = json.load(open(path, encoding="utf-8"))
    packages = index["packages"]
    found = deprecations(
        packages, lambda n, v: files_of(n, v, packages[n]["versions"][v], cache))
    # `--only PKG`: one library's deprecations, so each is its own reviewed, signed change.
    if "--only" in argv:
        only = argv[argv.index("--only") + 1]
        found = {k: why for k, why in found.items() if k[0] == only}
    dead, limits = split(packages, found)
    by_reason = {}
    for (n, v), why in sorted(dead.items(), key=lambda kv: (kv[0][0], _key(kv[0][1]))):
        by_reason.setdefault(why, []).append(f"{n}@{v}")
    for why, rels in by_reason.items():
        print(f"{len(rels)} deprecated — {why}:")
        print("  " + ", ".join(rels))
    if limits:
        print(f"{len(limits)} limited to a loft before {HOOK_REFUSED_FROM} — {HOOK_AS_FN}:")
        print("  " + ", ".join(f"{n}@{v}" for n, v in sorted(limits, key=lambda k: (k[0], _key(k[1])))))
    if UNREAD:
        print(f"{len(UNREAD)} release(s) that could not be read (not marked): "
              + ", ".join(UNREAD))
    for n, pkg in sorted(packages.items()):
        live = [v for v in pkg["versions"] if "-" not in v and (n, v) not in found]
        if pkg["versions"] and not live:
            print(f"warning: every release of {n} would be marked — a newer loft has nothing to install")
    if write:
        for (n, v), why in dead.items():
            packages[n]["versions"][v]["deprecated"] = why
        for (n, v), to in limits.items():
            packages[n]["versions"][v]["loft"] = to
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(json.dumps(index, indent=2, ensure_ascii=False) + "\n")
        print(f"wrote {len(dead)} deprecation(s) and {len(limits)} limit(s) into {path}")
        expects = " ".join(f"--expect {n}@{v}" for n, v in sorted({**dead, **limits}, key=lambda k: (k[0], _key(k[1]))))
        print(f"sign it, once it is a registry PR: scripts/registry-sign.sh --pr <N> {expects}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
