#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The work that is due every week: what is overdue, and the one issue that says so.

    scripts/weekly.py                          # every row: up to date or overdue, and why
    scripts/weekly.py done ROW [--commit SHA] --note 'what was run and what it gave'
    scripts/weekly.py accept ROW --note 'why this red is accepted for now'
    scripts/weekly.py issue                    # the issue as it would be written; changes nothing
    scripts/weekly.py issue --publish          # open, update or close it (weekly-work.yml, daily)

There is no issue while everything is up to date.  When a row is older than its limit, ONE issue
(label `weekly-work`) names what is overdue, since when, the command, and what counts as done.
It is rewritten daily and closed when every row is up to date.

The dates come from the data, never from the issue.  Most rows are MEASURED (a workflow's runs, a
committed series, the registry's signature) and take no tick.  A row only a person or an agent can
do is recorded in `index/weekly_done.tsv` by `done`, which needs a note: commit and push that file.
It is read on `main` and on the branches where work is gathered (REFS), and the newest record
counts, so a record does not wait for a pull request.

- A weekly run that was red, or did not start, is not up to date: its row stays until a green run,
  or until `accept` records why the red is accepted.  An acceptance lasts as long as the row's limit.
  A file too large to split in a week is accepted the same way; no other row can be.
- A source that is missing or cannot be read makes its row overdue: nothing was measured.
- The rows `code-scan` and `fix-write-ups` hold a date and nothing else: `done` takes no commit or
  note for them.

`--fetch` renews the branches in REFS first; `--now YYYY-MM-DDThh:mm:ssZ` measures against
another moment.  Exit: 0 (an overdue row is a report, not a failure) · 1 GitHub refused a change
to the issue, or a list of issues · 2 usage.
"""
import argparse
import datetime as dt
import heapq
import importlib.util
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ci_failure_digest as digest  # noqa: E402 — `gh` with its retries
import night  # noqa: E402
import stability_read as stability  # noqa: E402 — the weekly series' one reader

ROOT = os.path.dirname(HERE)
REPO = os.environ.get("GH_REPO", "loft-lang/loft")
REFS = ("main", "integration-ready", "integration", "tuxedo-merger")
DONE = "index/weekly_done.tsv"
SERIES = "index/stability_weekly.tsv"
LEDGER, PARTS = "index/suite_curation.tsv", "index/suite_curation_parts.tsv"
FIRST_OVERLAP_WEEK = "2026-12-28"   # the first week that owes a look at the tests for overlap
PORTAL = "bench/portal/results/"
LABEL = "weekly-work"
TITLE = "Weekly work is overdue"
MARK = re.compile(r"<!-- weekly-overdue: ([\w -]*) -->")
UTC = dt.timezone.utc
HEAD = ("# The weekly work that nothing measures, one line per time it was done, and each red run that\n"
        "# was accepted.  Written by `scripts/weekly.py done|accept`; never by hand.\n"
        "row\tkind\tdate\tcommit\tnote\n")


def moment(text):
    """A UTC moment from `YYYY-MM-DD` or `YYYY-MM-DDThh:mm:ssZ`."""
    fmt = "%Y-%m-%d" if len(text) == 10 else "%Y-%m-%dT%H:%M:%SZ"
    return dt.datetime.strptime(text, fmt).replace(tzinfo=UTC)


class Unreadable(Exception):
    """The source of a row gave no date."""


# ── the branches ──────────────────────────────────────────────────────────────────────────

def git(*args):
    r = subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True, encoding="utf-8")
    return r.stdout if r.returncode == 0 else None


def fetch():
    """Renew each branch of REFS that exists.  Without its history only where this clone has none
    already, as on a runner: `--depth` in a full clone cuts the history of all its worktrees."""
    depth = ["--depth", "1"] if (git("rev-parse", "--is-shallow-repository") or "").strip() == "true" else []
    for ref in REFS:
        git("fetch", "-q", *depth, "origin", f"+refs/heads/{ref}:refs/remotes/origin/{ref}")


def texts(path):
    """The file on each branch of REFS that has it, and in this checkout."""
    out = [t for t in (git("show", f"origin/{ref}:{path}") for ref in REFS) if t]
    try:
        with open(os.path.join(ROOT, path), encoding="utf-8") as f:
            out.append(f.read())
    except OSError:
        pass
    if not out:
        raise Unreadable(f"{path} cannot be read on any branch")
    return out


def records(text):
    """The lines of `index/weekly_done.tsv`: (row, kind, date, commit, note)."""
    out = []
    for line in text.splitlines():
        if not line or line.startswith("#") or line.startswith("row\t"):
            continue
        part = line.split("\t")
        if len(part) != 5:
            raise Unreadable(f"{DONE} has a line without its five fields")
        try:
            out.append((part[0], part[1], moment(part[2]), part[3], part[4]))
        except ValueError:
            raise Unreadable(f"{DONE} has a line without a date") from None
    return out


def newest_record(row, kind):
    found = [r for t in texts(DONE) for r in records(t) if r[0] == row and r[1] == kind]
    return max(found, key=lambda r: r[2], default=None)


# ── the sources: each answers (the moment it was last done, what else to say) ─────────────

def recorded(row):
    r = newest_record(row, "done")
    if r is None:
        raise Unreadable("never recorded")
    return r[2], ""


def series():
    rows = [r for t in texts(SERIES) for r in stability.parse_series(t.splitlines(True))]
    if not rows:
        raise Unreadable(f"{SERIES} has no rows")
    best = {}
    for r in rows:
        try:
            week = moment(r["week_of"])
        except ValueError:
            raise Unreadable(f"{SERIES} has a row without a week") from None
        # The same week on two branches: the finished row over the partial one.
        if week not in best or best[week]["partial"] == "yes":
            best[week] = r
    return best


def stability_row():
    week = max(series())
    return week + dt.timedelta(days=7), f"the last row is the week of {week:%Y-%m-%d}"


def file_split():
    """The last week in which the number of Rust files over the ceiling went down."""
    weeks = [(w, int(r["over_ceiling"])) for w, r in sorted(series().items()) if r["over_ceiling"].isdigit()]
    if not weeks:
        raise Unreadable(f"{SERIES} has no count of files over the ceiling")
    count = weeks[-1][1]
    if count == 0:
        return weeks[-1][0] + dt.timedelta(days=7), "no file is over the ceiling"
    fell = [b[0] for a, b in zip(weeks, weeks[1:]) if b[1] < a[1]]
    if not fell:
        raise Unreadable(f"{count} files are over the ceiling and the series never went down")
    return fell[-1] + dt.timedelta(days=7), (f"{count} files are over the ceiling; the count last went "
                                             f"down in the week of {fell[-1]:%Y-%m-%d}")


def suite_passes():
    """{Monday: {(rule, part)}}: the passes over a formal rule's tests, by the week they closed in.
    One rule, or one part of a large rule, is one pass."""
    weeks = {}
    for path, date, part in ((LEDGER, 4, None), (PARTS, 1, 2)):
        try:
            found = texts(path)
        except Unreadable:
            if path == PARTS:      # no large rule was taken in parts yet
                continue
            raise
        for line in (n for t in found for n in t.splitlines() if n and not n.startswith("#")):
            field = line.split("\t")
            try:
                day = moment(field[date]) if field[date] else None
            except (IndexError, ValueError):
                raise Unreadable(f"{path} has a line without its date") from None
            if day:
                weeks.setdefault(day - dt.timedelta(days=day.weekday()), set()).add(
                    (field[0], field[part] if part else ""))
    return weeks


def suite_overlap():
    """The end of the last week with enough passes.  What is left to do is said, and where no rule
    has grown since its pass, nothing is due."""
    import suite_curate as curate
    weeks = suite_passes()
    enough = [w for w, passes in weeks.items() if len(passes) >= curate.WEEK_PASSES]
    when = max([w + dt.timedelta(days=7) for w in enough] + [moment(FIRST_OVERLAP_WEEK)])
    if not os.path.isdir(os.path.join(curate.suite_dir(), "rules")):
        return when, "how much is left is not known: there is no language suite beside this checkout"
    grown = curate.grown(curate.read_ledger())
    if not grown:
        return dt.datetime.now(UTC), "no rule has more tests than at its last pass"
    inside, _ = curate.overlaps()
    n = sum(why is None for _, _, _, why in inside)
    return when, (f"{len(grown)} rules have more tests than at their last pass, and {n} test programs sit "
                  "mostly inside another one")


def performance_row():
    dates = []
    for ref in [f"origin/{r}" for r in REFS] + ["HEAD"]:
        for path in (git("ls-tree", "--name-only", ref, PORTAL) or "").split():
            m = re.search(r"^# date=(\S+)$", git("show", f"{ref}:{path}") or "", re.M)
            if m and not path.endswith("-builds.tsv"):
                try:
                    dates.append((moment(m[1]), path[len(PORTAL):-len(".tsv")]))
                except ValueError:
                    raise Unreadable(f"{path} has no readable date") from None
    if not dates:
        raise Unreadable(f"no result with a date in {PORTAL}")
    when, host = max(dates)
    return when, f"the newest is of the machine `{host}`"


def registry():
    spec = importlib.util.spec_from_file_location(
        "registry_heartbeat", os.path.join(HERE, "check-registry-heartbeat.py"))
    heartbeat = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(heartbeat)
    try:
        doc, when = heartbeat.oldest_signature()
    except heartbeat.Unread as e:
        raise Unreadable(str(e)) from None
    blocks = when + dt.timedelta(days=heartbeat.BLOCK_DAYS)
    return when, f"no pull request can merge from {blocks:%Y-%m-%d %H:%M} UTC until `{doc}` is signed again"


def read(path):
    return json.loads(digest.gh("api", path))


def by_itself(workflow, only=None):
    """The finished runs of a workflow on main that started on a clock or by hand, newest first."""
    for r in read(f"repos/{REPO}/actions/workflows/{workflow}/runs?branch=main&status=completed&per_page=100")["workflow_runs"]:
        if r["event"] in ("schedule", "workflow_dispatch") and (only is None or only(r)):
            yield r


def runs(workflow, only=None, parts=(), pick=lambda job: True):
    """The last green run of a weekly workflow on main; the red ones since then are said.  With `parts`
    the weekly nights count as well: those parts of the nightly run, as far as `pick` takes their jobs."""
    def ask():
        try:
            nights = night.runs_of(read, REPO, *parts, pick=pick, count=40) if parts else ()
            for r in heapq.merge(by_itself(workflow, only), nights, key=lambda r: r["created_at"], reverse=True):
                yield moment(r["created_at"]), r["event"], r["conclusion"], r["html_url"]
        except (RuntimeError, OSError, ValueError, KeyError, TypeError) as e:
            raise Unreadable(f"the runs of {workflow} cannot be read: {e}") from None

    red, dead, last = 0, 0, None
    for when, event, conclusion, url in ask():
        if conclusion == "success":
            if red + dead == 0:
                return when, ""
            raise Unreadable(f"{failed(red, dead)} ([the newest]({last})).  Last green on {when:%Y-%m-%d}")
        last = last or url
        if event == "schedule":
            dead += conclusion == "startup_failure"
            red += conclusion != "startup_failure"
        elif last == url:
            red += 1
    if last is None:
        raise Unreadable(f"{workflow} has no finished weekly run on main")
    raise Unreadable(f"{failed(red, dead)} ([the newest]({last})).  GitHub knows no green one")


def failed(red, dead):
    said = " and ".join(s for s in (f"{red} red" if red else "", f"{dead} not started" if dead else "") if s)
    return f"not green on the last {red + dead} weekly run{'s' if red + dead > 1 else ''}: {said}"


def contract_scope(run):
    """Whether a run by hand asked for the newest release of each API line: its jobs name versions."""
    return any(names_a_version(j) for j in read(f"repos/{REPO}/actions/runs/{run['id']}/jobs?per_page=100")["jobs"])


def names_a_version(job):
    return "@" in job["name"]


# ── the rows ──────────────────────────────────────────────────────────────────────────────

class Row:
    """`limit`: the days after which it is overdue.  `by_hand`: `done` records it.
    `may_accept`: it may stay red for a time, with a note that says why.
    `date_only`: its record is a date, and takes no commit or note."""

    def __init__(self, ident, title, limit, source, command, passes, doc, by_hand=False, may_accept=False,
                 date_only=False):
        self.id, self.title, self.limit, self.source = ident, title, limit, source
        self.command, self.passes, self.doc = command, passes, doc
        self.by_hand, self.may_accept, self.date_only = by_hand, may_accept, date_only


# The nightly run may start some hours late, so the limit of its weekly parts is a day over the week.
ROWS = [
    Row("registry-signature", "Re-sign the registry", 6, registry,
        "`scripts/registry-heartbeat.sh`, on the machine that holds the registry key",
        "both documents carry a signature of today", "PKG_REGISTRY_TRUST.md § The heartbeat"),
    Row("code-scan", "Weekly scan of the changed code", 7, lambda: recorded("code-scan"),
        "run it, then `scripts/weekly.py done code-scan`",
        "the scan of this week is recorded", "CI_BUDGET.md § The weekly work", by_hand=True, date_only=True),
    Row("fix-write-ups", "Write up the fixes people could install for over a week", 7,
        lambda: recorded("fix-write-ups"),
        "do it on the day of the scan, close the issues, then `scripts/weekly.py done fix-write-ups`",
        "the pass of this week is recorded", "CI_BUDGET.md § The weekly work", by_hand=True, date_only=True),
    Row("release-gate", "Release gate green on `main`", 8, lambda: runs("release-gate.yml", parts=night.GATE),
        "`make release-gate`, after the red jobs are repaired", "a green run on `main`, or a weekly night whose gate parts are green",
        "RELEASE.md § The nightlies", may_accept=True),
    Row("registry-contract", "Published packages since the contract boundary", 8,
        lambda: runs("registry-validation.yml", contract_scope, ("registry-validation.yml",), names_a_version),
        "`gh workflow run registry-validation.yml -f scope=contract`, after the red packages are repaired",
        "a green run on `main`", "COMPATIBILITY.md", may_accept=True),
    Row("codeql", "CodeQL over `main`", 8, lambda: runs("codeql.yml"),
        "`gh workflow run codeql.yml`", "a green run on `main`", "CI_BUDGET.md § What runs when — today", may_accept=True),
    Row("repro-build", "Reproducible build", 8, lambda: runs("repro-build.yml", parts=("repro-build.yml",)),
        "`gh workflow run repro-build.yml`", "a green run on `main`", "CI_BUDGET.md § What runs when — today", may_accept=True),
    Row("stability-read", "The weekly stability read", 7, stability_row,
        '`make stability-read ARGS="--record"`, then commit `index/stability_weekly.tsv`',
        "the week that ended last has its row", "STABILITY_METHOD.md § The weekly read"),
    Row("performance-row", "The performance row", 7, performance_row,
        '`make perf-check ARGS="--record"` on the machine whose lanes are judged, then commit the result',
        "a result of this week under `bench/portal/results/`", "STABILITY_METHOD.md § The weekly read"),
    Row("file-split", "Split one Rust file of more than 5000 lines", 14, file_split,
        '`make file-sizes ARGS="--pick 1 --ceiling 5000"` names it; the `split-file` skill splits it',
        "the weekly read counts fewer files over the ceiling, or none", "RELEASE.md § File split", may_accept=True),
    Row("suite-overlap", "Combine the tests of the rules that grew most", 8, suite_overlap,
        "`scripts/suite_curate.py week` picks the rules and names the programs that overlap; read them, combine "
        "them into more general ones, and close each with the `done` line it prints",
        "three rules, or parts of a large rule, were taken through a pass in the last full week, or none has grown",
        "TESTING.md § Curating the suite"),
]


def judge(row, now):
    """(is it up to date, the moment it was last done or None, what to say)."""
    try:
        when, said = row.source()
        if when > now + dt.timedelta(days=1):
            # A row that counts by the week is good to the end of that week; a later date is a mistake.
            if row.id not in ("stability-read", "file-split", "suite-overlap") or when > now + dt.timedelta(days=7):
                raise Unreadable(f"its date {when:%Y-%m-%d} lies in the future")
        if now - when < dt.timedelta(days=row.limit):
            return True, when, said
    except Unreadable as e:
        when, said = None, str(e)
    if row.may_accept:
        try:
            ok = newest_record(row.id, "accept")
        except Unreadable:
            ok = None
        if ok and dt.timedelta(days=-1) < now - ok[2] < dt.timedelta(days=row.limit):
            return True, when, f"accepted on {ok[2]:%Y-%m-%d}: {ok[4]}"
    return False, when, said


# ── the issue ─────────────────────────────────────────────────────────────────────────────

def since(row, when, now):
    if when is None:
        return "no date"
    due = when + dt.timedelta(days=row.limit)
    return f"its date is {when:%Y-%m-%d}, overdue since {due:%Y-%m-%d} ({(now - due).days} days)"


def render(late, now):
    lines = [f"{len(late)} of the {len(ROWS)} things that are due every week "
             f"{'is' if len(late) == 1 else 'are'} overdue.  Measured {now:%Y-%m-%d %H:%M} UTC.", ""]
    for row, when, said in late:
        lines += [f"### {row.title}", "",
                  f"- **State:** {'; '.join(s for s in (since(row, when, now) if when else '', said) if s)}",
                  f"- **To do:** {row.command}",
                  f"- **Done when:** {row.passes}",
                  f"- **Described in:** `doc/claude/{row.doc.replace(' § ', '` § ', 1)}{'' if ' § ' in row.doc else '`'}",
                  *([f"- **Or accept it for {row.limit} days:** `scripts/weekly.py accept {row.id} --note '…'`"]
                    if row.may_accept else []), ""]
    lines += ["This issue is rewritten every day from the data itself, and closes when nothing is overdue.",
              "A tick or a comment here changes nothing.  `scripts/weekly.py` shows every row.", "",
              f"<!-- weekly-overdue: {' '.join(r.id for r, _, _ in late)} -->"]
    return "\n".join(lines) + "\n"


def publish(late, now):
    """One issue while something is overdue, none otherwise.  A list of issues that cannot be
    read stops here: taken for an empty one it would open a second issue."""
    issues = sorted(json.loads(digest.gh("issue", "list", "-R", REPO, "--state", "open", "--label", LABEL,
                                         "--json", "number,body", "--limit", "50")), key=lambda i: i["number"])
    if not late:
        for i in issues:
            digest.gh("issue", "close", str(i["number"]), "-R", REPO, "--reason", "completed",
                      "--comment", "Everything that is due every week is up to date.")
        return "closed" if issues else "nothing to do"
    body = render(late, now)
    if not issues:
        digest.gh("label", "create", LABEL, "-R", REPO, "--force", "--color", "d93f0b",
                  "--description", "Auto-maintained: the one issue that names overdue weekly work")
        return "opened " + digest.gh("issue", "create", "-R", REPO, "--title", TITLE, "--label", LABEL,
                                     "--body-file", "-", input_text=body).strip()
    first, *rest = issues
    n = str(first["number"])
    digest.gh("issue", "edit", n, "-R", REPO, "--title", TITLE, "--body-file", "-", input_text=body)
    before = MARK.search(first["body"] or "")
    new = [r.title for r, _, _ in late if r.id not in (before[1].split() if before else [])]
    if new:
        digest.gh("issue", "comment", n, "-R", REPO, "--body", "Also overdue now: " + ", ".join(new) + ".")
    for i in rest:
        digest.gh("issue", "close", str(i["number"]), "-R", REPO, "--reason", "not planned",
                  "--comment", f"#{n} says the same.")
    return f"updated #{n}"


# ── the commands ──────────────────────────────────────────────────────────────────────────

def record(kind, ident, commit, note, now):
    row = next((r for r in ROWS if r.id == ident), None)
    if row is None:
        return f"no row {ident}; the rows: {', '.join(r.id for r in ROWS)}"
    if kind == "done" and not row.by_hand:
        return f"{ident} is measured, so it takes no tick.  To do: {row.command}"
    if kind == "accept" and not row.may_accept:
        return f"{ident} cannot be accepted: {row.passes}"
    if row.date_only:
        if commit or note:
            return "this row holds a date only: leave out the commit and the note"
        commit, note = "-", "recorded"
    elif not (note or "").strip():
        return "say with --note what was run and what it gave" if kind == "done" else "say with --note why"
    commit = commit or (git("rev-parse", "--short=10", "HEAD") or "-").strip()
    path = os.path.join(ROOT, DONE)
    old = HEAD
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            old = f.read()
    with open(path, "w", encoding="utf-8") as f:
        f.write(old + "\t".join((ident, kind, f"{now:%Y-%m-%d}", commit, " ".join(note.split()))) + "\n")
    print(f"recorded in {DONE}: commit and push it")
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", nargs="?", choices=("done", "accept", "issue"))
    ap.add_argument("row", nargs="?")
    ap.add_argument("--commit")
    ap.add_argument("--note")
    ap.add_argument("--publish", action="store_true")
    ap.add_argument("--fetch", action="store_true")
    ap.add_argument("--now", type=moment, default=dt.datetime.now(UTC))
    a = ap.parse_args()
    if a.command in ("done", "accept"):
        wrong = record(a.command, a.row, a.commit, a.note, a.now)
        if wrong:
            print(f"weekly: {wrong}", file=sys.stderr)
        return 2 if wrong else 0
    if a.fetch:
        fetch()
    state = [(r, *judge(r, a.now)) for r in ROWS]
    late = [(r, when, said) for r, ok, when, said in state if not ok]
    if a.command == "issue":
        if a.publish:
            print(publish(late, a.now))
        else:
            print(f"{TITLE}\n\n{render(late, a.now)}" if late else "nothing is overdue: no issue")
        return 0
    for r, ok, when, said in state:
        print(f"{'ok     ' if ok else 'OVERDUE'} {r.id:20} {f'{when:%Y-%m-%d}' if when else '-':10}  {said}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
