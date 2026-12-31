// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! @PLN157 P3 — the "provably non-sentinel" fact, and the float
//! compares it lets the emitter simplify.
//!
//! loft's float null is NaN, and loft's `<`/`<=`/`==` define a total order in
//! which null sorts below every number — so the `#rust` templates expand each
//! compare into a NaN-aware form (`(a.is_nan() && !b.is_nan()) || …`).  That
//! expansion is Rust the LLVM layer cannot reduce: the `is_nan` branches
//! survive `-O` in every inner loop (~6 per pixel in the drawing pass) and
//! their bulk makes LLVM decline the wider rewrites the plain form would get.
//! When BOTH operands provably cannot be NaN, the plain Rust operator computes
//! the same boolean, so the emitter may use it.
//!
//! ## What "provably" means here — and what it deliberately excludes
//!
//! A fact is structural and conservative; every miss costs the template form,
//! never correctness:
//!
//! - a non-NaN float/single LITERAL;
//! - the parser's own null-discharge shape (`x ?? d`, and `x?`, both lower to
//!   `if OpConvBoolFromFloat(t) t else d`): the then-arm is guarded by the
//!   very condition, so the whole expression is non-sentinel when the
//!   ELSE-arm is;
//! - unary negation (`OpMinSingleFloat` / `OpMinSingle`): `-x` is NaN only
//!   when `x` is;
//! - an `if` merge whose arm values are both non-sentinel;
//! - a LOCAL whose every assignment in the function body is non-sentinel and
//!   which is never handed to a call as a bare argument (fixpoint below).
//!
//! NOT trusted, on purpose: parameters and record/element reads (the @C80
//! escape means a non-null TYPE can still hold the sentinel), and — the float
//! twist — ARITHMETIC.  `+`/`-`/`*` over non-NaN operands can produce NaN
//! through the infinities (`inf - inf`, `inf * 0`), so unlike the integer
//! family the closure over arithmetic is unsound and is not taken.
//!
//! ## The verification instrument
//!
//! `LOFT_NN_VERIFY=1` at generation time emits the CHECKING form of every
//! simplified compare — evaluate both operands once, `assert!` neither is NaN
//! (naming the op), then compare plain.  A wrong proof then panics at the
//! exact site instead of answering a differently-ordered boolean; run the
//! suite and the drawing pass under it after every widening of the fact.
//! `LOFT_NO_NN_FAST=1` emits the template form everywhere — the bisect
//! switch, same contract as `LOFT_NO_VECTOR_HOIST`.

use crate::data::{Data, Value};
use std::collections::HashMap;

/// The compare ops this pass may simplify, with the plain Rust operator that
/// is equivalent when both operands are non-NaN.
#[must_use]
pub fn plain_float_compare(op_name: &str) -> Option<&'static str> {
    match op_name {
        "OpEqFloat" | "OpEqSingle" => Some("=="),
        "OpNeFloat" | "OpNeSingle" => Some("!="),
        "OpLtFloat" | "OpLtSingle" => Some("<"),
        "OpLeFloat" | "OpLeSingle" => Some("<="),
        _ => None,
    }
}

