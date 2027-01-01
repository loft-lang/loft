#!/usr/bin/env python3
# Copyright (c) 2027 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""`scripts/junit_join.py`: the parts of one run joined are the report of the run in one piece."""
import os
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "junit_join.py")
ONE = """<testsuites><testsuite name="heap" tests="2" failures="1" time="1.250">
<testcase name="b" time="1.000"><failure message="wrong">b: 2 &lt; 3</failure></testcase>
<testcase name="d" time="0.250"/></testsuite></testsuites>"""
TWO = """<testsuites><testsuite name="heap" tests="1" failures="0" time="0.500">
<testcase name="a" time="0.500"/></testsuite>
<testsuite name="binding" tests="1" failures="0" time="2.000"><testcase name="c" time="2.000"/></testsuite></testsuites>"""


class Join(unittest.TestCase):
    def test_a_suite_of_two_parts_stands_once_with_all_its_cases(self):
        with tempfile.TemporaryDirectory() as d:
            parts = [os.path.join(d, n) for n in ("one.xml", "two.xml")]
            for path, text in zip(parts, (ONE, TWO)):
                with open(path, "w", encoding="utf-8") as f:
                    f.write(text)
            out = os.path.join(d, "all.xml")
            said = subprocess.run([sys.executable, SCRIPT, out, *parts], capture_output=True, encoding="utf-8", check=True)
            self.assertIn("4 test cases of 2 parts", said.stdout)
            suites = ET.parse(out).getroot().findall("testsuite")
        self.assertEqual([s.get("name") for s in suites], ["binding", "heap"])
        heap = suites[1]
        self.assertEqual((heap.get("tests"), heap.get("failures"), heap.get("time")), ("3", "1", "1.750"))
        self.assertEqual([c.get("name") for c in heap], ["a", "b", "d"])
        self.assertEqual(heap[1].find("failure").text, "b: 2 < 3")


if __name__ == "__main__":
    unittest.main()
