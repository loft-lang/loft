#!/usr/bin/env python3
"""claims.py [--list] [DOCS_DIR] — the sentences of the user docs that say loft cannot or does
not do something (@PLN236 P13).

Counts, per doc, the lines outside a code fence that state a restriction, and how many of them
carry no citation ON THAT LINE (a rule tag, a test path, an issue, a decision).  A citation on a
neighbouring line of the same paragraph is not seen, so the second count is an upper bound.
`--list` prints each uncited line as `doc:line  text`.  DOCS_DIR defaults to doc/claude.
"""
import collections
import os
import re
import sys

DOCS = ['LOFT.md', 'LOFT_CONTROL.md', 'LOFT_DATA.md', 'LOFT_DECLARATIONS.md', 'LOFT_DESIGN.md',
        'LOFT_LITERALS.md', 'LOFT_OPERATORS.md', 'LOFT_TEST.md', 'STDLIB.md', 'CAVEATS.md']
NEG = re.compile(
    r"\b(cannot|can't|can not|not supported|unsupported|not yet|is refused|are refused|refuses|"
    r"is rejected|are rejected|not allowed|not possible|is an error|compile error|no way to|"
    r"does not support|do not support|is not (?:a |an )?(?:valid|legal|permitted)|there is no|"
    r"has no|not available|must not|may not|never)\b", re.I)
CITE = re.compile(r"(@EXPECT_ERROR|@FR-|\([A-Z][A-Za-z]*-[A-Za-z0-9-]+\)|tests?/|\.loft\b|"
                  r"loft-suite|rules/|#\d{3,}|@GH\d+|@P\d+|@C\d+)")


def main():
    if '--help' in sys.argv[1:] or '-h' in sys.argv[1:]:
        print(__doc__)
        return
    args = [a for a in sys.argv[1:] if a != '--list']
    root = args[0] if args else 'doc/claude'
    claims = collections.Counter()
    uncited = collections.Counter()
    for doc in DOCS:
        fenced = False
        with open(os.path.join(root, doc), encoding='utf8') as f:
            for n, line in enumerate(f, 1):
                if line.lstrip().startswith('```'):
                    fenced = not fenced
                    continue
                if fenced or not NEG.search(line):
                    continue
                claims[doc] += 1
                if not CITE.search(line):
                    uncited[doc] += 1
                    if '--list' in sys.argv:
                        print(f"{doc}:{n}  {line.strip()}")
    if '--list' not in sys.argv:
        for doc in DOCS:
            print(f"{doc:24} {claims[doc]:4} {uncited[doc]:4}")
        print(f"{'total':24} {sum(claims.values()):4} {sum(uncited.values()):4}")


if __name__ == '__main__':
    main()