/// Is `v` provably non-sentinel — non-NaN as a float, non-`i64::MIN` as an
/// integer — given the per-function var facts from [`non_sentinel_vars`]?
/// The two families' shapes are disjoint by op name, so one predicate serves
/// both; the closures differ where the sentinels' arithmetic does.
#[must_use]
pub fn non_sentinel(data: &Data, vars: &HashMap<u16, bool>, v: &Value) -> bool {
    match v.unspan() {
        Value::Float(f) => !f.is_nan(),
        Value::Single(s) => !s.is_nan(),
        // A `Value::Int` is an i32 payload, which can never widen to
        // `i64::MIN`; a `Value::Long` carries the sentinel only literally.
        Value::Int(_) => true,
        Value::Long(l) => *l != i64::MIN,
        Value::Var(nr) => vars.get(nr).copied().unwrap_or(false),
        Value::If(c, t, e) => {
            if discharge_guard(data, c, t) {
                non_sentinel(data, vars, e)
            } else {
                non_sentinel(data, vars, t) && non_sentinel(data, vars, e)
            }
        }
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|tail| non_sentinel(data, vars, tail)),
        Value::Call(d_nr, args) => match data.def(*d_nr).name() {
            // Unary negation, both families: NaN in NaN out; and for i64,
            // `-x` can only be `MIN` when `x` is (checked_neg minted MIN is
            // the excluded `x == MIN` case itself).
            "OpMinSingleFloat" | "OpMinSingle" | "OpMinSingleInt" if args.len() == 1 => {
                non_sentinel(data, vars, &args[0])
            }
            // `a & lit` with a non-negative literal: the result lies in
            // [0, lit] whatever the proven operand holds, so it cannot be
            // the sentinel.  (Proven & proven does NOT prove: two negative
            // non-sentinel values can AND to exactly `i64::MIN`.)
            "OpLandInt" if args.len() == 2 => {
                (non_negative_literal(&args[1]) && non_sentinel(data, vars, &args[0]))
                    || (non_negative_literal(&args[0]) && non_sentinel(data, vars, &args[1]))
            }
            // `a % k` for a literal k other than 0 and -1 lies strictly between -|k| and |k|,
            // and `a / k` for a literal |k| >= 2 at most halves `a`'s magnitude, so neither can
            // be `i64::MIN` when `a` is proven.  Both lanes: neither can overflow.
            "OpRemInt" if args.len() == 2 => {
                matches!(args[1].unspan(), Value::Int(k) if *k != 0 && *k != -1)
                    && non_sentinel(data, vars, &args[0])
            }
            "OpDivInt" if args.len() == 2 => {
                matches!(args[1].unspan(), Value::Int(k) if k.unsigned_abs() >= 2)
                    && non_sentinel(data, vars, &args[0])
            }
            // `a >> k` for a literal k in 1..=63 halves the magnitude at
            // least once, so the result can never reach `i64::MIN`.
            "OpSRightInt" if args.len() == 2 => {
                matches!(args[1].unspan(), Value::Int(k) if (1..64).contains(k))
                    && non_sentinel(data, vars, &args[0])
            }
            // The release-pass probe (`LOFT_RELEASE_PASS_PROBE`, generation time) wraps
            // `+`, `-`, `*`: a wrapped result of two proven operands is the sentinel only
            // after an overflow, a fault, and the probe's contract already lets the values
            // after a fault differ (C120).  So under the probe the integer family closes.
            "OpAddInt" | "OpMinInt" | "OpMulInt" if args.len() == 2 && probe_closes() => {
                non_sentinel(data, vars, &args[0]) && non_sentinel(data, vars, &args[1])
            }
            // @C120 — the non-null proof does not close over `+`, `-`, `*`.
            // NOT closed, deliberately: `+`/`-`/`*` mint the sentinel on
            // overflow (@C85's decided edge — the REWRITE to `_nn` keeps that
            // via checked_*, but the RESULT cannot be trusted onward), `^`
            // and `|` can compose it bitwise, `/`/`%` mint it on zero.
            _ => callee_returns_non_sentinel(data, *d_nr),
        },
        Value::Return(inner) => non_sentinel(data, vars, inner),
        _ => false,
    }
}

/// The non-null analysis's state about ONE program, kept in its `Data` (`Data::nn_memo`), so
/// it is about that program and no other: [`callee_returns_non_sentinel`]'s answers per
/// definition NUMBER (held across programs, a number meant another program's function — the
/// harness generates the whole corpus in one process, a script's `fn n_int() -> integer?
/// { return null; }` was answered from an earlier script whose definition of the same number
/// never returned null, and `n_int() ?? 99` was emitted as `if true`, silently), the program-wide
/// parameter facts, and whether those seed the proof (`begin_c_generation`).
#[derive(Default)]
pub(crate) struct NnMemo {
    returns: HashMap<u32, bool>,
    params: ParamState,
    param_proof: bool,
}

/// Forget every per-definition answer: a new generation run is about a new program.
/// Called by [`super::begin_program`].
pub(crate) fn begin_generation(data: &Data) {
    data.nn_memo.with(|m: &mut NnMemo| *m = NnMemo::default());
}

/// The C backend's generation start: the per-program memos cleared, and the program-wide
/// parameter fact (`@FR-R-NonSentinelParam`) switched on.  The Rust generator leaves it off:
/// its ranged-call clause measures a twin's gain against the unseeded proof, and the C carries
/// no such clause, so the fact is the C's alone.
pub(crate) fn begin_c_generation(data: &Data) {
    begin_generation(data);
    data.nn_memo.with(|m: &mut NnMemo| m.param_proof = true);
}

