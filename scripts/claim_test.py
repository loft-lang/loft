#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""claim.py, issue_rules.py and work-issues.sh against a tracker kept in a file.

The `gh` they find answers a plain `gh api` request and refuses everything else: an agent in the cloud
reaches GitHub through a proxy that refuses GraphQL, which `gh issue`, `gh label` and `gh pr` use.

    scripts/claim_test.py
"""

import argparse
import json
import os
import pathlib
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent

GH = '''#!/usr/bin/env python3
import json, os, re, sys, urllib.parse
args = sys.argv[1:]
if args[:1] != ["api"] or not args[1].startswith(("repos/", "search/issues")):
    sys.exit("refused, not a plain request: gh " + " ".join(args))
path, rest = args[1], args[2:]
store = os.environ["TRACKER"]
db = json.load(open(store, encoding="utf-8"))
method, fields, jq = "GET", [], None
while rest:
    a = rest.pop(0)
    if a == "-X": method = rest.pop(0)
    elif a == "-f": fields.append(tuple(rest.pop(0).split("=", 1)))
    elif a == "--jq": jq = rest.pop(0)
path, _, query = path.partition("?")
query = dict(urllib.parse.parse_qsl(query))
if method == "GET": query.update(fields)
tail = path.partition("loft-lang/loft/")[2]
stamp = "2026-01-02T00:00:%02dZ" % len(db["log"])
def save(): json.dump(db, open(store, "w", encoding="utf-8"))
def names(i): return [l["name"] for l in i["labels"]]
if path == "search/issues":
    if "closed" not in db: sys.exit("no answer")
    out = {"items": db["closed"]}
elif m := re.fullmatch(r"issues/(\\d+)(/.*)?", tail):
    issue, sub = next(i for i in db["issues"] if i["number"] == int(m[1])), m[2]
    if method == "GET" and not sub: out = issue
    elif method == "GET": out = db["comments"].get(m[1], [])
    else:
        db["log"].append(method + " " + tail)
        if method == "POST" and sub == "/comments":
            db["comments"].setdefault(m[1], []).append({"body": dict(fields)["body"], "created_at": stamp})
            issue["comments"] += 1
        elif method == "POST": issue["labels"] += [{"name": v} for k, v in fields if v not in names(issue)]
        else: issue["labels"] = [l for l in issue["labels"] if l["name"] != sub.rpartition("/")[2]]
        save(); out = {}
elif tail == "issues" and method == "POST":
    db["log"].append("POST issues")
    f = dict(fields); n = 100
    db["issues"].append({"number": n, "title": f["title"], "body": f["body"], "state": "open", "comments": 0,
        "created_at": stamp, "labels": [{"name": v} for k, v in fields if k == "labels[]"]})
    save(); out = {"html_url": "https://example.invalid/100"}
elif tail == "issues":
    want = [w for w in query.get("labels", "").split(",") if w]
    out = [i for i in db["issues"] if i["state"] == "open" and set(want) <= set(names(i))]
elif tail == "labels": out = [{"name": n} for n in db["labels"]]
else: sys.exit("no such path: " + tail)
if not jq: print(json.dumps(out))
elif jq == ".html_url": print(out["html_url"])
elif jq == ".[]": [print(json.dumps(i)) for i in out]
elif jq == ".[].name": [print(i["name"]) for i in out]
elif jq.endswith("| .number"): [print(i["number"]) for i in out if "pull_request" not in i]
else:
    hidden = {"fixed-pending-merge", "status:planned", "next-release", "in-progress"}
    for i in out:
        if "pull_request" in i or hidden & set(names(i)): continue
        sev = next((n for n in names(i) if n.startswith("sev:")), "sev:zzz")
        print(sev + "\\t#%d  %s" % (i["number"], i["title"]))
'''


def issue(n, title, labels, body="", **more):
    return {"number": n, "title": title, "labels": [{"name": name} for name in labels], "body": body,
            "state": "open", "comments": 0, "created_at": "2026-01-01T00:00:00Z", **more}


def main():
    argparse.ArgumentParser(description=__doc__).parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        (tmp / "gh").write_text(GH, encoding="utf-8")
        (tmp / "gh").chmod(0o755)
        store = tmp / "tracker.json"
        start = json.dumps({
            "log": [], "comments": {}, "labels": ["bug", "sev:low", "sev:high", "in-progress", "next-release"],
            "issues": [issue(1, "low one", ["bug", "sev:low"], "Rules: B-Copy, H-FreeTwice\n"), issue(2, "high one", ["bug", "sev:high"], "Rules: B-Copy\n"),
                       issue(3, "a request", ["bug"], pull_request={}), issue(4, "parked", ["next-release"]),
                       issue(5, "held", ["in-progress"], "claim: far/away@b — first")]})
        store.write_text(start, encoding="utf-8")
        env = {**os.environ, "PATH": os.pathsep.join([str(tmp), os.environ['PATH']]), "TRACKER": str(store), "LOFT_STREAM": "here/x@y"}

        def run(script, *args):
            tool = "bash" if script.endswith(".sh") else sys.executable
            r = subprocess.run([tool, str(HERE / script), *args], capture_output=True, text=True, env=env)
            return r.returncode, r.stdout + r.stderr

        def expect(what, got, code, *words):
            if got[0] != code or any(word not in got[1] for word in words):
                sys.exit(f"claim_test: {what}: wanted {code} with {words}, got {got}")

        tracker = lambda: json.loads(store.read_text(encoding="utf-8"))
        expect("a free issue", run("claim.py", "check", "1"), 0, "free")
        expect("a claim", run("claim.py", "take", "1", "--why", "why"), 0, "claimed by here/x@y")
        expect("a claim stands without the set under its rules", run("claim.py", "take", "2"), 0, "claimed by", "--issue 2")
        run("claim.py", "release", "2")
        db = tracker()
        db["closed"] = [issue(9, "cured one", ["bug"], "breaks (`B-Copy`)", state="closed", closed_at="2999-01-01T00:00:00Z")]
        store.write_text(json.dumps(db), encoding="utf-8")
        for script in ("claim.py", "take", "1"), ("issue_rules.py", "--issue", "1"):
            expect("the set under its rules", run(*script), 0,
                   "B-Copy (binding): 1 other open, 1 cured", "#2  high one", "#9  cured one", "sites B-Copy")
        expect("the rules of the open issues", run("issue_rules.py"), 0, "#5  held")
        expect("its holder", run("claim.py", "check", "1"), 0, "this stream")
        expect("a held issue", run("claim.py", "take", "5"), 1, "held", "far/away@b")
        expect("the list of claims", run("claim.py", "mine"), 0, "#1 ", "another stream, no fix pushed: 1")
        expect("a release", run("claim.py", "release", "1"), 0, "released")
        assert tracker()["issues"][0]["labels"] == [{"name": "bug"}, {"name": "sev:low"}], "the label is taken off"
        text = tmp / "body.md"
        text.write_text("@the text\n", encoding="utf-8")
        before = tracker()["log"]
        expect("a body that names no rule", run("claim.py", "file", "--title", "t", "--body-file", str(text)),
               2, "no `Rules:` line")
        text.write_text("@the text\n\nRules: none\n", encoding="utf-8")
        expect("a misspelled label", run("claim.py", "file", "--title", "t", "--body-file", str(text), "--label", "bgu"),
               2, "no such label 'bgu'")
        assert tracker()["log"] == before, "nothing is filed without a rule or with a misspelled label"
        expect("a filed issue", run("claim.py", "file", "--title", "t", "--body-file", str(text), "--label", "bug"),
               0, "example.invalid/100")
        filed = tracker()["issues"][-1]
        assert filed["body"].startswith("@the text") and "claim: here/x@y" in filed["body"], filed

        got = run("work-issues.sh")
        expect("the board", got, 0, "work issues: 2", "parked for the next release: 1")
        assert got[1].index("#2  high one") < got[1].index("#1  low one"), "the severity orders the list"
        assert "a request" not in got[1], "a pull request is no issue"
        expect("the count", run("work-issues.sh", "--count", "--label", "sev:high"), 0, "1")
        expect("an unknown label", run("work-issues.sh", "--label", "sev:hihg"), 2, "no such label")
        store.unlink()
        expect("no tracker, claim", run("claim.py", "check", "1"), 2, "failed")
        expect("no tracker, board", run("work-issues.sh", "--count"), 2, "cannot ask")
    print("claim_test: ok")


if __name__ == "__main__":
    main()
