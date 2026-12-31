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

## Over to the Body structure

A definition does not hold the code and the variables of its function: a `Body` beside it does (@PLN253).
`integration-ready` has it, and loft and the check tools of that base are ready to download.  A branch that is
behind comes over in five steps, once, before its next row.  A branch that touches no code or variables of a
function needs only the last merge of step 4.

```bash
git status --short                       # commit your own work first
git fetch origin && git checkout -b try-body   # a try; your branch follows when it is right
P=doc/claude/plans/253-cycle-member-alone/probes; S=$(mktemp -d)
for f in move_bodies.py move_bodies_loft.py move_bodies_sites.patch; do git show 9c6b74a154:$P/$f > $S/$f; done

git merge 64afee3816                     # 1. up to just before the change

git apply $S/move_bodies_sites.patch     # 2. a loft that lists the places
cargo build --release --bin loft && cp target/release/loft $S/sites-loft
git apply -R $S/move_bodies_sites.patch
#    for selfhost/front/loft.loft, with the --lib folders its own header names:
$S/sites-loft --path . --check --lib <...> selfhost/front/loft.loft 2>&1 | grep --line-buffered -aE '^@(FLD|CALL)' > $S/SITES
#    and append (>>) the same for selfhost/front/host_cgen.loft, tools/analyze/listing.loft and each
#    selfhost/tests program that your branch changed: the front end does not reach those

git cherry-pick 7b4ed33b21               # 3. the structure, then what the scripts make of your tree
python3 $S/move_bodies.py && python3 $S/move_bodies_loft.py $S/SITES --write
git add -A && git commit -m "The bodies stand beside their definitions"

git merge -s ours c6a85e73d4             # 4. the same scripts ran on both sides
git merge 9c6b74a154                     #    what conflicts here is a place you changed

python3 $S/move_bodies_loft.py --calls --write   # 5. the calls that lack an argument
#    `--calls` does not see those programs either: a --check of each has to end without an error

#    the scripts leave some files a little different that you never touched: take the base's version of those,
git checkout 9c6b74a154 -- <file>        #    on a clean tree, until the difference shows your work only
```

It is right when `move_bodies_loft.py --calls` says `calls 0`, `cargo check --all-targets` is clean and the
`--check` of `selfhost/front/loft.loft` has no error.  Then `git checkout <your branch> && git merge --ff-only try-body`,
and `python3 scripts/integration.py update` for the suite, loft and the tools.  More on each step: the head of
`move_bodies_loft.py`.