/// Is the release-pass probe on (generation time)?  Its integer `+ - *` wrap.
fn probe_closes() -> bool {
    crate::env_once!(std::env::var("LOFT_RELEASE_PASS_PROBE").is_ok_and(|v| v != "0"))
}

/// Where the program-wide parameter facts stand ([`proven_params`]).
#[derive(Default)]
enum ParamState {
    #[default]
    Unknown,
    /// Being computed: the current assumption, read by every query until it settles.
    Computing(std::sync::Arc<HashMap<u32, Vec<bool>>>),
    Known(std::sync::Arc<HashMap<u32, Vec<bool>>>),
}

/// `@FR-R-NonSentinelParam` — the parameters, per function, that hold a non-sentinel value on
/// entry: a scalar parameter (integer or float) of a loft function that is never used as a
/// function VALUE (an `FnRef`, or its number handed to a function-typed parameter) and that has
/// at least one direct call, where EVERY direct call in the program passes an argument proven
/// non-sentinel, and that is not `pub` outside the standard library (a file built apart cannot
/// see the calls of the files that use it).  The answer is a greatest fixpoint: every candidate is assumed proven, each
/// round re-reads every call site under the current assumption and drops a parameter one call
/// site does not prove, until nothing drops.  At the fixpoint every remaining parameter is
/// handed a proven value by every call, each proof resting only on parameters that are
/// themselves proven, so by induction on the call depth each holds a non-sentinel value on
/// entry.  A miss costs the plain operator, never a value.  `LOFT_NO_NN_PARAMS=1` proves none.
#[expect(
    clippy::too_many_lines,
    reason = "the candidates, then the fixpoint over every call site, kept as one reading"
)]
fn proven_params(data: &Data) -> std::sync::Arc<HashMap<u32, Vec<bool>>> {
    let state = data.nn_memo.with(|m: &mut NnMemo| match &m.params {
        ParamState::Known(k) | ParamState::Computing(k) => Some(k.clone()),
        ParamState::Unknown => None,
    });
    if let Some(k) = state {
        return k;
    }
    if crate::env_once!(std::env::var("LOFT_NO_NN_PARAMS").is_ok_and(|v| v != "0")) {
        let k = std::sync::Arc::new(HashMap::new());
        data.nn_memo
            .with(|m: &mut NnMemo| m.params = ParamState::Known(k.clone()));
        return k;
    }
    use crate::data::Type;
    // Functions used as values: their callers are not all visible.
    let mut values: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut called: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let n = data.definitions.len();
    for d in 0..n as u32 {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def_body.code(), Value::Block(_)) {
            continue;
        }
        def_body.code().walk(&mut |v| match v {
            Value::FnRef(f, _, _) => {
                values.insert(f.unsigned_abs());
            }
            Value::Call(f, args) if (*f as usize) < n => {
                called.insert(*f);
                let attrs = data.def(*f).attributes();
                for (i, a) in args.iter().enumerate() {
                    if let Value::Int(g) = a.unspan()
                        && attrs
                            .get(i)
                            .is_some_and(|at| matches!(at.typedef.base(), Type::Function(..)))
                    {
                        values.insert(g.unsigned_abs());
                    }
                }
            }
            _ => {}
        });
    }
    let mut assumed: HashMap<u32, Vec<bool>> = HashMap::new();
    for d in 0..n as u32 {
        // A `pub` function's callers are not all visible either: a file that uses it may be
        // built apart from it (@PLN249), and the fact must be the same in both builds — the
        // one that sees the callers and the one that does not.
        if values.contains(&d)
            || !called.contains(&d)
            || (data.def(d).pub_visible && !data.def(d).is_stdlib())
        {
            continue;
        }
        if let Some(flags) = candidate_params(data, d) {
            assumed.insert(d, flags);
        }
    }
    // The call sites of every candidate — callers in definition order, a caller's sites in
    // walk order — which a parameter's fact is read against.
    let mut sites: HashMap<u32, Vec<(u32, Vec<Value>)>> = HashMap::new();
    for c in 0..n as u32 {
        let def = data.def(c);
        let def_body = data.body(c);
        if !matches!(def_body.code(), Value::Block(_)) {
            continue;
        }
        def_body.code().walk(&mut |v| {
            if let Value::Call(f, args) = v
                && assumed.contains_key(f)
            {
                sites.entry(*f).or_default().push((c, args.clone()));
            }
        });
    }
    let mut cands: Vec<(u32, usize)> = assumed
        .iter()
        .flat_map(|(d, flags)| {
            flags
                .iter()
                .enumerate()
                .filter(|(_, x)| **x)
                .map(move |(i, _)| (*d, i))
        })
        .collect();
    cands.sort_unstable();
    let shape = assumed;
    // `@FR-Fact-Reach` CYCLES `solve`, greatest: each round publishes the assumption it reads
    // (the queries of `non_sentinel_vars` see it) and works out each caller's facts once.
    let mut round_len = usize::MAX;
    let mut caller_facts: HashMap<u32, HashMap<u16, bool>> = HashMap::new();
    let proven: std::collections::HashSet<(u32, usize)> = crate::opt::facts::solve(
        &cands,
        crate::opt::facts::Fixpoint::Greatest,
        |(f, i), set: &std::collections::HashSet<(u32, usize)>| {
            if set.len() != round_len {
                round_len = set.len();
                let now = as_flags(&shape, set);
                data.nn_memo.with(|m: &mut NnMemo| {
                    m.params = ParamState::Computing(std::sync::Arc::new(now));
                    m.returns.clear();
                });
                caller_facts.clear();
            }
            for (c, args) in sites.get(&f).map_or(&[][..], Vec::as_slice) {
                let facts = caller_facts.entry(*c).or_insert_with(|| {
                    let def = data.def(*c);
                    let def_body = data.body(*c);
                    non_sentinel_vars(data, def_body.variables(), def_body.code())
                });
                if !args.get(i).is_some_and(|a| non_sentinel(data, facts, a)) {
                    if crate::env_once!(std::env::var("LOFT_TRACE_NN_PARAMS").is_ok()) {
                        eprintln!(
                            "nn-params: {} parameter {i} dropped by a call in {}: {:?}",
                            data.def(f).name(),
                            data.def(*c).name(),
                            args.get(i).map(Value::unspan)
                        );
                    }
                    return false;
                }
            }
            true
        },
    );
    let mut assumed = as_flags(&shape, &proven);
    data.nn_memo.with(|m: &mut NnMemo| m.returns.clear());
    assumed.retain(|_, f| f.iter().any(|x| *x));
    // @decline-owed: a function taken as a value or never called directly; a parameter the body
    //   rebinds or lends; a parameter one call site passes an argument the proof does not
    //   accept; for a call site's twin, a callee that neither divides nor takes a remainder by
    //   a literal, itself or in a function it calls directly
    crate::rewrite_census::fired(
        "R-NonSentinelParam",
        assumed
            .values()
            .map(|f| f.iter().filter(|x| **x).count())
            .sum(),
    );
    let k = std::sync::Arc::new(assumed);
    data.nn_memo
        .with(|m: &mut NnMemo| m.params = ParamState::Known(k.clone()));
    k
}

