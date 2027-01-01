// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode)

#![allow(dead_code)]
//! Fast interpreter for binary code.
pub use crate::const_literal::{
    ConstElement, ConstField, const_vector_blocker, extract_literal_values_public,
};
use crate::data::{Data, DefType, Type, Value};
use crate::keys::DbRef;
use crate::log_config::LogConfig;
use crate::native;
use crate::state::State;
use crate::variables::{Function, dump_variables};
use std::fmt::Write as _;
use std::io::{Error, Write};
// Bytecode generation

/// Create byte code from parsed Data.  Walks every user function,
/// emits its bytecode into `state`, then materialises constant
/// vectors into `CONST_STORE`.
pub fn byte_code(state: &mut State, data: &mut Data) {
    byte_code_from(state, data, 0, None);
}

/// @PLN11 G2/M6 — warm-cache entry: lower from a pre-loaded persistent program
/// store (the mmap'd cache bundle), so codegen reads bodies straight from it via
/// `def_body_node` — no per-run materialise and no `read_data` body rebuild.
pub fn byte_code_with_store(
    state: &mut State,
    data: &mut Data,
    program_store: Option<&(crate::database::Stores, crate::keys::DbRef)>,
) {
    byte_code_from(state, data, 0, program_store);
}

/// Everything a compiled writer reads of the program, without the bytecode it does not: the
/// program closed, its natives known, the types its bodies mint registered and its constant
/// vectors built.  [`generate_bodies`] adds the bytecode where the run is interpreted after
/// all (a program the writer refuses, a machine without a C compiler).
///
/// A frame past the most one holds is refused on every backend, and the generator is
/// what measures the values that wait in an expression.  So a program with a function that could
/// pass it has its bytecode generated here; answers whether it was.
pub fn prepare_compiled(
    state: &mut State,
    data: &mut Data,
    program_store: Option<&(crate::database::Stores, crate::keys::DbRef)>,
) -> bool {
    prepare(state, data, 0, program_store.is_some());
    build_const_vectors(state, data, program_store);
    let judged = (0..data.definitions())
        .any(|d| generates_code(data, d) && crate::stack::may_pass_frame(data, d));
    if judged {
        generate_bodies(state, data, program_store);
    }
    judged
}

/// Does this run listen to the bytecode generator itself: a trace, a dump or a census of what
/// it decides?  Such a run generates the bytecode also where only a compiled writer runs.
#[must_use]
pub fn generation_is_observed() -> bool {
    [
        "LOFT_IR",
        "LOFT_LOG",
        "LOFT_TRACE_BIND",
        "LOFT_TRACE_START_STEP",
        "LOFT_TRACE_BYTECODE",
        "LOFT_TRACE_BYTECODE_RAW",
        "LOFT_WIDTH_ASSERT",
        "LOFT_COPY_MANIFEST",
        "LOFT_REWRITE_CENSUS",
        "LOFT_REWRITE_CENSUS_FN",
        "LOFT_DECLINE_CENSUS",
        "LOFT_DECLINE_CENSUS_FN",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}

/// The bytecode of a program [`prepare_compiled`] readied, for the interpreter to run.
pub fn generate_bodies(
    state: &mut State,
    data: &mut Data,
    program_store: Option<&(crate::database::Stores, crate::keys::DbRef)>,
) {
    generate_code(state, data, 0, program_store);
    lock_constants(state);
    bytecode_trace(state, data);
    report_code(state, data);
}

/// Close the program: the whole-program rewrites, once per `Data`.  `@FR-R-ValueRecord`
/// (@PLN180) — a small record returned to a caller that only reads its fields travels as a
/// tuple — changes signatures, which is why this runs on a closed program and not in
/// `scopes::check`; the rest follow it.  Each rewrite re-reads the scope pass's facts
/// (scopes, loops, intervals) and lays the frames it changes out again, and the program
/// cache's image carries the stored slots but not those facts — so the cold run closes the
/// program BEFORE taking the image (`main.rs`) and a warm load marks the decoded `Data`
/// closed: closing it again from the degraded table laid frames out differently and freed a
/// caller's store (loft#1858).
#[expect(
    clippy::too_many_lines,
    reason = "the program's closing passes in their one order"
)]
pub fn close_program(data: &mut Data, database: &mut crate::database::Stores) {
    if data.program_closed {
        return;
    }
    crate::timeout::checkpoint_phase("close/capture_ownership");
    data.program_closed = true;
    // `LOFT_TIMING=1` — one line naming what each pass cost, so a slow close is
    // attributed to its pass.  The clock is read only when asked: `Instant::now()`
    // panics on wasm32-unknown-unknown.
    let mut laps = crate::opt::laps::PassLaps::new(std::env::var_os("LOFT_TIMING").is_some());
    // `value_record` reads closure-record layouts; the verdict `byte_code_from` carries in
    // first is idempotent, so a close ahead of it carries it in too.
    crate::typedef::sync_capture_ownership(data, database);
    laps.lap("capture_ownership");
    // The test ledger's sites (@PLN201), named on the bodies before any rewrite below moves
    // an operator: a body `leaf_inline` copies carries its callee's site numbers.  Nothing
    // without `LOFT_LEDGER`.
    crate::timeout::checkpoint_phase("close/ledger_sites");
    crate::opt::ledger_sites::rewrite_program(data);
    laps.lap("ledger_sites");
    // `@FR-F-ParamText` — a store-viewing text argument keeps its copy only where the call
    // can write a store; first, so every later pass sees the call as it runs.
    crate::timeout::checkpoint_phase("close/arg_copy");
    crate::opt::arg_copy::rewrite_program(data);
    laps.lap("arg_copy");
    crate::timeout::checkpoint_phase("close/param_value_copy");
    crate::opt::param_value_copy::rewrite_program(data);
    laps.lap("param_value_copy");
    crate::timeout::checkpoint_phase("close/value_record");
    crate::value_record::rewrite_program(data, database);
    laps.lap("value_record");
    // `@FR-R-GenInline` — a generator one `for` makes and walks runs as that loop.  Before the
    // leaf inliner, so a function the generator was handed by number, and now calls directly,
    // is inlined with every other scalar leaf.
    crate::timeout::checkpoint_phase("close/gen_inline");
    crate::gen_inline::rewrite_program(data);
    laps.lap("gen_inline");
    // `@FR-R-InlineLeaf` (with `R-MaskRange`, `R-SingleUse`, `R-ScaleFold` inside the
    // inlined bodies) — after the value records, so a leaf it inlines is final.
    crate::timeout::checkpoint_phase("close/leaf_inline");
    crate::leaf_inline::rewrite_program(data);
    laps.lap("leaf_inline");
    // `@FR-R-TailSelf` — a self-call in tail position of a scalar function is a jump to its
    // entry, after the inlining that may leave such a call as a body's tail.
    crate::timeout::checkpoint_phase("close/tail_self");
    crate::opt::tail_self::rewrite_program(data);
    laps.lap("tail_self");
    // `@FR-R-CtorLiteral` — a constructor's call is its literal, after the leaf inlining
    // that leaves a constructor's scalar fields as operator expressions.  Before the buffer
    // guards: the guard over the call's answer is the release the written record gets.
    crate::timeout::checkpoint_phase("close/ctor_literal");
    crate::ctor_literal::rewrite_program(data, database);
    laps.lap("ctor_literal");
    // @PLN239 P1 S5 — a call-buffer guard over a buffer the caller never fills has one
    // answer; after the rewrites that inline a call or reshape a body.
    crate::timeout::checkpoint_phase("close/buffer_guards");
    crate::opt::buffer_guards::rewrite_program(data);
    laps.lap("buffer_guards");
    // @PLN239 P4 S2 — a rebound parameter's store, owned by its entry witness.
    crate::timeout::checkpoint_phase("close/param_rebind");
    crate::opt::param_rebind::rewrite_program(data);
    laps.lap("param_rebind");
    // @PLN239 P1c S4 — a closure build that runs once per frame displaces no capture.
    crate::timeout::checkpoint_phase("close/prebuild_guards");
    crate::opt::prebuild_guards::rewrite_program(data);
    laps.lap("prebuild_guards");
    // @PLN239 P2 S2 — a store guard between two names no route can make one store has one
    // answer; after the guards above, which leave the last ones standing.
    crate::timeout::checkpoint_phase("close/alias_guards");
    crate::opt::alias_guards::rewrite_program(data);
    laps.lap("alias_guards");
    // `@FR-R-ZeroCount` — a character count compared with zero reads the byte count, after
    // the inlining that may leave `len` as its operator.
    crate::timeout::checkpoint_phase("close/zero_count");
    crate::zero_count::rewrite_program(data);
    laps.lap("zero_count");
    // `@FR-R-ExpPow` — `pow(E, x)` is `exp(x)`, after the inlining that leaves the stdlib
    // `exp` as its `pow` operator.
    crate::timeout::checkpoint_phase("close/exp_pow");
    crate::exp_pow::rewrite_program(data);
    laps.lap("exp_pow");
    // `@FR-R-Stream` — a vector built only to be walked once is not built: the walk runs at
    // the push.  Before the forward walk, which reshapes the walks it matches.
    crate::timeout::checkpoint_phase("close/stream");
    crate::opt::stream::rewrite_program(data);
    laps.lap("stream");
    // `@FR-R-QuietLog` — a log call whose message has no effect formats it only when the record
    // would be written.  After the leaf inlining, so a message calling a scalar helper is read
    // as the operators it inlined to.
    crate::timeout::checkpoint_phase("close/quiet_log");
    crate::opt::quiet_log::rewrite_program(data);
    laps.lap("quiet_log");
    // A reduction loop a loop kernel covers is one call of it (@PLN180 § Kernels), so both
    // backends run the kernel and neither the loop.  After `(R-Stream)`, whose walker clause
    // copies a function's walk into a call (so the walk is still a loop there), and before the
    // forward walk reshapes the walks it matches.
    crate::timeout::checkpoint_phase("close/loop_kernel");
    crate::loop_kernel_rewrite::rewrite_program(data);
    laps.lap("loop_kernel");
    // `@FR-R-ForwardWalk` — a vector walk the body cannot resize as a counted loop.
    crate::timeout::checkpoint_phase("close/forward_walk");
    crate::forward_walk::rewrite_program(data);
    laps.lap("forward_walk");
    // `@FR-R-SameRead` — a discharged read a statement spells twice, read once.
    crate::timeout::checkpoint_phase("close/same_read");
    crate::same_read::rewrite_program(data);
    laps.lap("same_read");
    // `@FR-R-SelfReplace` — a vector delivered into the buffer it already is, dropped.
    crate::timeout::checkpoint_phase("close/self_replace");
    crate::self_replace::rewrite_program(data);
    laps.lap("self_replace");
    // `@FR-R-InRange` — a record element its loop proves in range, read without a discharge.
    crate::timeout::checkpoint_phase("close/in_range");
    crate::in_range::rewrite_program(data);
    laps.lap("in_range");
    // `@FR-R-SingleUse`'s statement clause — a comprehension's element temporary.
    crate::timeout::checkpoint_phase("close/single_use");
    crate::single_use::rewrite_program(data);
    laps.lap("single_use");
    // `@FR-R-DischargeInto` — a text discharge read straight into the local it assigns.
    crate::timeout::checkpoint_phase("close/discharge_into");
    crate::discharge_into::rewrite_program(data);
    laps.lap("discharge_into");
    // `@FR-R-PushFill`'s fill form — a counted loop that pushes one invariant onto a vector
    // variable is one fill of its tail, on both backends.
    crate::timeout::checkpoint_phase("close/fill_loop");
    crate::opt::fill_loop::rewrite_program(data, database);
    laps.lap("fill_loop");
    crate::timeout::checkpoint_phase("close/keyed_entry");
    crate::opt::keyed_entry::rewrite_program(data, database);
    laps.lap("keyed_entry");
    // `@FR-R-ElemFirst` — a literal-built vector appended once as a record field is built in
    // the appended element, on both backends.
    crate::timeout::checkpoint_phase("close/elem_first");
    crate::opt::elem_first::rewrite_program(data, database);
    laps.lap("elem_first");
    // `@FR-R-TextLen` — a loop counts a text's length once, until the text is written: the
    // last IR pass, so the self-tail calls are loops and no later pass reads a memo where it
    // knew `len`.
    crate::timeout::checkpoint_phase("close/text_len");
    crate::text_len::rewrite_program(data);
    laps.lap("text_len");
    // `@FR-R-LoopBuffer` — a vector local declared `[]` inside a loop keeps its store and its
    // vector across the passes, on both backends.  LAST: it leaves every buffer another rewrite
    // owns, asking those rewrites of the IR the writers will see.
    crate::timeout::checkpoint_phase("close/loop_buffer");
    crate::opt::loop_buffer::rewrite_program(data, database);
    laps.lap("loop_buffer");
    // `@FR-R-CompleteWrite` — a mint whose literal group writes every field skips the prefill,
    // on every backend; ahead of the loop records, which move a kept mint into a guard's arm.
    crate::timeout::checkpoint_phase("close/complete_write");
    crate::opt::complete_write::rewrite_program(data, database);
    laps.lap("complete_write");
    // `@FR-R-LoopRecord` — a record local minted by a literal inside a loop keeps its store
    // across the passes, on both backends (after the loop buffers: a different variable kind).
    crate::timeout::checkpoint_phase("close/loop_record");
    crate::opt::loop_record::rewrite_program(data, database);
    laps.lap("loop_record");
    // `@FR-R-LiftReuse` — the scalar lifts of different top-level statements share their
    // variables, on both backends.  Last: it renumbers variables the passes above name.
    // @PLN239 P3 S5 — a lift viewer's let-go ahead of a rebind that frees nothing it displaces
    // guards nothing; asked of `re_bind` on the closed program, so after every pass above.
    // @PLN239 P3 S5 — a call rebind hands its local as the return buffer; ahead of the let-go
    // cut, which reads the `re_bind` answer this changes.
    crate::timeout::checkpoint_phase("close/rebind_buffer");
    crate::opt::rebind_buffer::rewrite_program(data);
    laps.lap("rebind_buffer");
    crate::timeout::checkpoint_phase("close/viewer_let_go");
    crate::opt::viewer_let_go::rewrite_program(data);
    laps.lap("viewer_let_go");
    // @PLN239 P3 S5 — a witness release where the witness holds nothing on every path.
    crate::timeout::checkpoint_phase("close/witness_null");
    crate::opt::witness_null::rewrite_program(data);
    laps.lap("witness_null");
    crate::timeout::checkpoint_phase("close/lift_reuse");
    crate::opt::lift_reuse::rewrite_program(data);
    laps.lap("lift_reuse");
    laps.report("close_program", data.definitions());
    // The store records (STORE_RECORDS.md), on the closed program: an observer.
    crate::timeout::checkpoint_phase("close/store_records");
    crate::store_records::observe(data);
    // `@FR-B-Scope` — every use of a variable inside its scope (`@PLN228`): an observer.
    crate::timeout::checkpoint_phase("close/scope_check");
    crate::scope_check::observe(data);
    // `@PLN228` — the one-report lifetime check (`LOFT_LIFETIME_CHECK`): an observer.
    crate::timeout::checkpoint_phase("close/lifetime_check");
    crate::lifetime_check::observe(data);
}

