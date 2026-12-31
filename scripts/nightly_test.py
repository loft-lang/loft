#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The nightly run read by its parts (night.py) and its one result (nightly_report.py), without GitHub.

    scripts/nightly_test.py
"""
import json
import os
import re
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import night  # noqa: E402
import nightly_plan  # noqa: E402
import nightly_report as nightly  # noqa: E402

SOURCE = night.workflow(night.WORKFLOW)
KINDS = {part: night.Jobs(night.workflow(part)) for part in set(night.GROUPS.values())}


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
            for block in re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", night.workflow(part)):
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
            text = night.workflow(part[1])
            asked = most([rights(m) for m in re.findall(r"(?m)^ *permissions:(?: \{.*\}$|\n(?: +[a-z-]+: (?:read|write).*\n)+)", text)])
            given = re.search(r"(?m)^    permissions: (\{.*\})$", block)
            self.assertEqual(rights(given[1]) if given else own, asked, part[1])
            secret = {x for x in re.findall(r"secrets\.([A-Z_]+)", re.sub(r"(?m)^ *#.*", "", text)) if x != "GITHUB_TOKEN"}
            if "secrets: inherit" in block:
                self.assertTrue(secret, f"{part[1]} reads no secret")

    def test_a_night_of_another_branch_leaves_nothing_in_the_cache_store(self):
        weekly = {"ship-compare.yml"}   # started by hand on a branch, it goes on from the units it kept
        for part in sorted(set(re.findall(r"uses: \./\.github/workflows/(\S+)", SOURCE)) - weekly):
            for step in re.split(r"(?m)^(?=      - )", night.workflow(part)):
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
        gates = KINDS["miri.yml"]
        android = job("C backend sweep, Android (1/8)", "failure")
        self.assertEqual([gates.of(n)[1] for n in ("C backend poison sweep (3/6)", "C backend sweep, mingw (1/8)",
                                                   "Suite under beta", android["name"])], [True, True, False, False])
        every = [job(re.sub("…", "x", name)) for _, _, name, _, _ in gates.jobs]
        self.assertEqual(gates.not_green([*every, android]), [])
        self.assertEqual(gates.not_green([j for j in every if "ThreadSan" not in j["name"]] + [job("Miri hard-UB gate (x)", "failure")]),
                         ["Miri hard-UB gate (x)", "ThreadSanitizer (par/threading data-race gate) (did not run)"])

    def test_an_answer_of_another_day_is_shown_as_that_and_its_red_counts(self):
        old = {"id": 7, "created_at": "2026-12-19T06:00:00Z", "event": "schedule", "head_sha": "a" * 40}
        page, bad = self.ask(job("miri.yml / new"), {**job("miri.yml / x", "failure"), "from": old, "group": "rest"},
                             {**job("miri.yml / y"), "from": old, "group": "rest"}, asked=("miri.yml",))
        self.assertEqual(bad, [("miri.yml", "x")])
        self.assertIn("| `miri.yml` | ✅ 1 of 1 |", page)
        self.assertIn("| `miri.yml`, rest | not repeated, same commit as 2026-12-18 | 1 of 2 | [x](u) failure |", page)

    def test_what_saturday_last_said_is_told_and_is_no_part_of_the_result(self):
        old = {"id": 7, "created_at": "2026-12-20T06:00:00Z", "event": "schedule", "head_sha": "a" * 40}
        last = [{**job("miri.yml / ASan UAF/OOB sweep (macos-latest)", "failure"), "from": old, "group": "saturday"}]
        page, bad = nightly.report({"html_url": "run"}, [job("miri.yml / b")], ("miri.yml",), last)
        self.assertEqual(bad, [])
        self.assertIn("last asked on 2026-12-19, of `aaaaaaaaaa` | 1 of 1 | [ASan UAF/OOB sweep (macos-latest)](u) failure", page)
        self.assertEqual(KINDS["miri.yml"].not_green([{**last[0], "name": "ASan UAF/OOB sweep (macos-latest)"}])[0],
                         "ASan UAF/OOB sweep (macos-latest) (2026-12-19)")


class Again(unittest.TestCase):
    """What a night leaves out, over the runs GitHub would name for the commit `s`."""

    def setUp(self):
        name = lambda text, leg: text.replace("Test (…)…", "Test (macos-latest) [heavy]").replace("…/6", "1/6").replace("…", leg)
        self.jobs = {g: [f"{part} / {name(n, '1')}" for _, _, n, _, own in KINDS[part].jobs if own == g]
                     for g, part in night.GROUPS.items()}
        self.saturday = [f"miri.yml / {n}" + ("0/4)" if n.endswith("(") else "") for n in night.SATURDAY]
        self.runs = {}

    def run_of(self, number, event, jobs, sha="s", conclusion="failure"):
        self.runs[number] = ({"id": number, "event": event, "head_sha": sha, "conclusion": conclusion, "html_url": "u",
                              "created_at": f"2026-12-{number:02}T06:00:00Z"}, jobs)

    def push(self, number, jobs=None, conclusion="failure"):
        self.run_of(number, "push", jobs or [job(n.partition(" / ")[2]) for n in self.jobs["ci"]], conclusion=conclusion)

    def night(self, number, *groups, sha="s", more=()):
        self.run_of(number, "schedule", [job(n) for g in groups for n in self.jobs[g]] + list(more), sha)

    def ask(self, path):
        one = re.search(r"/runs/(\d+)(/jobs)?", path)
        if one:
            run, jobs = self.runs[int(one[1])]
            return {"jobs": jobs} if one[2] else run
        event = "push" if "/ci.yml/" in path else "schedule"
        return {"workflow_runs": [r for r, _ in reversed(self.runs.values()) if r["event"] == event]}

    def plan(self, weekly=False):
        return nightly_plan.plan(self.ask, "r", "s", weekly)

    def test_every_group_has_jobs_and_the_world_has_none(self):
        self.assertEqual([g for g in night.GROUPS if not self.jobs[g]], [])
        for part, name in (("miri.yml", "Dependency advisories (cargo audit over Cargo.lock)"), ("miri.yml", "Suite under beta"),
                           ("miri.yml", "Library health audit (informational)"), ("ci.yml", "registry re-signed this week"),
                           ("ci.yml", "library registry coverage (ubuntu, advisory)")):
            self.assertEqual(KINDS[part].of(name)[::2], (name.replace("beta", "…"), ""))

    def test_a_push_run_that_ended_is_the_answer_and_a_cancelled_one_is_none(self):
        self.push(3)
        self.assertEqual(self.plan(), (["ci"], [3], [], []))
        self.push(3, conclusion="cancelled")
        self.assertEqual(self.plan(), ([], [], [], []))

    def test_a_leg_without_an_answer_runs_and_any_other_job_without_one_brings_all(self):
        full = [job(n.partition(" / ")[2]) for n in self.jobs["ci"]]
        self.push(3, full + [job("Test (macos-latest) [rest-a]", "cancelled"), job("C backend sweep (4/6)", "timed_out")])
        self.assertEqual(self.plan(), (["ci"], [3], [{"os": "macos-latest", "shard": "rest-a"}], [4]))
        self.push(3, [j if j["name"] != "Clippy" else job("Clippy", "cancelled") for j in full])
        self.assertEqual(self.plan()[0], [])

    def test_the_same_commit_is_asked_once_and_another_one_anew(self):
        self.push(1)
        self.night(2, "link", "sanitizers", "sweeps", "rest")
        self.assertEqual(self.plan()[:2], (list(night.GROUPS), [2, 1]))
        self.night(2, "link", "sanitizers", "sweeps", "rest", sha="t")
        self.assertEqual(self.plan()[:2], (["ci"], [1]))

    def test_the_answers_are_found_past_a_night_that_took_them_over(self):
        self.night(2, "sanitizers")
        self.night(3, "link")
        self.assertEqual(self.plan()[:2], (["link", "sanitizers"], [3, 2]))

    def test_saturday_takes_no_answer_that_lacks_its_checks(self):
        self.night(2, "sanitizers", "sweeps", "rest")
        self.assertEqual(self.plan(weekly=True)[0], ["rest"])
        self.night(2, "sanitizers", "sweeps", "rest", more=[job(n) for n in self.saturday])
        self.assertEqual(self.plan(weekly=True)[0], ["sanitizers", "sweeps", "rest"])

    def test_the_name_of_the_report_brings_the_answers_back(self):
        self.push(1, [job("Clippy"), job("Test (macos-latest) [heavy]", "failure"), job("Test (macos-latest) [rest-a]", "cancelled")])
        self.night(2, "sweeps", more=[job("miri.yml / Lowering census", "failure"), job("ci.yml / Clippy", "failure")])
        self.night(3, more=[job("ci.yml / Test (macos-latest) [rest-a]"), job("report (not repeated: ci rest, from 2 1)")])
        got = night.standing(self.ask, "r", self.runs[3][0])
        self.assertEqual([(j["name"], j["conclusion"], j["from"]["id"], j["group"]) for j in got if "from" in j],
                         [("miri.yml / Lowering census", "failure", 2, "rest"), ("ci.yml / Clippy", "failure", 2, "ci"),
                          ("ci.yml / Test (macos-latest) [heavy]", "failure", 1, "ci")])
        self.assertEqual([r["conclusion"] for r in night.runs_of(self.ask, "r", "ci.yml")], ["failure", "failure"])

    def test_saturdays_checks_stand_until_they_are_asked_again(self):
        self.night(2, more=[job(n, "failure") for n in self.saturday])
        self.night(3, "sanitizers", sha="t")
        stands = lambda n: [j["name"] for j in night.saturday(self.ask, "r", *self.runs[n])]
        self.assertEqual((stands(2), stands(3)), ([], self.saturday))

    def test_the_name_that_is_read_is_the_name_that_is_written(self):
        written = re.search(r"(?m)^    name: .report\$\{\{ needs\.which\.outputs\.said && format\('(.*)', needs.*\) \}\}.$", SOURCE)[1]
        self.assertTrue(night.KEPT.match("report" + written.replace("{0}", "ci link, from 53002282775 12")))

    def test_saturdays_checks_are_what_an_ordinary_night_lacks(self):
        """The matrices of miri.yml, as `ordinary` cuts them."""
        source, missing = night.workflow("miri.yml"), set()
        for block in re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", source):
            cut = re.search(r"inputs\.ordinary\s*&& '(\[.*?\])'\s*\|\| '(\[.*\])'", block)
            if not cut:
                continue
            short, full = (json.loads(x) for x in cut.groups())
            self.assertTrue(all(x in full for x in short))
            name = re.search(r"(?m)^    name: (.+)$", block)[1]
            for leg in (x for x in full if x not in short):
                leg = leg if isinstance(leg, dict) else {"os": leg}
                missing.add(re.sub(r"\$\{\{ matrix\.(\w+) \}\}", lambda m: str(leg[m[1]]), name))
        self.assertEqual({next((n for n in night.SATURDAY if m.startswith(n)), m) for m in missing}, set(night.SATURDAY))
        for name, group in night.SATURDAY.items():
            self.assertEqual(KINDS["miri.yml"].of(name + ("0/4)" if name.endswith("(") else ""))[2], group)


if __name__ == "__main__":
    unittest.main()
