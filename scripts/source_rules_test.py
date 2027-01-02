#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""source_rules.py says what the Rust tests say: it is asked the examples they ask, and each rule
is shown a tree that breaks it."""
import os
import re
import sys
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import source_rules as s  # noqa: E402

ASK = re.compile(r"assert!\(\s*(!?)(\w+)\(\s*(?:" + s.LITERAL.pattern + r")\s*\)\s*,?\s*\);", re.S)


class Examples(unittest.TestCase):
    """The Rust tests' own `assert!(name("…"))` and `assert!(!name("…"))`, read out of their source."""

    def ask(self, path, name, at_least):
        asked = 0
        for m in ASK.finditer(s.text(path)):
            if m[2] == name:
                asked += 1
                line = m[3] if m[3] is not None else s.literal(s.LITERAL.fullmatch(f'"{m[4]}"'))
                self.assertEqual(bool(getattr(s, name)(line)), not m[1], line)
        self.assertGreaterEqual(asked, at_least, f"{path} asks {name} less than it did")

    def test_the_file_access_guard(self):
        self.ask(s.GUARD, "line_accesses", 10)

    def test_the_platform_census(self):
        self.ask(s.CENSUS, "line_gates", 13)
        self.ask(s.CENSUS, "python_hazard", 7)
        self.ask(s.CENSUS, "shell_hazard", 8)

    def test_the_jobs_of_a_workflow(self):
        texts = {m[1]: s.literal(s.LITERAL.fullmatch(m[2])) for m in
                 re.finditer(r'let (wf|inline) = ("(?:[^"\\]|\\.)*");', s.text(s.CENSUS), re.S)}
        self.assertEqual(s.uncovered_jobs(texts["wf"]), ["a", "f", "g"])
        self.assertEqual(s.uncovered_jobs(texts["inline"]), [])


class Broken(unittest.TestCase):
    """Every rule finds what breaks it: one file is given another text."""

    def broken(self, name, path, change):
        real = s.text
        with mock.patch.object(s, "text", lambda p: change(real(p)) if p == path else real(p)):
            found = s.RULES[name][0]()
        before = s.RULES[name][0]()
        self.assertGreater(len(set(found) - set(before)), 0, f"{name} did not see it")

    def test_each_rule_can_fail(self):
        def add(line):
            return lambda text: text + line + "\n"
        cases = {
            "file-access": ("src/lib.rs", add("fn f() { std::fs::read(p); }")),
            "file-access-opt-outs": ("src/lib.rs", add("#![allow(clippy::disallowed_methods)]")),
            "processes": ("src/lib.rs", add("fn f() { Command::new(p); }")),
            "harness-command": ("src/lib.rs", add("fn f() { harness_command(p); }")),
            "thread-locals": ("src/c/loft_cx.h", add("#define LOFT_TLS _Thread_local")),
            "bytecode-writer": ("src/lib.rs", add("self.bytecode = x;")),
            "error-setter": ("src/lib.rs", add("self.runtime_error = Some(x);")),
            "frame-push": ("src/lib.rs", add("self.call_stack.push(x);")),
            "store-type": ("src/c/loft_cx.h", add("int a = s->known;")),
            "published-call": ("src/c/loft_cx.h", add("LOFT_PUB_SET(a, b(c));")),
            "platform-gates": ("src/lib.rs", add("#[cfg(unix)]")),
            "python-utf8": ("Makefile", lambda text: text.replace("export PYTHONUTF8 := 1", "")),
            "script-hazards": ("scripts/weekly.py", add("p.read" + "_text()")),
            "script-smoke": ("scripts/windows_smoke.tsv", add("scripts/no_such.py\t--help")),
            "library-files": ("lib/loft_ir/src/loft_ir.loft", lambda text: text.replace("use ir_c_names;\n", "")),
            "bare-bash": ("selfhost/tests/fmt_test.loft", add('c.argv = ["bash", "-c", "true"];')),
            "ci-windows": (".github/workflows/ci.yml", add("\njobs:\n  extra:\n    runs-on: ubuntu-latest")),
        }
        self.assertEqual(set(cases), set(s.RULES), "a rule without a case that breaks it")
        for name, (path, change) in cases.items():
            with self.subTest(name):
                self.broken(name, path, change)

    def test_the_test_of_each_rule_exists(self):
        for name, (_, test) in s.RULES.items():
            path, fn = test.split(": ")
            self.assertRegex(s.text(path), rf"(fn {fn}\(\)|def {fn}\(self\))", name)


if __name__ == "__main__":
    unittest.main()
