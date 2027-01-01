#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Make one junit report of the reports of a run in parts.

    scripts/junit_join.py OUT PART…

A `testsuite` that several parts name stands once in OUT, with all its test cases and the sums of
`tests`, `failures` and `time`, as the run in one piece writes it (`loft-suite run --junit`).
"""
import argparse
import xml.etree.ElementTree as ET


def join(roots):
    """One `testsuites` element of those in `roots`; the suites and their cases by name."""
    suites = {}
    for root in roots:
        for part in root.iter("testsuite"):
            suites.setdefault(part.get("name"), []).append(part)
    out = ET.Element("testsuites")
    for name, parts in sorted(suites.items()):
        suite = ET.SubElement(out, "testsuite", name=name)
        for count in ("tests", "failures"):
            suite.set(count, str(sum(int(p.get(count) or 0) for p in parts)))
        suite.set("time", f"{sum(float(p.get('time') or 0) for p in parts):.3f}")
        suite.extend(sorted((c for p in parts for c in p.iter("testcase")), key=lambda c: c.get("name")))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out")
    ap.add_argument("parts", nargs="+")
    a = ap.parse_args()
    joined = join([ET.parse(p).getroot() for p in a.parts])
    ET.indent(joined)
    ET.ElementTree(joined).write(a.out, encoding="UTF-8", xml_declaration=True)
    print(f"{a.out}: {sum(1 for _ in joined.iter('testcase'))} test cases of {len(a.parts)} parts")


if __name__ == "__main__":
    main()
