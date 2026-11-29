<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 234 — `par` worker calls obey `(C-Det)`: argument typing, taint-aware write checks, and typed context arguments

[loft-lang/plans#234](https://github.com/loft-lang/plans/issues/234) · spun out of [@PLN231](231-against-rust/README.md) (R6b / R1)

> **Status — DONE 2026-11-28.**
> Reference for the post-plan contract lives in [`doc/claude/formal/concurrency.md`](../formal/concurrency.md) (`@FR-C-Det`, `@FR-C-Shared`) and [`doc/claude/THREADING.md`](../THREADING.md).  This file is a closure record only.

## Outcome summary

| Step | Outcome | Key sites |
|---|---|---|
| **P1** — Call-site argument typing & `&T` refusal | **Shipped** (`02c256d90`) | `src/parser/builtins.rs`, `selfhost/src/el_par.loft` |
| **P2** — Taint-aware `par_writes` + dead `par_safety.rs` cleanup | **Shipped** (`02c256d90`) | `src/scopes/par_writes.rs`, `src/scopes/par_safety.rs` (~675 dead lines removed; `sub_rule_is_pure` kept) |
| **P3** — Single-home `WorkerExtra` interpreter ABI | **Shipped** (`b03fc69be`) | `src/par_facts.rs`, `src/state/mod.rs`, `src/state/codegen.rs`, `src/parallel_natives.rs`, `src/parallel.rs`, `selfhost/src/bgen.loft`, `selfhost/src/natives.loft` |
| **P4** — Lift read-only heap, `text`, `tuple`, and pure `fn` extras | **Shipped** (`1e320b7cb`) | `src/parser/builtins.rs`, `src/parser/collections.rs`, `src/c/body/par.rs`, `selfhost/src/el_par.loft`, `selfhost/src/cgen_par.loft`, `selfhost/src/natives.loft` |
| **P5** — Suite graduation, documentation & closure | **Shipped** (`loft-suite` `9ae92af`) | `loft-suite/rules/concurrency/C-Det/a-par-worker-reads-typed-context-arguments.loft`, `a-par-worker-refuses-wrong-or-mutating-context-arguments.loft` |

## Defects closed

| # | Defect | Resolution |
|---|---|---|
| 1 | Extra args `1..n` were never type-checked or converted (`w_int(x, true)` silently evaluated `true` as `1` on `--interpret`) | `parse_parallel_worker_fn` and `el_par.loft` check `is_equal` / `convert` per extra parameter |
| 2 | `&T`, `tuple`, and `fn` worker parameters crashed or miscomputed through the 8B `u64` stack ABI | `&T` refused at compile time on every slot; `tuple` (≤ 64B) and non-capturing `fn` widened and passed at exact width |
| 3 | `par_writes` rejected worker-local mutating helper calls (`b = Boxed {…}; b.set_n(10)`) | Parameter-taint bitmask `tainted_attrs: u64` propagated across user calls and `CallRef` |
| 4 | Read-only `struct` / collection / `text` / `tuple` / pure `fn` extras refused with pre-`@PLN226` message; `execute_at_ref` pushed `hidden_dests` before `extra_args` | `par_facts::worker_extra_kinds` + `WorkerExtra` ABI in interpreter/selfhost, `passed` shapes + `&` tuple ptrs in C `loft_parctx`, `hidden_dests` pushed after `extra_args`, temporary `DbRef` extras kept live across `par` block |
| 5 | 675 lines of unwired dead `is_par_safe` fixpoint in `src/scopes/par_safety.rs` | Removed (`@FR-C-Impure` leaves I/O purity as an unchecked user contract; `@C93` lives in `par_writes.rs`) |

## Documentation

- [x] [`doc/claude/formal/concurrency.md`](../formal/concurrency.md) — conformance bullet for typed read-only context arguments and taint-aware helper writes.
- [x] [`doc/claude/VS_RUST.md`](../VS_RUST.md) — rows 1 and 6 updated for `@FR-C-Shared` and typed context arguments.
- [x] [`doc/00-vs-rust.html`](../../00-vs-rust.html) & `tests/comparisons/parallel.loft` — § 14 updated and backed by `test_par_worker_reads_struct_context_argument`.
- [x] `tests/docs/19-threading.loft` & [`doc/claude/STDLIB_RUNTIME.md`](../STDLIB_RUNTIME.md) — worked `ScoreRule` struct context example added and HTML docs regenerated.
- [x] [`doc/claude/THREADING.md`](../THREADING.md) — `WorkerExtra` + taint-aware `par_writes` contract documented.
- [x] `.claude/skills/loft-write/SKILL.md` & `CHANGELOG.md` — `par` context-argument rules and release notes recorded.

## See also

- [`doc/claude/formal/concurrency.md`](../formal/concurrency.md) (`@FR-C-Par`, `@FR-C-Det`, `@FR-C-Shared`, `@FR-C-Impure`)
- [`doc/claude/THREADING.md`](../THREADING.md) · [`doc/claude/plans/231-against-rust/README.md`](231-against-rust/README.md) (R6b, R1)
- `@PLN226` (shared starter stores without thread-locals) · `@C93` ([`DESIGN_DECISIONS_PLATFORM.md`](../DESIGN_DECISIONS_PLATFORM.md))
