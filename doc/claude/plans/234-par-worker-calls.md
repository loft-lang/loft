<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# 234 — `par` worker calls obey `(C-Det)`: argument typing, taint-aware write checks, and typed context arguments

[loft-lang/plans#234](https://github.com/loft-lang/plans/issues/234) · spun out of [@PLN231](231-against-rust/README.md) (R6b / R1)

## Status

Open — design complete, ready for Phase P1.  Spun out of [@PLN231](231-against-rust/README.md)
after probing `for a in src par(b = worker(a, extra…), N)` across `--interpret` and `--native-c`
exposed five defects sharing one root cause: `par` hand-rolls its own argument parser, untyped
8-byte `&[u64]` interpreter stack ABI, and context-insensitive callee write walk instead of
following `@FR-C-Det` and `@FR-C-Shared` ([formal/concurrency.md](../formal/concurrency.md)).

## Goal

Make `for a in src par(b = worker(a, extra…), N)` type-check, write-check, and pass read-only
context arguments (`struct`, collections, `text`, `tuple`, scalars, and pure non-capturing `fn`
references) identically to the sequential `for a in src { b := worker(a, extra…); body }` on
both backends and the self-hosted compiler.

## Effort + design

- **Effort:** M (split into five `XS`–`S` independently validated steps)
- **Design:** ✓ (detailed)

## The one invariant

Under `@FR-C-Det` and `@FR-C-Shared` ([formal/concurrency.md](../formal/concurrency.md)), a `par`
worker shares its starter's stores **read-only** and owns any store it allocates itself:

1. **Call-site typing:** every visible worker parameter (`0..n`) is checked and converted with
   the same `can_convert` + `convert` rules as an ordinary call, except `&T` (`Type::RefVar`) and
   parent-mutating closures are refused (`@C93`).
2. **Taint-aware write checking (`@C93`):** a write inside the worker or any transitive callee is
   forbidden iff its root place aliases a **worker parameter** (tracked per call site as a
   parameter-taint bitmask); mutating a store allocated inside the worker is legal at any call
   depth.
3. **Single-home parameter layout (`src/par_facts.rs`):** how every visible worker parameter
   (`0` and `1..n`) crosses onto a worker frame (`Ref`, `Text`, `Primitive`, `Wide`) is derived
   once from the worker's `Definition` in `par_facts.rs`, and read by bytecode codegen, the
   interpreter queue dispatchers, the selfhost run image, and C codegen.

## Current defects this closes

| # | Defect | Repro shape | `--interpret` today | `--native-c` today | Root site |
|---|---|---|---|---|---|
| 1 | Extra args `1..n` are never type-checked or converted | `par(r = w_int(x, true), 2)` | Silently evaluates `true` as `1` | C codegen error (`Cond` vs `integer`) | `src/parser/builtins.rs:221-229, 459-473` |
| 2 | `is_heap_ref` misses `&T`, `tuple`, and `fn(…)` | `w_amp(x, k: &integer)` · `w_tup(x, (10, 20))` · `w_fn(x, dbl)` | Thread panic (`&integer`) · **silent `0`** (`tuple`) · **SIGSEGV** (`fn`) | `cc` compile error (`&integer`) · `130` sequential (`tuple`) · C refusal (`fn`) | `src/parser/builtins.rs:358-371`, `src/parallel_natives.rs:230` |
| 3 | `par_writes` ignores argument provenance across helper calls | `b = Boxed { n: x }; b.set_n(10)` inside worker | False compile error: *"writes captured `self`"* | Same false compile error | `src/scopes/par_writes.rs:317-324` |
| 4 | Read-only `struct` / collection / `text` extras refused with pre-`@PLN226` reason | `par(r = mul(x, cfg), 2)` with `cfg: Cfg` | Refused (*"isolated store clone"*); ABI hardcoded to `&[u64]` | Refused in parser (`src/c/body/par.rs:223` already supports `CType::Ref`!) | `src/parser/builtins.rs:459-473`, `src/state/mod.rs:9686-10140` |
| 5 | Duplicate unwired purity analyser (733 lines) | `is_par_safe` (`#[allow(dead_code)]`) | Dead code; allows `Io`/`HostIo`/`Prng` anyway | Dead code | `src/scopes/par_safety.rs:1-733` |

## Composition matrix — Stage A

Build as `/tmp` probes first and graduate to `loft-suite/rules/concurrency/C-Det/` as each step
lands:

1. **Extra-parameter type (`param 1..n`):** `integer`/`float` (8B) · `single`/`character`/`i32`
   (4B) · `boolean`/`u8`/value `enum` (1B) · widening conversion (`u8` arg → `integer` param) ·
   `text` · `struct` · `vector<T>` · `hash` / `sorted` · struct-`enum` · `tuple` (`(integer,
   integer)`, `(integer, text)`) · non-capturing `fn(integer) -> integer` · nullable `τ?` of each.
2. **Arity & width mix:** 1 extra · 2 mixed-width extras (`(boolean, struct)`, `(text, tuple)`).
3. **Argument provenance:** caller local · field/element expression (`st.cfg`) · temporary
   expression (`Cfg { m: 10 }`, `"p_" + s`).
4. **Worker body & return interaction:**
   - scalar / `text` / freshly allocated `struct` return;
   - pass-through `struct` return borrowing an extra arg (`fn pick(i: integer, pool: vector<Item>) -> Item { pool[i] }`, verifying `par_result_borrows` + `adopted == 0`);
   - worker mutating its **own** local `struct` / `vector` directly and via a helper method;
   - empty discard body (`par(_ = w(x, cfg), 2) {}`).
5. **Negative refusal guards (`@EXPECT_ERROR`):**
   - wrong extra type (`w_int(x, true)`, `w_int(x, "hi")`);
   - `&T` parameter at slot 0 or slot `1..n` (`@C93`);
   - direct or transitive helper mutation of param 0 or extra param `1..n` (`cfg.set_n(1)`,
     `v_view = cfg.inner; v_view.k = 1`);
   - capturing `fn` extra argument (`|y| { ... }`, where `CallRef` hides capture writes).
6. **Thread counts & backends:** `N = 1`, `N = 4`, empty input `[]`, on `--interpret`,
   `--native-c` (`LOFT_STORES=warn`), and `selfhost`.

## Sub-arcs — small safe steps

| Step | Size | Scope | Verify (what goes RED if wrong) | Status |
|---|---|---|---|---|
| **P1** — Call-site typing & safe scalar gate | `XS` | Type-check/`convert` extra args `1..n`, refuse `&T`, tighten pre-P3 gate to 8B scalars in Rust + selfhost | Negative guards for `w_int(x, true)`, `w_amp(x, k)`, `w_tup`, `w_fn` fail cleanly at compile time on both backends (no panic/SIGSEGV/silent `0`); `elab_gate.py` 0 differs; existing `par` suite green | Open |
| **P2** — Taint-aware `par_writes` + delete `par_safety.rs` | `S` | Parameter-taint bitmask across `Call` in `par_writes.rs`; remove 733-line dead `par_safety.rs` | Existing `@C93` parent-write refusal guards stay red-on-mutation; new worker-local helper-mutation guard (`b = Boxed{…}; b.set_n(…)`) passes on both backends | Open |
| **P3** — Single-home `WorkerArg` extras ABI (behaviour-preserving) | `S` | `par_facts::worker_extra_kinds`; collapse 7 `execute_at_*` helpers onto `&[WorkerArg]`; stack pop via worker `def` in Rust + selfhost VM | Full existing `par` suite + multi-extra scalar probes pass unchanged on `--interpret`, `--native-c`, and `cargo test --test selfhost` with `LOFT_STORES=warn` and exact `CallFrame.args_size` | Open |
| **P4** — Lift read-only heap, `text`, `tuple`, and pure `fn` extras | `S` | Enable non-scalar extras in `builtins.rs` + `el_par.loft`; add `CType::Text`/`CType::Fn` threading & tuple `by_ptr` in `c/body/par.rs` + `cgen_par.loft` | Full Stage A matrix green on `--interpret`, `--native-c` (threaded `loft_par_run` verified via `--native-emit`), `elab_gate.py`, and `selfhost` | Open |
| **P5** — Suite graduation, docs & closure | `XS` | Graduate `C-Det` cells to `loft-suite`; update `VS_RUST.md`, `00-vs-rust.html` § 14, `19-threading.loft`, `CHANGELOG.md`; close `@PLN234` | `make suite`, `wrap::comparisons`, `rule_tags.py fences`, `doc_hygiene`, and `find_problems.sh --changed` green | Open |

## Concrete design & code references per step

### Step P1 — Call-site argument typing and safe non-scalar gate (`XS`)

- **Rust parser — [`src/parser/builtins.rs`](../../../src/parser/builtins.rs) (`parse_parallel_worker_fn`, lines 221–229 & 357–474):**
  - Refuse `Type::RefVar(_)` (`&T`) on **every** visible parameter (`real_params[0..n]`) with a
    `@C93` diagnostic (*"a par worker cannot take a `&` write-back parameter"*).
  - Loop over `(j, &attr_idx)` in `real_params.iter().skip(1).enumerate()` paired with
    `extra_vals[j]` / `extra_types[j]`: check `elem_or_arg.is_equal(&param_tp) ||
    self.can_convert(&extra_types[j], &param_tp)` and apply `self.convert(&mut extra_vals[j],
    &extra_types[j], &param_tp)` (matching `src/parser/call_args.rs`), emitting the standard
    argument type mismatch diagnostic when conversion fails.
  - Until P4 lands, replace `is_heap_ref` (`builtins.rs:358-371`) with an explicit whitelist of
    8-byte-stepped scalar types (`Integer | Float | Single | Boolean | Character | Enum(_, false,
    _)` on `.base()` per `@FR-N-Shape`), so `Tuple` and `Function` are cleanly refused instead of
    corrupting the stack.
- **Selfhost elaborator — [`selfhost/src/el_par.loft`](../../../selfhost/src/el_par.loft) (lines 79–101):**
  - Mirror the arity check, `&T` refusal, per-extra `can_convert`/coercion, and temporary scalar
    gate so `selfhost/front/elab_gate.py` stays at 0 differs.

### Step P2 — Taint-aware `@C93` write check and `par_safety.rs` removal (`S`)

- **Taint propagation — [`src/scopes/par_writes.rs`](../../../src/scopes/par_writes.rs) (lines 55–327):**
  - Change `walk_deep_parent_write` and `call_deep_parent_write` to carry `tainted_params: u64`
    (bit `i` = attribute `i` of `current_fn` aliases starter state) and `visited: &mut
    HashSet<(u32, u64)>`:
    - At root `worker_d_nr`, taint all non-hidden parameters (`0..n`).
    - Update `captured_param_viewed_by(def, root, tainted_params)` (`par_writes.rs:251-268`) so
      an `OpSet*` or `Impure(ParentWrite)` call is flagged **only** when `root`'s dependency chain
      reaches an argument `v` whose parameter index bit is set in `tainted_params`.
    - At a user call `Value::Call(callee, args)` (`par_writes.rs:308-325`), compute
      `callee_taint`: bit `k` is set iff `args[k]`'s root variable (`accessor_root_var` or
      `expr_dep_vars`) views a tainted parameter of `current_fn`.  Recurse into `callee` with
      `callee_taint` (when `callee_taint == 0`, no parameter of `callee` aliases starter state, so
      `b = Boxed { n: x }; b.set_n(10)` passes!).
    - At `Value::CallRef(target, args)` (`par_writes.rs:114-120`), refuse if `target` can hold a
      closure record or if any `args[k]` traces to `tainted_params` (since the runtime target's
      body is unknown).
