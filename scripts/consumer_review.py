#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Consumer and library code review — the per-release pass over loft codebases.

Implements the spec in `doc/claude/CONSUMER_REVIEW.md`:

    scripts/consumer_review.py [--cycle YYYY-MM]             # census status + guard
    scripts/consumer_review.py --guard                       # verify census matches LABELS.md,
                                                             #   consumer-main-health.yml & libs
    scripts/consumer_review.py lifted     [<target>...]      # check 1: closed issues, retired
                                                             #   flags/manifests, UTF-8 byte_at
    scripts/consumer_review.py beliefs    [<target>...]      # check 2: unverified gotcha claims
    scripts/consumer_review.py canon      [<target>...]      # check 3: manual loops / speed hacks
    scripts/consumer_review.py reinvented [<target>...]      # check 4: duplicate fns & wasm stubs
    scripts/consumer_review.py --done <target> [--cycle ..]  # stamp watermark once report exists

Strictly READ-ONLY on sibling checkouts (`../moros`, `../routing`, `../loft-libs-*`, ...):
never writes outside `doc/claude/CONSUMER_REVIEW.md` (and only under `--done`).
"""

from __future__ import annotations

import argparse
import os
import pathlib
import re
import subprocess
import sys
from dataclasses import dataclass

ROOT = pathlib.Path(__file__).resolve().parent.parent
DOC_PATH = ROOT / "doc" / "claude" / "CONSUMER_REVIEW.md"
LABELS_PATH = ROOT / ".github" / "LABELS.md"
WORKFLOW_PATH = ROOT / ".github" / "workflows" / "consumer-main-health.yml"
PROBLEMS_PATH = ROOT / "doc" / "claude" / "PROBLEMS.md"
CARGO_TOML = ROOT / "Cargo.toml"

EXPECTED_LIB_REPOS = {
    "loft-libs-assets",
    "loft-libs-core",
    "loft-libs-docs",
    "loft-libs-game",
    "loft-libs-graphics",
    "loft-libs-net",
    "loft-libs-plugins",
    "loft-libs-world",
}

SKIP_DIRS = {
    ".git",
    "target",
    "node_modules",
    ".loft",
    "native-auto",
    "_site",
    "dist",
}


@dataclass
class TargetRow:
    target: str
    kind: str
    checkout: str
    label: str
    gate: str
    reviewed_at: str


ROW_RE = re.compile(
    r"^\|\s*`([^`]+)`\s*\|\s*`([^`]+)`\s*\|\s*`([^`]+)`\s*\|\s*([^|]+?)\s*\|\s*`([^`]+)`\s*\|\s*`([^`]+)`\s*\|$"
)


def default_cycle() -> str:
    text = CARGO_TOML.read_text(encoding="utf-8", errors="replace")
    m = re.search(r'^version\s*=\s*"(\d{4})\.(\d+)\.\d+"', text, re.M)
    if not m:
        return "unknown"
    year, month = int(m.group(1)), int(m.group(2))
    tag_check = subprocess.run(
        ["git", "rev-parse", "-q", "--verify", f"refs/tags/v{year}.{month}.0"],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if tag_check.returncode == 0:
        month += 1
        if month > 12:
            year += 1
            month = 1
    return f"{year:04d}-{month:02d}"


def parse_census() -> list[TargetRow]:
    rows: list[TargetRow] = []
    for line in DOC_PATH.read_text(encoding="utf-8", errors="replace").splitlines():
        m = ROW_RE.match(line.strip())
        if not m:
            continue
        label_raw = m.group(4).strip().strip("`")
        rows.append(
            TargetRow(
                target=m.group(1),
                kind=m.group(2),
                checkout=m.group(3),
                label=label_raw,
                gate=m.group(5),
                reviewed_at=m.group(6),
            )
        )
    return rows


def check_guard(rows: list[TargetRow]) -> list[str]:
    errors: list[str] = []
    if not rows:
        return ["doc/claude/CONSUMER_REVIEW.md carries 0 census rows"]

    seen_targets: set[str] = set()
    by_label: dict[str, TargetRow] = {}
    by_target: dict[str, TargetRow] = {}
    for r in rows:
        if r.target in seen_targets:
            errors.append(f"duplicate target `{r.target}` in CONSUMER_REVIEW.md")
        seen_targets.add(r.target)
        by_target[r.target] = r
        if r.label != "-" and r.label != "hit-by:loft":
            by_label[r.label] = r

    # 1. Every hit-by:<x> row in .github/LABELS.md (except hit-by:loft) is in the census.
    labels_text = LABELS_PATH.read_text(encoding="utf-8", errors="replace")
    for m in re.finditer(r"^\|\s*`(hit-by:[a-z0-9_-]+)`\s*\|", labels_text, re.M):
        lbl = m.group(1)
        if lbl == "hit-by:loft":
            continue
        if lbl not in by_label:
            errors.append(
                f"{lbl} is listed in .github/LABELS.md but has no row in CONSUMER_REVIEW.md"
            )

    # 2. Every matrix consumer in consumer-main-health.yml is in the census with gate=yes.
    wf_text = WORKFLOW_PATH.read_text(encoding="utf-8", errors="replace")
    for m in re.finditer(r"^\s*-\s*name:\s*([A-Za-z0-9_-]+)\s*$", wf_text, re.M):
        wf_name = m.group(1)
        if wf_name not in by_target:
            errors.append(
                f"`{wf_name}` is in consumer-main-health.yml but missing from CONSUMER_REVIEW.md"
            )
        elif by_target[wf_name].gate != "yes":
            errors.append(
                f"`{wf_name}` runs in consumer-main-health.yml so its `gate` column in CONSUMER_REVIEW.md must be `yes`"
            )

    # 3. Every expected loft-libs-* repository is present.
    for lib_repo in sorted(EXPECTED_LIB_REPOS):
        if lib_repo not in by_target:
            errors.append(f"library repository `{lib_repo}` is missing from CONSUMER_REVIEW.md")

    return errors


def report_path(cycle: str, target: str) -> pathlib.Path:
    return ROOT / "doc" / "claude" / "releases" / cycle / "consumers" / f"{target}.md"


def checkout_branch_note(base: pathlib.Path) -> str:
    if not (base / ".git").exists():
        return ""
    br = subprocess.run(
        ["git", "-C", str(base), "rev-parse", "--abbrev-ref", "HEAD"],
        capture_output=True,
        text=True,
    )
    branch = br.stdout.strip() if br.returncode == 0 else "?"
    for trunk in ("origin/main", "origin/master"):
        chk = subprocess.run(
            ["git", "-C", str(base), "rev-list", "--count", f"HEAD..{trunk}"],
            capture_output=True,
            text=True,
        )
        if chk.returncode == 0:
            behind = int(chk.stdout.strip() or "0")
            if behind > 0:
                return f" [reading `{trunk}`; local `{branch}` is {behind} behind]"
            break
    return f" [`{branch}`]" if branch not in ("main", "master", "?") else ""


def resolve_checkout(row: TargetRow) -> pathlib.Path:
    return (ROOT / row.checkout).resolve()


def trunk_if_behind(base: pathlib.Path) -> str | None:
    if not (base / ".git").exists():
        return None
    for trunk in ("origin/main", "origin/master"):
        chk = subprocess.run(
            ["git", "-C", str(base), "rev-list", "--count", f"HEAD..{trunk}"],
            capture_output=True,
            text=True,
        )
        if chk.returncode == 0 and int(chk.stdout.strip() or "0") > 0:
            return trunk
    return None


def iter_target_files(base: pathlib.Path, exts: tuple[str, ...]) -> list[tuple[str, str]]:
    """Yield `(rel_path, content)` from `origin/main` when local HEAD lags trunk, else working tree."""
    if not base.is_dir():
        return []
    trunk = trunk_if_behind(base)
    if trunk:
        ls = subprocess.run(
            ["git", "-C", str(base), "ls-tree", "-r", "--name-only", trunk],
            capture_output=True,
            text=True,
        )
        if ls.returncode == 0:
            out: list[tuple[str, str]] = []
            for rel in ls.stdout.splitlines():
                parts = pathlib.PurePosixPath(rel).parts
                if any(p in SKIP_DIRS for p in parts[:-1]):
                    continue
                fn = parts[-1]
                if not (fn.endswith(exts) or fn == "Makefile"):
                    continue
                shw = subprocess.run(
                    ["git", "-C", str(base), "show", f"{trunk}:{rel}"],
                    capture_output=True,
                    text=True,
                    errors="replace",
                )
                if shw.returncode == 0:
                    out.append((rel, shw.stdout))
            return out
    return [
        (fp.relative_to(base).as_posix(), fp.read_text(encoding="utf-8", errors="replace"))
        for fp in walk_files(base, exts)
    ]


def walk_files(base: pathlib.Path, exts: tuple[str, ...]) -> list[pathlib.Path]:
    out: list[pathlib.Path] = []
    if not base.is_dir():
        return out
    for dirpath, dirnames, filenames in os.walk(base):
        dirnames[:] = sorted(
            d for d in dirnames if d not in SKIP_DIRS and not d.startswith(".git")
        )
        for fn in sorted(filenames):
            if fn.endswith(exts) or fn in ("Makefile",):
                out.append(pathlib.Path(dirpath) / fn)
    return out


def closed_issues_in_git() -> set[int]:
    closed: set[int] = set()
    if PROBLEMS_PATH.is_file():
        for m in re.finditer(r"#(\d+)", PROBLEMS_PATH.read_text(encoding="utf-8", errors="replace")):
            closed.add(int(m.group(1)))
    p = subprocess.run(
        ["git", "log", "--format=%s%n%b", "-n", "1500"],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if p.returncode == 0:
        for m in re.finditer(r"\b(?:Fixes|Closes|Resolves)\s+(?:loft-lang/loft)?#(\d+)\b", p.stdout, re.I):
            closed.add(int(m.group(1)))
    return closed


RETIRED_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("retired flag `--native-release` (use `--ship`)", re.compile(r"--native-release\b")),
    ("retired flag `--native-rust`", re.compile(r"--native-rust\b")),
    ("retired env `LOFT_NATIVE_BACKEND`", re.compile(r"\bLOFT_NATIVE_BACKEND\b")),
    ("retired env `LOFT_LIB_BACKEND`", re.compile(r"\bLOFT_LIB_BACKEND\b")),
    ("retired flag `--show-rust` / `--rust-out`", re.compile(r"--(?:show-rust|rust-out)\b")),
    ("retired `store_persist_bind` (use `store_persist_copy`)", re.compile(r"\bstore_persist_bind\b")),
    ("retired JS global `compile_and_start` (use `new Game()`)", re.compile(r"\bcompile_and_start\b")),
    ("retired field modifier `not null`", re.compile(r":\s*[A-Za-z0-9_<>]+\s+not\s+null\b")),
]

RUST_MANIFEST_RE = re.compile(
    r"^\s*(?:native\s*=\s*\"|\[native\]\s*$|crate\s*=\s*\"|\[wasm\.bridge\.routes\])", re.M
)
ISSUE_CITE_RE = re.compile(r"(?:\bloft\s*#\s*(\d+)\b|loft-lang/loft/issues/(\d+))")
BARE_ISSUE_CITE_RE = re.compile(r"(?:\bissues/|(?<![A-Za-z0-9_&#]))#?(\d{3,5})\b")
BARE_ISSUE_CONTEXT_RE = re.compile(r"\b(?:bug|workaround|issue|blocked|fixed|regression|loft)\b", re.I)
LEN_LOOP_RE = re.compile(r"\bfor\s+([A-Za-z_][A-Za-z0-9_]*)\s+in\s+0\.\.len\(\s*([A-Za-z_][A-Za-z0-9_.]*)\s*\)")


def scan_lifted(row: TargetRow, closed: set[int]) -> list[str]:
    base = resolve_checkout(row)
    if not base.is_dir():
        return [f"  (not checked out at {row.checkout})"]
    findings: list[str] = []
    for rel, text in iter_target_files(base, (".loft", ".toml", ".md", ".sh", ".mjs", ".js", ".yml")):
        if rel.startswith("doc/claude/releases/") or rel.endswith("-history.md"):
            continue
        lines = text.splitlines()
        fn_name = rel.rsplit("/", 1)[-1]
        fn_upper = fn_name.upper()
        is_handoff_doc = rel.endswith(".md") and any(
            k in fn_upper for k in ("GOTCHA", "HANDOFF", "WORR", "NOTE")
        )
        if fn_name == "loft.toml":
            if not re.search(r"^(component|in_binary)\s*=", text, re.M) and RUST_MANIFEST_RE.search(text):
                findings.append(f"  {rel}: retired Rust native/wasm-bridge manifest key")
            if "[library]" in text and "description" not in text and row.kind in ("library-repo", "in-tree"):
                findings.append(f"  {rel}: missing `description = ...` in library manifest")
        for idx, line in enumerate(lines, 1):
            cited_nums: list[int] = []
            for m in ISSUE_CITE_RE.finditer(line):
                cited_nums.append(int(m.group(1) or m.group(2)))
            if not cited_nums and (
                is_handoff_doc or (rel.endswith(".loft") and "//" in line and BARE_ISSUE_CONTEXT_RE.search(line))
            ):
                for m in re.finditer(r"(?:\bissues/(\d{2,5})\b|(?<![A-Za-z0-9_&#])#(\d{3,5})\b)", line):
                    cited_nums.append(int(m.group(1) or m.group(2)))
            for num in dict.fromkeys(cited_nums):
                status = "closed" if num in closed else "check-tracker"
                findings.append(f"  {rel}:{idx}: cites loft#{num} ({status}) — {line.strip()[:90]}")
            for label, pat in RETIRED_PATTERNS:
                if pat.search(line):
                    findings.append(f"  {rel}:{idx}: {label}")
            if rel.endswith(".loft"):
                lm = LEN_LOOP_RE.search(line)
                if lm:
                    ivar, svar = lm.group(1), lm.group(2)
                    window = "\n".join(lines[idx - 1 : min(len(lines), idx + 6)])
                    if f"{svar}.byte_at({ivar})" in window or f"byte_at({ivar}, {svar})" in window:
                        findings.append(
                            f"  {rel}:{idx}: UTF-8 truncation hazard `0..len({svar})` with `byte_at({ivar})` (use `size({svar})`)"
                        )
    return findings or ["  0 mechanical `lifted` candidates"]


BELIEF_RE = re.compile(
    r"\b(?:WORKAROUND|NEVER\b|gotcha|cannot\b|blocked on|times slower|slower than Rust)",
    re.I,
)


def scan_beliefs(row: TargetRow) -> list[str]:
    base = resolve_checkout(row)
    if not base.is_dir():
        return [f"  (not checked out at {row.checkout})"]
    findings: list[str] = []
    for rel, text in iter_target_files(base, (".md", ".loft")):
        name_upper = rel.rsplit("/", 1)[-1].upper()
        is_note_doc = rel.endswith(".md") and any(
            k in name_upper for k in ("CLAUDE", "GOTCHA", "HANDOFF", "WORR", "NOTE", "TODO", "README")
        )
        if not is_note_doc and not rel.endswith(".loft"):
            continue
        if rel.startswith("doc/claude/") and row.kind == "in-tree":
            continue
        for idx, line in enumerate(text.splitlines(), 1):
            if rel.endswith(".loft") and "//" not in line:
                continue
            if BELIEF_RE.search(line):
                findings.append(f"  {rel}:{idx}: {line.strip()[:100]}")
    return findings[:80] + (
        [f"  ... ({len(findings) - 80} more lines)"] if len(findings) > 80 else []
    ) or ["  0 unverified belief lines matched"]


WHILE_LEN_RE = re.compile(r"\bwhile\s+[A-Za-z_][A-Za-z0-9_]*\s*<\s*len\(")
PREFIXED_LOCAL_RE = re.compile(r"^\s+([a-z]{2,3}_[a-z0-9_]+)\s*=")


def scan_canon(row: TargetRow) -> list[str]:
    base = resolve_checkout(row)
    if not base.is_dir():
        return [f"  (not checked out at {row.checkout})"]
    findings: list[str] = []
    for rel, text in iter_target_files(base, (".loft",)):
        lines = text.splitlines()
        prefixed: set[str] = set()
        for idx, line in enumerate(lines, 1):
            if WHILE_LEN_RE.search(line):
                findings.append(f"  {rel}:{idx}: manual index loop (`while i < len(...)`) — {line.strip()[:80]}")
            pm = PREFIXED_LOCAL_RE.match(line)
            if pm:
                prefixed.add(pm.group(1).split("_")[0])
        if len(prefixed) >= 3:
            findings.append(
                f"  {rel}: `#915`-style function-prefixed locals ({len(prefixed)} prefixes: {', '.join(sorted(prefixed)[:6])})"
            )
    return findings[:80] + (
        [f"  ... ({len(findings) - 80} more sites)"] if len(findings) > 80 else []
    ) or ["  0 manual-canon candidates matched"]


FN_DEF_RE = re.compile(r"^\s*(?:pub\s+)?fn\s+([a-z_][a-z0-9_]*)\s*\(", re.M)
WASM_STUB_RE = re.compile(r"#\s*if(?:def)?\s+.*__wasm__", re.M)


def stdlib_fn_names() -> set[str]:
    names: set[str] = set()
    for fp in sorted((ROOT / "default").glob("*.loft")):
        for m in FN_DEF_RE.finditer(fp.read_text(encoding="utf-8", errors="replace")):
            names.add(m.group(1))
    return names


def scan_reinvented(row: TargetRow, std_fns: set[str]) -> list[str]:
    base = resolve_checkout(row)
    if not base.is_dir():
        return [f"  (not checked out at {row.checkout})"]
    findings: list[str] = []
    known_dups = {
        "clamp",
        "clampf",
        "min_int",
        "max_int",
        "escape_html",
        "html_escape",
        "slugify",
        "hex_distance",
        "text_lt",
        "text_le",
        "byte_after_chars",
    }
    for rel, text in iter_target_files(base, (".loft", ".c", ".h")):
        if rel.endswith(".loft"):
            for idx, line in enumerate(text.splitlines(), 1):
                m = re.match(r"^\s*(?:pub\s+)?fn\s+([a-z_][a-z0-9_]*)\s*\(", line)
                if not m:
                    continue
                fn_name = m.group(1)
                if fn_name in known_dups or (fn_name in std_fns and fn_name not in ("main", "new", "len", "clear")):
                    findings.append(f"  {rel}:{idx}: `fn {fn_name}` overlaps stdlib/library helper")
        else:
            lines = text.splitlines()
            for idx, line in enumerate(lines, 1):
                if WASM_STUB_RE.search(line):
                    window = " ".join(s.strip() for s in lines[idx - 1 : min(len(lines), idx + 5)])
                    if "return 0" in window or "return NULL" in window:
                        findings.append(
                            f"  {rel}:{idx}: `__wasm__` stub returning 0/NULL in C shim — verify WASI parity"
                        )
    return findings or ["  0 reinvention / wasm-stub candidates matched"]


OUTCOME_SECTION_RE = re.compile(r"^##\s+Outcome\b[^\n]*\n(.*?)(?=^##\s+|\Z)", re.M | re.S)
OWNED_OUTCOME_RE = re.compile(
    r"(?:pull/\d+|#[0-9]+\b|\b[0-9a-f]{7,40}\b|@PLN\d+\b|no code changes needed)",
    re.I,
)
CONSUMER_OUTCOME_RE = re.compile(
    r"(?:pull/\d+|#[0-9]+\b|\bbranch\b|@PLN\d+\b|\bhandoff\b|no code changes needed)",
    re.I,
)


def validate_report_outcome(row: TargetRow, rp: Path) -> str | None:
    if not rp.is_file():
        return f"report {rp.relative_to(ROOT)} does not exist yet"
    src = rp.read_text(encoding="utf-8", errors="replace")
    m = OUTCOME_SECTION_RE.search(src)
    if not m:
        return f"{rp.relative_to(ROOT)} lacks a `## Outcome` section recording actioned disposition"
    body = m.group(1).strip()
    if not body or re.search(r"\b(?:TODO|TBD|PENDING)\b", body, re.I):
        return f"{rp.relative_to(ROOT)} `## Outcome` is incomplete (`TODO`/`TBD`/`pending`)"
    if row.kind in ("in-tree", "library-repo"):
        if not OWNED_OUTCOME_RE.search(body):
            return (
                f"{rp.relative_to(ROOT)} (`{row.kind}`, owned here) `## Outcome` must cite a merged PR/commit, "
                f"open issue (`loft#N` / `@PLN`), or `no code changes needed`"
            )
    elif not CONSUMER_OUTCOME_RE.search(body):
        return (
            f"{rp.relative_to(ROOT)} `## Outcome` must cite a PR/branch, handoff/issue, or `no code changes needed`"
        )
    return None


def mark_done(target: str, cycle: str) -> int:
    rows = parse_census()
    by_target = {r.target: r for r in rows}
    if target not in by_target:
        print(f"unknown target `{target}` (expected one of: {', '.join(sorted(by_target))})", file=sys.stderr)
        return 2
    row = by_target[target]
    rp = report_path(cycle, target)
    err = validate_report_outcome(row, rp)
    if err:
        print(f"refusing `--done {target}`: {err}", file=sys.stderr)
        return 2
    text = DOC_PATH.read_text(encoding="utf-8")
    out_lines: list[str] = []
    replaced = False
    for line in text.splitlines():
        m = ROW_RE.match(line.strip())
        if m and m.group(1) == target:
            parts = [p.strip() for p in line.strip().strip("|").split("|")]
            parts[5] = f"`{cycle}`"
            out_lines.append("| " + " | ".join(parts) + " |")
            replaced = True
        else:
            out_lines.append(line)
    if not replaced:
        print(f"could not update row for `{target}` in {DOC_PATH}", file=sys.stderr)
        return 2
    DOC_PATH.write_text("\n".join(out_lines) + "\n", encoding="utf-8")
    print(f"{target} — recorded as reviewed at {cycle} ({rp.relative_to(ROOT)})")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument(
        "mode",
        nargs="?",
        choices=("status", "lifted", "beliefs", "canon", "reinvented"),
        default="status",
    )
    ap.add_argument("targets", nargs="*", help="subset of targets to inspect")
    ap.add_argument("--cycle", default=None, help="release cycle YYYY-MM (default: derived from Cargo.toml)")
    ap.add_argument("--guard", action="store_true", help="run census consistency guard and exit")
    ap.add_argument("--done", metavar="TARGET", help="record TARGET as reviewed for --cycle")
    args = ap.parse_args()

    cycle = args.cycle or default_cycle()
    rows = parse_census()
    guard_errors = check_guard(rows)

    if args.guard:
        if guard_errors:
            print("CENSUS DRIFT:")
            for e in guard_errors:
                print(f"  - {e}")
            return 1
        print(f"consumer-review census OK: {len(rows)} targets registered.")
        return 0

    if args.done:
        return mark_done(args.done, cycle)

    selected = rows
    if args.targets:
        wanted = set(args.targets)
        unknown = wanted - {r.target for r in rows}
        if unknown:
            print(f"unknown target(s): {', '.join(sorted(unknown))}", file=sys.stderr)
            return 2
        selected = [r for r in rows if r.target in wanted]

    if args.mode == "status":
        print(f"Consumer & library review — cycle {cycle} ({len(rows)} targets)")
        print()
        if guard_errors:
            print(f"CENSUS DRIFT ({len(guard_errors)}):")
            for e in guard_errors:
                print(f"  {e}")
            print()
        done_rows: list[TargetRow] = []
        owed_rows: list[ tuple[TargetRow, str] ] = []
        for r in selected:
            rp = report_path(cycle, r.target)
            if r.reviewed_at == cycle:
                outcome_err = validate_report_outcome(r, rp)
                if outcome_err is None:
                    done_rows.append(r)
                else:
                    owed_rows.append((r, f"watermark says {cycle} but {outcome_err}"))
            else:
                owed_rows.append((r, f"last reviewed: {r.reviewed_at}"))
        if owed_rows:
            print(f"OWES A PASS for {cycle} ({len(owed_rows)}):")
            for r, why in owed_rows:
                present = "present" if resolve_checkout(r).is_dir() else "not cloned locally"
                print(f"  {r.target:<26} [{r.kind:<12}] {why} ({present})")
            print()
        print(f"{len(done_rows)}/{len(selected)} targets reviewed for {cycle}.")
        return 1 if guard_errors else 0

    closed = closed_issues_in_git() if args.mode == "lifted" else set()
    std_fns = stdlib_fn_names() if args.mode == "reinvented" else set()
    for r in selected:
        bnote = checkout_branch_note(resolve_checkout(r)) if r.kind != "in-tree" else ""
        print(f"=== {r.target} ({r.kind}, {r.checkout}){bnote} — {args.mode} ===")
        if args.mode == "lifted":
            lines = scan_lifted(r, closed)
        elif args.mode == "beliefs":
            lines = scan_beliefs(r)
        elif args.mode == "canon":
            lines = scan_canon(r)
        else:
            lines = scan_reinvented(r, std_fns)
        for ln in lines:
            print(ln)
    return 0


if __name__ == "__main__":
    sys.exit(main())
