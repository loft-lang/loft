<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# `2027-01` — release state (opened 2027-01-01)

> The record of ONE release cycle.  The process every cycle follows is
> [RELEASE.md](../../RELEASE.md); the index of cycles is [releases/README.md](../README.md).

`2026.12.0` shipped on 2026-12-03.  This cycle ships `2027.1.0`, the first release under
[the five criteria](../../RELEASE.md#what-a-release-must-hold).  The work on
[the list before the Rust can go](../../plans/254-rust-out/README.md#the-list-before-the-rust-can-go) goes on beside it and is not
held up by it.

## The five criteria now

| # | State on 2027-01-01 | What ends it |
|---|---|---|
| 1. Nothing got worse | Six open regressions at the start: #3651, #3687, #3712, #3734, #3736 and #3777 (cured on the line: #3651, #3687, #3712, #3734, and #3736 but for one form).  Found since: #3797, which 2026.12.0 answers right interpreted only.  Before the start: those of #3441, #3710, #3749, #3756, #3757, #3775, #3779 and #3787 are cured on the line.  Beside the last release: 4562 programs on `86b46abbe3`, none changed but two on purpose | The six cured; the examples of the open issues were run on `2026.12.0`: 87 of 104 have the same fault there, 8 are refused there |
| 2. Every check is green | The nightly on `main` has red jobs, and `integration-ready` too; each has a holder | The release gate on the candidate |
| 3. An old bug in the three cases | The cures are on the line, both halves | They are in the release |
| 4. The known bugs are told | Not begun | The release text, last |
| 5. The list is fixed at the start | Started on 2027-01-02 at `269683071f`, the merge of pull request #3792 | The list is fixed: see § The list |

## The list

Fixed at the start.  The release waits for these and for nothing else:

- the six regressions above.  The last form of #3736 (a captured struct that is written and replaced, and its closure built, each on
  some passes of a loop only) is refused at compile time, once a count shows that no test, library or game uses it;
- a red step of the release gate, and a row of the checklist that finds something wrong.

A regression that is found later joins the list only when it is a bug of criterion 3 or makes a step of the gate red.  Any other is
told in the release text and goes first in the next release; its cure comes along when it is on the line in time.  So #3797,
found after the start, holds nothing back.  #3801 is a fault of 2026.12.0 that a new test form of #3736 shows, which makes the
lifetime scan red: when its cure is not on the line once the rest is green, that form leaves the cell and goes with the issue.  #3793, which came with the pull request and was
cured in it, never reached a release.

## The order

1. The next pull request: what is cured on the line, from a green `integration-ready`.
2. The start.  From there only cures of a regression, of criterion 3 or of a red step join.
3. The rows that are read, side by side, since none waits for a cure: below.
4. The release-day branch: version, changelog, reference PDF, release text.  Then the release gate, once and to its end.
5. The one pull request of release day, the tag, and the checks after publishing.

## Who has which row

| Row of the checklist | By |
|---|---|
| #3777 (from the two halves on `laptop-superinstructions`) | `tester` |
| #3797, in one set with #3349 | `cloud-no-rust` |
| The last form of #3736 | `fixer` |
| The reds of the nightly | `tester` |
| `A-reference-review`: all 40 chapters read; `A-skills-review`: 12 skills read, those whose sources move again are read once more at the candidate | the merger |
| `A-thirdparty`, `A-docs-lint`, `A-deviations`, `M-file-split`, the reports, the release text, the gate, the tag | the merger |