- **Dead-code removal — [`src/scopes/par_safety.rs`](../../../src/scopes/par_safety.rs) & [`src/scopes.rs`](../../../src/scopes.rs) (line 66):**
  - Delete `src/scopes/par_safety.rs` (733 lines, `#[allow(dead_code)]`, uncalled outside its own
    unit tests); `@FR-C-Impure` leaves I/O purity as an unchecked user contract, and `@C93`
    parent-store safety lives solely in `par_writes.rs`.

### Step P3 — Unify interpreter `extra_args` onto `WorkerArg` (behaviour-preserving, `S`)

- **Single layout home — [`src/par_facts.rs`](../../../src/par_facts.rs) (lines 20–134):**
  - Extract `input_kind_for_type(tp: &Type) -> InputKind` from `input_kind_for_first_arg` (peeling
    `.base()` per `@FR-N-Shape`), and add `worker_extra_kinds(def: &Definition) -> Vec<InputKind>`
    plus `tuple_arg_types(def: &Definition, attr_idx: usize)` for all visible attributes after
    slot 0.
- **Stack pop protocol — [`src/state/codegen.rs`](../../../src/state/codegen.rs) (lines 4743–4757, 5018–5034) & [`src/parallel_natives.rs`](../../../src/parallel_natives.rs) (lines 81–95, 226–239, 470–480):**
  - Why `&[u64]` existed: `pf_args` pushed `[input, esz, rsz, threads, fn_d_nr, extra_0, …,
    extra_{k-1}, n_extra]`, burying `fn_d_nr` *below* `extras` so `parallel_queue_dispatch` had to
    pop `extras` before knowing `def`!
  - Fix: in `codegen.rs` (`generate_call` for `n_parallel_*`), subtract each extra's true stepped
    stack size `stack.step(size(&extra_tp, &Context::Argument))` instead of hardcoded `8`, and push
    `fn_d_nr` (read from `parameters[4]`) in the trailing `i64` slot when `n_extra > 0` (or push
    `(fn_d_nr << 16) | n_extra` uniformly).  `parallel_queue_dispatch` and `n_parallel_discard`
    then look up `par_facts::worker_extra_kinds(data.def(fn_d_nr))` **first** and pop each extra
    in reverse at its exact stack representation into a `SharedWorkerExtra` (`Primitive`, `Ref`,
    `Text(Arc<str>)`, `Wide`), materializing `&[WorkerArg]` per worker thread.