/// The flags `shape` has, set where `set` holds the (function, parameter) pair.
fn as_flags(
    shape: &HashMap<u32, Vec<bool>>,
    set: &std::collections::HashSet<(u32, usize)>,
) -> HashMap<u32, Vec<bool>> {
    shape
        .iter()
        .map(|(d, f)| (*d, (0..f.len()).map(|i| set.contains(&(*d, i))).collect()))
        .collect()
}

/// The parameters of `d` the non-sentinel proof may seed: a scalar (integer or float)
/// parameter of a loft body that the body never rebinds and never lends (by reference, to a
/// function value, …) — so it holds what its caller passed for the whole call.  `None` when
/// there is none.  Shared by the program-wide fact ([`proven_params`]) and a call site's
/// specialised twin, which seeds the ones its arguments prove.
pub(crate) fn candidate_params(data: &Data, d: u32) -> Option<Vec<bool>> {
    use crate::data::Type;
    let def = data.def(d);
    let def_body = data.body(d);
    if !matches!(def_body.code(), Value::Block(_)) {
        return None;
    }
    let vars = def_body.variables();
    let mut escaped: std::collections::HashSet<u16> = std::collections::HashSet::new();
    collect_escapes(data, def_body.code(), &mut escaped);
    let flags: Vec<bool> = def
        .attributes()
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let Ok(p) = u16::try_from(i) else {
                return false;
            };
            // `integer?` is the optional wrapper `base()` peels; a `&` link is not.
            matches!(a.typedef.base(), Type::Integer(..) | Type::Float | Type::Single)
                && (p as usize) < vars.var_count()
                && vars.is_argument(p)
                && !escaped.contains(&p)
                // a parameter the body rebinds holds what it is given only until then
                && !assigned_in(def_body.code(), p)
        })
        .collect();
    flags.iter().any(|f| *f).then_some(flags)
}