/// Incremental variant of [`byte_code`] — only emit bytecode for
/// functions whose `d_nr >= start_d_nr`, and skip the one-time init
/// (`native::init`, `register_native_stubs`, `build_const_vectors`,
/// `CONST_STORE` lock) when `start_d_nr > 0`.
///
/// Needed when a second compilation pass appends a synthesized wrapper
/// (such as the `test_*()` runner `fn main()`) onto an already-compiled
/// `Data`/`State`: the initial `byte_code` call populates and locks
/// `CONST_STORE`, so re-emitting earlier functions would attempt `set_str`
/// claims against the read-only `CONST_STORE`.
pub fn byte_code_from(
    state: &mut State,
    data: &mut Data,
    start_d_nr: u32,
    warm_store: Option<&(crate::database::Stores, crate::keys::DbRef)>,
) {
    // Env-gated timing (`LOFT_TIMING`) separating `native::init` from the codegen loop.
    // Gate the clock reads as well as the print because `Instant::now()` panics on
    // `wasm32-unknown-unknown`.
    let timing = std::env::var("LOFT_TIMING").is_ok();
    let t_init = timing.then(std::time::Instant::now);
    prepare(state, data, start_d_nr, warm_store.is_some());
    let init_ms = t_init.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
    let t_codegen = timing.then(std::time::Instant::now);
    // @PLN11 G2/M2/M6 — codegen body source:
    //  * `warm_store` (M6): a pre-loaded mmap'd cache bundle — read bodies
    //    straight from it (no materialise, no `read_data` body rebuild).
    //  * else `LOFT_CODEGEN_STORE` (M2/M5 proof): materialise the whole `Data`
    //    into a fresh store once.
    //  * else None → native lowering (default, unchanged).
    let cold_materialized;
    let program_store: Option<&(crate::database::Stores, DbRef)> = if warm_store.is_some() {
        warm_store
    } else if std::env::var_os("LOFT_CODEGEN_STORE").is_some() {
        let mut stores = crate::database::Stores::new();
        let root = crate::ir_store::materialize_data(&mut stores, data);
        cold_materialized = (stores, root);
        Some(&cold_materialized)
    } else {
        None
    };
    generate_code(state, data, start_d_nr, program_store);
    if start_d_nr == 0 {
        build_const_vectors(state, data, program_store);
        lock_constants(state);
        bytecode_trace(state, data);
    }
    if let Some(t_codegen) = t_codegen {
        eprintln!(
            "LOFT_TIMING byte_code_from start={start_d_nr} native_init={init_ms:.2}ms codegen={:.2}ms",
            t_codegen.elapsed().as_secs_f64() * 1000.0
        );
    }
    report_code(state, data);
}

