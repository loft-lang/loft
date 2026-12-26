# indexer

Finds every tag (`@PLN255`, `@FR-B-Copy`, `@GH7`, …) and every link between documents in the
repository it is started in, and says which of them lead nowhere.

## Run it

`make index` writes its answer to `index/tags.json`, and `scripts/idx` answers questions from that
(`scripts/idx help`).  Built apart, it is started in the root of a git repository:

| Variable | Meaning |
|---|---|
| (none) | a line of JSON for each tag and each link, `"valid":false` where it leads nowhere |
| `LOFT_INDEX_BUCKETED=1` | one JSON object, the places by tag: what `index/tags.json` holds; the counts go to the error stream |
| `LOFT_SUITE_DIR=<dir>` | the language suite to read as well, `../loft-suite` when not set |
| `LOFT_INDEX_PROFILE=1` | how long each step took, on the error stream |

It reads the files git tracks or would add.

## Its tests

```bash
selfhost/bench/tool_tests.py indexer       # tools/indexer/tests, on the indexer this checkout uses
```

The test makes a repository of two files with one broken link and compares every line of the answer
with `rows.expected`.

The program is `src/scan.loft`; `src/idx.loft` answers the two questions about broken tags and links.
What it finds and how the answer is laid out: [ARCHITECTURE.md](ARCHITECTURE.md).
