# The seven things the wrapper tests wait on — a handoff to the port's builder

Plan 254 moves the Rust out of this repository, so each Rust test names a `.loft` equivalent
before it goes (R9).  The 26 files under `tests/` that only run `.loft` files were read test
by test: of their 66 tests 12 close as they stand and 31 wait on a feature of the test runner
or of the port.  This page is those 31, grouped by the feature, for whoever builds it.  Each
row's reading is in [test-ledger-closed.tsv](test-ledger-closed.tsv).

## What a wrapper does that the runner does not

A wrapper runs a `.loft` file as the runner would and then adds one thing: a switch, a second
run, a look at the output.  The `.loft` file is the equivalent only when the runner can do
that one thing from the file's own header.  Seven such things cover all 31 tests.

| # | The runner must be able to | Tests | Exists today |
|---|---|---|---|
| 1 | Run a file under switches or an environment its header names | 14 | `@ARMED`, read by `lib/loft_testkit/src/lil_test_ann.loft`; the switches it would set are mostly not read by the port |
| 2 | Fail a file that leaks a text buffer | 5 | No: the leak guard counts stores |
| 3 | Run one file several ways and want the same answers | 5 | No: a file is armed one way |
| 4 | Hold a program's output against an expected text | 3 | No companion for stdout; the three programs assert nothing |
| 5 | Want a run to FAIL when a cure is switched off | 2 | No: `@EXPECT_FAIL` tolerates a panic, it does not demand a report |
| 6 | Deny warnings for one file | 1 | `LOFT_DENY_WARNINGS` is read by the port; no header sets it |
| 7 | Run a file in a process of its own | 1 | Depends on the runner's loop |

## 1 — A run under switches the header names

The annotation is there; what it arms is not.  A search of `selfhost/src` and `lib/loft_*/src`
for each switch these tests set:

| Switch | In the port's loft source | In the C runtime (`src/c`) |
|---|---|---|
| `LOFT_STRICT_STORES` | one file, the C driver | yes |
| `LOFT_HEADROOM_VERIFY` | no | no |
| `LOFT_LINT_STRICT_INDEX`, `LOFT_NO_STRICT_INDEX_TEXT` | no | no |
| `LOFT_DENY_WARNINGS` | yes | — |

So on the port's interpreter a run armed with `LOFT_STRICT_STORES=1` is an ordinary run that
passes.  **The first thing to build is the report, not the annotation**: a strict run that
cannot report is a row closed on nothing.

| Tests | `.loft` file | The header it needs |
|---|---|---|
| `store_lifetime_1523.rs` strict ×2 | `tests/scripts/1523-a-displaced-free-asks-the-container-it-came-from.loft` | `@ARMED: LOFT_STRICT_STORES=1`; fail on `USE AFTER FREE` or `NEVER FREED` |
| `store_lifetime_1954.rs` strict ×2 | `tests/scripts/1954-a-sibling-rebind-keeps-the-pooled-buffer.loft` | the same |
| `store_lifetime_953.rs` strict | `tests/scripts/953-call-result-into-nested-vector.loft` | the same; its value asserts miss three cells the strict run catches |
| `nullable_first_bind_copy.rs` leak ×2 | `tests/scripts/1468-a-nullable-call-result-binds-without-an-ownerless-copy.loft` | the same, and the plain run kept: the switch also turns slot reuse off |
| `frame_headroom.rs` guard | `tests/scripts/a-frame-never-pushes-past-the-room-its-entry-made.loft` | `@ARMED: LOFT_HEADROOM_VERIFY=1`, and the verifier in the port |
| `env_variable_null.rs` ×2 | `tests/fixtures/1302-env-variable-answers-null-when-unset.loft` | one variable set, one set empty, one unset; the file is outside every swept directory |
| `strict_index_lint.rs` default-off ×2 | `doc/claude/plans/102-stability-contract/strict-index-corpus.loft` | warnings denied; the corpus is under `doc/`, where no runner looks |
| `strict_index_text_lint.rs` opt-out ×2 | `doc/claude/plans/110-len-size-semantics/strict-index-text-corpus.loft` | `LOFT_NO_STRICT_INDEX_TEXT=1` and warnings denied; cannot share a file with the default-on run |

The default-on text lint prints nothing on the port (a build of `tuxedo-merger` @ `61df71c2`),
where the Rust prints three warnings for that corpus; the opt-out rows pass there for that
reason alone.

## 2 — A leak guard that counts text buffers

The Rust tests run under `LOFT_TEXT_TIMELINE=1` and want `NO text leak` on stderr.  The port
has no such instrument, and the store leak guard does not see a text buffer.

| Test | `.loft` file |
|---|---|
| `early_text_return.rs` `an_early_text_return_orphans_no_buffer` | `tests/scripts/1338-an-early-text-return-is-delivered-through-the-caller-buffer.loft` |
| `text_buffer_ledger.rs` `every_text_buffer_a_frame_mints_is_released` | `tests/scripts/1357-every-text-buffer-a-frame-mints-is-released.loft` |
| … `a_text_block_whose_tail_is_its_own_local_releases_it` | `tests/scripts/a-text-block-whose-tail-is-its-own-local-releases-it.loft` |
| … `a_halted_frame_releases_the_texts_it_holds` | `tests/scripts/2121-a-halted-frame-releases-the-texts-it-holds.loft` |
| … `an_arrived_absence_keeps_a_tuples_text_frees` | `tests/scripts/an-arrived-absence-keeps-a-tuples-text-frees.loft` |