- **Collapse worker entry points — [`src/state/mod.rs`](../../../src/state/mod.rs) (lines 9656–10160) & [`src/parallel.rs`](../../../src/parallel.rs) (lines 326–1260):**
  - Route `execute_at_raw_worker_arg`, `execute_at_raw_to`, `execute_at_ref`, and
    `execute_at_text` through one shared frame-setup helper taking `arg: WorkerArg` and `extras:
    &[WorkerArg]`, computing `args_size = worker_arg_size(&arg) + extras.iter().map(|e|
    worker_arg_size(e)).sum::<u16>()` and pushing every extra via `self.push_worker_arg(*extra)`
    (`state/mod.rs:10020`).  Delete the redundant `execute_at_raw`, `execute_at_raw_primitive_input`,
    `execute_at_raw_primitive_input_wide`, and `execute_at_raw_text_input` duplicates.
- **Selfhost bytecode & VM parity — [`src/ir_store.rs`](../../../src/ir_store.rs) (line 1856), [`selfhost/src/ir.loft`](../../../selfhost/src/ir.loft) (line 548), [`selfhost/src/bgen.loft`](../../../selfhost/src/bgen.loft) (lines 1220–1227, 1309), [`selfhost/src/natives.loft`](../../../selfhost/src/natives.loft) (lines 895–925):**
  - Add `extras: vector<integer>` (the `worker_input_code` per extra param) to `RunWorker`
    (mirrored in `src/ir_schema.rs` + `ir_store.rs`), account exact `pushed(extra_tp)` bytes in
    `bgen.loft:1309`, and pop/push typed extras in `natives.loft::par_start` / `par_call`.

