<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 211 — Every rewrite rule at its proper phase

## Status

**DONE 2026-11-29** on `tuxedo-pr2700-next`; [loft-lang/plans#211](https://github.com/loft-lang/plans/issues/211) is closed (`status:finished`).  Reference for the shipped rules, phase table, cross-call fact handle and twin registry lives in [`formal/rewrites.md`](../../formal/rewrites.md) (`(R-Phase)`, `## Applied by`, `OPEN: 0`), [`formal/facts.md`](../../formal/facts.md) (`(Fact-Engine)`, `(Fact-Twin)`, `(Fact-One)`, `OPEN: 0`), [`src/opt/facts.rs`](../../../../src/opt/facts.rs) and [`src/twins.rs`](../../../../src/twins.rs).  This file is a closure record only; companion records in this directory (`design.md`, `b1-weights.md`, `cw-plan.md`, `c4-view-plan.md`, `probes/`) preserve the pricing probes and intermediate designs.

| Arc / Deviation | Outcome |
|---|---|
| **Arc A (A0–A3)** | `scripts/rewrite_census.py` reads the C writer and the interpreter's generator (`#2400` / `369b941cfe`); `rule_tags.py phases --check` gates every rule entry (`137` entries: `111` counted, `26` exempt); `bench/portal/rule_phases.tsv` renders `formal/rewrites.md` `## Applied by`, checked by `scripts/check_doc_drift.sh`. |
| **Arc B (B1–B2)** | Interpreter-vs-C gap weighted per rule ([b1-weights.md](b1-weights.md), `interp_gap.py --writer c`) and priced with standalone probes (`probes/run.py`), giving a Move / Interp-clause / Stays / Defer verdict per rule. |
| **Arc C** | Work-removing rules moved to the IR or interpreter: `(R-SliceArg)` range (`src/slice_text.rs`), `(R-Wrapper)` (`src/wrapper_inline.rs`), `(R-PushFill)` fill (`src/opt/fill_loop.rs`), `(R-KeyedEntry)` (`src/opt/keyed_entry.rs`), `(R-ElemFirst)` (`src/opt/elem_first.rs`), `(R-LoopBuffer)` (`src/opt/loop_buffer.rs`), `(R-LoopRecord)` (`src/opt/loop_record.rs`), `(R-CompleteWrite)` ([cw-plan.md](cw-plan.md)), `(R-SliceInto)` (`src/slice_into.rs`), `(R-ValueRecord)` literal-exit view leaves (`src/value_record.rs`), plus interpreter clauses `(R-TextBorrow)` and `(R-RetAdopt)`. |
| **Arc C′ (`D-phase-1..5`)** | Every moved rule left in one place: `D-phase-1` (`opt::empty_slot`), `D-phase-2` (`opt::buffer_owner`), `D-phase-3` (`opt::keyed_entry::subscript_replacement`), `D-phase-4` (view-exit `elem_first` in IR, writers' clauses deleted in c4-view S3), and `D-phase-5` (`8f4484c339`: closed-build edge forms of `(R-ValueRecord)` kept in `c::FnWriter` by the 2026-11-06 ruling, stated in `(R-Phase)` / `(R-ValueRecord)`).  `formal/rewrites.md` at **OPEN: 0**. |
| **Arc D** | Existing rules widened on the shapes the benches hit (`#2473` / `cdd792e808`); rustc-only rules retired or audited in `@PLN225` (`bd5d63b1e3`). |
| **`D-fact-1..4`** | `D-fact-2` gave C `(R-RangedCall)` via `opt::ranged_call`; `D-fact-4` settled `(Fact-Oracle)` on suite/library/consumer falsification; `D-fact-1` (`f5579e6922`) moved all cross-call memos onto one owned `Facts` handle (`Cx::facts`, with `enter_fn`/`leave_fn` per-body frames); `D-fact-3` (`28a6a1e315`) unified C writer twin masks and `Data::variant_origin` into `src/twins.rs` (`TwinKey`, `Twins`, `c::spell_twin`), byte-identical (`635/635`) on bytecode and C.  `formal/facts.md` at **OPEN: 0**. |

## Arc C — moving them

### Arc C's moves

| Rule | Home | Measured interpreter effect |
|---|---|---|
| `(R-SliceArg)` range | `src/slice_text.rs` | `slice_arg` probe `−30.8 %` instructions |
| `(R-Wrapper)` | `src/wrapper_inline.rs` | `wrapper` probe `−48.0 %` instructions |
| `(R-PushFill)` fill | `src/opt/fill_loop.rs` | `push_fill` probe `−71.8 %` instructions |
| `(R-KeyedEntry)` | `src/opt/keyed_entry.rs` | `keyed_entry` probe `−86.7 %` instructions |
| `(R-ElemFirst)` | `src/opt/elem_first.rs` | `elem_first` probe `−28.7 %` instructions; view-exit clause added in c4-view S3 |
| `(R-LoopBuffer)` | `src/opt/loop_buffer.rs` | `loop_buffer` probe `−16.5 %` instructions |
| `(R-LoopRecord)` | `src/opt/loop_record.rs` | `loop_record` probe `−47.3 %` instructions |
| `(R-CompleteWrite)` | `src/opt/complete_write.rs` + `OpDatabaseNP` / `OpNewRecordNP` | complete-literal push loop `−4.5 %` instructions ([cw-plan.md](cw-plan.md)) |
| `(R-TextBorrow)` | `State` / `codegen.rs` (`mark_text_views`) | `text_borrow` probe `−18.2 %` instructions |
| `(R-SliceInto)` | `src/slice_into.rs` | `slice_into` probe `−26.8 %` instructions |
| `(R-RetAdopt)` | `State::retbuf_adopt` (`opt::ret_adopt`) | `drawing` `fronds` `−7.5 %` interpreted |
| `(R-ValueRecord)` view clause | `src/value_record.rs` (`Kind::View`) | 24 literal-exit view leaves in IR ([c4-view-plan.md](c4-view-plan.md) S1) |

## Arc C′ — harmonising the moves made

All five `(R-Phase)` one-place deviations (`D-phase-1..5`) are closed in [`formal/rewrites-history.md`](../../formal/rewrites-history.md).

### What arc C′ skips

By the 2026-11-06 owner ruling ([c4-view-plan.md](c4-view-plan.md) § S2), closed-build edge shapes of `(R-ValueRecord)` whose IR spelling would remove no interpreter work (narrow scalar fields, inline sub-records, returned views, forwarding or materialising exits) stay in `c::FnWriter::value_records`, stated explicitly in `(R-Phase)` and `(R-ValueRecord)` (`8f4484c339`).

## Verdicts

Every high-weight work-removing rule moved in Arc C above; representation rules holding values in C locals (`(R-Range)`, `(R-NonSentinelParam)`, `(R-Base)`, `(R-RecPtr)`, `(R-Header)` held clauses, `(R-Inputs)`, `(R-Push)`/`(R-PushFill)` window, `(R-Version)`, `(R-Transient)`, `(R-Apart)` 2/3, `(R-WorkPark)`) stay in the C writer by `(R-Phase)`; rustc-only rules retired with `@PLN225`.  Low-weight non-deviation follow-ups (`(R-FoldCompare)` `0.0`, `(R-HandOver)` rotate `0.1`, `(R-AppendTwin)` base `0.2`, `(R-Destination)` `0.5`, `(R-FlatCopy)` `1.1`) were left in place by weight.

## Documentation

- `doc/claude/formal/rewrites.md` — `(R-Phase)` points at generated `## Applied by`; moved and writer-fallback clauses stated; `OPEN: 0` (`369b941cfe`, `8f4484c339`).
- `doc/claude/formal/facts.md` — `Facts` handle and `Twins` registry documented; `OPEN: 0` (`f5579e6922`, `28a6a1e315`).
- `doc/claude/BOTH_BACKEND_SWITCHES.md`, `doc/claude/C_BACKEND.md`, `doc/claude/NATIVE_SWITCHES.md` — moved switches reclassified (`e86719f670`, `cdd792e808`, `bd5d63b1e3`).
- `doc/claude/INTERPRETER_PERFORMANCE.md` — interpreter IR/runtime clauses recorded (`e86719f670`, `bd5d63b1e3`).
- `bench/README.md` and `doc/claude/PROFILING.md` — `--writer c`, census phases and `rule_phases.tsv` (`369b941cfe`, `7ab6b9677a`).
- `doc/claude/CHANGELOG_TECHNICAL.md` — per-move entries and closure summary (`#2400`..`#2473`, this branch).
- `doc/claude/ROADMAP.md` and `doc/claude/STABILITY_ROADMAP.md` — `@PLN211` marked finished and removed from open plans (this branch).

## See also

- [`formal/rewrites.md`](../../formal/rewrites.md) `(R-Phase)`, `(R-Escape)`, `(R-ValueRecord)`.
- [`formal/facts.md`](../../formal/facts.md) `(Fact-Engine)`, `(Fact-Twin)`, `(Fact-One)`.
- [`../210-c-worst-to-2x/README.md`](../210-c-worst-to-2x/README.md).
- [`INTERPRETER_PERFORMANCE.md`](../../INTERPRETER_PERFORMANCE.md).
