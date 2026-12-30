#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reclaim superseded and idle Cargo target/ artifacts across Cargo 1.100+ and legacy layouts.

Cargo 1.96+/1.100 moved unit outputs and fingerprints out of `target/<profile>/deps` and
`.fingerprint` into `target/<profile>/build/<crate>/<16-hex-hash>/{fingerprint,out}`, where
`cargo-sweep` 0.7 finds no fingerprints and cleans 0 MB even on an 80+ GB `target/`.

Usage:
    python3 scripts/sweep_target.py [options] <checkout>...
    python3 scripts/sweep_target.py --free-to-gb 300 [--scratch DIR]... <checkout>...
    python3 scripts/sweep_target.py --self-test

Rules (under each profile's `.cargo-lock` non-blocking flock; exits 3 if a build holds one):
  1. Never remove a unit whose `out/*` is hardlinked to a top-level `<profile>/<bin|lib>` artifact.
  2. Superseded hashes: for `test-integration-test-*` and `bench-*` units keep at most the newest
     1 linked hash per target name (separating `.rmeta`-only clippy/check units so clippy never
     evicts compiled binaries); for `bin-*` and `lib-*` of workspace crates keep the newest 2
     linked hashes (default features + `--no-default-features` coexist).
  3. Aged units: any unprotected unit whose `fingerprint/invoked.timestamp` (or dir mtime) is older
     than `--days` (default 3) is removed, along with `incremental/*` older than `--inc-days` (1)
     and empty orphan `<16-hex>` dirs older than 1 hour.
  4. Idle checkout eviction: when a checkout's workspace crate units in a profile have all been
     idle longer than `--idle-hours` (default 24; pass 2 under low disk), drop its `test-*` /
     `bench-*` binary units and `incremental/*` while keeping `bin-*`, `lib-*`, and all third-party
     dependency crates (`build/<dep>/*`) intact — shrinking an idle loft checkout from ~80 GB to
     ~1.5 GB while keeping `loft` and Cargo deps warm.
  5. Per-checkout ceiling (`--max-gb`, default 95): if `target/` still exceeds `--max-gb`, evict
     oldest unprotected `test-*` / `bench-*` units by `invoked.timestamp` until under budget.
"""

from __future__ import annotations

import argparse
import bisect
import errno
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable

try:
    import fcntl
except ImportError:
    fcntl = None  # Windows: Cargo uses LockFileEx; best-effort check via mtime/non-exclusive open

HEX16_RE = re.compile(r"^[0-9a-f]{16}$")


def acquire_cargo_locks(target_dir: pathlib.Path) -> list[object] | None:
    """Acquire non-blocking exclusive locks on all `.cargo-lock` files under `target_dir`.

    Returns a list of open file handles (keep alive during sweep), or `None` if a Cargo process
    currently holds any lock.
    """
    locks: list[object] = []
    candidates: list[pathlib.Path] = []
    if not target_dir.is_dir():
        return locks
    for p in sorted(target_dir.glob("*/.cargo-lock")) + sorted(target_dir.glob("*/*/.cargo-lock")):
        if p.is_file():
            candidates.append(p)
    for lock_path in candidates:
        try:
            fh = open(lock_path, "ab")
        except OSError:
            for held in locks:
                held.close()
            return None
        if fcntl is not None:
            try:
                fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError as exc:
                fh.close()
                for held in locks:
                    held.close()
                if exc.errno in (errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK):
                    return None
                return None
        locks.append(fh)
    return locks


def workspace_crate_names(checkout: pathlib.Path) -> set[str]:
    """Read package name(s) from `<checkout>/Cargo.toml` so workspace crates are distinguished from deps."""
    names = {"loft"}
    manifest = checkout / "Cargo.toml"
    if manifest.is_file():
        try:
            txt = manifest.read_text(encoding="utf-8", errors="replace")
            for m in re.finditer(r'^\s*name\s*=\s*"([^"]+)"', txt, re.M):
                names.add(m.group(1))
                names.add(m.group(1).replace("_", "-"))
        except OSError:
            pass
    return names


def profile_dirs(target_dir: pathlib.Path) -> list[pathlib.Path]:
    """Return profile directories (`target/debug`, `target/<triple>/release`, etc.)."""
    found: list[pathlib.Path] = []
    if not target_dir.is_dir():
        return found
    for child in sorted(target_dir.iterdir()):
        if not child.is_dir() or child.is_symlink():
            continue
        if (child / "build").is_dir() or (child / "incremental").is_dir() or (child / ".fingerprint").is_dir():
            found.append(child)
            continue
        # Cross-compilation target triple directory (`target/wasm32-unknown-unknown/release`)
        for sub in sorted(child.iterdir()):
            if sub.is_dir() and not sub.is_symlink():
                if (sub / "build").is_dir() or (sub / "incremental").is_dir() or (sub / ".fingerprint").is_dir():
                    found.append(sub)
    return found


def top_level_inodes(prof_dir: pathlib.Path) -> set[tuple[int, int]]:
    """Collect `(st_dev, st_ino)` for top-level linked artifacts (`target/debug/loft`, `libloft.rlib`, etc.)."""
    inodes: set[tuple[int, int]] = set()
    try:
        for entry in prof_dir.iterdir():
            if entry.is_file() and not entry.is_symlink() and not entry.name.startswith("."):
                if entry.suffix == ".d" or entry.name.endswith(".cargo-lock"):
                    continue
                st = entry.stat()
                if st.st_ino != 0:
                    inodes.add((st.st_dev, st.st_ino))
    except OSError:
        pass
    return inodes


def dir_size_bytes(path: pathlib.Path) -> int:
    total = 0
    for root, _, files in os.walk(path, followlinks=False):
        for fname in files:
            try:
                st = os.lstat(os.path.join(root, fname))
                total += st.st_size
            except OSError:
                pass
    return total


class UnitInfo:
    __slots__ = ("path", "crate", "unit_key", "artifact_tier", "mtime", "size", "protected", "is_test_or_bench", "empty_orphan")

    def __init__(
        self,
        path: pathlib.Path,
        crate: str,
        unit_key: str,
        artifact_tier: str,
        mtime: float,
        size: int,
        protected: bool,
        is_test_or_bench: bool,
        empty_orphan: bool,
    ) -> None:
        self.path = path
        self.crate = crate
        self.unit_key = unit_key
        self.artifact_tier = artifact_tier
        self.mtime = mtime
        self.size = size
        self.protected = protected
        self.is_test_or_bench = is_test_or_bench
        self.empty_orphan = empty_orphan


def inspect_unit(hash_dir: pathlib.Path, crate_name: str, live_inodes: set[tuple[int, int]]) -> UnitInfo | None:
    if not HEX16_RE.match(hash_dir.name) or not hash_dir.is_dir() or hash_dir.is_symlink():
        return None
    fp_dir = hash_dir / "fingerprint"
    out_dir = hash_dir / "out"
    if not fp_dir.is_dir() and not out_dir.is_dir():
        return None

    fp_entries: list[str] = []
    mtime = 0.0
    if fp_dir.is_dir():
        invoked = fp_dir / "invoked.timestamp"
        if invoked.is_file():
            try:
                mtime = invoked.stat().st_mtime
            except OSError:
                pass
        try:
            for p in fp_dir.iterdir():
                nm = p.name
                if nm == "invoked.timestamp" or nm.startswith(("dep-", "output-")) or nm.endswith(".json"):
                    continue
                fp_entries.append(nm)
        except OSError:
            pass
    if mtime == 0.0:
        try:
            mtime = hash_dir.stat().st_mtime
        except OSError:
            mtime = time.time()

    out_files: list[pathlib.Path] = []
    protected = False
    has_linked = False
    if out_dir.is_dir():
        try:
            for p in out_dir.iterdir():
                out_files.append(p)
                if p.is_file() and not p.is_symlink():
                    st = p.stat()
                    if (st.st_dev, st.st_ino) in live_inodes:
                        protected = True
                    if not p.name.endswith((".d", ".rmeta")):
                        has_linked = True
        except OSError:
            pass

    empty_orphan = (not fp_entries) and (not out_files)
    unit_key = ",".join(sorted(fp_entries)) if fp_entries else "__orphan__"
    artifact_tier = "linked" if has_linked else "meta"
    is_test_or_bench = any(
        k.startswith(("test-", "bench-")) for k in fp_entries
    )
    size = dir_size_bytes(hash_dir)
    return UnitInfo(
        path=hash_dir,
        crate=crate_name,
        unit_key=unit_key,
        artifact_tier=artifact_tier,
        mtime=mtime,
        size=size,
        protected=protected,
        is_test_or_bench=is_test_or_bench,
        empty_orphan=empty_orphan,
    )


def sweep_checkout(
    checkout: pathlib.Path,
    *,
    days: float,
    idle_hours: float,
    inc_days: float,
    max_gb: float,
    dry_run: bool,
    now: float | None = None,
    min_age_hours: float = 0.0,
) -> tuple[int, int, int]:
    """Sweep `checkout/target`. Returns `(exit_code, removed_count, removed_bytes)`.
    Nothing built within `min_age_hours` goes, whatever rule names it."""
    target_dir = checkout / "target"
    if not target_dir.is_dir():
        return (0, 0, 0)

    locks = acquire_cargo_locks(target_dir)
    if locks is None:
        return (3, 0, 0)

    now_ts = now if now is not None else time.time()
    age_cutoff = now_ts - days * 86400.0
    idle_cutoff = now_ts - idle_hours * 3600.0 if idle_hours > 0 else 0.0
    inc_cutoff = now_ts - inc_days * 86400.0
    orphan_cutoff = now_ts - 3600.0
    young = now_ts - min_age_hours * 3600.0

    ws_crates = workspace_crate_names(checkout)
    removed_paths: set[pathlib.Path] = set()
    removed_bytes = 0
    survivors: list[UnitInfo] = []

    def mark_remove(path: pathlib.Path, sz: int) -> None:
        nonlocal removed_bytes
        if path in removed_paths:
            return
        removed_paths.add(path)
        removed_bytes += sz
        if dry_run:
            print(f"would remove {sz // (1024 * 1024):6d} MB  {path}")
        else:
            shutil.rmtree(path, ignore_errors=True)

    try:
        has_new_layout = False
        for prof in profile_dirs(target_dir):
            live_inodes = top_level_inodes(prof)
            build_dir = prof / "build"
            prof_units: list[UnitInfo] = []
            if build_dir.is_dir():
                for crate_dir in sorted(build_dir.iterdir()):
                    if not crate_dir.is_dir() or crate_dir.is_symlink():
                        continue
                    for sub in sorted(crate_dir.iterdir()):
                        u = inspect_unit(sub, crate_dir.name, live_inodes)
                        if u is not None:
                            has_new_layout = True
                            prof_units.append(u)

            # Determine if workspace crates in this profile are idle past `--idle-hours`
            ws_mtimes = [u.mtime for u in prof_units if u.crate in ws_crates and not u.empty_orphan]
            profile_idle = bool(idle_cutoff > 0 and ws_mtimes and max(ws_mtimes) < idle_cutoff)

            # Group workspace units by (crate, unit_key, artifact_tier) for superseded-hash pruning
            groups: dict[tuple[str, str, str], list[UnitInfo]] = {}
            for u in prof_units:
                if min_age_hours > 0 and u.mtime > young:
                    survivors.append(u)
                    continue
                if u.empty_orphan:
                    if u.mtime < orphan_cutoff and not u.protected:
                        mark_remove(u.path, u.size)
                    continue
                if not u.protected and u.mtime < age_cutoff:
                    mark_remove(u.path, u.size)
                    continue
                if profile_idle and u.crate in ws_crates and u.is_test_or_bench and not u.protected:
                    mark_remove(u.path, u.size)
                    continue
                groups.setdefault((u.crate, u.unit_key, u.artifact_tier), []).append(u)

            for (crate, _ukey, atier), members in groups.items():
                members.sort(key=lambda x: x.mtime, reverse=True)
                if crate in ws_crates and atier == "linked":
                    keep_n = 1 if members[0].is_test_or_bench else 2
                elif crate in ws_crates:
                    keep_n = 2
                else:
                    # Dependency crates may have distinct feature/host hashes in one build; keep up to 4 recent
                    keep_n = 4
                kept = 0
                for u in members:
                    if u.protected:
                        survivors.append(u)
                        kept += 1
                    elif kept < keep_n:
                        survivors.append(u)
                        kept += 1
                    else:
                        mark_remove(u.path, u.size)

            # Incremental sessions: drop all when profile is idle, otherwise sessions older than `--inc-days`
            inc_dir = prof / "incremental"
            if inc_dir.is_dir():
                for sess in sorted(inc_dir.iterdir()):
                    if not sess.is_dir() or sess.is_symlink():
                        continue
                    try:
                        sess_mtime = max(
                            (f.stat().st_mtime for f in sess.rglob("*") if not f.is_symlink()),
                            default=sess.stat().st_mtime,
                        )
                    except OSError:
                        sess_mtime = now_ts
                    if (profile_idle or sess_mtime < inc_cutoff) and not (min_age_hours > 0 and sess_mtime > young):
                        mark_remove(sess, dir_size_bytes(sess))

        # Legacy Cargo (< 1.96) fallback when no new-layout units exist and cargo-sweep is installed
        if not has_new_layout and shutil.which("cargo-sweep"):
            cmd = ["cargo", "sweep", "--time", str(max(1, int(days)))]
            if dry_run:
                cmd.insert(2, "--dry-run")
            subprocess.run(cmd, cwd=checkout, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)

        # Per-checkout total ceiling (`--max-gb`): evict oldest unprotected test/bench units first
        if max_gb > 0:
            max_bytes = int(max_gb * (1024 ** 3))
            current_bytes = dir_size_bytes(target_dir) if not dry_run else max(0, dir_size_bytes(target_dir) - removed_bytes)
            if current_bytes > max_bytes:
                evictable = [u for u in survivors if not u.protected and u.path not in removed_paths
                             and not (min_age_hours > 0 and u.mtime > young)]
                # Prefer evicting test/bench binaries before anything else, oldest first
                evictable.sort(key=lambda u: (0 if u.is_test_or_bench else 1, u.mtime))
                for u in evictable:
                    if current_bytes <= max_bytes:
                        break
                    mark_remove(u.path, u.size)
                    current_bytes -= u.size
    finally:
        for fh in locks:
            fh.close()

    return (0, len(removed_paths), removed_bytes)


def sweep_loft_home_caches(loft_home: pathlib.Path, *, days: float, dry_run: bool, now: float | None = None) -> tuple[int, int]:
    """Prune aged `native-auto` and `build-cache` artifacts under `~/.loft` that `loft cache prune` leaves."""
    if not loft_home.is_dir():
        return (0, 0)
    now_ts = now if now is not None else time.time()
    cutoff = now_ts - days * 86400.0
    removed = 0
    freed = 0

    candidates: list[pathlib.Path] = []
    reg = loft_home / "registry"
    if reg.is_dir():
        for pkg in sorted(reg.iterdir()):
            na = pkg / "native-auto"
            if na.is_dir():
                candidates.extend(sorted(na.iterdir()))
    bc = loft_home / "build-cache"
    if bc.is_dir():
        candidates.extend(sorted(bc.iterdir()))

    for entry in candidates:
        if entry.is_symlink() or entry.name.endswith(".lock"):
            continue
        try:
            st = entry.stat()
            last_used = max(st.st_mtime, getattr(st, "st_atime", st.st_mtime))
        except OSError:
            continue
        if last_used >= cutoff:
            continue
        sz = dir_size_bytes(entry) if entry.is_dir() else st.st_size
        removed += 1
        freed += sz
        if dry_run:
            print(f"would remove {sz // (1024 * 1024):6d} MB  {entry}")
        elif entry.is_dir():
            shutil.rmtree(entry, ignore_errors=True)
        else:
            try:
                entry.unlink()
            except OSError:
                pass
    return (removed, freed)


# --- Room on a full disk -------------------------------------------------------------------------
#
# Under pressure the question is no longer what is stale but what can be built again.  Everything of
# that kind, of every checkout and every session's scratch, goes in ONE list, and the longest unused
# goes first until there is room.  Two limits hold whatever the disk says: nothing used within
# `--min-age-hours`, and nothing used within `--busy-hours` where a program works in the place.

CARGO_TAG = "tag created by cargo"
NATIVE_CACHES = ("native-cache", "loft-native-cache")
TOOL_ENTRY = re.compile(r"^(?!run_front-).+-[0-9a-f]{16}$")


# Programs that sit in a checkout at rest: a shell, an agent, an editor, a reader of files.  They
# hold what they have open; they do not make the checkout one where a build or a test runs.
AT_REST = re.compile(
    r"^(?:(?:ba|z|da|fi)?sh|claude|agy|antigravity|language_server|node|git|less|vim|nvim|code|tmux"
    r"|sleep|flock|tail|cat|grep|find|du|rust-analyzer|loft-disk-janit|disk_janitor)")


def _strip_verbatim(p: str) -> str:
    if p.startswith(("\\\\?\\UNC\\", "\\\\?\\unc\\")):
        return "\\\\" + p[8:]
    if p.startswith("\\\\?\\"):
        return p[4:]
    return p


def canon_path(p: str) -> str:
    """Canonical comparison key for an absolute path across POSIX and Windows (`\\` vs `/`,
    `\\\\?\\` prefix, 8.3 short names such as `RUNNER~1`, symlinks, and drive/component case).
    Returns `""` for relative paths, non-path descriptors (`socket:[…]`), and filesystem roots."""
    raw = _strip_verbatim(p)
    if not os.path.isabs(raw):
        return ""
    resolved = _strip_verbatim(os.path.realpath(raw))
    norm = os.path.normcase(os.path.normpath(resolved))
    return norm if os.path.dirname(norm) != norm else ""


class Paths:
    """The paths live programs hold (`held`: what they run, work in, have open or mapped, and were
    given) and the places a build or a test works in (`works`).  `known` is False where the system
    does not say, and then every place counts as worked in."""

    def __init__(self, held: list[str] | None = None, works: list[str] | None = None,
                 proc: str = "/proc") -> None:
        self.known = held is not None or os.path.isdir(os.path.join(proc, "self"))
        all_held, all_works = set(held or []), set(works or [])
        if held is None and self.known:
            for pid in filter(str.isdigit, os.listdir(proc)):
                base = os.path.join(proc, pid)
                at_work, others = self._of(base)
                try:
                    with open(os.path.join(base, "comm"), encoding="utf-8", errors="replace") as fh:
                        rests = bool(AT_REST.match(fh.read().strip()))
                except OSError:
                    continue
                all_held |= at_work | others
                if not rests:
                    all_works |= at_work
        self.held = sorted({c for p in all_held if (c := canon_path(p))})
        self.works = sorted({c for p in all_works if (c := canon_path(p))})

    @staticmethod
    def _of(base: str) -> tuple[set[str], set[str]]:
        """What the process `base` runs and works in, and what else it holds."""
        at_work: set[str] = set()
        others: set[str] = set()
        for name in ("exe", "cwd"):
            try:
                at_work.add(os.readlink(os.path.join(base, name)).removesuffix(" (deleted)"))
            except OSError:
                pass
        try:
            for n in os.listdir(os.path.join(base, "fd")):
                try:
                    others.add(os.readlink(os.path.join(base, "fd", n)))
                except OSError:
                    pass
        except OSError:
            pass
        try:
            with open(os.path.join(base, "maps"), encoding="utf-8", errors="replace") as fh:
                others.update(ln[ln.index("/"):].rstrip("\n") for ln in fh if "/" in ln)
        except OSError:
            pass
        try:
            with open(os.path.join(base, "cmdline"), encoding="utf-8", errors="replace") as fh:
                for word in fh.read().split("\0"):
                    if word.startswith("/"):
                        others.add(word)
                    if "/" in word:
                        # Inside a word too: `--lib=/a/b`, a shell's whole `-c` text.
                        others.update(re.findall(r"/[^\s'\":;,=]+", word))
        except OSError:
            pass
        return at_work, others

    @staticmethod
    def _under(held: list[str], place: str) -> bool:
        at = bisect.bisect_left(held, place)
        if at < len(held) and held[at] == place:
            return True
        at = bisect.bisect_left(held, place + os.sep)
        return at < len(held) and held[at].startswith(place + os.sep)

    def holds(self, place: str) -> bool:
        """Does a live program hold `place` or something in it?"""
        if not self.known:
            return True
        c = canon_path(place)
        return bool(c) and self._under(self.held, c)

    def works_in(self, place: str) -> bool:
        """Does a build or a test run from `place`, or work in it?"""
        if not self.known:
            return True
        c = canon_path(place)
        return bool(c) and self._under(self.works, c)


class Item:
    """One piece of build output: when it was last used, what it takes, the place whose programs may
    still want it (none: only its maker does), and the locks its maker holds."""

    __slots__ = ("path", "used", "size", "busy_place", "cargo", "lock")

    def __init__(self, path: str, used: float, size: int, busy_place: str,
                 cargo: str = "", lock: str = "") -> None:
        self.path = path
        self.used = used
        self.size = size
        self.busy_place = busy_place
        self.cargo = cargo
        self.lock = lock


def last_use(path: str) -> float:
    st = os.lstat(path)
    return max(st.st_mtime, st.st_atime)


def is_cargo_target(d: str) -> bool:
    """A checkout's `target/`, or a directory cargo itself marked as its own."""
    if os.path.islink(d) or not os.path.isdir(d):
        return False
    if os.path.basename(d) == "target" and os.path.isfile(os.path.join(os.path.dirname(d), "Cargo.toml")):
        return True
    try:
        with open(os.path.join(d, "CACHEDIR.TAG"), encoding="utf-8", errors="replace") as fh:
            return CARGO_TAG in fh.read(400)
    except OSError:
        return False


def subdirs(d: str) -> list[str]:
    try:
        with os.scandir(d) as it:
            return sorted(e.path for e in it if e.is_dir(follow_symlinks=False))
    except OSError:
        return []


def targets_in_scratch(root: str) -> list[str]:
    """The build directories of the worktrees one and two levels below a session's scratch, and
    those that lie there by themselves (`CARGO_TARGET_DIR`)."""
    out: list[str] = []
    for one in subdirs(root):
        if is_cargo_target(one):
            out.append(one)
            continue
        for two in subdirs(one):
            if is_cargo_target(two):
                out.append(two)
            elif is_cargo_target(os.path.join(two, "target")):
                out.append(os.path.join(two, "target"))
    return out


def cargo_items(target: str) -> list[Item]:
    out: list[Item] = []
    for prof in profile_dirs(pathlib.Path(target)):
        live = top_level_inodes(prof)
        for crate in subdirs(str(prof / "build")):
            for unit in subdirs(crate):
                u = inspect_unit(pathlib.Path(unit), os.path.basename(crate), live)
                if u is not None and not u.protected:
                    out.append(Item(unit, u.mtime, u.size, target, cargo=str(prof)))
        for sess in subdirs(str(prof / "incremental")):
            newest, size = 0.0, 0
            for root, _, files in os.walk(sess):
                for f in files:
                    try:
                        st = os.lstat(os.path.join(root, f))
                    except OSError:
                        continue
                    newest, size = max(newest, st.st_mtime), size + st.st_size
            # Read by the compiler alone, which holds the lock: a running test never asks for it.
            out.append(Item(sess, newest or os.lstat(sess).st_mtime, size, "", cargo=str(prof)))
    return out


def native_cache_items(cache: str, busy_place: str) -> list[Item]:
    """The programs and units of a C-build cache; its lists and claims are not entries."""
    out: list[Item] = []
    for d, begins, ends in ((cache, "native-c-", ""), (os.path.join(cache, "units"), "unit-", ".o")):
        try:
            names = os.listdir(d)
        except OSError:
            continue
        for n in names:
            if n.startswith(begins) and n.endswith(ends):
                p = os.path.join(d, n)
                try:
                    if os.path.isfile(p) and not os.path.islink(p):
                        out.append(Item(p, last_use(p), os.lstat(p).st_size, busy_place))
                except OSError:
                    pass
    return out


def output_items(target: str) -> list[Item]:
    """What can be built again under one `target/`.  A tool's directory carries the time of its last
    use, and `lil-cli`, `loft-cli` and the programs cargo puts on top are nobody's to remove."""
    out = cargo_items(target)
    tools = os.path.join(target, "selfhost-tools")
    for tool in subdirs(tools):
        name = os.path.basename(tool)
        if TOOL_ENTRY.match(name):
            try:
                out.append(Item(tool, os.lstat(tool).st_mtime, dir_size_bytes(pathlib.Path(tool)), tool,
                                lock=os.path.join(tools, f".lock-{name}")))
            except OSError:
                pass
    for place in [target, tools, *subdirs(target)]:
        for name in NATIVE_CACHES:
            cache = os.path.join(place, name)
            if os.path.isdir(cache) and not os.path.islink(cache):
                out += native_cache_items(cache, target)
    return out


def program_cache_items(root: str) -> list[Item]:
    """The program caches (`.loft/cache`) that probes left anywhere in a session's scratch."""
    out: list[Item] = []
    for d, names, _ in os.walk(root):
        if os.path.basename(d) == ".loft":
            names[:] = []
            cache = os.path.join(d, "cache")
            if os.path.islink(cache):
                continue
            for sub, _, files in os.walk(cache):
                for f in files:
                    p = os.path.join(sub, f)
                    try:
                        out.append(Item(p, last_use(p), os.lstat(p).st_size, cache))
                    except OSError:
                        pass
            continue
        names[:] = [n for n in names if n not in (".git", "target", "node_modules")]
    return out


def try_lock(path: str, create: bool = False) -> object | None | bool:
    """The lock file `path` held alone: the handle, `None` when another holds it, `True` when there
    is no such lock."""
    if not create and not os.path.isfile(path):
        return True
    try:
        fh = open(path, "ab")
    except OSError:
        return None
    if fcntl is not None:
        try:
            fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            fh.close()
            return None
    return fh


def remove_item(it: Item) -> bool:
    """Remove one piece under its maker's lock; used since it was listed, or locked: it stays."""
    held = [try_lock(os.path.join(it.cargo, ".cargo-lock"))] if it.cargo else []
    if it.lock:
        held.append(try_lock(it.lock))
    try:
        if any(h is None for h in held):
            return False
        try:
            stamp = os.path.join(it.path, "fingerprint", "invoked.timestamp") if it.cargo else ""
            if stamp and os.path.isfile(stamp):
                now_used = os.stat(stamp).st_mtime
            else:
                now_used = os.lstat(it.path).st_mtime
            if now_used > it.used + 1:
                return False
            if it.lock:
                # Out of its name first, as the cache's own pruning does (`scratch._prune_tool_cache`,
                # which also removes a `.gone-` a stopped sweep left): a check that starts now finds
                # the tool whole or not at all.
                gone = os.path.join(os.path.dirname(it.path), f".gone-{os.path.basename(it.path)}-{os.getpid()}")
                os.rename(it.path, gone)
                if os.path.isfile(it.lock):
                    os.unlink(it.lock)
                shutil.rmtree(gone, ignore_errors=True)
            elif os.path.isdir(it.path):
                shutil.rmtree(it.path, ignore_errors=True)
            else:
                os.unlink(it.path)
        except OSError:
            return False
        return True
    finally:
        for h in held:
            if h not in (None, True):
                h.close()  # type: ignore[union-attr]


def make_room(
    checkouts: list[str],
    scratch: list[str],
    *,
    goal_bytes: int,
    free: Callable[[], int],
    min_age_hours: float,
    busy_hours: float,
    dry_run: bool,
    now: float | None = None,
    paths: Callable[[], Paths] = Paths,
) -> tuple[int, int]:
    """Remove build output, the longest unused first, until `free()` reaches `goal_bytes`.
    Returns the number and the bytes of what went."""
    now_ts = now if now is not None else time.time()
    targets: dict[str, str] = {}
    for co in checkouts:
        t = _strip_verbatim(os.path.realpath(os.path.join(co, "target")))
        if is_cargo_target(t):
            targets.setdefault(canon_path(t) or t, t)
    for root in scratch:
        for raw_t in targets_in_scratch(root):
            t = _strip_verbatim(os.path.realpath(raw_t))
            targets.setdefault(canon_path(t) or t, t)
    items: list[Item] = []
    for t in targets.values():
        items += output_items(t)
    for root in scratch:
        items += program_cache_items(root)

    in_use, looked = paths(), time.monotonic()
    busy: dict[str, bool] = {"": False}

    def spared(it: Item) -> bool:
        if it.used > now_ts - min_age_hours * 3600.0:
            return True
        place = it.busy_place
        if place not in busy:
            # Cargo holds no lock while the tests it built run, so a program out of the place, or one
            # that works in the checkout, is what tells that its output may still be asked for.
            busy[place] = in_use.works_in(place) or (
                os.path.basename(place) == "target" and in_use.works_in(os.path.dirname(place)))
        return busy[place] and it.used > now_ts - busy_hours * 3600.0

    items = sorted((it for it in items if not spared(it)), key=lambda it: it.used)
    count = freed = 0
    room = free()
    for n, it in enumerate(items):
        if n % 64 == 0 and not dry_run:
            room = free()
        if room >= goal_bytes:
            break
        if time.monotonic() - looked > 10:
            in_use, looked = paths(), time.monotonic()
        if in_use.known and in_use.holds(it.path):
            continue
        if dry_run:
            print(f"would remove {it.size // (1024 * 1024):6d} MB  {it.path}")
        elif not remove_item(it):
            continue
        room += it.size
        count += 1
        freed += it.size
    return (count, freed)


def whose(path: str) -> str:
    """Who a large directory belongs to: the session of a scratch, and what a worktree stands at."""
    says = []
    m = re.search(r"/claude-\d+/(?:s/)?([^/]+)(?:/([0-9a-f-]{36}))?/scratchpad", path.replace("\\", "/"))
    if m:
        says.append(f"session {m.group(2) or m.group(1)}")
    if os.path.exists(os.path.join(path, ".git")):
        got = subprocess.run(["git", "-C", path, "log", "-1", "--format=%h %cs %s"],
                             capture_output=True, text=True, check=False)
        name = subprocess.run(["git", "-C", path, "branch", "--show-current"],
                              capture_output=True, text=True, check=False).stdout.strip()
        if got.returncode == 0:
            says.append(f"{'branch ' + name if name else 'worktree'} at {got.stdout.strip()[:70]}")
    return ", ".join(says) or "not a checkout or a session's"


def largest(places: list[str], count: int) -> list[str]:
    """`<size> <path> (<whose>)` of the largest directories among `places`."""
    sizes: list[tuple[int, str]] = []
    if places:
        got = subprocess.run(["du", "-xsk", "--", *places], capture_output=True, text=True, check=False)
        for line in got.stdout.splitlines():
            kb, _, p = line.partition("\t")
            if kb.isdigit():
                sizes.append((int(kb), p))
    sizes.sort(reverse=True)
    return [f"{kb / 1048576:.1f} GB  {p}  ({whose(p)})" for kb, p in sizes[:count]]


def room_self_test(tmp: pathlib.Path, now: float) -> None:
    """`make_room` on a made-up disk: two checkouts, a session's scratch, one file of each kind that
    must stay whatever the disk says."""
    kb = 1024

    def put(p: pathlib.Path, age_hours: float, size: int = 64 * kb) -> pathlib.Path:
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b"x" * size)
        os.utime(p, (now - age_hours * 3600.0,) * 2)
        return p

    def unit(target: pathlib.Path, h: str, age_hours: float) -> pathlib.Path:
        d = target / "debug" / "build" / "loft" / (h * 16)
        put(d / "out" / f"t-{h * 16}", age_hours)
        put(d / "fingerprint" / f"test-integration-test-{h}", age_hours, 1)
        put(d / "fingerprint" / "invoked.timestamp", age_hours, 1)
        return d

    def checkout(at: pathlib.Path) -> pathlib.Path:
        put(at / "Cargo.toml", 500, 1)
        put(at / "target" / "debug" / ".cargo-lock", 500, 0)
        return at

    def run(goal_kb: int, held: list[str], works: list[str], dry: bool = False) -> int:
        left = [0]
        n, freed = make_room(
            [str(a), str(b)], [str(scratch)], goal_bytes=goal_kb * kb, free=lambda: left[0],
            min_age_hours=1, busy_hours=24, dry_run=dry, now=now, paths=lambda: Paths(held, works))
        assert freed >= 0
        return n

    a, b = checkout(tmp / "room" / "a"), checkout(tmp / "room" / "b")
    scratch = tmp / "room" / "claude-1" / "s" / "7" / "scratchpad"
    one, two = checkout(scratch / "wt-one"), checkout(scratch / "deep" / "wt-two")
    alone = scratch / "tgt-alone"
    put(alone / "CACHEDIR.TAG", 500).write_bytes(b"# This file is a cache directory tag created by cargo.\n")
    put(alone / "debug" / ".cargo-lock", 500, 0)

    stays = [
        put(a / "src" / "main.rs", 900), put(a / "notes.txt", 900),
        put(a / "target" / "debug" / "loft", 900), put(a / "target" / "notes.txt", 900),
        put(a / "target" / "selfhost-tools" / "lil-cli" / "loft", 900),
        put(a / "target" / "selfhost-tools" / "std.store", 900),
        put(a / "target" / "debug" / "native-cache" / "used-keys", 900),
        put(one / "selfhost" / "own.loft", 900), put(scratch / "probe.loft", 900),
        put(scratch / "p" / ".loft" / "state", 900), put(scratch / "wt-one" / "target.txt", 900),
        put(scratch / "not-cargo" / "target" / "data.bin", 900),
        unit(a / "target", "1", 0.5),  # used within the hour
        put(b / "target" / "debug" / "native-cache" / "native-c-young", 0.2),
    ]
    # The unit the finished program is a link to.
    finished = unit(b / "target", "f", 800)
    os.link(finished / "out" / f"t-{'f' * 16}", b / "target" / "debug" / "loft")
    stays += [finished, b / "target" / "debug" / "loft"]
    by_age = [
        unit(one / "target", "a", 90), unit(a / "target", "2", 80), unit(two / "target", "b", 70),
        put(a / "target" / "debug" / "native-cache" / "units" / "unit-1.o", 60),
        put(b / "target" / "native-cache" / "native-c-2", 50),
        put(scratch / "p" / ".loft" / "cache" / "units" / "old.o", 40),
        unit(alone, "c", 30), unit(b / "target", "3", 5),
    ]
    tool = a / "target" / "selfhost-tools" / "lil_vm-0123456789abcdef"
    put(tool / "lil_vm", 20)
    os.utime(tool, (now - 20 * 3600.0,) * 2)
    by_age.insert(7, tool)
    session = b / "target" / "debug" / "incremental" / "loft-x"
    put(session / "s" / "dep.bin", 3)

    # Looking removes nothing; a goal that is small takes the longest unused alone.
    assert run(1, [], [], dry=True) == 1 and all(p.exists() for p in by_age)
    assert run(1, [], []) == 1 and not by_age[0].exists() and by_age[1].exists()
    # What a program holds stays, and where one works only what a day has passed over goes: checkout
    # `b` keeps its unit of 5 hours, and loses its incremental session, which only cargo reads.
    held_unit = str(by_age[2] / "out" / "t")
    work_co = str(b)
    if os.path.normcase("A") == os.path.normcase("a"):
        # Exercise `\\?\`, `/` vs `\`, short `RUNNER~1` names from `tmp`, and upper/lower case.
        held_unit = "\\\\?\\" + held_unit.upper()
        work_co = work_co.replace("\\", "/").lower()
    else:
        sym_b = tmp / "room" / "sym-b"
        os.symlink(b, sym_b)
        work_co = str(sym_b)
    held = [held_unit, work_co]
    run(1 << 30, held, [work_co])
    left = [p for p in by_age if p.exists()]
    assert left == [by_age[2], by_age[8]], f"left: {left}"
    assert not session.exists(), "an incremental session was kept for a running test"
    # Cargo's lock keeps a whole profile.
    if fcntl is not None:
        with open(b / "target" / "debug" / ".cargo-lock", "ab") as fh:
            fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            run(1 << 30, [], [])
            assert by_age[8].exists() and not by_age[2].exists()
    run(1 << 30, [], [])
    assert not by_age[8].exists()
    gone = [str(p) for p in stays if not p.exists()]
    assert not gone, f"removed what cannot be built again, or is in use: {gone}"
    # A system that does not say what runs: only what a day has passed over goes.
    late = unit(b / "target", "4", 6)
    unknown = Paths([], [])
    unknown.known = False
    make_room([str(b)], [], goal_bytes=1 << 40, free=lambda: 0, min_age_hours=1, busy_hours=24,
              dry_run=False, now=now, paths=lambda: unknown)
    assert late.exists()
    assert whose(str(scratch / "wt-one")).startswith("session 7")