### Step P4 — Lift non-scalar read-only context arguments (`S`)

- **Parser & selfhost elaborator — [`src/parser/builtins.rs`](../../../src/parser/builtins.rs) (lines 459–473), [`src/parser/collections.rs`](../../../src/parser/collections.rs) (lines 5936–5966, 6299), [`selfhost/src/el_par.loft`](../../../selfhost/src/el_par.loft):**
  - Lift the P1 8B-scalar gate to admit `Reference`, `Vector`, `Hash`, `Sorted`, `Index`, `Radix`,
    `Trie`, `Enum(_, true, _)`, `Text`, `Tuple` (≤ 64B), and non-capturing `Function` arguments
    (refusing a `Function` argument that captures enclosing variables at the call site).
  - Keep `par_result_borrows` (`collections.rs:5936`, `el_par.loft:108`) mapping return dependency
    `d > 0` onto `extra_args[d - 1]`'s root variable; when `extra_args[d - 1]` is a temporary
    expression (`Cfg { … }`) whose result the loop body reads, keep its temp var live across the
    `par` block.
  - Allow `n_parallel_discard` (`collections.rs:6299`, `el_par.loft:127`) with non-empty `extras`
    (its runtime and C emitter already accept trailing extras).
- **C backend & selfhost C emitter — [`src/c/body/par.rs`](../../../src/c/body/par.rs) (lines 214–225, 378–382, 586–592) & [`selfhost/src/cgen_par.loft`](../../../selfhost/src/cgen_par.loft) (lines 234–360):**
  - Add `CType::Text` and `CType::Fn` to `par_threaded`'s `shapes` whitelist (`par.rs:215`) so
    `text` and non-capturing `fn` context arguments run on `loft_par_run` worker threads.
  - In `worker_call` (`par.rs:586-592`, `cgen_par.loft`), pass `&{extra}` when `by_ptr.contains(&i)`
    (`Cx::vr_ptr_params` for tuple parameters passed by pointer), matching slot 0 (`par.rs:574`).

