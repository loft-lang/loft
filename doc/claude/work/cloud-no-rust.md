# The work of `cloud-no-rust`

How to work, offer and claim: [README.md](README.md).

The owner's rule behind this list: loft in loft is the whole of the Rust version, or better.  It drops nothing
by itself.  A feature goes only when it is unstable in the Rust version too, and then it leaves the Rust first.

Your offers up to #3396 are merged, and the cells you wrote under `cells/rules/` stand in the
language suite now; merge `tuxedo-merger` before you go on.  What you finish next needs a `Ready-to-merge:` line of its own.

| Order | Work | Done when |
|---|---|---|
| first of all | **The Windows and macOS reds of `main` in loft in loft** (the jobs `Test (windows-latest) [heavy]` and `Test (macos-latest) [heavy]` of its CI run for #3384): the next PR waits for them, and for little else.  Your branch holds the cures: **offer them now**, with a `Ready-to-merge:` line on a commit that has `tuxedo-merger` merged, and with what is finished beside them; what is not finished comes in the offer after it.  Below | they pass there: run only them with `windows-probe.yml` and `macos-probe.yml` |
| first | **The next offer**: what a killed run left and the limits of the caches, the write into an exposed value, and the tests of the last offer run on a port that holds its cures | it is offered with a `Ready-to-merge:` line |
| second | **`said_test.loft` in parts**: it takes more than 200 seconds on the Rust loft, so it passes the time limit of the port check (the compiled half is right, the Rust run beside it is stopped) and of `tests/selfhost.rs` | each part ends within 60 seconds on a GitHub runner, loses no case, and has its own line in `tests/selfhost.rs` instead of the one in `PORT_CHECK_FILES` |
| 1 | **The ledger**: verify each row of `src-ledger.tsv` and bring it to the state of today.  First the rows marked `leaves`, and what the Rust does without a row: [PORT_WORK Part 13, 12](../plans/254-rust-out/PORT_WORK.md#12-the-ledger-says-what-is-there-today) | as that part says |
| 2 | What the ledger shows as `made` in Parts 5 to 8 of [PORT_WORK](../plans/254-rust-out/PORT_WORK.md) | its rows are `covered` |

## The Windows and macOS reds

- `debug_test`: every test starts `D:\a\loft\loft\release\loft`; the `target` before `release` is lost where the
  test works out the path of the loft beside it.  You may change this test, though the debugger is the porter's.
- `governing_lock_test::test_a_lock_that_changes_is_followed`: "a newer one has come: wanted 0.10.0, not release 0.9.0".
- `sandbox_check_test::test_the_nearest_package_judges_a_program`: the package `own` reads as one without a
  `[sandbox]` policy.
- `source_name_test::test_a_file_has_one_name_by_whatever_path`: `lib/p/src/p.loft` keeps its whole path; the
  folder is a short name there (`RUNNER~1`), so the two spellings of one folder differ.
- macOS, `android_test`, eight tests: "NDK linker not found at .../prebuilt/darwin-...": the NDK that the test makes up
  has only the folder of a Linux host.
- macOS: `debug_channel_test`, `kept_file_test`, `governing_lock_test` and `esp_test`: read their lines in the job.

Cells that you cannot push to `loft-suite`: `doc/claude/plans/254-rust-out/cells/rules/<chapter>/<Rule>/`.

`tests/selfhost.rs` lists every file of `selfhost/tests/` now; a file you add needs its line there, or its place in
`PORT_CHECK_FILES`.

Leave alone: the other lines of the lists in `tests/selfhost.rs`, the debugger and the profiler (`tuxedo-porter`).
