#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reclaim superseded and idle Cargo target/ artifacts across Cargo 1.100+ and legacy layouts.

Cargo 1.96+/1.100 moved unit outputs and fingerprints out of `target/<profile>/deps` and
`.fingerprint` into `target/<profile>/build/<crate>/<16-hex-hash>/{fingerprint,out}`, where
`cargo-sweep` 0.7 finds no fingerprints and cleans 0 MB even on an 80+ GB `target/`.

Usage:
    python3 scripts/sweep_target.py [options] <checkout>...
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
import errno
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time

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
            fh = open(lock_path, "a+b")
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
) -> tuple[int, int, int]:
    """Sweep `checkout/target`. Returns `(exit_code, removed_count, removed_bytes)`."""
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
                    if profile_idle or sess_mtime < inc_cutoff:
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
                evictable = [u for u in survivors if not u.protected and u.path not in removed_paths]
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
            with open(co / "target" / "debug" / ".cargo-lock", "a+b") as held:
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
    ap.add_argument("--self-test", action="store_true", help="Run built-in unit test suite")
    args = ap.parse_args()

    if args.self_test:
        return self_test()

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
