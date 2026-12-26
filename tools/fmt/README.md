# fmt

Lays out loft source: spacing, indentation, where a line breaks.  It changes no word of the
program and no comment.

## Run it

`loft fmt [--check|--write] <file|dir…>` is the way to use it: loft carries this program and runs it
itself.  Built apart, it takes its orders from the environment:

| Variable | Meaning |
|---|---|
| `LOFT_FMT_FILE=<path>` | the file to read, an absolute path |
| `LOFT_FMT_PRINT=1` | print the file as it should be laid out |
| `LOFT_FMT_WIDTH=<n>` | the longest line, 100 when not set |

Without `LOFT_FMT_PRINT` it checks itself on the file and prints one line: `OK`, or `FAIL` with
`!IDEMPOTENT` (laying out the result again changes it), `!SEMANTICS` (a word was changed) or
`!COMMENTS` (a comment was lost).

## Its tests

```bash
selfhost/bench/tool_tests.py fmt       # tools/fmt/tests, on the fmt this checkout uses
```

`layout.loft` has to become `layout.expected`, stay so when it is laid out again, and come out of
`loft fmt` the same.  After a change of the rules that is meant, write the new layout over
`layout.expected` and read the difference.

The program is `whole.loft`.  The other files here are its steps, each a program that shows one of
them: the words and comments (`cst.loft`, `roundtrip.loft`), the layout without rules (`fmt.loft`)
and the rules (`rules.loft`).  The rules themselves are in
[FORMATTER.md](../../doc/claude/FORMATTER.md).