/// The program-wide proven parameters of `d` (`@FR-R-NonSentinelParam`), if any.
pub(crate) fn proven_param_flags(data: &Data, d: u32) -> Option<Vec<bool>> {
    if !data.nn_memo.with(|m: &mut NnMemo| m.param_proof) {
        return None;
    }
    proven_params(data).get(&d).cloned()
}

/// Does `code` assign variable `p` anywhere?
fn assigned_in(code: &Value, p: u16) -> bool {
    let mut hit = false;
    code.walk(&mut |v| {
        if let Value::Set(x, _) = v
            && *x == p
        {
            hit = true;
        }
    });
    hit
}

/// Does the user function `d_nr` answer a non-sentinel value on EVERY exit?  Its body's
/// tail and every `return` are judged under the callee's own var facts (its parameters
/// trusted for nothing), so `fn get_pixel(…) { …; data[i] ?? 0 }` answers true through the
/// discharge and a body that can return a parameter or an arithmetic result answers false.
/// Memoised per definition for the generation run (see [`NnMemo`]); a cycle answers false at the re-entry,
/// which only declines.  A native (no body) answers false; a callee placed from its header
/// answers as its header says, the answer its body gave where it was compiled (@PLN249 B16).
#[must_use]
pub fn callee_returns_non_sentinel(data: &Data, d_nr: u32) -> bool {
    if let Some(placed) =
        crate::scopes::placed_fact(data, d_nr, crate::scopes::FACT_RETURNS_NON_SENTINEL)
    {
        return placed.is_some();
    }
    if let Some(known) = data
        .nn_memo
        .with(|m: &mut NnMemo| m.returns.get(&d_nr).copied())
    {
        return known;
    }
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !matches!(def_body.code(), Value::Block(_)) {
        return false;
    }
    // Pessimistic entry: a recursive callee reads itself as unproven.
    data.nn_memo
        .with(|m: &mut NnMemo| m.returns.insert(d_nr, false));
    let vars = non_sentinel_vars(data, def_body.variables(), def_body.code());
    // A `Loop` tail is no exit (`@FR-R-TailSelf`'s frame loop returns only from inside it), so
    // the `return`s below are every exit.
    let tail = def_body.code().tail();
    let mut every_exit = matches!(tail.unspan(), Value::Loop(_)) || non_sentinel(data, &vars, tail);
    def_body.code().any_node(&mut |n| {
        if let Value::Return(inner) = n
            && !non_sentinel(data, &vars, inner)
        {
            every_exit = false;
        }
        false
    });
    data.nn_memo
        .with(|m: &mut NnMemo| m.returns.insert(d_nr, every_exit));
    every_exit
}

/// The parser's null-discharge shape: `if OpConvBoolFrom*(x) x else d` —
/// true when the condition tests exactly the then-arm, so inside the then
/// branch the value is proven non-null by the test itself.  (`x ?? d` and
/// `x?` both lower to this; see the module doc.)
fn discharge_guard(data: &Data, cond: &Value, then: &Value) -> bool {
    let Value::Call(c_nr, c_args) = cond.unspan() else {
        return false;
    };
    if !matches!(
        data.def(*c_nr).name(),
        "OpConvBoolFromFloat" | "OpConvBoolFromInt"
    ) || c_args.len() != 1
    {
        return false;
    }
    match (c_args[0].unspan(), then.unspan()) {
        (Value::Var(a), Value::Var(b)) => a == b,
        _ => false,
    }
}

/// A literal the emitter can bound from above and below: `Int(n)`/`Long(n)`
/// with `n >= 0`.
fn non_negative_literal(v: &Value) -> bool {
    match v.unspan() {
        Value::Int(n) => *n >= 0,
        Value::Long(l) => *l >= 0,
        _ => false,
    }
}

