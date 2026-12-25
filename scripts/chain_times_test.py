#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`scripts/chain_times.py` and the step table it keeps, with a stand-in for `gh` and no network."""
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path[:0] = [os.path.join(ROOT, "scripts"), os.path.join(ROOT, "selfhost", "bench")]
import step_timings  # noqa: E402

T = "2026-01-02T10:%02d:%02dZ"
RUN = {"id": 7, "run_attempt": 2, "path": "w.yml", "head_branch": "integration", "head_sha": "a" * 40,
       "head_commit": {"message": "One\n\ntwo"}, "created_at": T % (0, 0)}
JOBS = [
    {"name": "late", "status": "completed", "conclusion": "failure", "labels": ["ubuntu-latest"], "created_at": T % (1, 0),
     "started_at": T % (3, 5), "completed_at": T % (4, 0),
     "steps": [{"number": 1, "name": "Build\tit", "conclusion": "failure", "started_at": T % (3, 6), "completed_at": T % (3, 50)},
               {"number": 2, "name": "Offer", "conclusion": "skipped", "started_at": T % (3, 50), "completed_at": T % (3, 50)}]},
    {"name": "early", "status": "completed", "conclusion": "success", "created_at": T % (0, 10), "started_at": T % (0, 15),
     "completed_at": T % (0, 45), "steps": []},
    {"name": "never", "status": "completed", "conclusion": "skipped", "created_at": T % (0, 0), "started_at": T % (0, 0),
     "completed_at": T % (0, 0), "steps": []},
    {"name": "this one", "status": "in_progress", "conclusion": None, "created_at": T % (5, 0), "started_at": T % (5, 1),
     "completed_at": None, "steps": []}]
GH = f"""#!{sys.executable}
import json, os, sys
a, d = sys.argv[1:], os.environ["GH_DIR"]
open(d + "/calls", "a", encoding="utf-8").write(json.dumps(a) + "\\n")
if a[0] == "api":
    print(open(d + ("/jobs" if "--paginate" in a else "/run"), encoding="utf-8").read())
elif a[1] == "view" and not os.path.exists(d + "/release"):
    sys.exit(os.environ.get("GH_SAYS", "release not found"))
elif a[1] == "create":
    open(d + "/release", "w", encoding="utf-8").close()
"""


class Kept(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.d = tmp.name
        for name, text in (("gh", GH), ("run", json.dumps(RUN)), ("jobs", "\n".join(map(json.dumps, JOBS)))):
            with open(os.path.join(self.d, name), "w", encoding="utf-8") as f:
                f.write(text)
        os.chmod(os.path.join(self.d, "gh"), 0o755)
        self.tables = os.path.join(self.d, "in")
        for name in ("times-suite-0/suite.xml", "times-programs/machine.txt", "emitted-c-1/emit.tsv", "emitted-c-1/0001-a.diff"):
            os.makedirs(os.path.dirname(os.path.join(self.tables, name)), exist_ok=True)
            with open(os.path.join(self.tables, name), "w", encoding="utf-8") as f:
                f.write(name)

    def run_it(self, *more, **env):
        return subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "chain_times.py"), "keep", "--run", "7",
                               "--tables", self.tables, *more], capture_output=True, text=True,
                              env={**os.environ, "PATH": self.d + os.pathsep + os.environ["PATH"], "GH_DIR": self.d, **env})

    def calls(self):
        with open(os.path.join(self.d, "calls"), encoding="utf-8") as f:
            return [json.loads(x) for x in f]

    def test_the_archive_holds_the_run_its_jobs_and_the_tables(self):
        p = self.run_it("--dry-run", "--out", self.d)
        self.assertEqual(p.returncode, 0, p.stderr)
        with tarfile.open(os.path.join(self.d, f"pass-{'a' * 10}-7-2.tar.gz")) as tar:
            files = {m.name for m in tar.getmembers() if m.isfile()}
            jobs = tar.extractfile("jobs.tsv").read().decode().splitlines()
            about = json.load(tar.extractfile("run.json"))
        self.assertEqual(files, {"run.json", "jobs.tsv", "tables/times-suite-0/suite.xml", "tables/times-programs/machine.txt",
                                 "tables/emitted-c-1/emit.tsv"})
        self.assertEqual([about["commit"], about["subject"], about["attempt"]], ["a" * 40, "One", 2])
        self.assertEqual([x.split("\t")[:6] for x in jobs[1:]],
                         [["early", "0", "", "success", "5", "30"], ["late", "0", "", "failure", "125", "55"],
                          ["late", "1", "Build it", "failure", "", "44"]])
        self.assertIn("/attempts/2/jobs", " ".join(self.calls()[1]))
        self.assertFalse([c for c in self.calls() if c[0] == "release"], "a dry run asks nothing of the release")

    def test_a_new_month_gets_its_release_once(self):
        for _ in range(2):
            p = self.run_it()
            self.assertEqual(p.returncode, 0, p.stderr)
        does = [c[1:3] for c in self.calls() if c[0] == "release"]
        tag = "timings-2026-01"
        self.assertEqual(does, [["view", tag], ["create", tag], ["upload", tag], ["view", tag], ["upload", tag]])
        made = next(c for c in self.calls() if c[:2] == ["release", "create"])
        self.assertTrue({"--prerelease", "--latest=false"} <= set(made))

    def test_no_answer_is_no_new_release(self):
        p = self.run_it(GH_SAYS="HTTP 502")
        self.assertNotEqual(p.returncode, 0)
        self.assertFalse([c for c in self.calls() if c[1] == "create"])


class Steps(unittest.TestCase):
    def test_each_thread_reports_the_process_it_ran(self):
        step_timings.enable()
        code = "b = bytearray({0} * 60_000_000)\nfor _ in range({0} * 3_000_000): pass"

        def work(name, size):
            with step_timings.program(name, "check"):
                subprocess.run([sys.executable, "-c", code.format(size)], capture_output=True)
                try:
                    subprocess.run([sys.executable, "-c", "import time; time.sleep(60)"], timeout=0.5)
                except subprocess.TimeoutExpired:
                    pass
        both = [threading.Thread(target=work, args=a) for a in (("small", 1), ("big", 4))]
        for t in both:
            t.start()
        for t in both:
            t.join()
        with tempfile.TemporaryDirectory() as d:
            step_timings.write(os.path.join(d, "new", "steps.tsv"))
            with open(os.path.join(d, "new", "steps.tsv"), encoding="utf-8") as f:
                head, *rows = [x.rstrip("\n").split("\t") for x in f]
        rows = [dict(zip(head, r)) for r in rows]
        self.assertEqual(sorted((r["program"], r["timed_out"]) for r in rows),
                         [("big", "0"), ("big", "1"), ("small", "0"), ("small", "1")])
        done = {r["program"]: r for r in rows if r["timed_out"] == "0"}
        self.assertGreater(int(done["big"]["cpu_ms"]), 2 * int(done["small"]["cpu_ms"]))
        self.assertGreater(int(done["big"]["peak_kib"]), 200_000)
        self.assertLess(int(done["small"]["peak_kib"]), 150_000)
        self.assertTrue(all(r["peak_kib"] for r in rows), "a process that was stopped has its figures too")


if __name__ == "__main__":
    unittest.main()
