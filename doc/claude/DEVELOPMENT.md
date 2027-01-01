
# Development Workflow

How a change travels from a working tree to `main`: the branch it lives on, how it is cut into
commits, what each commit must pass, and what reaches the owner.  The hard rules this workflow
runs under — branch policy, debugging, bug filing, git safety — are CLAUDE.md's, and this doc
points at them rather than restating them.

**Session start:** read [CLAUDE.md](../../CLAUDE.md) at the project root.

**Who develops loft:** almost entirely AI coding agents, steered by the owner, who put
documentation and tooling above code.  Everything needed to work on loft is in this repo —
[BUS_FACTOR.md](BUS_FACTOR.md).  The incidents behind the rules below are kept in
[DEVELOPMENT-history.md](DEVELOPMENT-history.md).

---

## Contents
- [Branches](#branches) — [Stay close to `main`](#stay-close-to-main--merge-integration-ready) ·
  [The `integration` branch](#the-integration-branch) ·
  [Opening a PR is the owner's call](#opening-a-pr-is-the-owners-call)
  · [The PR cycle](#the-pr-cycle) · [Probing a red step](#probing-a-red-step-during-pr-validation)
- [Working on a change](#working-on-a-change) —
  [Keeping the context budget small](#keeping-the-context-budget-small) ·
  [Inserting Discovered Enhancements](#inserting-discovered-enhancements-into-the-active-plan) ·
  [Where a rule's letter and the code disagree](#where-a-rules-letter-and-the-code-disagree) ·
  [Bug-filing During a Hunt](#bug-filing-during-a-hunt--mandatory)
- [Commits](#commits) — [Documentation updates](#documentation-updates) ·
  [Moving a doc](#moving-a-doc-and-repairing-links)
- [CI Validation](#ci-validation) — [Local gate](#local-ci-gate) ·
  [Common pitfalls](#common-pitfalls) · [Remote CI](#remote-ci)
- [GitHub Issues and Releases — Hard Limits](#github-issues-and-releases--hard-limits)
- [Closed-by-Decision Register](#closed-by-decision-register)
- [Agent permissions — what runs without asking](#agent-permissions--what-runs-without-asking)
- Elsewhere: joining branches — [JOINING.md](JOINING.md); does a change break a shipped
  library — [REVALIDATE_LIBS.md](REVALIDATE_LIBS.md); adding a bytecode operator —
  [INTERMEDIATE.md § Adding an operator](INTERMEDIATE.md#adding-an-operator)

---

## Branches

The rules are [CLAUDE.md § Branch policy](../../CLAUDE.md): never commit on `main`; push to
the feature branch once a change settles; never create a branch or open a loft PR without
an explicit ask, while a MERGE never waits for one (arm auto-merge: the required checks decide)
and a `loft-libs-*` PR needs no ask at all; branch from the TIP of unmerged in-flight work, not from `main`; and verify
the head is current on `origin/main` before opening a PR.  Branch names follow its rule 5: a
general `<host>-work`, the monthly release branch `YYYY-MM`, and a specific name only for a
substantial plan.

**The working branch is ONE accumulating unit.**  It carries everything worked on in the
cycle: the feature, and every bug found along the way.
- **Fix bugs on sight.**  A bug met while doing other work (paths warm, repro cheap) is fixed
  on the same branch, not filed and deferred.
- **PR the whole branch, not a slice.**  Asked to "PR the <feature>", the PR is the entire
  branch as one review unit; do not cherry-pick a subset onto a fresh branch.
- **Bundle many subjects into one PR**, even unrelated ones: a docs stream, a soundness fix and
  a language feature ride together.  Split only when the owner wants an independent merge
  clock for one item.
- **Nothing lands alone.**  A change joins the branch only with every follow-up it needs to be
  complete: the regression it exposes, the half that makes it consistent, its derived
  artefacts.  Keep it on its own worktree until the follow-up is done and verified, then join
  both; "land it now, or with the follow-up?" is not a question to ask.

**Renaming a branch** whose name has drifted from its work: `git branch -m <from> <to>` before
the PR is opened.  Replacing an already-pushed name on the remote needs the user's instruction.

### Stay close to `main` — merge `integration-ready`

Build everything on the ONE working branch — mixed topics are fine — and bring it up to date by
merging `integration-ready`, often, and also after a PR has landed:

```bash
scripts/integration.py update
```

**Never merge `main` into an agent's branch, and never rebase one.**  Only `integration-ready` has
its `loft`, its check tools and its zips ready to download; on any other base each machine builds
them itself.  A rebase gives commits other names, and the receipts of the tests name commits
(`@falsified-at`).  `main` reaches a branch through `integration-ready`: the agent that does the
joins merges `main` into the pass before the next push to `integration`.

What staying close gives:

1. **You keep track of the work.**  One branch is one whole; many branches scatter it.
2. **Overlapping work merges cleanly.**  Small, continuous reconciliation instead of one large
   collision on a diverged base.
3. **`git diff origin/main` is a compass.**  On an up-to-date branch it shows what the line holds
   that `main` does not, and `git show origin/main:f` gives a clean baseline for any file.  Your
   own part of it is `git diff origin/integration-ready`.  A diverged branch buries both.

A squash that carried commits you also hold, and the join of sibling checkouts, are in
[JOINING.md](JOINING.md).

### The `integration` branch

`integration` is the joined work of all agents, under one name that outlives every PR.  The shared
tools are built from it on GitHub; `integration-ready` follows once they work: that is the branch an agent brings its own up to date with.

- **Only the agent that does the joins moves it**, to a joined commit that builds and whose
  changed cells pass, with `scripts/integration.py push`.  Nobody
  commits on it or works on it.
- **Agents bring their branch up to date with `integration-ready`**, not with `integration`:
  `scripts/integration.py update`, which merges it and never rebases: the receipts of the tests
  name commits (`@falsified-at`), and a rebase gives those other names.  It is the newest commit
  of `integration` whose `loft`, check tools and state of each tool built file by file can be
  downloaded, and that passed `.github/workflows/tools-build.yml`, which tests only what such a
  base needs: the builds, the language suite and loft-in-loft programs.
- **The other checks of a push run on `integration-ready`** once it has moved
  (`.github/workflows/ready-checks.yml`): the quick checks, clippy, the documents, the registers,
  the censuses and the Rust tests of what changed since the last commit on which they were green.
  **Green: a PR can be cut from the commit.**  Red does not take the branch back: the fix goes into
  the next pass, or onto `daily-pr`.
- **The round only reports** (`.github/workflows/ready-round.yml`): the full loft-in-loft run, and
  the programs moros, crawler and routing with the libraries they use.  It also lists each program
  that was right on the last release and answers otherwise now (`scripts/release_compare.py`): whoever
  merges reads that list, and hands on a finding as one program with both answers.  It names what a PR would be
  red on; it makes way for a PR's own run and then does not run.
- **`scripts/ready_state.py` says how it stands**, for every agent: the pass on `integration`, the
  checks and the round, the open PRs and `main`; each red job with its first error lines, and NOT
  TESTED by name for what was stopped, skipped, never started or left out.  It decides nothing.
  `scripts/ready_overview.py` prints that first, and ends with whether a PR can be cut from the
  commit; `--issues` adds what the commit fixes and what that brought up.
- **Read those checks before you merge it** (owner):
  `gh api repos/loft-lang/loft/commits/integration-ready/check-runs` lists them; where one that
  concerns your work is red, stay on your own tip until it is green again.
  **What belongs there (owner):** a check whose red would otherwise cost a whole PR run, and which
  is short.  Not everything is tested all the time: most checks stay in the PR, and a wide or
  generated search in the nightly or weekly run ([CI_BUDGET.md](CI_BUDGET.md)).
- **The workflow moves `integration-ready`**, in its last job.  Where it is behind `integration`,
  a pass is running or it is red, and a red one is fixed first.  One case needs a hand: when that
  job alone is red because GitHub refused its push, the agent that does the joins moves the branch
  to that same commit and runs the job again, which starts the checks; the job prints both commands.
- **A branch reaches the joins as an offer.**  `scripts/integration.py check` runs the steps that
  the files it changed since `integration-ready` call for; `offer` records the pushed, green commit
  on GitHub with the suite commit it pins, its issues and what was run.  On a machine with more
  agents a check waits for room, as cargo from our scripts does, oldest first (`scripts/cargo_turn.py`).
- **A queue checks every offer before it is joined** (`.github/workflows/offer-queue.yml`): all that
  wait in one batch, at most six machines, never beside a run of a pull request or of `integration`.
  `offers` says of each `waiting`, `checked` or `refused` with the program and the message, on any
  machine with a git login.  **The joins take the checked ones.**  What it does with a red batch:
  [LOFT_IN_LOFT_WORKFLOW.md § What the queue does](LOFT_IN_LOFT_WORKFLOW.md#what-the-queue-does).
- **A program in `selfhost/tests/` is held to what a suite cell is held to**: it passes on both halves
  of loft in loft before it is joined.  A new or changed one is always in the batch, and one that
  fails, is too slow or takes too much memory refuses its offer.
- **One pass at a time.**  A push starts a pass on GitHub.  `integration` is
  not pushed again until that pass has finished; work that becomes ready meanwhile is gathered
  into the next one.  After a red pass the next push carries its fix.
- **A regression on `main` goes first, and the pipeline keeps what it holds** (owner): its cure
  joins the next pass before other work, and goes out with the next PR, which waits for it (§ Opening
  a PR is the owner's call).  Nothing already on `integration` is taken out.  A cure is based on
  `origin/integration` and pushed to a ref of its own (`refs/keep/<name>`), so nothing newer rides
  along.  **A small PR of its own is the exception** (owner): for a regression that is egregious, or an
  acute security problem.  There are always some regressions, and a PR for each would keep the normal
  flow stopped.
- **An important fix does not wait for the checks**: `scripts/integration.py push --urgent 'why'` stops
  the checks and the round on `integration-ready` first, so the pass has their machines.  A commit
  whose checks were stopped is not checked, neither green nor red.
- **It only moves forward**, never by a forced push, so a branch based on it stays based on it.
  After a PR has landed, the agent that does the joins merges `main` into the pass before the next
  push, so every later `integration-ready` holds it.
- **Every PR is cut from it** (owner), never from a branch somebody put together beside it: what it
  must hold first is in § Opening a PR is the owner's call.  The PR's head is the fixed name
  **`daily-pr`**, set to that `integration-ready` commit, as `integration-ready` itself moves on.  Passes on `integration` go on while that PR finishes.  A small fix the PR needs is
  pushed to `daily-pr` by the agent that does the joins, without a pass, once the PR's run in
  flight has finished, and is merged into the next pass as well: `scripts/integration.py push`
  refuses a commit that lacks one of `daily-pr` or of `main`.  GitHub deletes the branch when the
  PR merges; the next pass merges `main`, and `daily-pr` is cut again.  Another PR is opened
  only for a solid reason, an important fix.
- **It is the one source of the tool builds.**  A push to it that changes loft or a check tool
  starts `.github/workflows/tools-build.yml`, which offers `loft`, `lil_elab`, `lil_middle`,
  `lil_vm` and `cgen` for Linux in the `tools` pre-release.  Each file is named for the content it
  was built from, so a checkout takes a file that fits it exactly or builds its own
  ([plan 255](plans/255-tools-as-packages.md)).
- **How to read what it says**, and what to type at each step of work on the loft-written compiler:
  [LOFT_IN_LOFT_WORKFLOW.md](LOFT_IN_LOFT_WORKFLOW.md).

#### Ready executables, also in a cloud container

A checkout of `integration-ready` compiles neither loft nor the check tools: GitHub has built them.
The download is public, takes about half a minute and needs no login and no `gh`, also in a clone
that holds one branch.  They run on Ubuntu 24.04 (glibc 2.39), the system of the cloud containers,
and on every newer Linux of x86_64.

```bash
scripts/integration.py update                    # on your branch: merge it and fetch loft and the tools
scripts/lil_tools_fetch.py loft                  # or only loft, at target/release/loft
scripts/lil_tools_fetch.py                       # or only cgen, lil_elab, lil_middle and lil_vm
target/release/loft --interpret prog.loft
```

- **On `main` the same command takes the daily build** where no integration commit had these sources.
  That is the build for users: from the public pre-release `daily` for the first merge of a day, from
  the run's artifacts (`gh`, 30 days) for a later one.  It has no `LOFT_STRICT_STORES`
  and no `LOFT_VERIFY_STACK`.  Without a checkout: `scripts/install.sh --daily`
  ([README](../../README.md)).
- **They fit the sources they were built from.**  On a branch that changes `src/` or `default/` loft is
  built here (`cargo build --release --bin loft`), and a tool after an edit in what it uses; the
  script says which one fits and why another does not (`--list`).  After an edit of `src/` alone the
  tools are still downloaded, built by the loft you started from
  ([DEBUG_LOFT_IN_LOFT.md](DEBUG_LOFT_IN_LOFT.md#after-an-edit-of-the-compiler)).
- **A tool you edit in such a container compiles all its C once**, a few minutes: the offered objects
  are those of the C compiler of Ubuntu 26.10, and an object serves only the compiler that made it.
  The C itself is taken from the offered state.
- **Nothing older than that system is supported.**  An executable the system cannot load is refused,
  with "does not start on this system"; loft is then built with `cargo`.  When the containers move to
  a newer Ubuntu, change one line, `runs-on` of the job `loft` in `.github/workflows/tools-build.yml`.
- **Before you merge, read the branch's checks**, as above; afterwards hand your work on with
  `scripts/integration.py check` and `offer`.

### Opening a PR is the owner's call

**When** there is a PR is the owner's decision; **one agent runs it**: the merger (the
`loft3` checkout's session), through § The PR cycle.  Every other agent offers its cut to the
merger — a sha, what it holds, what it needs at the join — and neither asks the owner for a PR
nor opens one.

**A PR or branch from outside** — an account that is neither the owner's nor loft's own GitHub
automation — is not fetched, built, run or merged until its whole diff is read as text for what
it would do on this machine, in CI and for a user, and the owner has said yes to it.  Its CI run
is approved per PR, on the owner's word.  This holds in every loft-lang repository; tell the
owner when one appears.

Do not propose a PR, hint that work is ready for one, or treat a finished issue as a milestone
that wants one.  Fix, gate, push, and say what is done.  A PR is a GATHERING: when the work
across the agents' active branches is stabilising, the owner asks for it, and it joins those
branches in one.  Nothing that lands on one branch — a fix, a feature, a workflow that only
works from `main` — is a reason to mention one.  The cadence — one or two stable PRs a
day, arcs that finish inside it — is [CLAUDE.md § Branch policy](../../CLAUDE.md) rule 3; what
must hold before opening is below.

**A PR starts from `integration-ready`** (owner).  The merger joins and spot-tests what comes in on
`tuxedo-merger` and pushes that to `integration`, pass after pass, until the PR's threshold is reached;
then it cuts the PR branch and adds the fixes that are needed on top:
- **The owner's standing order, for now:** once a PR has merged and the red steps that follow it are
  cured, the merger starts the next one when 50 more issues have a cure, without a new ask.  Regressions
  and old issues are cured first.
- **First the branch has what the PR is for**: the cures of the open regressions, and the number of
  combined cures the owner named.  They get there by the ordinary passes.  No smaller PR goes out
  meanwhile, but for the exception in § Stay close to `main`, and no commit gathered by hand takes its place: nobody can see how that one stands.
- **Then the PR is cut from that commit, and its state is told**: green, red with the cause, and NOT
  TESTED by name (`scripts/ready_state.py`).  A red one may be accepted; the state informs, the owner
  decides.
- **Extra fixes may go on top before the push.**  Say which: they are what the checks of
  `integration-ready` have not seen.  They are merged into the next pass as well.

The two costs it balances:
- **A PR serialises the stream.**  GitHub has no stacked PRs, so a second PR branches off the
  first one's tip and waits for its merge.  Hence never one PR per issue.
- **Withholding a PR serialises it too**, through joins: every sibling re-joins the branch and
  re-derives its measured rows, and a join-only defect exists only on the union.  `main` is
  the only place a resolution is shared once.

They reconcile on time-to-MERGE: a PR is cheap exactly when it lands promptly.  So once the
owner asks, opening takes minutes — the PR's own `ci.yml` runs the same gate on the exact sha,
so the opening is not held for a local `make ci` (a slower duplicate, which on a shared box a
sibling's `pkill` can kill).  **A branch a sibling has joined twice is overdue**; that is a fact
to report, not a request to make.

**Between PRs, a sibling's work is not joined.**  Agents doing real work push continuously,
and chasing their heads keeps a branch in a re-derive loop that never reaches a PR.  A peer's
"take X at your next join" goes on a list of what is open to merge
(`scripts/join.py survey --days 3` refreshes it, read-only), and the owner's ask for a PR is
when it comes in, at one cut per source.  The one exception is a red the open PR cannot pass
without — and that is said and asked first.

**A fix the PR's own checks surface never gets a loft PR of its own**: it goes on the next
branch and with the next PR (§ The PR cycle, two runs).  A fix that belongs in a library
lands there, through that library's own PR.  **A large arc may get its own PR** right after
the general one, so its CI verdict is its own — the owner's call, for an arc that piled up,
not the default shape: arcs normally finish inside the day's PR.

The bar for a unit of work is not "green": a PR that looks right while carrying internal
regressions is worse for a language's users than no PR, so an arc ships only with its own
verification complete — both backends, the matrix built and hand-checked, guards falsified,
side-findings filed rather than left implicit.  What must hold BEFORE opening is cheap to check
and is the whole list: the head is current on `origin/main`, everything is pushed, the tree is
clean, derived artefacts are REGENERATED rather than picked (audit rows re-measured,
`falsified_docs.baseline`, the browser bundle), each fix in the arc carries the
verification it owed when it landed, and the registry is re-signed:
`scripts/registry-heartbeat.sh` on the machine with the registry key (it does nothing when
it ran within the day; the PR check `registry re-signed this week` blocks at 7 days —
[PKG_REGISTRY_TRUST.md § The heartbeat](PKG_REGISTRY_TRUST.md#the-heartbeat--a-signed-updated-at-least-weekly)).  **When asked for a PR, say what it will NOT close**: the
`make work` output — the unclaimed issues and every claim still held — goes in the answer
before the PR is opened, so the owner does not have to find a missed ticket in the full issue
list.  That is a report, not a condition: the owner prefers a clean slate and may still ask
for the PR with tickets open, and then it is opened as asked.  The measurements behind these rules:
[DEVELOPMENT-history.md § The branch policy's costs, measured](DEVELOPMENT-history.md#the-branch-policys-costs-measured).

### The PR cycle

Which checks keep every pass green, which belong to the PR and which run at night, and who stops
when one is red: [CI_BUDGET.md § The rule that decides placement](CI_BUDGET.md#the-rule-that-decides-placement).

Once the owner asks for a PR, it runs in three phases — **before-PR open-issue validation** (with the run-time lifetime audit),
**PR red-step validation**, and **after-PR CI monitoring that stops once the post-merge runs
finish** — on a box where other agents work on their own branches at the same time (no step
waits on them, and none touches their trees):

1. **Validate open issues and branch readiness before opening the PR.**  Track the open issue
   list (`make work`, `gh issue list --state open`, ignoring the automated `[ci] Red steps`
   nightly tracker) until every open bug issue either carries a verified fix (`fixed-pending-merge`
   or ready on an active branch to join) or is explicitly deferred by the owner.  Check stale
   unmerged branches across `loft-libs-*` as well (`revalidate-libs`'s `unreleased` gate fails past
   14 days without a PR: verify whether the branch is already superseded on `main` and ask before
   deleting it, or land it via a library PR first).  When a deferred loft issue already landed its
   cell on `loft-suite` `main`, pin `tests/loft-suite.pin` to a `loft-suite` branch commit that
   omits only that deferred cell while keeping all other suite fixes cherry-picked onto
   `loft-suite` `main`.
2. **Join every active loft branch.**  List them with `git fetch` and `scripts/join.py survey`
   (by content, not ancestry: a squash leaves no ancestry), take one cut sha per source, and
   build after each source ([JOINING.md](JOINING.md)).  A sibling's commit announced as not yet
   green stays out.  **Re-check every cut right before applying:** the other agents keep
   working, so fetch again and re-survey on each branch's CURRENT head (and each sibling
   checkout's local one).  A survey or an announced sha from an hour ago is a floor, not the
   cut.  **Ask each branch's agent for its cut**: `ListAgents` names them, Remote Control and
   cloud sessions included.  An agent no message reaches (no Remote Control) is not asked:
   its branch's pushed head is the cut, and only its finished, pushed fixes come in.  What the
   join and those messages bring up comes in too: a fix the agent pushes in answer, a defect
   its own branch carried.  The gathering takes minutes, not hours: once a cut is set, the NEW
   work an agent keeps building waits for the next PR, and only FIXES for what this PR carries
   are still taken.
3. **Fix what the join broke, at once** — a conflict's compile error, a clippy finding, a
   derived artefact both sides changed (re-derive it, never pick a side).  Format first
   (`cargo fmt`), then clippy (`scripts/join.py verify` runs them in that order): rustfmt
   can lengthen a function past clippy's `too_many_lines`, so a clippy run before it passes
   code the PR's Clippy job then refuses.
4. **Audit the run-time lifetime machinery** ([RUNTIME_LIFETIME.md](RUNTIME_LIFETIME.md)).
   The owner's rule: who owns and frees a store is the compiler's decision, never a count, a
   thread local or a per-run test.  Read the PR's diff for every site that releases or keeps
   a store and ask whether the release is decided by the compiler or by a value only the run
   knows; no count catches every such decider, so the reading is the audit.  Then run the
   floor, `scripts/runtime_lifetime.py --against origin/main`.  A run-time decider the PR adds
   is removed before opening, or carries the owner's recorded acceptance.  The census table
   and the analysis of one register row toward its removal go in a comment on the PR, not in
   its text (step 6).
5. **Check each fix on its own**, with a targeted CI probe on the step it repairs
   (`gh workflow run linux-probe.yml -f filter=…` or `-f run=…`; `windows-probe.yml` for a
   Windows step), not with a full gate.  A probe that cannot fail proves nothing: check that
   its filter selects the test.
6. **Open the PR** on the joined branch, current on `origin/main` (CLAUDE.md § Branch policy
   rule 6), and arm `gh pr merge --auto --squash`.  Its title and text follow
   [§ Writing the PR text](#writing-the-pr-text): what is IN the change, for a reader who
   inspects it later, never the state of our work on it.  A check's output the process asks
   for, such as step 4's census, goes in a comment.  Then dispatch the PR-head nightly
   (§ The PR-head nightly below), so its reds join run 1's.  **Then clear the runner queue for
   it** (owner): list the repository's queued and running runs (`gh run list -s queued` and
   `-s in_progress`) and cancel each one that only competes with the PR — a second run of one
   workflow on the same sha (keep the scheduled one), a scheduled rerun of a workflow already
   green on that sha, a run on a branch that has moved on.  A run that measures something not
   yet measured stays.
7. **Validate and fix red steps on the stacked branch** (`<host>-pr<N>-next`), each checked
   with its own probe as in step 5.  **Work each red job as it
   ends, not when the run does**: `scripts/pr_watch.py <N>` in the background (or a 5-minute
   schedule) looks every five minutes and reports each newly red job with its log saved, so its
   fix starts at once and is ready when the run finishes; cover required checks, advisory and
   internal-invariant gates (`Debug-assertions gate`, `Loft in loft`, `revalidate-libs`), and
   **main's nightly reds** (`Nightly health (informational)` names them, and `pr_watch.py`'s
   first call lists the red jobs of the latest nightly run on `main`).
8. **Push those fixes to the PR branch only after its current run has finished**, all at once.
   Each run is then read whole, and its red steps are fixed before the next run starts.
   Cancel the runs a push made obsolete (`gh run cancel`).  **Push with `scripts/pr_push.py
   <N>`**: it refuses while any check is still running, without a fast-forward, or off current
   main, and runs `scripts/after.py fix --pr` over everything since the PR's head first.
   That is the dev loop's checks plus what only the PR's run otherwise makes (the
   allocation pins, the platform census).  A miss there costs a whole
   run, where `find_problems.sh --changed`, the debugging loop, runs only tests.
   **Before it pushes, it reruns the last run's failures — and only those**: one per failure
   SIGNATURE (the first line of the panic or the refusal), read from each failed job's log
   (nextest's `FAIL` lines, cargo's `failures:` block, the suite's `FAIL <cell>`, the receipts
   job's stale patches, each patch its own signature).  When most of a run is red the failures
   share one cause — a wrong directory, a missing tool, a pin — and one representative shows it
   at the cost of a test, not of a local CI; past 12 signatures it stops and says to find the
   common cause.  A job with no test failure in its log failed in its setup or a script step
   (checkout, apt, a toolchain), and the informational mirrors of main's nightly cannot be cured
   by the PR: both are listed, not rerun.  A failure still red refuses the push.
   **This push is part of the cycle the PR was asked for: it is made without asking**, as soon
   as the run has finished, so the PR never waits on a fix that is ready.  `pr_push.py` moves
   the PR's head forward locally (`git fetch . HEAD:<head>`, refused unless it is a
   fast-forward) and pushes each branch as itself; a cross-name push (`git push origin
   <next>:<head>`) is the spelling a session's permission check refuses as writing over
   another branch.  **A refused or failing step is a prompt to find the plain spelling of the
   same intent, not a reason to wait**: if that is refused too, say so to the owner at once,
   in one line, with what is needed.
9. **Once it has merged, stop the PR watch, install `main`, and notify local agents**: run
   `make install-main` (into `~/.local`, from main's daily build for this host, else rebuilt
   where only what changed is compiled; [GUARDS.md](GUARDS.md) § The control is
   installed main), and tell active local sibling sessions the new `main` sha.
   They keep their branch, and merge `integration-ready` once it holds that sha.  Every agent on
   the box scores its guards against that binary (`make falsify` without `REF`); a stale one makes each score against an older main, and a
   fix main now holds reads INERT only once the install has it.  `cat
   ~/.local/share/loft/SOURCE` names the commit it was built from.
10. **Monitor the after-PR CI runs on `main`, fix any red steps, and stop when finished.**  The
   squash commit starts `CI`, `revalidate-libs`, `Loft in loft`, `Daily build`, `CodeQL`,
   `Browser threading`, and `Advisory failures` on `main` (alongside any active `loft-suite` or
   `loft-libs-*` run): poll them on a 15-minute schedule (`gh run list -R loft-lang/loft
   --branch main`), diagnose and fix any newly surfaced red steps immediately on the next
   branch, and **cancel the monitoring timer automatically as soon as all
   post-merge runs have completed** with no active or queued runs left (do not keep polling an
   idle queue waiting for the nightly run).  These runs happen anyway; a workflow
   dispatched by hand without a question only these cannot answer takes runner time the PRs
   and nightlies need.  The open bug issues are worked in the same pass (`make work`).

**Two runs, two jobs.**  The FIRST run is discovery: with optimization work this destructive, a
union is not green before the checks the PR exists for have run, so a red first run is the
design working.  Every red it shows — the tests, the informational and advisory steps, and
main's nightly reds (step 7) — is fixed on the next branch before the second run, and the
SECOND run is meant to be entirely green: it lands the PR on `main`.  What slips through to
it is sorted by whether it blocks the merge, which only a REQUIRED check does (the six of
[§ Remote CI](#remote-ci); the Linux `Test` gathers every test shard).  A red required check
holds auto-merge, so its fix is pushed for a third run.  Anything else red does not stop
auto-merge from landing the PR: its fix stays on the next branch and goes with the NEXT PR,
as does any fix left there at the merge: fixed, just not on `main` yet.  The same holds when
the FIRST run already has every required check green, which is rare: auto-merge lands it
then, and the discovery fixes wait on the next branch the same way, at most a day.

### Writing the PR text

A PR's title and text are read later by someone inspecting the change — from `git blame`, from
a release's notes, from an issue that links it — who has the code and nothing of the session
that made it (owner).  A squash merge makes the **title** the subject of the commit on `main`
(`… (#N)`); the commit's body is the branch's commit messages, and the PR's text is reached
through that number.  So both describe **what is in the change**, never the state of our work
on it.

**In:**

- **What a program does differently after it**, one area per paragraph, each led by a bold
  phrase: a wrong answer fixed, a feature added, a refusal widened or narrowed, a diagnostic
  added, something faster.  Plain sentences from the loft programmer's side; the benefit may be
  spelled out as what the programmer gains.
- **A contract it changes on purpose**, said as such, with what a program written before it
  now meets (`freeze:broken`, `.github/LABELS.md`).
- **Where a reader inspects it:** the rule or decision it implements (`@FR-…`, `@C<n>`), the doc
  that states the behaviour, the guard in the change that holds it (a suite cell, a test), and
  the switch that turns a new rewrite off.  These are part of the change.
- **The links:** `#N` for an issue, then the `Fixes #N` lines.

**Out — our state, which is stale the day the PR merges:**

- what we ran to check it: the gates, the CI runs, the probe matrices, the counts they gave;
- what is not included, left for later, still open or still red;
- how it came to be: the agents, branches, joins and cuts, the order of the work, what was
  tried first, which run found a defect;
- a plan's phase ids or a tag that means nothing outside the project, unless the sentence
  says what it is.

That material goes where it is current: a check's output in a PR comment, an open question in
its issue or plan, what is in flight in the session handoff.

**The test** is the doc contract's deletion test ([DOC_QUALITY.md](DOC_QUALITY.md)): delete
every sentence about our work; what remains must still tell the reader what the change does
and where to look.  A guideline, not a mechanical strip: a line of context that helps the
later reader stays.

The shapes that slip in, each OUT:

- an opening that names the work instead of the change: *"A join of the active branches onto
  main: this stream's fixes, the tester's, loft2's port…"*;
- a stand-in for a description: *"The other sources' own changes, each described in their
  commits"* — describe them, or leave them to the commit log;
- a `## Checked` section: *"own_sweep reads CLEAN; clippy and the ratchet pass; the suite pin
  is moved"*;
- a `## Still red` or `## Not included` section: *"Windows selfhost tests reach their
  deadline, for the next run"*;
- an agent's name or a phase id in a change's line: *"(loft2)"*, *"@PLN239 P3 S5"*.

```text
OUT: "Exit codes reworked (@C200); ran the exit-code tests on both backends, all green."
IN:  "A refusal and a failed run no longer share exit code 1: `loft`, `--check` and `--tests`
      answer 0 held, 1 failed, 2 nothing to run, 3 refused before running, 4 refused only by
      denied warnings (@C200, `tests/exit_codes.rs::the_exit_code_names_the_phase_that_stopped_the_run`)."
```

**The title** is one sentence saying what is now true, like a commit subject (§ Commit message
style), covering the largest change; not the branch, the join, a list of tags or a state of
ours (*"…, main's attic reds cleared"*).

### The PR-head nightly

A pull request's own run of the nightly workflow (`miri.yml`) skips its heavy jobs: the
platform C sweeps (macOS, MinGW, MSVC), the poison and release-gate sweeps, valgrind, the
toolchain matrix.  Those reds then surfaced only in `main`'s next nightly, after the merge, and
the next PR fixed them while bringing its own.  So the nightly runs on the PR's head as well:

```bash
gh workflow run miri.yml --ref <pr-branch> -f pr_head=true
```

`pr_head` runs only the jobs a pull_request run skips (the rest ran in the PR's CI on the same
commit).  When they finish, its `pr-head-report` job sets the commit status `nightly / PR head`
on that commit and rewrites the PR's `Nightly health` comment
(`.github/scripts/nightly-health.js`, the PR job's own script), which then reports this run
instead of `main`'s.  A push moves the head, and the comment falls back to `main`'s run until
the nightly is dispatched again.

It never blocks the PR: neither the status nor `Nightly health` is a required check, so
auto-merge does not wait for it.  Dispatched with the PR (step 6) it runs beside run 1, about
1 h 20 min, and its reds are fixed on the next branch with run 1's: the aim is a green nightly
on `main` the night after the merge.  It costs about one nightly's runner time per PR (about
1150 runner-minutes, most of them on macOS and Windows).

It competes for runners with the PR's own run, and runners are handed out in queue order.
The workflow keeps the order itself: every job a pull_request run skips needs `pr-ci-started`,
which waits until the CI and revalidate-libs runs on the same commit have no job left in the
queue (two looks a minute apart, since a run adds jobs as the ones they need finish), and
starts the nightly all the same after 45 minutes.  So the dispatch may be sent at any moment,
beside the push included.  What stays a judgement is the head: dispatch on one that already
carries every known fix, because a push replaces the head and the run on the old one is
runner time spent on nothing (`gh run cancel` it).

A nightly red in a consumer's suite (`consumer-main-health`) is triaged before
it is fixed: run the consumer's suite on `main`'s own binary.  A failure there too is the
consumer lagging the language (a stale lock, an API the rules now refuse), not this PR's
regression.  The consumer's tree stays read-only (CLAUDE.md § Dogfood loop): its fix is made
in a fresh clone and pushed only on the owner's word.

A language change can retro-break a shipped library while every branch gate stays green,
because the library gate runs only on PRs and on `main`: run
[REVALIDATE_LIBS.md](REVALIDATE_LIBS.md)'s script from the branch.

### Probing a red step during PR validation

A fix for a red step is checked by running the tests that were red, on the platform that
failed, before it goes onto the PR.  The PR's own next run is the full verdict, so a probe
never repeats it: no whole `ci.yml`, `miri.yml` or `revalidate-libs.yml` dispatch while the PR
is in validation.  They share the account's job slots (about twenty at once), and a duplicate
keeps the PR's own jobs queued.  The failing names come from the red job's log.

| Red step | The probe |
|---|---|
| A Linux test shard (`Test (ubuntu-latest) [*]`) | the tests locally (`cargo nextest run -E 'test(=a) \| test(=b)'`), or `linux-probe.yml -f filter='test(=a) \| test(=b)'` |
| `Test (macos-latest)` | `macos-probe.yml -f filter='test(=a) \| test(=b)'` |
| A Windows leg | `windows-probe.yml -f tests='--test <binary> <name>'`, one dispatch per binary |
| A sanitizer or assertion gate (ASan, `LOFT_POISON*`, `LOFT_VERIFY_STACK`, debug assertions, `stack_align_guard`) | first the failing test in an ordinary build, since a guard or census failure fails there too; under its instrument only if the failure needs it.  `gate-probe.yml -f legs=da` re-runs the debug-assertions sweep alone |
| A library leg (`revalidate-libs`, `<pkg> <version>`) | locally: `loft test --native-c` (or the failing backend) in a COPY of `~/.loft/registry/<pkg>-<version>/`, on the branch's build and on the released one |
| `Language suite` | locally: `python3 ../loft-suite/loft-suite check`, or `make suite ARGS="@FR-<Rule>"` |
| Format, clippy, doc hygiene, feature catalogue, the censuses | locally; no runner needed |
| A nightly red (the daily build, the miri nightly) | the platform probe above for exactly the failing tests, on the PR's next branch |

A probe dispatches on the PR's next branch (`<host>-pr<N>-next`).  `ci.yml` has a per-ref
concurrency group that cancels the older run, so a second `ci.yml` dispatch on one ref cancels
the first; the probe workflows have none and run side by side.

---

## Working on a change

### Announce each step

State the name of every step as you start or finish it, with the issue or item ID when one
exists: *"Starting #1703: reducing the repro"*, *"Finished: clippy clean, both variants"*.  The
user sees text output, not tool calls; a running status line lets them interrupt early when
the plan is wrong and resume efficiently when context runs out.

### Keeping the context budget small

Token cost scales with turns times context size: every large file slice or build log brought
into the main conversation is paid again on every later turn.

1. **Read narrow and act in parallel.**  Find exact lines with `grep -n`, then read 30–60-line
   windows rather than hundreds of lines of a large module.  Issue independent reads — and
   independent edits — in one parallel turn rather than one tool call per turn.
2. **Hand off a read only when it is large and its answer is short.**  A cross-module survey, or
   a side-by-side comparison across large files (porting a pass, comparing two implementations),
   can run in a read-only subagent that returns the sites, the invariant and the exact diff
   specification; the source text stays in its context.  A subagent starts with nothing and reads
   again what it needs, so read a few known files directly.
3. **Batch compatible changes per slow build, and pre-flight with `--timeout <secs> --check`.**
   Where verification compiles a heavy target (a release binary, a full front-end image, or a
   corpus survey), group independent edits into one build-and-measure pass.  Audit every touched
   site against the language's common traps (sentinel indices such as `NO_TYPE`, `??` operator
   precedence, cross-module visibility — see the `loft-write` skill), and run a bounded
   front-end check (`loft --timeout 30 --no-warnings --check … <entry.loft>`, never `--dump`)
   before launching a multi-minute C-units build.
4. **Keep command output quiet.**  Pass `-q` to `cargo` when crate progress adds no signal, and
   trim verbose command output to what answers the question so routine build logs do not live
   in the transcript.
5. **Commit and push each batch, so that compacting is safe.**  `/compact` and a fresh session
   are the owner's to start; a batch that is verified, committed and pushed lets the next one
   start from the repository state rather than carry finished diffs.

### Splitting a large change

A change too large to review as one commit is split into steps that each:
1. pass `make ci` on their own;
2. carry at least one test that exercises the step;
3. leave the tree better or equal — no regression, no dead path, no half-working feature a
   loft program can see.

Split at natural seams: independent areas of the code (a parser change, a runtime change),
phases of a design, a guard before the full fix, the common case before the edge cases.  A
commit should rarely exceed about 200 lines of non-test Rust.  For a plan, write the steps into
the plan before the first commit lands; if you cannot write a test for a step, the boundary is
wrong.  Plan phases: the **loft-plan-workflow** skill.

### Inserting Discovered Enhancements Into the Active Plan

Building a real consumer surfaces gaps in the language and stdlib that toy programs never hit.
At the moment of discovery there are three choices:

1. **Work around it in the consumer**, with a comment naming the gap's home.
2. **Route it to its canonical home** and keep building.
3. **Insert a step into the active plan that fixes the gap**, then resume the feature work.

**Default to (3) when the fix is XS or S** (under half a day): the fix becomes a step of the
plan's CURRENT phase, landed before the next phase opens.  You already understand the site,
and the compiler or stdlib code is one or two edits away.

Use (1) + (2) instead when the fix needs design (typer architecture, a multi-file refactor, an
ABI break), is M+ and would push the phase past its budget, or changes observable language
semantics (that needs a design and a migration of its own).  Do not let a small fix grow into
an unrelated subsystem's arc.

#### How items are documented (one canonical home each, no duplicates)

A gap that is not fixed now goes to its ONE home; never invent a parallel catalogue.  The full
split is [ISSUE_TRACKING.md § The split](ISSUE_TRACKING.md#the-split--what-lives-where); for
discovered gaps:

| Item | Home |
|---|---|
| **Bug** — observable wrong behaviour, a panic, a rejection | a GitHub issue in `loft-lang/loft` ([CLAUDE.md § Bug-filing policy](../../CLAUDE.md)) |
| **Stdlib gap** that fits the existing API surface | a row in [STDLIB.md § Open work](STDLIB.md#open-work) |
| **Native codegen follow-up** | a row in [NATIVE.md § Open work](NATIVE.md#open-work) |
| **Known tradeoff**, not a defect | [QUALITY.md](QUALITY.md) |
| **Feature or infra catalogue entry** | a `loft-lang/features` issue |
| **New library, or an M+ feature** needing its own design | a `loft-lang/plans` issue (`@PLN<n>`) |

**The workaround comment is mandatory** whichever choice you make, and names the home so it
explains itself.  It is removed in the commit that ships the fix.

```loft
// `s[i] ?? '<char>'` fails to compile on native (loft#<N>); the
// surrounding `i < n` guard already keeps `i` in range, so read it bare.
c = line[i];
```

#### Schedule-to-fix lives in the active plan

The canonical home holds the design, the details and the reproducer.  The active plan holds
the SCHEDULE: a step row naming the home, the files to touch and the test.  Without that row a
home entry can wait indefinitely.  A gap found mid-phase gets both: filed in its home, then a
step appended to the SAME phase.  A gap too big for one step gets its own plan issue and a
tracking row that closes when that plan ships its first phase.

### Where a rule's letter and the code disagree

**Apply the strict reading of the written rule, without asking** (the owner's standing
ruling).  The formal doctrine already says the code changes to match the rules
([formal/README.md](formal/README.md)).  When a fix meets a rule whose letter says one thing and
the code another, apply the letter, land the fix with its verification, and add the trailer
`Contract: strained — letter applied: <rule> <what moved>`.  The owner reads these trailers in
one sitting; disagreeing is a revert of a commit that names what it changed.

**Only three kinds of question reach the owner:**
1. **a rule that does not exist yet** — the letter is silent, so there is nothing to apply;
2. **a change to a shipped surface** — a refusal, a spelling, an observable behaviour a
   published program may depend on ([COMPATIBILITY.md](COMPATIBILITY.md));
3. **two rules in conflict** — the letters disagree with each other, not only with the code.

Everything else is the agent's to decide.  A question the rules already answer, asked anyway,
spends the owner's attention, which is meant for the engine
([STABILITY_ROADMAP.md § The owner's directive](STABILITY_ROADMAP.md)).

### Validation against CODE.md

Before committing, check new code against [CODE.md](CODE.md):

| Check | How | Note |
|---|---|---|
| No clippy warnings | both variants: `cargo clippy -- -D warnings`, `cargo clippy --all-targets --all-features -- -D warnings` | a pre-existing lint in code you did not write is still yours to clear — [Pre-existing vs. newly-introduced failures](#pre-existing-vs-newly-introduced-failures--always-irrelevant) |
| Formatted | `cargo fmt`, then `cargo fmt -- --check` | |
| Naming | by hand | `n_<name>` for global natives; `t_<LEN><Type>_<method>` for methods |
| Function length | clippy | a function you change loses its `inherited` exemption: split it in its own commit, or write the real reason — [CODE.md § Functions](CODE.md#functions) |
| Null sentinels | by hand | a numeric function returning null uses `i32::MIN` / `i64::MIN` / `f64::NAN`, never `0` |

A refactor of a function a feature merely touched goes in its own behaviour-neutral commit, so
the feature's diff stays reviewable.

### Debugging a regression

The rules are [CLAUDE.md § Debugging policy](../../CLAUDE.md): never `git bisect`, never
`git checkout HEAD -- <file>`, matrix first for anything non-trivial.  The flow is
[DEBUG.md](DEBUG.md).  In short:

1. Write a minimal `.loft` reproducer in `tests/scripts/` with `#test` functions as its entry points;
   mark a known failure `// @EXPECT_FAIL: <message>` (a compile error: `// @EXPECT_ERROR:`)
   so the suite stays green while you work.
2. Read the dump: `LOFT_LOG=minimal cargo test --test <suite> <name>`, then
   `tests/dumps/<name>.txt` (IR, bytecode, trace); `LOFT_LOG=crash_tail:50` for the steps
   before a panic.  Stop at a line with `loft debug prog.loft:<line>` instead of adding prints.
3. Read the 3–5 source files the trace names; for what a recent commit changed, `git show
   <sha>` — read the diff, never re-run old code.
4. Fix forward, then remove the annotation: the runner prints
   `FIXED <path>::<name> (was @EXPECT_FAIL, now passes)` for a function that passes.

### Bug-filing During a Hunt — MANDATORY

The policy is [CLAUDE.md § Bug-filing policy](../../CLAUDE.md): **default is FIX, not file**;
file a GitHub issue only when the finding blocks the current fix or needs design, with a
both-backend repro and its labels; inside an investigation plan, never file.  A bug you just
fixed gets a regression test and no issue.  Filing is not a licence to grow the active fix:
bundle a second bug into it only when both share one fix site.

A survey that finds the siblings of the bug you are on:
- `grep -E "(workaround|caveat|but the|but is|currently ignored|FIXME|TODO)"` over the diff and
  the surrounding files finds self-flagged latent bugs;
- variant probes (another left-hand side, another scope, another element type) find sibling
  shapes — `python3 scripts/matrix_axes.py file <guard.loft>` names the axes you held fixed;
- comparing the fix with every symmetric path finds the one that did not get it.

---

### A cause behind several issues goes to the owner

When issues share one cause, or a cure needs one more exception to a rule, the cause is a problem of the
design and not one more issue (owner).  Name it in plain words, with the number of issues that hang on it
and what was checked.  Then weigh the ways to take it away for good, each one tried on a small program
first.  New problems that show up later are ordinary development; a blocker that is known is removed
whole, not worked around case by case.

## Commits

**Every commit passes the local gate** ([Local CI gate](#local-ci-gate)); a branch may hold any
number of them.  Each is one coherent change:

- a fix and its guard ship together; a guard records `@falsified-at:` — the run showing it
  fails on the build it was written to catch ([GUARDS.md](GUARDS.md), `make falsify`);
- a test written before its implementation, in a separate commit, is marked
  `#[ignore = "<reason>"]` or `@EXPECT_FAIL` and enabled in the commit that makes it pass;
- a behaviour-neutral refactor gets its own commit;
- documentation gets its own commit, on the same branch ([Documentation updates](#documentation-updates));
- a tool's output is committed only when its ANSWER changed: a run that only re-stamps files
  (every finding's `checked:` line, a re-run sha) is noise, and a stamping tool writes only on a
  changed verdict.

When one branch carries several items, or several phases of one item, each gets its own
commits, so the history pins a change to one item.

### Commit message style

The **subject** is one sentence saying what is now true, in the present tense — *"A vector
copied into an empty destination claims its length, so a builder written in its element keeps
the copy's size"* — not the edit made (*"fix vector_add"*).  The **body** gives the cause, what
the change does and the guard that holds it; name a function only when it is the thing changed,
and never list the files touched (the diff shows them).  **Like a PR's text and a code comment,
a commit message describes and explains what is in the commit** (owner, a guideline rather
than a ban; commits, PR text and code are public facing, read by people outside the project
who have only what is written — the maintainer docs under `doc/claude/` stay as detailed as
the work needs): mostly not the process that produced it (what was tried, which run found it,
which agent or branch it came from) or what it leaves out.  The guard's falsification is
recorded in the guard's own header.  **Trailers:** `Fixes #N` with a
`Contract: settled|strained — <why>` line beside it ([CLAUDE.md § Bug-filing policy](../../CLAUDE.md)),
then the co-author line the session names.  `make hooks` installs the `commit-msg` hook that
reports an issue mentioned without its `Fixes` trailer.

### Documentation updates

Documentation ships in the same branch as the code it describes, in its own commit — never a
separate docs branch or PR, and a small edit gets no PR of its own.  Skip rows the change
clearly does not affect:

| Document | Update when… |
|---|---|
| `doc/claude/CHANGELOG_TECHNICAL.md` | Always — a detailed entry under `## [Unreleased]` |
| `CHANGELOG.md` | The change is user-visible — a plain-language entry under the current `## YYYY-MM` |
| `doc/claude/PLANNING.md`, `ROADMAP.md` | An item completed (remove it — completion history is git and the changelog) or a new one was found |
| A GitHub issue | A bug found and NOT fixed ([ISSUE_TRACKING.md](ISSUE_TRACKING.md)); a fixed one gets `Fixes #N` in its commit |
| `doc/claude/CAVEATS.md` | An edge case was fixed, or a workaround found (with its test) |
| `doc/claude/TESTING.md` § Open work | Coverage improved, or a gap was found |
| `doc/claude/STDLIB.md` / `LOFT.md` | A stdlib function, or the language's syntax or semantics, changed |
| `doc/claude/INTERNALS.md` / `INTERMEDIATE.md` | A new operator, runtime state or native function |
| `doc/claude/INCONSISTENCIES.md` / `NATIVE.md` | A language quirk was found or resolved; a native design correction |
| `README.md` | A new user-facing feature, command or example |
| The feature's design doc or plan | The implementation diverged from the design, or a phase completed |
| `.claude/skills/loft-write/SKILL.md` | A new pattern, caveat or convention for writing `.loft` |

Then grep `doc/claude/` for the feature's key nouns and update what else describes it.  The
rules every doc edit follows are [DOC_CONTRACT.md](DOC_CONTRACT.md); the edit hook reports what
a script can check.

### Moving a doc, and repairing links

**Move a file or directory with `make plan-move FROM=<path> TO=<path>`, never a bare
`git mv`.**  The rename decides every link it breaks, so the command rewrites them as it moves:
links into the moved path from anywhere in the tree, links out of it from its new depth, and
repo-rooted spellings of the old path in code, tests and scripts.  It then rebuilds the index
and runs the drift checker.  `python3 tools/indexer/rewrite_links.py FROM TO` is the dry run.

**`make doc-fix` repairs links that are already broken.**  A link is repaired only when
exactly one tracked path ends in every segment the link names.  Anything else is printed as a
`flag` for a person: a target that has left the tree (a library now in a `loft-libs-*` repo
wants that repo's URL) or a name several files share.
A `#fragment` into a markdown file must name an anchor it renders — a heading's slug as
GitHub computes it (`-1`, `-2` for repeats), an `id=`/`name=` attribute, or a heading's
`{#id}` — and a dead one is always a `flag`: a renamed heading has no successor a tool can
pick, so point it at the heading that holds the content now or drop the fragment.
`tests/doc_hygiene.rs::every_markdown_link_resolves` fails on any `fix` or `flag`, and
`the_link_check_answers_its_known_cases` runs the tool's `--self-test`.  Not links: fenced
blocks (closed the CommonMark way — a bare fence of the same character, at least as long),
inline code spans, `<placeholder>` targets, a line marked `<!--noindex-->`, and
`tests/fixtures/`.

### Pushing `.github/workflows/` changes — use the SSH remote

GitHub rejects a push that creates or updates a file under `.github/workflows/` when the
credential is an OAuth-app token without `workflow` scope:

```
! [remote rejected]  <branch> -> <branch>
  (refusing to allow an OAuth App to create or update workflow
   `.github/workflows/ci.yml` without `workflow` scope)
```

In agent sessions the git credential helper is `gh auth git-credential`, whose token carries
`repo` but not `workflow`.  The refusal is server-side, so disabling the command sandbox does
not help.  The SSH key has no per-scope gate:

```bash
git push git@github.com:loft-lang/loft.git HEAD:<branch>     # one-shot
git remote set-url origin git@github.com:loft-lang/loft.git  # or every push
```

Other changes push fine over HTTPS.

---

## CI Validation

### Pre-existing vs. newly-introduced failures — always irrelevant

**A red gate is a red gate, whoever made it red.**  If `make ci` is red when you reach for
`git commit`, fix it first — whether the failure was already on the base branch, came with a
toolchain upgrade, or is yours.  Nobody after you can tell "broken by this commit" from
"broken earlier" from the symptom, and a gate left red turns every later run into noise that
hides the next real regression.  Leave the gate cleaner than you found it.

- A toolchain upgrade brings new clippy lints → fix them (apply the suggestion, or a scoped
  `#[allow(...)]` with a comment saying why the lint is a false positive).  Do not revert the
  toolchain.
- `cargo fmt --check` reports drift in a file you did not touch → run `cargo fmt` and say so in
  the commit message.
- A dead-code warning from a build-profile `cfg` → gate the item with the same `cfg`, or
  `#[allow(dead_code)]` with a comment naming the gated call site.
- A test fails on your branch AND on `origin/main` → it still blocks your commit.  When its
  cause is outside your work, repair it in a separate preparatory commit on your branch.

### Local CI gate

**One full gate per change whose reach you cannot bound — not one per commit.**  `make ci` runs
fmt, both clippy variants, the no-default-features and wasm builds, the native fixture cdylibs,
then the suite (the stages before the suite stop at their first failure; the suite collects up
to `CI_MAX_FAIL`, default 5).  It takes ~20 minutes, so the gate is used once and the cheap
tools around it do the rest:

```bash
./scripts/find_problems.sh --changed      # seconds: the subjects your diff touches, while iterating
make after-fix                            # after a fix: every check the diff calls for, dev binary, timed
scripts/ci-run.sh start                   # the full gate; a ~15 s pre-flight refuses it first
                                          #   when fmt, an audit row or doc drift would stop it
scripts/ci-run.sh recheck                 # AFTER a gate: its failed tests + what changed since
```

**After a red gate, `recheck` — do not restart it.**  Fix what it named, then `recheck` re-runs
exactly the failed tests, the pre-flight, both clippy variants when Rust changed since the
gate, and `find_problems.sh --changed <gate sha>`.  The gate plus a green recheck is the
evidence for a push; name both.  A NEW full gate is owed only when the fix's reach is not known —
the cases [CI_BUDGET.md § After a red gate](CI_BUDGET.md#after-a-red-gate-recheck-do-not-restart)
lists — and never before opening a PR, whose own `ci.yml` is the full gate on the exact sha.

Start a long gate with `scripts/ci-run.sh start` and wait on its recorded pid, never on a
process name ([CLAUDE.md § Key commands](../../CLAUDE.md)).  When this box cannot run the gate
reliably, run the same gate on GitHub: `gh workflow run ci.yml --ref <branch> -f
os=ubuntu-latest` ([CI_BUDGET.md § When the local gate is unreliable](CI_BUDGET.md)).

Keep the **installed** loft current: a stale one answers for an old source tree.
`make install-user` installs the binary, the standard library and the components into
`~/.local` without root, and checks that `command -v loft` is the binary just installed.

#### Common pitfalls

| Pitfall | What fails | Cure |
|---|---|---|
| `cargo clippy` without `-D warnings`, or only one variant | CI denies warnings, and runs the `--all-targets --all-features` variant too | both variants, with `-D warnings` |
| `#[cfg(feature = "X")]` on an entry of a registration table | registration order shifts, and tests crash with "index out of bounds" | keep every entry, gate only what it includes |
| New files with crypto or FFI constants | pedantic lints (`unreadable_literal`, `many_single_char_names`, `cast_lossless`) | `#[allow(clippy::…)]` on the function or constant |
| A new operator or builtin | `index/target_surface.json` drifts and `make ci` fails a guard no targeted suite shows | `make surface-gen` (it builds the wasm32 runtime it probes) |

### Remote CI

`main` requires seven checks: **Test (ubuntu-latest)**, **Test (macos-latest)**, **Test
(windows-latest)**, **Clippy**, **Format**, **Language suite (ubuntu-latest)** and **store
lifetime scan (ubuntu)** (every corpus program reads clean in the store records).  They are
set in the classic branch protection, not in the `Use branches` ruleset (which holds linear
history), so the ruleset endpoint does not list them; read them with
`gh api repos/loft-lang/loft/branches/main/protection --jq '.required_status_checks.contexts'`.
On a pull request four of them can go red: `Test (macos-latest)` and `Test (windows-latest)`
are placeholders there that always pass (those platforms run on the push to `main` and
daily), and `Test (ubuntu-latest)` gathers the Linux shards, so a red shard holds the merge
too.
`ci.yml` runs many more jobs, most advisory;
what runs when, and the 20-minute PR budget, are [CI_BUDGET.md](CI_BUDGET.md).  A failure on one
platform only is usually a path separator or timing; reproduce it on that platform through
`gh workflow run ci.yml --ref <branch> -f os=<os>`.

Pushing a green branch needs no ask; opening a PR does.  With a PR open, nothing is pushed to
it while its run is in flight: the fixes wait on the next branch and go out together with
`scripts/pr_push.py`, which refuses an early push ([CLAUDE.md § Branch policy](../../CLAUDE.md)
rule 4, [§ The PR cycle](#the-pr-cycle) step 8).

---

## GitHub Issues and Releases — Hard Limits

**Issues follow [CLAUDE.md § Bug-filing policy](../../CLAUDE.md).**  A bug you are not fixing
now is a GitHub issue with a both-backend repro and its labels; a bug fixed in the same session
gets a regression test and no issue.  Plans are `loft-lang/plans` issues.  Design decisions and
standing state live in `doc/claude/`: an issue is a pick-up, never the home of a decision.

**Never trigger or automate a release.**  A release has a manual validation phase
([RELEASE.md](RELEASE.md)): hands-on testing of the built binaries on each platform, a review
of the changelog, and a deliberate version decision.  Do not push release tags, trigger release
workflows or draft GitHub Releases.

**Merging is squash or rebase, never a merge commit.**  The `Use branches` ruleset on `main`
requires linear history, so `gh pr merge --merge` is refused with *"Merge method merge commits
are not allowed on this repository"*.  The classic branch-protection API reports
`required_linear_history: false` because the rule lives in the ruleset
(`/repos/<owner>/<repo>/rulesets`); read both.  Use `--squash`.  A refused `--merge` arms
nothing, so it is a safe probe; a `--squash` on a PR with green required checks merges almost
at once, so arm it only when a merge is wanted.

---

## Closed-by-Decision Register

Before proposing a feature, fix or language change, check
[DESIGN_DECISIONS.md](DESIGN_DECISIONS.md).  It records questions evaluated and explicitly
declined — feature proposals, accepted limitations, design choices — so the same questions do
not resurface every session.

- Closed items are **not** backlog: they do not belong in ROADMAP.md's milestones,
  PLANNING.md's priorities or QUALITY.md's active tables.  A cross-reference in an "Out of
  scope" section is enough.
- **Re-opening** requires new evidence (a use case, an incident, a measurement) not available
  at the decision; put it at the top of the revived entry.
- **Adding** an entry requires the question, the evaluation, the decision with its date, and
  a "revisit when" trigger: the compact entry goes in the register, the deliberation in
  [DESIGN_DECISIONS-history.md](DESIGN_DECISIONS-history.md) under the same heading
  ([DESIGN_DECISIONS_RULES.md § Using the register](DESIGN_DECISIONS_RULES.md#using-the-register)).

When declining a proposal, strike it (`~~…~~`) in its source doc and append a pointer to its
DESIGN_DECISIONS.md entry.

---

## Agent permissions — what runs without asking

The owner is often away from the screen, and a permission prompt with nobody there stalls the
whole loop.  So the commands the work repeats are allow-listed in the checkout's
`.claude/settings.local.json` (personal, per checkout) and `.claude/settings.json` (git-ignored
here), and an agent writes its commands in exactly those spellings.  The set is a TRIAL: it is
kept while it is enough for regular work, and what still prompts is evaluated with the owner
when it proves short — an agent never widens it on its own.

| tier | commands | status |
|---|---|---|
| safe — no new code runs, local or on the agent's own branches, undoable | `git add` / `commit` / `mv` / `rm` / `fetch` / `cherry-pick`, `git rebase -q --onto origin/main …`, `git push -q [--force-with-lease \| -u] origin tuxedo-*`, `cargo fmt [--check]`, `mkdir -p`; read-only `gh run watch`, `git apply [--3way] --check`, `make -s work`, `gh label list`, `scripts/wait_for.sh` | allowed |
| more or less safe — runs this repo's own code | `cargo build` / `test` / `clippy`, `target/{debug,release}/loft`, `python3 scripts/*`, `scripts/*`, `make -s …`, `gh workflow run`, `gh run rerun` | offered, not granted — to be evaluated |
| keep asking — arbitrary, irreversible or seen by others | inline `python3 -` / `-c`, `sed -i`, `rm -rf`, `kill`, `chmod`, `systemd-run` (it wraps any command), `gh pr create` / `merge`, `gh issue create` / `edit` / `close` / `comment`, a push to any branch but the agent's own | not allowed |

What keeps the prompts down besides the list: files are edited with the editor tool, never with an
inline `python3` snippet or `sed -i` (the two largest prompt sources measured); the repository's
tools run as committed scripts; and the language suite's `main` push, though permitted by
policy, cannot be allow-listed as `git push -q origin HEAD:main` — the same spelling in loft's own
checkout would push loft's `main` — so it asks until it is spelled with the suite's path.

## See also

- [CODE.md](CODE.md) — naming, function length, clippy policy, null sentinels
- [JOINING.md](JOINING.md) — a squash that carried your commits, joining sibling checkouts
- [REVALIDATE_LIBS.md](REVALIDATE_LIBS.md) — checking the shipped libraries against this loft
- [TESTING.md](TESTING.md) — the test framework; [GUARDS.md](GUARDS.md) — guards and `@falsified-at:`
- [ISSUE_TRACKING.md](ISSUE_TRACKING.md) — where open work lives
- [RELEASE.md](RELEASE.md) — gate criteria and the release checklist
- [DEVELOPMENT-history.md](DEVELOPMENT-history.md) — the incidents behind these rules