/// Per-function var facts: a local is non-sentinel iff it has at least one
/// assignment, EVERY `Set` to it assigns a non-sentinel expression, and it is never
/// writable behind the map's back — its address taken (a by-reference argument or a
/// local link, loft#1534), handed to a call through a `RefVar` parameter, a
/// `TuplePut` destination, or an `Iter` variable.  (The
/// parser's write analysis is a deny-list this pass deliberately does not
/// lean on.)
///
/// A PARAMETER is never such a local (`@FR-R-Range`: a parameter is never proven by
/// shape, @C80): the caller's argument is an assignment the body does not show, so a
/// parameter the body assigns only literals still holds whatever was passed until the
/// first of them runs.
///
/// NO self-step induction, deliberately.  An earlier cut admitted
/// `v = v ± <proven>` (the counted-for counter's shape) on the argument
/// that overflow-minting-MIN is @C85's decided edge — and the corpus
/// falsified it: `1246-a-nullable-narrow-slot-answers-null.loft` pins that
/// a plain integer driven past `i64::MAX` reads as null AND that `??`
/// FIRES on it, so the overflow sentinel is an observable value contract,
/// not an ignorable edge.  A var that can step itself can overflow itself;
/// it proves nothing here, whatever @C85 says about its static TYPE.
///
/// Pessimistic start, re-walk to fixpoint: each round re-evaluates every
/// `Set` against the current map, so facts only turn true as their inputs
/// do, the map grows monotonically, and it settles in at most `vars` rounds.
#[must_use]
pub fn non_sentinel_vars(
    data: &Data,
    function: &crate::variables::Function,
    code: &Value,
) -> HashMap<u16, bool> {
    non_sentinel_vars_seeded(data, function, code, &[])
}