### Step P5 — Suite graduation, documentation & closure (`XS`)

- Graduate the Stage A matrix into `loft-suite/rules/concurrency/C-Det/` with `@falsified-at`
  receipts, update all docs listed below, and close `@PLN234`.

## Documentation

- [ ] [`doc/claude/formal/concurrency.md`](../formal/concurrency.md) — add conformance bullets under `(C-Det)` / `(C-Shared)` for typed read-only context arguments and taint-aware helper calls.
- [ ] [`doc/claude/VS_RUST.md`](../VS_RUST.md) — update rows 1 and 6 (`par` workers share starter stores read-only and accept read-only struct/collection/text/tuple context arguments).
- [ ] [`doc/00-vs-rust.html`](../../00-vs-rust.html) & `tests/comparisons/parallel.loft` — update § 14 Downside to reflect `@FR-C-Shared` and typed context arguments.
- [ ] [`doc/claude/LOFT.md`](../LOFT.md) & `tests/docs/19-threading.loft` — add a worked example passing a read-only `struct` context argument to a `par` worker; regenerate `doc/` with `gendoc`.
- [ ] [`doc/claude/THREADING.md`](../THREADING.md) — replace any remaining "scalar-only extra arguments / isolated clone" prose with the `par_facts` `WorkerArg` contract and taint-aware `par_writes` rule.
- [ ] `.claude/skills/loft-write/SKILL.md` — note that `par(b = f(x, ctx), N)` accepts read-only struct/collection/text context arguments (still a named function, no `&T` write-back).
- [ ] `CHANGELOG.md` — record bug fixes (extra-arg type checking, `&T`/`tuple`/`fn` crash/corruption fixes, worker-local helper mutation fix) and lifted `par` context arguments.

## See also

- [`doc/claude/formal/concurrency.md`](../formal/concurrency.md) (`@FR-C-Par`, `@FR-C-Det`, `@FR-C-Shared`, `@FR-C-Impure`)
- [`doc/claude/THREADING.md`](../THREADING.md) · [`doc/claude/plans/231-against-rust/README.md`](231-against-rust/README.md) (R6b, R1)
- `@PLN226` (shared starter stores without thread-locals) · `@C93` ([`DESIGN_DECISIONS_PLATFORM.md`](../DESIGN_DECISIONS_PLATFORM.md))
