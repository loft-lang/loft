<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# The bytecode runner as a port of the Rust interpreter

The loft bytecode runner runs the Rust compiler's bytecode from a run image on a single
stack, built the way the Rust interpreter is built: an operator table GENERATED from
templates beside each operator's declaration, over a hand-written `State`.  This page says
what the port consists of, what is still to build, and where it differs from the Rust
interpreter.  Each difference is listed with what closing it would take, so it can be
closed or left as the need arises.

## Contents
- [How it is built](#how-it-is-built)
- [What a template is](#what-a-template-is)
- [The checks that hold it to Rust](#the-checks-that-hold-it-to-rust)
- [What is still to build](#what-is-still-to-build)
- [Differences from the Rust interpreter](#differences-from-the-rust-interpreter)
- [Speed](#speed)

What the runner still takes from Rust, and the order in which that ends, is
[rust-dependencies.md](rust-dependencies.md).

## How it is built

| Rust interpreter | loft runner |
|---|---|
| `#rust"…"` template per operator, `default/*.loft` | `#loft"…"` template beside it (the Rust parser skips it) |
| `src/create.rs::generate_code_into` writes `src/fill.rs` | `selfhost/src/create.loft` writes `lib/loft_vm/src/fill.loft`; run by `selfhost/front/create.loft` |
| `src/state/mod.rs::State` (`code`, `get_stack`, `put_stack`, `get_var`, `put_var`) | `lib/loft_vm/src/state.loft`, the same names with the width in the name (`code_u16`, `get_stack_i64`) |
| `State` methods for operators with no template (`fn_call`, `var_text`, …) | methods of the same name in `state.loft` |
| `src/ops.rs` helpers (`fused_int`, `fused_cmp`) | `selfhost/src/ops.loft`, the same names |
| `Stores` (`src/store.rs`, `src/database/`) | the C runtime's store routines, through `selfhost/crt` (STORE_MODEL.md: the C model is the standard) |
| the dispatch loop | generated: `fill.loft`'s `run`; `lib/loft_vm/src/fill_run.loft` drives it (`call` for one function, `run_main` for a program) and calls the natives |
| the library functions `static_call` reaches | `lib/loft_vm/src/natives.loft` (`natives::call_native`): each native over the same stack store, through the C runtime's routines |

Regenerate the table after changing a template or porting a `State` method:

```bash
LOFT_NO_NATIVE_LIBS=1 loft --interpret --lib selfhost/src --lib selfhost/crt/src \
  --lib lib/loft_vm/src --lib lib/loft_ir/src \
  selfhost/front/create.loft $PWD/default $PWD/lib/loft_vm/src/state.loft $PWD/lib/loft_vm/src/fill.loft
```

It prints `N of M operators carried`; `--missing` lists the rest, `--slots` the slot order,
`--reads` each operator's operand and stack reads.

## What a template is

A `#loft` template is plain loft.  The generated function binds each operand (a `const`
parameter, read from the code) and each stack argument (popped last first) to a local of
the parameter's own name, runs the template, and pushes a non-void answer:

```loft
fn OpAddInt(v1: __word, v2: __word) -> __word;
#rust"ops::op_add_int(@v1, @v2)"
#loft"v1 + v2"
```

- `s` is the `State`.  Braces are doubled, as in `#rust` (`{{ … }}`).
- An operator with NO `#rust` template is a `State` method that reads its own operands;
  the generator emits it once `state.loft` declares `pub fn <name>(self: State`.
- A stack boolean or enum arrives as its byte (0, 1, 255 for null), as in `fill.rs`; a
  character as its code point; a reference as a `state::DbRef`.
- A text answer is a view the template pushes itself (`s.put_field_text(v1, fld);`): a loft
  text value is not a view into a store or the code.  The generated function is named
  `op_<operator>`, so none takes a standard-library name.
- The answer local is typed and nullable, so a template may answer `null`.
- **A second form behind ` #arm `** is the operator's arm of the dispatch loop, where the first
  form cannot be one (it names a whole reference or text, or it is a `State` method):
  `#loft"s.put_var_dbref(pos, value); #arm slots: crt::copy_ref(value_at, base + sp + 16 - pos);"`.
  An operator with no `#rust` template carries only the arm form (`#loft" #arm …"`).  In an arm
  a reference argument is read in its slot — `r.store_nr`, `r.rec`, `r.pos` are scalar locals,
  `r_at` the slot's address, `r_pos` its position — and a text argument is its view's slot
  (`v1_at`, `v1_pos`), read in place by `crt::view_*`; `out_at` is the address a reference
  answer is written at; `base`, `stk`, `sp` (the top after the pops), `ip` (past the
  operands) and `tmp0`… are the loop's.  Before the form: `slots:` (every `u16` operand is a
  frame slot the guard tests), `slots(a, b):` (those alone), `guard(<test>):`, then `answer:` — a
  call on the `State` that leaves the operator's answer on the stack itself, as a text answer is
  pushed by its template (`OpNewRecord` calls `State::new_record_at` with the slot it reads).
  The whole contract is `create.loft`'s `inline_arm`.

Two language features exist for the port:

- **`#c_twin "sym" "sig"`** on a function with a loft body names a C routine the C backend
  calls in its place (PACKAGES_C_BINDING.md).  The typed reads of the code bytes are twins.
- **`f.bits()` / `float_from_bits(v)`** and the `single` pair move a float's stored bits
  (STDLIB.md § Bits of a float).

## The checks that hold it to Rust

| Check | How |
|---|---|
| slot numbers equal Rust's | `create.loft … --slots` against `src/op_layout.rs`'s `OPERATOR_NAMES` |
| each templated operator reads what `fill.rs` reads (names, order, widths) | `create.loft … --reads` against the reads in `src/fill.rs` |
| a twin's body and its C routine agree | `tests/c_emit.rs::a_c_twin_runs_its_body_and_the_c_backend_its_routine` |
| a function answers what the Rust interpreter answers | `selfhost/bench/run_fill.loft <program image> <run image> <function> <args…>` against `loft --interpret` |
| no kernel function differs from the IR runner; the integer kernels' hand-computed answers | `selfhost/tests/fill.loft`, run by `tests/selfhost.rs` |
| which operator stops each kernel function | `selfhost/bench/fill_census.loft <program image> <run image>` |
| the corpus: each plain program of `tests/scripts` and the language suite against `loft --interpret` (`stores`: equal but for the `store_memory()` report, difference 3; `leak`: another count of stores left at exit), and what stops each one not run to its end (the worklist) | `python3 selfhost/bench/run_image_survey.py` (`--scripts-only` for `tests/scripts` alone), over `selfhost/bench/run_image_run.loft` |
| the corpus position does not fall: per layer (`image`, `written`) the agree count and every program not agreeing yet, committed in `selfhost/bench/run_image_survey.baseline.tsv`; a drop or any `differ` fails, a program that agrees now asks for a re-pin in the commit that moves it; written and checked against the suite at `tests/loft-suite.pin` (a checkout at another commit is refused); the file format is `selfhost/bench/baseline.py`'s |
| the loft writer's bytecode does not fall: `functions` (each function not byte-identical yet) and `streams` (each program whose whole stream and starts are not), in `selfhost/bench/bgen_survey.baseline.tsv`; a function or stream that differs fails, listed or not | `python3 selfhost/bench/bgen_survey.py --check selfhost/bench/bgen_survey.baseline.tsv` | `python3 selfhost/bench/run_image_survey.py [--written] --check selfhost/bench/run_image_survey.baseline.tsv` (`--write-baseline` re-pins one layer) |
| where the top is after an operator | `LOFT_LOG=full loft --interpret` prints each operator with the top before it; `LOFT_FILL_TRACE=1` prints the runner's |

The first two are run by hand; neither is a test yet.

## What is still to build

| Part | State |
|---|---|
| operator templates and `State` methods | every operator is carried (`create.loft` prints the count; `--missing` lists none).  The `State`'s methods are in `state.loft` and `state_ops.loft`.  Operators no program of the corpus runs are checked by the build only: the child-record and store-buffer families beyond `OpStoreBuf`, `OpEvacuate`, `OpAdoptVector`, `OpCopyClosure`, the slot-cell writes, the store tags |
| natives (`OpStaticCall`) | `natives.loft`; the run image carries the definitions' names, files and lines and a program's own `#c` bindings, so `stack_trace`, reflection (`type_of`, `type_named`, `field_value`) and a program's `#c` functions run.  Not carried (no corpus program reaches them): the networking kernel (`kernel_*`), live rebuild and swap, the lazy stores, `store_load_url`, `git_query`, `process_run`, host input and output |
| `stack_trace()` | carried: frames, function names and call lines from the image's line table; a frame's arguments and variables are empty (the variable table is the bytecode writer's) |
| `par` | a queue's or a fold's workers run one after another by `natives.loft`'s scheduler (`par_start` / `par_return`), entered from `fill_run.loft`; `State.par_depths` hands the run back at each worker's return.  On threads: [1b-par-threads.md](1b-par-threads.md) (what the rules allow, what the runner has to change) |
| compiled library code | the fragment is built, the call is not: `loft --emit-c-bodies` (`src/c/bodies.rs`) writes the standard-library bodies the Rust build compiles (`stdlib_codegen::export_set`) into the C runtime shim at each shim build, never committed, with `loft_body_find` / `loft_body_call` / `loft_body_call_dest` as its entries.  It carries the seven text predicates and the four text answers (`dir`, `basename`, `resolve`, `char_slice`), held to `--interpret` by `tests/crt_bodies.rs`; a body with a hidden return buffer or a vector argument (`split`, `split_text`, `join`, `File.lines`) is declined and says why in the fragment's header.  To build: `State::static_call` calling an entry and running the loft body on a negative answer, the survey unchanged with the bodies on, then each `use`d library's bodies.  Until then every library function runs as bytecode (difference 9) |
| a survey mode in the test suite | the survey is a tool; the tests are `selfhost/tests/fill.loft` over the kernels |
| the two table checks as tests | see above |

This is the one bytecode runner: the hand-built runner it replaced is gone, and what it
held of natives, the `par` scheduler and the key and bound readers is `natives.loft`.

## Differences from the Rust interpreter

What matches is the frame: the stack is a store of its own, values take 8-byte steps,
`get_var` reads at `stack_pos - pos`, `put_var` writes at `stack_pos + step - pos`,
`fn_call` pushes the return position, and a return leaves the answer at the arguments' base
with the top just above it.  The differences:

| # | Difference | What closing it takes |
|---|---|---|
| 1 | **Frame headroom is the default for every definition.**  Rust grows the stack at each call to the callee's own frame height plus a margin (`frame_headroom`); the runner grows to Rust's default, 65,536 bytes, which covers any frame (a frame position is a `u16`). | the frame height per definition in the run image, if the stack's size matters |
| 2 | **Faults stop the run with a text.**  Each operand read, pop and frame slot is checked as in Rust; where Rust raises a typed runtime error with a position, the runner sets `State.fault` and stops. | Rust's error kinds and positions, when a program's diagnostics are compared |
| 3 | **The store layer is the C runtime's.**  The buffer layout is the same; the allocator's choices differ where STORE_MODEL.md lists an open divergence, the store table is the C one, and Rust's store instruments are absent.  Store numbers can differ, which `store_memory()` shows. | nothing here: STORE_MODEL.md closes divergences on its own terms |
| 4 | **The stack's address.**  Rust's `stack_cur` is a reference with its own record and position; the runner's frame area is the stack store's primary record at offset 8. | a `stack_cur` in `State`, if a program can observe the numbers |
| 5 | **Texts.**  A local text is a Rust `String` in its 24-byte slot in Rust, a C-runtime text of the same size here; the 16-byte view is the same.  A text popped as a template's argument is copied into a loft text. | nothing, unless a program observes capacity |
| 6 | **Arithmetic by loft's operators, reports as texts.**  A template writes `v1 + v2`, compiled to the C runtime's routine, where Rust calls `ops::op_add_int`; the kernels compare the values.  What Rust reports through `raise_recoverable` (a division by zero, a dropped write, an overflow) is recorded as a text in `State.reported`, and an overflow's report comes from the C runtime, not from the template. | the corpus survey, once `main` runs; Rust's error kinds when diagnostics are compared |
| 7 | **One dispatch.**  Rust has three tables (checked, direct, register); the runner has one loop, `run`, whose arms are the register table and whose fallback, `execute`, is the checked one. | see Speed |
| 8 | **No instruments.**  Rust's stack verifier, poison of a reserved frame, and text-position tracking have no counterpart. | only if the runner is to host those sweeps |
| 9 | **The standard library is interpreted.**  Rust calls a standard-library function it compiled into its binary through a bridge (`loft_shared_<def>`, `src/compiled_stdlib.rs`), and interprets the loft body only where the program's type table does not start as the compiled one does.  The runner always runs the loft body as bytecode (`State::static_call`), which is Rust under `LOFT_NO_COMPILED_STDLIB=1`: the same answers, slower. | the call from `State::static_call` into the compiled bodies the shim already holds (What is still to build) |
| 10 | **A `par` block's arms share the stores.**  Rust runs each arm of a `par` block on a thread with a copy of the stores, so what an arm writes to a store is not seen after it; the runner runs the arms one after another on the program's own stores (`fill_run.loft` `par_block`), each from the stack as the block found it. | the stores copied per arm, if a program observes an arm's writes |
| 11 | **Store tags are not kept.**  `OpStoreTag` / `OpFreeRefTag` (Rust's `LOFT_STORE_TAG` testing gate) read their operands and mark and compare nothing: the C runtime's stores carry no owner tag. | a tag in the C runtime's store header, if the gate is to run here |

## Speed

The dispatch loop is generated (`fill.loft`'s `run`) by the Rust interpreter's executor rules
(`formal/rewrites.md`):

| rule | in the runner |
|---|---|
| `(R-RegisterTable)` | the code position, the stack top, the stack's capacity and the frame depth are locals of `run`; an operator whose template needs no more of the `State` is an arm of it, any other templated operator with scalar operands an arm that writes the positions to the `State`, runs, and reads them back |
| `(R-CodeBase)` | operands are read through the address of the code the `State` holds for the run (`State.code_held`, memory of its own that no store's growth moves) by `crt::peek_*`: one load, no vector and no store looked up |
| `(R-OperandSpan)` | one test at the loop's head, `0 <= ip <= safe`, covers a step's opcode and whole operand span |
| `(R-StackBase)` | a slot is read and written through the stack store's base (`crt::stack_base`, `crt::peek_*` / `poke_*`); the head's test `0 <= sp <= top` covers the top and a push, an arm's guard what it pops and each frame slot it names |
| `(R-DispatchStop)` | `State.stopped`, set with `fault` by `State::stop`, tested only after an operator that ran on the `State` |
| `(R-FrameHeadroom)` | `OpCall` and a plain `OpReturn` are arms (`create.loft`'s `call_arm`, `return_arm`): the frame list is held memory (`State.fbase`, four words a frame) written at the local depth; a call tests the depth and the default headroom under the capacity, and only one that fails runs `fn_call`, which grows the stack |

Every check the accessors make is a compare at the loop's head or in the arm's guard; a step
whose test fails is left to the operator's function, which reports it.  A reference or text
operator is an arm where its template reads the reference's fields or gives an ` #arm ` form
(What a template is); every other one runs through `execute`.  An operator in a slot past 254
— two bytes in the code — is an arm of a second `match` under slot 255.  A return that is not
plain — a buffer of a call through a reference to release, a destination-form call, a `par`
worker or arm — runs `fn_return` (`State::plain_return`, asked once after each operator that
ran on the `State`).  A function binds at most 300 variables, so an arm's locals come from a
pool by type (`ri0`…, `rf0`…, `rb0`…).

What an operator outside the arms costs, and the cures that hold everywhere in the runner:

- A `state::DbRef` value is a record in a store of its own.  The IR's `(R-ValueRecord)` carries
  the `State`'s reference getters as tuples (their record-owing sites keep the record form,
  `value_records_twinned`); a method that takes or answers a reference reads and writes it in
  its slot (`get_record`, `new_record_at`, `step`), the answer through the scratch vector
  `State.lio`.
- A fact about a type is derived once per type, never per execution: `State::fact` (scalar
  facts), `keyed_facts` (key plans), `target_of` (record targets, behind a direct-mapped cache).
  A `types::` walk per operator copies the type table's vectors out by value.
- A text argument is read as its view in place (`crt::view_*`, `*_view`); where a copy is
  owed it goes through `State.tbuf` (`crt::stack_str_in`), never a vector minted per call.  A
  formatted value is rendered into its destination (`crt::append_int` / `append_float` /
  `append_text`).
- A native that needs only the stack is `natives::light`, called from `OpStaticCall`'s arm;
  each native is a function of its own, so a call initialises only its own locals.

Measure with `selfhost/bench/fill_speed.sh` (the generated runner against `loft --interpret`
on the integer kernels) and `selfhost/bench/bench_speed.py` (every routine of the benchmark
suite, `bench/NN_*`, each timed by the program itself).  Compare builds by user-mode
instruction counts (`perf stat -e instructions:u`, a large run less a tiny one): on a busy
machine the times and the cycle counts move by a factor of two, the instruction counts not at
all.  A timed price runs the SAME image four times or more on each build: one runner binary can
settle in two speeds on one image (the `sum` row read 564 µs and 405 µs on alternate runs),
and a single run of each build then prices the layout, not the change.  The gate is the generated runner at the Rust interpreter's time.  On the integer kernels
it is under it (fib 0.4, mix 0.8, collatz 0.9 of the Rust interpreter's cycles); over the
benchmark suite's 94 routines the geometric mean is 0.88 of the Rust interpreter's time (0.99
on a second machine, a few commits earlier), the worst 1.8 (`map_json`, rendering records
through `show`), 68 of 94 at or under it — the routines over 1.3 are the worklist, by what their
operators and natives are (`LOFT_FILL_TRACE=1` prints each operator and each native the run
reaches).