/// [`non_sentinel_vars`] with `extra` parameters seeded as proven: the parameters a call
/// site's arguments prove, for the specialised twin that call site calls
/// (`@FR-R-NonSentinelParam`'s twin clause).  Each must be one [`candidate_params`] admits.
#[must_use]
pub fn non_sentinel_vars_seeded(
    data: &Data,
    function: &crate::variables::Function,
    code: &Value,
    extra: &[u16],
) -> HashMap<u16, bool> {
    let mut escaped: std::collections::HashSet<u16> = std::collections::HashSet::new();
    collect_escapes(data, code, &mut escaped);
    let mut vars: HashMap<u16, bool> = HashMap::new();
    // A counted loop's counters are non-sentinel by the loop's own bound, which is a fact
    // the assignment `i#index = i#index + 1` cannot show a least fixpoint (it names
    // itself): an EXCLUSIVE range steps the counter to at most its end, so the step
    // never overflows; an inclusive one steps one past, which overflows only when the
    // end is the type's maximum — admitted when the end is a literal below it.  The
    // shape is read from the one parser the fill rewrite reads it from
    // (`hoist::range_counters`), so the two cannot disagree about what a range is.
    seed_range_counters(data, code, &mut vars);
    seed_iteration_indexes(data, code, &escaped, &mut vars);
    for p in extra {
        vars.insert(*p, true);
    }
    // `@FR-R-NonSentinelParam`: the parameters every call proves (`proven_params`).
    let d = data.fn_def_nr(function);
    if data.nn_memo.with(|m: &mut NnMemo| m.param_proof)
        && (d as usize) < data.definitions.len()
        && std::ptr::eq(data.body(d).variables(), function)
        && let Some(flags) = proven_params(data).get(&d)
    {
        for (i, f) in flags.iter().enumerate() {
            if *f && let Ok(p) = u16::try_from(i) {
                vars.insert(p, true);
            }
        }
    }
    loop {
        let mut round: HashMap<u16, bool> = HashMap::new();
        scan_sets(code, data, &vars, &mut round);
        let mut changed = false;
        for (nr, all_ok) in round {
            if all_ok
                && !escaped.contains(&nr)
                && !function.is_argument(nr)
                && !vars.get(&nr).copied().unwrap_or(false)
            {
                vars.insert(nr, true);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    if probe_closes()
        && !crate::env_once!(std::env::var("LOFT_NO_PROBE_FIXPOINT").is_ok_and(|v| v != "0"))
    {
        greatest_integer_locals(data, function, code, &escaped, &mut vars);
    }
    vars
}

/// `@FR-R-Counter`'s probe clause — under the release-pass probe, the integer locals proven
/// as a GREATEST fixpoint: every integer local that is no parameter and does not escape is
/// assumed proven, and each round drops one with an assignment the proof does not accept
/// under the current assumption, until nothing drops.  The least fixpoint above cannot prove a
/// local that steps itself (`cx = cx + sx`): its own assignment names it.  Under the probe it
/// holds: every value assigned to a remaining local is a literal, a proven read, or a wrapping
/// `+ - *` (or another closed operator) of such values, so by induction over the order the
/// assignments run in, a remaining local holds the sentinel only after an overflow — a fault,
/// after which the probe's contract lets the values differ (C120).  The checked build keeps the
/// least fixpoint, where an overflow is an observable null.  Facts already proven stay.
/// `LOFT_NO_PROBE_FIXPOINT=1` keeps the least fixpoint under the probe too.
fn greatest_integer_locals(
    data: &Data,
    function: &crate::variables::Function,
    code: &Value,
    escaped: &std::collections::HashSet<u16>,
    vars: &mut HashMap<u16, bool>,
) {
    let mut sets: std::collections::HashSet<u16> = std::collections::HashSet::new();
    code.walk(&mut |n| {
        if let Value::Set(nr, _) = n.unspan() {
            sets.insert(*nr);
        }
    });
    let mut assumed: Vec<u16> = sets
        .into_iter()
        .filter(|nr| {
            !vars.get(nr).copied().unwrap_or(false)
                && !escaped.contains(nr)
                && !function.is_argument(*nr)
                && matches!(function.tp(*nr).base(), crate::data::Type::Integer(_))
        })
        .collect();
    if assumed.is_empty() {
        return;
    }
    for nr in &assumed {
        vars.insert(*nr, true);
    }
    loop {
        let mut round: HashMap<u16, bool> = HashMap::new();
        scan_sets(code, data, vars, &mut round);
        let before = assumed.len();
        assumed.retain(|nr| {
            let keep = round.get(nr).copied().unwrap_or(true);
            if !keep {
                crate::rewrite_census::declined(
                    "R-Counter/probe",
                    &format!("{:p}:{}", std::ptr::from_ref(code), function.name(*nr)),
                    "an assignment the proof rejects",
                );
                vars.remove(nr);
            }
            keep
        });
        if assumed.len() == before {
            break;
        }
    }
    // @decline-owed: an inclusive range whose end is not a literal below the type's maximum;
    //   under the probe, an integer local that is a parameter, escapes, or has an assignment
    //   the proof rejects
    crate::rewrite_census::fired("R-Counter/probe", assumed.len());
}

/// Seed every counted loop's index, next-counter and loop variable as non-sentinel when
/// the loop's bound proves the step cannot overflow (see `non_sentinel_vars`).
fn seed_range_counters(data: &Data, v: &Value, vars: &mut HashMap<u16, bool>) {
    if let Value::Loop(lp) = v.unspan()
        && let Ok(rc) = crate::loop_shape::range_counters(lp, data)
    {
        let bounded = !rc.inclusive
            || matches!(rc.hi.unspan(), Value::Int(k) if *k < i32::MAX)
            || matches!(rc.hi.unspan(), Value::Long(k) if *k < i64::MAX);
        if !bounded {
            crate::rewrite_census::declined(
                "R-Counter",
                &format!("{:p}", std::ptr::from_ref(lp)),
                "an inclusive range whose end is not a literal below the type's maximum",
            );
        }
        if bounded {
            crate::rewrite_census::fired("R-Counter", 1);
            vars.insert(rc.index, true);
            vars.insert(rc.loop_var, true);
            if let Some(n) = rc.next {
                vars.insert(n, true);
            }
        }
    }
    v.for_each_child(&mut |c| seed_range_counters(data, c, vars));
}

/// `@FR-R-Counter`'s iteration clause — seed the `#index` of every `for e in v` loop whose
/// own bound proves its step cannot overflow ([`crate::opt::iteration::bounded_iteration_index`]),
/// when every OTHER assignment to it in the function is a literal (the parser's `-1` seed)
/// and its address is never taken.  The step names itself, so the fixpoint below could
/// never show it; the bound is the fact.
fn seed_iteration_indexes(
    data: &Data,
    code: &Value,
    escaped: &std::collections::HashSet<u16>,
    vars: &mut HashMap<u16, bool>,
) {
    let mut bounded: Vec<u16> = Vec::new();
    fn collect(data: &Data, v: &Value, out: &mut Vec<u16>) {
        if let Value::Loop(lp) = v.unspan()
            && let Some(ix) = crate::opt::iteration::bounded_iteration_index(lp, data)
        {
            out.push(ix);
        }
        v.for_each_child(&mut |c| collect(data, c, out));
    }
    collect(data, code, &mut bounded);
    for ix in bounded {
        if escaped.contains(&ix) {
            continue;
        }
        // One step (the loop's own, counted by `bounded_iteration_index`) and any number
        // of literal seeds; a second loop re-using the variable would be a second step.
        let (mut steps, mut other) = (0usize, false);
        fn scan(v: &Value, ix: u16, steps: &mut usize, other: &mut bool) {
            if let Value::Set(nr, expr) = v.unspan()
                && *nr == ix
            {
                match expr.unspan() {
                    Value::Int(_) => {}
                    Value::Long(k) if *k != i64::MIN => {}
                    Value::Call(_, _) => *steps += 1,
                    _ => *other = true,
                }
            }
            v.for_each_child(&mut |c| scan(c, ix, steps, other));
        }
        scan(code, ix, &mut steps, &mut other);
        if steps == 1 && !other {
            vars.insert(ix, true);
        }
    }
}

/// One round: fold every `Set(var, expr)`'s verdict under the current map
/// into `acc` — a var's entry is true only while every assignment to it is.
fn scan_sets(v: &Value, data: &Data, vars: &HashMap<u16, bool>, acc: &mut HashMap<u16, bool>) {
    if let Value::Set(nr, expr) = v.unspan() {
        let ok = non_sentinel(data, vars, expr);
        acc.entry(*nr).and_modify(|e| *e &= ok).or_insert(ok);
    }
    v.for_each_child(&mut |c| scan_sets(c, data, vars, acc));
}

/// Every var something other than a `Set` could write: a var whose ADDRESS is
/// taken (`OpCreateStack` / `OpVarRef` — whoever holds that reference can write
/// it), a bare `Var` handed to a `RefVar`-typed parameter (the callee writes
/// through it — a by-VALUE scalar argument can never be written back), any bare
/// `Var` given to a fn-ref call (the callee is unknown), a `TuplePut`
/// destination, an `Iter` variable.  Composite shapes are walked through the
/// exhaustive child iterator, so no site can be missed by a variant this match
/// forgot.  The non-sentinel proof and the invariant-chain memo
/// (`hoist::invariant_chains`, @PLN157 § V-ao) both read this one set.
pub(crate) fn collect_escapes(
    data: &Data,
    v: &Value,
    escaped: &mut std::collections::HashSet<u16>,
) {
    match v.unspan() {
        Value::Call(d_nr, args) => {
            let def = data.def(*d_nr);
            // loft#1534 — taking a local's address IS the escape, wherever the reference
            // goes.  The parser lowers a by-reference argument to `OpCreateStack(k)`, not a
            // bare `Var`, and binds a local link `p = &k` the same way (or `OpVarRef(k)`), so
            // the by-ref arm below never saw either: every `Set` to `k` was a literal, the
            // proof called `k` non-sentinel, and a callee's overflow or `n / 0` — or a write
            // through the link — left the sentinel in a local whose `k + 1` then emitted the
            // unchecked `_nn` form and answered a number where the interpreter answers null.
            // The address-taking pair is the one `dispatch.rs`'s record-link (`@PLN87 L5`)
            // arm recognises.
            if matches!(def.name(), "OpCreateStack" | "OpVarRef") {
                for a in args {
                    if let Value::Var(nr) = a.unspan() {
                        escaped.insert(*nr);
                    }
                }
            }
            for (i, a) in args.iter().enumerate() {
                if let Value::Var(nr) = a.unspan() {
                    let by_ref = def.attributes().get(i).is_some_and(|at| {
                        matches!(at.typedef.base(), crate::data::Type::RefVar(_))
                    });
                    if by_ref {
                        escaped.insert(*nr);
                    }
                }
            }
        }
        Value::CallRef(_, args) => {
            for a in args {
                if let Value::Var(nr) = a.unspan() {
                    escaped.insert(*nr);
                }
            }
        }
        Value::TuplePut(nr, _, _) | Value::Iter(nr, _, _, _) => {
            escaped.insert(*nr);
        }
        _ => {}
    }
    v.for_each_child(&mut |c| collect_escapes(data, c, escaped));
}
