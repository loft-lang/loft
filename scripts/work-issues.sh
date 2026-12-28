#!/usr/bin/env bash
# work-issues — the open issues that are actually PICK-UP work.
#
# "Work" is the residue after three exclusions, each of which means *no agent work
# is due right now*:
#
#   * `fixed-pending-merge` — the fix has landed on a branch; only the merge is left,
#     and the `Fixes #N` trailer closes it automatically (LABELS.md § Lifecycle).
#   * `status:planned`      — the fix path is a PLAN and progress is measured there;
#     no short-term fix will be taken, and the label names the plan.
#   * `next-release`        — postponed past a release freeze.  Never a defect (the
#     label guard refuses it beside `silent-wrong` or a `sev:`), and the release tag
#     strips it, so it cannot outlive one release unnoticed (LABELS.md § Lifecycle).
#     Counted on the last line, so a parked item is never invisible.
#
# Everything else is somebody's next task.  That is the whole point: it makes
# *"is there work?"* a query rather than a judgement, so the answer cannot be
# improved by closing or relabelling an issue — the two exits a board-shaped
# goal otherwise leaves open.  `next-release` is the one relabel that removes an
# issue, and it is bounded twice: it cannot carry a defect, and it expires at the tag.
#
# A REPORT, never a gate: exit 0 whether the list is empty or not.  `--count`
# prints just the number, for a goal or a prompt that wants the scalar.  Exit 2 is
# reserved for "could not ask" — a failed query must never read as an empty board.
#
# Usage:  scripts/work-issues.sh [--count] [--repo owner/name] [--label L]
#
#   --label L   restrict to issues carrying L (e.g. `bug`), repeatable
#
# The repository is loft-lang/loft unless --repo names another.  Every request is a plain one,
# `gh api repos/…`: an agent in the cloud reaches GitHub through a proxy that refuses GraphQL,
# which `gh issue` and `gh label` use.
set -u

repo="loft-lang/loft"; count_only=0; labels=()
while [ $# -gt 0 ]; do
    case "$1" in
        --count) count_only=1 ;;
        --repo) shift; repo="$1" ;;
        --label) shift; labels+=("$1") ;;
        -h|--help) sed -n '2,33p' "$0" | sed -E 's/^# ?//'; exit 0 ;;
        *) echo "work-issues: unknown argument $1" >&2; exit 2 ;;
    esac
    shift
done

# ⚠ Asking for the issues of a label that does not EXIST succeeds and returns an
# empty list, so a typo reads as a clear board — the likelier half of the false clean,
# since a label name is typed far more often than a repo name.  Check each one first.
if [ ${#labels[@]} -gt 0 ]; then
    known="$(gh api "repos/$repo/labels?per_page=100" --paginate --jq '.[].name' 2>&1)" || {
        echo "work-issues: cannot ask the tracker for its labels — $known" >&2; exit 2; }
    for l in "${labels[@]}"; do
        printf '%s\n' "$known" | grep -Fxq -- "$l" || {
            echo "work-issues: no such label '$l' — an unknown label would list nothing and read as a clear board" >&2
            exit 2; }
    done
fi

wanted="$(IFS=,; printf '%s' "${labels[*]-}")"
open_issues() {  # the open issues that carry every wanted label and $1, through the jq program $2
    local names="$wanted${1:+${wanted:+,}$1}"
    gh api "repos/$repo/issues" -X GET -f state=open -f per_page=100 ${names:+-f "labels=$names"} \
        --paginate --jq "$2" 2>&1
}

# One jq: drop pull requests and the four "no work due" labels, then put the severity first, so the
# list reads in the order it should be picked up in.  `in-progress` is a live claim
# (scripts/claim.py): another stream is fixing it, on this machine or another.
jq_prog='
  .[]
    | select(.pull_request | not)
    | select([.labels[].name] as $l
             | ($l | index("fixed-pending-merge")) == null
               and ($l | index("status:planned")) == null
               and ($l | index("next-release")) == null
               and ($l | index("in-progress")) == null)
    | ([.labels[].name] | map(select(startswith("sev:"))) | .[0] // "sev:zzz") as $sev
    | "\($sev)\t#\(.number)  \([.labels[].name] | map(select(startswith("sev:") or startswith("area:"))) | join(" "))  \(.title)"
'

# ⚠ A query that FAILED must not read as "no work".  An unreachable tracker, a bad
# `--repo`, or a label that does not exist would otherwise print the same reassuring
# "none" as a genuinely clear board — the false clean this repo treats as a defect in
# the instrument (GUARDS.md § How a guard reads green while the defect stands).  So
# the empty LIST is exit 0 and failing to ASK is exit 2.
if ! out="$(open_issues "" "$jq_prog")"; then
    echo "work-issues: cannot ask the tracker — $out" >&2
    exit 2
fi
# The answer comes in pages, so the severity orders it here.
out="$(printf '%s' "$out" | sort -s -t "$(printf '\t')" -k1,1 | cut -f2-)"

n=$(printf '%s' "$out" | grep -c . || true)

# The parked half, counted so a `next-release` item is never out of sight.
if ! parked="$(open_issues next-release '.[] | select(.pull_request | not) | .number')"; then
    echo "work-issues: cannot ask the tracker — $parked" >&2
    exit 2
fi
parked=$(printf '%s' "$parked" | grep -c . || true)
parked_line=""
[ "$parked" = 0 ] || parked_line="parked for the next release: $parked (label next-release — publishing the release returns them here)"

if [ "$count_only" = 1 ]; then echo "$n"; exit 0; fi

# A claimed issue is hidden above from everyone, its claimer included: a claim taken and set
# aside would never come back.  So this checkout's own claims with no fix pushed are listed
# apart, and the rest are counted (`scripts/claim.py mine`).
claimed="$(python3 "$(dirname "$0")/claim.py" --repo "$repo" mine 2>&1)" || {
    echo "work-issues: cannot ask the tracker for the claims — $claimed" >&2; exit 2; }

if [ "$n" = 0 ]; then
    if [ -n "$claimed" ]; then
        echo "work issues: none unclaimed."
        echo
        printf '%s\n' "$claimed"
    else
        echo "work issues: none — every open issue carries a fix, names its plan, or waits for the next release."
    fi
    [ -z "$parked_line" ] || echo "$parked_line"
    exit 0
fi

echo "work issues: $n (open, minus fixed-pending-merge, status:planned, next-release and in-progress)"
echo
printf '%s\n' "$out"
[ -z "$claimed" ] || { echo; printf '%s\n' "$claimed"; }
[ -z "$parked_line" ] || { echo; echo "$parked_line"; }