def self_test() -> int:
    now = 2_000_000_000.0
    with tempfile.TemporaryDirectory(prefix="loft-sweep-target-test-") as tmp:
        co = pathlib.Path(tmp) / "loft_co"
        (co / "target" / "debug" / "build" / "loft").mkdir(parents=True)
        (co / "target" / "debug" / "build" / "flate2").mkdir(parents=True)
        (co / "target" / "debug" / "incremental").mkdir(parents=True)
        (co / "Cargo.toml").write_text('[package]\nname = "loft"\nversion = "0.1.0"\n', encoding="utf-8")
        (co / "target" / "debug" / ".cargo-lock").write_bytes(b"")

        def make_unit(
            crate: str,
            h: str,
            fp_name: str | None,
            out_names: list[str],
            age_hours: float,
            size_kb: int = 64,
            hardlink_top: str | None = None,
        ) -> pathlib.Path:
            udir = co / "target" / "debug" / "build" / crate / h
            (udir / "fingerprint").mkdir(parents=True)
            (udir / "out").mkdir(parents=True)
            ts = now - age_hours * 3600.0
            if fp_name:
                (udir / "fingerprint" / fp_name).write_bytes(b"fp")
                inv = udir / "fingerprint" / "invoked.timestamp"
                inv.write_bytes(b"ts")
                os.utime(inv, (ts, ts))
            payload = b"x" * (size_kb * 1024)
            for onm in out_names:
                op = udir / "out" / onm
                op.write_bytes(payload)
                os.utime(op, (ts, ts))
                if hardlink_top:
                    top = co / "target" / "debug" / hardlink_top
                    if top.exists():
                        top.unlink()
                    os.link(op, top)
            os.utime(udir, (ts, ts))
            return udir

        # 1. Active checkout: 2 hashes for test `wrap` (old 2h, new 1h) + 1 `.rmeta`-only clippy hash (0.5h)
        t_old = make_unit("loft", "1111111111111111", "test-integration-test-wrap", ["wrap-1111111111111111"], age_hours=2.0)
        t_new = make_unit("loft", "2222222222222222", "test-integration-test-wrap", ["wrap-2222222222222222"], age_hours=1.0)
        t_meta = make_unit("loft", "3333333333333333", "test-integration-test-wrap", ["libwrap.rmeta"], age_hours=0.5)
        # Hardlinked `loft` bin even if old (100h) must NEVER be removed!
        b_live = make_unit("loft", "4444444444444444", "bin-loft", ["loft"], age_hours=100.0, hardlink_top="loft")
        # Recent dep `flate2` (10h) stays; ancient dep (100h > 3d) goes
        d_keep = make_unit("flate2", "5555555555555555", "lib-flate2", ["libflate2.rlib"], age_hours=10.0)
        d_aged = make_unit("flate2", "6666666666666666", "lib-flate2", ["libflate2.rlib"], age_hours=100.0)
        # Empty orphan > 1h goes
        orphan = make_unit("loft", "7777777777777777", None, [], age_hours=2.0)

        # Dry run removes nothing
        rc, n_dry, _ = sweep_checkout(co, days=3, idle_hours=24, inc_days=1, max_gb=95, dry_run=True, now=now)
        assert rc == 0 and n_dry == 3, f"expected 3 dry-run removals, got rc={rc} n={n_dry}"
        assert t_old.exists() and d_aged.exists() and orphan.exists(), "dry-run deleted files!"

        # Live active sweep: t_old, d_aged, orphan removed; t_new, t_meta (clippy didn't evict t_new!), b_live, d_keep stay
        rc, n_rm, _ = sweep_checkout(co, days=3, idle_hours=24, inc_days=1, max_gb=95, dry_run=False, now=now)
        assert rc == 0 and n_rm == 3, f"expected 3 removals, got rc={rc} n={n_rm}"
        assert not t_old.exists(), "superseded test hash was not removed"
        assert t_new.exists(), "newest linked test hash was evicted by clippy meta hash!"
        assert t_meta.exists(), "clippy meta hash should stay alongside linked hash"
        assert b_live.exists(), "hardlinked top-level binary unit was removed!"
        assert d_keep.exists() and not d_aged.exists(), "dep age rule failed"
        assert not orphan.exists(), "empty orphan was not removed"

        # 2. Idle checkout sweep (advance clock +30h so loft units are >24h idle, <72h age):
        #    test binary `t_new` goes, while `b_live` and recent dep `d_keep` stay!
        rc, _, _ = sweep_checkout(co, days=3, idle_hours=24, inc_days=1, max_gb=95, dry_run=False, now=now + 30 * 3600.0)
        assert rc == 0
        assert not t_new.exists(), "idle checkout kept 200MB test binary past idle_hours!"
        assert b_live.exists() and d_keep.exists(), "idle checkout dropped live bin or dep crate!"

        # 3. Held `.cargo-lock` skips checkout with exit code 3
        if fcntl is not None:
            with open(co / "target" / "debug" / ".cargo-lock", "ab") as held:
                fcntl.flock(held.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
                rc_locked, _, _ = sweep_checkout(co, days=3, idle_hours=24, inc_days=1, max_gb=95, dry_run=False, now=now)
                assert rc_locked == 3, f"expected rc=3 when lock held, got {rc_locked}"

        # 4. `~/.loft` registry native-auto age pruning
        lh = pathlib.Path(tmp) / "loft_home"
        na = lh / "registry" / "web-0.4.5" / "native-auto"
        na.mkdir(parents=True)
        old_so = na / "libold.so"
        new_so = na / "libnew.so"
        old_so.write_bytes(b"a" * 4096)
        new_so.write_bytes(b"b" * 4096)
        os.utime(old_so, (now - 10 * 86400, now - 10 * 86400))
        os.utime(new_so, (now - 1 * 86400, now - 1 * 86400))
        n_lh, _ = sweep_loft_home_caches(lh, days=7, dry_run=False, now=now)
        assert n_lh == 1 and not old_so.exists() and new_so.exists(), "loft_home native-auto prune failed"

        room_self_test(pathlib.Path(tmp), now)

    print("self-test ok")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Reclaim superseded and idle Cargo target/ artifacts.")
    ap.add_argument("checkouts", nargs="*", help="Checkout root directories containing target/")
    ap.add_argument("--days", type=float, default=3.0, help="Max age in days for unused units (default: 3)")
    ap.add_argument("--idle-hours", type=float, default=24.0, help="Drop workspace test binaries if idle > N hours (0 disables; default: 24)")
    ap.add_argument("--inc-days", type=float, default=1.0, help="Max age in days for incremental sessions (default: 1)")
    ap.add_argument("--max-gb", type=float, default=95.0, help="Per-checkout target/ ceiling in GB (0 disables; default: 95)")
    ap.add_argument("--loft-home", type=str, default="", help="Also prune aged native-auto/build-cache under ~/.loft")
    ap.add_argument("--loft-home-days", type=float, default=7.0, help="Max age in days for ~/.loft native-auto/build-cache (default: 7)")
    ap.add_argument("--dry-run", action="store_true", help="Report what would be removed without deleting")
    ap.add_argument("--min-age-hours", type=float, default=1.0, help="Never remove what was built or used within N hours (default: 1)")
    ap.add_argument("--free-to-gb", type=float, default=0.0,
                    help="Make room: remove build output of the checkouts and --scratch, the longest unused first, until N GB are free")
    ap.add_argument("--on", default=os.path.expanduser("~"), help="The filesystem --free-to-gb looks at (default: home)")
    ap.add_argument("--scratch", action="append", default=[], metavar="DIR",
                    help="With --free-to-gb: a session's scratch; its worktrees one and two levels deep, and its program caches")
    ap.add_argument("--busy-hours", type=float, default=24.0,
                    help="With --free-to-gb: the --min-age-hours of a place a build or test runs in (default: 24)")
    ap.add_argument("--largest", type=int, default=0, metavar="N",
                    help="Only print the N largest of the directories given, and whose they are")
    ap.add_argument("--self-test", action="store_true", help="Run built-in unit test suite")
    args = ap.parse_args()

    if args.self_test:
        return self_test()

    if args.largest:
        print("\n".join(largest(args.checkouts, args.largest)))
        return 0
    if args.free_to_gb > 0:
        n, freed = make_room(
            args.checkouts, args.scratch,
            goal_bytes=int(args.free_to_gb * 1024 ** 3), free=lambda: shutil.disk_usage(args.on).free,
            min_age_hours=args.min_age_hours, busy_hours=max(args.busy_hours, args.min_age_hours),
            dry_run=args.dry_run)
        verb = "would remove" if args.dry_run else "removed"
        print(f"sweep_target: {verb} {n} pieces of build output, {freed // (1024 * 1024)} MB")
        return 0

    any_locked = False
    for co_str in args.checkouts:
        co = pathlib.Path(co_str).resolve()
        rc, n_rm, n_bytes = sweep_checkout(
            co,
            days=args.days,
            idle_hours=args.idle_hours,
            inc_days=args.inc_days,
            max_gb=args.max_gb,
            dry_run=args.dry_run,
            min_age_hours=args.min_age_hours,
        )
        if rc == 3:
            any_locked = True
        elif n_rm > 0:
            verb = "would remove" if args.dry_run else "removed"
            print(f"sweep_target: {co}: {verb} {n_rm} entries, {n_bytes // (1024 * 1024)} MB")

    if args.loft_home:
        lh = pathlib.Path(args.loft_home).expanduser()
        n_lh, b_lh = sweep_loft_home_caches(lh, days=args.loft_home_days, dry_run=args.dry_run)
        if n_lh > 0:
            verb = "would remove" if args.dry_run else "removed"
            print(f"sweep_target: {lh}: {verb} {n_lh} cache entries, {b_lh // (1024 * 1024)} MB")

    return 3 if (any_locked and len(args.checkouts) == 1) else 0


if __name__ == "__main__":
    sys.exit(main())