/// The constant store takes no write once every text and vector of the program is in it.
fn lock_constants(state: &mut State) {
    state.database.allocations[crate::database::CONST_STORE as usize]
        .lock_with_origin("compile.rs::compile (CONST_STORE init)");
}

/// What every backend needs of the program before any code is made of it: closed (unless
/// `warm`, a program read from its image, which holds the closed bodies), its instances named,
/// its natives registered and the types its bodies mint in the type table.
fn prepare(state: &mut State, data: &mut Data, start_d_nr: u32, warm: bool) {
    // #682 — the interpreter's closure-record schema was laid out during parse,
    // before scope analysis knew which captures the record actually owns.  Carry
    // that verdict in now, while `Data` and the live schema are both in hand; this
    // is the single funnel every `byte_code*` entry point goes through.
    crate::typedef::sync_capture_ownership(data, &mut state.database);
    // Close the program if no one has (`close_program`).  A warm start that reads its bodies
    // from the cached store reads them as the image holds them: already closed.
    if start_d_nr == 0 && !warm {
        close_program(data, &mut state.database);
    }
    // @PLN165 D10 — an instance's literal names its template (`Stores::shown`).
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.instance_of != u32::MAX && def.known_type() != u16::MAX && !data.is_open_instance(d)
        {
            let template = data.def(def.instance_of).name().to_string();
            state.database.shown.insert(def.known_type(), template);
        }
    }
    if start_d_nr == 0 {
        register_natives(state);
        register_native_stubs(state, data);
        // Register every `#c` declaration in the static-call table under the def's own
        // name, matching the call-site fallback for bodyless definitions without a
        // `#native` symbol.
        #[cfg(feature = "native-extensions")]
        crate::c_call::register(state, data);
    }
    register_keyed_locals(&mut state.database, data, start_d_nr);
}

/// Register the type of every keyed collection a body mints for a local of its own, in the
/// order of the definitions.  A type no field of a struct names is known only here, and both
/// the bytecode and a compiled writer name it by its number.
fn register_keyed_locals(stores: &mut crate::database::Stores, data: &Data, start_d_nr: u32) {
    use crate::type_schema::StoreTypeOf as _;
    for d_nr in start_d_nr..data.definitions() {
        if !generates_code(data, d_nr) {
            continue;
        }
        let body = data.body(d_nr);
        let vars = body.variables();
        let keyed = |v: u16| crate::parser::vectors::owns_keyed_store(vars.tp(v));
        if !(0..vars.next_var()).any(keyed) {
            continue;
        }
        body.code().walk(&mut |n| {
            if let Value::Set(v, value) = n
                && *value.unspan() == Value::Null
                && keyed(*v)
                && crate::bind_lowering::keyed_null_mints(vars, *v)
            {
                stores.keyed_type_registered(data, vars.tp(*v));
            }
        });
    }
}

/// Is `d_nr` a function whose body becomes code?  A placeholder instance stands for its
/// template and is never code — on this backend as on `--native` (@FR-G-Mono).
fn generates_code(data: &Data, d_nr: u32) -> bool {
    matches!(data.def(d_nr).def_type(), DefType::Function)
        && !data.def(d_nr).is_operator()
        && !data.is_placeholder_instance(d_nr)
}

/// The bytecode of every function from `start_d_nr` on.
fn generate_code(
    state: &mut State,
    data: &mut Data,
    start_d_nr: u32,
    program_store: Option<&(crate::database::Stores, DbRef)>,
) {
    // The callee facts the generator asks per assignment (`bind_lowering`'s ownership and
    // parameter-write questions), once for the program (loft#2620).  Generating a body changes
    // no body: `def_code` writes only a function's code position and its own locals'
    // `text_view` marks, which neither fact reads.
    let param_writes = crate::parser::param_writes_summary(data);
    let own_memo = crate::use_analysis::ownership_memo_scope(data);
    for d_nr in start_d_nr..data.definitions() {
        if !generates_code(data, d_nr) {
            continue;
        }
        crate::data::checkpoint_def("codegen-bytecode", data, d_nr);
        // loft#665 piece 3 — an internal panic in codegen names the user's function rather
        // than only a compiler source line, which tells a reporter nothing about their program.
        let generated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            state.def_code(d_nr, data, program_store);
        }));
        if let Err(payload) = generated {
            crate::crash_report::compile_panicked(data.def(d_nr).position(), &*payload);
            std::panic::resume_unwind(payload);
        }
    }
    drop(own_memo);
    drop(param_writes);
}

/// What is told of the generated code: the copies it writes and the store instruments' names.
fn report_code(state: &mut State, data: &Data) {
    // @PLN130 — interpreter codegen is done, so every copy IT writes is now on the manifest.
    // Reports (and drains) the ones no diagnostic accounts for; native generation records its
    // own sites later and reports them separately.  A no-op unless `LOFT_COPY_MANIFEST` is set.
    crate::copy_manifest::report(data);
    // The store instruments' names for each pc (`store_trace`): built only when one is on.
    state.pc_names = crate::store_trace::wanted().then(|| {
        std::sync::Arc::new(store_trace_names(
            &state.bytecode,
            &state.vars,
            &state.line_numbers,
            data,
        ))
    });
}

/// The store instruments' table (`store_trace`) from the generated code: each function's range,
/// each variable-reading op from the code generator's `pc -> variable` map, and its statement
/// lines.
fn store_trace_names(
    bytecode: &[u8],
    vars: &crate::fxhash::FxHashMap<u32, u16>,
    lines: &std::collections::BTreeMap<u32, u32>,
    data: &Data,
) -> crate::store_trace::PcNames {
    let mut names = crate::store_trace::PcNames::new(lines.clone());
    let mut owner: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        if !matches!(def.def_type, crate::data::DefType::Function)
            || def.is_operator()
            || def.code_length == 0
        {
            continue;
        }
        let name = def
            .name()
            .strip_prefix("n_")
            .unwrap_or(def.name())
            .to_string();
        let end = def.code_position + def.code_length;
        names.add_fn(def.code_position, end, name, def.position().file.as_str());
        owner.insert(def.code_position, d_nr);
    }
    for (&pc, &v) in vars {
        let Some(start) = names.fn_start(pc) else {
            continue;
        };
        let Some(len) = instruction_len(bytecode, pc as usize, data) else {
            continue;
        };
        let var_name = data.body(owner[&start]).variables().name(v).to_string();
        names.add_var(pc, var_name, len as u32);
    }
    names
}

/// `LOFT_TRACE_BYTECODE=<file>` — the strict comparison's opcodes and bytecode layers
/// (doc/claude/plans/91-self-host/1b-compare.md): the operator table, one line per opcode in
/// number order — its number, name, class (`hot`, `normal`, `cold`), result type and each
/// argument as `name:c|m:type` (`c` an operand in the bytecode, `m` a value on the stack) —
/// then every generated function in definition order as its name, its code length and the
/// FNV-1a hash of its bytes.  The loft interpreter writes the same lines from its own
/// numbering and its own bytecode writer, and the two files must be equal.
fn bytecode_trace(state: &State, data: &Data) {
    // `LOFT_TRACE_BYTECODE_RAW=<file>` — the whole code stream as the interpreter runs it, byte
    // for byte: what the run image's code must equal (@PLN91, selfhost/bench/run_image_bytecode.py).
    if let Some(raw) = std::env::var_os("LOFT_TRACE_BYTECODE_RAW").filter(|v| !v.is_empty())
        && let Ok(mut f) = crate::file_access::create(raw.to_string_lossy().as_ref())
    {
        use std::io::Write as _;
        let _ = f.write_all(state.bytecode.as_slice());
    }
    let Some(path) = std::env::var_os("LOFT_TRACE_BYTECODE").filter(|v| !v.is_empty()) else {
        return;
    };
    use std::fmt::Write as _;
    let mut out = String::new();
    let mut ops: Vec<(u16, u32)> = (0..data.definitions())
        .filter(|&d| data.def(d).is_operator() && data.def(d).op_code() != u16::MAX)
        .map(|d| (data.def(d).op_code(), d))
        .collect();
    ops.sort_unstable();
    for (code, d) in ops {
        let def = data.def(d);
        let def_body = data.body(d);
        let class = ["hot", "normal", "cold"][usize::from(def.op_priority)];
        let args: Vec<String> = def
            .attributes()
            .iter()
            .map(|a| {
                let kind = if a.mutable { "m" } else { "c" };
                format!(
                    "{}:{kind}:{}",
                    a.name,
                    a.typedef.show(data, &def_body.variables)
                )
            })
            .collect();
        let _ = writeln!(
            out,
            "op\t{code}\t{}\t{class}\t{}\t{}",
            def.name(),
            def.returned().show(data, &def_body.variables),
            args.join(" ")
        );
    }
    for d in 0..data.definitions() {
        let def = data.def(d);
        if def.code_length == 0 {
            continue;
        }
        let from = def.code_position as usize;
        let bytes = &state.bytecode[from..from + def.code_length as usize];
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let _ = writeln!(out, "fn\t{}\t{}\t{h:016x}", def.name(), def.code_length);
    }
    if let Ok(mut f) = crate::file_access::create(path.to_string_lossy().as_ref()) {
        use std::io::Write as _;
        let _ = f.write_all(out.as_bytes());
    }
}

