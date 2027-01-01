#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What `lil_check.py` leaves out and how it bounds a program; needs no tool and no loft.

  python3 selfhost/bench/lil_check_test.py
"""
import contextlib
import io
import os
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lil_check  # noqa: E402


class SlowPrograms(unittest.TestCase):
    """What `lil_check.py` leaves out of a run that names no program."""

    def test_the_list_only_shrinks(self):
        """No program may join: one that is slow is a defect of the front end to cure."""
        self.assertEqual(set(lil_check.SLOW_PROGRAMS), set())

    def test_what_is_left_out_is_said(self):
        with mock.patch.dict(lil_check.SLOW_PROGRAMS, {"slow.loft": "400 s"}, clear=True):
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                kept = lil_check.leave_out_slow(["a.loft", "slow.loft"])
            self.assertEqual(kept, ["a.loft"])
            self.assertIn("NOT CHECKED\tslow.loft\t", out.getvalue())

    def test_the_parts_of_a_changed_run_are_the_whole_of_it(self):
        with mock.patch.dict(lil_check.SLOW_PROGRAMS, {"slow.loft": "400 s"}, clear=True):
            names = [f"tests/scripts/{i}-a.loft" for i in range(200)] + ["slow.loft"]
            with contextlib.redirect_stdout(io.StringIO()):
                whole = lil_check.changed_part(names, None)
                parts = [lil_check.changed_part(names, (k, 4)) for k in range(4)]
            self.assertEqual(len(whole), 200)
            self.assertTrue(all(parts))
            self.assertEqual(sorted(n for p in parts for n in p), sorted(whole))

    def test_the_long_programs_are_spread_by_their_time(self):
        long = lil_check.LONG_PROGRAMS
        names = [*long, *(f"tests/scripts/{i}-a.loft" for i in range(200))]
        for n in (4, 6):
            parts = [lil_check.in_shard(names, (k, n)) for k in range(n)]
            self.assertEqual(sorted(p for part in parts for p in part), sorted(names))
            loads = [sum(long.get(p, 0) for p in part) for part in parts]
            self.assertLess(max(loads) - min(loads), 100, loads)

    def test_every_long_program_is_there(self):
        """A name that is moved or gone would be dealt for nothing."""
        self.assertEqual([p for p in lil_check.LONG_PROGRAMS if not os.path.isfile(os.path.join(lil_check.ROOT, p))], [])

    def test_the_sample_is_cut_as_the_workflow_cuts_it(self):
        """`tools-build.yml` runs part K of the sample 1/40 as shard 1+40K of 160."""
        names = [f"tests/scripts/{i}-a.loft" for i in range(4000)]
        parts = [lil_check.in_shard(names, (1 + 40 * k, 160)) for k in range(4)]
        self.assertTrue(all(parts))
        self.assertEqual(sorted(n for p in parts for n in p), sorted(lil_check.in_shard(names, (1, 40))))

    def test_rusts_run_gets_the_tools_and_no_failed_run_is_kept(self):
        """A program that runs `lil_loft.py` built the compiler inside Rust's run, until the limit."""
        vc = lil_check.verdict_cache
        with tempfile.TemporaryDirectory() as d:
            prog, loft = os.path.join(d, "p.loft"), os.path.join(d, "loft")
            with open(prog, "w", encoding="utf-8") as fh:
                fh.write("fn main() {}\n")
            with open(loft, "w", encoding="utf-8") as fh:
                fh.write('#!/bin/sh\necho "$LOFT_LIL_CGEN"; test -n "$LOFT_LIL_CGEN"\n')
            os.chmod(loft, 0o700)
            with mock.patch.dict(lil_check.RUN_TOOLS, clear=True), mock.patch.dict(vc._FAILED_RUNS, clear=True), \
                    mock.patch.object(vc, "closures", lambda *_: {"oracle": "o"}), \
                    mock.patch.object(vc, "_oracle_path", lambda *_: os.path.join(d, "kept.zp")):
                run = lambda: vc.tests_oracle(d, loft, prog, (), True, d, dict(os.environ), 20)
                self.assertEqual(run()[0], 1)
                self.assertFalse(os.path.exists(os.path.join(d, "kept.zp")))
                vc._FAILED_RUNS.clear()
                lil_check.RUN_TOOLS["LOFT_LIL_CGEN"] = "the-writer"
                self.assertEqual(run()[:2], (0, "the-writer\n"))
                self.assertTrue(os.path.exists(os.path.join(d, "kept.zp")))
        self.assertEqual([lil_check._of_oracle_exit(-9, True), lil_check._of_oracle_exit(1, True), lil_check._of_oracle_exit(1, False)],
                         ["not measured (the Rust loft was stopped: timeout or out of memory)", "differ silent-pass (oracle exit 1)", "oracle-fail exit 1"])
        kept = {"a": {"v": "not measured (the Rust loft was stopped: timeout or out of memory)"}, "b": {"fr": "oracle-fail exit 1"},
                "c": {"v": "agree"}, "d": {"fr": "fault exit 2"}, "e": {"co": "pass"},
                "f": {"co": "nobuild cc error"}, "g": {"stop": "exit 2"}, "h": {"stop": ""},
                "i": {"v": "refused a form"}, "j": {"v": "refused (exit 2)"}}
        with mock.patch.object(vc, "_read_vfile", lambda *_: kept), \
                mock.patch.object(vc, "_stage_verdict_file", lambda *_: ""):
            self.assertEqual(sorted(vc._stage_records("", {}, "")), ["c", "e", "h", "i"])

    @unittest.skipUnless(sys.platform == "linux", "the bound is Linux's")
    def test_a_process_past_its_memory_fails_by_itself(self):
        """In a process of its own, since the bound stays on whoever sets it."""
        code = ("import subprocess, sys, lil_check; lil_check.bound_memory(); "
                "sys.exit(subprocess.run([sys.executable, '-c', 'bytearray(1 << 30)'], "
                "stderr=subprocess.DEVNULL).returncode)")
        for gib, rc in (("0.5", 1), ("4", 0), ("0", 0)):
            env = {**os.environ, "LOFT_CHECK_MEMORY": gib}
            p = subprocess.run([sys.executable, "-c", code], env=env, cwd=os.path.dirname(lil_check.__file__))
            self.assertEqual(p.returncode, rc, f"{gib} GiB")

    def test_a_test_of_the_compiler_is_in_no_warm_up_batch(self):
        """One of them kept a batch, and the check of every program behind it, for 17 minutes."""
        at = lambda n: lil_check._reads_the_compiler(os.path.join(lil_check.ROOT, n))
        self.assertTrue(at("selfhost/tests/types_test.loft"))
        self.assertTrue(at("lib/loft_ir/tests/loft_ir_test.loft"))
        self.assertFalse(at("lib/process/tests/lines.loft"))
        self.assertFalse(at("../loft-suite/rules/heap/H-Drop/a.loft"))

    def test_plain_programs_compare_printed_text_and_refusals(self):
        """Every plain `main` program runs through the port front end and compares stdout."""
        self.assertFalse(hasattr(lil_check, "_is_legacy_plain"))
        self.assertTrue(lil_check._is_plain_prog('fn main() { println("12"); }\n'))
        self.assertTrue(lil_check._is_plain_prog('// @SCRIPT\nprintln("12");\n'))
        self.assertFalse(lil_check._is_plain_prog('#test\nfn t() {}\nfn main() {}\n'))
        self.assertFalse(lil_check._is_plain_prog('fn test_one() {}\nfn main() {}\n'))
        self.assertFalse(lil_check._is_plain_prog('// @EXPECT_ERROR: x\nfn main() {}\n'))
        self.assertFalse(lil_check._is_plain_prog('fn main() {}\n', fail_file=True))
        ok_line = "  ok    /p/a.loft  (1 fn: main)\n"
        self.assertEqual(
            lil_check._eval_vm_output(True, False, 0, "12\n", 0, "12\n" + ok_line, ""),
            ("agree", ["main"]),
        )
        self.assertEqual(
            lil_check._eval_vm_output(True, False, 0, "12", 0, "12" + ok_line, ""),
            ("agree", ["main"]),
        )
        self.assertEqual(
            lil_check._eval_vm_output(True, False, 0, "12\n", 0, "99\n" + ok_line, "")[0],
            "differ stdout mismatch",
        )
        self.assertEqual(
            lil_check._eval_vm_output(
                False, False, 0, "5\n  ok    /p/a.loft  (1 fn: main)\n", 0, "6\n" + ok_line, "",
                compare_stdout=True,
            )[0],
            "differ stdout mismatch",
        )


    def test_given_stages_without_run_front_still_hand_a_runner_shim_and_ephemeral_cache(self):
        """`loft-in-loft.yml` builds `stages/<tool>/<tool>` without `run_front`: child `lil_loft.py`
        tests must still receive `LOFT_LIL_RUNNER`, and `verdict_cache` redirects to the run's
        scratch directory so 24-file warm-up batching works without touching the checkout cache."""
        with tempfile.TemporaryDirectory() as d:
            stages = tuple(os.path.join(d, "stages", n, n) for n in lil_check.scratch.STAGES)
            for s in stages:
                os.makedirs(os.path.dirname(s), exist_ok=True)
                with open(s, "w", encoding="utf-8") as fh:
                    fh.write("#!/bin/sh\necho 'usage: stage'\n")
                os.chmod(s, 0o755)
            shim = lil_check.scratch.write_runner_shim(lil_check.ROOT, stages, os.path.join(d, "tmp"))
            self.assertTrue(os.access(shim, os.X_OK))
            with open(shim, encoding="utf-8") as fh:
                txt = fh.read()
            for k, exe in zip(("LOFT_LIL_ELAB", "LOFT_LIL_MIDDLE", "LOFT_LIL_VM"), stages):
                self.assertIn(f'{k}="{exe}"', txt)
            default_root = lil_check.verdict_cache.cache_root()
            ephemeral = os.path.join(d, "ephemeral-vc")
            try:
                lil_check.verdict_cache.set_cache_root(ephemeral)
                self.assertEqual(lil_check.verdict_cache.cache_root(), ephemeral)
                self.assertNotEqual(ephemeral, default_root)
            finally:
                lil_check.verdict_cache.set_cache_root(None)
            self.assertEqual(lil_check.verdict_cache.cache_root(), default_root)


