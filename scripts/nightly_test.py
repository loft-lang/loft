#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The nightly run read by its parts (night.py) and its one result (nightly_report.py), without GitHub.

    scripts/nightly_test.py
"""
import os
import re
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import night  # noqa: E402
import nightly_report as nightly  # noqa: E402

SOURCE = nightly.workflow(night.WORKFLOW)


def job(name, conclusion="success"):
    return {"name": name, "conclusion": conclusion, "html_url": "u"}


class Parts(unittest.TestCase):
    def test_a_job_belongs_to_the_file_it_was_called_from(self):
        got = night.by_part([job("ci.yml / Clippy"), job("miri.yml / Suite / x"), job("report"), job("miri.yml / tsan", "skipped")])
        self.assertEqual({p: [j["name"] for j in js] for p, js in got.items()}, {"ci.yml": ["Clippy"], "miri.yml": ["Suite / x"]})

    def test_a_part_is_red_through_any_of_its_jobs(self):
        said = lambda *c: night.conclusion([job("a", x) for x in c])
        self.assertEqual([said("success", "neutral"), said("success", "failure"), said("cancelled", "success"),
                          said("cancelled", "timed_out"), said("failure", None)],
                         ["success", "failure", "cancelled", "failure", None])

    def test_a_night_counts_for_the_parts_that_ran_in_it(self):
        jobs = {1: [job("ci.yml / a")], 2: [job("ci.yml / a", "failure"), job("switch-ab.yml / b")]}

        def ask(path):
            run = re.search(r"/runs/(\d+)/jobs", path)
            if run:
                return {"jobs": jobs[int(run[1])]}
            return {"workflow_runs": [{"id": n, "created_at": f"d{n}", "conclusion": "success"} for n in jobs]}
        read = lambda *parts, **more: [(r["created_at"], r["conclusion"]) for r in night.runs_of(ask, "r", *parts, **more)]
        self.assertEqual(read("ci.yml"), [("d1", "success"), ("d2", "failure")])
        self.assertEqual(read("ci.yml", "switch-ab.yml"), [("d2", "failure")])
        self.assertEqual(read("ci.yml", pick=lambda j: j["conclusion"] == "failure"), [("d2", "failure")])

    def test_every_part_is_called_under_the_name_of_its_file(self):
        called = re.findall(r"(?m)^    name: (\S+)\n(?:    .*\n)*?    uses: \./\.github/workflows/(\S+)$", SOURCE)
        self.assertEqual(len(called), len(re.findall(r"(?m)^    uses: ", SOURCE)))
        self.assertEqual([n for n, f in called if n != f], [])
        for part in {*night.GATE, *night.OUTSIDE}:
            self.assertIn(part, dict(called))

    def test_a_library_does_not_make_the_run_red_and_all_else_does(self):
        jobs = re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", SOURCE.split("\njobs:\n", 1)[1])
        for block in jobs:
            part = re.search(r"uses: \./\.github/workflows/(\S+)", block)
            if part:
                self.assertEqual("report_only: true" in block, part[1] in night.OUTSIDE, part[1])

    def test_only_a_run_of_the_default_branch_writes_an_issue_a_branch_or_a_pull_request(self):
        writes = re.compile(r"gh (?:issue|pr) (?:create|close|comment|merge)|git push|issue --publish|gh workflow run (?!.*--ref)")
        seen = 0
        for part in sorted({f for f in re.findall(r"uses: \./\.github/workflows/(\S+)", SOURCE)}):
            for block in re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", nightly.workflow(part)):
                code = "\n".join(row for row in block.splitlines() if not row.lstrip().startswith("#"))
                if writes.search(code):
                    seen += 1
                    self.assertIn("github.event.repository.default_branch", code, f"{part}: {block.splitlines()[0]}")
        self.assertGreater(seen, 3)

    def test_a_part_gets_the_rights_and_the_secrets_its_file_asks_for_and_no_more(self):
        rights = lambda text: dict(re.findall(r"([a-z-]+): (read|write)\b", re.sub(r"#.*", "", text)))
        most = lambda all_of: {k: "write" if any(r.get(k) == "write" for r in all_of) else "read" for r in all_of for k in r}
        own = rights(re.search(r"(?m)^permissions:\n((?:  .*\n)+)", SOURCE)[1])
        for block in re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", SOURCE.split("\njobs:\n", 1)[1]):
            part = re.search(r"uses: \./\.github/workflows/(\S+)", block)
            if not part:
                continue
            text = nightly.workflow(part[1])
            asked = most([rights(m) for m in re.findall(r"(?m)^ *permissions:(?: \{.*\}$|\n(?: +[a-z-]+: (?:read|write).*\n)+)", text)])
            given = re.search(r"(?m)^    permissions: (\{.*\})$", block)
            self.assertEqual(rights(given[1]) if given else own, asked, part[1])
            secret = {x for x in re.findall(r"secrets\.([A-Z_]+)", re.sub(r"(?m)^ *#.*", "", text)) if x != "GITHUB_TOKEN"}
            if "secrets: inherit" in block:
                self.assertTrue(secret, f"{part[1]} reads no secret")

    def test_a_night_of_another_branch_leaves_nothing_in_the_cache_store(self):
        weekly = {"ship-compare.yml"}   # started by hand on a branch, it goes on from the units it kept
        for part in sorted(set(re.findall(r"uses: \./\.github/workflows/(\S+)", SOURCE)) - weekly):
            for step in re.split(r"(?m)^(?=      - )", nightly.workflow(part)):
                step = re.sub(r"(?m)^ *#.*", "", step)
                self.assertNotIn("uses: actions/cache@", step, f"{part}: restores and saves in one step")
                if "uses: actions/cache/save@" in step:
                    self.assertIn("github.ref == 'refs/heads/main'", step, part)

    def test_the_result_waits_for_every_job(self):
        jobs = re.findall(r"(?m)^  ([a-z][a-z0-9-]*):\n", SOURCE.split("\njobs:\n", 1)[1])
        needs = re.search(r"needs: \[(which,[^\]]*)\]\n    if: \$\{\{ always", SOURCE)[1]
        self.assertEqual(sorted(re.split(r",\s*", needs) + ["report"]), sorted(jobs))


class Report(unittest.TestCase):
    def ask(self, *jobs, asked=("ci.yml", "lib-main-health.yml")):
        page, bad = nightly.report({"html_url": "run"}, list(jobs), asked)
        return page, [(p, j["name"]) for p, j in bad]

    def test_a_red_library_is_told_and_no_part_of_the_result(self):
        page, bad = self.ask(job("ci.yml / a"), job("lib-main-health.yml / web", "failure"))
        self.assertEqual(bad, [])
        self.assertIn("# Nightly: green", page)
        self.assertIn("[web](u) failure", page.split("## Libraries")[1])

    def test_a_red_job_of_loft_is_the_result(self):
        page, bad = self.ask(job("ci.yml / a", "timed_out"), job("ci.yml / b"), job("lib-main-health.yml / web"))
        self.assertEqual(bad, [("ci.yml", "a")])
        self.assertIn("| `ci.yml` | ❌ 1 of 2 | [a](u) timed_out |", page)

    def test_a_part_that_did_not_run_is_red(self):
        self.assertEqual(self.ask(job("ci.yml / a", "skipped"))[1], [("ci.yml", "nothing of it ran")])

    def test_the_weekly_parts_are_asked_in_their_night_only(self):
        every, weekly = nightly.parts_asked(SOURCE, False), nightly.parts_asked(SOURCE, True)
        self.assertIn("registry-validation.yml", every)
        self.assertEqual(set(weekly) - set(every), {"repro-build.yml", "switch-ab.yml", "ship-compare.yml"})

    def test_the_unsound_gates_are_read_from_their_marks(self):
        gates = nightly.Gates(nightly.workflow("miri.yml"))
        android = job("C backend sweep, Android (1/8)", "failure")
        self.assertEqual([gates.of(n)[1] for n in ("C backend poison sweep (3/6)", "C backend sweep, mingw (1/8)",
                                                   "Suite under beta", android["name"])], [True, True, False, False])
        every = [job(re.sub("…", "x", name)) for _, _, name, _ in gates.jobs]
        self.assertEqual(gates.not_green([*every, android]), [])
        self.assertEqual(gates.not_green([j for j in every if "ThreadSan" not in j["name"]] + [job("Miri hard-UB gate (x)", "failure")]),
                         ["Miri hard-UB gate (x)", "ThreadSanitizer (par/threading data-race gate) (did not run)"])


if __name__ == "__main__":
    unittest.main()