/// Build the program's constant vectors (`const_literal::build_const_vectors`) and mirror
/// their refs into the interpreter's `state.const_refs`.
fn build_const_vectors(
    state: &mut State,
    data: &mut Data,
    program_store: Option<&(crate::database::Stores, DbRef)>,
) {
    crate::const_literal::build_const_vectors(&mut state.database, data, program_store);
    state.const_refs.clone_from(&state.database.const_refs);
}

/// The symbol the stub now running stands for, rendered for the panic message: the stub is a
/// plain `fn` pointer and so cannot carry the symbol it replaced, so it reads the library
/// index `State::invoke_native` published (`Stores::lib_idx`) and its program's table
/// (`WiredNatives::stubs`) — the two builds where the name matters most are the ones with no
/// console to re-run under `LOFT_STUB_DEBUG=1`: a browser bundle, and a released binary
/// (loft#1189).
///
/// Never fails: an unknown index answers a description rather than a name, because a message
/// that says less is still better than one that says nothing.
fn stub_symbol_now(stores: &crate::database::Stores) -> String {
    let idx = stores.lib_idx;
    crate::extensions::wired(stores)
        .stubs
        .get(usize::from(idx))
        .cloned()
        .flatten()
        .map_or_else(
            || format!("<library index {idx}>"),
            |sym| format!("`{sym}`"),
        )
}

/// Is `msg` the panic of a native-function stub (below): a `#native` symbol whose library was
/// not loaded?  The seed-corpus replay reads a program that needs a native library it cannot
/// load as an ENVIRONMENT condition, not a language finding, and this is how it knows one.
/// Kept beside the message it reads, so a rewording of the message meets its one reader here.
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn is_native_not_loaded(msg: &str) -> bool {
    msg.starts_with("native function ") && msg.contains(" not loaded. Either")
}

/// Register the built-in natives into the interpreter's static-call table: the stdlib's
/// (`native`), the `par` natives, and in the browser the web and kernel bridges.
fn register_natives(state: &mut State) {
    for (name, implement) in native::FUNCTIONS
        .iter()
        .chain(crate::parallel_natives::FUNCTIONS)
    {
        state.static_fn(name, *implement);
    }
    // TTT v3.5 — register the lib/web natives in the wasm-pack
    // interpreter so `use web` programs run in the browser without a
    // cdylib (which the browser can't load).
    #[cfg(all(target_arch = "wasm32", feature = "wasm"))]
    for (name, implement) in native::WEB_FUNCTIONS_WASM {
        state.static_fn(name, *implement);
    }
    // The browser kernel (see KERNEL_FUNCTIONS_WASM).
    #[cfg(all(target_arch = "wasm32", feature = "wasm"))]
    for (name, implement) in native::KERNEL_FUNCTIONS_WASM {
        state.static_fn(name, *implement);
    }
}

/// PKG.1: For each `#native "symbol"` declaration, register a stub function
/// that panics when called.  This lets codegen emit `OpStaticCall` with the
/// correct library index.  `extensions::load_all()` replaces the stubs with
/// real function pointers after bytecode generation.
fn register_native_stubs(state: &mut State, data: &Data) {
    use crate::database::Stores;
    use crate::keys::DbRef;

    let mut stub_syms = std::collections::HashSet::new();
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        if def.native().is_empty() {
            continue;
        }
        let sym = def.native();
        // Skip if already registered (e.g. by native::init for built-in functions).
        if state.library_names.contains_key(sym) {
            continue;
        }
        stub_syms.insert(sym.to_string());
        if std::env::var("LOFT_STUB_DEBUG").is_ok() {
            eprintln!("STUBDBG panic-stub registered for native symbol '{sym}'");
        }
        // Register a stub that panics with an **actionable** message.  Reaching it
        // means a `#native` function's cdylib symbol could not be resolved at load
        // (`wire_native_fns` left the stub in place), so calling it aborts.  The cause
        // is almost always a missing or **stale** native cdylib — most often one built
        // against a *different* `libloft.rlib` (an auto-native library self-rebuilds when
        // the rlib changes; a hand-written `lib/<name>/native/` cdylib does **not**, so it
        // silently rots into this stub).  Name the fix, not the internal API: a generic
        // "call extensions::load_all() first" cost a multi-hour investigation once.
        // (A single generic stub — a `fn` pointer can't capture the symbol.)
        // Two very different faults arrive here, and naming only the first sent a reader
        // rebuilding libraries that were already current (loft#920): the nightly poison gate
        // reported this panic — then a SIGSEGV as it unwound — on a tree whose cdylibs load
        // fine, proven by the same suite passing on the same binary with `LOFT_POISON` unset.
        // A freed record read back as poison is `0xDEADBEEF`, which indexes the static table
        // at random and lands on whichever symbol lives there, so a store-lifetime bug
        // presents as a missing library. The give-away is a `BUG (#306)` / strict-store line
        // earlier in the run, and a crash site that MOVES between builds.
        let stub: fn(&mut Stores, &mut DbRef) = {
            |stores: &mut Stores, _db: &mut DbRef| {
                panic!(
                    "native function {} not loaded. Either (a) its library's compiled unit is \
                     missing or was built by another loft — rebuild it with \
                     `loft build-native <package>` — or (b) a freed store was read and its \
                     poisoned contents were used as the call index, in which case the real \
                     fault is a store lifetime bug that happened EARLIER. Tell them apart: \
                     if the run is green with LOFT_POISON unset, or an earlier line reports \
                     a `BUG` refusal of a store free / a strict-store violation, it is (b) — re-run with \
                     `LOFT_STRICT_STORES=1` to name the access and the free.",
                    stub_symbol_now(stores)
                );
            }
        };
        state.static_fn(sym, stub);
        if let Some(&idx) = state.library_names.get(sym) {
            crate::extensions::put_slot(
                &mut crate::extensions::wired_mut(&mut state.database).stubs,
                idx,
                sym.to_string(),
            );
        }
        // @PLN199 — a compiled library's text function also gets the slot its
        // destination-passing call uses (`<symbol>#dest`, `State::gen_cdylib_text_dest_call`):
        // one native call that pops the destination with the arguments.
        if sym.starts_with("loft_shared_") && matches!(def.returned().base(), Type::Text(_)) {
            let dest = crate::extensions::shared_dest_symbol(sym);
            state.static_fn(&dest, stub);
            if let Some(&idx) = state.library_names.get(&dest) {
                crate::extensions::put_slot(
                    &mut crate::extensions::wired_mut(&mut state.database).stubs,
                    idx,
                    dest.clone(),
                );
            }
            stub_syms.insert(dest);
        }
    }
    // Record which symbols this program stubbed, so `wire_native_fns` knows which
    // it may replace.  On the State, not a process-global: a global was overwritten
    // by whichever compile ran last, and a sibling compile landing between this
    // program's compile and its wiring made the wiring skip its own symbols.
    state.native_stub_symbols = stub_syms;
}

/// Plan-22 02d-vii follow-up — IR-only dump that doesn't
/// require `&mut State` / `&mut Data`.  Used by
/// `execute_log_impl` to print IR before execution starts when
/// `LOFT_LOG=ir:<fn>` is active, so `cargo run` (not just
/// `--dump`) shows the IR.
///
/// # Errors
/// Returns an error if the writer fails or `data.show_code`
/// fails to format an IR node.
pub fn show_ir_only(writer: &mut dyn Write, data: &Data, config: &LogConfig) -> Result<(), Error> {
    if !config.phases.ir {
        return Ok(());
    }
    for d_nr in 0..data.definitions() {
        if !matches!(
            data.def(d_nr).def_type(),
            DefType::Function | DefType::Dynamic
        ) {
            continue;
        }
        let is_op = data.def(d_nr).is_operator();
        if is_op && !config.show_all_functions {
            continue;
        }
        let from_default = is_default_file(data.def(d_nr).position().file.as_str());
        if from_default && !config.show_all_functions {
            continue;
        }
        if !config.show_function(data.def(d_nr).name()) {
            continue;
        }
        write!(writer, "{} ", data.def(d_nr).header(data, d_nr))?;
        let mut vars = Function::copy(data.body(d_nr).variables());
        data.show_code(writer, &mut vars, data.body(d_nr).code(), 0, false)?;
        writeln!(writer, "\n")?;
    }
    Ok(())
}

