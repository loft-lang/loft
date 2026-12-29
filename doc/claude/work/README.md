# What each branch works on

One file for each agent that works on a branch of its own, away from the machine where the branches are
joined.  The one who joins keeps these files; the newest version is always on `tuxedo-merger`:

```bash
git fetch origin && git show origin/tuxedo-merger:doc/claude/work/<your branch>.md
```

| Branch | Its work |
|---|---|
| `cloud-no-rust` | [cloud-no-rust.md](cloud-no-rust.md) |
| `laptop-superinstructions` | [laptop-superinstructions.md](laptop-superinstructions.md) |
| `tuxedo-porter` | [PORT_WORK.md](../plans/254-rust-out/PORT_WORK.md) |

## How every branch works

- **Read your file again** before you start, after each cut, and when you have nothing left.  Do its rows in
  their order.  Do not edit it: say what is done in your commits, and the row goes at the join.
- **The base**: `git fetch origin && git merge origin/tuxedo-merger`.  Always a merge, never a rebase, and not
  `main`, which is behind.  Do it before each new row.
- **Do not build what GitHub has built**: `scripts/lil_tools_fetch.py loft` and `scripts/lil_tools_fetch.py` download
  loft and the check tools of the last pass; `--list` says what fits your checkout and why the rest does not.
  A base that is newer than that pass, or holds your own edits, still gains: the tools start from the build of the
  pass your branch holds, and only the files that differ are compiled.  loft itself is built whole after a change in `src/`
  ([DEVELOPMENT.md § Ready executables](../DEVELOPMENT.md#ready-executables-also-in-a-cloud-container)).
- **`src/data.rs` is split** into the files under `src/data/`.  On a conflict in `src/data.rs` take the
  incoming file, and put your own change in the file that now holds the function: search its name in
  `src/data/`.
- **Offer a cut** when one or more rows are finished: push your own branch, with a line in the message of the
  last commit.  Only what has that line is joined, up to that commit:

  ```
  Ready-to-merge: #3229, #3001
  ```

  Work after it goes on as usual.  What you did not test, say so in the same message.
- **Both halves.**  A change of the language stands in the Rust and in loft in loft in one cut, with a cell that
  passes on both and on both backends, `Fixes #N` and `Contract: settled|strained — <why>`.
- **Look at the set first**: before a cure, read the open issues under the same rule
  (`scripts/issue_rules.py --issue <n>`), and cure it at the place where the rule should hold.
- **Claim an issue** when you start it (`scripts/claim.py take <n>`); one that is claimed is left.  A fault you
  find on the way is filed and left free, unless the same commit cures it.
- **A cell** goes to `loft-suite`.  Where you cannot push there, put it in the folder that your file names; it is
  moved at the join.
- `gh issue` and `gh pr` need GraphQL, which some proxies refuse; `gh api repos/loft-lang/loft/issues/<n>` works,
  and `scripts/claim.py` uses it.