class CutOff(unittest.TestCase):
    """A run that takes too long says how far it came."""

    def test_past_the_budget_nothing_starts_and_a_running_command_ends(self):
        budget = lil_check.Budget()
        with mock.patch.object(lil_check, "BUDGET", budget):
            budget.start(0)
            self.assertFalse(budget.over())
            self.assertEqual(budget.bound(300), 300)
            budget.start(1)
            begun = time.monotonic()
            self.assertEqual(lil_check._proc_untimed(["sleep", "20"], dict(os.environ), 300), (-9, "", "timeout"))
            self.assertEqual(lil_check._proc_untimed(["sleep", "20"], dict(os.environ), 300), (-9, "", "timeout"))
            self.assertLess(time.monotonic() - begun, 10)
            self.assertEqual(lil_check.check(__file__, "", "", "", "", "", {}, 300), ("not reached", "not reached"))

    def test_the_line_names_what_has_run_for_a_minute(self):
        said = lil_check.Progress("programs checked", 9)
        said.done = 4
        now = time.monotonic()
        with mock.patch.dict(lil_check.RUNNING, {"long.loft": now - 125, "short.loft": now - 3}, clear=True):
            self.assertEqual(said.line(), "0 min: 4 of 9 programs checked; at long.loft for 125 s")

    def test_a_run_with_a_budget_takes_the_ordinary_programs_first(self):
        names = ["lib/loft_ir/tests/loft_ir_test.loft", "loft-suite/rules/a.loft", "selfhost/tests/fill_test.loft",
                 "selfhost/tests/zz_test.loft", "tests/scripts/b.loft"]
        paths = {n: os.path.join(lil_check.ROOT, n) for n in names}
        self.assertEqual(lil_check.check_order(names, paths, 2400), [names[1], names[4], names[0], names[3], names[2]])
        self.assertEqual(lil_check.check_order(names, paths, 0), [names[0], names[2], names[3], names[1], names[4]])
        self.assertEqual(lil_check.check_order(names, paths, 2400, 2), [names[1], names[4], names[0], names[2], names[3]])
        self.assertEqual(lil_check.by_kind(names, {names[1], names[4]}, {names[2], names[3]}),
                         "ordinary: 2 of 3 right; its own tests: 0 of 2 right, 2 not reached")
        self.assertEqual(lil_check.long_ones({names[2]: 700.0, names[1]: 3.0, names[3]: 61.0, names[0]: 90.0}, {names[2]}),
                         [f"TIME\t{names[2]}\t700 s, then cut off by --budget", f"TIME\t{names[0]}\t90 s", f"TIME\t{names[3]}\t61 s"])

    def test_what_one_day_leaves_out_another_one_reaches(self):
        for count in (1, 2, 7, 80, 304):
            starts = [lil_check.own_start(day, count) for day in range(20000, 20007)]
            self.assertTrue(all(0 <= at < count for at in starts))
            a_third = -(-count // 3)
            self.assertEqual({(at + i) % count for at in starts for i in range(a_third)}, set(range(count)))
        self.assertEqual(lil_check.own_start(20000, 0), 0)
        self.assertEqual(lil_check.same_order(["lil_check.py", "--budget", "9"], 4), "python3 lil_check.py --budget 9 --day 4")
        self.assertEqual(lil_check.same_order(["lil_check.py", "--day", "4"], 4), "python3 lil_check.py --day 4")

    def test_a_program_that_is_not_right_says_what_failed(self):
        """An `oracle-fail exit 1` with no message left nobody a way to tell why."""
        run = [sys.executable, "-c", "import sys; print('  ok  a'); print('  FAIL  a.loft::g  —  assertion failed: 3'); sys.exit(1)"]

        def fake(f, *a, **kw):
            lil_check._proc(run, dict(os.environ), 60)
            lil_check._proc(run, dict(os.environ), 60)
            lil_check.SAID.differ("1\n2\n", "1\n3\n")
            return "oracle-fail exit 1", "pass"
        with mock.patch.object(lil_check, "check", fake), mock.patch.object(lil_check, "HARNESS_LOFT", sys.executable):
            verdict, seconds, said = lil_check._checked("a.loft")
        self.assertEqual(verdict[0], "oracle-fail exit 1")
        self.assertGreater(seconds, 0)
        self.assertEqual(said, ["the Rust loft: FAIL a.loft::g — assertion failed: 3",
                                "output line 2: the Rust loft prints '2', the port '3'"])

    def test_a_held_call_that_differs_is_told_with_both_texts(self):
        said = lil_check.SAID.told("  ok  a\n  FAIL  c.loft::t  —  assertion failed: 1 of the 2 of calls_x differ: one\n"
                                   "== one: --native p.loft: exit 1, not 0\nsaid:\nno clang\nnot:\nok\n")
        self.assertEqual(said, ["FAIL c.loft::t — assertion failed: 1 of the 2 of calls_x differ: one",
                                "== one: --native p.loft: exit 1, not 0", "said:", "no clang", "not:", "ok"])

    def test_a_held_call_keeps_the_lines_that_are_said_twice(self):
        text = "FAIL t\n== one: p.loft\nsaid:\nfree 1\nfree 1\nnot:\nfree 1\n"
        lil_check.SAID.begin()
        for _ in range(2):
            lil_check.SAID.note("interpreter", 1, text, "")
        self.assertEqual(lil_check.SAID.lines(), [f"interpreter: {x}" for x in text.splitlines()])
        cut = lil_check.SAID.told("== one: p.loft\n" + "free 1\n" * 60)
        self.assertEqual(len(cut), lil_check.SAID.HELD + 1)
        self.assertEqual(cut[-1], "… cut here, 21 more lines")

    def test_the_table_of_steps_is_there_while_the_run_goes_on(self):
        steps = lil_check.step_timings
        with tempfile.TemporaryDirectory() as d, mock.patch.object(steps, "_ON", True), \
                mock.patch.object(steps, "_ROWS", []):
            path = os.path.join(d, "t", "steps.tsv")
            steps.stream(path)
            steps.record(["cc", "-O1"], 2.0, 0, start=steps._T0 + 9)
            steps.record(["lil_vm"], 1.0, 0, start=steps._T0 + 5)
            with open(path, encoding="utf-8") as fh:
                live = fh.read().splitlines()
            steps.write(path)
            with open(path, encoding="utf-8") as fh:
                done = fh.read().splitlines()
        self.assertEqual([ln.split("\t")[2] for ln in live], ["step", "cc -O1", "lil_vm"])
        self.assertEqual([ln.split("\t")[2] for ln in done], ["step", "lil_vm", "cc -O1"])


if __name__ == "__main__":
    unittest.main()