/// Plan-22 02d-vii follow-up — capture-pipeline summary for fns
/// matching `LOFT_LOG=captures:<fn_name>`.  For each parent fn:
/// scalars_to_box.  For each lambda inside it: mutated_captures,
/// closure_record d_nr + name, per-attribute auto-Reference
/// status (`[12B share-by-DbRef]` vs `[N B inline]`).
///
/// Replaces 5+ separate `eprintln!` cycles that 02d-iii.e
/// needed to inspect closure-record attribute types across
/// passes.
///
/// # Errors
/// Returns an error if the writer fails.
pub fn show_captures_summary(writer: &mut dyn Write, data: &Data) -> Result<(), Error> {
    let Some(target) = crate::log_config::captures_trace_target() else {
        return Ok(());
    };
    // Two-pass dump:
    //   1. Parent fns matching the filter that have a non-empty
    //      scalars_to_box (the only diagnostic info parents carry).
    //   2. ALL lambdas with a closure_record (the name filter
    //      doesn't apply to `__lambda_N` synthetic names; instead
    //      we dump every lambda since the user filtered the parent
    //      already).
    for d_nr in 0..data.definitions() {
        let def = data.def(d_nr);
        if !matches!(def.def_type(), DefType::Function | DefType::Dynamic) {
            continue;
        }
        let is_lambda = def.closure_record() != u32::MAX;
        let direct_match = def.name().contains(&target);
        if !direct_match && !is_lambda {
            continue;
        }
        if def.scalars_to_box().is_empty() && !is_lambda {
            continue;
        }
        writeln!(
            writer,
            "[captures] === {} (d_nr={d_nr}, {kind}) ===",
            def.name(),
            kind = if is_lambda { "lambda" } else { "parent" }
        )?;
        if !def.scalars_to_box().is_empty() {
            writeln!(
                writer,
                "[captures]   scalars_to_box = {:?}",
                def.scalars_to_box()
            )?;
        }
        if is_lambda {
            writeln!(
                writer,
                "[captures]   mutated_captures = {:?}",
                def.mutated_captures()
            )?;
            let cr_d = def.closure_record();
            let cr = data.def(cr_d);
            writeln!(
                writer,
                "[captures]   closure_record = #{cr_d} {cr_name} ({n_attrs} attrs)",
                cr_name = cr.name,
                n_attrs = cr.attributes.len()
            )?;
            for (idx, attr) in cr.attributes.iter().enumerate() {
                let storage = match &attr.typedef {
                    crate::data::Type::Reference(_, deps) if deps.first() == Some(&u16::MAX) => {
                        "[12B share-by-DbRef (auto-Reference)]"
                    }
                    crate::data::Type::Reference(_, _) => "[12B owned Reference]",
                    crate::data::Type::Text(_) => "[16B inline Text]",
                    crate::data::Type::Integer(_) => "[8B inline Integer]",
                    crate::data::Type::Float => "[8B inline Float]",
                    crate::data::Type::Single => "[4B inline Single]",
                    crate::data::Type::Boolean => "[1B inline Boolean]",
                    crate::data::Type::Character => "[4B inline Character]",
                    crate::data::Type::Function(..) => {
                        "[20B inline Function (16B fn-ref + 4B pad)]"
                    }
                    _ => "[? inline / other]",
                };
                writeln!(
                    writer,
                    "[captures]     attr[{idx}] {name} : {tp:?}  {storage}",
                    name = attr.name,
                    tp = attr.typedef
                )?;
            }
        }
    }
    Ok(())
}

/// Dump byte code result to the given writer, filtered by `config`.
///
/// - `config.phases.ir` — whether to show IR (intermediate representation).
/// - `config.phases.bytecode` — whether to show bytecode disassembly.
/// - `config.show_functions` — which functions to include (`None` = all
///   non-default functions).
/// - `config.annotate_slots` — whether to append `var=name[slot]:type`
///   annotations to bytecode instructions.
///
/// # Errors
/// When the writer didn't accept the data.
/// True if `file` is inside the `default/` standard library.  Handles
/// relative paths (test dumps parse `default/` relatively) and absolute
/// paths (the `--introspect` CLI resolves the stdlib to `<exe>/../default`),
/// so the default-skip filter holds in both.  Mirrors
/// `introspect::is_default_lib_path`.
pub(crate) fn is_default_file(file: &str) -> bool {
    crate::file_access::is_stdlib_source(file)
}

/// Write the static dump (IR and/or bytecode) for the functions selected by
/// `config` to `writer` — the engine behind `LOFT_LOG` dumps and the
/// `--introspect` bytecode section.
///
/// # Errors
/// Propagates any I/O error from writing to `writer`.
pub fn show_code(
    writer: &mut dyn Write,
    state: &mut State,
    data: &mut Data,
    config: &LogConfig,
) -> Result<(), Error> {
    for d_nr in 0..data.definitions() {
        if !matches!(
            data.def(d_nr).def_type(),
            DefType::Function | DefType::Dynamic
        ) {
            continue;
        }
        let is_op = data.def(d_nr).is_operator();
        if is_op && !config.show_all_functions {
            continue;
        }
        let from_default = is_default_file(data.def(d_nr).position().file.as_str());
        if from_default && !config.show_all_functions {
            continue;
        }
        if !config.show_function(data.def(d_nr).name()) {
            continue;
        }
        if config.phases.ir {
            write!(writer, "{} ", data.def(d_nr).header(data, d_nr))?;
            let mut vars = Function::copy(data.body(d_nr).variables());
            data.show_code(writer, &mut vars, data.body(d_nr).code(), 0, false)?;
            writeln!(writer, "\n")?;
        }
        if config.phases.bytecode {
            write!(writer, "byte-code for {}:", data.def(d_nr).position().file)?;
            state.dump_code(writer, d_nr, data, config.annotate_slots)?;
        }
        if config.show_variables {
            write!(writer, "variables for {}:", data.def(d_nr).position().file)?;
            writeln!(writer, "{}", data.def(d_nr).header(data, d_nr))?;
            dump_variables(writer, data.body(d_nr).variables(), data)?;
        }
    }
    Ok(())
}

// ── Standalone bytecode disassembler ─────────────────────────────────────────

/// Resolve opcode number by operator name.  Returns `u16::MAX` if not found.
#[must_use]
pub fn opcode_by_name(data: &Data, name: &str) -> u16 {
    for (&op, &d_nr) in &data.operators {
        if data.definitions[d_nr as usize].name == name {
            return op;
        }
    }
    u16::MAX
}

/// Disassemble bytecode for one function to `writer`.
///
/// Shows offset, opcode name, const operands (decoded), jump targets,
/// variable names where possible, and source line numbers.
///
/// # Errors
/// On write failures.
#[allow(clippy::manual_strip, clippy::format_push_string)]
pub fn disassemble(
    writer: &mut dyn Write,
    bytecode: &[u8],
    d_nr: u32,
    data: &Data,
) -> Result<(), Error> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let start = def.code_position as usize;
    let end = start + def.code_length as usize;
    let vars = def_body.variables();

    let targets = collect_jump_targets(bytecode, start, end, data);
    writeln!(writer, "--- {} ---", def.name())?;

    let mut pc = start;
    while pc < end && pc < bytecode.len() {
        let rel = pc - start;
        let first = bytecode[pc];
        let (op, op_byte_len): (u16, usize) = if first == 255 && pc + 1 < bytecode.len() {
            (255u16 + u16::from(bytecode[pc + 1]), 2)
        } else {
            (u16::from(first), 1)
        };
        let ilen = instruction_len(bytecode, pc, data).unwrap_or(0);
        if ilen == 0 {
            writeln!(writer, "{rel:4}: ??? (opcode {op})")?;
            break;
        }
        if targets.contains(&pc) {
            writeln!(writer, "  .L{rel}:")?;
        }
        let op_name = opcode_display_name(op, data);
        let args = format_op_args(
            op,
            bytecode,
            pc + op_byte_len - 1,
            data,
            vars,
            start,
            op_name,
        );
        writeln!(writer, "{rel:4}: {op_name}({args})")?;
        pc += ilen;
    }
    writeln!(writer)?;
    Ok(())
}

/// Decode the byte length of the single instruction at `pc`, reading the
/// actual operands so variable-length constants advance correctly:
/// `Text` is `[len:u8][bytes]` and `Keys` is `[len:u8][(i8,u16,i32) × len]`.
/// A fixed per-opcode table cannot express these (`size(Text)` reports the
/// in-memory pointer width, not the inline byte count).  `None` if the
/// opcode is unknown or its operands run past the buffer.
pub(crate) fn instruction_len(bytecode: &[u8], pc: usize, data: &Data) -> Option<usize> {
    use crate::data::Context;
    use crate::variables::size as type_size;
    let first = *bytecode.get(pc)?;
    let (op, lead) = if first == 255 {
        (255u16 + u16::from(*bytecode.get(pc + 1)?), 2usize)
    } else {
        (u16::from(first), 1usize)
    };
    if !data.has_op(op) {
        return None;
    }
    let mut cursor = pc + lead;
    for a in &data.operator(op).attributes {
        if !a.constant {
            continue;
        }
        let n = match &a.typedef {
            Type::Text(_) => 1 + *bytecode.get(cursor)? as usize,
            Type::Keys => 1 + (*bytecode.get(cursor)? as usize) * 7,
            t => type_size(t, &Context::Constant) as usize,
        };
        cursor += n;
    }
    Some(cursor - pc)
}

