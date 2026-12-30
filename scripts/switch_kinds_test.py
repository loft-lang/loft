#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The cells of `switch_kinds.py` and of what `switch_ab.py` compares, on small trees of their own.

    scripts/switch_kinds_test.py
"""
import argparse
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import switch_ab as ab  # noqa: E402
import switch_kinds as sk  # noqa: E402

KEYS = '''/// LOFT_NO_COMMENT is only named here.
pub fn fold_enabled() -> bool {
    !env_set("LOFT_NO_FOLD")
}
'''
FOLD = '''fn fold(a: i32) -> i32 {
    if !keys::fold_enabled() {
        return a;
    }
    a + 1
}

fn apart() -> i32 {
    7
}
'''
WALK = '''fn enabled() -> bool { !env_set("LOFT_NO_WALK") }

fn walk() -> i32 {
    if enabled() { 1 } else { 2 }
}
'''
OTHER = '''fn enabled() -> bool { true }

fn other() -> i32 {
    if enabled() { 1 } else { 2 }
}
'''
LONG = 'fn long() {\n    if env_set("LOFT_NO_LONG") {\n        return;\n    }\n' + "    step();\n" * 200 + "    last();\n}\n"
WORDS = "LOFT_NO_FOLD\toptimisation\nLOFT_NO_LONG\toptimisation\nLOFT_NO_WALK\toptimisation\n"


class Kinds(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        for name, value in (("HERE", self.tmp.name), ("REGISTER", os.path.join(self.tmp.name, "scripts", "switch_kinds.tsv")),
                            ("TEXTS", os.path.join(self.tmp.name, "scripts", "switch_texts.tsv"))):
            self.addCleanup(setattr, sk, name, getattr(sk, name))
            setattr(sk, name, value)
        old = os.environ.get("LOFT_SUITE_DIR")
        self.addCleanup(lambda: os.environ.pop("LOFT_SUITE_DIR") if old is None else os.environ.update(LOFT_SUITE_DIR=old))
        os.environ["LOFT_SUITE_DIR"] = os.path.join(self.tmp.name, "suite")
        self.put("src/keys.rs", KEYS)
        self.put("src/fold.rs", FOLD)
        self.put("src/walk.rs", WALK)
        self.put("src/other.rs", OTHER)
        self.put("src/long.rs", LONG)
        self.put("scripts/switch_kinds.tsv", WORDS)
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "commit", "-qm", "start")

    def put(self, name, text):
        path = os.path.join(self.tmp.name, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.tmp.name, check=True)

    def changed(self):
        return sk.changed("HEAD", False)

    def test_nothing_changed(self):
        self.assertEqual(self.changed(), [])

    def test_the_function_that_asks_through_another_counts(self):
        self.put("src/fold.rs", FOLD.replace("a + 1", "a + 2"))
        self.assertEqual(self.changed(), ["LOFT_NO_FOLD"])

    def test_a_function_beside_it_does_not(self):
        self.put("src/fold.rs", FOLD.replace("7", "8"))
        self.assertEqual(self.changed(), [])

    def test_a_comment_a_layout_and_a_move_do_not(self):
        self.put("src/fold.rs", "// new\n" + FOLD.replace("a + 1", "a  + 1 // the next"))
        self.assertEqual(self.changed(), [])

    def test_a_name_two_files_define_is_each_files_own(self):
        self.put("src/other.rs", OTHER.replace("{ 2 }", "{ 3 }"))
        self.assertEqual(self.changed(), [])
        self.put("src/walk.rs", WALK.replace("{ 2 }", "{ 3 }"))
        self.assertEqual(self.changed(), ["LOFT_NO_WALK"])

    def test_the_far_end_of_a_long_function_does_not_count(self):
        self.put("src/long.rs", LONG.replace("last()", "end()"))
        self.assertEqual(self.changed(), [])
        self.put("src/long.rs", LONG.replace("return;", "return ;;"))
        self.assertEqual(self.changed(), ["LOFT_NO_LONG"])

    def test_a_new_switch_is_changed(self):
        self.put("src/new.rs", 'fn new() { if env_set("LOFT_NO_NEW") {} }\n')
        self.put("scripts/switch_kinds.tsv", WORDS.replace("LOFT_NO_WALK", "LOFT_NO_NEW\toptimisation\nLOFT_NO_WALK"))
        self.assertEqual(self.changed(), ["LOFT_NO_NEW"])

    def test_the_register_is_checked(self):
        self.assertEqual(sk.check(), 0)
        self.put("src/new.rs", 'fn new() { if env_set("LOFT_NO_NEW") {} }\n')
        self.assertEqual(sk.check(), 1)
        self.put("src/new.rs", "")
        self.put("suite/rules/a/b/c.loft", "// @catches: LOFT_NO_FOLD — a wrong answer\n")
        self.assertEqual(sk.check(), 1)

    def test_an_optimisation_that_is_not_compared_says_why(self):
        self.put("scripts/switch_kinds.tsv", WORDS.replace("LOFT_NO_WALK\toptimisation\n", "LOFT_NO_WALK\toptimisation\toff, it is refused\n"))
        self.assertEqual(sk.check(), 0)
        self.assertNotIn("LOFT_NO_WALK", sk.optimisations())
        self.put("scripts/switch_texts.tsv", "LOFT_NO_WALK\ta.loft\t1\t2\t@FR-X-Y: 1 is right\n")
        self.assertEqual(sk.check(), 1)

    def test_a_run_holds_no_two_switches_of_one_file(self):
        self.put("src/long.rs", LONG + 'fn more() { if env_set("LOFT_NO_MORE") {} }\n')
        got = sk.grouped(["LOFT_NO_FOLD", "LOFT_NO_LONG", "LOFT_NO_MORE", "LOFT_NO_WALK", "LOFT_NO_WALK_ON"], 4)
        self.assertEqual(got, ["LOFT_NO_FOLD+LOFT_NO_LONG+LOFT_NO_WALK", "LOFT_NO_MORE+LOFT_NO_WALK_ON"])


class Loft:
    """A corpus of one program whose output follows the switches."""

    def __init__(self, answer, header="", known=None):
        self.answer, self.files, self.text, self.tmp = answer, ["a.loft"], {"a.loft": header}, "/tmp/"
        self.known = known or {}
        self.normal = self.side()

    def run(self, _file, off=(), armed=False):
        return self.answer(set(off), armed)

    def side(self, off=()):
        return {f: self.run(f, off) for f in self.files}

    same = ab.Corpus.same


def said(answer, *group, header="", known=None):
    return [(word, s) for word, _, s, _ in ab.compare(Loft(answer, header, known), group)]


class Compare(unittest.TestCase):
    def test_the_switch_that_moves_it_is_named(self):
        self.assertEqual(said(lambda off, _: "2" if "LOFT_NO_B" in off else "1", "LOFT_NO_A", "LOFT_NO_B"),
                         [("DEFECT", "LOFT_NO_B")])

    def test_a_difference_only_together_is_told(self):
        self.assertEqual(said(lambda off, _: str(len(off) == 2), "LOFT_NO_A", "LOFT_NO_B"),
                         [("DEFECT", "LOFT_NO_A+LOFT_NO_B")])

    def test_a_difference_that_does_not_come_back_is_noise(self):
        def once(off, _):
            asked.append(off)
            return str(len(off) == 2 and sum(len(o) == 2 for o in asked) == 1)
        asked = []
        self.assertEqual(said(once, "LOFT_NO_A", "LOFT_NO_B"), [("NOISE", "LOFT_NO_A+LOFT_NO_B")])

        def first(off, _):
            alone.append(off)
            return str(bool(off) and sum(map(bool, alone)) == 1)
        alone = []
        self.assertEqual(said(first, "LOFT_NO_A"), [("NOISE", "LOFT_NO_A")])

    def test_a_listed_text_is_no_defect(self):
        self.assertEqual(said(lambda off, _: str(len(off)), "LOFT_NO_A", known={("LOFT_NO_A", "a.loft"): "@FR-X-Y: 1 is right"}),
                         [("OBSERVED", "LOFT_NO_A")])
        self.assertEqual(said(lambda off, _: str(len(off)), "LOFT_NO_A", known={("LOFT_NO_B", "a.loft"): "@FR-X-Y: 1 is right"}),
                         [("DEFECT", "LOFT_NO_A")])

    def test_a_known_wrong_answer_stays_a_defect(self):
        self.assertEqual(said(lambda off, _: str(len(off)), "LOFT_NO_A", known={("LOFT_NO_A", "a.loft"): "loft#1: 0 is wrong"}),
                         [("DEFECT", "LOFT_NO_A")])

    def test_nothing_moves(self):
        self.assertEqual(said(lambda off, _: "1", "LOFT_NO_A", "LOFT_NO_B"), [])

    def test_two_normal_runs_that_differ_are_noise(self):
        count = iter(range(100))
        self.assertEqual(said(lambda off, _: str(next(count)), "LOFT_NO_A"), [("NOISE", "LOFT_NO_A")])

    def test_a_program_that_catches_must_move(self):
        header = "// @catches: LOFT_NO_A — a leak\n"
        self.assertEqual(said(lambda off, armed: str(bool(off) and armed), "LOFT_NO_A", header=header), [("CAUGHT", "LOFT_NO_A")])
        self.assertEqual(said(lambda off, _: "1", "LOFT_NO_A", header=header), [("VACUOUS", "LOFT_NO_A")])
        self.assertEqual(said(lambda off, _: "1", "LOFT_NO_A", header="// @catches: LOFT_NO_A+LOFT_NO_B — both\n"), [])
        self.assertEqual(said(lambda off, _: "1", "LOFT_NO_A", header="// @caught-by: LOFT_NO_A — a value\n"), [("VACUOUS", "LOFT_NO_A")])

    def test_a_program_that_measures_is_no_defect(self):
        self.assertEqual(said(lambda off, _: str(len(off)), "LOFT_NO_A", header="// @observes: LOFT_NO_A\n"),
                         [("OBSERVED", "LOFT_NO_A")])

    def test_what_is_not_compared(self):
        def same(a, b):
            return ab.semantic(a, "/tmp/") == ab.semantic(b, "/tmp/")
        self.assertTrue(same("advice[avoidable-copy]: x\n  y\n\nend", "end"))
        self.assertTrue(same("store 4 bc:17", "store 4 bc:209"))
        self.assertTrue(same("`/tmp/f_12.store` refused", "`/tmp/f_977.store` refused"))
        self.assertTrue(same("`loft-CASE-1798650818152-338384.txt`", "`loft-CASE-1798650818223-19518.txt`"))
        self.assertFalse(same("count 12", "count 13"))
        self.assertFalse(same("warning: a", "end"))


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_known_args()
    unittest.main()