Made part of the runner's default guard, this needs no header and covers every other test too.

## 3 — One file, several runs, the same answers

| Tests | `.loft` file | The runs |
|---|---|---|
| `keyed_fast_paths.rs` ×4 | `tests/scripts/158-keyed-fast-paths.loft` | as built; with `LOFT_NO_FAST_ORDER=1 LOFT_NO_ONE_PROBE_INSERT=1 LOFT_NO_HALF_LOAD=1 LOFT_NO_TYPED_KEYED=1`; with `LOFT_KEYED_VERIFY=1` |
| `c_tail.rs` | `tests/c_tail/exits.loft` | native with the leak check; native with `LOFT_NO_C_TAIL=1` |

None of the four `LOFT_NO_*` keyed switches is in the port's loft source; `LOFT_KEYED_VERIFY`
is in the C runtime only.  The keyed file has no `main`: it runs under `--tests`.  The port
runs `tests/c_tail/exits.loft`; the directory is outside the swept ones.  The `c_tail` test also reads
a trace to show the rewrite fired; that half is an output test.

A header form that repeats `@ARMED`, one line a run, would say it.

## 4 — An expected output

Three programs only print; the Rust wrapper holds the text they must print.

| Test | `.loft` file | Beside the text |
|---|---|---|
| `quiet_log.rs` `a_quiet_message_skip_is_unobservable_on_every_backend` | `tests/scripts/a-log-message-without-effect-is-formatted-only-when-written.loft` | a `log.conf` (level warn), the log file's records, a second run with `LOFT_NO_QUIET_LOG=1`, the `--ship` tier |
| `stream_fusion.rs` `every_case_answers_the_staged_answer_on_every_backend` | `tests/scripts/a-vector-built-only-to-be-walked-once-is-not-built.loft` | a second run with `LOFT_NO_STREAM=1`, the `--ship` tier |
| `value_record_args.rs` `a_record_argument_is_read_after_the_arguments_that_write_it` | `tests/scripts/a-record-argument-is-read-after-the-arguments-that-write-it.loft` | the `--ship` tier, the only one where the defect showed |

The cheap way is asserts in the three programs, which needs no runner feature; a stdout
companion is the general one.  The `--ship` tier is its own question: the suite does not run
it, and two of these defects show nowhere else.

## 5 — A run that must fail

The control of a guard: with the cure switched off, the strict run must report.  Without it
nothing shows the strict run can fail.

| Test | `.loft` file | Switched off | Must report |
|---|---|---|---|
| `store_lifetime_1523.rs` `the_container_witness_is_load_bearing` | `tests/scripts/1523-…` | `LOFT_NO_DISPLACED_WITNESS`, `LOFT_NO_BUFFER_DETACH` | a strict-store report |
| `store_lifetime_953.rs` `without_the_guard_the_oracle_still_fires` | `tests/scripts/953-call-result-into-nested-vector.loft` | `LOFT_NO_RETBUF_CLAIM_GUARD` | the same |

None of the three switches is in the port's loft source or the C runtime.  This is what
`make falsify` does for a guard; a header form for it would let the runner keep the control
beside the test.

## 6 — Warnings denied for one file

`boolean_match_exhaustive.rs`: `tests/scripts/1343-a-boolean-match-with-both-arms-is-exhaustive.loft`
passes on the port, and the pass says nothing — the defect is a warning that must not come,
and the runner lets an unclaimed warning by.  `@ARMED: LOFT_DENY_WARNINGS=1` would do it if
the runner hands the switch to the front end.

## 7 — A process of its own

`self_append_in_a_fresh_process.rs`: `tests/scripts/1062-self-append-reallocation.loft`.  The
fault needs the allocator to move a block, which a heap warmed by earlier files hides.  If
the port's runner starts one process per file, this row closes as it stands.

## How these were found, and what they rest on

- Each test was read whole and its `.loft` file run once on a build of the port older than this
  tree.  The two things that build showed beside the tests — a refusal of the `c_tail` program
  and a text lint that stays silent — were run again on `tuxedo-merger` @ `61df71c2`: the
  refusal is gone, the lint is still silent.
- "Not in the port's source" is a search for the switch's name in `selfhost/src` and
  `lib/loft_*/src`, and in `src/c` for the runtime.  A switch read under another name is missed.
- No row was closed by showing the `.loft` file fails on the defect.  That is `make falsify`
  on a local checkout, and it is owed for the 12 closed rows as for these.

## What done looks like

A row of `test-ledger-closed.tsv` moves from `needs:` to `closed:` when the file carries the
header, the runner honours it on both of the port's halves (`lil_check.py` reads `agree` and
`pass`), and the run fails on a build with the defect.  Features 1 and 2 close 19 of the 31.