/// Pre-pass: scan the bytecode for goto-style instructions and collect
/// their target offsets.  Disassemblers emit a label at each target so
/// forward / backward jumps are readable — and so a re-assembler can
/// re-derive relative offsets after ops are inserted or removed (the jump
/// binds to a label identity, not a byte offset).
pub(crate) fn collect_jump_targets(
    bytecode: &[u8],
    start: usize,
    end: usize,
    data: &Data,
) -> std::collections::BTreeSet<usize> {
    let mut targets = std::collections::BTreeSet::new();
    let mut pc = start;
    while pc < end && pc < bytecode.len() {
        let first = bytecode[pc];
        let op: u16 = if first == 255 && pc + 1 < bytecode.len() {
            255u16 + u16::from(bytecode[pc + 1])
        } else {
            u16::from(first)
        };
        let Some(ilen) = instruction_len(bytecode, pc, data) else {
            break;
        };
        if data.has_op(op) {
            let name = &data.operator(op).name;
            if (name == "OpGoto" || name == "OpGotoFalse") && ilen == 2 && pc + 1 < end {
                let off = bytecode[pc + 1] as i8;
                let target = (pc as i32 + 2 + i32::from(off)) as usize;
                targets.insert(target);
            } else if (name == "OpGotoWord" || name == "OpGotoFalseWord")
                && ilen == 5
                && pc + 4 < end
            {
                // 32-bit displacement (loft#654) — 1 opcode byte + 4 operand.
                let off = i32::from_le_bytes([
                    bytecode[pc + 1],
                    bytecode[pc + 2],
                    bytecode[pc + 3],
                    bytecode[pc + 4],
                ]);
                let target = (pc as i64 + 5 + i64::from(off)) as usize;
                targets.insert(target);
            } else if name.ends_with("Jump") && pc + ilen <= end {
                // A fused compare-and-jump: its last four bytes are the displacement,
                // measured from the end of the instruction.
                let e = pc + ilen;
                let off = i32::from_le_bytes([
                    bytecode[e - 4],
                    bytecode[e - 3],
                    bytecode[e - 2],
                    bytecode[e - 1],
                ]);
                targets.insert((e as i64 + i64::from(off)) as usize);
            }
        }
        pc += ilen;
    }
    targets
}

/// Return the printable opcode name, stripping the `Op` prefix so the
/// disassembly reads as `Call(...)` rather than `OpCall(...)`.
fn opcode_display_name(op: u16, data: &Data) -> &str {
    if data.has_op(op) {
        let n = &data.operator(op).name;
        n.strip_prefix("Op").unwrap_or(n.as_str())
    } else {
        "???"
    }
}

/// Decode and format the attribute list for a single opcode into
/// `"name1=val1, name2: type, ..."` form for the disassembler.
///
/// Resolves three special forms the reader cares about:
/// - goto offsets rendered as `.L{target}` labels
/// - word-sized slot indices resolved to their variable name
/// - 32-bit call targets resolved to the function name at that address
fn format_op_args(
    op: u16,
    bytecode: &[u8],
    pc: usize,
    data: &Data,
    vars: &Function,
    start: usize,
    op_name: &str,
) -> String {
    use crate::data::Context;
    use crate::variables::size;

    let mut args = String::new();
    if !data.has_op(op) {
        return args;
    }
    let op_def = data.operator(op);
    let mut cursor = pc + 1;
    for a in &op_def.attributes {
        if a.constant {
            let a_size = size(&a.typedef, &Context::Constant) as usize;
            if !args.is_empty() {
                args.push_str(", ");
            }
            match a_size {
                1 if matches!(a.typedef, Type::Integer(_)) => {
                    let v = bytecode[cursor] as i8;
                    if op_name.contains("Goto") {
                        let target = (cursor as i32 + 1 + i32::from(v)) as usize - start;
                        write!(&mut args, "{}=.L{target}", a.name).unwrap();
                    } else {
                        write!(&mut args, "{}={v}", a.name).unwrap();
                    }
                }
                1 => {
                    write!(&mut args, "{}={}", a.name, bytecode[cursor]).unwrap();
                }
                2 if op_name.contains("Goto") => {
                    let v = i16::from_le_bytes([bytecode[cursor], bytecode[cursor + 1]]);
                    let target = (cursor as i32 + 2 + i32::from(v)) as usize - start;
                    write!(&mut args, "{}=.L{target}", a.name).unwrap();
                }
                2 => {
                    let v = u16::from_le_bytes([bytecode[cursor], bytecode[cursor + 1]]);
                    if let Some(name) = find_var_at_slot(vars, v) {
                        write!(&mut args, "{}={name}@{v}", a.name).unwrap();
                    } else {
                        write!(&mut args, "{}={v}", a.name).unwrap();
                    }
                }
                4 => {
                    let v = i32::from_le_bytes([
                        bytecode[cursor],
                        bytecode[cursor + 1],
                        bytecode[cursor + 2],
                        bytecode[cursor + 3],
                    ]);
                    if op_name == "Call" {
                        let fname = find_fn_at_addr(data, v as u32);
                        write!(
                            &mut args,
                            "{}={}",
                            a.name,
                            fname.unwrap_or_else(|| format!("@{v}"))
                        )
                        .unwrap();
                    } else {
                        write!(&mut args, "{}={v}", a.name).unwrap();
                    }
                }
                8 => {
                    let v = i64::from_le_bytes([
                        bytecode[cursor],
                        bytecode[cursor + 1],
                        bytecode[cursor + 2],
                        bytecode[cursor + 3],
                        bytecode[cursor + 4],
                        bytecode[cursor + 5],
                        bytecode[cursor + 6],
                        bytecode[cursor + 7],
                    ]);
                    write!(&mut args, "{}={v}", a.name).unwrap();
                }
                _ => {
                    write!(&mut args, "{}=?({a_size}B)", a.name).unwrap();
                }
            }
            cursor += a_size;
        } else {
            if !args.is_empty() {
                args.push_str(", ");
            }
            write!(&mut args, "{}: {}", a.name, a.typedef.name(data)).unwrap();
        }
    }
    args
}

/// Find the variable whose stack position matches `slot`.
fn find_var_at_slot(vars: &Function, slot: u16) -> Option<String> {
    for i in 0..vars.count() {
        if vars.stack(i) == slot && !vars.label(i).starts_with("__") {
            return Some(vars.name(i).to_string());
        }
    }
    None
}

/// Find the function whose `code_position` matches `addr`.
fn find_fn_at_addr(data: &Data, addr: u32) -> Option<String> {
    for d in &data.definitions {
        if d.code_position == addr && !d.name.is_empty() {
            return Some(d.name.clone());
        }
    }
    None
}

// ── Re-assembler: dump text → bytecode (inverse of `dump_code`) ───────────────

/// Escape a string constant for the bytecode dump so control characters
/// (newline, tab, …) and the delimiters `"` / `\` stay on one line and
/// round-trip through [`unescape_text`].
#[must_use]
pub(crate) fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

/// Inverse of [`escape_text`].
pub(crate) fn unescape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Find the matching `)` for a `(` already consumed, honouring quoted
/// strings (with `\"` escapes) and nested parens.  `s` starts just after
/// the opening `(`.
fn matching_paren(s: &str) -> Option<usize> {
    let mut depth = 1i32;
    let mut in_str = false;
    let mut esc = false;
    for (idx, c) in s.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        match c {
            '\\' if in_str => esc = true,
            '"' => in_str = !in_str,
            '(' if !in_str => depth += 1,
            ')' if !in_str => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Extract the value rendered after `name=` in a dumped arg list.  Returns
/// the raw token (text values keep their surrounding quotes).
fn arg_value<'a>(args: &'a str, name: &str) -> Option<&'a str> {
    let bytes = args.as_bytes();
    let mut i = 0;
    while i + name.len() < args.len() {
        let boundary = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if boundary && args[i..].starts_with(name) && bytes.get(i + name.len()) == Some(&b'=') {
            let rest = &args[i + name.len() + 1..];
            if let Some(stripped) = rest.strip_prefix('"') {
                // closing quote = first `"` not preceded by an odd run of `\`
                let sb = stripped.as_bytes();
                let mut j = 0;
                while j < sb.len() {
                    match sb[j] {
                        b'\\' => j += 2,
                        b'"' => return Some(&rest[..j + 2]),
                        _ => j += 1,
                    }
                }
                return Some(rest);
            }
            let end = rest.find(',').unwrap_or(rest.len());
            return Some(rest[..end].trim());
        }
        i += 1;
    }
    None
}

/// Split a dumped instruction line into `(stack_annotation, op_name, args)`.
/// Returns `None` for non-instruction lines (signature, blank, label).
fn parse_instr_line(line: &str) -> Option<(Option<i64>, &str, &str)> {
    let t = line.trim_start();
    let b = t.as_bytes();
    if b.is_empty() || !b[0].is_ascii_digit() {
        return None;
    }
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut stack = None;
    if i < b.len() && b[i] == b'[' {
        let close = t[i..].find(']')? + i;
        stack = t[i + 1..close].parse().ok();
        i = close + 1;
    }
    let colon = t[i..].find(':')? + i;
    i = colon + 1;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i < b.len() && b[i] == b'[' {
        let close = t[i..].find(']')? + i;
        i = close + 1;
        while i < b.len() && b[i] == b' ' {
            i += 1;
        }
    }
    let paren = t[i..].find('(')? + i;
    let op_name = t[i..paren].trim();
    let args_start = paren + 1;
    let args_end = matching_paren(&t[args_start..])? + args_start;
    Some((stack, op_name, &t[args_start..args_end]))
}

