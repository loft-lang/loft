#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""What `scripts/emit_compare.py` calls equal, and to which step and cause it puts a difference.

The compilers are stand-ins: a program holds, per compiler and step, the C to answer with.
"""
import csv
import os
import stat
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import emit_compare as ec  # noqa: E402

# A tool copies `<program>.<its case>` to where it is asked to write.  An image is the text
# `<program> <case>`, so the C writer knows whose image it was given.
LOFT = """#!/bin/sh
case "$1" in
  --emit-c) cp "$3.rust" "$2" ;;
  --emit-image) [ "$2" = /dev/null ] || echo "$3 rust-image" > "$2"
                [ -z "$LOFT_EMIT_PARSED" ] || echo "$3 rust-parse" > "$LOFT_EMIT_PARSED" ;;
esac
"""
ELAB = """#!/bin/sh
[ -f "$3.refused" ] && { echo "error: no such thing" >&2; exit 1; }
echo "$3 loft" > "$2"
"""
MIDDLE = '#!/bin/sh\ncp "$2" "$3"\n'
CGEN = '#!/bin/sh\nread p case < "$1"\ncp "$p.$case" "$2"\n'

ONE = "static void n_one(loft_cx *cx) {\n    f(cx, 1);\n    g(cx, v2_x);\n}\n"
MAIN = "static void n_main(loft_cx *cx) {\n    n_one(cx);\n}\n"
NAMES = 'static const char *const loft_tnames[] = { "integer", "long" };\n'


class Compare(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = d.name
        self.tools = {"tier": "test", "std": "std", "form": "emit-c"}
        for name, text in (("loft", LOFT), ("lil_elab", ELAB), ("lil_middle", MIDDLE), ("cgen", CGEN)):
            p = self.tools[name] = os.path.join(d.name, name)
            with open(p, "w", encoding="utf-8") as f:
                f.write(text)
            os.chmod(p, os.stat(p).st_mode | stat.S_IXUSR)

    def run_one(self, rust, loft, image=None, parse=None):
        """`rust` and `loft` are what each writes; `image` and `parse` what loft's later tools
        write from Rust's image and from what Rust's parser left: as Rust, unless said."""
        prog = os.path.join(self.dir, "p.loft")
        for case, text in (("", "fn main() {}\n"), (".rust", rust), (".loft", loft), (".rust-image", image or rust),
                           (".rust-parse", parse or rust)):
            with open(prog + case, "w", encoding="utf-8") as f:
                f.write(text)
        found = []
        row = ec.compare(0, prog, self.tools, dict(os.environ), 20, self.dir, set(), found)
        return row, found

    def test_the_same_text_is_the_same(self):
        row, found = self.run_one(ONE + MAIN, ONE + MAIN)
        self.assertEqual((row["answer"], row["functions"], row["differ"], found), (ec.SAME, 2, 0, []))

    def test_a_function_that_differs_is_named_with_its_line(self):
        row, found = self.run_one(ONE + MAIN, ONE.replace("g(cx", "h(cx") + MAIN)
        self.assertEqual((row["answer"], row["differ"]), (ec.DIFFERS, 1))
        self.assertEqual([(f["function"], f["cause"]) for f in found], [("n_one", "g(cx, v#); ↔ h(cx, v#);")])

    def test_a_number_alone_is_a_difference_too(self):
        row, found = self.run_one(ONE + MAIN, ONE.replace("1", "7") + MAIN)
        self.assertEqual((row["answer"], row["differ"]), (ec.NUMBERS, 1))
        self.assertEqual(found[0]["cause"], "another number or name in: f(cx, #);")
        table = os.path.join(self.dir, "ready.tsv")
        ec.write_tables([row], found, self.dir)
        with open(table, encoding="utf-8") as f:
            ready = {r["subject"]: (r["count"], r["of"]) for r in csv.DictReader(f, delimiter="\t")}
        self.assertEqual(ready, {"functions": ("1", "2"), "same-c": ("0", "1")})

    def test_the_step_is_the_first_that_differs_on_rusts_own_image(self):
        other = ONE.replace("g(cx", "h(cx") + MAIN
        for image, parse, at in ((other, other, "cgen"), (None, other, "lil_middle"), (None, None, "lil_elab")):
            with self.subTest(at):
                self.assertEqual([f["step"] for f in self.run_one(ONE + MAIN, other, image, parse)[1]], [at])

    def test_numbers_that_follow_from_a_function_more_are_no_cause(self):
        row, found = self.run_one(ONE + MAIN, ONE.replace("1", "2") + MAIN + MAIN.replace("n_main", "n___dflt_a_b"))
        self.assertEqual((row["differ"], row["only_loft"]), (1, 1))
        self.assertEqual({f["function"]: f["cause"] for f in found},
                         {"n_one": ec.FOLLOWS, "n___dflt_a_b": "only loft in loft writes n___dflt_F"})
        self.assertIn("| 1 | 1 | 1 | lil_elab | `only loft in loft writes n___dflt_F` |", "\n".join(ec.causes(found)))

    def test_a_table_that_one_side_lacks_is_told(self):
        found = self.run_one(ONE + MAIN, NAMES + ONE.replace("1", "2") + MAIN)[1]
        self.assertEqual([(f["function"], f["cause"][:42]) for f in found],
                         [("(loft_tnames)", "(loft_tnames) only loft in loft writes sta"), ("n_one", "another number or name in: f(cx, #);")])

    def test_a_variable_the_compiler_made_is_told_before_a_line(self):
        other = ONE.replace("{\n", "{\n    loft_ref v3___vdisp_1 = LOFT_NONE;\n    int64_t t1;\n")
        self.assertEqual([f["cause"] for f in self.run_one(ONE, other)[1]],
                         ["variables the compiler made: loft in loft has 1 more __vdisp"])

    def test_the_statement_is_told_and_not_the_declaration_it_needs(self):
        a, b = (ONE.replace("{\n", "{\n    %s t1;\n    t1 = %s;\n" % x) for x in (("int64_t", "f(cx)"), ("uint8_t", "g(cx)")))
        self.assertEqual([f["cause"] for f in self.run_one(a, b)[1]], ["t# = f(cx); ↔ t# = g(cx);"])

    def test_a_table_is_told_by_the_entry_that_differs(self):
        row, found = self.run_one(NAMES + MAIN, NAMES.replace(', "long"', "") + MAIN)
        self.assertEqual((row["answer"], row["differ"]), (ec.DIFFERS, 0))
        self.assertEqual([(f["function"], f["rust"], f["loft in loft"]) for f in found],
                         [("(loft_tnames)", 'entry 1 "long"', "no entry 1")])

    def test_a_refusal_is_not_equal(self):
        with open(os.path.join(self.dir, "p.loft.refused"), "w", encoding="utf-8"):
            pass
        row, found = self.run_one(ONE, ONE)
        self.assertEqual((row["answer"], row["functions"], found), ("only Rust writes C", "", []))
        self.assertIn("no such thing", row["why"])


class Pick(unittest.TestCase):
    def test_a_new_program_moves_at_most_one_of_the_sample(self):
        every = [f"/suite/rules/a/{i}.loft" for i in range(200)]
        before, after = (set(ec.pick(x, 20, 0, size=len)) for x in (every, every + ["/suite/rules/a/new.loft"]))
        self.assertEqual(len(before), 20)
        self.assertLessEqual(len(before - after), 1)
        self.assertEqual({ec.named(p) for p in ec.pick([p.replace("/suite", "/other") for p in every], 20, 0, size=len)},
                         {ec.named(p) for p in before})


if __name__ == "__main__":
    unittest.main()
