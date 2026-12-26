#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Does the loft-write skill still say what loft does?

Runs every program of `.claude/skills/loft-write/claims.md` and holds it to its claim: what it
prints, the warning it gives, or the refusal.  Each claim also quotes the skill, and the quote
must still be there, so a claim follows a change of the text as well as a change of loft.

  scripts/skill_claims.py                  every claim, on the interpreter and compiled
  scripts/skill_claims.py --only cursor    the claims whose title or quote holds the word
  scripts/skill_claims.py --interpret      the interpreter only

Exit 0: all hold.  1: a claim does not hold.  2: no loft, or the document cannot be read.
"""
import argparse
import concurrent.futures
import glob
import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SKILL = os.path.join(ROOT, ".claude", "skills", "loft-write")
CLAIMS = os.path.join(SKILL, "claims.md")
KINDS = ("says", "answers", "warns", "refused")


def flat(text):
    return " ".join(text.split())


def read_claims(path):
    """The claims in order: a `### title`, `- kind: value` lines, and one ```loft-claim fence."""
    claims, at, fence = [], None, None
    with open(path, encoding="utf-8") as f:
        for nr, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if fence is not None:
                if line.startswith("```"):
                    at["program"], fence = "\n".join(fence) + "\n", None
                else:
                    fence.append(line)
            elif line.startswith("### "):
                at = {"title": line[4:].strip(), "line": nr}
                claims.append(at)
            elif line.startswith("```loft-claim") and at is not None:
                fence = []
            elif at is not None and (m := re.match(r"- (\w+): (.*)$", line)):
                if m[1] not in KINDS:
                    print(f"{path}:{nr}: unknown line `{m[1]}`, one of {', '.join(KINDS)}")
                    sys.exit(2)
                at[m[1]] = m[2].strip()
    for c in claims:
        if "says" not in c or "program" not in c or not any(k in c for k in KINDS[1:]):
            print(f"{path}:{c['line']}: a claim needs `says`, a program, and one of "
                  "`answers`, `warns`, `refused`")
            sys.exit(2)
    return claims


def judge(claim, loft, mode, folder, nr):
    """Why the claim does not hold in this mode, or None."""
    path = os.path.join(folder, f"claim{nr}{mode}.loft")
    with open(path, "w", encoding="utf-8") as f:
        f.write(claim["program"])
    env = {k: v for k, v in os.environ.items() if not k.startswith("LOFT_")}
    try:
        p = subprocess.run([loft, mode, path], capture_output=True, text=True, encoding="utf-8",
                           errors="replace", timeout=120, env=env, cwd=folder)
    except subprocess.TimeoutExpired:
        return "still running after 120 seconds"
    # A diagnostic goes to either stream: what the program printed is what is left of it.
    said = flat(p.stdout + "\n" + p.stderr)
    if "refused" in claim:
        if p.returncode != 3:
            return f"accepted (exit {p.returncode}), and the skill says it is refused"
        if flat(claim["refused"]) not in said:
            return f"refused with another message: {first_error(p)}"
        return None
    if p.returncode != 0:
        return f"exit {p.returncode}: {first_error(p)}"
    if "warns" in claim and not ("warning" in said and flat(claim["warns"]) in said):
        return f"no warning that says `{claim['warns']}`"
    if "warns" not in claim and re.search(r"^warning", p.stdout + "\n" + p.stderr, re.M):
        return f"an unexpected warning: {first_error(p)}"
    if "answers" in claim and not flat(p.stdout).endswith(flat(claim["answers"])):
        return f"printed `{flat(p.stdout)[-120:]}`, not `{claim['answers']}`"
    return None


def first_error(p):
    for line in (p.stderr + "\n" + p.stdout).splitlines():
        if re.match(r"(error|warning)", line):
            return line[:200]
    return flat(p.stderr + " " + p.stdout)[:200]


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"))
    ap.add_argument("--only", help="the claims whose title or quote holds this word")
    ap.add_argument("--interpret", action="store_true", help="the interpreter only")
    ap.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    o = ap.parse_args()
    loft = os.path.abspath(o.loft)
    if not os.path.exists(loft):
        print(f"no loft at {loft}: fetch it with scripts/lil_tools_fetch.py loft, or name one "
              "with --loft")
        return 2
    claims = read_claims(CLAIMS)
    if o.only:
        claims = [c for c in claims if o.only.lower() in (c["title"] + c["says"]).lower()]
        if not claims:
            print(f"no claim holds `{o.only}`")
            return 2
    text = ""
    for path in sorted(glob.glob(os.path.join(SKILL, "**", "*.md"), recursive=True)):
        if path != CLAIMS:
            with open(path, encoding="utf-8") as f:
                text += " " + flat(f.read())
    bad = [(c, "the skill no longer says this", "text") for c in claims
           if flat(c["says"]) not in text]
    with tempfile.TemporaryDirectory() as folder:
        with concurrent.futures.ThreadPoolExecutor(o.jobs) as pool:
            jobs = []
            for nr, c in enumerate(claims):
                # A refusal comes before either backend, so once is enough.
                once = o.interpret or "refused" in c
                for mode in ("--interpret",) if once else ("--interpret", "--native"):
                    jobs.append((c, mode, pool.submit(judge, c, loft, mode, folder, nr)))
            for c, mode, job in jobs:
                why = job.result()
                if why:
                    bad.append((c, why, mode[2:]))
    name = os.path.relpath(CLAIMS, ROOT)
    for c, why, where in sorted(bad, key=lambda b: b[0]["line"]):
        print(f"{name}:{c['line']}: {c['title']} [{where}]\n    {why}")
    print(f"{len(claims)} claims, {len({c['line'] for c, _, _ in bad})} do not hold")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