/// Encode one constant attribute's rendered value, mirroring the size
/// logic of `State::dump_attribute`.
fn encode_const(out: &mut Vec<u8>, a: &crate::data::Attribute, val: &str) -> Result<(), String> {
    let bad = |t: &str| format!("cannot parse {t} value {val:?} for `{}`", a.name);
    match &a.typedef {
        // loft#654's rung, which `variables::size` and `Data::rust_type` already carry and
        // this ladder did not: a declared `size(N)` picks the width, so a `size(4)` alias
        // (`i32` / `u32` — the `min` bias of every narrow field op) is
        // WRITTEN as four bytes by `variables::size` and would be re-assembled here as
        // eight.  `dump_attribute` carries the matching rung; the three must move together
        // or the disassembly round-trip stops being byte-identical.
        Type::Integer(s)
            if s.forced_size.map(std::num::NonZeroU8::get) == Some(4) && s.min >= 0 =>
        {
            out.extend_from_slice(&val.parse::<u32>().map_err(|_| bad("u32"))?.to_le_bytes());
        }
        Type::Integer(s) if s.forced_size.map(std::num::NonZeroU8::get) == Some(4) => {
            out.extend_from_slice(&val.parse::<i32>().map_err(|_| bad("i32"))?.to_le_bytes());
        }
        Type::Integer(s) if s.range() - 1 <= 256 && s.min == 0 => {
            out.push(val.parse::<i32>().map_err(|_| bad("u8"))? as u8);
        }
        Type::Integer(s) if s.range() - 1 <= 65536 && s.min == 0 => {
            out.extend_from_slice(
                &(val.parse::<i32>().map_err(|_| bad("u16"))? as u16).to_le_bytes(),
            );
        }
        Type::Integer(s) if s.range() - 1 <= 256 => {
            out.push(val.parse::<i32>().map_err(|_| bad("i8"))? as i8 as u8);
        }
        Type::Integer(s) if s.range() - 1 <= 65536 => {
            out.extend_from_slice(
                &(val.parse::<i32>().map_err(|_| bad("i16"))? as i16).to_le_bytes(),
            );
        }
        Type::Integer(_) => {
            out.extend_from_slice(&val.parse::<i64>().map_err(|_| bad("i64"))?.to_le_bytes());
        }
        Type::Boolean => out.push(u8::from(val == "true")),
        Type::Enum(_, false, _) => out.push(val.parse::<u8>().map_err(|_| bad("enum"))?),
        Type::Single => {
            out.extend_from_slice(&val.parse::<f32>().map_err(|_| bad("f32"))?.to_le_bytes());
        }
        Type::Float => {
            out.extend_from_slice(&val.parse::<f64>().map_err(|_| bad("f64"))?.to_le_bytes());
        }
        Type::Text(_) => {
            let inner = val
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(val);
            let s = unescape_text(inner);
            let len = u8::try_from(s.len()).map_err(|_| bad("text-len"))?;
            out.push(len);
            out.extend_from_slice(s.as_bytes());
        }
        Type::Character => {
            let c = val.chars().next().ok_or_else(|| bad("char"))?;
            out.extend_from_slice(&(c as u32).to_le_bytes());
        }
        _ => return Err(format!("unsupported const type for `{}`", a.name)),
    }
    Ok(())
}

/// Re-assemble one function's bytecode from its `dump_code` text (the
/// `:POS`-labelled disassembly).  For an UNEDITED dump the result equals
/// the original function bytecode byte-for-byte — the round-trip property
/// that proves the dump is a faithful, editable representation.
///
/// `library_names` (name → index) inverts the `OpStaticCall` rendering,
/// which shows the resolved native-function name rather than its index.
///
/// # Errors
/// Returns a description of the first construct it cannot invert (unknown
/// opcode, unsupported attribute type, dangling label, …).
pub fn reassemble_function(
    dump: &str,
    data: &Data,
    library_names: &crate::fxhash::FxHashMap<String, u16>,
) -> Result<Vec<u8>, String> {
    use std::collections::BTreeMap;
    let mut out: Vec<u8> = Vec::new();
    let mut labels: BTreeMap<String, usize> = BTreeMap::new();
    let mut fixups: Vec<(usize, String, usize)> = Vec::new(); // (byte_pos, label, width)

    for raw in dump.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if trimmed.is_empty() || line.contains("return-address") || line.contains("byte-code for") {
            continue;
        }
        if let Some(name) = trimmed.strip_prefix(':') {
            labels.insert(name.trim().to_string(), out.len());
            continue;
        }
        let Some((stack, op_name, args)) = parse_instr_line(line) else {
            continue; // signature / annotation line
        };
        let op = opcode_by_name(data, &format!("Op{op_name}"));
        if op == u16::MAX {
            return Err(format!("unknown opcode `Op{op_name}` in: {line}"));
        }
        if op >= 255 {
            out.push(255);
            out.push((op - 255) as u8);
        } else {
            out.push(op as u8);
        }
        for (a_nr, a) in data.operator(op).attributes.iter().enumerate() {
            if !a.constant {
                continue; // mutable arg = stack operand, no bytes
            }
            if (op_name.starts_with("Goto") && a_nr == 0)
                || (op_name.ends_with("Jump") && a.name == "step")
            {
                let v = arg_value(args, "jump")
                    .ok_or_else(|| format!("goto without `jump=`: {line}"))?;
                // The declared width: `i8` for the short gotos, `i32` for the word gotos
                // (loft#654 widened them) and the fused compare-and-jumps.
                let width =
                    crate::variables::size(&a.typedef, &crate::data::Context::Constant) as usize;
                fixups.push((out.len(), v.trim_start_matches(':').to_string(), width));
                out.extend(std::iter::repeat_n(0u8, width));
            } else if op_name == "Call" && a_nr == 2 {
                let name =
                    arg_value(args, "fn").ok_or_else(|| format!("call without `fn=`: {line}"))?;
                let pos = data
                    .definitions
                    .iter()
                    .find(|d| d.name == name)
                    .ok_or_else(|| format!("call target `{name}` not found"))?
                    .code_position;
                out.extend_from_slice(&i64::from(pos).to_le_bytes());
            } else if op_name == "StaticCall" {
                let name = args.trim();
                let idx = library_names
                    .get(name)
                    .ok_or_else(|| format!("unknown static call `{name}`"))?;
                out.extend_from_slice(&idx.to_le_bytes());
            } else if a.name == "pos"
                && a_nr == 0
                && let Some(vs) = args.find("var[").map(|x| x + 4)
            {
                let s = stack.ok_or_else(|| format!("var-slot needs stack annotation: {line}"))?;
                let ve = args[vs..]
                    .find(']')
                    .map(|x| x + vs)
                    .ok_or_else(|| format!("unterminated var[ in: {line}"))?;
                let slot: i64 = args[vs..ve]
                    .parse()
                    .map_err(|_| format!("bad slot in: {line}"))?;
                out.extend_from_slice(&((s - slot) as u16).to_le_bytes());
            } else {
                let v = arg_value(args, &a.name)
                    .ok_or_else(|| format!("missing arg `{}` in: {line}", a.name))?;
                encode_const(&mut out, a, v)?;
            }
        }
    }

    for (pos, name, width) in fixups {
        let target = *labels
            .get(&name)
            .ok_or_else(|| format!("jump to undefined label :{name}"))?;
        let delta = target as i64 - (pos + width) as i64;
        let fits = match width {
            1 => i8::try_from(delta).is_ok(),
            2 => i16::try_from(delta).is_ok(),
            _ => i32::try_from(delta).is_ok(),
        };
        if !fits {
            return Err(format!("jump :{name} out of i{} range", width * 8));
        }
        // Little-endian, so the first `width` bytes of the i32 are the narrower value.
        let bytes = (delta as i32).to_le_bytes();
        for (k, b) in bytes.iter().take(width).enumerate() {
            if let Some(slot) = out.get_mut(pos + k) {
                *slot = *b;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod decode_tests {
    use crate::data::Data;
    use crate::database::Stores;
    use crate::ir_read::read_image;
    use crate::state::State;

    /// The cache's contract (`Function::from_snapshot`): a program decoded from its image
    /// compiles to the SAME bytecode as the parse it was taken from.  `ir_roundtrip_check`
    /// compares the fields the image carries; this compares what codegen MAKES of them, so a
    /// codegen-read fact the image never carried shows up here and nowhere else (loft#1858:
    /// `rebind_orig` was such a fact, and a warm run freed a caller's vector).
    ///
    /// Every `tests/scripts` and `tests/oracle` program that parses clean, after the scope
    /// pass and `compile::close_program` — the point the program cache snapshots (`main.rs`,
    /// `save_program`).  `LOFT_DECODE_FILTER=<path part>` narrows the corpus,
    /// `LOFT_DECODE_TRACE=1` names each program and every function that differs, and
    /// `LOFT_DECODE_DUMP=<dir>` writes the first differing function's variable tables and
    /// bytecode, cold and decoded, to `<dir>`.
    ///
    /// CHUNKED like `tests/wrap.rs`'s corpus (every [`DECODE_CHUNKS`]-th program from each
    /// offset): one test over all ~2100 programs parses and compiles each twice in series,
    /// and under ASan that passed the 600 s per-test limit (loft#1863).
    fn a_decoded_program_compiles_to_the_bytecode_of_its_parse(chunk: usize) {
        // The parser recurses as deeply as the CLI's own thread allows.
        std::thread::Builder::new()
            .stack_size(512 << 20)
            .spawn(move || decoded_programs_compile_alike(chunk))
            .expect("spawn")
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e));
    }

    const DECODE_CHUNKS: usize = 16;

    macro_rules! decode_chunks {
        ($($name:ident = $k:expr),* $(,)?) => {$(
            #[test]
            fn $name() {
                a_decoded_program_compiles_to_the_bytecode_of_its_parse($k);
            }
        )*};
    }

    decode_chunks!(
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_0 = 0,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_1 = 1,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_2 = 2,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_3 = 3,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_4 = 4,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_5 = 5,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_6 = 6,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_7 = 7,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_8 = 8,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_9 = 9,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_10 = 10,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_11 = 11,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_12 = 12,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_13 = 13,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_14 = 14,
        a_decoded_program_compiles_to_the_bytecode_of_its_parse_15 = 15,
    );

    /// Every `chunk`-th program of the sorted `tests/scripts` + `tests/oracle` corpus.
    fn decode_corpus_chunk(chunk: usize) -> Vec<std::path::PathBuf> {
        let mut files: Vec<std::path::PathBuf> = Vec::new();
        for dir in ["tests/scripts", "tests/oracle"] {
            for path in crate::file_access::read_dir(dir).expect("corpus dir") {
                if path.extension() == Some("loft") {
                    files.push(path.os_spelling());
                }
            }
        }
        files.sort();
        files
            .into_iter()
            .enumerate()
            .filter(|(i, _)| i % DECODE_CHUNKS == chunk)
            .map(|(_, f)| f)
            .collect()
    }

    /// `LOFT_DECODE_DUMP=<dir>`: function `d` of the parsed and of the decoded program, as
    /// bytecode (`cold_bc.txt`, `warm_bc.txt`) and as its variables and body (`cold.txt`,
    /// `warm.txt`).
    fn dump_both(d: u32, cold: (&mut State, &Data), warm: (&mut State, &Data)) {
        let Ok(dir) = std::env::var("LOFT_DECODE_DUMP") else {
            return;
        };
        for (side, (state, data)) in [("cold", cold), ("warm", warm)] {
            let mut code = Vec::new();
            let _ = state.dump_code(&mut code, d, data, false);
            let _ = crate::file_access::write(format!("{dir}/{side}_bc.txt"), code);
            let def_body = data.body(d);
            let _ = crate::file_access::write(
                format!("{dir}/{side}.txt"),
                format!("{:#?}\n{:#?}", def_body.variables, def_body.code),
            );
        }
    }

    /// The first function of the parsed program `p` whose bytecode is another when the program is
    /// read back from its image; `None` where the two are the same.
    fn first_difference(mut p: crate::parser::Parser) -> Option<String> {
        crate::scopes::check(&mut p.data, &mut p.database);
        // As `main.rs` does before `save_program`: the image is the CLOSED program.
        crate::compile::close_program(&mut p.data, &mut p.database);
        let mut stores = Stores::new();
        let root = stores.database(crate::data_store::BUNDLE_ROOT_WORDS);
        crate::ir_store::materialize_bundle(
            &mut stores,
            root,
            &p.data,
            &p.database.types,
            false,
            &crate::ir_store::BundleFacts::default(),
        );
        let (_, mut loaded) = read_image(&stores, root);
        loaded.program_closed = true;
        let db = p.database.clone();
        let mut cold = crate::state::State::new(p.database);
        crate::compile::byte_code(&mut cold, &mut p.data);
        let mut warm = crate::state::State::new(db);
        crate::compile::byte_code(&mut warm, &mut loaded);
        if cold.bytecode == warm.bytecode {
            return None;
        }
        // Name the first function whose code differs.
        let mut first = String::from("?");
        let mut all = Vec::new();
        for d in 0..p.data.definitions() {
            let (a, b) = (p.data.def(d), loaded.def(d));
            let (pa, pb) = (a.code_position as usize, b.code_position as usize);
            let (la, lb) = (a.code_length as usize, b.code_length as usize);
            if la == 0 && lb == 0 {
                continue;
            }
            if la != lb || cold.bytecode.get(pa..pa + la) != warm.bytecode.get(pb..pb + lb) {
                if first == "?" {
                    first = a.name.clone();
                    dump_both(d, (&mut cold, &p.data), (&mut warm, &loaded));
                }
                all.push(a.name.clone());
            }
        }
        if std::env::var_os("LOFT_DECODE_TRACE").is_some() {
            eprintln!("decode: {} differ: {}", all.len(), all.join(" "));
        }
        Some(first)
    }

    /// `@FR-R-TailSelf`, `@FR-O-Oracle` — a tail call beside a returned local record, and two
    /// functions on a circle of calls that answer records: what the parsed program decides about
    /// them is not read off the lowered body, so the image has to carry it.
    #[test]
    fn a_decoded_tail_call_and_a_circle_of_calls_compile_as_they_were_parsed() {
        let source = "struct Big { xs: vector<integer>, tag: text }\n\
            fn pick(n: integer, t: text) -> Big {\n  if n == 0 { b = Big { xs: [1], tag: t }; return b; }\n  \
            pick(n - 1, t)\n}\n\
            fn even(n: integer) -> Big {\n  if n == 0 { return Big { xs: [0], tag: \"e\" }; }\n  \
            b = odd(n - 1);\n  b.xs += [n];\n  b\n}\n\
            fn odd(n: integer) -> Big {\n  if n == 0 { return Big { xs: [0], tag: \"o\" }; }\n  \
            b = even(n - 1);\n  b.xs += [n];\n  b\n}\n\
            fn main() { println(\"{pick(3, \"t\").tag} {even(4).xs}\"); }\n";
        let mut p = crate::parser::Parser::new();
        p.parse_dir("default", true, false).expect("parse default/");
        p.parse_input(source, "tail.loft");
        let errors: Vec<_> = p.diagnostics.entries().iter().map(|e| &e.message).collect();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(first_difference(p), None);
    }

    fn decoded_programs_compile_alike(chunk: usize) {
        let files = decode_corpus_chunk(chunk);
        let filter = std::env::var("LOFT_DECODE_FILTER").unwrap_or_default();
        let mut diverged = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        let mut compared = 0usize;
        // The standard library is parsed ONCE per chunk, from source (the codec under test must
        // not be its own oracle), and each program starts from a copy — as the corpus runners'
        // `parsed_default` does.  Parsing it per program was most of the chunk's time.
        let (std_data, std_db) = {
            let mut p = crate::parser::Parser::new();
            p.parse_dir("default", true, false).expect("parse default/");
            (p.data, p.database)
        };
        for path in &files {
            let name = path.to_string_lossy().into_owned();
            if !name.contains(&filter) {
                continue;
            }
            let src = crate::file_access::read_to_string(path).unwrap_or_default();
            let mut p = crate::parser::Parser::new();
            p.data = std_data.clone();
            p.database = std_db.clone();
            for line in src.lines().filter(|l| l.contains("@ARGS:")) {
                let words: Vec<&str> = line.split_whitespace().collect();
                for w in words.windows(2) {
                    if w[0] == "--lib" {
                        p.lib_dirs.push(w[1].to_string());
                    }
                }
            }
            if std::env::var_os("LOFT_DECODE_TRACE").is_some() {
                eprintln!("decode: {name}");
            }
            p.parse(&name, false);
            let error = crate::diagnostics::Level::Error;
            if let Some(e) = p.diagnostics.entries().iter().find(|e| e.level >= error) {
                if !src.contains("@EXPECT_ERROR") && !src.contains("@ORACLE_STATIC_REJECT") {
                    unread.push(format!("{name}: {}", e.message));
                }
                continue;
            }
            compared += 1;
            if let Some(first) = first_difference(p) {
                diverged.push(format!("{name}: first in {first}"));
            }
        }
        assert!(
            unread.is_empty(),
            "{} programs do not parse and do not declare it, so they are not compared:\n{}",
            unread.len(),
            unread.join("\n")
        );
        assert!(compared > 0, "no program compared");
        assert!(
            diverged.is_empty(),
            "{} of {compared} programs compile differently from their decoded image:\n{}",
            diverged.len(),
            diverged.join("\n")
        );
    }
}
